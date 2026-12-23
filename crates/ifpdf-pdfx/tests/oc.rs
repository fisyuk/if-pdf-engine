//! Optional content configurations and the P3b open items: 15930-7 §6.24. Pairs follow Principle
//! (a): `error` rules of the mutation minus those of the base = E_r.
//!
use std::collections::BTreeSet;

use ifpdf_conform::{Level, Report};
use ifpdf_pdfx::X4;

mod common;
use common::{Base, VeraCase, stream, swap, verapdf_agrees};

const NAME: &str = "pdfx.oc.name";
const ORDER: &str = "pdfx.oc.order";
const AS: &str = "pdfx.oc.as";

fn errors(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == Level::Error)
        .map(|f| f.rule)
        .collect()
}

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

const D: &str = "/D << /Name (Default) /Order [10 0 R 11 0 R 12 0 R] >>";

/// Base: three OCGs 10–12, used in the page content 13 (marked content `/OC`), `/D` named and
/// ordering all of them.
fn layered() -> Base {
    let mut b = Base::x4();
    swap(
        &mut b.catalog,
        "/Type /Catalog",
        &format!("/Type /Catalog /OCProperties << /OCGs [10 0 R 11 0 R 12 0 R] {D} >>"),
    );
    b.page.push_str(
        " /Resources << /Properties << /L0 10 0 R /L1 11 0 R /L2 12 0 R >> >> /Contents 13 0 R",
    );
    b.extra = vec![
        "<< /Type /OCG /Name (L0) >>".to_string(),
        "<< /Type /OCG /Name (L1) >>".to_string(),
        "<< /Type /OCG /Name (L2) >>".to_string(),
        stream("", "/OC /L0 BDC EMC /OC /L1 BDC EMC /OC /L2 BDC EMC"),
    ];
    b
}

fn props(m: &mut Base, from: &str, to: &str) {
    swap(&mut m.catalog, from, to);
}

fn configs(m: &mut Base, list: &str) {
    props(m, D, &format!("{D} /Configs [{list}]"));
}

#[test]
fn base_has_no_oc_findings() {
    let report = layered().report(Some(&X4));
    assert!(
        report
            .findings
            .iter()
            .all(|f| ![NAME, ORDER, AS].contains(&f.rule)),
        "{:#?}",
        report.findings
    );
}

#[test]
fn name() {
    let b = layered();
    pair(&b, &[NAME], |m| props(m, "/Name (Default) ", ""));
    // A `/Configs` element without `/Name`.
    pair(&b, &[NAME], |m| configs(m, "<< /Order [] >>"));
    pair(&b, &[NAME], |m| configs(m, "<< /Name (Default) >>"));
    // The same text in UTF-16BE is the same name.
    pair(&b, &[NAME], |m| {
        configs(m, "<< /Name <FEFF00440065006600610075006C0074> >>")
    });
    pair(&b, &[], |m| {
        configs(m, "<< /Name (Other) >> << /Name () >>")
    });
    // Two undecodable names compare by bytes.
    pair(&b, &[], |m| {
        configs(m, "<< /Name <FEFFD800> >> << /Name <FEFFD801> >>")
    });
    pair(&b, &[NAME], |m| {
        configs(m, "<< /Name <FEFFD800> >> << /Name <FEFFD800> >>")
    });
}

#[test]
fn order() {
    let b = layered();
    pair(&b, &[], |m| {
        props(m, "/Order [10 0 R 11 0 R 12 0 R]", "/Order []")
    });
    // Rollback 12: nested arrays are entered, labels skipped.
    pair(&b, &[], |m| {
        props(
            m,
            "/Order [10 0 R 11 0 R 12 0 R]",
            "/Order [10 0 R [(Label) 11 0 R [12 0 R]]]",
        )
    });
    let report = pair(&b, &[ORDER], |m| {
        props(
            m,
            "/Order [10 0 R 11 0 R 12 0 R]",
            "/Order [10 0 R [(Label) 11 0 R]]",
        )
    });
    let text = &report
        .findings
        .iter()
        .find(|f| f.rule == ORDER)
        .unwrap()
        .text;
    assert!(text.contains("1 of 3") && text.contains("12 0 R"), "{text}");
    // Only an explicit /Order is checked.
    pair(&b, &[], |m| configs(m, "<< /Name (Other) >>"));
    pair(&b, &[ORDER], |m| {
        configs(m, "<< /Name (Other) /Order [10 0 R] >>")
    });
}

#[test]
fn auto_state() {
    let b = layered();
    pair(&b, &[AS], |m| {
        configs(
            m,
            "<< /Name (Other) /AS [<< /Event /Print /Category [/Print] /OCGs [10 0 R] >>] >>",
        )
    });
    pair(&b, &[], |m| configs(m, "<< /Name (Other) /AS null >>"));
}

/// Pairs of the OC rules with veraPDF (check "A. veraPDF"): the configurations hold in the
/// catalog, the OCGs are used by the page content.
const VERA_CASES: [VeraCase; 4] = [
    // Row `pdfx.oc.name` (partly): 6.9-1 also wants a non-empty `/Name`; synthetic — no
    // `/Name`.
    VeraCase {
        name: "no_name",
        rule: NAME,
        tests: &[("6.9", "1"), ("6.9", "2")],
        mutate: |m| props(m, "/Name (Default) ", ""),
    },
    // Synthetic — one name in two configurations.
    VeraCase {
        name: "same_name",
        rule: NAME,
        tests: &[("6.9", "1"), ("6.9", "2")],
        mutate: |m| configs(m, "<< /Name (Default) >>"),
    },
    // Row `pdfx.oc.order` (partly): X-4 allows an empty `/Order`; synthetic — a non-empty
    // `/Order` without one OCG.
    VeraCase {
        name: "order_missing",
        rule: ORDER,
        tests: &[("6.9", "3")],
        mutate: |m| props(m, "/Order [10 0 R 11 0 R 12 0 R]", "/Order [10 0 R 11 0 R]"),
    },
    VeraCase {
        name: "auto_state",
        rule: AS,
        tests: &[("6.9", "4")],
        mutate: |m| {
            configs(
                m,
                "<< /Name (Other) /AS [<< /Event /View /Category [/Zoom] /OCGs [10 0 R] >>] >>",
            )
        },
    },
];

#[test]
fn verapdf_agrees_on_oc_pairs() {
    verapdf_agrees("p3v-oc", &layered(), &VERA_CASES);
}

/// The value of `/Sort` is not an action.
#[test]
fn collection_sort_is_not_an_action() {
    let b = Base::x4();
    pair(&b, &[], |m| {
        swap(
            &mut m.catalog,
            "/Type /Catalog",
            "/Type /Catalog /Collection << /Sort << /S /URI >> >>",
        )
    });
    // Rollback 13: an indirect value of `/Sort` without `/Type`.
    pair(&b, &[], |m| {
        swap(
            &mut m.catalog,
            "/Type /Catalog",
            "/Type /Catalog /Collection << /Sort 10 0 R >>",
        );
        m.extra = vec!["<< /S /URI >>".to_string()];
    });
    pair(&b, &["pdfx.actions"], |m| {
        swap(
            &mut m.catalog,
            "/Type /Catalog",
            "/Type /Catalog /Foo << /S /URI >>",
        )
    });
}

/// A broken number reached, a direct ExtGState with `/TR` in the leaf's own `/Resources` keeps its
/// `gs.transfer` (rollback 14).
#[test]
fn leaf_resources_keep_findings_on_broken_number() {
    let mut b = Base::x4();
    b.page.push_str(
        " /Resources << /ExtGState << /G0 << /Type /ExtGState /TR /Identity >> >> \
         /XObject << /B 10 0 R >> >>",
    );
    b.extra = vec!["<< /Type /XObject /Subtype /Image /Width >>".to_string()];
    let report = b.report(Some(&X4));
    assert!(
        report
            .unchecked
            .iter()
            .any(|u| u.rule == "pdfx.gs.transfer"),
        "{:#?}",
        report.unchecked
    );
    let found: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule == "pdfx.gs.transfer")
        .map(|f| f.place.object.map(|id| id.num))
        .collect();
    assert_eq!(found, vec![Some(3)], "{:#?}", report.findings);
}

/// A name in a finding text is cut to 127 bytes plus `…`.
#[test]
fn long_name_is_cut() {
    let mut b = Base::x4();
    let long = "A".repeat(300);
    b.page
        .push_str(" /Resources << /XObject << /Im0 10 0 R >> >>");
    b.extra = vec![stream(
        &format!("{} /Filter /{long}", common::IMAGE),
        "abcd",
    )];
    let report = b.report(Some(&X4));
    let text = &report
        .findings
        .iter()
        .find(|f| f.rule == "pdfx.filter.allowed")
        .unwrap_or_else(|| panic!("{:#?}", report.findings))
        .text;
    let shown = format!("/{}…", "A".repeat(127));
    assert!(text.contains(&shown), "{text}");
    assert!(!text.contains(&"A".repeat(128)), "{text}");
}

/// `pdfx.oc.order` past reference chains: the items of `/OCGs` and `/Order` are compared by the
/// object at the chain's end (ISO 32000-2 §7.3.10); an item whose chain loops lists the rule as
/// unchecked and gives no finding.
#[test]
fn order_reference_chains() {
    let unchecked = |report: &Report, rule: &str| -> Vec<String> {
        report
            .unchecked
            .iter()
            .filter(|u| u.rule == rule && u.cause == ifpdf_conform::Cause::File)
            .map(|u| u.reason.clone())
            .collect()
    };
    let order_findings =
        |report: &Report| report.findings.iter().filter(|f| f.rule == ORDER).count();
    let case = |from: &str, to: &str, link: &[&str]| {
        let mut m = layered();
        props(&mut m, from, to);
        m.extra.extend(link.iter().map(|body| body.to_string()));
        m.report(Some(&X4))
    };
    let order = "/Order [10 0 R 11 0 R 12 0 R]";
    let ocgs = "/OCGs [10 0 R 11 0 R 12 0 R]";
    // 1. An `/Order` item through a link to group 12.
    let report = case(order, "/Order [10 0 R 11 0 R 14 0 R]", &["12 0 R"]);
    assert_eq!(order_findings(&report), 0, "{:#?}", report.findings);
    assert!(
        unchecked(&report, ORDER).is_empty(),
        "{:#?}",
        report.unchecked
    );
    // 2. An `/OCGs` item through a link to group 12.
    let report = case(ocgs, "/OCGs [10 0 R 11 0 R 14 0 R]", &["12 0 R"]);
    assert_eq!(order_findings(&report), 0, "{:#?}", report.findings);
    assert!(
        unchecked(&report, ORDER).is_empty(),
        "{:#?}",
        report.unchecked
    );
    // 3. An `/Order` item whose chain loops.
    let report = case(
        order,
        "/Order [10 0 R 11 0 R 14 0 R]",
        &["15 0 R", "14 0 R"],
    );
    assert_eq!(order_findings(&report), 0, "{:#?}", report.findings);
    let reasons = unchecked(&report, ORDER);
    assert!(
        reasons.len() == 1 && reasons[0].contains("a reference chain that loops at object"),
        "{reasons:#?}"
    );
    // 4. An `/OCGs` item whose chain loops: `/Order` is not judged (it lacks group 11, which would
    // be a finding), the other two rules, which read no item, are judged.
    let mut m = layered();
    props(&mut m, ocgs, "/OCGs [10 0 R 11 0 R 14 0 R]");
    props(&mut m, order, "/Order [10 0 R]");
    m.extra.extend(["15 0 R", "14 0 R"].map(String::from));
    let report = m.report(Some(&X4));
    assert_eq!(order_findings(&report), 0, "{:#?}", report.findings);
    let reasons = unchecked(&report, ORDER);
    assert!(
        reasons.len() == 1 && reasons[0].contains("a reference chain that loops at object"),
        "{reasons:#?}"
    );
    for rule in [NAME, AS] {
        assert!(
            report.unchecked.iter().all(|u| u.rule != rule),
            "{rule}: {:#?}",
            report.unchecked
        );
    }
}
