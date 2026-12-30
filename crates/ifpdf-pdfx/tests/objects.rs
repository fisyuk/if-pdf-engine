//! The walk with the classes T41 and the stream and XObject rules of P3a. Pairs — Principle (a):
//! rules with an `error` in the mutation minus those of the base = E_r.
//!
use std::collections::BTreeSet;

use ifpdf_conform::{Cause, Level, Limits, Report, Status, Verdict};
use ifpdf_pdfx::{RULES, X1_2001, X1a2001, X4, X4p, old_variant};

mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;
use common::{
    Base, PAINTED, VeraCase, paint, painted, pattern2, report_bytes, stream, swap, trapped,
    verapdf_agrees, widget_gs,
};

const P3A: [&str; 7] = [
    "pdfx.external.opi",
    "pdfx.external.ref",
    "pdfx.external.filespec_ef",
    "pdfx.external.stream_f",
    "pdfx.filter.allowed",
    "pdfx.ps.xobject",
    "pdfx.image.alternates_default",
];
const FILTER: &str = "pdfx.filter.allowed";
const IMAGE: &str =
    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8";
const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 1 1]";
const LZW: &str = "/BitsPerComponent 8 /Filter /LZWDecode";

fn errors(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == Level::Error)
        .map(|f| f.rule)
        .collect()
}

fn diff(base: &Report, mutated: &Report) -> BTreeSet<&'static str> {
    errors(mutated).difference(&errors(base)).copied().collect()
}

/// Pair: E_r = rules with an `error` in the mutation minus the rules of the base.
#[track_caller]
fn pair(
    base: &Base,
    part: &'static ifpdf_conform::Part,
    expected: &[&str],
    mutate: impl Fn(&mut Base),
) {
    let before = base.report(Some(part));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(part));
    assert_eq!(
        diff(&before, &after),
        expected.iter().copied().collect(),
        "{:#?}\n{:#?}",
        after.findings,
        after.unchecked
    );
}

/// A base with a page: image 10 and form 13 in the resources, content 11, embedded file 12.
fn page() -> Base {
    let mut b = Base::x4();
    b.page
        .push_str(" /Resources << /XObject << /Im0 10 0 R /Fm0 13 0 R >> >> /Contents 11 0 R");
    b.extra = vec![
        stream(IMAGE, "abcd"),
        stream("", "q /Im0 Do /Fm0 Do Q"),
        stream("/Type /EmbeddedFile", ""),
        stream(FORM, ""),
    ];
    b
}

/// A base with widget 14 on the page: appearance 15 (a form), image 16 in its resources.
fn widget() -> Base {
    let mut b = page();
    b.page.push_str(" /Annots [14 0 R]");
    b.extra.extend([
        "<< /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /F 4 /AP << /N 15 0 R >> >>".to_string(),
        stream(
            &format!("{FORM} /Resources << /XObject << /X 16 0 R >> >>"),
            "",
        ),
        stream(IMAGE, "abcd"),
    ]);
    b
}

fn lzw(m: &mut Base, index: usize) {
    swap(&mut m.extra[index], "/BitsPerComponent 8", LZW);
}

fn p3a_findings(report: &Report) -> Vec<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| P3A.contains(&f.rule))
        .map(|f| f.rule)
        .collect()
}

#[test]
fn bases() {
    for (base, part) in [
        (Base::x4(), &X4),
        (Base::x4p(), &X4p),
        (page(), &X4),
        (widget(), &X4),
        (trapped(), &X4),
    ] {
        let report = base.report(Some(part));
        assert!(p3a_findings(&report).is_empty(), "{:#?}", report.findings);
        let not_implemented: BTreeSet<&str> = report
            .unchecked
            .iter()
            .filter(|u| u.reason.starts_with("not implemented"))
            .map(|u| u.rule)
            .collect();
        let expected: BTreeSet<&str> = RULES
            .iter()
            .filter(|(rule, _)| {
                matches!(rule.status, Status::NotImplemented { .. }) && rule.clause(part).is_some()
            })
            .map(|(rule, _)| rule.id)
            .collect();
        assert_eq!(not_implemented, expected);
        assert!(
            P3A.iter()
                .all(|rule| !report.unchecked.iter().any(|u| u.rule == *rule)),
            "{:#?}",
            report.unchecked
        );
    }
}

#[test]
fn pairs() {
    let b = page();
    let embedded = "<< /Type /Filespec /F (x) /EF << /F 12 0 R >> >>";
    pair(
        &b,
        &X4,
        &["pdfx.external.stream_f", "pdfx.external.filespec_ef"],
        |m| {
            swap(
                &mut m.extra[0],
                "/BitsPerComponent 8",
                "/BitsPerComponent 8 /F (x)",
            )
        },
    );
    pair(&b, &X4, &["pdfx.external.stream_f"], |m| {
        swap(
            &mut m.extra[0],
            "/BitsPerComponent 8",
            &format!("/BitsPerComponent 8 /F {embedded}"),
        )
    });
    let opi = format!("/OPI << /2.0 << /Type /OPI /Version 2 /F {embedded} >> >>");
    pair(&b, &X4, &["pdfx.external.opi"], |m| {
        swap(
            &mut m.extra[0],
            "/BitsPerComponent 8",
            &format!("/BitsPerComponent 8 {opi}"),
        )
    });
    pair(&b, &X4, &["pdfx.external.opi"], |m| {
        swap(
            &mut m.extra[3],
            "/BBox [0 0 1 1]",
            &format!("/BBox [0 0 1 1] {opi}"),
        )
    });
    pair(&b, &X4, &["pdfx.external.ref"], |m| {
        swap(
            &mut m.extra[3],
            "/BBox [0 0 1 1]",
            &format!("/BBox [0 0 1 1] /Ref << /F {embedded} /Page 0 >>"),
        )
    });
    pair(&b, &X4, &["pdfx.external.filespec_ef"], |m| {
        m.page.push_str(" /Annots [14 0 R]");
        m.extra.push(
            "<< /Type /Annot /Subtype /FileAttachment /Rect [0 0 0 0] /FS << /Type /Filespec /F (x) >> >>"
                .to_string(),
        );
    });
    pair(&b, &X4, &["pdfx.external.filespec_ef"], |m| {
        m.catalog
            .push_str(" /Names << /EmbeddedFiles << /Names [(a) (x)] >> >>")
    });
    pair(&b, &X4, &["pdfx.external.filespec_ef"], |m| {
        m.extra.push("<< /Type /Filespec /F (x) >>".to_string())
    });
    // Rollbacks 1, 8: filters.
    for part in [&X4, &X4p] {
        let mut base = page();
        if *part == X4p {
            base = Base::x4p();
            base.page = page().page;
            base.extra = page().extra;
        }
        pair(&base, part, &[FILTER], |m| lzw(m, 0));
    }
    for filter in [
        "[/FlateDecode /LZWDecode]",
        "/Crypt",
        "/Fl",
        "/Foo",
        "14 0 R",
    ] {
        pair(&b, &X4, &[FILTER], |m| {
            swap(
                &mut m.extra[0],
                "/BitsPerComponent 8",
                &format!("/BitsPerComponent 8 /Filter {filter}"),
            );
            m.extra.push("/LZWDecode".to_string());
        });
    }
    // `/Filter 5` is not a name: `unchecked` `File`, no finding.
    let mut number = b.clone();
    swap(
        &mut number.extra[0],
        "/BitsPerComponent 8",
        "/BitsPerComponent 8 /Filter 5",
    );
    let report = number.report(Some(&X4));
    assert_eq!(diff(&b.report(Some(&X4)), &report), BTreeSet::new());
    assert!(
        report
            .unchecked
            .iter()
            .any(|u| u.rule == FILTER && u.cause == Cause::File),
        "{:#?}",
        report.unchecked
    );
    // `/ObjStm` (a pair with `/AHx`, rollback 14). ifpdf-cos reads containers on opening and
    // accepts only `FlateDecode` without `/F` in them: `/AHx` and `/F` refuse to open with
    // `pdf.unsupported`, so an opened file has no violation of 6.7 and 6.8 in an `/ObjStm`;
    // rollback 14 is not observable.
    //
    let plain = report_bytes(b.objstm(&[5, 7], ""), Some(&X4), Limits::default());
    assert_eq!(plain.claims.len(), 1);
    assert!(p3a_findings(&plain).is_empty(), "{:#?}", plain.findings);
    for dict in [" /F (x)", " /Filter /AHx"] {
        let error = ifpdf_pdfx::check_bytes(
            ifpdf_model::Bytes::from(b.objstm(&[5, 7], dict)),
            &ifpdf_conform::Options {
                part: Some(&X4),
                limits: Limits::default(),
            },
        )
        .unwrap_err();
        assert!(
            format!("{error:?}").contains("pdf.unsupported"),
            "{error:?}"
        );
    }
    pair(&b, &X4, &["pdfx.ps.xobject"], |m| {
        swap(&mut m.extra[3], "/Subtype /Form", "/Subtype /PS")
    });
    pair(&b, &X4, &["pdfx.ps.xobject"], |m| {
        swap(
            &mut m.extra[3],
            "/BBox [0 0 1 1]",
            "/BBox [0 0 1 1] /Subtype2 /PS",
        )
    });
    for (value, expected) in [
        ("true", vec!["pdfx.image.alternates_default"]),
        ("false", vec![]),
    ] {
        pair(&b, &X4, &expected, |m| {
            swap(
                &mut m.extra[0],
                "/BitsPerComponent 8",
                &format!(
                    "/BitsPerComponent 8 /Alternates [<< /Image 14 0 R /DefaultForPrinting {value} >>]"
                ),
            );
            m.extra.push(stream(IMAGE, "abcd"));
        });
    }
    // Rollback 11: the `/URLs` of `DestOutputProfileRef` are exempt in X-4p, not in X-4.
    let urls = " /DestOutputProfileRef << /ProfileName (Profile) /CheckSum <00112233445566778899aabbccddeeff> \
                /ProfileCS (CMYK) /ICCVersion <02100000> /URLs [<< /FS /URL /F (http://example.org/profile.icc) >>] >>";
    pair(
        &b,
        &X4,
        &["pdfx.oi.profile_embedded", "pdfx.external.filespec_ef"],
        |m| m.intent.push_str(urls),
    );
}

#[test]
fn exemption() {
    let w = widget();
    // a. Only in the resources of a widget appearance from the page. Rollback 3.
    pair(&w, &X4, &[], |m| lzw(m, 6));
    // b. The same stream also in the resources of the page.
    let mut shared = w.clone();
    swap(&mut shared.page, "/Fm0 13 0 R", "/Fm0 13 0 R /Im1 16 0 R");
    pair(&shared, &X4, &[FILTER], |m| lzw(m, 6));
    // v. The TrapNet appearance on the page is printed. Rollback 7.
    let mut t = trapped();
    t.ap.push_str(" /Resources << /XObject << /X 10 0 R >> >>");
    t.extra = vec![stream(IMAGE, "abcd")];
    pair(&t, &X4, &[FILTER], |m| lzw(m, 0));
    // g. A widget only in /AcroForm /Fields.
    let mut fields = w.clone();
    swap(&mut fields.page, " /Annots [14 0 R]", "");
    fields.catalog.push_str(" /AcroForm << /Fields [14 0 R] >>");
    pair(&fields, &X4, &[], |m| lzw(m, 6));
    // d. In the resources of the appearance and in /AcroForm /DR. Rollback 6.
    let mut dr = w.clone();
    dr.catalog
        .push_str(" /AcroForm << /Fields [14 0 R] /DR << /XObject << /X 16 0 R >> >> >>");
    pair(&dr, &X4, &[FILTER], |m| lzw(m, 6));
    // e. An image only in the /Alternates of a printed one.
    let b = page();
    pair(&b, &X4, &[FILTER], |m| {
        swap(
            &mut m.extra[0],
            "/BitsPerComponent 8",
            "/BitsPerComponent 8 /Alternates [<< /Image 14 0 R >>]",
        );
        m.extra
            .push(stream(IMAGE, "abcd").replace("/BitsPerComponent 8", LZW));
    });
    // zh. A thumbnail. Rollback 5.
    pair(&b, &X4, &[FILTER], |m| {
        m.page.push_str(" /Thumb 14 0 R");
        m.extra
            .push(stream(IMAGE, "abcd").replace("/BitsPerComponent 8", LZW));
    });
    // z. An unreachable object. Rollback 4.
    pair(&b, &X4, &[FILTER], |m| {
        m.extra
            .push(stream(IMAGE, "abcd").replace("/BitsPerComponent 8", LZW))
    });
    // i. Mutation (b) in X-1a:2001 is `unchecked` 'landing P6'. A rule whose old variant is
    // written finds it (LZW is outside every old base, T23).
    let mut old = shared.clone();
    lzw(&mut old, 6);
    let report = old.report(Some(&X1a2001));
    assert_eq!(
        p3a_findings(&report),
        vec![FILTER],
        "{:#?}",
        report.findings
    );
    for (rule, _) in RULES.iter().filter(|(rule, _)| P3A.contains(&rule.id)) {
        if rule.clause(&X1a2001).is_some() && !old_variant(rule.id) {
            assert!(
                report
                    .unchecked
                    .iter()
                    .any(|u| u.rule == rule.id && u.reason.contains("P6")),
                "{}",
                rule.id
            );
        }
    }
    // The old parts exempt only colour, so `/OPI` of the image only in the Widget appearance is
    // found in X-1a:2001 and exempt in X-4. Rollback p6 1.
    let opi = |m: &mut Base| {
        swap(
            &mut m.extra[6],
            "/BitsPerComponent 8",
            "/BitsPerComponent 8 /OPI << /2.0 << /Type /OPI /Version 2 /F (x) >> >>",
        )
    };
    pair(&w, &X4, &[], opi);
    pair(&w, &X1a2001, &["pdfx.external.opi"], opi);
    // D2: the X-1 level allows `/OPI`; its OPI rules are not supported yet, so
    // `unchecked` `Engine`.
    let mut x1 = w.clone();
    opi(&mut x1);
    let report = x1.report(Some(&X1_2001));
    assert!(
        report
            .findings
            .iter()
            .all(|f| f.rule != "pdfx.external.opi")
            && report
                .unchecked
                .iter()
                .any(|u| u.rule == "pdfx.external.opi"
                    && u.reason == "X-1 OPI level: not supported yet"
                    && u.cause == Cause::Engine),
        "{:#?}\n{:#?}",
        report.findings,
        report.unchecked
    );
    let report = w.report(Some(&X1_2001));
    assert!(
        report
            .unchecked
            .iter()
            .all(|u| u.rule != "pdfx.external.opi")
    );
    // k. In the resources of the appearance of an unreachable widget. Rollback 4b.
    let mut orphan = w.clone();
    swap(&mut orphan.page, " /Annots [14 0 R]", "");
    pair(&orphan, &X4, &[FILTER], |m| lzw(m, 6));
    // l. LZW in the appearance itself; the appearance is also referenced by /Names /AP. Rollback
    // 6b.
    let mut named = w.clone();
    named
        .catalog
        .push_str(" /Names << /AP << /Names [(a) 15 0 R] >> >>");
    pair(&named, &X4, &[], |m| {
        swap(
            &mut m.extra[5],
            "/BBox [0 0 1 1]",
            "/BBox [0 0 1 1] /Filter /LZWDecode",
        )
    });
    // m. The appearance is also a form in the inherited /Resources of a /Pages node. Rollback 12.
    let mut inherited = w.clone();
    swap(
        &mut inherited.page,
        " /Resources << /XObject << /Im0 10 0 R /Fm0 13 0 R >> >>",
        "",
    );
    inherited
        .pages
        .push_str(" /Resources << /XObject << /Im0 10 0 R /Fm0 13 0 R /Fm1 15 0 R >> >>");
    pair(&inherited, &X4, &[FILTER], |m| {
        swap(
            &mut m.extra[5],
            "/BBox [0 0 1 1]",
            "/BBox [0 0 1 1] /Filter /LZWDecode",
        )
    });
}

const BROKEN: &str = "<< /Type /XObject /Subtype /Image /Width >>";

fn unchecked_all(report: &Report, text: &str) {
    for rule in P3A {
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.rule == rule && u.cause == Cause::File && u.reason.contains(text)),
            "{rule}: {:#?}",
            report.unchecked
        );
    }
}

#[test]
fn broken() {
    // a. A reference to a broken number from the page resources; LZW in the content and in the
    // unreachable one. Rollback 9.
    let mut b = page();
    swap(&mut b.page, "/Fm0 13 0 R", "/Fm0 13 0 R /B 14 0 R");
    swap(&mut b.extra[1], "<< ", "<< /Filter /LZWDecode ");
    b.extra.push(BROKEN.to_string());
    b.extra
        .push(stream(IMAGE, "abcd").replace("/BitsPerComponent 8", LZW));
    let report = b.report(Some(&X4));
    unchecked_all(&report, "objects not read");
    assert_ne!(report.verdict, Verdict::Conforms);
    let objects: Vec<u32> = report
        .findings
        .iter()
        .filter(|f| f.rule == FILTER)
        .filter_map(|f| f.place.object.map(|id| id.num))
        .collect();
    assert_eq!(objects, vec![11], "{:#?}", report.findings);
    // b. A broken object that nobody references: there is a finding for the unreachable one.
    // Rollback 9b.
    let mut orphan = page();
    orphan.extra.push(BROKEN.to_string());
    orphan
        .extra
        .push(stream(IMAGE, "abcd").replace("/BitsPerComponent 8", LZW));
    let report = orphan.report(Some(&X4));
    unchecked_all(&report, "objects not read");
    let objects: Vec<u32> = report
        .findings
        .iter()
        .filter(|f| f.rule == FILTER)
        .filter_map(|f| f.place.object.map(|id| id.num))
        .collect();
    assert_eq!(objects, vec![15], "{:#?}", report.findings);
}

#[test]
fn ceiling() {
    // 5. Rollback 10.
    let mut limits = Limits::default();
    limits.ceiling.items = 1;
    let report = report_bytes(page().bytes(), Some(&X4), limits);
    unchecked_all(&report, "over the walk cap");
}

#[test]
fn far_number() {
    // 5b. Number 10⁸ in its own xref subsection: the full check takes < 1 s, since the numbers are
    // enumerated by index keys in both the walk of P3a (rollback 13) and the rule `meta.unfiltered`
    // of P1b. A stream `/Type /Metadata` with `LZWDecode` is unreachable: the findings of both
    // rules are on it. The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one
    // wall-clock sample reached 1.22 s on the Windows CI machine `windows2`, where the whole test
    // binary took 20 s instead of 0.1 s (bundle top 8d695d2b18af, 2026-12-11); about 0.02 s at
    // idle. The check runs on the calling thread.
    let mut far = page();
    far.far = Some((
        100_000_000,
        stream("/Type /Metadata /Subtype /XML /Filter /LZWDecode", "a"),
    ));
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, report) = cpu_time::spent(|| far.report(Some(&X4)));
        last = Some(report);
        spent
    });
    assert!(elapsed.as_secs_f64() < 1.0, "{elapsed:?}");
    let report = last.expect("cpu_time::least takes at least one sample");
    let on_far: BTreeSet<&str> = report
        .findings
        .iter()
        .filter(|f| f.place.object.map(|id| id.num) == Some(100_000_000))
        .map(|f| f.rule)
        .collect();
    assert_eq!(
        on_far,
        BTreeSet::from(["pdfx.meta.unfiltered", FILTER]),
        "{:#?}",
        report.findings
    );
}

#[test]
fn deterministic_report() {
    let mut shared = widget();
    swap(&mut shared.page, "/Fm0 13 0 R", "/Fm0 13 0 R /Im1 16 0 R");
    lzw(&mut shared, 6);
    shared
        .extra
        .push("<< /Type /Filespec /F (x) >>".to_string());
    let json = || serde_json::to_string(&shared.report(None)).unwrap();
    let first = json();
    assert!(first.contains(FILTER));
    for _ in 0..8 {
        assert_eq!(json(), first);
    }
}

#[test]
fn deterministic_report_p3b() {
    // Mutations 3b (an ExtGState and an image of a widget appearance also in the page resources)
    // and of a type 2 pattern.
    let mut shared = widget_gs();
    shared
        .page
        .push_str(" /Resources << /ExtGState << /G0 12 0 R >> /XObject << /Im0 14 0 R >> >>");
    swap(
        &mut shared.extra[2],
        "/CA 1",
        "/CA 1 /TR /Identity /HT << /HalftoneType 1 /HalftoneName (x) >>",
    );
    swap(
        &mut shared.extra[4],
        "/BitsPerComponent 8",
        "/BitsPerComponent 8 /Intent /Bar",
    );
    let mut pattern = pattern2();
    swap(
        &mut pattern.extra[3],
        "/ExtGState << /CA 1 >>",
        "/ExtGState << /CA 1 /TR /Identity /BM /Foo >>",
    );
    for base in [shared, pattern] {
        let json = || serde_json::to_string(&base.report(None)).unwrap();
        let first = json();
        assert!(first.contains("pdfx.gs.transfer"));
        for _ in 0..8 {
            assert_eq!(json(), first);
        }
    }
}

const IMAGE_AT: &str = "/BitsPerComponent 8";
const FORM_AT: &str = "/BBox [0 0 1 1]";

/// Pairs of the P3a rules with veraPDF (check 8): the violation is in the printed content of the
/// page (image 10 and form 13 of the base `page()` are in the resources and `Do` in `/Contents`).
const VERA_CASES: [VeraCase; 9] = [
    // Row `pdfx.external.stream_f`: the test also forbids `FFilter`, `FDecodeParms`; the synthetic
    // one is `/F`.
    VeraCase {
        name: "stream_f",
        rule: "pdfx.external.stream_f",
        tests: &[("6.1.7.1", "3")],
        mutate: |b| swap(&mut b.extra[0], IMAGE_AT, "/BitsPerComponent 8 /F (x)"),
    },
    VeraCase {
        name: "opi_image",
        rule: "pdfx.external.opi",
        tests: &[("6.2.8", "2")],
        mutate: |b| {
            swap(
                &mut b.extra[0],
                IMAGE_AT,
                "/BitsPerComponent 8 /OPI << /2.0 << /Type /OPI /Version 2 \
                 /F << /Type /Filespec /F (x) /EF << /F 12 0 R >> >> >> >>",
            )
        },
    },
    // Row `pdfx.external.opi`: for a form, 6.2.9-1 has one test for `/OPI`, `Subtype2 /PS` and
    // `/PS`.
    VeraCase {
        name: "opi_form",
        rule: "pdfx.external.opi",
        tests: &[("6.2.9", "1")],
        mutate: |b| {
            swap(
                &mut b.extra[3],
                FORM_AT,
                "/BBox [0 0 1 1] /OPI << /2.0 << /Type /OPI /Version 2 \
                 /F << /Type /Filespec /F (x) /EF << /F 12 0 R >> >> >> >>",
            )
        },
    },
    VeraCase {
        name: "ref",
        rule: "pdfx.external.ref",
        tests: &[("6.2.9", "2")],
        mutate: |b| {
            swap(
                &mut b.extra[3],
                FORM_AT,
                "/BBox [0 0 1 1] /Ref << /F << /Type /Filespec /F (x) /EF << /F 12 0 R >> >> \
                 /Page 0 >>",
            )
        },
    },
    // Row `pdfx.filter.allowed`: the synthetics are `LZWDecode`, a name outside Table 3.5, `Crypt`
    // without `/Identity` (`/Name /StdCF`: with no `/DecodeParms` the name is `Identity` by
    // default, the veraPDF test lets such a `Crypt` pass).
    VeraCase {
        name: "lzw",
        rule: FILTER,
        tests: &[("6.1.7.2", "1")],
        mutate: |b| swap(&mut b.extra[0], IMAGE_AT, LZW),
    },
    VeraCase {
        name: "unknown_filter",
        rule: FILTER,
        tests: &[("6.1.7.2", "1")],
        mutate: |b| {
            swap(
                &mut b.extra[0],
                IMAGE_AT,
                "/BitsPerComponent 8 /Filter /Foo",
            )
        },
    },
    VeraCase {
        name: "crypt",
        rule: FILTER,
        tests: &[("6.1.7.2", "1")],
        mutate: |b| {
            swap(
                &mut b.extra[0],
                IMAGE_AT,
                "/BitsPerComponent 8 /Filter /Crypt /DecodeParms << /Name /StdCF >>",
            )
        },
    },
    VeraCase {
        name: "ps",
        rule: "pdfx.ps.xobject",
        tests: &[("6.2.9", "3")],
        mutate: |b| swap(&mut b.extra[3], "/Subtype /Form", "/Subtype /PS"),
    },
    // Row `pdfx.ps.xobject`: 6.2.9-1 is one test for `Subtype2 /PS`, `/PS` and the `/OPI` of a
    // form.
    VeraCase {
        name: "subtype2",
        rule: "pdfx.ps.xobject",
        tests: &[("6.2.9", "1")],
        mutate: |b| swap(&mut b.extra[3], FORM_AT, "/BBox [0 0 1 1] /Subtype2 /PS"),
    },
];

/// 8. Principle (d): synthetics of P3a (`common::verapdf_agrees`).
#[test]
fn verapdf_agrees_on_p3a_pairs() {
    verapdf_agrees("p3a", &page(), &VERA_CASES);
}

#[test]
fn shared_indirect() {
    // A shared indirect object with n holders is parsed once, so the full check takes < 1 s
    // (rollbacks 16–21); the findings are one per holder or place. The sizes are chosen so that a
    // rollback runs seconds, not hours, and without a rollback < 1 s with a margin.
    //
    let (a, n, m, u, k) = (8_000, 6_000, 6_000, 3_000, 2_000);
    let count =
        |report: &Report, rule: &str| report.findings.iter().filter(|f| f.rule == rule).count();
    let mut cases: Vec<(&str, Base, &str, usize)> = Vec::new();
    // R: a non-printed annotations with a shared `/AP` 15 out of a references to the form 16 with
    // LZW. The form is the appearance of non-printed ones only: no findings.
    let mut ap = page();
    ap.page.push_str(" /Annots 14 0 R");
    ap.extra.push(format!(
        "[{}]",
        "<< /Type /Annot /Subtype /Text /Rect [0 0 0 0] /AP 15 0 R >> ".repeat(a)
    ));
    let views: Vec<String> = (0..a).map(|i| format!("/k{i} 16 0 R")).collect();
    ap.extra.push(format!("<< /N << {} >> >>", views.join(" ")));
    ap.extra
        .push(stream(&format!("{FORM} /Filter /LZWDecode"), ""));
    cases.push(("ap", ap, FILTER, 0));
    // n streams with a shared `/Filter` 14 of n names, the last is LZW.
    let mut filter = page();
    filter
        .extra
        .push(format!("[{}/LZWDecode]", "/FlateDecode ".repeat(n - 1)));
    filter
        .extra
        .extend((0..n).map(|_| stream("/Filter 14 0 R", "")));
    cases.push(("filter", filter, FILTER, n));
    // m images with a shared `/Alternates` 14 of m alternates, the last is for printing.
    let mut alternates = page();
    alternates.extra.push(format!(
        "[{}<< /Image 10 0 R /DefaultForPrinting true >>]",
        "<< /Image 10 0 R >> ".repeat(m - 1)
    ));
    alternates
        .extra
        .extend((0..m).map(|_| stream(&format!("{IMAGE} /Alternates 14 0 R"), "abcd")));
    cases.push(("alternates", alternates, "pdfx.image.alternates_default", m));
    // u dictionaries with a shared `/DestOutputProfileRef` 14 of u `/URLs` strings.
    let mut urls = page();
    urls.extra
        .push(format!("<< /URLs [{}] >>", "(u) ".repeat(u)));
    urls.extra
        .extend((0..u).map(|_| "<< /DestOutputProfileRef 14 0 R >>".to_string()));
    cases.push(("urls", urls, "pdfx.external.filespec_ef", u));
    // `/EmbeddedFiles`: k nodes with shared `/Kids` 15 (all nodes) and `/Names` of k pairs.
    let mut names = page();
    swap(
        &mut names.catalog,
        "/Type /Catalog",
        "/Type /Catalog /Names << /EmbeddedFiles 14 0 R >>",
    );
    names.extra.push("<< /Kids 15 0 R >>".to_string());
    let kids: Vec<String> = (16..16 + k).map(|num| format!("{num} 0 R")).collect();
    names.extra.push(format!("[{}]", kids.join(" ")));
    names
        .extra
        .extend((0..k).map(|_| format!("<< /Kids 15 0 R /Names {} 0 R >>", 16 + k)));
    names.extra.push(format!("[{}]", "(a) (x) ".repeat(k)));
    cases.push(("names", names, "pdfx.external.filespec_ef", k));
    for (name, base, rule, expected) in cases {
        // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock
        // sample also measures the load of the machine. The check runs on the calling
        // thread.
        let mut last = None;
        let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
            let (spent, report) = cpu_time::spent(|| base.report(Some(&X4)));
            last = Some(report);
            spent
        });
        eprintln!("{name}: {elapsed:?}");
        assert!(elapsed.as_secs_f64() < 1.0, "{name}: {elapsed:?}");
        let report = last.expect("cpu_time::least takes at least one sample");
        assert_eq!(count(&report, rule), expected, "{name}");
    }
}

#[test]
fn deterministic_report_p3v() {
    // Boxes, annotations, `ViewerPreferences` and OC mutations.
    let mut b = Base::x4();
    b.page.push_str(
        " /ArtBox [10 10 602 782] /BleedBox [10.0004 10 602 782] /Annots [10 0 R 11 0 R]",
    );
    b.pages.push_str(" /CropBox [0 0 600 792]");
    swap(
        &mut b.catalog,
        "/Type /Catalog",
        "/Type /Catalog /ViewerPreferences << /ViewArea /CropBox /PrintClip (x) >> \
         /OCProperties << /OCGs [12 0 R 13 0 R] /D << /Order [12 0 R] /AS [] >> \
         /Configs [<< /Name (A) >> << /Name (A) >>] >>",
    );
    b.extra = vec![
        "<< /Type /Annot /Subtype /Link /Rect [100 100 200 200] >>".to_string(),
        "<< /Type /Annot /Subtype /Widget /Rect [0 100 10.0005 200] >>".to_string(),
        "<< /Type /OCG /Name (L0) >>".to_string(),
        "<< /Type /OCG /Name (L1) >>".to_string(),
    ];
    let json = || serde_json::to_string(&b.report(None)).unwrap();
    let first = json();
    for rule in [
        "pdfx.boxes.trim_xor_art",
        "pdfx.boxes.nesting",
        "pdfx.annot.outside",
        "pdfx.viewer_prefs",
        "pdfx.oc.name",
        "pdfx.oc.order",
        "pdfx.oc.as",
    ] {
        assert!(first.contains(rule), "{rule}: {first}");
    }
    for _ in 0..8 {
        assert_eq!(json(), first);
    }
}

#[test]
fn deterministic_report_p4() {
    // Content mutations of stage B (colour, operators, `ri`, inline images, limits).
    //
    let mut b = painted();
    swap(
        &mut b.page,
        "/ColorSpace << ",
        "/ColorSpace << /OI [/ICCBased 6 0 R] /R [/Separation /Red /DeviceRGB 11 0 R] \
         /N2 [/DeviceN [/Cyan /Other] /DeviceCMYK 12 0 R] ",
    );
    paint(
        &mut b,
        &format!(
            "{PAINTED} 1 0 0 rg 0 0 1 1 re f /OI cs 0 0 0 1 sc 0 0 1 1 re f \
             /R cs 1 sc 0 0 1 1 re f /N2 cs 1 1 sc 0 0 1 1 re f BX zz EX /Foo ri \
             [2147483648] 0 d BI /W 1 /H 1 /CS /G /BPC 8 /F /LZW ID 00 EI"
        ),
    );
    let json = || serde_json::to_string(&b.report(None)).unwrap();
    let first = json();
    for rule in [
        "pdfx.color.device_space",
        "pdfx.color.icc_same_as_oi",
        "pdfx.color.devicen_colorants",
        "pdfx.color.spot_name_confusing",
        "pdfx.content.unknown_operator",
        "pdfx.content.bx",
        "pdfx.intent",
        "pdfx.limits.integer",
        "pdfx.filter.allowed",
    ] {
        assert!(first.contains(rule), "{rule}: {first}");
    }
    for _ in 0..8 {
        assert_eq!(json(), first);
    }
}

#[test]
fn deterministic_report_p5() {
    // Font, name and JPX mutations of stage C — a non-embedded font shown, the colorant `/Spot`
    // spelled with raw bytes and not UTF-8, a JPX image with two `colr` boxes (`ifpdf-jpx`
    // fixture).
    let mut b = painted();
    b.page = b.page.replace("/Spot", "/Caf\u{e9}#C3#28");
    swap(
        &mut b.page,
        "/ExtGState",
        "/Font << /F0 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
         /XObject << /Im0 15 0 R >> /ExtGState",
    );
    paint(
        &mut b,
        &format!("{PAINTED} BT /F0 12 Tf (A) Tj ET q 1 0 0 1 0 0 cm /Im0 Do Q"),
    );
    let path = format!(
        "{}/../ifpdf-jpx/tests/fixtures/two_colr.jp2",
        env!("CARGO_MANIFEST_DIR")
    );
    let hex: String = std::fs::read(path)
        .unwrap()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        + ">";
    b.extra.push(stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceCMYK \
         /Filter [/ASCIIHexDecode /JPXDecode]",
        &hex,
    ));
    let json = || serde_json::to_string(&b.report(None)).unwrap();
    let first = json();
    for rule in [
        "pdfx.font.embedded",
        "pdfx.name.utf8",
        "pdfx.name.escaped",
        "pdfx.jpx.colr_count",
    ] {
        assert!(first.contains(rule), "{rule}: {first}");
    }
    for _ in 0..8 {
        assert_eq!(json(), first);
    }
}

/// Reference chains to the annotations of a page: a chained `/Annots` or item leads to the
/// object at the chain's end (ISO 32000-2 §7.3.10), so the TrapNet there is placed and its
/// appearance prints (the setting of `exemption` v).
#[test]
fn annots_reference_chains() {
    let mut t = trapped();
    t.ap.push_str(" /Resources << /XObject << /X 10 0 R >> >>");
    t.extra = vec![stream(IMAGE, "abcd")];
    // 1. The page /Annots read one link deep.
    let mut m = t.clone();
    swap(&mut m.page, "/Annots [8 0 R]", "/Annots 11 0 R");
    m.extra
        .extend(["12 0 R".to_string(), "[8 0 R]".to_string()]);
    pair(&m, &X4, &[FILTER], |m| lzw(m, 0));
    // 2. An /Annots item read one link deep.
    let mut m = t.clone();
    swap(&mut m.page, "/Annots [8 0 R]", "/Annots [11 0 R]");
    m.extra.push("8 0 R".to_string());
    pair(&m, &X4, &[FILTER], |m| lzw(m, 0));
    // 3. A direct TrapNet in a chained /Annots: the list at the chain's end is its holder.
    let mut m = t.clone();
    swap(&mut m.page, "/Annots [8 0 R]", "/Annots 11 0 R");
    m.extra
        .extend(["12 0 R".to_string(), format!("[<< {} >>]", t.trapnet)]);
    pair(&m, &X4, &[FILTER], |m| lzw(m, 0));
}

/// The findings of `rule`: object number, key and text.
fn findings_of(report: &Report, rule: &str) -> Vec<(u32, Option<String>, String)> {
    report
        .findings
        .iter()
        .filter(|f| f.rule == rule)
        .map(|f| {
            let object = f.place.object.map_or(0, |id| id.num);
            (object, f.place.key.clone(), f.text.clone())
        })
        .collect()
}

/// Every walk rule of P3a is `unchecked` `File` with a reason that holds `text` (as
/// [`unchecked_all`], the panic at the caller's row).
#[track_caller]
fn walk_unchecked(report: &Report, text: &str) {
    for rule in P3A {
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.rule == rule && u.cause == Cause::File && u.reason.contains(text)),
            "{rule}: {:#?}",
            report.unchecked
        );
    }
}

/// A row of `place_value_reference_chains`: `fill` writes a place whose value is object `end`,
/// given by the reference `fill` gets: `end` itself, or a link added as the last object, whose
/// value is `end 0 R` (a chain, ISO 32000-2 §7.3.10). Both give the same findings of `rule`, all
/// at `holder` (`None`: no finding).
#[track_caller]
fn past_chain(
    base: &Base,
    part: &'static ifpdf_conform::Part,
    rule: &str,
    end: u32,
    holder: Option<u32>,
    fill: impl Fn(&mut Base, &str),
) {
    let mut probe = base.clone();
    fill(&mut probe, "0 0 R");
    let link = 10 + probe.extra.len();
    let report = |reference: String, value: String| {
        let mut m = base.clone();
        fill(&mut m, &reference);
        m.extra.push(value);
        m.report(Some(part))
    };
    let direct = findings_of(&report(format!("{end} 0 R"), "null".into()), rule);
    let chained = findings_of(&report(format!("{link} 0 R"), format!("{end} 0 R")), rule);
    assert_eq!(chained, direct, "{rule}");
    match holder {
        Some(holder) => assert!(
            !direct.is_empty() && direct.iter().all(|(object, ..)| *object == holder),
            "{rule}: {direct:#?}"
        ),
        None => assert!(direct.is_empty(), "{rule}: {direct:#?}"),
    }
}

/// Place values past reference chains: every reference a rule follows after the walk leads to
/// the object at the chain's end (ISO 32000-2 §7.3.10), the holder of a finding there; a chain
/// that loops is an object that cannot be read. Rows by the site of D1.
#[test]
fn place_value_reference_chains() {
    let b = page();
    let ef = "pdfx.external.filespec_ef";
    let image = |m: &mut Base, add: &str| {
        swap(
            &mut m.extra[0],
            "/BitsPerComponent 8",
            &format!("/BitsPerComponent 8 {add}"),
        )
    };
    // 1. S1, `Pass::deref`: the `/Names` array of the `/EmbeddedFiles` tree.
    past_chain(&b, &X4, ef, 14, Some(14), |m, r| {
        m.catalog
            .push_str(&format!(" /Names << /EmbeddedFiles << /Names {r} >> >>"));
        m.extra.push("[(a) (x)]".into());
    });
    // 2. S2, `Resolve::spec`: the `/FS` of a FileAttachment.
    past_chain(&b, &X4, ef, 15, Some(15), |m, r| {
        m.page.push_str(" /Annots [14 0 R]");
        m.extra.extend([
            format!("<< /Type /Annot /Subtype /FileAttachment /Rect [0 0 0 0] /FS {r} >>"),
            "<< /F (x) >>".into(),
        ]);
    });
    // 3. S3, `Resolve::filter`: an image `/Filter`.
    past_chain(&b, &X4, FILTER, 14, Some(10), |m, r| {
        image(m, &format!("/Filter {r}"));
        m.extra.push("/LZWDecode".into());
    });
    // 4. S4, `filter_seen`: an item of a `/Filter` array.
    past_chain(&b, &X4, FILTER, 14, Some(10), |m, r| {
        image(m, &format!("/Filter [{r}]"));
        m.extra.push("/LZWDecode".into());
    });
    // 5. S5, `Resolve::alternates`: an image `/Alternates`.
    past_chain(
        &b,
        &X4,
        "pdfx.image.alternates_default",
        14,
        Some(10),
        |m, r| {
            image(m, &format!("/Alternates {r}"));
            m.extra.extend([
                "[<< /Image 15 0 R /DefaultForPrinting true >>]".into(),
                stream(IMAGE, "abcd"),
            ]);
        },
    );
    // 10. S10, the X-4p exemptions: a `/URLs` item of `DestOutputProfileRef` stays exempt.
    let mut x4p = Base::x4p();
    x4p.page = b.page.clone();
    x4p.extra = b.extra.clone();
    past_chain(&x4p, &X4p, ef, 14, None, |m, r| {
        swap(
            &mut m.intent,
            "/URLs [<< /FS /URL /F (http://example.org/profile.icc) >>]",
            &format!("/URLs [{r}]"),
        );
        m.extra
            .push("<< /FS /URL /F (http://example.org/profile.icc) >>".into());
    });
    // 12. S12, R: the appearance of a widget, also named in `/AcroForm /DR`, stays exempt; a link
    // is no level of an appearance, at `/AP /N` and inside an indirect `/AP` dictionary.
    let mut w = widget();
    swap(
        &mut w.extra[5],
        "/BBox [0 0 1 1]",
        "/BBox [0 0 1 1] /Filter /LZWDecode",
    );
    w.catalog
        .push_str(" /AcroForm << /Fields [14 0 R] /DR << /XObject << /X 15 0 R >> >> >>");
    past_chain(&w, &X4, FILTER, 15, None, |m, r| {
        swap(
            &mut m.extra[4],
            "/AP << /N 15 0 R >>",
            &format!("/AP << /N {r} >>"),
        );
    });
    past_chain(&w, &X4, FILTER, 15, None, |m, r| {
        swap(&mut m.extra[4], "/AP << /N 15 0 R >>", "/AP 17 0 R");
        m.extra.push(format!("<< /N {r} >>"));
    });
    // 13. S13: a chain that loops, from the page's `/XObject`, is an object that cannot be read.
    let mut looped = b.clone();
    swap(&mut looped.page, "/Fm0 13 0 R", "/Fm0 13 0 R /L 14 0 R");
    looped.extra.extend(["15 0 R".into(), "14 0 R".into()]);
    let report = looped.report(Some(&X4));
    walk_unchecked(&report, "objects not read: 2 (first: 14 0, 15 0)");
    walk_unchecked(&report, "a reference chain loops");
    // 14. S14: a link to an undefined object is null: the report is that of the entry absent.
    let mut absent = b.clone();
    absent.extra.push("99 0 R".into());
    let mut undefined = absent.clone();
    swap(&mut undefined.page, "/Fm0 13 0 R", "/Fm0 13 0 R /L 14 0 R");
    let report = undefined.report(Some(&X4));
    assert!(
        report.unchecked.iter().all(|u| !P3A.contains(&u.rule)),
        "{:#?}",
        report.unchecked
    );
    let shown = |report: &Report| format!("{:?}", (&report.findings, &report.unchecked));
    assert_eq!(shown(&report), shown(&absent.report(Some(&X4))));
    // 15. S15: a link to an object whose read fails: the text of the direct reference.
    let mut broken = b.clone();
    swap(&mut broken.extra[1], "<< ", "<< /Filter /LZWDecode ");
    broken.extra.extend([
        BROKEN.to_string(),
        stream(IMAGE, "abcd").replace("/BitsPerComponent 8", LZW),
    ]);
    let walk = |report: &Report| -> Vec<String> {
        report
            .unchecked
            .iter()
            .filter(|u| P3A.contains(&u.rule))
            .map(|u| u.reason.clone())
            .collect()
    };
    let run = |key: &str, link: &str| {
        let mut m = broken.clone();
        swap(&mut m.page, "/Fm0 13 0 R", &format!("/Fm0 13 0 R /B {key}"));
        m.extra.push(link.to_string());
        m.report(Some(&X4))
    };
    let chained = run("16 0 R", "14 0 R");
    assert_eq!(walk(&chained), walk(&run("14 0 R", "null")));
    walk_unchecked(&chained, "objects not read: 1 (first: 14 0)");
}

/// The check of a page tree with a skipped `/Kids` item (the `kids_n_mid` shape: a `null` between
/// two pages), which the default reading reads, runs the rules on the pages found and lists the
/// mechanism rule `conform.page_tree` unchecked: the verdict is never a pass (the base gives no
/// error finding, so `Undetermined`).
#[test]
fn check_lists_a_tree_with_null_kids_unchecked() {
    let mut b = Base::x4();
    let second = 10 + b.extra.len();
    b.extra.push(format!("<< {} >>", b.page));
    b.pages = format!("/Type /Pages /Count 2 /Kids [3 0 R null {second} 0 R]");
    let report = ifpdf_pdfx::check_bytes(
        ifpdf_model::Bytes::from(b.bytes()),
        &ifpdf_conform::Options {
            part: Some(&X4),
            limits: Limits::default(),
        },
    )
    .expect("checks");
    assert_eq!(
        report.verdict,
        Verdict::Undetermined,
        "{:?}",
        report.findings
    );
    let tree: Vec<_> = report
        .unchecked
        .iter()
        .filter(|unchecked| unchecked.rule == ifpdf_conform::PAGE_TREE_RULE)
        .map(|unchecked| (unchecked.cause, unchecked.reason.as_str()))
        .collect();
    assert_eq!(
        tree,
        [(
            Cause::File,
            "page tree: node 2 0 holds 1 skipped /Kids items: the rules read the pages found"
        )]
    );
}

/// A page tree another reader can read other pages from keeps the claim off with a reason that
/// names the call that mends it; after the call the same file is claimed.
#[test]
fn a_page_tree_to_mend_keeps_the_claim_off() {
    let target = ifpdf_pdfx::PdfxTarget {
        mode: ifpdf_pdfx::Mode::X4,
        policy: ifpdf_pdfx::Policy::Keep,
        output_intent: None,
        date: None,
        title: None,
        trapped: None,
        fonts: None,
        flatten: None,
    };
    let mut b = Base::x4();
    b.pages = b.pages.replace("/Count 1", "/Count 2");
    let bytes = ifpdf_model::Bytes::from(b.bytes());
    let open = || {
        ifpdf_model::Document::open(bytes.clone(), &ifpdf_model::Limits::default()).expect("opens")
    };
    let mut doc = open();
    let converted = ifpdf_pdfx::convert(&mut doc, &target, &Limits::default()).expect("converts");
    assert!(!converted.claimable);
    assert!(
        converted.kept.iter().any(|item| {
            item.rule == ifpdf_conform::PAGE_TREE_RULE && item.reason.contains("drop_null_kids")
        }),
        "{:?}",
        converted.kept
    );
    let mut doc = open();
    doc.drop_null_kids().expect("mends");
    let converted = ifpdf_pdfx::convert(&mut doc, &target, &Limits::default()).expect("converts");
    assert!(converted.claimable, "{:?}", converted.kept);
    ifpdf_pdfx::write(&mut doc, &converted, &Limits::default()).expect("writes");
}
