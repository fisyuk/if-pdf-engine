//! ExtGState, halftones and intents of P3b: 15930-7 §6.13, 6.20, 6.23 on the walk of P3a. Pairs —
//! Principle (a): rules with an `error` in the mutation minus those of the base = E_r.
//!
use std::collections::BTreeSet;

use ifpdf_conform::{Cause, Level, Limits, Report, Status, Verdict};
use ifpdf_pdfx::{RULES, X1a2001, X4, X4p, old_variant};

mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;
use common::{
    Base, TONE, VeraCase, gs, gstate, pattern2, report_bytes, stream, swap, trapped,
    verapdf_agrees, widget_gs,
};

const TRANSFER: &str = "pdfx.gs.transfer";
const HALFTONE: &str = "pdfx.gs.halftone";
const BLEND: &str = "pdfx.gs.blend_mode";
const INTENT: &str = "pdfx.intent";
const ACTIONS: &str = "pdfx.actions";
const PRESENTATIONS: &str = "pdfx.presentations";
const XFA: &str = "pdfx.xfa";
/// Rules of P3b on the walk (without `xfa`: it builds no walk).
const WALKED: [&str; 6] = [TRANSFER, HALFTONE, BLEND, INTENT, ACTIONS, PRESENTATIONS];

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
fn pair(
    base: &Base,
    part: &'static ifpdf_conform::Part,
    expected: &[&str],
    mutate: impl Fn(&mut Base),
) -> Report {
    let before = base.report(Some(part));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(part));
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

fn objects(report: &Report, rule: &str) -> Vec<u32> {
    report
        .findings
        .iter()
        .filter(|f| f.rule == rule)
        .filter_map(|f| f.place.object.map(|id| id.num))
        .collect()
}

/// A type 5 halftone in `/HT` of ExtGState 10: `/Default` is type 1, `components` are the other
/// keys.
fn five(default: &str, components: &str) -> String {
    format!("/HT << /HalftoneType 5 /Default << {TONE}{default} >> {components} >>")
}

const TF: &str = " /TransferFunction /Identity";

/// A mutation of the base with a parameter (halftone `/HalftoneName`).
type Mutation = fn(&mut Base, &str);

#[test]
fn bases() {
    // 1. No findings of P3b; 'not implemented' is exactly the rules with status `NotImplemented`;
    //    `intent` has 'landing P4'.
    for (base, part) in [
        (Base::x4(), &X4),
        (Base::x4p(), &X4p),
        (gs(), &X4),
        (widget_gs(), &X4),
        (pattern2(), &X4),
        (trapped(), &X4),
    ] {
        let report = base.report(Some(part));
        let p3b: Vec<_> = report
            .findings
            .iter()
            .filter(|f| WALKED.contains(&f.rule) || f.rule == XFA)
            .collect();
        assert!(p3b.is_empty(), "{p3b:#?}");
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
        let p3b_unchecked: Vec<_> = report
            .unchecked
            .iter()
            .filter(|u| WALKED.contains(&u.rule) || u.rule == XFA)
            .collect();
        // The `ri` and inline image `unchecked` ("landing P4") is gone since P4.
        assert!(p3b_unchecked.is_empty(), "{p3b_unchecked:#?}");
    }
}

#[test]
fn transfer() {
    let b = gs();
    // 2. Rollback 1 (`/TR2 /Default`), rollback 17 (a reference to `null`).
    pair(&b, &X4, &[TRANSFER], |m| gstate(m, "/TR /Identity"));
    pair(&b, &X4, &[TRANSFER], |m| gstate(m, "/HTP [0 0]"));
    pair(&b, &X4, &[TRANSFER], |m| gstate(m, "/TR2 /Identity"));
    pair(&b, &X4, &[], |m| gstate(m, "/TR2 /Default"));
    pair(&b, &X4, &[], |m| gstate(m, "/TR 99 0 R"));
    pair(&b, &X4, &[], |m| {
        gstate(m, "/HTP 13 0 R");
        m.extra.push("null".to_string());
    });
    // An indirect `/ExtGState` with a direct and an indirect ExtGState with `/TR`: two findings.
    // Rollback 7.
    let mut map = gs();
    swap(
        &mut map.page,
        "/ExtGState << /G0 10 0 R >>",
        "/ExtGState 13 0 R",
    );
    map.extra
        .push("<< /G0 10 0 R /G1 << /CA 1 >> >>".to_string());
    let report = pair(&map, &X4, &[TRANSFER], |m| {
        gstate(m, "/TR /Identity");
        swap(
            &mut m.extra[3],
            "/G1 << /CA 1 >>",
            "/G1 << /CA 1 /TR /Identity >>",
        );
    });
    assert_eq!(
        objects(&report, TRANSFER),
        vec![10, 13],
        "{:#?}",
        report.findings
    );
    // ExtGState by place, not by keys: `/TR` of a soft mask, `/TR` outside resources. Rollback 6.
    pair(&b, &X4, &[], |m| {
        m.extra
            .push("<< /S /Luminosity /TR /Identity >>".to_string())
    });
}

#[test]
fn halftone() {
    let b = gs();
    // 2. Type and name. Rollback 9 (components of type 5).
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, "/HT << /HalftoneType 6 >>")
    });
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &format!("/HT << {TONE} /HalftoneName (x) >>"))
    });
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &five("", "/Cyan << /HalftoneType 10 >>"))
    });
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, "/HT << /Frequency 60 >>")
    });
    // A real number is not 'not a name'.
    let report = pair(&b, &X4, &[HALFTONE], |m| {
        gstate(
            m,
            "/HT << /HalftoneType 1.0 /Frequency 60 /Angle 0 /SpotFunction /Round >>",
        )
    });
    let texts: Vec<&str> = report
        .findings
        .iter()
        .filter(|f| f.rule == HALFTONE)
        .map(|f| f.text.as_str())
        .collect();
    assert!(
        texts
            .iter()
            .all(|text| text.contains("not the integer 1 or 5")),
        "{texts:?}"
    );
    pair(&b, &X4, &[], |m| gstate(m, "/HT /Default"));
    // `/TransferFunction` (T12, p. 476). Rollback 8.
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &format!("/HT << {TONE}{TF} >>"))
    });
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &five("", &format!("/Cyan << {TONE}{TF} >>")))
    });
    pair(&b, &X4, &[HALFTONE], |m| gstate(m, &five(TF, "")));
    let report = pair(&b, &X4, &[HALFTONE], |m| {
        gstate(m, &five("", "/Spot1 13 0 R /Cyan 13 0 R"));
        m.extra.push(format!("<< {TONE}{TF} >>"));
    });
    assert_eq!(
        objects(&report, HALFTONE),
        vec![13],
        "{:#?}",
        report.findings
    );
    pair(&b, &X4, &[], |m| {
        gstate(m, &five("", &format!("/Spot1 << {TONE}{TF} >>")))
    });
    pair(&b, &X4, &[], |m| {
        gstate(m, &five(TF, &format!("/Spot1 << {TONE} >>")))
    });
    pair(&b, &X4, &[], |m| {
        gstate(m, &five(TF, ""));
        swap(
            &mut m.page,
            "/XObject",
            "/ColorSpace << /CS0 13 0 R >> /XObject",
        );
        m.extra.push(
            "[/Separation /Spot2 /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>]"
                .to_string(),
        );
    });
}

#[test]
fn halftone_without_space() {
    // 2. Without `GTS_PDFX`: the key of the primary colourant is not decided (T43). Rollback 13.
    let mut b = gs();
    swap(&mut b.catalog, " /OutputIntents [5 0 R]", "");
    let unknown = |report: &Report| {
        report.unchecked.iter().any(|u| {
            u.rule == HALFTONE
                && u.cause == Cause::File
                && u.reason.starts_with("no GTS_PDFX intent")
        })
    };
    let report = pair(&b, &X4, &[], |m| {
        gstate(m, &five("", &format!("/Cyan << {TONE}{TF} >>")))
    });
    assert!(unknown(&report), "{:#?}", report.unchecked);
    let report = pair(&b, &X4, &[], |m| {
        gstate(m, &five("", &format!("/Spot1 << {TONE}{TF} >>")))
    });
    assert!(!unknown(&report), "{:#?}", report.unchecked);
    pair(&b, &X4, &[HALFTONE], |m| {
        gstate(
            m,
            &five("", &format!("/Cyan << {TONE}{TF} /HalftoneName (x) >>")),
        )
    });
    // X-4p: the space is `/ProfileCS (CMYK)` (15930-7 Annex A.2).
    let mut p = Base::x4p();
    p.page = gs().page;
    p.extra = gs().extra;
    pair(&p, &X4p, &[HALFTONE], |m| {
        gstate(m, &five("", &format!("/Cyan << {TONE}{TF} >>")))
    });
}

#[test]
fn blend_mode() {
    let b = gs();
    // 2. Rollback 10 (`Compatible`), rollback 11 (an array).
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM /Foo"));
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM [/Multiply /Foo]"));
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM 7"));
    pair(&b, &X4, &[BLEND], |m| {
        gstate(m, "/BM 13 0 R");
        m.extra.push("/Foo".to_string());
    });
    pair(&b, &X4, &[], |m| gstate(m, "/BM /Compatible"));
    pair(&b, &X4, &[], |m| gstate(m, "/BM [/Luminosity /Normal]"));
    // An element that is not a name in the middle of an array and as the last one.
    //
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM [/Normal 5 /Normal]"));
    pair(&b, &X4, &[BLEND], |m| gstate(m, "/BM [/Normal null]"));
}

#[test]
fn intent() {
    let b = gs();
    // 2.
    pair(&b, &X4, &[INTENT], |m| gstate(m, "/RI /Foo"));
    pair(&b, &X4, &[INTENT], |m| {
        swap(
            &mut m.extra[2],
            "/BitsPerComponent 8",
            "/BitsPerComponent 8 /Intent /Bar",
        )
    });
    pair(&b, &X4, &[], |m| gstate(m, "/RI /Perceptual"));
    pair(&b, &X4, &[], |m| {
        swap(
            &mut m.catalog,
            "/Type /Catalog",
            "/Type /Catalog /OCProperties << /OCGs [13 0 R] /D << /Name (D) /Order [13 0 R] >> >>",
        );
        m.extra
            .push("<< /Type /OCG /Name (L) /Intent /View >>".to_string());
    });
    pair(&b, &X4, &[], |m| {
        m.extra.push(
            "<< /Type /Annot /Subtype /Widget /FT /Btn /Rect [0 0 0 0] /MK << /RI 12 0 R >> >>"
                .to_string(),
        );
    });
    pair(&b, &X4, &[], |m| {
        m.extra.push(
            "<< /Type /Annot /Subtype /Square /Rect [0 0 0 0] /BM /Foo /RI /Foo >>".to_string(),
        );
    });
}

#[test]
fn pattern_type_2() {
    // 2. `/ExtGState` of a type 2 pattern is an ExtGState itself (Table 4.26). Rollback 12.
    let b = pattern2();
    let at = "/ExtGState << /CA 1 >>";
    pair(&b, &X4, &[TRANSFER], |m| {
        swap(&mut m.extra[3], at, "/ExtGState << /CA 1 /TR /Identity >>")
    });
    pair(&b, &X4, &[BLEND], |m| {
        swap(&mut m.extra[3], at, "/ExtGState << /CA 1 /BM /Foo >>")
    });
    pair(&b, &X4, &[], |m| {
        swap(
            &mut m.extra[3],
            at,
            "/ExtGState << /CA 1 /SMask << /S /Luminosity /G 15 0 R /TR /Identity >> >>",
        );
        m.extra.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency >>",
            "",
        ));
    });
}

#[test]
fn exemption() {
    // 3. Exemption 6.2: an ExtGState with `/TR`, a halftone with `/HalftoneName`, an image with
    //    `/Intent /Bar`.
    let named = format!("/HT << {TONE} /HalftoneName (x) >>");
    let w = widget_gs();
    let cases: [(&str, Mutation); 3] = [
        (TRANSFER, |m, _| {
            swap(&mut m.extra[2], "/CA 1", "/CA 1 /TR /Identity")
        }),
        (HALFTONE, |m, named| {
            swap(&mut m.extra[2], "/CA 1", &format!("/CA 1 {named}"))
        }),
        (INTENT, |m, _| {
            swap(
                &mut m.extra[4],
                "/BitsPerComponent 8",
                "/BitsPerComponent 8 /Intent /Bar",
            )
        }),
    ];
    let mut shared = w.clone();
    shared
        .page
        .push_str(" /Resources << /ExtGState << /G0 12 0 R >> /XObject << /Im0 14 0 R >> >>");
    for (rule, mutate) in cases {
        // a. Only in the resources of a widget appearance from the page. Rollback 3.
        pair(&w, &X4, &[], |m| mutate(m, &named));
        // b. And in the resources of the page.
        pair(&shared, &X4, &[rule], |m| mutate(m, &named));
        // d. (b) in X-1a:2001: 'landing P6', no findings of P3b. A rule whose old variant is
        // written finds it in X-1a:2001 (T2: only colour is exempt).
        let mut old = shared.clone();
        mutate(&mut old, &named);
        let report = old.report(Some(&X1a2001));
        assert!(
            report
                .findings
                .iter()
                .all(|f| !WALKED.contains(&f.rule) || (f.rule == rule && old_variant(rule))),
            "{:#?}",
            report.findings
        );
        if old_variant(rule) {
            assert!(
                report.findings.iter().any(|f| f.rule == rule),
                "{:#?}",
                report.findings
            );
        } else if rule != INTENT {
            assert!(
                report
                    .unchecked
                    .iter()
                    .any(|u| u.rule == rule && u.reason.contains("part P6")),
                "{:#?}",
                report.unchecked
            );
        }
    }
    // v. Resources of the TrapNet appearance are printed.
    let mut t = trapped();
    t.ap.push_str(" /Resources << /ExtGState << /G0 10 0 R >> >>");
    t.extra = vec!["<< /Type /ExtGState /CA 1 >>".to_string()];
    pair(&t, &X4, &[TRANSFER], |m| {
        swap(&mut m.extra[0], "/CA 1", "/CA 1 /TR /Identity")
    });
    // g. An unreachable `/Type /ExtGState` with a halftone `/HalftoneName`. Rollback 4.
    pair(&gs(), &X4, &[HALFTONE], |m| {
        m.extra.push(format!("<< /Type /ExtGState {named} >>"));
    });
}

const BROKEN: &str = "<< /Type /XObject /Subtype /Image /Width >>";

fn unchecked_walked(report: &Report, text: &str) {
    for rule in WALKED {
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.rule == rule && u.cause == Cause::File && u.reason.contains(text)),
            "{rule}: {:#?}",
            report.unchecked
        );
    }
    assert!(
        report.unchecked.iter().all(|u| u.rule != XFA),
        "{:#?}",
        report.unchecked
    );
}

#[test]
fn broken() {
    // 4a. A broken number from the page resources. Rollback 16.
    let mut b = gs();
    swap(&mut b.page, "/Im0 12 0 R", "/Im0 12 0 R /B 13 0 R");
    swap(&mut b.page, " /Contents", " /Annots [15 0 R] /Contents");
    gstate(&mut b, &format!("/TR /Identity {}", five(TF, "")));
    b.extra.push(BROKEN.to_string());
    b.extra
        .push("<< /Type /ExtGState /TR /Identity >>".to_string());
    b.extra.push(
        "<< /Type /Annot /Subtype /Link /Rect [0 0 0 0] /A << /S /URI /URI (http://x) >> >>"
            .to_string(),
    );
    let report = b.report(Some(&X4));
    unchecked_walked(&report, "objects not read");
    assert_ne!(report.verdict, Verdict::Conforms);
    assert_eq!(
        objects(&report, TRANSFER),
        vec![10],
        "{:#?}",
        report.findings
    );
    assert_eq!(count(&report, HALFTONE), 0, "{:#?}", report.findings);
    assert_eq!(
        objects(&report, ACTIONS),
        vec![15],
        "{:#?}",
        report.findings
    );
    // b. A broken object with no references to it: there is a finding for the unreachable one.
    let mut orphan = gs();
    orphan.extra.push(BROKEN.to_string());
    orphan
        .extra
        .push("<< /Type /ExtGState /TR /Identity >>".to_string());
    let report = orphan.report(Some(&X4));
    unchecked_walked(&report, "objects not read");
    assert_eq!(
        objects(&report, TRANSFER),
        vec![14],
        "{:#?}",
        report.findings
    );
}

#[test]
fn ceiling() {
    // 4v.
    let mut limits = Limits::default();
    limits.ceiling.items = 1;
    let report = report_bytes(gs().bytes(), Some(&X4), limits);
    unchecked_walked(&report, "over the walk cap");
}

#[test]
fn shared_indirect() {
    // 5. A shared indirect object with s holders: one finding per object (rollback 15: that it is
    //    parsed once is checked by the unit test of `walk.rs`).
    let s = 3_000;
    // An indirect `/ExtGState` 14 in s forms; in it an ExtGState with `/TR`.
    let mut forms = gs();
    let names: Vec<String> = (0..s).map(|i| format!("/F{i} {} 0 R", 15 + i)).collect();
    swap(
        &mut forms.page,
        "/Im0 12 0 R",
        &format!("/Im0 12 0 R {}", names.join(" ")),
    );
    forms.extra.push("null".to_string());
    forms
        .extra
        .push("<< /G0 << /TR /Identity >> >>".to_string());
    forms.extra.extend((0..s).map(|_| {
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /ExtGState 14 0 R >>",
            "",
        )
    }));
    let report = forms.report(Some(&X4));
    assert_eq!(
        objects(&report, TRANSFER),
        vec![14],
        "{:#?}",
        report.findings
    );
    // `/BM` 13 in s ExtGStates: a finding on each ExtGState.
    let mut blend = gs();
    let names: Vec<String> = (0..s)
        .map(|i| format!("/G{} {} 0 R", i + 1, 14 + i))
        .collect();
    swap(
        &mut blend.page,
        "/G0 10 0 R",
        &format!("/G0 10 0 R {}", names.join(" ")),
    );
    blend.extra.push("/Foo".to_string());
    blend
        .extra
        .extend((0..s).map(|_| "<< /BM 13 0 R >>".to_string()));
    let report = blend.report(Some(&X4));
    assert_eq!(count(&report, BLEND), s, "{:#?}", report.unchecked);
    // Component 13 in s type 5 halftones under different colourants: one finding.
    let mut tones = gs();
    let names: Vec<String> = (0..s)
        .map(|i| format!("/G{} {} 0 R", i + 1, 14 + i))
        .collect();
    swap(
        &mut tones.page,
        "/G0 10 0 R",
        &format!("/G0 10 0 R {}", names.join(" ")),
    );
    tones.extra.push(format!("<< {TONE} /HalftoneName (x) >>"));
    tones.extra.extend(
        (0..s).map(|i| {
            format!("<< /HT << /HalftoneType 5 /Default << {TONE} >> /Spot{i} 13 0 R >> >>")
        }),
    );
    let report = tones.report(Some(&X4));
    assert_eq!(
        objects(&report, HALFTONE),
        vec![13],
        "{:#?}",
        report.findings
    );
}

#[test]
fn linear_time() {
    // One object with n elements: the full check takes < 1 s (rollbacks: the search of a `/BM`
    // element by enumeration, the places of a halftone by a list with `contains`).
    //
    //
    let (n, s) = (100_000, 20_000);
    let mut cases: Vec<(&str, Base, &str, Vec<u32>)> = Vec::new();
    // `/BM` of n valid names: no findings.
    let mut blend = gs();
    gstate(&mut blend, &format!("/BM [{}]", "/Normal ".repeat(n)));
    cases.push(("blend", blend, BLEND, vec![]));
    // A type 5 halftone with s colourants on the shared component 13: one finding, on 13.
    let mut tones = gs();
    let spots: Vec<String> = (0..s).map(|i| format!("/Spot{i} 13 0 R")).collect();
    gstate(&mut tones, &five("", &spots.join(" ")));
    tones.extra.push(format!("<< {TONE} /HalftoneName (x) >>"));
    cases.push(("tones", tones, HALFTONE, vec![13]));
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
        assert_eq!(count(&report, rule), expected.len(), "{name}");
        assert_eq!(objects(&report, rule), expected, "{name}");
    }
}

/// Image 12 of the base [`gs`] with `/Intent /Bar`.
fn bad_intent(m: &mut Base) {
    swap(
        &mut m.extra[2],
        "/BitsPerComponent 8",
        "/BitsPerComponent 8 /Intent /Bar",
    );
}

/// Pairs of P3b with veraPDF `--flavour 2b` (check 8): ExtGState 10 is `gs` in `/Contents` of the
/// base [`gs`], image 12 is `Do`.
const VERA_CASES: [VeraCase; 10] = [
    VeraCase {
        name: "tr",
        rule: TRANSFER,
        tests: &[("6.2.5", "1")],
        mutate: |m| gstate(m, "/TR /Identity"),
    },
    VeraCase {
        name: "tr2",
        rule: TRANSFER,
        tests: &[("6.2.5", "2")],
        mutate: |m| gstate(m, "/TR2 /Identity"),
    },
    VeraCase {
        name: "htp",
        rule: TRANSFER,
        tests: &[("6.2.5", "3")],
        mutate: |m| gstate(m, "/HTP [0 0]"),
    },
    VeraCase {
        name: "halftone_type",
        rule: HALFTONE,
        tests: &[("6.2.5", "4")],
        mutate: |m| gstate(m, "/HT << /HalftoneType 6 >>"),
    },
    VeraCase {
        name: "halftone_name",
        rule: HALFTONE,
        tests: &[("6.2.5", "5")],
        mutate: |m| gstate(m, &format!("/HT << {TONE} /HalftoneName (x) >>")),
    },
    VeraCase {
        name: "tf_top",
        rule: HALFTONE,
        tests: &[("6.2.5", "6")],
        mutate: |m| gstate(m, &format!("/HT << {TONE}{TF} >>")),
    },
    VeraCase {
        name: "tf_cyan",
        rule: HALFTONE,
        tests: &[("6.2.5", "6")],
        mutate: |m| gstate(m, &five("", &format!("/Cyan << {TONE}{TF} >>"))),
    },
    VeraCase {
        name: "bm",
        rule: BLEND,
        tests: &[("6.2.10", "1")],
        mutate: |m| gstate(m, "/BM /Foo"),
    },
    VeraCase {
        name: "ri",
        rule: INTENT,
        tests: &[("6.2.6", "1")],
        mutate: |m| gstate(m, "/RI /Foo"),
    },
    VeraCase {
        name: "image_intent",
        rule: INTENT,
        tests: &[("6.2.6", "1")],
        mutate: bad_intent,
    },
];

/// Check 8, Principle (d): synthetics of P3b. The second base has `/TransferFunction` in `/Default`
/// with `/Spot1` (allowed, p. 476); `/Spot1` has the key: without it 6.2.5-6 fails in veraPDF
/// (section 8 of `requirements.md`, 'the key is required for any other colourant'). The mutation
/// puts the key into `/Cyan` as well.
#[test]
fn verapdf_agrees_on_p3b_pairs() {
    verapdf_agrees("p3b", &gs(), &VERA_CASES);
    let mut spot = gs();
    gstate(&mut spot, &five(TF, &format!("/Spot1 << {TONE}{TF} >>")));
    verapdf_agrees(
        "p3b-default",
        &spot,
        &[VeraCase {
            name: "tf_cyan_spot",
            rule: HALFTONE,
            tests: &[("6.2.5", "6")],
            mutate: |m| {
                swap(
                    &mut m.extra[0],
                    "/Spot1 <<",
                    &format!("/Cyan << {TONE}{TF} >> /Spot1 <<"),
                )
            },
        }],
    );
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

/// A row of `gs_reference_chains`: `fill` writes a place whose value is object `end`, given by the
/// reference `fill` gets: `end` itself, or a link added as the last object, whose value is
/// `end 0 R` (a chain, ISO 32000-2 §7.3.10). Both give the same findings of `rule`, all at `holder`
/// (`None`: no finding).
#[track_caller]
fn past_chain(
    base: &Base,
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
        m.report(Some(&X4))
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

/// Graphics state entries past reference chains: a value, an ExtGState and a halftone at the
/// chain's end (ISO 32000-2 §7.3.10) are judged as given straight.
#[test]
fn gs_reference_chains() {
    let b = gs();
    // 7. S7, `Gs::resolve`: `/BM` chained to an allowed name is no reference.
    past_chain(&b, BLEND, 13, None, |m, r| {
        gstate(m, &format!("/BM {r}"));
        m.extra.push("/Normal".into());
    });
    // 8. S8, `Gs::ext`: an ExtGState with `/TR` (no `/Type`, so only its place makes it one).
    past_chain(&b, TRANSFER, 13, Some(13), |m, r| {
        swap(&mut m.page, "/G0 10 0 R", &format!("/G0 {r}"));
        m.extra.push("<< /TR /Identity >>".into());
    });
    // 9. S9, `Gs::tone`: a halftone at `/HT` (no `/HalftoneType`, so only its place makes it one).
    past_chain(&b, HALFTONE, 13, Some(13), |m, r| {
        gstate(m, &format!("/HT {r}"));
        m.extra.push("<< /Frequency 60 >>".into());
    });
}
