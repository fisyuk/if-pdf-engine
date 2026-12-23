//! Boxes, annotations against boxes and `ViewerPreferences`: 15930-7 §6.12, 6.17, 6.21. Pairs
//! follow Principle (a): `error` rules of the mutation minus those of the base = E_r.
//!
use std::collections::BTreeSet;

use ifpdf_conform::{Cause, Level, Limits, Report};
use ifpdf_pdfx::{X1a2003, X4};

mod common;
use common::{Base, report_bytes, swap, trapped, x1a2003};

const TRIM_XOR_ART: &str = "pdfx.boxes.trim_xor_art";
const NESTING: &str = "pdfx.boxes.nesting";
const PREFER_TRIM: &str = "pdfx.boxes.prefer_trim";
const ANNOT_OUTSIDE: &str = "pdfx.annot.outside";
const VIEWER_PREFS: &str = "pdfx.viewer_prefs";
const BOX_RULES: [&str; 4] = [TRIM_XOR_ART, NESTING, PREFER_TRIM, ANNOT_OUTSIDE];

fn levels(report: &Report, level: Level) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == level)
        .map(|f| f.rule)
        .collect()
}

fn count(report: &Report, rule: &str, level: Level) -> usize {
    report
        .findings
        .iter()
        .filter(|f| f.rule == rule && f.level == level)
        .count()
}

/// Pair: E_r = `error` rules of the mutation minus those of the base; `warned` — the rules
/// with a `warning` in the mutation and none in the base.
#[track_caller]
fn pair(base: &Base, expected: &[&str], warned: &[&str], mutate: impl Fn(&mut Base)) -> Report {
    let before = base.report(Some(&X4));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(&X4));
    let diff = |level| -> BTreeSet<&str> {
        levels(&after, level)
            .difference(&levels(&before, level))
            .copied()
            .collect()
    };
    assert_eq!(
        diff(Level::Error),
        expected.iter().copied().collect(),
        "{:#?}\n{:#?}",
        after.findings,
        after.unchecked
    );
    assert_eq!(
        diff(Level::Warning),
        warned.iter().copied().collect(),
        "{:#?}",
        after.findings
    );
    after
}

fn page(m: &mut Base, add: &str) {
    m.page.push_str(add);
}

/// Base with a bleed: Media [0 0 612 792], Trim [10 10 602 782], Bleed [5 5 607 787], a Link
/// annotation 10 touching the bleed's corner from outside.
fn annotated() -> Base {
    let mut b = Base::x4();
    page(&mut b, " /BleedBox [5 5 607 787] /Annots [10 0 R]");
    b.extra = vec!["<< /Type /Annot /Subtype /Link /Rect [0 0 5 5] >>".to_string()];
    b
}

fn annot(m: &mut Base, subtype: &str, rect: &str) {
    m.extra[0] = format!("<< /Type /Annot /Subtype /{subtype} {rect} >>");
}

#[test]
fn bases_have_no_box_findings() {
    for b in [Base::x4(), Base::x4p(), annotated()] {
        let report = b.report(None);
        assert!(
            report
                .findings
                .iter()
                .all(|f| !BOX_RULES.contains(&f.rule) && f.rule != VIEWER_PREFS),
            "{:#?}",
            report.findings
        );
    }
}

#[test]
fn trim_xor_art() {
    let b = Base::x4();
    pair(&b, &[TRIM_XOR_ART], &[], |m| {
        page(m, " /ArtBox [10 10 602 782]")
    });
    pair(&b, &[TRIM_XOR_ART], &[], |m| {
        swap(&mut m.page, " /TrimBox [10 10 602 782]", "")
    });
    // Rollback 9: Trim only on the /Pages node is not inherited.
    pair(&b, &[TRIM_XOR_ART], &[], |m| {
        swap(&mut m.page, " /TrimBox [10 10 602 782]", "");
        m.pages.push_str(" /TrimBox [10 10 602 782]");
    });
    // Art only: a `warning`, no `error`.
    let report = pair(&b, &[], &[PREFER_TRIM], |m| {
        swap(&mut m.page, "/TrimBox", "/ArtBox")
    });
    assert_eq!(count(&report, PREFER_TRIM, Level::Warning), 1);
}

#[test]
fn nesting() {
    let b = Base::x4();
    // Trim beyond Bleed by 0.0004 — a `warning`, by 0.002 — an `error` (T11).
    pair(&b, &[], &[NESTING], |m| {
        page(m, " /BleedBox [10.0004 10 602 782]")
    });
    pair(&b, &[NESTING], &[], |m| {
        page(m, " /BleedBox [10.002 10 602 782]")
    });
    // Rollback 8: Trim wider than Media by 0.0004 pt is a `warning`.
    pair(&b, &[], &[NESTING], |m| {
        swap(
            &mut m.page,
            "/TrimBox [10 10 602 782]",
            "/TrimBox [10 10 612.0004 782]",
        )
    });
    // Touching is inside (closed sets).
    pair(&b, &[], &[], |m| page(m, " /BleedBox [5 5 602 787]"));
    // Bleed beyond an inherited Crop.
    pair(&b, &[NESTING], &[], |m| {
        page(m, " /BleedBox [0 0 612 792]");
        m.pages.push_str(" /CropBox [0 0 610 792]");
    });
    pair(&b, &[], &[], |m| {
        swap(
            &mut m.page,
            "/MediaBox [0 0 612 792]",
            "/MediaBox [612 792 0 0]",
        )
    });
    // One finding per page naming every pair.
    let report = pair(&b, &[NESTING], &[], |m| {
        page(m, " /BleedBox [20 20 590 770] /CropBox [0 0 600 792]")
    });
    assert_eq!(count(&report, NESTING, Level::Error), 1);
    let text = &report
        .findings
        .iter()
        .find(|f| f.rule == NESTING)
        .unwrap()
        .text;
    assert!(
        text.contains("/TrimBox [10 10 602 782] beyond /BleedBox [20 20 590 770]"),
        "{text}"
    );
    assert!(text.contains("beyond /CropBox [0 0 600 792]"), "{text}");
}

#[test]
fn malformed_box_is_unchecked() {
    let mut m = Base::x4();
    swap(
        &mut m.page,
        "/MediaBox [0 0 612 792]",
        "/MediaBox [0 0 612]",
    );
    let report = m.report(Some(&X4));
    for rule in BOX_RULES {
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.rule == rule && u.cause == Cause::File && u.reason.contains("MediaBox")),
            "{rule}: {:#?}",
            report.unchecked
        );
        assert!(report.findings.iter().all(|f| f.rule != rule));
    }
}

#[test]
fn annotations() {
    let b = annotated();
    pair(&b, &[ANNOT_OUTSIDE], &[], |m| {
        annot(m, "Link", "/Rect [100 100 200 200]")
    });
    // Touching the bleed from outside — outside; overlapping by 0.0005 — a `warning` (T14).
    pair(&b, &[], &[], |m| annot(m, "Link", "/Rect [0 100 5 200]"));
    pair(&b, &[], &[ANNOT_OUTSIDE], |m| {
        annot(m, "Link", "/Rect [0 100 5.0005 200]")
    });
    // Rollback 10: flags are not honoured.
    pair(&b, &[ANNOT_OUTSIDE], &[], |m| {
        annot(m, "Widget", "/Rect [100 100 200 200] /F 0")
    });
    // PrinterMark: against Trim, not Bleed.
    pair(&b, &[], &[], |m| annot(m, "PrinterMark", "/Rect [5 5 9 9]"));
    pair(&b, &[ANNOT_OUTSIDE], &[], |m| {
        annot(m, "PrinterMark", "/Rect [100 100 200 200]")
    });
    // No BleedBox: against Trim.
    let mut no_bleed = annotated();
    swap(&mut no_bleed.page, " /BleedBox [5 5 607 787]", "");
    pair(&no_bleed, &[ANNOT_OUTSIDE], &[], |m| {
        annot(m, "Link", "/Rect [100 100 200 200]")
    });
    // No /Rect — `unchecked` `File`.
    let mut m = annotated();
    annot(&mut m, "Link", "");
    let report = m.report(Some(&X4));
    assert!(
        report.unchecked.iter().any(|u| u.rule == ANNOT_OUTSIDE
            && u.cause == Cause::File
            && u.reason.contains("Rect")),
        "{:#?}",
        report.unchecked
    );
}

#[test]
fn trapnet_inside_is_exempt() {
    let b = trapped();
    pair(&b, &[], &[], |m| {
        swap(&mut m.trapnet, "/Rect [0 0 0 0]", "/Rect [100 100 200 200]")
    });
}

/// Two pages: 3 with a bleed, 10 without.
fn two_pages() -> Base {
    let mut b = Base::x4();
    page(&mut b, " /BleedBox [5 5 607 787]");
    b.pages = "/Type /Pages /Count 2 /Kids [3 0 R 10 0 R]".to_string();
    b.extra = vec![
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /TrimBox [10 10 602 782] >>"
            .to_string(),
    ];
    b
}

fn prefs(m: &mut Base, add: &str) {
    swap(
        &mut m.catalog,
        "/Type /Catalog",
        &format!("/Type /Catalog /ViewerPreferences << {add} >>"),
    );
}

#[test]
fn viewer_prefs() {
    let b = Base::x4();
    pair(&b, &[VIEWER_PREFS], &[], |m| {
        prefs(m, "/PrintArea /CropBox")
    });
    pair(&b, &[VIEWER_PREFS], &[], |m| {
        prefs(m, "/ViewArea (MediaBox)")
    });
    pair(&b, &[], &[], |m| prefs(m, "/PrintClip /MediaBox"));
    pair(&b, &[], &[], |m| prefs(m, ""));
    // Rollback 11: /BleedBox needs a bleed on every page.
    let two = two_pages();
    pair(&two, &[VIEWER_PREFS], &[], |m| {
        prefs(m, "/ViewClip /BleedBox")
    });
    let mut both = two_pages();
    swap(
        &mut both.extra[0],
        "/TrimBox",
        "/BleedBox [5 5 607 787] /TrimBox",
    );
    pair(&both, &[], &[], |m| prefs(m, "/ViewClip /BleedBox"));
}

/// Reference chains in page boxes: a value at a chain's end is the value of the key (ISO
/// 32000-2 §7.3.10), as the document model reads it. A chain is two links unless a row says
/// otherwise: 10 `11 0 R`, 11 the value.
#[test]
fn box_reference_chains() {
    /// The four box rules of the page are `unchecked` `File` with a reason holding every one of
    /// `needles`, and give no finding.
    #[track_caller]
    fn box_rules_unchecked(report: &Report, needles: &[&str]) {
        for rule in BOX_RULES {
            assert!(
                report.unchecked.iter().any(|u| u.rule == rule
                    && u.cause == Cause::File
                    && needles.iter().all(|n| u.reason.contains(n))),
                "{rule}: {:#?}",
                report.unchecked
            );
            assert!(
                report.findings.iter().all(|f| f.rule != rule),
                "{:#?}",
                report.findings
            );
        }
    }
    let chain = |m: &mut Base, value: &str| m.extra = vec!["11 0 R".into(), value.into()];
    let b = Base::x4();

    // 1. The entry read one link deep: the TrimBox at the chain's end is checked.
    let report = pair(&b, &[], &[], |m| {
        swap(&mut m.page, "/TrimBox [10 10 602 782]", "/TrimBox 10 0 R");
        chain(m, "[10 10 602 782]");
    });
    assert!(
        report
            .unchecked
            .iter()
            .all(|u| !BOX_RULES.contains(&u.rule)),
        "{:#?}",
        report.unchecked
    );

    // 2. An item read one link deep.
    let report = pair(&b, &[], &[], |m| {
        swap(
            &mut m.page,
            "/MediaBox [0 0 612 792]",
            "/MediaBox [0 0 10 0 R 792]",
        );
        chain(m, "612");
    });
    assert!(
        report
            .unchecked
            .iter()
            .all(|u| !BOX_RULES.contains(&u.rule)),
        "{:#?}",
        report.unchecked
    );

    // 3. A chain ending at null is the absent key: the node's CropBox is inherited, as in
    // "Bleed beyond an inherited Crop" of `nesting`.
    pair(&b, &[NESTING], &[], |m| {
        page(m, " /BleedBox [0 0 612 792] /CropBox 10 0 R");
        chain(m, "null");
        m.pages.push_str(" /CropBox [0 0 610 792]");
    });

    // 4. A middle node 10 whose CropBox is a chain to null passes the inheritance on to node 2.
    pair(&b, &[NESTING], &[], |m| {
        m.pages = "/Type /Pages /Count 1 /Kids [10 0 R] /CropBox [0 0 610 792]".into();
        swap(&mut m.page, "/Parent 2 0 R", "/Parent 10 0 R");
        page(m, " /BleedBox [0 0 612 792]");
        m.extra = vec![
            "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /CropBox 11 0 R >>".into(),
            "12 0 R".into(),
            "null".into(),
        ];
    });

    // 5. A loop: no value, named by the entry's own object.
    let mut m = b.clone();
    swap(&mut m.page, "/TrimBox [10 10 602 782]", "/TrimBox 10 0 R");
    chain(&mut m, "10 0 R");
    box_rules_unchecked(
        &m.report(Some(&X4)),
        &["page 3 0: /TrimBox refers to a reference chain that loops at object 10 0"],
    );

    // 6. Another type at the chain's end stays unchecked, not absent: the ArtBox alone would
    // give a `prefer_trim` warning.
    let mut m = b.clone();
    swap(
        &mut m.page,
        "/TrimBox [10 10 602 782]",
        "/TrimBox 10 0 R /ArtBox [10 10 602 782]",
    );
    chain(&mut m, "5");
    box_rules_unchecked(
        &m.report(Some(&X4)),
        &["/TrimBox is not an array of 4 numbers"],
    );

    // 7. X-4: a BleedBox chain ending at null is no BleedBox for `/ViewClip /BleedBox`.
    let mut two = two_pages();
    swap(
        &mut two.extra[0],
        "/TrimBox [10 10 602 782]",
        "/TrimBox [10 10 602 782] /BleedBox 11 0 R",
    );
    let mut to_null = two.clone();
    to_null
        .extra
        .extend(["12 0 R".to_string(), "null".to_string()]);
    pair(&to_null, &[VIEWER_PREFS], &[], |m| {
        prefs(m, "/ViewClip /BleedBox")
    });

    // 8. A BleedBox chain that loops counts as present: no `viewer_prefs` finding or unchecked.
    let mut looped = two;
    looped.extra.push("11 0 R".into());
    let report = pair(&looped, &[], &[], |m| prefs(m, "/ViewClip /BleedBox"));
    assert!(
        report.unchecked.iter().all(|u| u.rule != VIEWER_PREFS),
        "{:#?}",
        report.unchecked
    );

    // 9. An old part: a BleedBox chain ending at null is no BleedBox, so the keys are not
    // limited (15930-4 and 15930-6 §6.17).
    let mut old = x1a2003();
    old.pages = "/Type /Pages /Count 2 /Kids [3 0 R 10 0 R]".into();
    old.extra = vec![
        format!("<< {} /BleedBox 11 0 R >>", old.page),
        "12 0 R".into(),
        "null".into(),
    ];
    prefs(&mut old, "/PrintArea /CropBox");
    let report = old.report(Some(&X1a2003));
    assert_eq!(count(&report, VIEWER_PREFS, Level::Error), 0);
    assert!(
        report.unchecked.iter().all(|u| u.rule != VIEWER_PREFS),
        "{:#?}",
        report.unchecked
    );

    // 10. A chain whose end cannot be read: object 11, packed, is a single reference.
    let mut m = b.clone();
    swap(&mut m.page, "/TrimBox [10 10 602 782]", "/TrimBox 10 0 R");
    m.extra = vec!["11 0 R".into(), "12 0 R".into(), "[10 10 602 782]".into()];
    let report = report_bytes(m.objstm(&[11], ""), Some(&X4), Limits::default());
    box_rules_unchecked(
        &report,
        &["/TrimBox: object 10 0: ", "single reference (object 11 0)"],
    );
}

/// Reference chains in the page tree: the catalog `/Pages`, a `/Kids` key and a `/Kids` item
/// lead to the object at the chain's end (ISO 32000-2 §7.3.10), as the document model reads
/// them, so the page there is checked.
#[test]
fn page_tree_reference_chains() {
    /// A `trim_xor_art` error at object `num` 0.
    fn trim_xor_art_at(report: &Report, num: u32) -> bool {
        report.findings.iter().any(|f| {
            f.rule == TRIM_XOR_ART
                && f.level == Level::Error
                && f.place.object.map(|id| (id.num, id.r#gen)) == Some((num, 0))
        })
    }
    let b = Base::x4();

    // 1. A /Kids item read one link deep: the page at the chain's end, object 11, is checked
    // and keyed by its own object.
    let mut m = b.clone();
    m.pages = "/Type /Pages /Count 2 /Kids [3 0 R 10 0 R]".into();
    m.extra = vec![
        "11 0 R".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".into(),
    ];
    let report = m.report(Some(&X4));
    assert!(trim_xor_art_at(&report, 11), "{:#?}", report.findings);
    assert!(
        !trim_xor_art_at(&report, 3) && !trim_xor_art_at(&report, 10),
        "{:#?}",
        report.findings
    );
    assert!(
        report
            .unchecked
            .iter()
            .all(|u| !BOX_RULES.contains(&u.rule)),
        "{:#?}",
        report.unchecked
    );

    // 2. The /Kids key read one link deep.
    let mut m = b.clone();
    swap(&mut m.page, " /TrimBox [10 10 602 782]", "");
    m.pages = "/Type /Pages /Count 1 /Kids 10 0 R".into();
    m.extra = vec!["11 0 R".into(), "[3 0 R]".into()];
    let report = m.report(Some(&X4));
    assert!(trim_xor_art_at(&report, 3), "{:#?}", report.findings);

    // 3. The catalog /Pages read one link deep.
    let mut m = b.clone();
    swap(&mut m.page, " /TrimBox [10 10 602 782]", "");
    swap(&mut m.catalog, "/Pages 2 0 R", "/Pages 10 0 R");
    m.extra = vec!["2 0 R".into()];
    let report = m.report(Some(&X4));
    assert!(trim_xor_art_at(&report, 3), "{:#?}", report.findings);
}

/// Reference chains in the keys the check reads through one dereference: the value is the
/// object at the chain's end (ISO 32000-2 §7.3.10); a chain that loops leaves the rule
/// `unchecked`.
#[test]
fn key_reference_chains() {
    // 1. A /ViewClip chained to a name.
    let report = pair(&Base::x4(), &[], &[], |m| {
        prefs(m, "/ViewClip 10 0 R");
        m.extra = vec!["11 0 R".into(), "/MediaBox".into()];
    });
    assert!(
        report.unchecked.iter().all(|u| u.rule != VIEWER_PREFS),
        "{:#?}",
        report.unchecked
    );

    // 2. A /ViewerPreferences chain that loops.
    let mut m = Base::x4();
    swap(
        &mut m.catalog,
        "/Type /Catalog",
        "/Type /Catalog /ViewerPreferences 10 0 R",
    );
    m.extra = vec!["11 0 R".into(), "10 0 R".into()];
    let report = m.report(Some(&X4));
    assert!(
        report.unchecked.iter().any(|u| u.rule == VIEWER_PREFS
            && u.cause == Cause::File
            && u.reason
                .contains("object 10 0: a reference chain that loops at object 10 0")),
        "{:#?}",
        report.unchecked
    );
    assert!(
        report.findings.iter().all(|f| f.rule != VIEWER_PREFS),
        "{:#?}",
        report.findings
    );
}

/// A page object that stands in the page tree more than once: root 2 has nodes 11 and 12, each with
/// page 3 as its only kid; page 3 has neither TrimBox nor ArtBox nor its own MediaBox. With
/// `/MediaBox` or `/CropBox` written differently on its two paths the standard gives the page no
/// box (ISO 32000-2 Table 31 gives a page one parent): its box rules are unchecked.
#[test]
fn repeated_page_paths() {
    let tree = |eleven: &str, twelve: &str| {
        let mut m = Base::x4();
        m.pages = "/Type /Pages /Count 2 /Kids [11 0 R 12 0 R]".into();
        swap(
            &mut m.page,
            "/MediaBox [0 0 612 792] /TrimBox [10 10 602 782]",
            "",
        );
        m.extra = vec![
            "null".into(),
            format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {eleven} >>"),
            format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {twelve} >>"),
        ];
        m.report(Some(&X4))
    };
    #[track_caller]
    fn unchecked(report: &Report, key: &str) {
        let text = format!(
            "page 3 0: stands in the page tree more than once and /{key} is written differently on its paths"
        );
        for rule in BOX_RULES {
            assert!(
                report
                    .unchecked
                    .iter()
                    .any(|u| u.rule == rule && u.cause == Cause::File && u.reason == text),
                "{rule}: {:#?}",
                report.unchecked
            );
        }
        assert_eq!(
            count(report, TRIM_XOR_ART, Level::Error),
            0,
            "{:#?}",
            report.findings
        );
    }
    // 1. `/MediaBox` differs on the two paths.
    unchecked(
        &tree("/MediaBox [0 0 100 60]", "/MediaBox [0 0 70 50]"),
        "MediaBox",
    );
    // 2. The same `/MediaBox`, `/CropBox` on node 11 only.
    let media = "/MediaBox [0 0 100 60]";
    unchecked(
        &tree(&format!("{media} /CropBox [0 0 50 50]"), media),
        "CropBox",
    );
    // 3. The same boxes, `/Rotate` on node 11 only: the boxes are judged.
    let report = tree(&format!("{media} /Rotate 90"), media);
    assert_eq!(
        count(&report, TRIM_XOR_ART, Level::Error),
        1,
        "{:#?}",
        report.findings
    );
    assert!(
        report
            .unchecked
            .iter()
            .all(|u| !BOX_RULES.contains(&u.rule)),
        "{:#?}",
        report.unchecked
    );
}
