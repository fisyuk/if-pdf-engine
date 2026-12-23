//! Actions, presentations and XFA of P3b: 15930-7 §6.18, 6.22, 6.26. Pairs — Principle (a):
//! rules with an `error` in the mutation minus those of the base = E_r.
//!
use std::collections::BTreeSet;

use ifpdf_conform::{Level, Report};
use ifpdf_pdfx::X4;

mod common;
use common::{Base, VeraCase, swap, verapdf_agrees, widget_gs};

const ACTIONS: &str = "pdfx.actions";
const PRESENTATIONS: &str = "pdfx.presentations";
const XFA: &str = "pdfx.xfa";

fn errors(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == Level::Error)
        .map(|f| f.rule)
        .collect()
}

/// Pair: E_r = rules with an `error` in the mutation minus the rules of the base.
#[track_caller]
fn pair(base: &Base, expected: &[&str], mutate: impl Fn(&mut Base)) -> Report {
    let before = base.report(Some(&X4));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(&X4));
    let diff: BTreeSet<&str> = errors(&after)
        .difference(&errors(&before))
        .copied()
        .collect();
    assert_eq!(
        diff,
        expected.iter().copied().collect(),
        "{:#?}\n{:#?}",
        after.findings,
        after.unchecked
    );
    after
}

fn count(report: &Report, rule: &str) -> usize {
    report.findings.iter().filter(|f| f.rule == rule).count()
}

/// Base: link 10 on the page, a catalog without actions.
fn link() -> Base {
    let mut b = Base::x4();
    b.page.push_str(" /Annots [10 0 R]");
    b.extra = vec!["<< /Type /Annot /Subtype /Link /Rect [0 0 0 0] >>".to_string()];
    b
}

fn annot(m: &mut Base, add: &str) {
    swap(
        &mut m.extra[0],
        "/Rect [0 0 0 0]",
        &format!("/Rect [0 0 0 0] {add}"),
    );
}

fn catalog(m: &mut Base, add: &str) {
    swap(
        &mut m.catalog,
        "/Type /Catalog",
        &format!("/Type /Catalog {add}"),
    );
}

/// Bookmarks: root 11, the `items` elements from number 12.
fn outlines(m: &mut Base, items: &[&str]) {
    catalog(m, "/Outlines 11 0 R");
    let last = 11 + items.len();
    m.extra.push(format!(
        "<< /Type /Outlines /First 12 0 R /Last {last} 0 R /Count {} >>",
        items.len()
    ));
    for (index, item) in items.iter().enumerate() {
        m.extra
            .push(format!("<< /Title (t{index}) /Parent 11 0 R {item} >>"));
    }
}

#[test]
fn actions() {
    let b = link();
    // 2. Actions (T15).
    pair(&b, &[ACTIONS], |m| {
        annot(m, "/A << /S /URI /URI (http://x) >>")
    });
    pair(&b, &[ACTIONS], |m| {
        catalog(m, "/OpenAction << /S /GoTo /D [3 0 R /Fit] >>")
    });
    pair(&b, &[ACTIONS], |m| {
        m.page
            .push_str(" /AA << /O << /S /JavaScript /JS (x) >> >>")
    });
    let report = pair(&b, &[ACTIONS], |m| {
        annot(
            m,
            "/A << /S /URI /URI (http://x) /Next << /S /Named /N /NextPage >> >>",
        )
    });
    assert_eq!(count(&report, ACTIONS), 2, "{:#?}", report.findings);
    pair(&b, &[ACTIONS], |m| outlines(m, &["/A << /S /Foo >>"]));
    pair(&b, &[ACTIONS], |m| {
        m.extra.push("<< /S /JavaScript /JS (x) >>".to_string())
    });
    let report = pair(&b, &[ACTIONS], |m| {
        catalog(m, "/Names << /JavaScript << /Names [(a) 11 0 R] >> >>");
        m.extra.push("<< /S /JavaScript /JS (x) >>".to_string());
    });
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.rule == ACTIONS && f.text.contains("/JavaScript tree in /Names")),
        "{:#?}",
        report.findings
    );
    // Not actions. Rollback 2 (`/Dest`, `/OpenAction` as an array), rollback 14 (`/Next` of a
    // bookmark), rollback 17 (a reference to `null`).
    pair(&b, &[], |m| annot(m, "/Dest [3 0 R /Fit]"));
    pair(&b, &[], |m| catalog(m, "/OpenAction [3 0 R /Fit]"));
    let mut movie = Base::x4();
    movie.page.push_str(" /Annots [10 0 R]");
    movie.extra = vec![
        "<< /Type /Annot /Subtype /Movie /Rect [0 0 0 0] /Movie << /F (m.mov) >> >>".to_string(),
    ];
    pair(&movie, &[], |m| annot(m, "/A true"));
    pair(&movie, &[], |m| annot(m, "/A << /ShowControls true >>"));
    pair(&b, &[], |m| {
        outlines(
            m,
            &[
                "/Next 13 0 R /Dest [3 0 R /Fit]",
                "/Prev 12 0 R /Dest [3 0 R /Fit]",
            ],
        )
    });
    pair(&b, &[], |m| {
        catalog(m, "/StructTreeRoot 11 0 R");
        m.extra
            .push("<< /Type /StructTreeRoot /K 12 0 R >>".to_string());
        m.extra.push(
            "<< /Type /StructElem /S /P /P 11 0 R /A << /O /Layout /Placement /Block >> >>"
                .to_string(),
        );
    });
    pair(&b, &[], |m| {
        annot(m, "/A 11 0 R");
        m.extra.push("null".to_string());
    });
}

#[test]
fn exemption() {
    // 3e. `/S /JavaScript` only from the stream of a widget appearance: 6.2, paragraph 1 does not
    // exempt an action. Rollback 5.
    let w = widget_gs();
    pair(&w, &[ACTIONS], |m| {
        swap(
            &mut m.extra[1],
            "/BBox [0 0 1 1]",
            "/BBox [0 0 1 1] /X 15 0 R",
        );
        m.extra.push("<< /S /JavaScript /JS (x) >>".to_string());
    });
}

#[test]
fn presentations() {
    let b = link();
    // 2.
    pair(&b, &[PRESENTATIONS], |m| {
        catalog(m, "/Names << /AlternatePresentations << /Names [] >> >>")
    });
    pair(&b, &[PRESENTATIONS], |m| {
        m.page.push_str(" /PresSteps << >>")
    });
    pair(&b, &[PRESENTATIONS], |m| {
        m.extra
            .push("<< /Type /Page /MediaBox [0 0 1 1] /PresSteps << >> >>".to_string())
    });
    pair(&b, &[], |m| {
        catalog(m, "/Names << /AlternatePresentations null >>")
    });
}

#[test]
fn xfa() {
    let b = link();
    // 2.
    pair(&b, &[XFA], |m| {
        catalog(m, "/AcroForm << /Fields [] /XFA (x) >>")
    });
    pair(&b, &[], |m| catalog(m, "/AcroForm << /Fields [] >>"));
    pair(&b, &[], |m| {
        catalog(m, "/AcroForm << /Fields [] /XFA null >>")
    });
}

/// Pairs of presentations and XFA with veraPDF `--flavour 2b` (check 8), base [`link`].
const VERA_CASES: [VeraCase; 3] = [
    VeraCase {
        name: "alternate_presentations",
        rule: PRESENTATIONS,
        tests: &[("6.10", "1")],
        mutate: |m| catalog(m, "/Names << /AlternatePresentations << /Names [] >> >>"),
    },
    VeraCase {
        name: "pres_steps",
        rule: PRESENTATIONS,
        tests: &[("6.10", "2")],
        mutate: |m| m.page.push_str(" /PresSteps << >>"),
    },
    VeraCase {
        name: "xfa",
        rule: XFA,
        tests: &[("6.4.2", "1")],
        mutate: |m| catalog(m, "/AcroForm << /Fields [] /XFA (x) >>"),
    },
];

/// 8. Principle (d): synthetics of P3b.
#[test]
fn verapdf_agrees_on_p3b_pairs() {
    verapdf_agrees("p3b-interactive", &link(), &VERA_CASES);
}
