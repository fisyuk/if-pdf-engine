//! Old parts: X-1:2001, X-1a:2001, X-3:2002, X-1a:2003, X-3:2003. Bases B_X1a2001, B_X3_2002,
//! B_X1a2003, B_X3_2003 and pairs of the rule variants by part (`requirements.md` sections 2–4 and
//! 7). E_r = rules with an `error` in the mutation minus those of the base (Principle (a)).
//!
mod common;

use std::collections::BTreeSet;

use common::{Base, oci, profile, swap, trapped, x1a2001, x1a2003, x3_2002, x3_2003};
use ifpdf_conform::{Level, Part, Report, Verdict};
use ifpdf_pdfx::{RULES, X1_2001, X1a2001, X1a2003, X3_2002, X3_2003, X4, old_variant};

fn errors(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == Level::Error)
        .map(|f| f.rule)
        .collect()
}

fn warnings(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == Level::Warning)
        .map(|f| f.rule)
        .collect()
}

/// Pair: E_r of `mutate` on `base` under `part` equals `expected`.
#[track_caller]
fn pair(base: &Base, part: &'static Part, expected: &[&str], mutate: impl Fn(&mut Base)) {
    let before = base.report(Some(part));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(part));
    let got: BTreeSet<_> = errors(&after)
        .difference(&errors(&before))
        .copied()
        .collect();
    assert_eq!(
        got,
        expected.iter().copied().collect(),
        "{}\n{:#?}\n{:#?}",
        part.name,
        after.findings,
        after.unchecked
    );
}

/// The bases with their parts.
fn bases() -> [(Base, &'static Part); 4] {
    [
        (x1a2001(), &X1a2001),
        (x3_2002(), &X3_2002),
        (x1a2003(), &X1a2003),
        (x3_2003(), &X3_2003),
    ]
}

#[test]
fn bases_have_no_findings() {
    for (base, part) in bases() {
        let report = base.report(Some(part));
        assert!(
            report.findings.is_empty(),
            "{}: {:#?}",
            part.name,
            report.findings
        );
        // Every `unchecked` is a rule of the part whose old variant is not written yet.
        for unchecked in &report.unchecked {
            assert!(
                unchecked.reason.contains("P6") && !old_variant(unchecked.rule),
                "{}: {unchecked:?}",
                part.name
            );
        }
        for (rule, _) in RULES {
            if old_variant(rule.id) {
                assert!(
                    report.unchecked.iter().all(|u| u.rule != rule.id),
                    "{}: {}",
                    part.name,
                    rule.id
                );
            }
        }
        if report.unchecked.is_empty() {
            assert_eq!(report.verdict, Verdict::Conforms, "{}", part.name);
        }
    }
}

/// `/Info` claim and identification (T1, T28).
#[test]
fn info_claim() {
    const VERSION: &str = "pdfx.id.version";
    const KEY: &str = "pdfx.id.conformance_key";
    for (base, part) in bases() {
        pair(&base, part, &[VERSION], |m| {
            let version = m.info.split("/GTS_PDFXVersion (").nth(1).unwrap();
            let value = version.split(')').next().unwrap().to_string();
            swap(
                &mut m.info,
                &format!("/GTS_PDFXVersion ({value})"),
                &format!("/GTS_PDFXVersion /{}", value.replace('/', "#2F")),
            )
        });
        pair(&base, part, &[VERSION], |m| {
            m.info = m.info.replace("/GTS_PDFXVersion", "/GTS_Other");
        });
    }
    // X-1a:2001: the version is `PDF/X-1:2001`, the level by `GTS_PDFXConformance`.
    let b = x1a2001();
    pair(&b, &X1a2001, &[VERSION], |m| {
        swap(&mut m.info, "(PDF/X-1:2001)", "(PDF/X-1a:2001)")
    });
    pair(&b, &X1a2001, &[KEY], |m| {
        swap(&mut m.info, " /GTS_PDFXConformance (PDF/X-1a:2001)", "")
    });
    pair(&b, &X1a2001, &[KEY], |m| {
        swap(
            &mut m.info,
            "/GTS_PDFXConformance (PDF/X-1a:2001)",
            "/GTS_PDFXConformance (PDF/X-1a)",
        )
    });
    // X-1: the key may be absent, or `PDF/X-1:2001`.
    let mut x1 = b.clone();
    swap(&mut x1.info, " /GTS_PDFXConformance (PDF/X-1a:2001)", "");
    pair(&x1, &X1_2001, &[], |_| {});
    pair(&x1, &X1_2001, &[], |m| {
        m.info.push_str(" /GTS_PDFXConformance (PDF/X-1:2001)")
    });
    pair(&x1, &X1_2001, &[KEY], |m| {
        m.info.push_str(" /GTS_PDFXConformance (PDF/X-1a:2001)")
    });
    // X-1a:2003 and X-3: `GTS_PDFXConformance` is not a violation (T1).
    pair(&x1a2003(), &X1a2003, &[], |m| {
        m.info.push_str(" /GTS_PDFXConformance (PDF/X-1a:2003)")
    });
}

/// `/Info /Trapped` (T26).
#[test]
fn info_trapped() {
    const VALUE: &str = "pdfx.trapped.value";
    const NET: &str = "pdfx.trapped.trapnet";
    for (base, part) in bases() {
        pair(&base, part, &[VALUE], |m| {
            swap(&mut m.info, "/Trapped /False", "/Trapped (False)")
        });
        pair(&base, part, &[VALUE], |m| {
            swap(&mut m.info, "/Trapped /False", "/Trapped /Unknown")
        });
        pair(&base, part, &[VALUE], |m| {
            swap(&mut m.info, "/Trapped /False", "")
        });
        pair(&base, part, &[], |m| {
            swap(&mut m.info, "/Trapped /False", "/Trapped /True")
        });
        // A TrapNet needs `/True`; XMP `pdf:Trapped` does not count in the old parts.
        let mut t = trapped();
        t.props.remove(0);
        t.info = base.info.replace("/Trapped /False", "/Trapped /True");
        pair(&t, part, &[NET], |m| {
            swap(&mut m.info, "/Trapped /True", "/Trapped /False")
        });
        pair(&t, part, &[], |m| {
            m.set("<pdf:Trapped", Some("<pdf:Trapped>False</pdf:Trapped>"))
        });
    }
}

/// Output intent variants (T5, T6 a, T21).
#[test]
fn output_intent() {
    const VERSION: &str = "pdfx.oi.profile_version";
    const CHANNELS: &str = "pdfx.oi.channels";
    for (base, part) in bases() {
        // Version 2.4 is a 2.x: no finding; 4.2 is an error in the old parts, not in X-4.
        pair(&base, part, &[], |m| {
            m.profile = common::with_a2b1(profile([2, 0x40], b"prtr", b"CMYK"))
        });
        pair(&base, part, &[VERSION], |m| {
            m.profile = common::with_a2b1(profile([4, 0x20], b"prtr", b"CMYK"))
        });
        pair(&base, part, &["pdfx.oi.count"], |m| {
            m.catalog = m.catalog.replace("/OutputIntents [5 0 R]", "")
        });
    }
    pair(&Base::x4(), &X4, &[], |m| {
        m.profile = profile([4, 0x20], b"prtr", b"CMYK")
    });
    // Channels: X-1a needs CMYK (T21); X-3 and X-4 take an RGB condition.
    let rgb = |m: &mut Base| {
        m.profile = common::with_a2b1(profile([2, 0x10], b"prtr", b"RGB "));
        m.profile_n = 3;
    };
    pair(&x1a2001(), &X1a2001, &[CHANNELS], rgb);
    pair(&x1a2003(), &X1a2003, &[CHANNELS], rgb);
    pair(&x3_2002(), &X3_2002, &[], rgb);
    pair(&x3_2003(), &X3_2003, &[], rgb);
    pair(&Base::x4(), &X4, &[], rgb);
    // `OutputCondition`: X-1a:2001 only when the identifier is not a registry entry.
    let no_condition = |m: &mut Base| m.intent = m.intent.replace(" /OutputCondition (Offset)", "");
    let w = |base: &Base, part: &'static Part| {
        let mut m = base.clone();
        no_condition(&mut m);
        warnings(&m.report(Some(part))).contains("pdfx.oi.condition")
    };
    assert!(!w(&x1a2001(), &X1a2001));
    assert!(w(&x1a2003(), &X1a2003));
    assert!(w(&Base::x4(), &X4));
    let mut custom = x1a2001();
    custom.intent = custom.intent.replace(oci(), "Private press 7");
    assert!(w(&custom, &X1a2001));
}

/// ExtGState and stream rules of the walk (T2, T20, T23).
#[test]
fn objects() {
    const TRANSFER: &str = "pdfx.gs.transfer";
    const FILTER: &str = "pdfx.filter.allowed";
    let gs = |add: &'static str| {
        move |m: &mut Base| {
            m.page
                .push_str(" /Resources << /ExtGState << /G0 10 0 R >> >>");
            m.extra = vec![format!("<< /Type /ExtGState {add} >>")];
        }
    };
    let image = |filter: &'static str| {
        move |m: &mut Base| {
            m.page
                .push_str(" /Resources << /XObject << /Im0 10 0 R >> >>");
            m.extra = vec![common::stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK \
                     /BitsPerComponent 8 /Filter /{filter}"
                ),
                "abcd",
            )];
        }
    };
    for (base, part) in bases() {
        // `/TR2 /Default` is forbidden in the old parts (T20), allowed in X-4.
        pair(&base, part, &[TRANSFER], gs("/TR2 /Default"));
        pair(&base, part, &[TRANSFER], gs("/TR /Identity"));
        // JBIG2 and JPX are outside the bases (T23); DCT is allowed.
        pair(&base, part, &[FILTER], image("JBIG2Decode"));
        pair(&base, part, &[FILTER], image("JPXDecode"));
        pair(&base, part, &[], image("DCTDecode"));
    }
    pair(&Base::x4(), &X4, &[], gs("/TR2 /Default"));
    pair(&Base::x4(), &X4, &[], image("JBIG2Decode"));
}

/// A page with a Widget 10 (flags `flags`) whose appearance 11 runs `appearance`; the page
/// content 12 runs `page`. Font `/F0` (Helvetica, not embedded) in both resources.
fn widget(flags: u32, appearance: &str, page: &str, base: &Base) -> Base {
    let mut b = base.clone();
    let font = "/Font << /F0 13 0 R >>";
    b.page.push_str(&format!(
        " /Annots [10 0 R] /Contents 12 0 R /Resources << {font} >>"
    ));
    b.extra = vec![
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Btn /T (w) /Rect [0 0 0 0] /F {flags} /AP << /N 11 0 R >> >>"
        ),
        common::stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << {font} >>"),
            appearance,
        ),
        common::stream("", page),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_string(),
    ];
    b
}

/// T2, T22: in the old parts non-printing appearances are checked by every rule but colour;
/// a font shown only in `3 Tr` is not exempt. X-4 exempts both (§6.2, §6.5.1).
#[test]
fn all_appearances() {
    const OPERATOR: &str = "pdfx.content.unknown_operator";
    const EMBEDDED: &str = "pdfx.font.embedded";
    let text = "BT /F0 1 Tf (a) Tj ET";
    let ocr = "BT 3 Tr /F0 1 Tf (a) Tj ET";
    for (base, part) in bases().into_iter().chain([(Base::x4(), &X4)]) {
        let old = *part != X4;
        let expect = |rule: &'static str| if old { vec![rule] } else { vec![] };
        // An unknown operator only in a printed Widget appearance.
        let b = widget(4, "", "", &base);
        pair(&b, part, &expect(OPERATOR), |m| {
            m.extra[1] = common::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
                "0 0 1 1 re foo f",
            )
        });
        // A non-embedded font only in that appearance, then only in `3 Tr` on the page.
        pair(&b, part, &expect(EMBEDDED), |m| {
            *m = widget(4, text, "", &base);
        });
        pair(&b, part, &expect(EMBEDDED), |m| {
            *m = widget(4, "", ocr, &base);
        });
        // The same font shown on the page: an error in every part.
        pair(&b, part, &[EMBEDDED], |m| *m = widget(4, "", text, &base));
        // A Widget without the Print flag is not run: `unchecked` `Engine` in the old parts.
        let report = widget(0, text, "", &base).report(Some(part));
        let unrun = report
            .unchecked
            .iter()
            .filter(|u| u.reason.contains("without the Print flag is not run"))
            .map(|u| u.rule)
            .collect::<BTreeSet<_>>();
        let want: BTreeSet<_> = if old {
            // `filter.allowed`: inline image filters come from the operator pass;
            // `intent.forbidden` (X-1 only): the `ri` operator too; `font.embeddable` reads
            // the fonts of the census.
            [
                OPERATOR,
                "pdfx.content.bx",
                "pdfx.filter.allowed",
                EMBEDDED,
                "pdfx.font.embeddable",
            ]
            .into_iter()
            .chain((*part == X1a2001).then_some("pdfx.intent.forbidden"))
            .collect()
        } else {
            BTreeSet::new()
        };
        assert_eq!(unrun, want, "{}: {:#?}", part.name, report.unchecked);
        // DD8: an unreadable `/Annots` — `unchecked` `File` for the rules over all objects. An item
        // that refers to a missing object (a missing `/Annots` itself is the absent key, ISO
        // 32000-2 §7.3.10).
        let mut broken = widget(4, "", "", &base);
        swap(&mut broken.page, "/Annots [10 0 R]", "/Annots [99 0 R]");
        let report = broken.report(Some(part));
        let unread = report
            .unchecked
            .iter()
            .filter(|u| u.reason.contains("annotations of page 1"))
            .map(|u| u.rule)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            unread.contains(OPERATOR),
            old,
            "{}: {:#?}",
            part.name,
            report.unchecked
        );
        assert!(
            unread.iter().all(|rule| !rule.starts_with("pdfx.color.")),
            "{unread:?}"
        );
    }
}

/// The `PS` operator half of 15930-3 §6.9 is carried by
/// `pdfx.content.unknown_operator`.
#[test]
fn ps_operator_clause() {
    let rule = RULES
        .iter()
        .find(|(rule, _)| rule.id == "pdfx.content.unknown_operator")
        .map(|(rule, _)| rule)
        .unwrap();
    assert_eq!(rule.clause(&X3_2002), Some("15930-3 6.9, 6.14"));
    pair(
        &x3_2002(),
        &X3_2002,
        &["pdfx.content.unknown_operator"],
        |m| {
            m.page.push_str(" /Contents 10 0 R");
            m.extra = vec![common::stream("", "(x) PS")];
        },
    );
}

/// New rules of the old parts: `/Info` keys (T27), `RegistryName` of a registry entry.
#[test]
fn info_keys() {
    const REQUIRED: &str = "pdfx.info.required";
    for (base, part) in bases() {
        pair(&base, part, &[REQUIRED], |m| {
            swap(&mut m.info, "/Title (Title)", "/Title ()")
        });
        // A title of spaces is not empty (T27).
        pair(&base, part, &[], |m| {
            swap(&mut m.info, "/Title (Title)", "/Title ( )")
        });
        pair(&base, part, &[REQUIRED], |m| {
            swap(&mut m.info, "/Title (Title)", "")
        });
        pair(&base, part, &[REQUIRED], |m| {
            swap(
                &mut m.info,
                "/ModDate (D:20260102100000Z)",
                "/ModDate (yesterday)",
            )
        });
        pair(&base, part, &[REQUIRED], |m| {
            swap(&mut m.info, " /CreationDate (D:20260101120000+01'00')", "")
        });
        // A date in UTF-16BE (ISO 32000-2, 7.9.4).
        for (date, found) in [("D:20260102100000Z", false), ("yesterday", true)] {
            pair(&base, part, if found { &[REQUIRED] } else { &[] }, |m| {
                swap(
                    &mut m.info,
                    "/ModDate (D:20260102100000Z)",
                    &format!("/ModDate {}", common::utf16(date)),
                )
            });
        }
        let mut m = base.clone();
        swap(&mut m.info, "/Producer (Producer) ", "");
        let report = m.report(Some(part));
        assert!(errors(&report).is_empty(), "{:#?}", report.findings);
        assert!(
            warnings(&report).contains("pdfx.info.recommended"),
            "{}",
            part.name
        );
    }
    // `RegistryName` of a registry entry: X-1a:2001 and X-3:2002 (15930-1 §6.3.2, 15930-3
    // §6.2.2); not a rule of X-1a:2003.
    let no_registry = |m: &mut Base| {
        m.intent = m
            .intent
            .replace(" /RegistryName (http://www.color.org)", "")
    };
    pair(
        &x1a2001(),
        &X1a2001,
        &["pdfx.oi.registry_required"],
        no_registry,
    );
    pair(
        &x3_2002(),
        &X3_2002,
        &["pdfx.oi.registry_required"],
        no_registry,
    );
    pair(&x1a2003(), &X1a2003, &[], no_registry);
}

/// Boxes and annotations by part (T14; 15930-1 §6.14, §6.19, 15930-3 §6.7, §6.12).
#[test]
fn boxes_by_part() {
    const NESTING: &str = "pdfx.boxes.nesting";
    const OUTSIDE: &str = "pdfx.annot.outside";
    for (base, part) in bases().into_iter().chain([(Base::x4(), &X4)]) {
        let base13 = *part == X1a2001 || *part == X3_2002;
        // Bleed beyond Crop: a pair of 15930-4, -6, -7 only.
        pair(&base, part, if base13 { &[] } else { &[NESTING] }, |m| {
            m.page
                .push_str(" /BleedBox [0 0 612 792] /CropBox [5 5 607 787]")
        });
        // Trim beyond Bleed: every part.
        pair(&base, part, &[NESTING], |m| {
            m.page.push_str(" /BleedBox [20 20 590 770]")
        });
        // A PrinterMark inside Bleed, outside Trim: against Trim in 15930-4, -6, -7.
        let mut b = base.clone();
        b.page.push_str(" /BleedBox [0 0 612 792] /Annots [10 0 R]");
        b.extra = vec!["<< /Type /Annot /Subtype /PrinterMark /Rect [0 0 5 5] >>".to_string()];
        let report = b.report(Some(part));
        assert_eq!(
            errors(&report).contains(OUTSIDE),
            base13,
            "{}: {:#?}",
            part.name,
            report.findings
        );
        // Trim and Art both: every part that has the rule (15930-3 has none).
        let xor = RULES
            .iter()
            .any(|(rule, _)| rule.id == "pdfx.boxes.trim_xor_art" && rule.clause(part).is_some());
        let want: &[&str] = if xor {
            &["pdfx.boxes.trim_xor_art"]
        } else {
            &[]
        };
        pair(&base, part, want, |m| {
            m.page.push_str(" /ArtBox [10 10 602 782]")
        });
    }
}

/// `ViewerPreferences` (T38): in 15930-4 and -6 limited only when a page has a `BleedBox`.
#[test]
fn viewer_prefs_by_part() {
    const PREFS: &str = "pdfx.viewer_prefs";
    let crop = |m: &mut Base| {
        m.catalog
            .push_str(" /ViewerPreferences << /PrintArea /CropBox >>")
    };
    let bleed = |m: &mut Base| {
        m.catalog
            .push_str(" /ViewerPreferences << /ViewClip /BleedBox >>")
    };
    let two_pages = |b: &Base| {
        let mut b = b.clone();
        b.pages = "/Type /Pages /Count 2 /Kids [3 0 R 10 0 R]".to_string();
        b.extra = vec![format!(
            "<< {} >>",
            b.page
                .replace(" /TrimBox", " /BleedBox [0 0 612 792] /TrimBox")
        )];
        b
    };
    for (base, part) in [
        (x1a2003(), &X1a2003),
        (x3_2003(), &X3_2003),
        (Base::x4(), &X4),
    ] {
        let old = *part != X4;
        // No `BleedBox` anywhere: no limit in the old parts.
        pair(&base, part, if old { &[] } else { &[PREFS] }, crop);
        // A `BleedBox` on one page of two: limited; `/BleedBox` allowed in the old parts.
        let b = two_pages(&base);
        pair(&b, part, &[PREFS], crop);
        pair(&b, part, if old { &[] } else { &[PREFS] }, bleed);
    }
}

/// T19: object streams and cross-reference streams (PDF 1.5) are beyond every old base;
/// the same file as a classic table is not; X-4 (base 1.6) has no such rule.
#[test]
fn base_beyond() {
    const BEYOND: &str = "pdfx.base.beyond";
    let found = |bytes: Vec<u8>, part: &'static Part| -> Vec<(Level, String)> {
        common::report_bytes(bytes, Some(part), Default::default())
            .findings
            .into_iter()
            .filter(|f| f.rule == BEYOND)
            .map(|f| (f.level, f.text))
            .collect()
    };
    for (base, part) in bases() {
        assert!(found(base.bytes(), part).is_empty(), "{}", part.name);
        // Objects 5 and 7 packed, a cross-reference stream: two errors.
        let both = found(base.objstm(&[5, 7], ""), part);
        assert_eq!(both.len(), 2, "{}: {both:?}", part.name);
        assert!(both.iter().all(|(level, _)| *level == Level::Error));
        assert!(
            both[0].1.starts_with("2 objects in 1 object streams"),
            "{both:?}"
        );
        assert!(
            both[1].1.starts_with("1 cross-reference streams"),
            "{both:?}"
        );
        // A cross-reference stream alone, nothing packed: one error.
        let stream = found(base.objstm(&[], ""), part);
        assert_eq!(stream.len(), 1, "{}: {stream:?}", part.name);
        assert!(stream[0].1.starts_with("1 cross-reference streams"));
        let named = if [&X1a2001, &X3_2002].contains(&part) {
            "PDF 1.3"
        } else {
            "PDF 1.4"
        };
        assert!(stream[0].1.ends_with(named), "{}: {stream:?}", part.name);
    }
    assert!(found(Base::x4().objstm(&[5, 7], ""), &X4).is_empty());
}

/// The guard re-checks a written old-part file by its base. `write_checked` of B_X1a2001
/// with `Layout::Compact` (cross-reference stream, object streams) and no new violation
/// expected is refused with `conform.broken` naming `pdfx.base.beyond`; the same document
/// written with `Layout::Classic` is accepted.
#[test]
fn compact_layout_breaks_old_base() {
    use ifpdf_conform::{Expect, Limits, Options, write_checked};
    use ifpdf_model::{Bytes, Document, Layout, SaveOptions};
    let doc = Document::open(Bytes::from(x1a2001().bytes()), &Default::default()).unwrap();
    let before = ifpdf_pdfx::check(&doc, &Options::default()).unwrap();
    assert_eq!(before.part, Some(&X1a2001));
    let sets: [&dyn ifpdf_conform::RuleSet; 1] = [&ifpdf_pdfx::SET];
    let write = |layout| {
        let options = SaveOptions {
            layout,
            ..SaveOptions::default()
        };
        let reports = [before.clone()];
        write_checked(
            &doc,
            &sets,
            &Expect::NoNew(&reports),
            &options,
            &Limits::default(),
        )
    };
    let error = write(Layout::Compact).expect_err("Compact is refused");
    assert_eq!(error.code, ifpdf_conform::BROKEN, "{}", error.message);
    assert_eq!(error.broken, [(X1a2001.name, "pdfx.base.beyond")]);
    assert!(
        error.message.contains("pdfx.base.beyond"),
        "{}",
        error.message
    );
    // Both halves of the rule on the Compact output itself.
    let compact = doc
        .save(&SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        })
        .unwrap();
    let compact = Document::open(compact.bytes, &Default::default()).unwrap();
    let report = ifpdf_pdfx::check(&compact, &Options::default()).unwrap();
    let texts: Vec<&str> = report
        .findings
        .iter()
        .filter(|f| f.rule == "pdfx.base.beyond")
        .map(|f| f.text.as_str())
        .collect();
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(
        texts.iter().any(|t| t.contains(" object streams")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("cross-reference streams")),
        "{texts:?}"
    );
    let written = write(Layout::Classic).unwrap();
    assert!(
        written.reports[0]
            .findings
            .iter()
            .all(|f| f.rule != "pdfx.base.beyond")
    );
}

/// X-1a:2001 with `/DefaultRGB` ICCBased and `rg`, `/CA 0.5` and a form transparency group; the
/// same file written with `Layout::Compact` (object and cross-reference streams); X-3:2003 with
/// a printing TrapNet appearance painted in DeviceRGB. Each report gives the same JSON in nine
/// runs.
#[test]
fn deterministic_report_p6() {
    use ifpdf_conform::Options;
    use ifpdf_model::{Bytes, Document, Layout, SaveOptions};
    let mut x1a = x1a2001();
    x1a.page.push_str(
        " /Resources << /ColorSpace << /DefaultRGB [/ICCBased 11 0 R] >> \
         /ExtGState << /G0 12 0 R >> /XObject << /Fm0 13 0 R >> >> /Contents 10 0 R",
    );
    x1a.extra = vec![
        common::stream(
            "",
            "1 0 0 rg 0 0 1 1 re f /G0 gs 0 0 0 1 k 0 0 1 1 re f /Fm0 Do",
        ),
        common::hex_stream("/N 3", &profile([2, 0x10], b"mntr", b"RGB ")),
        "<< /Type /ExtGState /CA 0.5 >>".to_string(),
        common::stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency >>",
            "0 0 0 1 k 0 0 1 1 re f",
        ),
    ];
    let doc = Document::open(Bytes::from(x1a.bytes()), &Default::default()).unwrap();
    let compact = doc
        .save(&SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        })
        .unwrap()
        .bytes;
    let mut x3 = common::old_base(X3_2003.name, None);
    x3.page.push_str(" /Annots [8 0 R]");
    swap(&mut x3.info, "/Trapped /False", "/Trapped /True");
    swap(&mut x3.trapnet, "/N 9 0 R", "/N 10 0 R");
    x3.extra = vec![common::stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /PCM /DeviceCMYK",
        "1 0 0 rg 0 0 1 1 re f",
    )];
    type Run<'a> = Box<dyn Fn() -> String + 'a>;
    let runs: [(&str, Run<'_>, &[&str]); 3] = [
        (
            "X-1a:2001",
            Box::new(|| serde_json::to_string(&x1a.report(None)).unwrap()),
            &[
                "pdfx.color.default_forbidden",
                "pdfx.color.device_space",
                "pdfx.transparency.alpha",
                "pdfx.transparency.group",
            ],
        ),
        (
            "X-1a:2001 Compact",
            Box::new(|| {
                let doc = Document::open(compact.clone(), &Default::default()).unwrap();
                serde_json::to_string(&ifpdf_pdfx::check(&doc, &Options::default()).unwrap())
                    .unwrap()
            }),
            &["pdfx.base.beyond", "pdfx.color.default_forbidden"],
        ),
        (
            "X-3:2003 TrapNet",
            Box::new(|| serde_json::to_string(&x3.report(None)).unwrap()),
            &["pdfx.color.device_space"],
        ),
    ];
    for (name, json, rules) in &runs {
        let first = json();
        for rule in *rules {
            assert!(first.contains(rule), "{name} {rule}: {first}");
        }
        for _ in 0..8 {
            assert_eq!(json(), first, "{name}");
        }
    }
}

/// The level comes from the claim (T1). `/OPI` on a page image is an error under
/// `GTS_PDFXConformance (PDF/X-1a:2001)` and the `unchecked` of the X-1 level without it; no
/// part is given, so the claim decides (rollback p6 3).
#[test]
fn opi_level_by_claim() {
    const OPI: &str = "pdfx.external.opi";
    let opi = |m: &mut Base| {
        m.page
            .push_str(" /Resources << /XObject << /Im0 10 0 R >> >>");
        m.extra = vec![common::stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8 /OPI << /2.0 << /Type /OPI /Version 2 /F (x) >> >>",
            "abcd",
        )];
    };
    let mut x1a = x1a2001();
    opi(&mut x1a);
    let report = x1a.report(None);
    assert_eq!(report.part, Some(&X1a2001));
    assert!(errors(&report).contains(OPI), "{:#?}", report.findings);
    let mut x1 = common::old_base("PDF/X-1:2001", None);
    opi(&mut x1);
    let report = x1.report(None);
    assert_eq!(report.part, Some(&X1_2001));
    assert!(!errors(&report).contains(OPI), "{:#?}", report.findings);
    assert!(
        report
            .unchecked
            .iter()
            .any(|u| u.rule == OPI && u.reason == "X-1 OPI level: not supported yet"),
        "{:#?}",
        report.unchecked
    );
}

/// T36: `ri` and `/RI` are prohibited only by the informative annex A of 15930-1, so in
/// X-1:2001 and X-1a:2001 each gives a `warning` `pdfx.intent.forbidden` (one per stream for
/// `ri`), never an error; the other parts have no such rule.
#[test]
fn intent_forbidden() {
    const RULE: &str = "pdfx.intent.forbidden";
    let with = |base: Base, add: &str, content: &str| {
        let mut m = base;
        m.page
            .push_str(" /Resources << /ExtGState << /G0 10 0 R >> >> /Contents 11 0 R");
        m.extra = vec![
            format!("<< /Type /ExtGState {add} >>"),
            common::stream("", content),
        ];
        m
    };
    let count = |report: &Report| report.findings.iter().filter(|f| f.rule == RULE).count();
    for (base, part) in bases() {
        let x1 = *part == X1a2001;
        let plain = with(base.clone(), "/CA 1", "/G0 gs 0 0 1 1 re f").report(Some(part));
        assert_eq!(count(&plain), 0, "{}", part.name);
        let ri = with(
            base.clone(),
            "/RI /Perceptual",
            "/Perceptual ri /G0 gs /Saturation ri",
        )
        .report(Some(part));
        assert_eq!(
            count(&ri),
            if x1 { 2 } else { 0 },
            "{}: {:#?}",
            part.name,
            ri.findings
        );
        assert!(!errors(&ri).contains(RULE));
        assert_eq!(warnings(&ri).contains(RULE), x1);
        assert_eq!(errors(&ri), errors(&plain), "{}", part.name);
    }
    let x1 = with(
        common::old_base("PDF/X-1:2001", None),
        "/CA 1",
        "/Perceptual ri",
    )
    .report(Some(&X1_2001));
    assert_eq!(count(&x1), 1, "{:#?}", x1.findings);
    let x4 = with(Base::x4(), "/RI /Perceptual", "/Perceptual ri").report(Some(&X4));
    assert_eq!(count(&x4), 0);
}

/// 15930-1 §6.8 (`pdfx.filter.image_only`, X-1:2001 and X-1a:2001): DCT and CCITT name
/// filters of Image XObjects only, CCITT of a 1-bit image only; the other parts have no
/// such rule (their filter sets allow both on any stream).
#[test]
fn filter_image_only() {
    const RULE: &str = "pdfx.filter.image_only";
    let behind = |dict: String, values: &'static [&'static str]| {
        move |m: &mut Base| {
            m.page
                .push_str(" /Resources << /XObject << /X0 10 0 R >> >>");
            m.extra = vec![common::stream(&format!("/Type /XObject {dict}"), "abcd")];
            m.extra.extend(values.iter().map(|value| value.to_string()));
        }
    };
    let xobject = |dict: String| behind(dict, &[]);
    let image = |more: &str| {
        xobject(format!(
            "/Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray {more}"
        ))
    };
    let form =
        xobject("/Subtype /Form /BBox [0 0 1 1] /Filter [/ASCIIHexDecode /DCTDecode]".into());
    let form_ccitt = xobject("/Subtype /Form /BBox [0 0 1 1] /Filter /CCITTFaxDecode".into());
    let ccitt8 = image("/BitsPerComponent 8 /Filter /CCITTFaxDecode");
    for (base, part) in bases() {
        let x1 = *part == X1a2001;
        let want: &[&str] = if x1 { &[RULE] } else { &[] };
        pair(&base, part, want, &form);
        pair(&base, part, want, &form_ccitt);
        pair(&base, part, want, &ccitt8);
        pair(
            &base,
            part,
            &[],
            image("/BitsPerComponent 8 /Filter /DCTDecode"),
        );
        pair(
            &base,
            part,
            &[],
            image("/BitsPerComponent 1 /Filter /CCITTFaxDecode"),
        );
        // N1657: the values behind references (ISO 32000-2, 7.3.10).
        const FORM: &str = "/Subtype /Form /BBox [0 0 1 1] /Filter";
        const CCITT: &str = "/Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                             /Filter /CCITTFaxDecode /BitsPerComponent 11 0 R";
        let rows: [(String, &'static [&'static str], &[&str]); 5] = [
            (format!("{FORM} 11 0 R"), &["/DCTDecode"], want),
            (
                format!("{FORM} [/ASCIIHexDecode 11 0 R]"),
                &["/DCTDecode"],
                want,
            ),
            (
                format!("{FORM} 11 0 R"),
                &["[/ASCIIHexDecode /DCTDecode]"],
                want,
            ),
            (CCITT.to_string(), &["8"], want),
            (CCITT.to_string(), &["1"], &[]),
        ];
        for (dict, values, want) in rows {
            pair(&base, part, want, behind(dict, values));
        }
    }
    pair(
        &common::old_base("PDF/X-1:2001", None),
        &X1_2001,
        &[RULE],
        &form,
    );
    pair(&Base::x4(), &X4, &[], &form);
}

/// T25 (`pdfx.external.filespec_none`: X-1a:2003, X-3:2002, X-3:2003): any file
/// specification is an error, an embedded one with `/EF` too; X-1a:2001 has no such rule.
#[test]
fn filespec_none() {
    const RULE: &str = "pdfx.external.filespec_none";
    const STREAM_F: &str = "pdfx.external.stream_f";
    let embedded = |m: &mut Base| {
        m.catalog
            .push_str(" /Names << /EmbeddedFiles << /Names [(a) 10 0 R] >> >>");
        m.extra = vec![
            "<< /Type /Filespec /F (a.txt) /EF << /F 11 0 R >> >>".to_string(),
            common::stream("/Type /EmbeddedFile", "abcd"),
        ];
    };
    let external = |m: &mut Base| {
        m.page
            .push_str(" /Resources << /XObject << /Im0 10 0 R >> >>");
        m.extra = vec![common::stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /F (a.raw)",
            "",
        )];
    };
    for (base, part) in bases() {
        let none = *part != X1a2001;
        pair(&base, part, if none { &[RULE] } else { &[] }, embedded);
        // `stream_f` has no clause in 15930-4: there the stream `/F` is only a file
        // specification.
        let want: &[&str] = match (none, *part == X1a2003) {
            (true, true) => &[RULE],
            (true, false) => &[STREAM_F, RULE],
            _ => &[STREAM_F],
        };
        pair(&base, part, want, external);
    }
}

/// T21 (`pdfx.oi.profile_embedded` by part) and 15930-3 §6.2.2 (`pdfx.oi.info`). Without
/// `DestOutputProfile`: X-1a:2001 and X-3:2002 want it only for a condition outside the ICC
/// registry snapshot (`warning`), X-1a:2003 and X-3:2003 without `RegistryName`
/// `http://www.color.org` (`error`); X-3:2003 with it leaves the colorimetric half
/// `unchecked`.
#[test]
fn profile_and_info_by_part() {
    const RULE: &str = "pdfx.oi.profile_embedded";
    const INFO: &str = "pdfx.oi.info";
    let levels = |m: &Base, part: &'static Part, rule: &str| -> Vec<Level> {
        m.report(Some(part))
            .findings
            .iter()
            .filter(|f| f.rule == rule)
            .map(|f| f.level)
            .collect()
    };
    let unchecked = |m: &Base, part: &'static Part| {
        m.report(Some(part))
            .unchecked
            .iter()
            .any(|u| u.rule == RULE && u.cause == ifpdf_conform::Cause::Engine)
    };
    for (base, part) in bases() {
        let by_name = matches!(part.name, "PDF/X-1a:2003" | "PDF/X-3:2003");
        assert!(levels(&base, part, RULE).is_empty(), "{}", part.name);
        let mut none = base.clone();
        none.intent = none.intent.replace(" /DestOutputProfile 6 0 R", "");
        assert!(levels(&none, part, RULE).is_empty(), "{}", part.name);
        assert_eq!(unchecked(&none, part), *part == X3_2003, "{}", part.name);
        let mut custom = none.clone();
        custom.intent = custom.intent.replace(oci(), "Private press 7");
        let want = if by_name {
            vec![]
        } else {
            vec![Level::Warning]
        };
        assert_eq!(levels(&custom, part, RULE), want, "{}", part.name);
        let mut unnamed = none.clone();
        unnamed.intent = unnamed
            .intent
            .replace(" /RegistryName (http://www.color.org)", "");
        let want = if by_name { vec![Level::Error] } else { vec![] };
        assert_eq!(levels(&unnamed, part, RULE), want, "{}", part.name);
        // `Info`: X-3:2002 only, whatever the identifier.
        let mut no_info = base.clone();
        no_info.intent = no_info.intent.replace(" /Info (Offset)", "");
        let want = if *part == X3_2002 {
            vec![Level::Warning]
        } else {
            vec![]
        };
        assert_eq!(levels(&no_info, part, INFO), want, "{}", part.name);
    }
    let mut x4 = Base::x4();
    x4.intent = x4.intent.replace(" /Info (Offset)", "");
    assert!(levels(&x4, &X4, INFO).is_empty());
}

/// 15930-1 §6.3.2 (`pdfx.oi.profile_atob1`, X-1:2001 and X-1a:2001): the intent profile has
/// an `A2B1` tag. The bases carry one; the same profile without its tag table is an error
/// in X-1a:2001 only; a tag count past the end gives `unchecked` `File`.
#[test]
fn profile_atob1() {
    const RULE: &str = "pdfx.oi.profile_atob1";
    let bare = |m: &mut Base| m.profile = profile([2, 0x10], b"prtr", b"CMYK");
    for (base, part) in bases() {
        let want: &[&str] = if *part == X1a2001 { &[RULE] } else { &[] };
        pair(&base, part, want, bare);
    }
    let mut other = x1a2001();
    swap_tag(&mut other.profile, b"A2B0");
    assert!(errors(&other.report(Some(&X1a2001))).contains(RULE));
    let mut cut = x1a2001();
    cut.profile.truncate(140);
    let report = cut.report(Some(&X1a2001));
    assert!(
        report.unchecked.iter().any(|u| u.rule == RULE),
        "{:#?}",
        report.unchecked
    );
}

/// Replace the signature of the single tag of [`common::with_a2b1`].
fn swap_tag(profile: &mut [u8], tag: &[u8; 4]) {
    profile[132..136].copy_from_slice(tag);
}

/// A one-table sfnt program: the table directory (OpenType spec, "Organization of an
/// OpenType font") and an `OS/2` table cut after `fsType` (offset 8).
fn sfnt(version: u16, fs_type: u16) -> Vec<u8> {
    let mut bytes = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    bytes.extend_from_slice(b"OS/2");
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&28u32.to_be_bytes());
    bytes.extend_from_slice(&10u32.to_be_bytes());
    bytes.extend_from_slice(&version.to_be_bytes());
    bytes.extend_from_slice(&[1, 244, 1, 144, 0, 5]);
    bytes.extend_from_slice(&fs_type.to_be_bytes());
    bytes
}

/// T22 (`pdfx.font.embeddable`, a `warning` in every old part): `OS/2.fsType` Restricted
/// License (bit 1 alone) or Bitmap only (bit 9) of an embedded TrueType program shown on
/// the page; bit 1 with the less restrictive bit 2, or 0, gives none; in a version 0 or 1
/// `OS/2` table bits 4–15 are ignored (OpenType spec, OS/2 fsType), so bit 9 there gives
/// none; X-4 has no such rule.
#[test]
fn font_embeddable() {
    const RULE: &str = "pdfx.font.embeddable";
    let shown = |base: &Base, version: u16, fs_type: u16| {
        let mut m = base.clone();
        m.page
            .push_str(" /Resources << /Font << /F0 10 0 R >> >> /Contents 13 0 R");
        m.extra = vec![
            "<< /Type /Font /Subtype /TrueType /BaseFont /F /FirstChar 65 /LastChar 65 \
             /Widths [500] /FontDescriptor 11 0 R >>"
                .to_string(),
            "<< /Type /FontDescriptor /FontName /F /Flags 32 /FontBBox [0 0 1 1] \
             /ItalicAngle 0 /Ascent 1 /Descent 0 /CapHeight 1 /StemV 1 /FontFile2 12 0 R >>"
                .to_string(),
            common::hex_stream("", &sfnt(version, fs_type)),
            common::stream("", "BT /F0 1 Tf (A) Tj ET"),
        ];
        m
    };
    for (base, part) in bases() {
        for (version, fs_type, warned) in [
            (3, 0x0002, true),
            (3, 0x0200, true),
            (1, 0x0200, false),
            (1, 0x0002, true),
            (3, 0x0006, false),
            (3, 0, false),
        ] {
            let report = shown(&base, version, fs_type).report(Some(part));
            assert_eq!(
                warnings(&report).contains(RULE),
                warned,
                "{} v{version} {fs_type:#06x}: {:#?}\n{:#?}",
                part.name,
                report.findings,
                report.unchecked
            );
            assert!(!errors(&report).contains(RULE));
        }
    }
    let x4 = shown(&Base::x4(), 3, 0x0002).report(Some(&X4));
    assert!(!warnings(&x4).contains(RULE));
}

/// Two Separations named `first` and `second`, tints 10 and 11 (`other`: 11 gives a
/// different CMYK), both painted on the page (content 12).
fn spots(base: &Base, first: &str, second: &str, other: bool) -> Base {
    let mut m = base.clone();
    m.page.push_str(&format!(
        " /Resources << /ColorSpace << /S1 [/Separation /{first} /DeviceCMYK 10 0 R] \
         /S2 [/Separation /{second} /DeviceCMYK 11 0 R] >> >> /Contents 12 0 R"
    ));
    let mut second_tint = common::tint(1);
    if other {
        swap(&mut second_tint, "0 0 0 1 }", "0 0 1 0 }");
    }
    m.extra = vec![
        common::tint(1),
        second_tint,
        common::stream("", "/S1 cs 1 sc 0 0 1 1 re f /S2 cs 1 sc 0 0 1 1 re f"),
    ];
    m
}

/// Spot names (15930-1 §6.3.3 NOTE, 15930-4 §6.2.3 NOTE: Red, Green, Blue; X-4 adds Gray)
/// and one-name Separations (15930-3 §6.2.7 NOTE 2: a `warning` in X-3:2002, `error` in X-4).
#[test]
fn spots_by_part() {
    const NAME: &str = "pdfx.color.spot_name_confusing";
    const SAME: &str = "pdfx.color.separation_consistent";
    for (base, part) in bases() {
        let x1 = *part == X1a2001 || *part == X1a2003;
        let red = spots(&base, "Red", "Spot", false).report(Some(part));
        assert_eq!(warnings(&red).contains(NAME), x1, "{}", part.name);
        let gray = spots(&base, "Gray", "Spot", false).report(Some(part));
        assert!(!warnings(&gray).contains(NAME), "{}", part.name);
        let same = spots(&base, "Spot", "Spot", true).report(Some(part));
        let x3a = *part == X3_2002;
        assert_eq!(warnings(&same).contains(SAME), x3a, "{}", part.name);
        assert!(!errors(&same).contains(SAME), "{}", part.name);
        let equal = spots(&base, "Spot", "Spot", false).report(Some(part));
        assert!(!warnings(&equal).contains(SAME), "{}", part.name);
    }
    let x4 = Base::x4();
    assert!(warnings(&spots(&x4, "Gray", "Spot", false).report(Some(&X4))).contains(NAME));
    assert!(errors(&spots(&x4, "Spot", "Spot", true).report(Some(&X4))).contains(SAME));
}

/// Errors and warnings `mutated` adds to `base` under `part` (Principle (a)).
fn added(
    base: &Base,
    mutated: &Base,
    part: &'static Part,
) -> (BTreeSet<&'static str>, BTreeSet<&'static str>) {
    let before = base.report(Some(part));
    let after = mutated.report(Some(part));
    let new = |of: fn(&Report) -> BTreeSet<&'static str>| -> BTreeSet<&'static str> {
        of(&after).difference(&of(&before)).copied().collect()
    };
    (new(errors), new(warnings))
}

/// T39 (`pdfx.transparency.*`): on base PDF 1.3 (X-1a:2001, X-3:2002) a `warning`, a page group
/// included; X-1a:2003 and X-3:2003 (15930-4, -6 §6.16) an `error`, a page group allowed; X-4 has
/// no such rule.
#[test]
fn transparency_by_part() {
    const SMASK: &str = "pdfx.transparency.smask";
    const GROUP: &str = "pdfx.transparency.group";
    const BLEND: &str = "pdfx.transparency.blend";
    const ALPHA: &str = "pdfx.transparency.alpha";
    let gs = |base: &Base, add: &str| {
        let mut m = base.clone();
        m.page
            .push_str(" /Resources << /ExtGState << /G0 10 0 R >> >> /Contents 11 0 R");
        m.extra = vec![
            format!("<< /Type /ExtGState {add} >>"),
            common::stream("", "/G0 gs 0 0 1 1 re f"),
        ];
        m
    };
    let xobject = |base: &Base, dict: &str, more: Vec<String>| {
        let mut m = base.clone();
        m.page
            .push_str(" /Resources << /XObject << /X0 10 0 R >> >> /Contents 11 0 R");
        m.extra = vec![
            common::stream(dict, "0 0 1 1 re f"),
            common::stream("", "q 1 0 0 1 0 0 cm /X0 Do Q"),
        ];
        m.extra.extend(more);
        m
    };
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8";
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 1 1]";
    let mask = common::stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        "0",
    );
    for (base, part) in bases() {
        let warn = [&X1a2001, &X3_2002].contains(&part);
        let cases: Vec<(&str, Base, Option<&str>)> = vec![
            ("SMask None", gs(&base, "/SMask /None"), None),
            (
                "SMask dict",
                gs(&base, "/SMask << /S /Luminosity /G 12 0 R >>"),
                Some(SMASK),
            ),
            ("BM Normal", gs(&base, "/BM /Normal"), None),
            ("BM array", gs(&base, "/BM [/Compatible /Normal]"), None),
            ("BM Multiply", gs(&base, "/BM /Multiply"), Some(BLEND)),
            (
                "BM array Screen",
                gs(&base, "/BM [/Normal /Screen]"),
                Some(BLEND),
            ),
            ("CA 1", gs(&base, "/CA 1 /ca 1.0"), None),
            ("CA 0.5", gs(&base, "/CA 0.5"), Some(ALPHA)),
            ("ca 0", gs(&base, "/ca 0"), Some(ALPHA)),
            ("image", xobject(&base, image, Vec::new()), None),
            (
                "image SMask",
                xobject(&base, &format!("{image} /SMask 12 0 R"), vec![mask.clone()]),
                Some(SMASK),
            ),
            ("form", xobject(&base, form, Vec::new()), None),
            (
                "form group",
                xobject(
                    &base,
                    &format!("{form} /Group << /S /Transparency >>"),
                    Vec::new(),
                ),
                Some(GROUP),
            ),
            (
                "form group indirect",
                xobject(
                    &base,
                    &format!("{form} /Group 12 0 R"),
                    vec!["<< /Type /Group /S /Transparency /CS /DeviceCMYK >>".to_string()],
                ),
                Some(GROUP),
            ),
            (
                "page group",
                {
                    let mut m = base.clone();
                    m.page
                        .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
                    m
                },
                warn.then_some(GROUP),
            ),
        ];
        for (name, mutated, rule) in cases {
            let (errors, warnings) = added(&base, &mutated, part);
            let expected: BTreeSet<&str> = rule.into_iter().collect();
            let (want_errors, want_warnings) = if warn {
                (BTreeSet::new(), expected)
            } else {
                (expected, BTreeSet::new())
            };
            assert_eq!(errors, want_errors, "{} {name}: errors", part.name);
            assert_eq!(warnings, want_warnings, "{} {name}: warnings", part.name);
        }
    }
    let x4 = Base::x4();
    let report = gs(
        &x4,
        "/CA 0.5 /BM /Multiply /SMask << /S /Luminosity /G 12 0 R >>",
    )
    .report(Some(&X4));
    assert!(
        report
            .findings
            .iter()
            .all(|f| !f.rule.starts_with("pdfx.transparency.")),
        "{:#?}",
        report.findings
    );
}

/// Colour of the old parts (T24, `requirements.md` sections 2–4): X-1a by the letter (DeviceRGB,
/// colorimetric spaces, alternates other than DeviceGray and DeviceCMYK, any `/Default*` in
/// printing resources; `rg`/`RG` a warning); X-3 as X-4 over the spaces after
/// `/Default*`, which must be CIE-based of their components.
///
#[test]
fn color_by_part() {
    const DEVICE: &str = "pdfx.color.device_space";
    const CIE: &str = "pdfx.color.colorimetric_forbidden";
    const ALT: &str = "pdfx.color.alt_space";
    const DEFAULT: &str = "pdfx.color.default_forbidden";
    const DEFAULT_CIE: &str = "pdfx.color.default_colorimetric";
    const CMYK: &str = "0 0 0 1 k 0 0 1 1 re f";
    let colour = |base: &Base, spaces: &str, content: &str| {
        let mut m = base.clone();
        m.page.push_str(&format!(
            " /Resources << /ColorSpace << {spaces} >> >> /Contents 10 0 R"
        ));
        m.extra = vec![
            common::stream("", content),
            common::hex_stream("/N 4", &profile([2, 0x10], b"prtr", b"CMYK")),
            common::hex_stream("/N 3", &profile([2, 0x10], b"mntr", b"RGB ")),
            common::tint(1),
            common::stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1]",
                "{ pop 0 0 0 }",
            ),
        ];
        m
    };
    let lab = "[/Lab << /WhitePoint [0.9505 1 1.089] >>]";
    // (name, spaces, content, errors in X-1a, errors in X-3)
    type Case = (
        &'static str,
        String,
        String,
        Vec<&'static str>,
        Vec<&'static str>,
    );
    let cases: Vec<Case> = vec![
        (
            "DeviceCMYK",
            String::new(),
            CMYK.to_string(),
            vec![],
            vec![],
        ),
        (
            "rg drawn",
            String::new(),
            "1 0 0 rg 0 0 1 1 re f".to_string(),
            vec![DEVICE],
            vec![DEVICE],
        ),
        (
            "rg chosen",
            String::new(),
            "1 0 0 rg".to_string(),
            vec![],
            vec![],
        ),
        (
            "RG chosen",
            String::new(),
            "1 0 0 RG".to_string(),
            vec![],
            vec![],
        ),
        (
            "ICCBased CMYK",
            "/C4 [/ICCBased 11 0 R]".to_string(),
            "/C4 cs 0 0 0 1 sc 0 0 1 1 re f".to_string(),
            vec![CIE],
            vec![],
        ),
        (
            "Lab",
            format!("/L {lab}"),
            "/L cs 50 0 0 sc 0 0 1 1 re f".to_string(),
            vec![CIE],
            vec![],
        ),
        (
            "Separation alternate DeviceRGB",
            "/S [/Separation /Spot /DeviceRGB 14 0 R]".to_string(),
            "/S cs 1 sc 0 0 1 1 re f".to_string(),
            vec![ALT],
            vec![DEVICE],
        ),
        (
            "Separation alternate ICCBased RGB",
            "/S [/Separation /Spot [/ICCBased 12 0 R] 14 0 R]".to_string(),
            "/S cs 1 sc 0 0 1 1 re f".to_string(),
            vec![ALT],
            vec![],
        ),
        (
            "Separation alternate DeviceCMYK",
            "/S [/Separation /Spot /DeviceCMYK 13 0 R]".to_string(),
            "/S cs 1 sc 0 0 1 1 re f".to_string(),
            vec![],
            vec![],
        ),
        (
            "Indexed DeviceRGB",
            "/I [/Indexed /DeviceRGB 0 <000000>]".to_string(),
            "/I cs 0 sc 0 0 1 1 re f".to_string(),
            vec![DEVICE],
            vec![DEVICE],
        ),
        (
            "DefaultCMYK ICCBased",
            "/DefaultCMYK [/ICCBased 11 0 R]".to_string(),
            CMYK.to_string(),
            vec![DEFAULT, CIE],
            vec![],
        ),
        (
            "DefaultRGB ICCBased",
            "/DefaultRGB [/ICCBased 12 0 R]".to_string(),
            "1 0 0 rg 0 0 1 1 re f".to_string(),
            vec![DEFAULT, CIE],
            vec![],
        ),
        (
            "DefaultRGB unused",
            "/DefaultRGB [/ICCBased 12 0 R]".to_string(),
            CMYK.to_string(),
            vec![DEFAULT],
            vec![],
        ),
        (
            "DefaultGray of 4 components",
            "/DefaultGray [/ICCBased 11 0 R]".to_string(),
            CMYK.to_string(),
            vec![DEFAULT],
            vec![DEFAULT_CIE],
        ),
        (
            "DefaultRGB Lab",
            format!("/DefaultRGB {lab}"),
            CMYK.to_string(),
            vec![DEFAULT],
            vec![],
        ),
    ];
    for (base, part) in bases() {
        let x1a = [&X1a2001, &X1a2003].contains(&part);
        let clean = colour(&base, "", CMYK);
        assert!(
            clean.report(Some(part)).findings.is_empty(),
            "{}",
            part.name
        );
        for (name, spaces, content, in_x1a, in_x3) in &cases {
            let mutated = colour(&base, spaces, content);
            let (errors, warnings) = added(&clean, &mutated, part);
            let expected: BTreeSet<&str> =
                if x1a { in_x1a } else { in_x3 }.iter().copied().collect();
            assert_eq!(
                errors,
                expected,
                "{} {name}: {:#?}",
                part.name,
                mutated.report(Some(part)).unchecked
            );
            // X-1a: an `rg` or `RG` operator is a `device_space` warning, painted or not
            // (Annex A is informative); a painted DeviceRGB is the error.
            let operator = content
                .split_whitespace()
                .any(|token| token == "rg" || token == "RG");
            assert_eq!(
                warnings.contains(DEVICE),
                x1a && operator,
                "{} {name}: warnings {warnings:?}",
                part.name
            );
        }
    }
    // A Widget appearance is not printing: its colour and `/Default*` are free (T2).
    for (base, part) in bases() {
        let plain = widget(4, "0 0 1 1 re f", "", &base);
        let mut mutated = widget(4, "1 0 0 rg 0 0 1 1 re f", "", &base);
        swap(
            &mut mutated.extra[1],
            "/Resources << /Font",
            "/Resources << /ColorSpace << /DefaultRGB [/ICCBased 14 0 R] >> /Font",
        );
        mutated.extra.push(common::hex_stream(
            "/N 3",
            &profile([2, 0x10], b"mntr", b"RGB "),
        ));
        let (errors, _) = added(&plain, &mutated, part);
        assert!(errors.is_empty(), "{} Widget: {errors:?}", part.name);
    }
    // A TrapNet appearance prints (T2), but X-3:2002 leaves annotation colour free (§6.2.9).
    for (part, expected) in [
        (&X3_2002, vec![]),
        (&X3_2003, vec![DEVICE]),
        (&X1a2003, vec![DEVICE]),
    ] {
        let mut base = common::old_base(part.name, None);
        base.page.push_str(" /Annots [8 0 R]");
        swap(&mut base.info, "/Trapped /False", "/Trapped /True");
        let mut mutated = base.clone();
        swap(&mut mutated.trapnet, "/N 9 0 R", "/N 10 0 R");
        mutated.extra = vec![common::stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /PCM /DeviceCMYK",
            "1 0 0 rg 0 0 1 1 re f",
        )];
        let (errors, _) = added(&base, &mutated, part);
        assert_eq!(
            errors,
            expected.into_iter().collect(),
            "{} TrapNet",
            part.name
        );
    }
}

/// The matrix "mutation × part" against the expectations written from `requirements.md` section 7
/// (colorimetry, `Default*`, transparency, `TR2 /Default`, the `Tr 3` exemption, intent profile
/// versions) and sections 2–4 (`/RI`). Each cell is the pair (errors, warnings) the mutation adds
/// to the part's base (Principle (a)).
#[test]
fn matrix() {
    type Cell = (&'static [&'static str], &'static [&'static str]);
    const NONE: Cell = (&[], &[]);
    let parts: [&'static Part; 6] = [&X4, &X1_2001, &X1a2001, &X3_2002, &X1a2003, &X3_2003];
    let base_of = |part: &'static Part| match part.name {
        "PDF/X-4" => Base::x4(),
        "PDF/X-1:2001" => common::old_base("PDF/X-1:2001", None),
        _ => bases()
            .into_iter()
            .find(|(_, p)| *p == part)
            .map(|(b, _)| b)
            .unwrap(),
    };
    let page = |m: &mut Base, resources: &str, content: &str, more: Vec<String>| {
        m.page
            .push_str(&format!(" /Resources << {resources} >> /Contents 10 0 R"));
        m.extra = vec![common::stream("", content)];
        m.extra.extend(more);
    };
    let rgb_profile = || common::hex_stream("/N 3", &profile([2, 0x10], b"mntr", b"RGB "));
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";
    let version = |m: &mut Base, v: [u8; 2]| m.profile[8..10].copy_from_slice(&v);
    // (mutation, cells in the order of `parts`)
    type Mutation = Box<dyn Fn(&mut Base)>;
    let rows: Vec<(&str, Mutation, [Cell; 6])> = vec![
        (
            "DeviceRGB fill",
            Box::new(move |m| page(m, "", "1 0 0 rg 0 0 1 1 re f", vec![])),
            // X-1a: the painted DeviceRGB is the error, `rg` itself the warning.
            [
                (&["pdfx.color.device_space"], &[]),
                (&["pdfx.color.device_space"], &["pdfx.color.device_space"]),
                (&["pdfx.color.device_space"], &["pdfx.color.device_space"]),
                (&["pdfx.color.device_space"], &[]),
                (&["pdfx.color.device_space"], &["pdfx.color.device_space"]),
                (&["pdfx.color.device_space"], &[]),
            ],
        ),
        (
            "ICCBased RGB fill",
            Box::new(move |m| {
                page(
                    m,
                    "/ColorSpace << /R [/ICCBased 11 0 R] >>",
                    "/R cs 1 0 0 sc 0 0 1 1 re f",
                    vec![rgb_profile()],
                )
            }),
            [
                NONE,
                (&["pdfx.color.colorimetric_forbidden"], &[]),
                (&["pdfx.color.colorimetric_forbidden"], &[]),
                NONE,
                (&["pdfx.color.colorimetric_forbidden"], &[]),
                NONE,
            ],
        ),
        (
            "/DefaultRGB ICCBased and rg",
            Box::new(move |m| {
                page(
                    m,
                    "/ColorSpace << /DefaultRGB [/ICCBased 11 0 R] >>",
                    "1 0 0 rg 0 0 1 1 re f",
                    vec![rgb_profile()],
                )
            }),
            [
                NONE,
                (
                    &[
                        "pdfx.color.colorimetric_forbidden",
                        "pdfx.color.default_forbidden",
                    ],
                    &["pdfx.color.device_space"],
                ),
                (
                    &[
                        "pdfx.color.colorimetric_forbidden",
                        "pdfx.color.default_forbidden",
                    ],
                    &["pdfx.color.device_space"],
                ),
                NONE,
                (
                    &[
                        "pdfx.color.colorimetric_forbidden",
                        "pdfx.color.default_forbidden",
                    ],
                    &["pdfx.color.device_space"],
                ),
                NONE,
            ],
        ),
        (
            "/CA 0.5",
            Box::new(move |m| {
                page(
                    m,
                    "/ExtGState << /G0 11 0 R >>",
                    "/G0 gs 0 0 0 1 k 0 0 1 1 re f",
                    vec!["<< /Type /ExtGState /CA 0.5 >>".to_string()],
                )
            }),
            [
                NONE,
                (&[], &["pdfx.transparency.alpha"]),
                (&[], &["pdfx.transparency.alpha"]),
                (&[], &["pdfx.transparency.alpha"]),
                (&["pdfx.transparency.alpha"], &[]),
                (&["pdfx.transparency.alpha"], &[]),
            ],
        ),
        (
            "/TR2 /Default",
            Box::new(move |m| {
                page(
                    m,
                    "/ExtGState << /G0 11 0 R >>",
                    "/G0 gs 0 0 0 1 k 0 0 1 1 re f",
                    vec!["<< /Type /ExtGState /TR2 /Default >>".to_string()],
                )
            }),
            [
                NONE,
                (&["pdfx.gs.transfer"], &[]),
                (&["pdfx.gs.transfer"], &[]),
                (&["pdfx.gs.transfer"], &[]),
                (&["pdfx.gs.transfer"], &[]),
                (&["pdfx.gs.transfer"], &[]),
            ],
        ),
        (
            "font not embedded, only 3 Tr",
            Box::new(move |m| {
                page(
                    m,
                    "/Font << /F0 11 0 R >>",
                    "BT /F0 12 Tf 3 Tr (a) Tj ET",
                    vec![font.to_string()],
                )
            }),
            [
                NONE,
                (&["pdfx.font.embedded"], &[]),
                (&["pdfx.font.embedded"], &[]),
                (&["pdfx.font.embedded"], &[]),
                (&["pdfx.font.embedded"], &[]),
                (&["pdfx.font.embedded"], &[]),
            ],
        ),
        (
            "/RI in an ExtGState",
            Box::new(move |m| {
                page(
                    m,
                    "/ExtGState << /G0 11 0 R >>",
                    "/G0 gs 0 0 0 1 k 0 0 1 1 re f",
                    vec!["<< /Type /ExtGState /RI /Perceptual >>".to_string()],
                )
            }),
            [
                NONE,
                (&[], &["pdfx.intent.forbidden"]),
                (&[], &["pdfx.intent.forbidden"]),
                NONE,
                NONE,
                NONE,
            ],
        ),
        (
            "intent profile 2.4",
            Box::new(move |m| version(m, [2, 0x40])),
            [NONE; 6],
        ),
        (
            "intent profile 4.2",
            Box::new(move |m| version(m, [4, 0x20])),
            [
                NONE,
                (&["pdfx.oi.profile_version"], &[]),
                (&["pdfx.oi.profile_version"], &[]),
                (&["pdfx.oi.profile_version"], &[]),
                (&["pdfx.oi.profile_version"], &[]),
                (&["pdfx.oi.profile_version"], &[]),
            ],
        ),
    ];
    let mut wrong = Vec::new();
    for (name, mutate, cells) in &rows {
        for (part, (want_errors, want_warnings)) in parts.iter().zip(cells) {
            let base = base_of(part);
            let mut mutated = base.clone();
            mutate(&mut mutated);
            let (errors, warnings) = added(&base, &mutated, part);
            let set = |list: &[&'static str]| list.iter().copied().collect::<BTreeSet<_>>();
            if errors != set(want_errors) || warnings != set(want_warnings) {
                wrong.push(format!(
                    "{name} × {}: errors {errors:?}, warnings {warnings:?}",
                    part.name
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
