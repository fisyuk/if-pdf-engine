//! Mutation pairs of P1b (Principle (a)): the base B_p conforms to part p by the rules of P1b; one
//! mutation M_r is an edit of objects. Expectation: the `error` rules of M_r minus the rules of B_p
//! = E_r (by the rows of `requirements.md`), for `should` the same by `warning`.
use std::collections::BTreeSet;

use ifpdf_conform::{Carrier, Cause, Level, Options, Report, Verdict};
use ifpdf_model::Bytes;
use ifpdf_pdfx::{
    RULES, X1_2001, X1a2001, X1a2003, X3_2002, X3_2003, X4, X4p, X5g, check_bytes, old_variant,
};

mod common;
use common::{Base, VeraCase, oci, profile, swap, verapdf_agrees};

fn rules(report: &Report, level: Level) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == level)
        .map(|f| f.rule)
        .collect()
}

/// A mutation on the base of the part `part`: E_r by `error` and by `warning`.
fn pair(
    base: &Base,
    part: &'static ifpdf_conform::Part,
    errors: &[&str],
    warnings: &[&str],
    mutate: impl Fn(&mut Base),
) {
    let before = base.report(Some(part));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(part));
    let diff = |level| -> BTreeSet<&str> {
        rules(&after, level)
            .difference(&rules(&before, level))
            .copied()
            .collect()
    };
    assert_eq!(
        diff(Level::Error),
        errors.iter().copied().collect(),
        "error: {:#?}",
        after.findings
    );
    assert_eq!(
        diff(Level::Warning),
        warnings.iter().copied().collect(),
        "warning: {:#?}",
        after.findings
    );
}

#[test]
fn bases_have_no_findings() {
    // No X-4 rule is `NotImplemented` after P5: B_X4 conforms. B_X4p stays undetermined by its
    // external profile (`x4p_external_profile_is_unchecked`).
    for (base, part, verdict) in [
        (Base::x4(), &X4, Verdict::Conforms),
        (Base::x4p(), &X4p, Verdict::Undetermined),
    ] {
        let report = base.report(Some(part));
        assert!(report.findings.is_empty(), "{:#?}", report.findings);
        assert_eq!(report.verdict, verdict, "{:#?}", report.unchecked);
        let none = base.report(None);
        assert_eq!(none.part, Some(part));
        assert_eq!(none.claims.len(), 1);
        assert_eq!(none.claims[0].carrier, Carrier::Xmp);
        assert!(none.notes.iter().any(|note| note.code == "pdfx.id.copy"));
    }
}

#[test]
fn x4p_external_profile_is_unchecked() {
    let report = Base::x4p().report(Some(&X4p));
    for rule in [
        "pdfx.x4p.set",
        "pdfx.oi.profile_class",
        "pdfx.oi.profile_version",
        "pdfx.oi.channels",
    ] {
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.rule == rule && u.cause == Cause::File),
            "{rule}"
        );
    }
}

#[test]
fn identification() {
    let b = Base::x4();
    // Rollback 1: an X-4 claim only in /Info.
    pair(
        &b,
        &X4,
        &["pdfx.id.version", "pdfx.meta.info_xmp"],
        &[],
        |m| m.set("<pdfxid:", None),
    );
    pair(&b, &X4, &["pdfx.id.other_pdfxid"], &[], |m| {
        m.props.push("<pdfxid:Other>x</pdfxid:Other>".to_string())
    });
    // Rollback 8.
    pair(&b, &X4, &["pdfx.id.conformance_key"], &[], |m| {
        m.info.push_str(" /GTS_PDFXConformance (PDF/X-4)")
    });
    pair(&Base::x4p(), &X4p, &["pdfx.id.version"], &[], |m| {
        m.set(
            "<pdfxid:",
            Some("<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>"),
        );
        swap(&mut m.info, "(PDF/X-4p)", "(PDF/X-4)");
    });
}

#[test]
fn metadata() {
    let b = Base::x4();
    pair(
        &b,
        &X4,
        &[
            "pdfx.meta.present",
            "pdfx.meta.required",
            "pdfx.meta.file_ids",
            "pdfx.meta.info_xmp",
            "pdfx.trapped.value",
            "pdfx.id.version",
        ],
        &["pdfx.meta.recommended"],
        |m| swap(&mut m.catalog, "/Metadata 4 0 R ", ""),
    );
    pair(&b, &X4, &["pdfx.meta.prefixes"], &[], |m| {
        m.dc_prefix = "dcx".to_string()
    });
    // Rollback 6.
    pair(&b, &X4, &["pdfx.meta.unfiltered"], &[], |m| m.hex = true);
    pair(&b, &X4, &["pdfx.meta.info_xmp"], &[], |m| {
        swap(&mut m.info, "/Title (Title)", "/Title (Other)")
    });
    pair(&b, &X4, &["pdfx.meta.info_xmp"], &[], |m| {
        m.info.push_str(" /Company (Co)");
        m.props.push("<pdf:Company>Co</pdf:Company>".to_string());
    });
    pair(&b, &X4, &["pdfx.meta.version_encoding"], &[], |m| {
        swap(
            &mut m.info,
            "(PDF/X-4)",
            "<FEFF005000440046002F0058002D0034>",
        )
    });
    pair(&b, &X4, &["pdfx.meta.creator_single"], &[], |m| {
        m.info.push_str(" /Author (A)");
        m.props.push(
            "<DC:creator><rdf:Seq><rdf:li>A</rdf:li><rdf:li>B</rdf:li></rdf:Seq></DC:creator>"
                .to_string(),
        );
    });
    // Rollback 7.
    pair(&b, &X4, &["pdfx.meta.packet_header"], &[], |m| {
        m.header.push_str(" bytes=\"2048\"")
    });
    pair(&b, &X4, &["pdfx.meta.file_ids"], &[], |m| {
        m.set("<xmpMM:VersionID", None)
    });
    pair(&b, &X4, &[], &["pdfx.meta.document_uuid"], |m| {
        m.set(
            "<xmpMM:DocumentID",
            Some("<xmpMM:DocumentID>xmp.did:1</xmpMM:DocumentID>"),
        )
    });
    pair(&b, &X4, &["pdfx.meta.required"], &[], |m| {
        m.set("<xmp:MetadataDate", None)
    });
    // A date is a date; one without a time is one (15930-7, 6.10.2).
    for (value, found) in [
        ("yesterday", true),
        ("<rdf:Bag><rdf:li>2004-04-02</rdf:li></rdf:Bag>", true),
        ("2004-04-02", false),
    ] {
        let rule: &[&str] = if found { &["pdfx.meta.required"] } else { &[] };
        pair(&b, &X4, rule, &[], |m| {
            let date = format!("<xmp:MetadataDate>{value}</xmp:MetadataDate>");
            m.set("<xmp:MetadataDate", Some(&date))
        });
    }
    // A date of `/Info` in UTF-16BE (ISO 32000-2, 7.9.4).
    let own = "/CreationDate (D:20260101120000+01'00')";
    pair(&b, &X4, &[], &[], |m| {
        let wide = common::utf16("D:20260101120000+01'00'");
        swap(&mut m.info, own, &format!("/CreationDate {wide}"))
    });
    pair(&b, &X4, &["pdfx.meta.info_xmp"], &[], |m| {
        let wide = common::utf16("yesterday");
        swap(&mut m.info, own, &format!("/CreationDate {wide}"))
    });
    pair(
        &b,
        &X4,
        &["pdfx.meta.info_xmp"],
        &["pdfx.meta.recommended"],
        |m| m.set("<xmp:CreatorTool", None),
    );
    pair(&b, &X4, &["pdfx.trailer.id"], &[], |m| {
        swap(&mut m.trailer, " /ID [<0011> <0011>]", "")
    });
    pair(&b, &X4, &["pdfx.meta.wellformed"], &[], |m| {
        m.props.push("<pdf:Broken>".to_string())
    });
    // A name is given once in the packet (ISO 16684-1, 6.1), and once in each structure.
    let format = "<dc:format>application/pdf</dc:format>";
    pair(&b, &X4, &["pdfx.meta.wellformed"], &[], |m| {
        m.props.extend([format.to_string(), format.to_string()])
    });
    pair(&b, &X4, &[], &[], |m| {
        let item = format!("<rdf:li rdf:parseType=\"Resource\">{format}</rdf:li>");
        let bag = format!("<rdf:Bag>{item}{item}</rdf:Bag>");
        m.props
            .push(format!("<xmpMM:Ingredients>{bag}</xmpMM:Ingredients>"))
    });
    pair(
        &b,
        &X4,
        &["pdfx.trapped.value", "pdfx.meta.info_xmp"],
        &[],
        |m| m.set("<pdf:Trapped", Some("<pdf:Trapped>Unknown</pdf:Trapped>")),
    );
    pair(&b, &X4, &["pdfx.perms"], &[], |m| {
        m.catalog.push_str(" /Perms << /Foo 7 0 R >>")
    });
}

#[test]
fn trapping() {
    let mut b = Base::x4();
    b.page.push_str(" /Annots [8 0 R]");
    let mut trapped = b.clone();
    trapped.set("<pdf:Trapped", Some("<pdf:Trapped>True</pdf:Trapped>"));
    swap(&mut trapped.info, "/Trapped /False", "/Trapped /True");
    pair(&Base::x4(), &X4, &["pdfx.trapped.trapnet"], &[], |m| {
        m.page.push_str(" /Annots [8 0 R]")
    });
    pair(&trapped, &X4, &["pdfx.trapped.trapnet_keys"], &[], |m| {
        swap(&mut m.ap, "/DeviceCMYK", "/DeviceRGB")
    });
    pair(&trapped, &X4, &["pdfx.trapped.trapnet_keys"], &[], |m| {
        m.trapnet.push_str(" /FontFauxing [(F)]")
    });
}

#[test]
fn output_intent() {
    let b = Base::x4();
    pair(&b, &X4, &["pdfx.oi.count"], &[], |m| {
        swap(&mut m.catalog, " /OutputIntents [5 0 R]", "")
    });
    pair(&b, &X4, &["pdfx.oi.count"], &[], |m| {
        swap(&mut m.catalog, "[5 0 R]", "[5 0 R 5 0 R]")
    });
    pair(&b, &X4, &["pdfx.oi.identifier"], &[], |m| {
        swap(
            &mut m.intent,
            &format!("/OutputConditionIdentifier ({}) ", oci()),
            "",
        )
    });
    // Rollback 3: `Custom` is case-insensitive.
    pair(
        &b,
        &X4,
        &[],
        &["pdfx.oi.custom", "pdfx.oi.registry_entry"],
        |m| swap(&mut m.intent, oci(), "custom"),
    );
    pair(&b, &X4, &["pdfx.oi.registry_name"], &[], |m| {
        swap(
            &mut m.intent,
            "(http://www.color.org)",
            "(https://www.color.org)",
        )
    });
    pair(&b, &X4, &[], &[], |m| {
        swap(
            &mut m.intent,
            "(http://www.color.org)",
            "(HTTP://WWW.Color.org:80/)",
        )
    });
    pair(&b, &X4, &[], &["pdfx.oi.registry_entry"], |m| {
        swap(&mut m.intent, oci(), "Not In Registry")
    });
    pair(
        &b,
        &X4,
        &["pdfx.oi.registry_name"],
        &["pdfx.oi.registry_url"],
        |m| swap(&mut m.intent, "(http://www.color.org)", "(my registry)"),
    );
    // Rollback 5.
    pair(&b, &X4, &["pdfx.oi.profile_embedded"], &[], |m| {
        m.intent.push_str(" /DestOutputProfileRef << >>")
    });
    pair(&b, &X4, &["pdfx.oi.profile_embedded"], &[], |m| {
        swap(&mut m.intent, " /DestOutputProfile 6 0 R", "")
    });
    // Rollback 4.
    pair(&b, &X4, &["pdfx.oi.profile_class"], &[], |m| {
        m.profile = profile([2, 0x10], b"mntr", b"CMYK")
    });
    pair(&b, &X4, &["pdfx.oi.profile_version"], &[], |m| {
        m.profile = profile([4, 0x30], b"prtr", b"CMYK")
    });
    pair(&b, &X4, &[], &[], |m| {
        m.profile = profile([4, 0x20], b"prtr", b"CMYK")
    });
    pair(&b, &X4, &[], &[], |m| {
        m.profile = profile([2, 0x40], b"prtr", b"GRAY")
    });
    pair(&b, &X4, &["pdfx.oi.channels"], &[], |m| {
        m.profile = profile([2, 0x10], b"prtr", b"2CLR")
    });
    pair(&b, &X4, &[], &["pdfx.oi.condition"], |m| {
        swap(&mut m.intent, " /OutputCondition (Offset)", "")
    });
    pair(&b, &X4, &[], &["pdfx.oi.info"], |m| {
        m.intent = "/Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Not In Registry) \
                    /OutputCondition (Offset) /DestOutputProfile 6 0 R"
            .to_string()
    });
    let p = Base::x4p();
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        swap(
            &mut m.intent,
            " /CheckSum <00112233445566778899aabbccddeeff>",
            "",
        )
    });
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        swap(&mut m.intent, "/ProfileCS (CMYK)", "/ProfileCS (RGB)")
    });
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        swap(
            &mut m.intent,
            "/ICCVersion",
            "/ColorantTable [] /ICCVersion",
        )
    });
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        swap(&mut m.intent, "/F (http", "/EF << >> /F (http")
    });
    // Rollback 5 for X-4p: the profile and the reference together.
    pair(&p, &X4p, &["pdfx.x4p.profile_ref"], &[], |m| {
        m.intent.push_str(" /DestOutputProfile 6 0 R")
    });
}

#[test]
fn dates_compare_by_utc() {
    // Rollback 2: `D:20260101120000+01'00'` ↔ `2026-01-01T11:00:00Z` are equal (T42); the base
    // carries this.
    let base = Base::x4();
    assert!(base.info.contains("D:20260101120000+01'00'"));
    assert!(rules(&base.report(Some(&X4)), Level::Error).is_empty());
}

#[test]
fn claims_and_parts() {
    // Rollback 11: one X-1:2001 value in /Info and in XMP is one claim by /Info, without
    // id.version.
    let mut x1 = Base::x4();
    x1.set(
        "<pdfxid:",
        Some("<pdfxid:GTS_PDFXVersion>PDF/X-1:2001</pdfxid:GTS_PDFXVersion>"),
    );
    swap(&mut x1.info, "(PDF/X-4)", "(PDF/X-1:2001)");
    // X-1 wants an `A2B1` tag in the intent profile (15930-1 §6.3.2).
    x1.profile = common::with_a2b1(x1.profile);
    let report = x1.report(None);
    assert_eq!(report.part, Some(&X1_2001));
    assert_eq!(report.claims.len(), 1);
    assert_eq!(report.claims[0].carrier, Carrier::Info);
    assert!(report.findings.is_empty());
    // Every old-part rule has its variant, the "landing P6" `unchecked` are gone, so a file
    // without findings conforms.
    assert_eq!(report.verdict, Verdict::Conforms, "{:#?}", report.unchecked);
    // `pdfx.id.version` has its old variant: no finding, no `unchecked`.
    assert!(report.unchecked.iter().all(|u| u.rule != "pdfx.id.version"));
    // X-1a:2001 by GTS_PDFXConformance; the rules of the old part are 'landing P6'.
    let mut x1a = x1.clone();
    x1a.info.push_str(" /GTS_PDFXConformance (PDF/X-1a:2001)");
    let report = x1a.report(None);
    assert_eq!(report.part, Some(&X1a2001));
    assert!(report.findings.is_empty());
    assert!(
        report
            .unchecked
            .iter()
            .all(|u| !(old_variant(u.rule) && u.reason.contains("P6")))
    );
    // X-5g is recognized, the part is not supported; the identification notes (`/Info` is another
    // part) reach the report even without rules.
    let mut x5 = Base::x4();
    x5.set(
        "<pdfxid:",
        Some("<pdfxid:GTS_PDFXVersion>PDF/X-5g</pdfxid:GTS_PDFXVersion>"),
    );
    swap(&mut x5.info, "(PDF/X-4)", "(PDF/X-3:2002)");
    let report = x5.report(None);
    assert_eq!(report.part, Some(&X5g));
    assert_eq!(report.verdict, Verdict::Undetermined);
    assert!(
        report
            .unchecked
            .iter()
            .any(|u| u.reason.contains("is not supported"))
    );
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "pdfx.id.multiple"),
        "{:?}",
        report.notes
    );
    // Every version of the packet is a claim: the parts, their order and the notes.
    let twice =
        |version: &str| format!("<pdfxid:GTS_PDFXVersion>{version}</pdfxid:GTS_PDFXVersion>");
    let rows: [(&str, &str, &[&str], &[&str]); 4] = [
        (
            "PDF/X-4p",
            "/GTS_PDFXVersion (PDF/X-4)",
            &["PDF/X-4", "PDF/X-4p"],
            &["pdfx.id.copy", "pdfx.id.multiple"],
        ),
        ("PDF/X-9", "", &["PDF/X-4"], &["pdfx.id.unknown"]),
        (
            "<rdf:Bag><rdf:li>x</rdf:li></rdf:Bag>",
            "",
            &["PDF/X-4"],
            &[],
        ),
        (
            "PDF/X-1a:2003",
            "/GTS_PDFXVersion (PDF/X-1a:2003)",
            &["PDF/X-4", "PDF/X-1a:2003"],
            &["pdfx.id.copy", "pdfx.id.multiple"],
        ),
    ];
    for (other, info, parts, notes) in rows {
        let mut two = Base::x4();
        // The value that is no claim of the engine first, a second claim after X-4.
        let at = usize::from(parts.len() > 1);
        two.props.insert(at, twice(other));
        swap(&mut two.info, "/GTS_PDFXVersion (PDF/X-4)", info);
        let report = two.report(None);
        let found: Vec<&str> = report.claims.iter().map(|claim| claim.part.name).collect();
        assert_eq!(found, parts, "{other}");
        let mut codes: Vec<&str> = report.notes.iter().map(|note| note.code).collect();
        codes.retain(|code| code.starts_with("pdfx.id."));
        assert_eq!(codes, notes, "{other}: {:?}", report.notes);
    }
    // An unfamiliar value: no part is taken.
    let mut x6 = Base::x4();
    x6.set(
        "<pdfxid:",
        Some("<pdfxid:GTS_PDFXVersion>PDF/X-6</pdfxid:GTS_PDFXVersion>"),
    );
    swap(&mut x6.info, "(PDF/X-4)", "(PDF/X-6)");
    let report = x6.report(None);
    assert_eq!(report.verdict, Verdict::NotClaimed);
    // The identification notes reach the report even without a claim (T1: an unfamiliar value is
    // notes).
    let unknown: Vec<&str> = report
        .notes
        .iter()
        .filter(|note| note.code == "pdfx.id.unknown")
        .map(|note| note.text.as_str())
        .collect();
    assert_eq!(unknown.len(), 2, "{unknown:?}");
}

/// No rule of any part is `NotImplemented`, and no old part reports an unwritten variant.
/// "Rollback 10" (a `NotImplemented` rule blocks `Conforms`) stays covered by the toy set of
/// `ifpdf-conform` (`toy.pending`); this test held it on X-1a:2001 until stage D.
///
#[test]
fn no_rule_not_implemented() {
    for (rule, _) in RULES {
        assert!(
            !matches!(rule.status, ifpdf_conform::Status::NotImplemented { .. }),
            "{}",
            rule.id
        );
    }
    // No old part keeps the "landing P6" gate for any rule.
    for part in [&X1_2001, &X1a2001, &X3_2002, &X1a2003, &X3_2003] {
        let report = Base::x4().report(Some(part));
        assert!(
            report
                .unchecked
                .iter()
                .all(|u| !u.reason.starts_with("not implemented")),
            "{}: {:#?}",
            part.name,
            report.unchecked
        );
    }
}

#[test]
fn encrypted_input() {
    let mut b = Base::x4();
    b.trailer
        .push_str(" /Encrypt << /Filter /Standard /V 1 /R 2 /O <00> /U <00> /P -4 >>");
    let bytes = || Bytes::from(b.bytes());
    let opts = |part| Options {
        part,
        limits: Default::default(),
    };
    let report = check_bytes(bytes(), &opts(Some(&X4))).unwrap();
    assert_eq!(report.verdict, Verdict::Fails);
    assert_eq!(
        rules(&report, Level::Error),
        ["pdfx.encrypt"].into_iter().collect()
    );
    let report = check_bytes(bytes(), &opts(Some(&X1_2001))).unwrap();
    assert_eq!(report.verdict, Verdict::Undetermined);
    assert!(report.unchecked.iter().any(|u| u.rule == "pdfx.encrypt"));
    let error = check_bytes(bytes(), &opts(None)).unwrap_err();
    assert_eq!(error.code, "pdf.encrypted");
}

#[test]
fn deterministic_report() {
    // Rollback 9: the order of findings does not depend on the order of hashes.
    let mut b = Base::x4();
    b.props.push("<pdfxid:A>1</pdfxid:A>".to_string());
    b.props.push("<pdfxid:B>1</pdfxid:B>".to_string());
    b.info.push_str(" /GTS_PDFXConformance (x) /Company (Co)");
    b.props.push("<pdf:Company>Co</pdf:Company>".to_string());
    let json = || serde_json::to_string(&b.report(None)).unwrap();
    let first = json();
    for _ in 0..8 {
        assert_eq!(json(), first);
    }
}

/// Pairs of the P1b rules with veraPDF (`common::VeraCase`): the base is B_X4.
const VERA_CASES: [VeraCase; 6] = [
    // Row `pdfx.trailer.id`: the test also requires a non-empty `/ID` string; the synthetic one has
    // no `/ID`.
    VeraCase {
        name: "trailer_id",
        rule: "pdfx.trailer.id",
        tests: &[("6.1.3", "1")],
        mutate: |b| b.trailer = "/Info 7 0 R".to_string(),
    },
    // Row `pdfx.perms`: X-4 has `UR`, `UR3`, the test has `UR3`, `DocMDP`; the synthetic one is a
    // key outside both sets.
    VeraCase {
        name: "perms",
        rule: "pdfx.perms",
        tests: &[("6.1.12", "1")],
        mutate: |b| b.catalog.push_str(" /Perms << /Foo << /Type /Sig >> >>"),
    },
    // Row `pdfx.meta.present`: the conditions of `containsMetadata` are not seen in the expression;
    // the synthetic one has no `/Metadata`.
    VeraCase {
        name: "meta_present",
        rule: "pdfx.meta.present",
        tests: &[("6.6.2.1", "1")],
        mutate: |b| swap(&mut b.catalog, " /Metadata 4 0 R", ""),
    },
    // Row `pdfx.meta.packet_header`: in full.
    VeraCase {
        name: "packet_bytes",
        rule: "pdfx.meta.packet_header",
        tests: &[("6.6.2.1", "2"), ("6.6.2.1", "3")],
        mutate: |b| b.header.push_str(" bytes=\"1234\""),
    },
    VeraCase {
        name: "packet_encoding",
        rule: "pdfx.meta.packet_header",
        tests: &[("6.6.2.1", "2"), ("6.6.2.1", "3")],
        mutate: |b| b.header.push_str(" encoding=\"UTF-8\""),
    },
    // Row `pdfx.meta.wellformed`: the test also checks conformance to the XMP specification; the
    // synthetic one is wrong XML (an unclosed element).
    VeraCase {
        name: "wellformed",
        rule: "pdfx.meta.wellformed",
        tests: &[("6.6.2.1", "4")],
        mutate: |b| b.props.push("<pdf:Keywords>k".to_string()),
    },
];

/// Principle (d): synthetics of P1b (`common::verapdf_agrees`).
#[test]
fn verapdf_agrees_on_p1b_pairs() {
    verapdf_agrees("p1b", &Base::x4(), &VERA_CASES);
}
