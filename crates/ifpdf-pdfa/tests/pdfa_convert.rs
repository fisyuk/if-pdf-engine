//! `convert` and `write`.
mod common;

use std::collections::BTreeSet;

use ifpdf_conform::{Limits, Options, Part, Status, Strength, Verdict};
use ifpdf_cos::{Bytes, SaveOptions};
use ifpdf_model::Document;
use ifpdf_pdfa::{A1A, A1B, A2A, A2B, A2U, A3B, A4, Class, Converted, PdfaTarget, Policy, RULES};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default()).expect("opens")
}

fn target(part: &'static ifpdf_conform::Part, policy: Policy) -> PdfaTarget {
    PdfaTarget {
        part,
        policy,
        output_intent: None,
        device_defaults: None,
        date: None,
        flatten: None,
        fonts: None,
    }
}

fn convert(
    doc: &mut Document,
    part: &'static ifpdf_conform::Part,
    policy: Policy,
) -> Result<Converted, ifpdf_conform::Error> {
    ifpdf_pdfa::convert(doc, &target(part, policy), &Limits::default())
}

/// `Shall` rules of `part` not implemented yet (out of `DONE` by a rollback): they are `unchecked`
/// on every file, so they alone keep R1 from the claim.
fn pending(part: &'static Part) -> BTreeSet<&'static str> {
    RULES
        .iter()
        .filter(|entry| {
            matches!(entry.rule.status, Status::NotImplemented { .. })
                && entry.rule.strength == Strength::Shall
                && entry.rule.clause(part).is_some()
                && !matches!(entry.class, Class::Writer | Class::Claim)
        })
        .map(|entry| entry.rule.id)
        .collect()
}

/// The set of objects the document changed in memory.
fn changed(doc: &Document) -> Vec<ifpdf_cos::ObjId> {
    doc.store().changed().collect()
}

/// A file without XMP: the packet is made from `/Info`, R1 keeps from the claim only the
/// rules not implemented yet (none: the claim is allowed) at every target part, and a plain save of the result carries no `pdfaid` (the claim comes only from
/// `write`).
#[test]
fn packet_from_info_and_no_claim_without_write() {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
    ];
    objects.push(
        b"<< /Title (A title) /Producer (pdfe test) /CreationDate (D:20240102030405Z) >>".to_vec(),
    );
    let input = common::pdf(&objects, &format!("{} /Info 4 0 R", common::ID));
    for part in [&A1B, &A2B, &A3B] {
        let mut doc = open(&input);
        let converted = convert(&mut doc, part, Policy::Keep).expect("converts");
        assert!(!converted.unchanged);
        let kept: BTreeSet<_> = converted.kept.iter().map(|item| item.rule).collect();
        let pending = pending(part);
        assert_eq!(kept, pending);
        assert_eq!(converted.claimable, pending.is_empty());
        assert!(converted.fixed.iter().any(|step| step.kind == "xmp"));
        // R1 by the target part has no error finding outside the rules the claim closes.
        let report = ifpdf_pdfa::check(
            &doc,
            &Options {
                part: Some(part),
                limits: Limits::default(),
            },
        )
        .expect("checks");
        assert_eq!(report.findings, converted.after.findings);
        assert!(report.claims.is_empty());
        let saved = doc.save(&SaveOptions::default()).expect("saves");
        let again = open(&saved.bytes);
        let report = ifpdf_pdfa::check(&again, &Options::default()).expect("checks");
        assert!(report.claims.is_empty(), "{:?}", report.claims);
        assert_eq!(report.verdict, Verdict::NotClaimed);
    }
}

/// Refusals at any policy, before any edit: a part 4 target, PDF 2.0 and a signed file
/// (`/SigFlags` of the form dictionary, ISO 32000-1, 12.7.2).
#[test]
fn refusals_before_any_edit() {
    let input = common::minimal(None);
    let mut doc = open(&input);
    let error = convert(&mut doc, &A4, Policy::Keep).expect_err("refused");
    assert_eq!(error.code, ifpdf_pdfa::TARGET);
    let mut two = input.clone();
    two[5..8].copy_from_slice(b"2.0");
    let mut doc = open(&two);
    for policy in [Policy::Keep, Policy::Remove, Policy::Fail] {
        let error = convert(&mut doc, &A2B, policy).expect_err("refused");
        assert_eq!(error.code, ifpdf_pdfa::VERSION);
        assert!(changed(&doc).is_empty());
    }
    let signed = common::content::catalogued(
        "/AcroForm << /Fields [] /SigFlags 3 >>",
        "",
        "/Resources << >>",
        b"",
        vec![],
    );
    // The same file without the mark is not refused: the refusal rests on the mark.
    for policy in [Policy::Keep, Policy::Remove, Policy::Fail] {
        let mut doc = open(&signed);
        let error = convert(&mut doc, &A2B, policy).expect_err("refused");
        assert_eq!(error.code, ifpdf_pdfa::SIGNED, "{policy:?}");
        assert!(changed(&doc).is_empty(), "{policy:?}");
    }
}

/// The earlier claim of another part or of another level is dropped with its warning:
/// `pdfa.part_changed` for a file that claimed part 1, `pdfa.level_changed` for one that claimed
/// level A of the target part, never both; the document holds no claim until `write`.
///
#[test]
fn earlier_claims_are_dropped_with_a_warning() {
    for (digit, level, code, other) in [
        (
            "1",
            "B",
            ifpdf_pdfa::PART_CHANGED,
            ifpdf_pdfa::LEVEL_CHANGED,
        ),
        (
            "2",
            "A",
            ifpdf_pdfa::LEVEL_CHANGED,
            ifpdf_pdfa::PART_CHANGED,
        ),
    ] {
        let packet = common::packet(&common::claim_elements(digit, level));
        let mut doc = open(&common::minimal(Some(&packet)));
        let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
        assert_eq!(converted.before.claims.len(), 1, "{digit}{level}");
        let codes: Vec<_> = converted.warnings.iter().map(|note| note.code).collect();
        assert!(codes.contains(&code), "{digit}{level}: {codes:?}");
        assert!(!codes.contains(&other), "{digit}{level}: {codes:?}");
        let report = ifpdf_pdfa::check(&doc, &Options::default()).expect("checks");
        assert!(report.claims.is_empty(), "{:?}", report.claims);
    }
}

/// A violation of class `Cannot` (and a removal that lands later): `Remove` and `Fail` refuse
/// on the plan with the document unchanged; `Keep` converts without a claim.
#[test]
fn policies_on_a_file_that_cannot_conform() {
    let input = common::full();
    for policy in [Policy::Remove, Policy::Fail] {
        let mut doc = open(&input);
        let error = convert(&mut doc, &A2B, policy).expect_err("refused");
        assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
        assert!(changed(&doc).is_empty(), "{policy:?}");
    }
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    assert!(!converted.claimable);
    assert!(
        converted
            .warnings
            .iter()
            .any(|note| note.code == ifpdf_pdfa::NO_CLAIM)
    );
    assert!(
        converted
            .warnings
            .iter()
            .any(|note| note.code == ifpdf_pdfa::KEPT)
    );
}

/// A file without XMP converted under `Keep`: claimable exactly when no rule is pending.
fn converted_minimal(part: &'static Part) -> (Document, Converted) {
    let mut doc = open(&common::minimal(None));
    let converted = convert(&mut doc, part, Policy::Keep).expect("converts");
    assert_eq!(converted.claimable, pending(part).is_empty());
    (doc, converted)
}

/// `write` with the claim: the output conforms and claims the part once; while a rule is
/// pending the re-check of the output cannot give `Conforms`, so the claim is dropped
/// again and the error is `conform.writer`.
#[test]
fn write_claims_only_a_conforming_output() {
    for part in [&A1B, &A2B, &A3B] {
        let (mut doc, mut converted) = converted_minimal(part);
        converted.claimable = true;
        match ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()) {
            Ok(written) => {
                assert!(pending(part).is_empty());
                let out = open(&written.saved.bytes);
                let report = ifpdf_pdfa::check(&out, &Options::default()).expect("checks");
                assert_eq!(report.claims.len(), 1);
                assert_eq!(report.claims.first().map(|claim| claim.part), Some(part));
                assert_eq!(report.verdict, Verdict::Conforms);
            }
            Err(error) => {
                assert!(!pending(part).is_empty(), "{error:?}");
                assert_eq!(error.code, ifpdf_conform::WRITER);
                let report = ifpdf_pdfa::check(&doc, &Options::default()).expect("checks");
                assert!(report.claims.is_empty(), "{:?}", report.claims);
            }
        }
    }
}

/// `write` re-checks a claimed output whatever `convert` said: a `Converted` marked claimable by
/// hand for a file that keeps violations gives `conform.writer`, and the claim `write` put into the
/// packet is dropped again (Principle (e)). Does not depend on pending rules.
///
#[test]
fn write_refuses_a_claim_the_output_does_not_hold() {
    let mut doc = open(&common::full());
    let mut converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    assert!(!converted.claimable);
    converted.claimable = true;
    let error = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect_err("refused");
    assert_eq!(error.code, ifpdf_conform::WRITER);
    let report = ifpdf_pdfa::check(&doc, &Options::default()).expect("checks");
    assert!(report.claims.is_empty(), "{:?}", report.claims);
}

/// The bytes at the offset the last `startxref` names (ISO 32000-1, 7.5.5).
fn xref_section(bytes: &[u8]) -> &[u8] {
    let at = bytes
        .windows(9)
        .rposition(|window| window == b"startxref")
        .expect("startxref");
    let digits: String = bytes[at + 9..]
        .iter()
        .skip_while(|byte| byte.is_ascii_whitespace())
        .take_while(|byte| byte.is_ascii_digit())
        .map(|&byte| char::from(byte))
        .collect();
    &bytes[digits.parse::<usize>().expect("offset")..]
}

/// Save options of `write` by part (design, "API"). An input with a cross-reference stream: part 1
/// gets a classic table (keyword `xref`, ISO 32000-1, 7.5.4), parts 2 and 3 keep the layout of the
/// source. An object nothing refers to is in the input and in no output.
#[test]
fn write_layout_by_part_and_no_unreachable_objects() {
    let compact = open(&common::minimal(None))
        .save(&SaveOptions {
            layout: ifpdf_cos::Layout::Compact,
            ..SaveOptions::default()
        })
        .expect("saves")
        .bytes
        .to_vec();
    assert!(!xref_section(&compact).starts_with(b"xref"));
    let orphan = common::content::page("", b"", vec![b"<< /PdfeOrphan 1 >>".to_vec()]);
    let holds = |bytes: &[u8]| bytes.windows(11).any(|window| window == b"/PdfeOrphan");
    assert!(holds(&orphan));
    for (part, table) in [(&A1B, true), (&A2B, false), (&A3B, false)] {
        let mut doc = open(&compact);
        let converted = convert(&mut doc, part, Policy::Keep).expect("converts");
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        assert_eq!(
            xref_section(&written.saved.bytes).starts_with(b"xref"),
            table,
            "{}",
            part.name
        );
        let mut doc = open(&orphan);
        let converted = convert(&mut doc, part, Policy::Keep).expect("converts");
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        assert!(xref_section(&written.saved.bytes).starts_with(b"xref"));
        assert!(!holds(&written.saved.bytes), "{}", part.name);
    }
}

/// `write` without the claim: the output has no `pdfaid` and no violation beyond R1; the
/// same input and target give the same bytes.
#[test]
fn write_without_claim_is_deterministic() {
    let run = || {
        let mut doc = open(&common::full());
        let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
        assert!(!converted.claimable);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        written.saved.bytes.to_vec()
    };
    let first = run();
    assert_eq!(first, run());
    let out = open(&first);
    let report = ifpdf_pdfa::check(&out, &Options::default()).expect("checks");
    assert!(report.claims.is_empty());
}

// Checks of P4a.

const PAGE: &[u8] = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>";

/// The catalog packet of a written file.
fn packet_of(bytes: &[u8]) -> Option<ifpdf_xmp::Packet> {
    let doc = open(bytes);
    let ifpdf_cos::Object::Ref(id) = doc.catalog().get(b"Metadata")? else {
        return None;
    };
    let parsed = doc.get(*id).ok()??;
    let ifpdf_cos::Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let budget = ifpdf_xmp::XMP_BUDGET;
    let mut data = Vec::new();
    doc.store()
        .decode(
            stream,
            budget,
            &mut ifpdf_cos::filter::Work::new(budget),
            |block| data.extend_from_slice(block),
        )
        .ok()?;
    ifpdf_xmp::parse(&data).ok()
}

/// A file of catalog, pages, one page, `/Info` (object 4) and a catalog packet (object 5).
fn with_info(info: &str, packet: Option<&[u8]>) -> Vec<u8> {
    let catalog = if packet.is_some() {
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 5 0 R >>".to_vec()
    } else {
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()
    };
    let mut objects = vec![
        catalog,
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        PAGE.to_vec(),
        info.as_bytes().to_vec(),
    ];
    if let Some(packet) = packet {
        objects.push(common::metadata(packet));
    }
    common::pdf(&objects, &format!("{} /Info 4 0 R", common::ID))
}

/// A packet with `bytes` and `encoding` in its header (6.6.2.1-2, -3; part 1 — 6.7.5-1, -2)
/// and `description` as its `rdf:RDF` content.
fn header_packet(description: &str) -> Vec<u8> {
    let packet = common::packet(description);
    let text = String::from_utf8(packet).expect("UTF-8");
    text.replacen(
        "id=\"W5M0MpCehiHzreSzNTczkc9d\"?>",
        "id=\"W5M0MpCehiHzreSzNTczkc9d\" bytes=\"2048\" encoding=\"UTF-8\"?>",
        1,
    )
    .into_bytes()
}

const PROPERTIES: &str = "<rdf:Description rdf:about=\"\" \
    xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
    xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">\
    <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Title X</rdf:li></rdf:Alt></dc:title>\
    <xmp:CreatorTool>Tool</xmp:CreatorTool>\
    <xmp:ModifyDate>2024-01-02T03:04:05Z</xmp:ModifyDate>\
    <xmp:MetadataDate>2024-01-02T03:04:05Z</xmp:MetadataDate>\
    <pdf:Producer>Producer</pdf:Producer></rdf:Description>";

/// Synthetic inputs with `Fix` violations of this landing.
fn fix_cases() -> Vec<(&'static str, Vec<u8>)> {
    let info =
        "<< /Title (Title X) /Creator (Tool) /Producer (Producer) /ModDate (D:20240102030405Z) >>";
    // 6.1.9-1 (part 1 — 6.1.8-1): `>>` then `endobj` on one line.
    let tight = {
        let objects = vec![
            b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
            b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >> endobj\n".to_vec(),
        ];
        common::framed_pdf(&objects, common::ID)
    };
    // The same violation only in a body of an earlier revision: the live body of object 3
    // comes in the update.
    let revised = {
        let mut bytes = tight.clone();
        let start = bytes.len();
        let body = b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>\nendobj\n";
        bytes.extend_from_slice(body);
        let xref = bytes.len();
        let prev = String::from_utf8_lossy(&tight)
            .rsplit("startxref\n")
            .next()
            .and_then(|tail| tail.lines().next())
            .and_then(|line| line.trim().parse::<usize>().ok())
            .expect("startxref");
        bytes.extend_from_slice(
            format!(
                "xref\n3 1\n{start:010} 00000 n\r\ntrailer\n<< /Size 4 /Root 1 0 R {} /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n",
                common::ID
            )
            .as_bytes(),
        );
        bytes
    };
    vec![
        ("no_xmp", with_info(info, None)),
        (
            "header_attributes",
            with_info(info, Some(&header_packet(PROPERTIES))),
        ),
        (
            "info_mismatch",
            with_info(
                "<< /Title (Other title) /Producer (Producer) >>",
                Some(&common::packet(PROPERTIES)),
            ),
        ),
        ("endobj_without_eol", tight),
        ("earlier_revision", revised),
    ]
}

/// K8: every `Fix` violation of these inputs is gone in R1, R1 keeps only the pending rules
/// from the claim, and veraPDF 1.30.4 accepts the written output: with the claim when R1
/// allows it, else everything but the identification rules (6.6.4; part 1 — 6.7.11).
#[test]
fn converted_outputs_pass_verapdf() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-convert-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let cases = fix_cases();
    for (flavour, part) in [
        (Flavour::A1b, &A1B),
        (Flavour::A2b, &A2B),
        (Flavour::A3b, &A3B),
    ] {
        let dir = root.join(part.name.replace('/', "-"));
        std::fs::create_dir_all(&dir).expect("folder");
        let mut claimed = Vec::new();
        for (name, input) in &cases {
            let mut doc = open(input);
            let converted = convert(&mut doc, part, Policy::Keep).expect("converts");
            let kept: BTreeSet<_> = converted.kept.iter().map(|item| item.rule).collect();
            assert_eq!(kept, pending(part), "{} {name}", part.name);
            // Parts 2 and 3 only note an `/Info` mismatch (6.6.3, "should").
            let fix = *name != "info_mismatch" || part.name == A1B.name;
            assert_eq!(!converted.fixed.is_empty(), fix, "{} {name}", part.name);
            let written =
                ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
            claimed.push(converted.claimable);
            std::fs::write(dir.join(format!("{name}.pdf")), &*written.saved.bytes).expect("file");
        }
        let Some(vera) = &vera else {
            continue;
        };
        let run = vera.validate(&dir, flavour);
        let identification = if part.name == A1B.name {
            "6.7.11"
        } else {
            "6.6.4"
        };
        for ((name, _), claimed) in cases.iter().zip(claimed) {
            let outcome = run.files.get(&format!("{name}.pdf")).expect("file outcome");
            let Outcome::Validated { compliant, rules } = outcome else {
                panic!("{} {name}: {outcome:?}", part.name);
            };
            if claimed {
                assert!(compliant, "{} {name}: {rules:?}", part.name);
            } else {
                let other: Vec<_> = rules
                    .iter()
                    .filter(|rule| rule.status == "failed" && rule.clause != identification)
                    .collect();
                assert!(other.is_empty(), "{} {name}: {other:?}", part.name);
            }
        }
    }
}

/// Untouched objects are byte for byte the input; a live body with a byte violation is
/// rewritten by value; a body of an earlier revision is not copied.
#[test]
fn untouched_objects_keep_their_bytes() {
    for (name, input) in fix_cases() {
        let mut doc = open(&input);
        let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let output =
            ifpdf_cos::File::open(written.saved.bytes.clone(), &ifpdf_cos::Limits::default())
                .expect("output opens");
        ifpdf_cos::testing::compare::compare(doc.store(), &output, &BTreeSet::new())
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let report = ifpdf_pdfa::check(
            &open(&written.saved.bytes),
            &Options {
                part: Some(&A2B),
                limits: Limits::default(),
            },
        )
        .expect("checks");
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.rule == "pdfa2:6.1.9-1"),
            "{name}"
        );
    }
}

/// T105: a packet the model holds is written anew with every input property and its value;
/// `date: None` keeps the input dates, a `date` sets `/ModDate`, `xmp:ModifyDate` and
/// `xmp:MetadataDate` to one value.
#[test]
fn packet_within_the_model_keeps_its_properties() {
    let info =
        "<< /Title (Title X) /Creator (Tool) /Producer (Producer) /ModDate (D:20240102030405Z) >>";
    let input = with_info(info, Some(&header_packet(PROPERTIES)));
    let before = ifpdf_xmp::parse(&header_packet(PROPERTIES)).expect("parses");
    let date = ifpdf_conform::Date::parse_xmp("2025-06-07T08:09:10Z").expect("date");
    for date in [None, Some(date)] {
        let mut doc = open(&input);
        let target = PdfaTarget {
            part: &A2B,
            policy: Policy::Keep,
            output_intent: None,
            device_defaults: None,
            date,
            flatten: None,
            fonts: None,
        };
        let converted =
            ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let after = packet_of(&written.saved.bytes).expect("packet");
        assert!(after.header().is_some_and(|header| header.bytes.is_none()));
        for property in before.properties() {
            let now = after
                .get(&property.uri, &property.name)
                .expect("property kept");
            if date.is_some() && property.name.ends_with("Date") {
                continue;
            }
            assert_eq!(now.value, property.value, "{}", property.name);
        }
        if let Some(date) = date {
            let xmp = ifpdf_xmp::Value::Text(date.xmp().expect("xmp date"));
            for name in ["ModifyDate", "MetadataDate"] {
                let value = &after
                    .get("http://ns.adobe.com/xap/1.0/", name)
                    .expect(name)
                    .value;
                assert_eq!(value, &xmp);
            }
            let out = open(&written.saved.bytes);
            let modified = out.info().and_then(|info| info.get(b"ModDate")).cloned();
            assert_eq!(
                modified,
                Some(ifpdf_cos::Object::Str(date.pdf().expect("pdf date")))
            );
        }
    }
}

/// T105: a packet outside the model (a qualifier the model drops, a `truncated` value) — `Keep` gives no claim
/// and `pdfa.no_claim`, `Remove` refuses with `pdfa.cannot_conform`. A packet that does not
/// parse is class `Remove`: kept under `Keep`, refused under `Fail`, made anew from `/Info`
/// under `Remove` (`pdfa.removed`).
#[test]
fn packets_outside_the_model_and_broken() {
    let info = "<< /Title (Title X) >>";
    let outside = common::packet(
        "<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
         <dc:format xml:lang=\"en\">application/pdf</dc:format></rdf:Description>",
    );
    // A value nested deeper than the model holds: a `truncated` packet.
    let depth = ifpdf_xmp::XMP_DEPTH + 8;
    let truncated = common::packet(&format!(
        "<rdf:Description rdf:about=\"\" xmlns:ex=\"http://example.com/ns/\">{}x{}</rdf:Description>",
        "<ex:a rdf:parseType=\"Resource\">".repeat(depth),
        "</ex:a>".repeat(depth)
    ));
    for packet in [&outside, &truncated] {
        let mut doc = open(&with_info(info, Some(packet)));
        let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
        assert!(!converted.claimable);
        assert!(
            converted
                .warnings
                .iter()
                .any(|note| note.code == ifpdf_pdfa::NO_CLAIM)
        );
        assert!(
            converted
                .kept
                .iter()
                .any(|item| item.reason.contains("outside the model"))
        );
        let mut doc = open(&with_info(info, Some(packet)));
        let error = convert(&mut doc, &A2B, Policy::Remove).expect_err("refused");
        assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
        assert!(changed(&doc).is_empty());
    }

    let broken = b"<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF".to_vec();
    let input = with_info(info, Some(&broken));
    let mut doc = open(&input);
    let error = convert(&mut doc, &A2B, Policy::Fail).expect_err("refused");
    assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    assert!(
        converted
            .kept
            .iter()
            .any(|item| item.reason.contains("does not parse"))
    );
    assert!(!changed(&doc).iter().any(|id| id.num == 5));
    let mut doc = open(&input);
    // Under `Remove` the pending rules refuse on the plan; with none pending the packet is
    // made anew from `/Info`.
    match convert(&mut doc, &A2B, Policy::Remove) {
        Ok(converted) => {
            assert!(pending(&A2B).is_empty());
            assert!(
                converted
                    .warnings
                    .iter()
                    .any(|note| note.code == ifpdf_pdfa::REMOVED)
            );
            let written =
                ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
            let packet = packet_of(&written.saved.bytes).expect("packet");
            assert!(
                packet
                    .get("http://purl.org/dc/elements/1.1/", "title")
                    .is_some()
            );
        }
        Err(error) => {
            assert!(!pending(&A2B).is_empty());
            assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
            assert!(changed(&doc).is_empty());
        }
    }
}

/// Equal repeats of a property or a field are written once and the output claims; repeats that
/// differ block the claim and stay as they are, unless the property leaves anyway.
#[test]
fn repeated_properties_are_written_once_when_equal() {
    const DC: &str = "http://purl.org/dc/elements/1.1/";
    let packet = |fields: &str| {
        let more = "xmlns:foo=\"http://example.com/foo/\" \
                    xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\" \
                    xmlns:stRef=\"http://ns.adobe.com/xap/1.0/sType/ResourceRef#\"";
        let body = PROPERTIES.replacen("xmlns:dc", &format!("{more} xmlns:dc"), 1);
        header_packet(&body.replace("</rdf:Description>", &format!("{fields}</rdf:Description>")))
    };
    let format = |text: &str| format!("<dc:format>{text}</dc:format>");
    let reference = |ids: [&str; 2]| {
        let ids = ids.map(|id| format!("<stRef:documentID>{id}</stRef:documentID>"));
        let open = "<xmpMM:DerivedFrom rdf:parseType=\"Resource\">";
        format!("{open}{}</xmpMM:DerivedFrom>", ids.concat())
    };
    let info =
        "<< /Title (Title X) /Creator (Tool) /Producer (Producer) /ModDate (D:20240102030405Z) >>";
    let repeats = |bytes: &[u8]| {
        let shape = ifpdf_xmp::shape(bytes).expect("reads").with_repeats();
        let mut faults = shape.violations.iter();
        faults.any(|item| item.fault == ifpdf_xmp::Fault::Repeated)
    };
    for (fields, good) in [
        (format("application/pdf").repeat(2), true),
        (reference(["uuid:1", "uuid:1"]), true),
        (
            format!("{}{}", format("application/pdf"), format("text/plain")),
            false,
        ),
        (reference(["uuid:1", "uuid:2"]), false),
        // Undescribed: both leave under `Remove`, whatever they say.
        ("<foo:Bar>1</foo:Bar><foo:Bar>2</foo:Bar>".to_owned(), true),
    ] {
        let text = packet(&fields);
        assert!(repeats(&text), "{fields}");
        let input = with_info(info, Some(&text));
        for part in [&A1B, &A2B] {
            let mut doc = open(&input);
            let converted = convert(&mut doc, part, Policy::Remove);
            if !good {
                assert_eq!(
                    converted.expect_err(&fields).code,
                    ifpdf_pdfa::CANNOT_CONFORM
                );
                let mut doc = open(&input);
                let converted = convert(&mut doc, part, Policy::Keep).expect("converts");
                assert!(!converted.claimable, "{fields}");
                assert!(!changed(&doc).iter().any(|id| id.num == 5), "{fields}");
                continue;
            }
            let converted = converted.expect(&fields);
            assert!(converted.claimable, "{fields}: {:?}", converted.kept);
            let written =
                ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
            let after = packet_of(&written.saved.bytes).expect("packet");
            assert!(
                !repeats(&ifpdf_xmp::write(&after).expect("writes")),
                "{fields}"
            );
            let kept = after.get(DC, "format").map(|property| &property.value);
            let given = ifpdf_xmp::Value::Text("application/pdf".to_owned());
            assert_eq!(kept, fields.contains("dc:format").then_some(&given));
        }
    }
    // The packet of a page.
    for (second, good) in [("application/pdf", true), ("text/plain", false)] {
        let body = format!(
            "<rdf:Description rdf:about=\"\" xmlns:dc=\"{DC}\">{}{}</rdf:Description>",
            format("application/pdf"),
            format(second)
        );
        let input = common::pdf(
            &[
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Metadata 4 0 R >>".to_vec(),
                common::metadata(&common::packet(&body)),
            ],
            common::ID,
        );
        let converted = convert(&mut open(&input), &A2B, Policy::Remove);
        assert_eq!(converted.is_ok_and(|done| done.claimable), good, "{second}");
    }
}

/// Principle 5: two processes, the same input and target — the same bytes.
#[test]
fn two_processes_write_the_same_bytes() {
    const CHILD: &str = "PDFE_PDFA_CONVERT_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let mut doc = open(&with_info(
            "<< /Title (Title X) /Producer (Producer) >>",
            Some(&header_packet(PROPERTIES)),
        ));
        let converted = convert(&mut doc, &A1B, Policy::Keep).expect("converts");
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        std::fs::write(path, &*written.saved.bytes).expect("output");
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdfe-pdfa-two-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("folder");
    let exe = std::env::current_exe().expect("test binary");
    let mut outputs = Vec::new();
    for run in 0..2 {
        let path = dir.join(format!("{run}.pdf"));
        let status = std::process::Command::new(&exe)
            .args([
                "--exact",
                "two_processes_write_the_same_bytes",
                "--test-threads",
                "1",
            ])
            .env(CHILD, &path)
            .status()
            .expect("child runs");
        assert!(status.success());
        outputs.push(std::fs::read(&path).expect("output"));
    }
    assert_eq!(outputs.first(), outputs.get(1));
    assert!(outputs.first().is_some_and(|bytes| !bytes.is_empty()));
}

/// Our claimed output converted again: R0 `Conforms`, the document is not changed, and
/// `write` keeps one `pdfaid:part` and one `pdfaid:conformance`. While a rule is pending
/// nothing is claimable (checked by `converted_minimal`).
#[test]
fn own_output_converts_unchanged() {
    for part in [&A1B, &A2B, &A3B] {
        let (mut doc, converted) = converted_minimal(part);
        if !converted.claimable {
            continue;
        }
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let mut again = open(&written.saved.bytes);
        let second = convert(&mut again, part, Policy::Fail).expect("converts");
        assert!(second.unchanged);
        assert_eq!(second.before.verdict, Verdict::Conforms);
        assert!(changed(&again).is_empty());
        let rewritten = ifpdf_pdfa::write(&mut again, &second, &Limits::default()).expect("writes");
        let packet = packet_of(&rewritten.saved.bytes).expect("packet");
        for name in ["part", "conformance"] {
            let count = packet
                .properties()
                .iter()
                .filter(|property| property.uri == ifpdf_pdfa::PDFAID && property.name == name)
                .count();
            assert_eq!(count, 1, "{} {name}", part.name);
        }
    }
}

/// A signed input that already conforms and claims the part is refused like any signed input. The
/// output of `write` converts unchanged (`own_output_converts_unchanged`); the same file with
/// `/SigFlags 3` in its form dictionary (ISO 32000-1, 12.7.2) still conforms and claims the part,
/// and `convert` gives `pdfa.signed` at every policy with the document untouched: a full write of
/// it would break the signature.
#[test]
fn signed_conforming_input_is_refused() {
    use ifpdf_cos::{Dict, Name, Object, Put};
    for part in [&A1B, &A2B, &A3B] {
        let (mut doc, converted) = converted_minimal(part);
        assert!(converted.claimable, "{}: {:?}", part.name, converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let mut marked = open(&written.saved.bytes);
        let root = marked.store().root().expect("root");
        marked
            .edit(root, |value| {
                if let Put::Object(Object::Dict(catalog)) = value {
                    let mut form = Dict::default();
                    form.insert(Name::new("Fields"), Object::Array(Vec::new()));
                    form.insert(Name::new("SigFlags"), Object::Int(3));
                    catalog.insert(Name::new("AcroForm"), Object::Dict(form));
                }
                Ok(())
            })
            .expect("edits");
        let signed = marked.save(&SaveOptions::default()).expect("saves").bytes;
        let report = ifpdf_pdfa::check(&open(&signed), &Options::default()).expect("checks");
        assert_eq!(report.verdict, Verdict::Conforms, "{}", part.name);
        assert_eq!(report.claims.first().map(|claim| claim.part), Some(part));
        for policy in [Policy::Keep, Policy::Remove, Policy::Fail] {
            let mut doc = open(&signed);
            let error = convert(&mut doc, part, policy).expect_err("refused");
            assert_eq!(error.code, ifpdf_pdfa::SIGNED, "{} {policy:?}", part.name);
            assert!(changed(&doc).is_empty(), "{} {policy:?}", part.name);
        }
    }
}

/// A file with an embedded text file whose specification has `/F` only and whose stream has
/// no `/Subtype`.
fn embedded_file() -> Vec<u8> {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Names [(a.txt) 4 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        PAGE.to_vec(),
        b"<< /Type /Filespec /F (a.txt) /EF << /F 5 0 R >> >>".to_vec(),
        common::content::stream("/Type /EmbeddedFile", b"hello"),
    ];
    common::pdf(&objects, common::ID)
}

/// Row 48 (step 11): part 3 — `/Subtype`, `/UF`, `/AFRelationship` and the `/AF` link are
/// added, R1 has no 6.8 violation and veraPDF fails nothing but the identification rule on
/// the unclaimed output; part 2 — `/UF` is added, 6.8-5 (a non-PDF/A file) is kept.
#[test]
fn file_specifications_are_fixed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
    let input = embedded_file();
    let rules = |report: &ifpdf_conform::Report| -> BTreeSet<&'static str> {
        report
            .findings
            .iter()
            .map(|finding| finding.rule)
            .filter(|rule| rule.contains(":6.8-"))
            .collect()
    };
    let mut doc = open(&input);
    let three = convert(&mut doc, &A3B, Policy::Keep).expect("converts");
    let expected: BTreeSet<_> = ["pdfa3:6.8-1", "pdfa3:6.8-2", "pdfa3:6.8-3", "pdfa3:6.8-4"].into();
    assert_eq!(rules(&three.before), expected);
    assert!(rules(&three.after).is_empty(), "{:?}", three.after.findings);
    assert!(three.fixed.iter().any(|step| step.kind == "files"));
    let written = ifpdf_pdfa::write(&mut doc, &three, &Limits::default()).expect("writes");
    let mut doc = open(&input);
    let two = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    assert_eq!(rules(&two.before), ["pdfa2:6.8-2", "pdfa2:6.8-5"].into());
    assert_eq!(rules(&two.after), ["pdfa2:6.8-5"].into());
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-files-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let dir = root.join("part3");
    std::fs::create_dir_all(&dir).expect("folder");
    std::fs::write(dir.join("files.pdf"), &*written.saved.bytes).expect("file");
    let run = vera.validate(&dir, Flavour::A3b);
    let Some(Outcome::Validated { rules, .. }) = run.files.get("files.pdf") else {
        panic!("{:?}", run.files);
    };
    let failed: Vec<_> = rules
        .iter()
        .filter(|rule| rule.status == "failed" && rule.clause != "6.6.4")
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

/// Row 49 (step 11, T111): configurations without a name or with a repeated one get
/// `Default` / `Config <n>`, `/Order` gets the OCGs it lacks; R1 has no 6.9 violation, `/ON`
/// and `/OFF` stay, and veraPDF fails nothing but the identification rule.
#[test]
fn layer_configurations_are_fixed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [4 0 R 5 0 R] \
          /D << /Order [4 0 R] /OFF [5 0 R] >> \
          /Configs [<< /Name (X) >> << /Name (X) /Order [5 0 R] >>] >> >>"
            .to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        PAGE.to_vec(),
        b"<< /Type /OCG /Name (L1) >>".to_vec(),
        b"<< /Type /OCG /Name (L2) >>".to_vec(),
    ];
    let input = common::pdf(&objects, common::ID);
    let rules = |report: &ifpdf_conform::Report| -> BTreeSet<&'static str> {
        report
            .findings
            .iter()
            .map(|finding| finding.rule)
            .filter(|rule| rule.contains(":6.9-"))
            .collect()
    };
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    let expected: BTreeSet<_> = ["pdfa2:6.9-1", "pdfa2:6.9-2", "pdfa2:6.9-3"].into();
    assert_eq!(rules(&converted.before), expected);
    assert!(
        rules(&converted.after).is_empty(),
        "{:?}",
        converted.after.findings
    );
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let out = open(&written.saved.bytes);
    let Some(ifpdf_cos::Object::Dict(ocp)) = out.catalog().get(b"OCProperties") else {
        panic!("no /OCProperties");
    };
    let Some(ifpdf_cos::Object::Dict(default)) = ocp.get(b"D") else {
        panic!("no /D");
    };
    assert_eq!(
        default.get(b"Name"),
        Some(&ifpdf_cos::Object::Str(b"Default".to_vec()))
    );
    let off = default.get(b"OFF").and_then(|off| match off {
        ifpdf_cos::Object::Array(items) => Some(items.len()),
        _ => None,
    });
    assert_eq!(off, Some(1));
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-layers-{}", std::process::id()));
    let Some(vera) = verapdf_utc(&root) else {
        return;
    };
    let dir = root.join("part2");
    std::fs::create_dir_all(&dir).expect("folder");
    std::fs::write(dir.join("layers.pdf"), &*written.saved.bytes).expect("file");
    let run = vera.validate(&dir, Flavour::A2b);
    let Some(Outcome::Validated { rules, .. }) = run.files.get("layers.pdf") else {
        panic!("{:?}", run.files);
    };
    let failed: Vec<_> = rules
        .iter()
        .filter(|rule| rule.status == "failed" && rule.clause != "6.6.4")
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

/// Rows 22 and 31 (parts 2/3) and 38 (part 1), step 11 (`keys`): an ExtGState `/RI` outside
/// the four becomes `/RelativeColorimetric`, a `/CharSet` short of the program is removed,
/// `/C` and `/IC` of an annotation with `/AP` are removed. R1 has none of these rules, the
/// edits are exactly these keys, and veraPDF fails nothing but the identification rule.
#[test]
fn key_fixes() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::{Flavour, Outcome};
    let (program, [one, two, three]) = common::fonts::pfb(common::fonts::T1);
    let font_and_state = common::content::page(
        "/Font << /F1 5 0 R >> /ExtGState << /GS1 8 0 R >>",
        b"/GS1 gs BT /F1 12 Tf 3 Tr (A) Tj ET",
        vec![
            b"<< /Type /Font /Subtype /Type1 /BaseFont /PdfeT1 /FirstChar 65 /LastChar 65 \
              /Widths [500] /FontDescriptor 6 0 R >>"
                .to_vec(),
            b"<< /Type /FontDescriptor /FontName /PdfeT1 /Flags 32 \
              /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
              /CapHeight 700 /StemV 80 /FontFile 7 0 R /CharSet (/B) >>"
                .to_vec(),
            common::content::stream(
                &format!("/Length1 {one} /Length2 {two} /Length3 {three}"),
                &program,
            ),
            b"<< /Type /ExtGState /RI /Unknown >>".to_vec(),
        ],
    );
    let annotation = common::content::file(
        "",
        "/Resources << >> /Annots [5 0 R]",
        b"",
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 4 /C [1 0 0] \
              /IC [0 1 0] /AP << /N 6 0 R >> >>"
                .to_vec(),
            common::content::form("", b""),
        ],
    );
    let inheriting = common::content::file(
        "/Resources 5 0 R",
        "",
        b"/GS1 gs",
        vec![b"<< /ExtGState << /GS1 << /Type /ExtGState /LW 1 >> >> >>".to_vec()],
    );
    let name = |name: &str| Some(ifpdf_cos::Object::Name(ifpdf_cos::Name::new(name)));
    let reference = Some(ifpdf_cos::Object::Ref(ifpdf_cos::ObjId {
        num: 5,
        r#gen: 0,
    }));
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-keys-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for (part, input, rules, flavour, edited) in [
        (
            &A2B,
            &font_and_state,
            vec!["pdfa2:6.2.6-1", "pdfa2:6.2.11.4.2-1"],
            Flavour::A2b,
            vec![
                (6u32, b"CharSet".as_slice(), None),
                (8, b"RI", name("RelativeColorimetric")),
            ],
        ),
        (
            &A1B,
            &annotation,
            vec!["pdfa1:6.5.3-3"],
            Flavour::A1b,
            vec![(5, b"C".as_slice(), None), (5, b"IC", None)],
        ),
        (
            &A3B,
            &inheriting,
            vec!["pdfa3:6.2.2-2"],
            Flavour::A3b,
            vec![(3, b"Resources".as_slice(), reference)],
        ),
    ] {
        let of = |report: &ifpdf_conform::Report| -> BTreeSet<&'static str> {
            report
                .findings
                .iter()
                .map(|finding| finding.rule)
                .filter(|rule| rules.contains(rule))
                .collect()
        };
        let mut doc = open(input);
        let converted = convert(&mut doc, part, Policy::Keep).expect("converts");
        assert_eq!(of(&converted.before), rules.iter().copied().collect());
        assert!(
            of(&converted.after).is_empty(),
            "{:?}",
            converted.after.findings
        );
        assert!(converted.fixed.iter().any(|step| step.kind == "keys"));
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        let before = open(input);
        for (num, key, value) in edited {
            let id = ifpdf_cos::ObjId { num, r#gen: 0 };
            let dict_of =
                |doc: &Document| match doc.get(id).expect("read").expect("object").body.clone() {
                    ifpdf_cos::Body::Object(ifpdf_cos::Object::Dict(dict)) => dict,
                    other => panic!("{other:?}"),
                };
            let (mut was, now) = (dict_of(&before), dict_of(&out));
            match &value {
                Some(value) => {
                    was.insert(
                        ifpdf_cos::Name::new(std::str::from_utf8(key).expect("key")),
                        value.clone(),
                    );
                }
                None => {
                    was.remove(key);
                }
            }
            if value.is_none() {
                assert!(now.get(key).is_none());
            }
            assert_eq!(was.get(key), now.get(key));
        }
        let Some(vera) = &vera else {
            continue;
        };
        let dir = root.join(part.name.replace('/', ""));
        std::fs::create_dir_all(&dir).expect("folder");
        std::fs::write(dir.join("keys.pdf"), &*written.saved.bytes).expect("file");
        let run = vera.validate(&dir, flavour);
        let Some(Outcome::Validated { rules, .. }) = run.files.get("keys.pdf") else {
            panic!("{:?}", run.files);
        };
        let failed: Vec<_> = rules
            .iter()
            .filter(|rule| {
                rule.status == "failed" && rule.clause != "6.6.4" && rule.clause != "6.7.11"
            })
            .collect();
        assert!(failed.is_empty(), "{} {failed:?}", part.name);
    }
}

/// LZW codes of `data` without compression (ISO 32000-1, 7.4.4.2): clear-table, one
/// 9-bit code per byte, EOD. Under 250 bytes the table stays below 511 entries, so the
/// code width stays 9 bits.
fn lzw(data: &[u8]) -> Vec<u8> {
    assert!(data.len() < 250);
    let codes = std::iter::once(256u32)
        .chain(data.iter().map(|&byte| u32::from(byte)))
        .chain(std::iter::once(257));
    let (mut out, mut held, mut bits) = (Vec::new(), 0u32, 0u32);
    for code in codes {
        held = (held << 9) | code;
        bits += 9;
        while bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((held >> bits) & 0xFF).expect("byte"));
        }
        held &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(u8::try_from((held << (8 - bits)) & 0xFF).expect("byte"));
    }
    out
}

/// Decoded data and dictionary of stream `num` 0.
fn stream_of(doc: &Document, num: u32) -> (ifpdf_cos::Dict, Vec<u8>) {
    let id = ifpdf_cos::ObjId { num, r#gen: 0 };
    let parsed = doc.get(id).expect("read").expect("object");
    let ifpdf_cos::Body::Stream(stream) = &parsed.body else {
        panic!("{:?}", parsed.body);
    };
    let mut data = Vec::new();
    let mut work = ifpdf_cos::filter::Work::new(1 << 20);
    doc.decode(stream, 1 << 20, &mut work, |block| {
        data.extend_from_slice(block)
    })
    .expect("decodes");
    (stream.dict.clone(), data)
}

/// Rules veraPDF fails on `bytes` but 6.6.4 / 6.7.11 (the claim schema of the test
/// packet); no veraPDF — nothing.
fn verapdf_failed(
    vera: &Option<ifpdf_conform::testing::verapdf::VeraPdf>,
    dir: &std::path::Path,
    flavour: ifpdf_conform::testing::verapdf::Flavour,
    bytes: &[u8],
) -> Vec<String> {
    use ifpdf_conform::testing::verapdf::Outcome;
    let Some(vera) = vera else {
        return Vec::new();
    };
    std::fs::create_dir_all(dir).expect("folder");
    std::fs::write(dir.join("out.pdf"), bytes).expect("file");
    let run = vera.validate(dir, flavour);
    let Some(Outcome::Validated { rules, .. }) = run.files.get("out.pdf") else {
        panic!("{:?}", run.files);
    };
    rules
        .iter()
        .filter(|rule| rule.status == "failed" && rule.clause != "6.6.4" && rule.clause != "6.7.11")
        .map(|rule| format!("{rule:?}"))
        .collect()
}

/// LZW streams are decoded and written with Flate: the decoded bytes stay, the other keys
/// stay, the rule is gone and veraPDF agrees; a chain with an image codec is class
/// `Cannot` (row 6).
#[test]
fn lzw_streams_are_decoded() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let drawing = b"0 0 m 9 9 l n";
    let form = common::content::form("/Filter /LZWDecode", &lzw(drawing));
    let input = common::content::page("/XObject << /Fm1 5 0 R >>", b"/Fm1 Do", vec![form]);
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-lzw-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for (part, rule, flavour) in [
        (&A1B, "pdfa1:6.1.10-1", Flavour::A1b),
        (&A2B, "pdfa2:6.1.7.2-1", Flavour::A2b),
    ] {
        let mut doc = open(&input);
        assert_eq!(stream_of(&doc, 5).1, drawing);
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        assert!(converted.before.findings.iter().any(|f| f.rule == rule));
        assert!(converted.after.findings.iter().all(|f| f.rule != rule));
        assert!(converted.fixed.iter().any(|step| step.kind == "lzw"));
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        let (mut was, data) = stream_of(&open(&input), 5);
        let (mut now, after) = stream_of(&out, 5);
        assert_eq!(after, data);
        for key in [&b"Filter"[..], b"DecodeParms", b"Length"] {
            was.remove(key);
            now.remove(key);
        }
        assert_eq!(was, now);
        let failed = verapdf_failed(
            &vera,
            &root.join(part.name.replace('/', "")),
            flavour,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "{} {failed:?}", part.name);
    }
    let image = common::content::stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter [/LZWDecode /DCTDecode]",
        &lzw(b"\xFF\xD8\xFF\xD9"),
    );
    let input = common::content::page("/XObject << /Im1 5 0 R >>", b"", vec![image]);
    let error = convert(&mut open(&input), &A2B, Policy::Remove).expect_err("refuses");
    assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
    assert!(error.message.contains("DCTDecode"), "{}", error.message);
}

/// An LZW stream with `/DecodeParms` (the PNG "Up" predictor, ISO 32000-1, 7.4.4.4): the
/// decoded bytes of the output equal those of the input, and the parameters of the old
/// filter are gone with it.
#[test]
fn lzw_stream_with_a_predictor_keeps_its_bytes() {
    let drawing = b"0 0 m 9 9 l n\n";
    let (first, second) = drawing.split_at(7);
    let mut rows = vec![2u8];
    rows.extend_from_slice(first);
    rows.push(2);
    rows.extend(
        second
            .iter()
            .zip(first)
            .map(|(now, above)| now.wrapping_sub(*above)),
    );
    let form = common::content::form(
        "/Filter /LZWDecode /DecodeParms << /Predictor 12 /Columns 7 >>",
        &lzw(&rows),
    );
    let input = common::content::page("/XObject << /Fm1 5 0 R >>", b"/Fm1 Do", vec![form]);
    let mut doc = open(&input);
    assert_eq!(stream_of(&doc, 5).1, drawing);
    let converted = convert(&mut doc, &A2B, Policy::Remove).expect("converts");
    assert!(converted.fixed.iter().any(|step| step.kind == "lzw"));
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let (dict, data) = stream_of(&open(&written.saved.bytes), 5);
    assert_eq!(data, drawing);
    assert!(!dict.contains_key(b"DecodeParms"), "{dict:?}");
}

/// A monitor GRAY profile, ICC v4 (`s172_gray_g18.icc` of `ifpdf-transform`).
const GRAY: &[u8] = include_bytes!("../../ifpdf-transform/tests/data/s172_gray_g18.icc");

/// A profile header of 132 bytes (ICC.1, 7.2): `mntr`, `GRAY`, version 2, empty tag table.
fn gray_v2() -> Vec<u8> {
    let mut header = vec![0u8; 132];
    header[0..4].copy_from_slice(&132u32.to_be_bytes());
    header[8] = 2;
    header[12..16].copy_from_slice(b"mntr");
    header[16..20].copy_from_slice(b"GRAY");
    header[20..24].copy_from_slice(b"XYZ ");
    header[36..40].copy_from_slice(b"acsp");
    header
}

/// Output intents with copies of one profile get one stream: every `DestOutputProfile`
/// of the output names the first, which decodes to the input bytes, the intents differ
/// from the input by that key only, veraPDF agrees; profiles with different bytes are
/// class `Cannot` (row 15).
#[test]
fn equal_profiles_become_one_stream() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let intent = |subtype: &str, profile: u32| {
        format!(
            "<< /Type /OutputIntent /S /{subtype} /OutputConditionIdentifier (x) \
             /DestOutputProfile {profile} 0 R >>"
        )
    };
    let profile = |bytes: &[u8]| common::content::stream("/N 1", bytes);
    // Part 2: indirect intents 5, 6 with profiles 7, 8.
    let indirect = |second: &[u8]| {
        common::content::catalogued(
            "/OutputIntents [5 0 R 6 0 R]",
            "",
            "/Resources << >>",
            b"",
            vec![
                intent("GTS_PDFA1", 7).into_bytes(),
                intent("GTS_PDFX", 8).into_bytes(),
                profile(GRAY),
                profile(second),
            ],
        )
    };
    // Part 1: direct intents in the catalog with profiles 5, 6.
    let direct = common::content::catalogued(
        &format!(
            "/OutputIntents [{} {}]",
            intent("GTS_PDFA1", 5),
            intent("GTS_PDFX", 6)
        ),
        "",
        "/Resources << >>",
        b"",
        vec![profile(&gray_v2()), profile(&gray_v2())],
    );
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-intents-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let first_of = |doc: &Document| -> Vec<ifpdf_cos::Object> {
        let list = doc.catalog().get(b"OutputIntents").expect("list").clone();
        let ifpdf_cos::Object::Array(items) = list else {
            panic!("{list:?}");
        };
        items
            .iter()
            .map(|item| {
                let intent = match item {
                    ifpdf_cos::Object::Ref(id) => {
                        match doc.get(*id).expect("read").expect("o").body.clone() {
                            ifpdf_cos::Body::Object(object) => object,
                            other => panic!("{other:?}"),
                        }
                    }
                    other => other.clone(),
                };
                let ifpdf_cos::Object::Dict(mut intent) = intent else {
                    panic!("{intent:?}");
                };
                let profile = intent.remove(b"DestOutputProfile").expect("profile");
                ifpdf_cos::Object::Array(vec![ifpdf_cos::Object::Dict(intent), profile])
            })
            .collect()
    };
    let same = indirect(GRAY);
    for (part, input, rule, first, flavour) in [
        (&A2B, &same, "pdfa2:6.2.3-2", 7u32, Some(Flavour::A2b)),
        (&A1B, &direct, "pdfa1:6.2.2-2", 5, None),
    ] {
        let mut doc = open(input);
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        assert!(converted.before.findings.iter().any(|f| f.rule == rule));
        assert!(converted.after.findings.iter().all(|f| f.rule != rule));
        assert!(converted.fixed.iter().any(|step| step.kind == "profile"));
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        let (was, now) = (first_of(&open(input)), first_of(&out));
        let reference = ifpdf_cos::Object::Ref(ifpdf_cos::ObjId {
            num: first,
            r#gen: 0,
        });
        assert_eq!(was.len(), now.len());
        for (was, now) in was.iter().zip(&now) {
            let (ifpdf_cos::Object::Array(was), ifpdf_cos::Object::Array(now)) = (was, now) else {
                panic!();
            };
            assert_eq!(was[0], now[0]);
            assert_eq!(now[1], reference);
        }
        assert_eq!(stream_of(&out, first).1, stream_of(&open(input), first).1);
        if let Some(flavour) = flavour {
            let failed = verapdf_failed(
                &vera,
                &root.join(part.name.replace('/', "")),
                flavour,
                &written.saved.bytes,
            );
            assert!(failed.is_empty(), "{} {failed:?}", part.name);
        }
    }
    let mut other = GRAY.to_vec();
    other[44] ^= 1;
    let error = convert(&mut open(&indirect(&other)), &A2B, Policy::Remove).expect_err("refuses");
    assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
    assert!(
        error.message.contains("different bytes"),
        "{}",
        error.message
    );
}

/// A part 1 page showing CID `cid` of a subset Type0 font (font 5, CIDFont 6, descriptor
/// 7, program 8, `objects` from 9); `program` — the CIDFont subtype, the descriptor key
/// and the program stream; `extra` — more descriptor keys.
fn cid_subset(
    cidfont: &str,
    program: (&str, Vec<u8>),
    extra: &str,
    objects: Vec<Vec<u8>>,
    cid: u16,
) -> Vec<u8> {
    let name = "ABCDEF+PdfeCid";
    let identity = "/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";
    let mut all = vec![
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H \
             /DescendantFonts [6 0 R] >>"
        )
        .into_bytes(),
        format!("<< /Type /Font /BaseFont /{name} {identity} {cidfont} /FontDescriptor 7 0 R >>")
            .into_bytes(),
        format!(
            "<< /Type /FontDescriptor /FontName /{name} /Flags 4 \
             /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
             /CapHeight 700 /StemV 80 /{} 8 0 R {extra} >>",
            program.0
        )
        .into_bytes(),
        program.1,
    ];
    all.extend(objects);
    let [high, low] = cid.to_be_bytes();
    common::content::page(
        "/Font << /F1 5 0 R >>",
        format!("BT /F1 12 Tf 3 Tr 10 10 Td <{high:02X}{low:02X}> Tj ET").as_bytes(),
        all,
    )
}

/// Part 1 `CIDSet` is built from the program (T14): R0 has 6.3.5-3 and R1 not, the output
/// descriptor differs from the input by `/CIDSet` only, the new stream sets every CID of the
/// program (TrueType: CIDs below `maxp` `numGlyphs` by `/Identity`), veraPDF agrees on the TrueType
/// files.
#[test]
fn part_one_cid_set_is_built() {
    use common::fonts::{CIDCFF, SANS, gid, width};
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let glyph = gid(SANS, 3, 1, u16::from(b'A')).expect("cmap");
    let advance = width(SANS, glyph).expect("hmtx");
    let truetype = |extra: &str, objects: Vec<Vec<u8>>| {
        cid_subset(
            &format!("/Subtype /CIDFontType2 /CIDToGIDMap /Identity /W [{glyph} [{advance}]]"),
            (
                "FontFile2",
                common::content::stream(&format!("/Length1 {}", SANS.len()), SANS),
            ),
            extra,
            objects,
            glyph,
        )
    };
    let cff = cid_subset(
        "/Subtype /CIDFontType0 /DW 1000",
        (
            "FontFile3",
            common::content::stream("/Subtype /CIDFontType0C", CIDCFF),
        ),
        "",
        Vec::new(),
        1,
    );
    let maxp = common::fonts::table(SANS, b"maxp").expect("maxp");
    let glyphs = u32::from(u16::from_be_bytes([maxp[4], maxp[5]]));
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-cidset-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for (name, input, program, checked) in [
        ("missing", truetype("", Vec::new()), Some(glyphs), true),
        (
            "short",
            truetype("/CIDSet 9 0 R", vec![common::content::stream("", &[0x80])]),
            Some(glyphs),
            true,
        ),
        ("cff", cff, None, false),
    ] {
        let mut doc = open(&input);
        let converted = convert(&mut doc, &A1B, Policy::Remove).expect(name);
        let rule = "pdfa1:6.3.5-3";
        assert!(
            converted.before.findings.iter().any(|f| f.rule == rule),
            "{name}"
        );
        assert!(
            converted.after.findings.iter().all(|f| f.rule != rule),
            "{name} {:?}",
            converted.after.findings
        );
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        let dict = |doc: &Document| match doc
            .get(ifpdf_cos::ObjId { num: 7, r#gen: 0 })
            .expect("read")
            .expect("descriptor")
            .body
            .clone()
        {
            ifpdf_cos::Body::Object(ifpdf_cos::Object::Dict(dict)) => dict,
            other => panic!("{other:?}"),
        };
        let (mut was, mut now) = (dict(&open(&input)), dict(&out));
        let Some(ifpdf_cos::Object::Ref(set)) = now.remove(b"CIDSet") else {
            panic!("{name}: no /CIDSet");
        };
        was.remove(b"CIDSet");
        assert_eq!(was, now, "{name}");
        let bits = stream_of(&out, set.num).1;
        if let Some(glyphs) = program {
            let set: Vec<u32> = (0..u32::try_from(bits.len() * 8).expect("bits"))
                .filter(|cid| {
                    bits[usize::try_from(cid / 8).expect("at")] & (0x80 >> (cid % 8)) != 0
                })
                .collect();
            assert_eq!(set, (0..glyphs).collect::<Vec<_>>(), "{name}");
        }
        if checked {
            let failed =
                verapdf_failed(&vera, &root.join(name), Flavour::A1b, &written.saved.bytes);
            assert!(failed.is_empty(), "{name} {failed:?}");
        }
    }
}

/// Actions of a type ISO 32000-1 does not define are removed (T23), with their `/Next` handed on: a
/// holder key gets the tail or loses the key, a `/Next` array splices it; the other keys of the
/// holders stay, veraPDF (whose profile lists the allowed types) accepts the output, and the step
/// needs no `Remove` (it runs under `Fail`).
#[test]
fn unknown_actions_are_removed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    use ifpdf_cos::{Name, Object};
    let uri = "<< /S /URI /URI (http://example.com/) >>";
    let named = "<< /S /Named /N /NextPage >>";
    let chained = common::content::catalogued(
        &format!("/OpenAction << /S /Foo /Next {uri} >>"),
        "",
        "/Resources << >> /Annots [5 0 R]",
        b"",
        vec![
            b"<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 \
              /A << /S /GoTo /D [3 0 R /Fit] /Next [6 0 R << /S /Bar >>] >> >>"
                .to_vec(),
            format!("<< /S /Baz /Next {named} >>").into_bytes(),
        ],
    );
    let alone = common::content::catalogued("/OpenAction << /S /Foo >>", "", "", b"", vec![]);
    let parse = |text: &str| -> Object {
        let file = common::content::catalogued(&format!("/X {text}"), "", "", b"", vec![]);
        open(&file).catalog().get(b"X").expect("value").clone()
    };
    let dict = |doc: &Document, num: u32| match doc
        .get(ifpdf_cos::ObjId { num, r#gen: 0 })
        .expect("read")
        .expect("object")
        .body
        .clone()
    {
        ifpdf_cos::Body::Object(Object::Dict(dict)) => dict,
        other => panic!("{other:?}"),
    };
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-actions-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for (part, input, flavour, open_action, link) in [
        (&A2B, &chained, Flavour::A2b, Some(parse(uri)), true),
        (&A1B, &alone, Flavour::A1b, None, false),
    ] {
        let mut doc = open(input);
        let converted = convert(&mut doc, part, Policy::Fail).expect("converts");
        assert!(converted.fixed.iter().any(|step| step.kind == "actions"));
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        assert_eq!(out.catalog().get(b"OpenAction"), open_action.as_ref());
        if link {
            let (mut was, mut now) = (dict(&open(input), 5), dict(&out, 5));
            let Some(Object::Dict(mut action)) = was.remove(b"A") else {
                panic!("{was:?}");
            };
            action.insert(Name::new("Next"), parse(named));
            assert_eq!(now.remove(b"A"), Some(Object::Dict(action)));
            assert_eq!(was, now);
        }
        let failed = verapdf_failed(
            &vera,
            &root.join(part.name.replace('/', "")),
            flavour,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "{} {failed:?}", part.name);
    }
    // A `/Next` cycle through an unknown action ends: the holder gets the tail.
    let cycle = common::content::catalogued(
        "/OpenAction 5 0 R",
        "",
        "",
        b"",
        vec![
            b"<< /S /Foo /Next 6 0 R >>".to_vec(),
            b"<< /S /URI /URI (x) /Next 5 0 R >>".to_vec(),
        ],
    );
    let mut doc = open(&cycle);
    convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    assert_eq!(
        doc.catalog().get(b"OpenAction"),
        Some(&Object::Ref(ifpdf_cos::ObjId { num: 6, r#gen: 0 }))
    );
}

/// A list of actions doubles at each `/Next` level where every action names the next twice and a
/// remembered one hands its list to each caller: the copies count into the steps of the walk. A
/// short chain converts in full, the shared action in every place; a chain of 39 actions of an
/// unknown type before a URI action ends, with no list over the 2²⁰ steps. A long real is copied
/// with its token, so it takes more steps than one: 13 doubled copies of a direct action that
/// holds one of 10,000 digits are over the steps, and the chain stays.
#[test]
fn doubled_action_lists_are_bounded() {
    use ifpdf_cos::{ObjId, Object};
    // `/OpenAction`: a URI action, then `count` objects from 5, the last one `leaf`.
    let next_of_open_action = |count: u32, leaf: &str| -> Object {
        let actions = (5..5 + count)
            .map(|num| {
                let next = num + 1;
                if next < 5 + count {
                    format!("<< /S /Foo /Next [{next} 0 R {next} 0 R] >>").into_bytes()
                } else {
                    leaf.as_bytes().to_vec()
                }
            })
            .collect();
        let input = common::content::catalogued(
            "/OpenAction << /S /URI /URI (x) /Next 5 0 R >>",
            "",
            "",
            b"",
            actions,
        );
        let (send, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut doc = open(&input);
            convert(&mut doc, &A2B, Policy::Keep).expect("converts");
            let Some(Object::Dict(action)) = doc.catalog().get(b"OpenAction") else {
                panic!("no /OpenAction");
            };
            send.send(action.get(b"Next").expect("/Next").clone())
        });
        done.recv_timeout(std::time::Duration::from_secs(60))
            .expect("the conversion ends")
    };
    let last = Object::Ref(ObjId { num: 8, r#gen: 0 });
    let uri = "<< /S /URI /URI (y) >>";
    assert_eq!(next_of_open_action(4, uri), Object::Array(vec![last; 8]));
    let kept = Object::Ref(ObjId { num: 5, r#gen: 0 });
    match next_of_open_action(40, uri) {
        Object::Array(items) => assert!(items.len() <= 1 << 20, "{}", items.len()),
        other => assert_eq!(other, kept),
    }
    let long = format!(
        "<< /S /Foo /Next << /S /URI /URI (y) /X 0.{} >> >>",
        "1".repeat(10_000)
    );
    // Not `assert_eq!`: a failure would print every copy of the real.
    assert!(next_of_open_action(14, &long) == kept, "the chain stays");
}

/// sRGB, ICC v2.3, class `mntr` (`ifpdf-color` profiles, README beside it).
const SRGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
/// sGrey, ICC v4, class `mntr`.
const SGREY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");
/// A CMYK profile, ICC v2.1, class `scnr`, 8 KiB (`ifpdf-color` test fixture).
const CMYK_MICRO: &[u8] =
    include_bytes!("../../ifpdf-color/tests/fixtures/CGATS001Compat-v2-micro.icc");

fn with_fields(
    part: &'static Part,
    intent: Option<&[u8]>,
    defaults: Option<ifpdf_pdfa::DeviceDefaults>,
) -> PdfaTarget {
    PdfaTarget {
        output_intent: intent.map(|profile| ifpdf_pdfa::PdfaIntent {
            profile: Bytes::from(profile.to_vec()),
            condition_identifier: "Custom".into(),
            condition: None,
            registry_name: None,
            info: Some("test profile".into()),
        }),
        device_defaults: defaults,
        ..target(part, Policy::Remove)
    }
}

/// The class of an `output_intent` profile (the profile/device class field, ICC.1:2010,
/// 7.2.5): one header is taken as `mntr` and as `prtr`, and refused with `pdfa.field` before
/// any edit as `scnr` or `spac`.
#[test]
fn output_intent_profile_class() {
    for (class, fits) in [
        (b"mntr", true),
        (b"prtr", true),
        (b"scnr", false),
        (b"spac", false),
    ] {
        let mut profile = gray_v2();
        profile[12..16].copy_from_slice(class);
        let mut doc = open(&common::minimal(None));
        let result = ifpdf_pdfa::convert(
            &mut doc,
            &with_fields(&A2B, Some(&profile), None),
            &Limits::default(),
        );
        let refused = matches!(&result, Err(error) if error.code == ifpdf_pdfa::FIELD);
        assert_eq!(refused, !fits, "{}", String::from_utf8_lossy(class));
        if refused {
            assert!(changed(&doc).is_empty());
        }
    }
}

/// The dictionary of object `num` (a stream's dictionary for a stream).
fn dict_at(doc: &Document, num: u32) -> ifpdf_cos::Dict {
    let id = ifpdf_cos::ObjId { num, r#gen: 0 };
    match doc.get(id).expect("read").expect("object").body.clone() {
        ifpdf_cos::Body::Object(ifpdf_cos::Object::Dict(dict)) => dict,
        ifpdf_cos::Body::Stream(stream) => stream.dict.clone(),
        other => panic!("{other:?}"),
    }
}

/// The steps of the conversion that change keys, the packet left out.
fn changed_keys(converted: &Converted) -> Vec<&'static str> {
    let kinds = converted.fixed.iter().chain(&converted.removed);
    kinds
        .map(|step| step.kind)
        .filter(|kind| *kind != "xmp")
        .collect()
}

/// The dictionary at the way `keys` of direct dictionaries in object `num`.
fn below(doc: &Document, num: u32, keys: &[&str]) -> ifpdf_cos::Dict {
    keys.iter().fold(dict_at(doc, num), |dict, key| {
        match dict.get(key.as_bytes()) {
            Some(ifpdf_cos::Object::Dict(inner)) => inner.clone(),
            other => panic!("{key}: {other:?}"),
        }
    })
}

/// The value at `key` of `dict`, a reference resolved.
fn value_at(doc: &Document, dict: &ifpdf_cos::Dict, key: &[u8]) -> Option<ifpdf_cos::Object> {
    match dict.get(key)? {
        ifpdf_cos::Object::Ref(id) => match doc.get(*id).ok()??.body.clone() {
            ifpdf_cos::Body::Object(object) => Some(object),
            ifpdf_cos::Body::Stream(_) => Some(ifpdf_cos::Object::Ref(*id)),
        },
        other => Some(other.clone()),
    }
}

/// The field `output_intent`: a page with DeviceRGB and no intent cannot conform without
/// it; with it the output has one `GTS_PDFA1` intent whose profile decodes to the field's
/// bytes, the device rule is gone and veraPDF agrees (parts 1 and 2). A file without
/// device colour gets no intent; an intent of another `/S` with another profile is class
/// `Cannot` (6.2.3-2); a profile unfit for the part is `pdfa.field` before any edit.
#[test]
fn output_intent_field() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let rgb = common::content::page("", b"1 0 0 rg 0 0 1 1 re f", vec![]);
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-intent-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for (part, rule, flavour) in [
        (&A1B, "pdfa1:6.2.3.3-1", Flavour::A1b),
        (&A2B, "pdfa2:6.2.4.3-2", Flavour::A2b),
    ] {
        let error = convert(&mut open(&rgb), part, Policy::Remove).expect_err("refuses");
        assert!(error.message.contains(rule), "{}", error.message);
        let mut doc = open(&rgb);
        let converted = ifpdf_pdfa::convert(
            &mut doc,
            &with_fields(part, Some(SRGB), None),
            &Limits::default(),
        )
        .expect("converts");
        assert!(converted.before.findings.iter().any(|f| f.rule == rule));
        assert!(converted.after.findings.iter().all(|f| f.rule != rule));
        assert!(converted.fixed.iter().any(|s| s.kind == "output_intent"));
        assert!(converted.claimable, "{:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        let Some(ifpdf_cos::Object::Array(items)) = value_at(&out, out.catalog(), b"OutputIntents")
        else {
            panic!("no intents");
        };
        assert_eq!(items.len(), 1);
        let intent = match &items[0] {
            ifpdf_cos::Object::Ref(id) => dict_at(&out, id.num),
            ifpdf_cos::Object::Dict(intent) => intent.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            intent.get(b"S").and_then(ifpdf_cos::Object::as_name),
            Some(b"GTS_PDFA1".as_slice())
        );
        let Some(ifpdf_cos::Object::Ref(profile)) = intent.get(b"DestOutputProfile") else {
            panic!("{intent:?}");
        };
        assert_eq!(stream_of(&out, profile.num).1, SRGB);
        let failed = verapdf_failed(
            &vera,
            &root.join(part.name.replace('/', "")),
            flavour,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "{} {failed:?}", part.name);
    }
    // No device colour: the field is not needed and not written.
    let plain = common::content::page("", b"0 0 1 1 re n", vec![]);
    let mut doc = open(&plain);
    let converted = ifpdf_pdfa::convert(
        &mut doc,
        &with_fields(&A2B, Some(SRGB), None),
        &Limits::default(),
    )
    .expect("converts");
    assert!(converted.fixed.iter().all(|s| s.kind != "output_intent"));
    assert!(doc.catalog().get(b"OutputIntents").is_none());
    // An intent of another /S keeps a profile other than the field's.
    let foreign = common::content::catalogued(
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (x) \
         /DestOutputProfile 5 0 R >>]",
        "",
        "/Resources << >>",
        b"1 0 0 rg 0 0 1 1 re f",
        vec![common::content::stream("/N 1", GRAY)],
    );
    let error = ifpdf_pdfa::convert(
        &mut open(&foreign),
        &with_fields(&A2B, Some(SRGB), None),
        &Limits::default(),
    )
    .expect_err("refuses");
    assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
    assert!(error.message.contains("pdfa2:6.2.3-2"), "{}", error.message);
    // Unfit profiles: ICC v4 for part 1 (T9), sRGB as `/DefaultCMYK`.
    for (part, intent, defaults) in [
        (&A1B, Some(SGREY), None),
        (
            &A2B,
            None,
            Some(ifpdf_pdfa::DeviceDefaults {
                cmyk: Some(Bytes::from(SRGB.to_vec())),
                ..Default::default()
            }),
        ),
    ] {
        let mut doc = open(&rgb);
        let error = ifpdf_pdfa::convert(
            &mut doc,
            &with_fields(part, intent, defaults),
            &Limits::default(),
        )
        .expect_err("refuses");
        assert_eq!(error.code, ifpdf_pdfa::FIELD, "{}", error.message);
        assert!(changed(&doc).is_empty());
    }
}

/// The field `device_defaults`: `/Default*` of the models a stream paints with go into its resource
/// dictionary — the page, a form, the `/Pages` node a page inherits from — as `[/ICCBased s]` with
/// the field's profile; the device rules are gone and veraPDF agrees (part 2; part 1 by T11).
#[test]
fn device_defaults_field() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    use ifpdf_cos::Object;
    let form = common::content::form("/Resources << >>", b"0 0 0 1 k 0 0 1 1 re f");
    let mixed = common::content::page(
        "/XObject << /Fm1 5 0 R >>",
        b"0.5 g 1 0 0 rg 0 0 1 1 re f /Fm1 Do",
        vec![form],
    );
    let inherited = common::content::file("/Resources << >>", "", b"1 0 0 rg 0 0 1 1 re f", vec![]);
    let rgb = common::content::page("", b"1 0 0 rg 0 0 1 1 re f", vec![]);
    let all = ifpdf_pdfa::DeviceDefaults {
        gray: Some(Bytes::from(SGREY.to_vec())),
        rgb: Some(Bytes::from(SRGB.to_vec())),
        cmyk: Some(Bytes::from(CMYK_MICRO.to_vec())),
    };
    let rgb_only = ifpdf_pdfa::DeviceDefaults {
        rgb: Some(Bytes::from(SRGB.to_vec())),
        ..Default::default()
    };
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-defaults-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    // Input, part, defaults, (object, names expected in its /ColorSpace).
    type Expected = &'static [(u32, &'static [&'static str])];
    let cases: [(&[u8], &'static Part, _, Flavour, Expected); 3] = [
        (
            &mixed,
            &A2B,
            all,
            Flavour::A2b,
            &[(3, &["DefaultGray", "DefaultRGB"]), (5, &["DefaultCMYK"])],
        ),
        (
            &inherited,
            &A2B,
            rgb_only.clone(),
            Flavour::A2b,
            &[(2, &["DefaultRGB"])],
        ),
        (&rgb, &A1B, rgb_only, Flavour::A1b, &[(3, &["DefaultRGB"])]),
    ];
    for (index, (input, part, defaults, flavour, expected)) in cases.into_iter().enumerate() {
        let mut doc = open(input);
        let converted = ifpdf_pdfa::convert(
            &mut doc,
            &with_fields(part, None, Some(defaults.clone())),
            &Limits::default(),
        )
        .expect("converts");
        let device = |report: &ifpdf_conform::Report| {
            report
                .findings
                .iter()
                .filter(|f| f.rule.contains(":6.2.4.3-") || f.rule.contains(":6.2.3.3-"))
                .count()
        };
        assert!(device(&converted.before) > 0, "case {index}");
        assert_eq!(device(&converted.after), 0, "case {index}");
        assert!(converted.claimable, "case {index}: {:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        for (num, names) in expected {
            let resources = match value_at(&out, &dict_at(&out, *num), b"Resources") {
                Some(Object::Dict(resources)) => resources,
                other => panic!("case {index}: {other:?}"),
            };
            let Some(Object::Dict(spaces)) = value_at(&out, &resources, b"ColorSpace") else {
                panic!("case {index}: {resources:?}");
            };
            let found: Vec<_> = spaces
                .iter()
                .map(|(name, _)| String::from_utf8_lossy(name.as_bytes()).into_owned())
                .collect();
            assert_eq!(found, *names, "case {index}");
            for (name, profile) in [
                ("DefaultGray", &defaults.gray),
                ("DefaultRGB", &defaults.rgb),
                ("DefaultCMYK", &defaults.cmyk),
            ] {
                let Some(Object::Array(space)) = spaces.get(name.as_bytes()) else {
                    continue;
                };
                let Some(Object::Ref(stream)) = space.get(1) else {
                    panic!("{space:?}");
                };
                assert_eq!(
                    Some(&stream_of(&out, stream.num).1[..]),
                    profile.as_deref(),
                    "case {index} {name}"
                );
            }
        }
        let failed = verapdf_failed(
            &vera,
            &root.join(format!("{index}")),
            flavour,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "case {index} {failed:?}");
    }
}

/// Removals of class `Remove` that take a key out of one dictionary, and banned actions (rows 40,
/// 42, 43, 50, 51; a `/Perms` file is refused as signed, T16): under `Remove` the keys are gone
/// from the objects the findings name (a dictionary held directly by the catalog included), each
/// changed object has a `pdfa.removed` warning, the rules are gone from R1 and veraPDF agrees;
/// `Fail` refuses, `Keep` keeps the keys and writes no claim.
#[test]
fn class_remove_keys_and_actions() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let uri = "<< /S /URI /URI (http://example.com/) >>";
    let banned = "<< /S /JavaScript /JS (app.alert\\(1\\)) /Next << /S /Named /N /Print >> >>";
    let two = common::content::catalogued(
        &format!(
            "/AA << /WC {uri} >> /OpenAction {banned} /NeedsRendering false /Requirements [] \
             /Names << /AlternatePresentations << /Names [] >> >>\
             /AcroForm << /Fields [] /NeedAppearances true /XFA [] >>"
        ),
        "",
        &format!("/Resources << >> /AA << /O {uri} >> /PresSteps << >>"),
        b"",
        vec![],
    );
    let one = common::content::catalogued(
        &format!(
            "/AA << /WC {uri} >> /OpenAction {banned} \
             /AcroForm << /Fields [] /NeedAppearances true >>"
        ),
        "",
        "/Resources << >>",
        b"",
        vec![],
    );
    let catalog_keys: [&[u8]; 5] = [
        b"AA",
        b"OpenAction",
        b"NeedsRendering",
        b"Requirements",
        b"AlternatePresentations",
    ];
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-remove-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for (part, input, rules, flavour) in [
        (
            &A2B,
            &two,
            &[
                "pdfa2:6.5.2-1",
                "pdfa2:6.5.2-2",
                "pdfa2:6.5.1-1",
                "pdfa2:6.4.1-3",
                "pdfa2:6.4.2-1",
                "pdfa2:6.4.2-2",
                "pdfa2:6.11-1",
                "pdfa2:6.10-1",
                "pdfa2:6.10-2",
            ][..],
            Flavour::A2b,
        ),
        (
            &A1B,
            &one,
            &["pdfa1:6.6.2-3", "pdfa1:6.6.1-1", "pdfa1:6.9-1"][..],
            Flavour::A1b,
        ),
    ] {
        let error = convert(&mut open(input), part, Policy::Fail).expect_err("refuses");
        assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
        let mut kept = open(input);
        let converted = convert(&mut kept, part, Policy::Keep).expect("keeps");
        assert!(!converted.claimable);
        assert!(kept.catalog().contains_key(b"AA"));
        // The banned actions stay as well (row 42): the `/OpenAction` chain is that of the
        // input, nothing is removed and every rule of the row list is among the kept ones.
        let source = open(input);
        assert_eq!(
            value_at(&kept, kept.catalog(), b"OpenAction"),
            value_at(&source, source.catalog(), b"OpenAction")
        );
        assert!(converted.removed.is_empty());
        let kept_rules: BTreeSet<_> = converted.kept.iter().map(|item| item.rule).collect();
        for rule in rules {
            assert!(kept_rules.contains(rule), "{rule}: {kept_rules:?}");
        }
        assert!(
            converted
                .warnings
                .iter()
                .any(|note| note.code == ifpdf_pdfa::KEPT)
        );
        let mut doc = open(input);
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        for rule in rules {
            assert!(
                converted.before.findings.iter().any(|f| f.rule == *rule),
                "{rule}"
            );
            assert!(
                converted.after.findings.iter().all(|f| f.rule != *rule),
                "{rule}"
            );
        }
        assert!(converted.claimable, "{:?}", converted.kept);
        let notes: Vec<_> = converted
            .warnings
            .iter()
            .filter(|note| note.code == ifpdf_pdfa::REMOVED)
            .map(|note| note.text.clone())
            .collect();
        assert!(notes.iter().any(|t| t.ends_with("object 1 0")), "{notes:?}");
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        let catalog = out.catalog();
        for key in catalog_keys {
            assert!(
                !catalog.contains_key(key),
                "{}",
                String::from_utf8_lossy(key)
            );
        }
        let Some(ifpdf_cos::Object::Dict(form)) = value_at(&out, catalog, b"AcroForm") else {
            panic!("{catalog:?}");
        };
        assert!(!form.contains_key(b"NeedAppearances") && !form.contains_key(b"XFA"));
        assert!(form.contains_key(b"Fields"));
        if part == &A2B {
            let page = dict_at(&out, 3);
            assert!(!page.contains_key(b"AA") && !page.contains_key(b"PresSteps"));
            let Some(ifpdf_cos::Object::Dict(names)) = value_at(&out, catalog, b"Names") else {
                panic!("{catalog:?}");
            };
            assert!(!names.contains_key(b"AlternatePresentations"));
        }
        let failed = verapdf_failed(
            &vera,
            &root.join(part.name.replace('/', "")),
            flavour,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "{} {failed:?}", part.name);
    }
}

/// Keys of `ExtGState`, images and forms (rows 20, 23, 25) under `Remove`: an indirect
/// and a direct `ExtGState`, an image and a form lose exactly the keys of the rules, the
/// rules are gone from R1, the form keeps its content; veraPDF agrees (part 2); part 1
/// maps its own rule ids to the same keys.
#[test]
fn class_remove_graphics_keys() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let file = |profile: &[u8]| {
        common::content::page(
            "/ExtGState << /GS0 5 0 R /GS1 << /Type /ExtGState /TR /Identity /LW 2 >> >> \
             /XObject << /Im1 6 0 R /Fm1 7 0 R >>",
            b"/GS0 gs /GS1 gs /Im1 Do /Fm1 Do",
            vec![
                b"<< /Type /ExtGState /TR /Identity /TR2 /Identity /HTP [0 0] /LW 1 >>".to_vec(),
                common::content::stream(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 \
                     /ColorSpace [/ICCBased 8 0 R] /BitsPerComponent 8 /Interpolate true \
                     /OPI << /2.0 << /Type /OPI /Version 2.0 /F (x) /Inks /full_color >> >> \
                     /Alternates []",
                    b"\x80",
                ),
                common::content::form(
                    "/OPI << /2.0 << /Type /OPI /Version 2.0 /F (x) /Inks /full_color >> >> \
                     /PS 9 0 R /Subtype2 /PS /Ref << /F (x.pdf) /Page 0 >>",
                    b"0 0 1 1 re n",
                ),
                common::content::stream("/N 1", profile),
                common::content::stream("", b"% PostScript"),
            ],
        )
    };
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-graphics-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let gone = |doc: &Document, num: u32, keys: &[&str]| {
        let dict = dict_at(doc, num);
        for key in keys {
            assert!(!dict.contains_key(key.as_bytes()), "{num} {key}");
        }
    };
    for (part, input, rules) in [
        (
            &A2B,
            file(GRAY),
            &[
                "pdfa2:6.2.5-1",
                "pdfa2:6.2.5-2",
                "pdfa2:6.2.5-3",
                "pdfa2:6.2.8-1",
                "pdfa2:6.2.8-2",
                "pdfa2:6.2.8-3",
                "pdfa2:6.2.9-1",
                "pdfa2:6.2.9-2",
            ][..],
        ),
        (
            &A1B,
            file(&gray_v2()),
            &[
                "pdfa1:6.2.8-1",
                "pdfa1:6.2.8-2",
                "pdfa1:6.2.4-1",
                "pdfa1:6.2.4-2",
                "pdfa1:6.2.4-3",
                "pdfa1:6.2.5-1",
                "pdfa1:6.2.6-1",
            ][..],
        ),
    ] {
        let mut doc = open(&input);
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        for rule in rules {
            assert!(
                converted.before.findings.iter().any(|f| f.rule == *rule),
                "{rule}"
            );
            assert!(
                converted.after.findings.iter().all(|f| f.rule != *rule),
                "{rule}"
            );
        }
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        // Part 1 does not ban `/HTP`.
        let states: &[&str] = if part == &A2B {
            &["TR", "TR2", "HTP"]
        } else {
            &["TR", "TR2"]
        };
        gone(&out, 5, states);
        assert_eq!(dict_at(&out, 5).contains_key(b"HTP"), part == &A1B);
        gone(&out, 6, &["Alternates", "OPI", "Interpolate"]);
        gone(&out, 7, &["OPI", "PS", "Subtype2", "Ref"]);
        assert!(dict_at(&out, 5).contains_key(b"LW"));
        assert_eq!(stream_of(&out, 7).1, b"0 0 1 1 re n");
        let resources = match value_at(&out, &dict_at(&out, 3), b"Resources") {
            Some(ifpdf_cos::Object::Dict(resources)) => resources,
            other => panic!("{other:?}"),
        };
        let Some(ifpdf_cos::Object::Dict(states)) = resources.get(b"ExtGState").cloned() else {
            panic!("{resources:?}");
        };
        let Some(ifpdf_cos::Object::Dict(direct)) = states.get(b"GS1") else {
            panic!("{states:?}");
        };
        assert!(!direct.contains_key(b"TR") && direct.contains_key(b"LW"));
        if part == &A2B {
            assert!(converted.claimable, "{:?}", converted.kept);
            let failed =
                verapdf_failed(&vera, &root.join("A2b"), Flavour::A2b, &written.saved.bytes);
            assert!(failed.is_empty(), "{failed:?}");
        }
    }
}

/// `/AS` of direct optional content configurations (6.9-4, `/D` and an entry of
/// `/Configs`): `Remove` removes both and keeps `/Name` and `/Order`, R1 has no 6.9-4 and
/// veraPDF accepts the claim; `Keep` keeps `/AS`; `Fail` refuses.
#[test]
fn direct_layer_states_are_removed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let usage = "/AS [<< /Event /View /Category [/Zoom] /OCGs [4 0 R] >>]";
    let objects = vec![
        format!(
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [4 0 R] \
             /D << /Name (Default) /Order [4 0 R] {usage} >> \
             /Configs [<< /Name (Other) /Order [4 0 R] {usage} >>] >> >>"
        )
        .into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        PAGE.to_vec(),
        b"<< /Type /OCG /Name (L1) >>".to_vec(),
    ];
    let input = common::pdf(&objects, common::ID);
    let states = |report: &ifpdf_conform::Report| {
        report
            .findings
            .iter()
            .filter(|f| f.rule == "pdfa2:6.9-4")
            .count()
    };
    let error = convert(&mut open(&input), &A2B, Policy::Fail).expect_err("refuses");
    assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM, "{}", error.message);
    let configs = |doc: &Document| -> Vec<ifpdf_cos::Dict> {
        let Some(ifpdf_cos::Object::Dict(ocp)) = doc.catalog().get(b"OCProperties").cloned() else {
            panic!("no /OCProperties");
        };
        let mut found = Vec::new();
        if let Some(ifpdf_cos::Object::Dict(default)) = ocp.get(b"D") {
            found.push(default.clone());
        }
        if let Some(ifpdf_cos::Object::Array(items)) = ocp.get(b"Configs") {
            for item in items {
                if let ifpdf_cos::Object::Dict(config) = item {
                    found.push(config.clone());
                }
            }
        }
        found
    };
    for (policy, kept) in [(Policy::Keep, true), (Policy::Remove, false)] {
        let mut doc = open(&input);
        let converted = convert(&mut doc, &A2B, policy).expect("converts");
        assert_eq!(states(&converted.before), 2);
        assert_eq!(states(&converted.after), if kept { 2 } else { 0 });
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        let found = configs(&out);
        assert_eq!(found.len(), 2);
        for config in &found {
            assert_eq!(config.contains_key(b"AS"), kept);
            assert!(config.contains_key(b"Name") && config.contains_key(b"Order"));
        }
        if kept {
            assert!(!converted.claimable);
            continue;
        }
        assert!(converted.claimable, "{:?}", converted.kept);
        assert!(
            converted
                .warnings
                .iter()
                .any(|w| w.code == ifpdf_pdfa::REMOVED && w.text.contains("/AS")),
            "{:?}",
            converted.warnings
        );
        let root = std::env::temp_dir().join(format!("pdfe-pdfa-states-{}", std::process::id()));
        let vera = verapdf_utc(&root);
        let failed = verapdf_failed(&vera, &root.join("A2b"), Flavour::A2b, &written.saved.bytes);
        assert!(failed.is_empty(), "{failed:?}");
    }
}

/// The keys of halftones (row 21), one of an object, a direct one and one of a type 5 halftone that
/// two states name. A halftone complete without `/HalftoneName` loses the name and stays the `/HT` of
/// its states, at every policy. One without `/Frequency` leaves with the `/HT` of its state under
/// `Remove`, a warning names the state, and `Fail` refuses; the state keeps its other keys. The rules
/// are gone from R1 and veraPDF agrees.
#[test]
fn halftones_are_removed_from_their_states() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let screen = "/Type /Halftone /HalftoneType 1 /Angle 0 /SpotFunction /Round";
    let whole = format!("{screen} /Frequency 60");
    let input = |first: &str| {
        common::content::page(
            &format!(
                "/ExtGState << /GS0 5 0 R /GS1 << /Type /ExtGState /LW 2 \
                 /HT << {whole} /HalftoneName (direct) >> >> /GS2 7 0 R /GS3 10 0 R >>"
            ),
            b"/GS0 gs /GS1 gs /GS2 gs /GS3 gs 0 0 1 1 re n",
            vec![
                b"<< /Type /ExtGState /HT 6 0 R /LW 1 >>".to_vec(),
                format!("<< {first} /HalftoneName (object) >>").into_bytes(),
                b"<< /Type /ExtGState /HT 8 0 R /LW 3 >>".to_vec(),
                b"<< /Type /Halftone /HalftoneType 5 /Default 9 0 R >>".to_vec(),
                format!("<< {whole} /HalftoneName (component) >>").into_bytes(),
                b"<< /Type /ExtGState /HT 8 0 R /LW 4 >>".to_vec(),
            ],
        )
    };
    let halftone = |f: &ifpdf_conform::Finding| f.rule.starts_with("pdfa2:6.2.5-");
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-halftones-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let error = convert(&mut open(&input(screen)), &A2B, Policy::Fail).expect_err("refuses");
    assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM, "{}", error.message);
    for (first, policy) in [
        (screen, Policy::Remove),
        (&whole, Policy::Keep),
        (&whole, Policy::Remove),
        (&whole, Policy::Fail),
    ] {
        let mut doc = open(&input(first));
        let converted = convert(&mut doc, &A2B, policy).expect("converts");
        let found = converted.before.findings.iter().filter(|f| halftone(f));
        let named: BTreeSet<_> = found.map(|f| f.place.object.map(|id| id.num)).collect();
        assert_eq!(named, BTreeSet::from([Some(3), Some(6), Some(9)]));
        assert!(!converted.after.findings.iter().any(halftone));
        assert!(converted.claimable, "{:?}", converted.kept);
        let removed: Vec<_> = converted
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_pdfa::REMOVED)
            .map(|w| w.text.as_str())
            .collect();
        let gone = first == screen;
        assert_eq!(
            removed,
            vec!["/HT removed from object 5 0"; usize::from(gone)]
        );
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        for (num, width) in [(5, 1), (7, 3), (10, 4)] {
            let dict = dict_at(&out, num);
            assert_eq!(dict.contains_key(b"HT"), num != 5 || !gone, "{num}");
            let width = ifpdf_cos::Object::Int(width);
            assert_eq!(dict.get(b"LW"), Some(&width), "{num}");
        }
        let direct = below(&out, 3, &["Resources", "ExtGState", "GS1", "HT"]);
        let mut halftones = vec![direct, dict_at(&out, 9)];
        if !gone {
            halftones.push(dict_at(&out, 6));
        }
        for dict in halftones {
            assert!(!dict.contains_key(b"HalftoneName") && dict.contains_key(b"Frequency"));
        }
        let failed = verapdf_failed(&vera, &root.join("A2b"), Flavour::A2b, &written.saved.bytes);
        assert!(failed.is_empty(), "{failed:?}");
    }
}

/// `/TransferFunction` of a halftone (6.2.5-6). `/Identity` of a component that serves `/Cyan` and a
/// spot: the cyan gets a copy without it, the spot keeps it, at every policy. The same object as the
/// `/HT` of a state, and a function in place of `/Identity`, leave with the whole `/HT` under
/// `Remove` and stay under `Keep`. Catches a tone lost as a fix and a spot left without the function
/// it needs.
#[test]
fn transfer_functions_of_halftones_leave_where_none_needs_them() {
    let screen = "/HalftoneType 1 /Frequency 60 /Angle 0 /SpotFunction /Round";
    let function = "<< /FunctionType 2 /Domain [0 1] /N 2 >>";
    let input = |states: &str, transfer: &str| {
        common::content::page(
            &format!("/ExtGState << {states} >>"),
            b"/G gs /H gs 0 0 1 1 re n",
            vec![
                b"<< /HalftoneType 5 /Cyan 6 0 R /Spot 6 0 R /Default 6 0 R >>".to_vec(),
                format!("<< {screen} /TransferFunction {transfer} >>").into_bytes(),
            ],
        )
    };
    let (five, both) = (
        "/G << /HT 5 0 R >> /H << >>",
        "/G << /HT 5 0 R >> /H << /HT 6 0 R >>",
    );
    let shared = input(five, "/Identity");
    for policy in [Policy::Keep, Policy::Fail] {
        let mut doc = open(&shared);
        let converted = convert(&mut doc, &A2B, policy).expect("converts");
        let found = converted.before.findings.iter();
        assert!(found.clone().any(|f| f.rule == "pdfa2:6.2.5-6"));
        assert!(converted.claimable, "{:?}", converted.kept);
        let (five, own) = (dict_at(&doc, 5), dict_at(&doc, 6));
        assert_eq!(five.get(b"Spot"), five.get(b"Default"));
        assert_ne!(five.get(b"Spot"), five.get(b"Cyan"));
        let Some(ifpdf_cos::Object::Dict(cyan)) = value_at(&doc, &five, b"Cyan") else {
            panic!("{five:?}");
        };
        let mut without = own.clone();
        assert!(without.remove(b"TransferFunction").is_some());
        assert_eq!(cyan, without);
    }
    for input in [input(both, "/Identity"), input(five, function)] {
        let kept = convert(&mut open(&input), &A2B, Policy::Keep).expect("converts");
        assert!(!kept.claimable && changed_keys(&kept).is_empty());
        convert(&mut open(&input), &A2B, Policy::Fail).expect_err("refuses");
        let mut doc = open(&input);
        let converted = convert(&mut doc, &A2B, Policy::Remove).expect("converts");
        assert!(converted.claimable, "{:?}", converted.kept);
        let state = below(&doc, 3, &["Resources", "ExtGState", "G"]);
        assert!(!state.contains_key(b"HT"));
    }
}

/// A key that refers to null is absent (ISO 32000-1, 7.3.7, 7.3.10): no finding of 6.5.2-1. The
/// references to a null object and to a missing one leave as a fix, at the policies that keep and that
/// refuse, a direct null stays; a real `/AA` stays under `Keep` and refuses under `Fail`. Catches a null
/// key counted as a loss, and a real one dropped as null.
#[test]
fn keys_that_refer_to_null_are_dropped_as_a_fix() {
    let input = |aa: &str, more: Vec<Vec<u8>>| {
        common::content::catalogued(&format!("/AA {aa}"), "", "/Resources << >>", b"n", more)
    };
    let action = "<< /WC << /S /JavaScript /JS (a) >> >>";
    for (aa, null, leaves) in [
        ("null", true, false),
        ("5 0 R", true, true),
        ("60 0 R", true, true),
        (action, false, false),
    ] {
        let input = input(aa, vec![b"null".to_vec()]);
        for policy in [Policy::Keep, Policy::Fail] {
            let mut doc = open(&input);
            let result = convert(&mut doc, &A2B, policy);
            if !null && policy == Policy::Fail {
                let error = result.expect_err("refuses");
                assert!(error.message.contains("pdfa2:6.5.2-1"), "{}", error.message);
                continue;
            }
            let converted = result.expect("converts");
            let mut found = converted.before.findings.iter();
            assert_eq!(found.any(|f| f.rule == "pdfa2:6.5.2-1"), !null, "{aa}");
            assert_eq!(converted.claimable, null, "{aa}: {:?}", converted.kept);
            assert_eq!(dict_at(&doc, 1).contains_key(b"AA"), !leaves, "{aa}");
            let fixed: Vec<_> = changed_keys(&converted);
            assert_eq!(fixed, vec!["null_keys"; usize::from(leaves)], "{aa}");
        }
    }
}

/// XMP properties without description (row 45, T106): under `Remove` the catalog packet
/// is written without them and keeps every other property with its value, a
/// `pdfa.removed` warning names each, the rule is gone from R1 and veraPDF agrees; `Fail`
/// refuses, `Keep` writes no claim and keeps the property.
#[test]
fn undescribed_xmp_properties_are_removed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let foreign = PROPERTIES.replace(
        "xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">",
        "xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\" xmlns:foo=\"http://example.com/foo/\">\
         <foo:Bar>baz</foo:Bar><foo:Qux>1</foo:Qux>",
    );
    let info =
        "<< /Title (Title X) /Creator (Tool) /Producer (Producer) /ModDate (D:20240102030405Z) >>";
    let input = with_info(info, Some(&header_packet(&foreign)));
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-undescribed-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let names = |packet: &ifpdf_xmp::Packet| -> Vec<(String, String)> {
        packet
            .properties()
            .iter()
            .map(|p| (p.uri.clone(), p.name.clone()))
            .collect()
    };
    for (part, rule, flavour) in [
        (&A2B, "pdfa2:6.6.2.3.1-1", Flavour::A2b),
        (&A1B, "pdfa1:6.7.9-2", Flavour::A1b),
    ] {
        let error = convert(&mut open(&input), part, Policy::Fail).expect_err("refuses");
        assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
        let mut kept = open(&input);
        let converted = convert(&mut kept, part, Policy::Keep).expect("keeps");
        assert!(!converted.claimable);
        let mut doc = open(&input);
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        let found = converted
            .before
            .findings
            .iter()
            .filter(|f| f.rule == rule)
            .count();
        assert_eq!(found, 2);
        assert!(converted.after.findings.iter().all(|f| f.rule != rule));
        let notes = converted
            .warnings
            .iter()
            .filter(|n| n.code == ifpdf_pdfa::REMOVED && n.text.contains("http://example.com/foo/"))
            .count();
        assert_eq!(notes, 2);
        assert!(converted.claimable, "{:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let before = ifpdf_xmp::parse(&header_packet(&foreign)).expect("parses");
        let after = packet_of(&written.saved.bytes).expect("packet");
        let after_names = names(&after);
        for (uri, name) in names(&before) {
            let there = after_names.contains(&(uri.clone(), name.clone()));
            assert_eq!(there, uri != "http://example.com/foo/", "{uri} {name}");
        }
        let failed = verapdf_failed(
            &vera,
            &root.join(part.name.replace('/', "")),
            flavour,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "{} {failed:?}", part.name);
    }
}

/// Part 1, `/N` of an intent profile, `GTS_PDFA1` or `GTS_PDFX` (6.2.3.2-2; T130): a `/N`
/// other than the channels of the profile header is a finding on the profile stream, as
/// veraPDF gives it on the input; a matching `/N` is none. `convert` writes `/N` from the header: the rule
/// is gone, the profile bytes stay, veraPDF accepts. A wrong `/N` of an `ICCBased` space
/// stays class `Cannot`.
#[test]
fn intent_profile_channels_are_fixed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let rule = "pdfa1:6.2.3.2-2";
    let pdfx = |n: u32| {
        common::content::catalogued(
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX \
             /OutputConditionIdentifier (sRGB) /DestOutputProfile 5 0 R >>]",
            "",
            "/Resources << >>",
            b"",
            vec![common::content::stream(&format!("/N {n}"), SRGB)],
        )
    };
    let file = |n: u32| {
        common::content::catalogued(
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 \
             /OutputConditionIdentifier (sRGB) /DestOutputProfile 5 0 R >>]",
            "",
            "/Resources << >>",
            b"",
            vec![common::content::stream(&format!("/N {n}"), SRGB)],
        )
    };
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-channels-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for good in [file(3), pdfx(3)] {
        let good = convert(&mut open(&good), &A1B, Policy::Remove).expect("converts");
        assert!(good.before.findings.iter().all(|f| f.rule != rule));
    }
    for (name, bad) in [("pdfa", file(4)), ("pdfx", pdfx(4))] {
        let root = root.join(name);
        let mut doc = open(&bad);
        let converted = convert(&mut doc, &A1B, Policy::Remove).expect("converts");
        let found: Vec<_> = converted
            .before
            .findings
            .iter()
            .filter(|f| f.rule == rule)
            .collect();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].place.object,
            Some(ifpdf_cos::ObjId { num: 5, r#gen: 0 })
        );
        if vera.is_some() {
            let failed = verapdf_failed(&vera, &root.join("input"), Flavour::A1b, &bad);
            assert!(
                failed
                    .iter()
                    .any(|f| f.contains("clause: \"6.2.3.2\", test: \"2\"")),
                "{failed:?}"
            );
        }
        assert!(converted.after.findings.iter().all(|f| f.rule != rule));
        assert!(converted.fixed.iter().any(|step| step.kind == "keys"));
        assert!(converted.claimable, "{:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let (dict, data) = stream_of(&open(&written.saved.bytes), 5);
        assert_eq!(dict.get(b"N"), Some(&ifpdf_cos::Object::Int(3)));
        assert_eq!(data, SRGB);
        let failed = verapdf_failed(
            &vera,
            &root.join("output"),
            Flavour::A1b,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "{failed:?}");
    }
    let space = common::content::page(
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>",
        b"/CS0 cs 0 0 0 sc 0 0 1 1 re f",
        vec![common::content::stream("/N 4", SRGB)],
    );
    let error = convert(&mut open(&space), &A1B, Policy::Remove).expect_err("refuses");
    assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
    assert!(
        error
            .message
            .contains("not the profile of an output intent"),
        "{}",
        error.message
    );
}

/// A stroke in the initial DeviceGray (ISO 32000-1, Table 52) whose colour is set by `SC`
/// alone is device colour (T131): R0 finds the device gray rule on the page, as veraPDF
/// does on the input (`strokeCS`); the same stroke in an `ICCBased` space set by `CS` is
/// none. Without a field `Remove` refuses with the rule; with the `output_intent` field
/// the output claims and veraPDF accepts (parts 1 and 2).
#[test]
fn initial_gray_set_by_sc_is_device_colour() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let gray = common::content::page("", b"1 SC 0 0 m 9 9 l S", vec![]);
    let icc = common::content::page(
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>",
        b"/CS0 CS 1 SC 0 0 m 9 9 l S",
        vec![common::content::stream("/N 1", &gray_v2())],
    );
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-sc-gray-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for (part, rule, flavour, test) in [
        (
            &A1B,
            "pdfa1:6.2.3.3-3",
            Flavour::A1b,
            "clause: \"6.2.3.3\", test: \"3\"",
        ),
        (
            &A2B,
            "pdfa2:6.2.4.3-4",
            Flavour::A2b,
            "clause: \"6.2.4.3\", test: \"4\"",
        ),
    ] {
        let dir = root.join(part.name.replace('/', ""));
        let report = ifpdf_pdfa::check(
            &open(&icc),
            &Options {
                part: Some(part),
                limits: Limits::default(),
            },
        )
        .expect("checks");
        assert!(report.findings.iter().all(|f| f.rule != rule));
        let error = convert(&mut open(&gray), part, Policy::Remove).expect_err("refuses");
        assert!(error.message.contains(rule), "{}", error.message);
        if vera.is_some() {
            let failed = verapdf_failed(&vera, &dir.join("input"), flavour, &gray);
            assert!(failed.iter().any(|f| f.contains(test)), "{failed:?}");
        }
        let mut doc = open(&gray);
        let converted = ifpdf_pdfa::convert(
            &mut doc,
            &with_fields(part, Some(SRGB), None),
            &Limits::default(),
        )
        .expect("converts");
        assert!(converted.before.findings.iter().any(|f| f.rule == rule));
        assert!(converted.after.findings.iter().all(|f| f.rule != rule));
        assert!(converted.claimable, "{:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let failed = verapdf_failed(&vera, &dir.join("output"), flavour, &written.saved.bytes);
        assert!(failed.is_empty(), "{} {failed:?}", part.name);
    }
}

/// A DeviceRGB shading of a shading pattern under the page `/DefaultRGB` the field
/// `device_defaults` puts (T132): the shading gets that space as its own `/ColorSpace`
/// and veraPDF accepts the output; a shading also painted by `sh` is copied (the copy
/// carries the space, the original keeps DeviceRGB); a direct pattern under the file's own
/// `/DefaultRGB` gets the space where it stands.
#[test]
fn pattern_shadings_take_the_default_space() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let shading = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 9 9] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>";
    let pattern = b"<< /Type /Pattern /PatternType 2 /Shading 6 0 R >>".to_vec();
    let only = common::content::page(
        "/Pattern << /P0 5 0 R >>",
        b"/Pattern cs /P0 scn 0 0 9 9 re f",
        vec![pattern.clone(), shading.as_bytes().to_vec()],
    );
    let shared = common::content::page(
        "/Pattern << /P0 5 0 R >> /Shading << /Sh0 6 0 R >>",
        b"/Pattern cs /P0 scn 0 0 9 9 re f /Sh0 sh",
        vec![pattern, shading.as_bytes().to_vec()],
    );
    let rgb = Some(ifpdf_pdfa::DeviceDefaults {
        rgb: Some(Bytes::from(SRGB.to_vec())),
        ..Default::default()
    });
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-shadings-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let space_of = |doc: &Document, num: u32| value_at(doc, &dict_at(doc, num), b"ColorSpace");
    for (name, input, copied) in [("only", &only, false), ("shared", &shared, true)] {
        let mut doc = open(input);
        let converted = ifpdf_pdfa::convert(
            &mut doc,
            &with_fields(&A2B, None, rgb.clone()),
            &Limits::default(),
        )
        .expect("converts");
        assert!(
            converted
                .before
                .findings
                .iter()
                .any(|f| f.rule == "pdfa2:6.2.4.3-2")
        );
        assert!(converted.fixed.iter().any(|step| step.kind == "shadings"));
        assert!(converted.claimable, "{:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        let page = dict_at(&out, 3);
        let resources = value_at(&out, &page, b"Resources");
        let Some(ifpdf_cos::Object::Dict(resources)) = resources else {
            panic!("{resources:?}");
        };
        let Some(ifpdf_cos::Object::Dict(spaces)) = value_at(&out, &resources, b"ColorSpace")
        else {
            panic!("no /ColorSpace");
        };
        let default = spaces.get(b"DefaultRGB").cloned().expect("/DefaultRGB");
        let target = match dict_at(&out, 5).get(b"Shading") {
            Some(ifpdf_cos::Object::Ref(id)) => id.num,
            other => panic!("{other:?}"),
        };
        assert_eq!(target != 6, copied, "{name}");
        assert_eq!(space_of(&out, target), Some(default), "{name}");
        if copied {
            assert_eq!(
                space_of(&out, 6),
                Some(ifpdf_cos::Object::Name(ifpdf_cos::Name::new("DeviceRGB")))
            );
        }
        let failed = verapdf_failed(&vera, &root.join(name), Flavour::A2b, &written.saved.bytes);
        assert!(failed.is_empty(), "{name} {failed:?}");
    }
    let direct = common::content::page(
        &format!(
            "/ColorSpace << /DefaultRGB [/ICCBased 5 0 R] >> /Pattern << /P0 << /Type /Pattern \
             /PatternType 2 /Shading {shading} >> >>"
        ),
        b"/Pattern cs /P0 scn 0 0 9 9 re f",
        vec![common::content::stream("/N 3", SRGB)],
    );
    let mut doc = open(&direct);
    let converted = convert(&mut doc, &A2B, Policy::Remove).expect("converts");
    assert!(converted.claimable, "{:?}", converted.kept);
    let spaces = below(&doc, 3, &["Resources", "ColorSpace"]);
    let shading = below(&doc, 3, &["Resources", "Pattern", "P0", "Shading"]);
    assert_eq!(shading.get(b"ColorSpace"), spaces.get(b"DefaultRGB"));
}

/// Two pages inherit `/Resources` that name one `/Pattern` object: each page gets its resources, and
/// the pattern's shading the `/DefaultRGB` they share. Under two different `/DefaultRGB` the file is
/// refused. Catches a count of the names that takes each copy of the resources for one more use, and
/// one that lets a pattern through under two defaults.
#[test]
fn a_pattern_of_inherited_resources_takes_one_default() {
    let shading = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 9 9] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>";
    let input = |second: &str| {
        let resources = |white: &str| {
            format!(
                "/Resources << /Pattern 9 0 R /ColorSpace \
                 << /DefaultRGB [/CalRGB << /WhitePoint [{white} 1 1.09] >>] >> >>"
            )
        };
        let page = |parent: u32| {
            format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 9 9] /Contents 7 0 R >>")
        };
        let node = |kid: u32, white: &str| {
            let own = resources(white);
            format!("<< /Type /Pages /Parent 2 0 R /Kids [{kid} 0 R] /Count 1 {own} >>")
        };
        common::pdf(
            &[
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
                node(5, "0.95").into_bytes(),
                node(6, second).into_bytes(),
                page(3).into_bytes(),
                page(4).into_bytes(),
                common::content::stream("", b"/Pattern cs /P scn 0 0 9 9 re f"),
                format!("<< /PatternType 2 /Shading {shading} >>").into_bytes(),
                b"<< /P 8 0 R >>".to_vec(),
            ],
            "",
        )
    };
    let mut doc = open(&input("0.95"));
    let converted = convert(&mut doc, &A2B, Policy::Fail).expect("converts");
    assert!(converted.claimable, "{:?}", converted.kept);
    let space = below(&doc, 8, &["Shading"]).get(b"ColorSpace").cloned();
    let node = below(&doc, 3, &["Resources", "ColorSpace"]);
    assert_eq!(space.as_ref(), node.get(b"DefaultRGB"));
    let error = convert(&mut open(&input("0.9")), &A2B, Policy::Remove).expect_err("refuses");
    assert!(
        error.message.contains("pdfa2:6.2.4.3-2") && error.message.contains("different /Default"),
        "{}",
        error.message
    );
}

/// The fixes of a state at a way: `/RI` of a state in the page and in a category object, `/BM` as an
/// array with an unknown mode. The value itself is changed, at every policy, and what the reader
/// takes of the array decides: a mode part 1 bans is not written. Catches an edit of the holder
/// instead of the value, and the array read by its first item.
#[test]
fn states_are_fixed_at_their_way() {
    let group = "/Group << /S /Transparency /CS [/CalRGB << /WhitePoint [0.95 1 1.09] >>] >>";
    let file = |resources: &str, page: &str, more: Vec<Vec<u8>>| {
        let page = format!("/Resources << {resources} >> {page}");
        common::content::file("", &page, b"/G gs 0 0 9 9 re n", more)
    };
    let state = |fault: &str| format!("<< /G << {fault} /LW 3 >> >>");
    let direct = |fault: &str, page| file(&format!("/ExtGState {}", state(fault)), page, vec![]);
    let category =
        |fault: &str, page| file("/ExtGState 5 0 R", page, vec![state(fault).into_bytes()]);
    let (named, first, multiply) = ("/RI /Foo", "/BM [/Foo /Normal]", "/BM [/Foo /Multiply]");
    let relative = "RelativeColorimetric";
    let page: &[&str] = &["Resources", "ExtGState", "G"];
    for (part, input, holder, way, rule, now) in [
        (&A2B, direct(named, ""), 3, page, "pdfa2:6.2.6-1", relative),
        (
            &A2B,
            category(named, ""),
            5,
            &["G"],
            "pdfa2:6.2.6-1",
            relative,
        ),
        (&A1B, direct(named, ""), 3, page, "pdfa1:6.2.9-1", relative),
        (&A2B, direct(first, ""), 3, page, "pdfa2:6.2.10-1", "Normal"),
        (
            &A2B,
            category(multiply, group),
            5,
            &["G"],
            "pdfa2:6.2.10-1",
            "Multiply",
        ),
        (
            &A1B,
            category(first, ""),
            5,
            &["G"],
            "pdfa1:6.4-4",
            "Normal",
        ),
    ] {
        for policy in [Policy::Keep, Policy::Fail] {
            let mut doc = open(&input);
            let converted = convert(&mut doc, part, policy).expect("converts");
            assert!(
                converted.before.findings.iter().any(|f| f.rule == rule),
                "{rule}"
            );
            assert!(converted.claimable, "{rule}: {:?}", converted.kept);
            let state = below(&doc, holder, way);
            let entries: Vec<_> = state.iter().map(|(_, value)| value.clone()).collect();
            let name = ifpdf_cos::Object::Name(ifpdf_cos::Name::new(now));
            assert_eq!(entries, [name, ifpdf_cos::Object::Int(3)], "{rule}");
            assert!(
                converted
                    .warnings
                    .iter()
                    .all(|note| note.code == ifpdf_pdfa::FIXED)
            );
        }
    }
    for (part, fault, rule) in [
        (&A1B, multiply, "pdfa1:6.4-4"),
        (&A2B, "/BM /Foo", "pdfa2:6.2.10-1"),
    ] {
        let mut doc = open(&direct(fault, ""));
        let error = convert(&mut doc, part, Policy::Remove).expect_err("refuses");
        assert!(error.message.contains(rule), "{}", error.message);
        assert!(changed(&doc).is_empty());
    }
}

/// A `/BM` array counts as transparency by the mode a reader takes, not by its first item: with no
/// blending space of the page `[/Foo /Multiply]` is a finding of 6.2.10-2, `[/Foo /Normal]` is none.
#[test]
fn a_blend_array_is_transparent_by_the_mode_taken() {
    for (modes, transparent) in [("/Foo /Normal", false), ("/Foo /Multiply", true)] {
        let input = common::content::page(
            &format!("/ExtGState << /G << /BM [{modes}] >> >>"),
            b"/G gs 0 0 9 9 re f",
            Vec::new(),
        );
        let report = common::content::report(&input, &A2B);
        let found = report.findings.iter().any(|f| f.rule == "pdfa2:6.2.10-2");
        assert_eq!(found, transparent, "{modes}: {:?}", report.findings);
    }
}

/// A top XMP property whose value does not fit its type (row 45; 6.6.2.3.1-2, part 1
/// 6.7.9-3): `Remove` takes the property out of the catalog packet, every other property
/// stays, veraPDF accepts; `Fail` refuses, `Keep` gives no claim.
#[test]
fn mistyped_xmp_properties_are_removed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let wrong = PROPERTIES.replace(
        "<xmp:MetadataDate>2024-01-02T03:04:05Z</xmp:MetadataDate>",
        "<xmp:MetadataDate>yesterday</xmp:MetadataDate>",
    );
    let info =
        "<< /Title (Title X) /Creator (Tool) /Producer (Producer) /ModDate (D:20240102030405Z) >>";
    let input = with_info(info, Some(&header_packet(&wrong)));
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-mistyped-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for (part, rule, flavour) in [
        (&A2B, "pdfa2:6.6.2.3.1-2", Flavour::A2b),
        (&A1B, "pdfa1:6.7.9-3", Flavour::A1b),
    ] {
        assert!(convert(&mut open(&input), part, Policy::Fail).is_err());
        let kept = convert(&mut open(&input), part, Policy::Keep).expect("keeps");
        assert!(!kept.claimable);
        let mut doc = open(&input);
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        let found = converted.before.findings.iter().filter(|f| f.rule == rule);
        assert_eq!(found.count(), 1, "{}", part.name);
        assert!(converted.after.findings.iter().all(|f| f.rule != rule));
        assert!(converted.claimable, "{:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let before = ifpdf_xmp::parse(&header_packet(&wrong)).expect("parses");
        let after = packet_of(&written.saved.bytes).expect("packet");
        for property in before.properties() {
            let there = after
                .properties()
                .iter()
                .any(|p| p.uri == property.uri && p.name == property.name);
            assert_eq!(there, property.name != "MetadataDate", "{}", property.name);
        }
        let failed = verapdf_failed(
            &vera,
            &root.join(part.name.replace('/', "")),
            flavour,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "{} {failed:?}", part.name);
    }
}

/// A schema description of the extension container: namespace `uri`, prefix `prefix`, one
/// text property `name`; `category` of the property and `more` own fields as given.
fn described_schema(uri: &str, prefix: &str, name: &str, category: &str, more: &str) -> String {
    format!(
        "<rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>{prefix}</pdfaSchema:schema>\
         <pdfaSchema:namespaceURI>{uri}</pdfaSchema:namespaceURI>\
         <pdfaSchema:prefix>{prefix}</pdfaSchema:prefix>{more}\
         <pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType=\"Resource\">\
         <pdfaProperty:name>{name}</pdfaProperty:name>\
         <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
         <pdfaProperty:category>{category}</pdfaProperty:category>\
         <pdfaProperty:description>{name}</pdfaProperty:description>\
         </rdf:li></rdf:Seq></pdfaSchema:property></rdf:li>"
    )
}

/// Wrong extension schema descriptions (row 45; 6.6.2.3.2-1, 6.6.2.3.3-*; part 1 6.7.8-*):
/// `Remove` takes the wrong description and the properties of its schema out of the catalog
/// packet, the good description and its property stay; a wrong container goes whole with
/// the properties of every schema it describes. The description rules and 6.6.2.3.1-1 are
/// gone from R1, the claim holds, veraPDF accepts; `Fail` refuses, `Keep` gives no claim.
#[test]
fn wrong_schema_descriptions_are_removed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    const FOO: &str = "http://example.com/foo/";
    const BAR: &str = "http://example.com/bar/";
    let ns = "xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
              xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" \
              xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\"";
    let packet = |array: &str, category: &str, more: &str| {
        let good = described_schema(FOO, "foo", "One", "external", "");
        let wrong = described_schema(BAR, "bar", "Two", category, more);
        let extension = format!(
            "<rdf:Description rdf:about=\"\" {ns} xmlns:foo=\"{FOO}\" xmlns:bar=\"{BAR}\">\
             <pdfaExtension:schemas><rdf:{array}>{good}{wrong}</rdf:{array}>\
             </pdfaExtension:schemas><foo:One>1</foo:One><bar:Two>2</bar:Two></rdf:Description>"
        );
        header_packet(&format!("{PROPERTIES}{extension}"))
    };
    let info =
        "<< /Title (Title X) /Creator (Tool) /Producer (Producer) /ModDate (D:20240102030405Z) >>";
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-schemas-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    // (packet, rules of parts 2 and 1, whether the good description stays)
    let cases = [
        (
            packet("Bag", "bogus", ""),
            ["6.6.2.3.3-9", "6.7.8-10"],
            true,
        ),
        (
            packet("Bag", "external", "<pdfaSchema:extra>x</pdfaSchema:extra>"),
            ["6.6.2.3.2-1", "6.7.8-1"],
            true,
        ),
        (
            packet("Seq", "external", ""),
            ["6.6.2.3.3-1", "6.7.8-2"],
            false,
        ),
    ];
    for (bytes, rules, good_stays) in &cases {
        let input = with_info(info, Some(bytes));
        for (part, rule, prefix, flavour) in [
            (&A2B, rules[0], "pdfa2", Flavour::A2b),
            (&A1B, rules[1], "pdfa1", Flavour::A1b),
        ] {
            let rule = format!("{prefix}:{rule}");
            assert!(convert(&mut open(&input), part, Policy::Fail).is_err());
            let kept = convert(&mut open(&input), part, Policy::Keep).expect("keeps");
            assert!(!kept.claimable);
            let mut doc = open(&input);
            let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
            assert!(
                converted.before.findings.iter().any(|f| f.rule == rule),
                "{rule}: {:?}",
                converted.before.findings
            );
            let xmp_rules = ["6.6.2.3", "6.7.8-", "6.7.9-"];
            assert!(
                converted
                    .after
                    .findings
                    .iter()
                    .all(|f| xmp_rules.iter().all(|r| !f.rule.contains(r))),
                "{:?}",
                converted.after.findings
            );
            assert!(converted.claimable, "{rule}: {:?}", converted.kept);
            let notes: Vec<_> = converted
                .warnings
                .iter()
                .filter(|n| n.code == ifpdf_pdfa::REMOVED && n.text.contains("extension schema"))
                .collect();
            assert!(!notes.is_empty(), "{rule}");
            let written =
                ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
            let after = packet_of(&written.saved.bytes).expect("packet");
            let has = |uri: &str, name: &str| after.get(uri, name).is_some();
            assert_eq!(has(FOO, "One"), *good_stays, "{rule}");
            assert!(!has(BAR, "Two"), "{rule}");
            assert!(has("http://purl.org/dc/elements/1.1/", "title"), "{rule}");
            let container = after.get("http://www.aiim.org/pdfa/ns/extension/", "schemas");
            match container.map(|c| &c.value) {
                Some(ifpdf_xmp::Value::Bag(list)) => {
                    assert!(*good_stays, "{rule}");
                    assert_eq!(list.len(), 1, "{rule}");
                }
                None => assert!(!*good_stays, "{rule}"),
                other => panic!("{rule}: {other:?}"),
            }
            let failed = verapdf_failed(
                &vera,
                &root.join(format!("{}-{}", part.name.replace('/', ""), rules[0])),
                flavour,
                &written.saved.bytes,
            );
            assert!(failed.is_empty(), "{rule} {failed:?}");
        }
    }
}

/// Part 1 embedded files (row 48; 6.1.11-1, -2): `Remove` takes `/EF` out of the file
/// specification (its `/F` stays; a `GoToR` action keeps it in the file) and
/// `/EmbeddedFiles` out of the catalog `/Names`; the rules are gone from R1, the claim
/// holds, veraPDF accepts; `Fail` refuses, `Keep` gives no claim.
#[test]
fn part_one_embedded_files_are_removed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    use ifpdf_cos::{Body, Object};
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Names [(a.txt) 4 0 R] >> >> \
          /OpenAction << /S /GoToR /F 4 0 R /D [0 /Fit] >> >>"
            .to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        PAGE.to_vec(),
        b"<< /Type /Filespec /F (a.txt) /EF << /F 5 0 R >> >>".to_vec(),
        common::content::stream("/Type /EmbeddedFile", b"hello"),
    ];
    let input = common::pdf(&objects, common::ID);
    assert!(convert(&mut open(&input), &A1B, Policy::Fail).is_err());
    let kept = convert(&mut open(&input), &A1B, Policy::Keep).expect("keeps");
    assert!(!kept.claimable);
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A1B, Policy::Remove).expect("converts");
    let rules = |report: &ifpdf_conform::Report| -> BTreeSet<&'static str> {
        report
            .findings
            .iter()
            .map(|finding| finding.rule)
            .filter(|rule| rule.starts_with("pdfa1:6.1.11-"))
            .collect()
    };
    assert_eq!(
        rules(&converted.before),
        ["pdfa1:6.1.11-1", "pdfa1:6.1.11-2"].into()
    );
    assert!(rules(&converted.after).is_empty());
    assert!(converted.claimable, "{:?}", converted.kept);
    let notes = converted
        .warnings
        .iter()
        .filter(|n| n.code == ifpdf_pdfa::REMOVED)
        .count();
    assert_eq!(notes, 2, "{:?}", converted.warnings);
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let out = open(&written.saved.bytes);
    match out.catalog().get(b"Names") {
        Some(Object::Dict(names)) => assert!(names.get(b"EmbeddedFiles").is_none()),
        other => panic!("{other:?}"),
    }
    let Some(Object::Dict(action)) = out.catalog().get(b"OpenAction") else {
        panic!("no /OpenAction");
    };
    let Some(Object::Ref(id)) = action.get(b"F") else {
        panic!("{action:?}");
    };
    let spec = out.get(*id).expect("read").expect("object");
    let Body::Object(Object::Dict(spec)) = &spec.body else {
        panic!("{spec:?}");
    };
    assert!(spec.get(b"EF").is_none());
    assert!(spec.get(b"F").is_some());
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-files1-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let failed = verapdf_failed(&vera, &root.join("1b"), Flavour::A1b, &written.saved.bytes);
    assert!(failed.is_empty(), "{failed:?}");
}

/// A CMYK output profile (`ifpdf-color` profiles, README beside it).
const ISO_COATED: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

/// The `flatten` field (K10 step 2, T109): a part 1 page with a transparency group, with and
/// without a soft `/CA` (rows of class `P:flatten`), under a CMYK `GTS_PDFA1` intent is refused
/// under `Remove` without the field; with it the page is flattened (the group alone by
/// `force`), R1 has no 6.4 finding, the claim holds and veraPDF accepts.
#[test]
fn flatten_field_converts_part_one_transparency() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-flatten-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    // A soft `/CA` (flattened by detection) and a group alone (flattened only as forced).
    for (name, content) in [
        ("soft", &b"/G gs 0 0 0 1 k 0 0 100 100 re f"[..]),
        ("group", &b"0 0 0 1 k 0 0 100 100 re f"[..]),
    ] {
        let input = common::content::catalogued(
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 \
             /OutputConditionIdentifier (Custom) /DestOutputProfile 5 0 R >>]",
            "",
            "/Group << /S /Transparency /CS /DeviceCMYK >> \
             /Resources << /ExtGState << /G << /CA 0.5 /ca 0.5 >> >> >>",
            content,
            vec![common::content::stream("/N 4", ISO_COATED)],
        );
        let refused = convert(&mut open(&input), &A1B, Policy::Remove).expect_err("refuses");
        assert_eq!(refused.code, ifpdf_pdfa::CANNOT_CONFORM);
        assert!(
            refused.message.contains("pdfa1:6.4-3"),
            "{}",
            refused.message
        );
        let target = PdfaTarget {
            flatten: Some(ifpdf_flatten::Flatten {
                ppi: 72,
                color: ifpdf_flatten::Color {
                    gray: SGREY.into(),
                    rgb: SRGB.into(),
                    cmyk: ISO_COATED.into(),
                    target: ifpdf_flatten::Target::Cmyk,
                    bpc: false,
                    management: Default::default(),
                },
                annotations: ifpdf_flatten::Annotations::Keep,
                unavailable: Vec::new(),
                force: Vec::new(),
                max_channels: 32,
            }),
            ..target(&A1B, Policy::Remove)
        };
        let mut doc = open(&input);
        let converted =
            ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
        assert!(
            converted
                .fixed
                .iter()
                .any(|step| step.kind == "flatten" && step.objects == 1),
            "{name}: {:?}",
            converted.fixed
        );
        assert!(
            converted
                .after
                .findings
                .iter()
                .all(|f| !f.rule.starts_with("pdfa1:6.4-"))
        );
        assert!(converted.claimable, "{name}: {:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let failed = verapdf_failed(&vera, &root.join(name), Flavour::A1b, &written.saved.bytes);
        assert!(failed.is_empty(), "{name}: {failed:?}");
    }
}

/// The catalog and an image name one metadata stream: the claim goes to a stream of the catalog's own,
/// the packet of the image has none. Catches the claim written for the image too.
#[test]
fn the_claim_is_the_catalogs_alone() {
    let packet = common::packet(PROPERTIES);
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 \
                 /ColorSpace [/CalGray << /WhitePoint [0.9505 1 1.089] >>] /Metadata 5 0 R";
    let input = common::content::catalogued(
        "/Metadata 5 0 R",
        "",
        "/Resources << /XObject << /I 6 0 R >> >>",
        b"/I Do",
        vec![
            common::metadata(&packet),
            common::content::stream(image, b"a"),
        ],
    );
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A2B, Policy::Fail).expect("converts");
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let report = common::content::report(&written.saved.bytes, &A2B);
    assert_eq!(report.verdict, Verdict::Conforms);
    let (_, of_image) = stream_of(&doc, 5);
    let of_image = ifpdf_xmp::parse(&of_image).expect("parses");
    assert!(of_image.get(ifpdf_pdfa::PDFAID, "part").is_none());
    assert_eq!(of_image, ifpdf_xmp::parse(&packet).expect("parses"));
}

/// Part 1 with the `flatten` field: 72 ppi, the built-in sources, ISO Coated as the output.
fn flattening(policy: Policy) -> PdfaTarget {
    PdfaTarget {
        flatten: Some(ifpdf_flatten::Flatten {
            ppi: 72,
            color: ifpdf_flatten::Color {
                gray: SGREY.into(),
                rgb: SRGB.into(),
                cmyk: ISO_COATED.into(),
                target: ifpdf_flatten::Target::Cmyk,
                bpc: false,
                management: Default::default(),
            },
            annotations: ifpdf_flatten::Annotations::Keep,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 32,
        }),
        ..target(&A1B, policy)
    }
}

/// A transparency key of a state or an image is judged at the end of its references, as
/// `ifpdf-flatten` reads it: 1, `/Normal`, `/None`, a null behind two and a ring are no violation
/// of part 1, and the claim holds; an array of `/Normal` is one (T51) that needs no flattening. A
/// transparent value behind two is one, and flattening removes it. Catches a claim lost for a
/// neutral value that flattening leaves as it is written.
#[test]
fn transparency_keys_behind_two_references() {
    let input = |alpha: &str| {
        common::content::catalogued(
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 \
             /OutputConditionIdentifier (Custom) /DestOutputProfile 5 0 R >>]",
            "",
            "/Resources << /ExtGState << /G << /ca 6 0 R /BM 8 0 R /SMask 10 0 R >> \
             /Array << /BM [8 0 R ] >> >> /XObject << /I 14 0 R >> /Pattern << /Ring \
             << /PatternType 2 /ExtGState << /ca 12 0 R /BM 12 0 R /SMask 12 0 R >> /Shading \
             << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 9 0] /Function \
             << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >> >> >> >> >>",
            b"/Array gs /G gs 0 0 0 1 k 0 0 100 100 re f /I Do /Pattern cs /Ring scn 0 0 9 9 re f",
            vec![
                common::content::stream("/N 4", ISO_COATED),
                b"7 0 R".to_vec(),
                alpha.into(),
                b"9 0 R".to_vec(),
                b"/Normal".to_vec(),
                b"11 0 R".to_vec(),
                b"/None".to_vec(),
                b"13 0 R".to_vec(),
                b"12 0 R".to_vec(),
                common::content::stream(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                     /ColorSpace /DeviceCMYK /SMask 15 0 R",
                    &[0, 0, 0, 9],
                ),
                b"16 0 R".to_vec(),
                b"null".to_vec(),
            ],
        )
    };
    let flattening = flattening(Policy::Remove);
    let plain = target(&A1B, Policy::Remove);
    for (alpha, target) in [("1", &plain), ("1", &flattening), ("0.5", &flattening)] {
        let converted =
            ifpdf_pdfa::convert(&mut open(&input(alpha)), target, &Limits::default()).expect(alpha);
        assert!(converted.claimable, "{alpha}: {:?}", converted.kept);
        let raster = converted.fixed.iter().any(|step| step.kind == "flatten");
        assert_eq!(raster, alpha == "0.5", "{:?}", converted.fixed);
    }
    let refused = convert(&mut open(&input("0.5")), &A1B, Policy::Remove).expect_err("refused");
    assert!(
        refused.message.contains("pdfa1:6.4-6"),
        "{}",
        refused.message
    );
}

/// A `/Group` behind two references, its `/S` by a reference, is the group of a form and of a page:
/// a violation of part 1, which flattening removes. Catches a claim written for a file that keeps
/// the group, and a page with a group that is not flattened.
#[test]
fn a_group_behind_two_references() {
    for (name, page, form) in [("form", "", "/Group 7 0 R"), ("page", "/Group 7 0 R", "")] {
        let input = common::content::catalogued(
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 \
             /OutputConditionIdentifier (Custom) /DestOutputProfile 5 0 R >>]",
            "",
            &format!("{page} /Resources << /XObject << /F 6 0 R >> >>"),
            b"/F Do",
            vec![
                common::content::stream("/N 4", ISO_COATED),
                common::content::form(form, b"0 0 0 1 k 0 0 1 1 re f"),
                b"8 0 R".to_vec(),
                b"<< /S 9 0 R /CS /DeviceCMYK >>".to_vec(),
                b"/Transparency".to_vec(),
            ],
        );
        let refused = convert(&mut open(&input), &A1B, Policy::Remove).expect_err(name);
        assert!(
            refused.message.contains("pdfa1:6.4-3"),
            "{}",
            refused.message
        );
        let target = flattening(Policy::Remove);
        let mut doc = open(&input);
        let converted = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect(name);
        assert!(converted.claimable, "{name}: {:?}", converted.kept);
    }
}

/// An XObject whose `/Subtype` is behind references is the form or the image it names: its
/// `/Group` and its `/SMask` are violations of part 1, which flattening removes. Catches a claim
/// written for a file whose XObject the check did not look at.
#[test]
fn a_subtype_by_references_names_the_xobject() {
    let keys = "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace";
    let image = format!("/Subtype 9 0 R {keys} /DeviceCMYK /SMask 7 0 R");
    let mask = format!("/Type /XObject /Subtype /Image {keys} /DeviceGray");
    let form = "/Subtype 8 0 R /BBox [0 0 9 9] /Group << /S /Transparency >>";
    for (rule, keys, data, kind) in [
        ("pdfa1:6.4-2", image.as_str(), &[0, 9, 0, 0][..], "/Image"),
        ("pdfa1:6.4-3", form, b"0 0 0 1 k 0 0 1 1 re f", "/Form"),
    ] {
        let input = common::content::catalogued(
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 \
             /OutputConditionIdentifier (Custom) /DestOutputProfile 5 0 R >>]",
            "",
            "/Resources << /XObject << /X 6 0 R >> >>",
            b"/X Do",
            vec![
                common::content::stream("/N 4", ISO_COATED),
                common::content::stream(&format!("/Type /XObject {keys}"), data),
                common::content::stream(&mask, b"\x80"),
                b"9 0 R".to_vec(),
                kind.into(),
            ],
        );
        let refused = convert(&mut open(&input), &A1B, Policy::Remove).expect_err(rule);
        assert!(refused.message.contains(rule), "{}", refused.message);
        let target = flattening(Policy::Remove);
        let mut doc = open(&input);
        let converted = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect(rule);
        assert!(converted.claimable, "{rule}: {:?}", converted.kept);
    }
}

/// The channel cap of the `flatten` field (T109): the raster of a part 1 page gets at most
/// 8 channels whatever `max_channels` the caller gives (here 32). The same translucent page
/// with four spot inks (4 process + 4 = 8 channels) is flattened; with a fifth ink (9) the
/// field is refused as `pdfa.field` with the reason of `ifpdf-flatten`, `flatten.spots`.
///
#[test]
fn flatten_field_caps_part_one_channels() {
    let page = |inks: usize| {
        let mut spaces = String::new();
        let mut content = String::from("/G gs ");
        for ink in 0..inks {
            spaces.push_str(&format!(
                "/S{ink} [/Separation /Ink{ink} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                 /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] "
            ));
            content.push_str(&format!("/S{ink} cs 1 scn {} 0 30 100 re f ", ink * 20));
        }
        common::content::catalogued(
            "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 \
             /OutputConditionIdentifier (Custom) /DestOutputProfile 5 0 R >>]",
            "",
            &format!(
                "/Group << /S /Transparency /CS /DeviceCMYK >> /Resources << \
                 /ExtGState << /G << /CA 0.5 /ca 0.5 >> >> /ColorSpace << {spaces} >> >>"
            ),
            content.as_bytes(),
            vec![common::content::stream("/N 4", ISO_COATED)],
        )
    };
    let target = PdfaTarget {
        flatten: Some(ifpdf_flatten::Flatten {
            ppi: 72,
            color: ifpdf_flatten::Color {
                gray: SGREY.into(),
                rgb: SRGB.into(),
                cmyk: ISO_COATED.into(),
                target: ifpdf_flatten::Target::Cmyk,
                bpc: false,
                management: Default::default(),
            },
            annotations: ifpdf_flatten::Annotations::Keep,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 32,
        }),
        ..target(&A1B, Policy::Keep)
    };
    let mut doc = open(&page(4));
    let converted = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
    assert!(
        converted
            .fixed
            .iter()
            .any(|step| step.kind == "flatten" && step.objects == 1),
        "{:?}",
        converted.fixed
    );
    let mut doc = open(&page(5));
    let error = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect_err("refused");
    assert_eq!(error.code, ifpdf_pdfa::FIELD, "{}", error.message);
    assert!(error.message.contains("flatten.spots"), "{}", error.message);
}

/// The `fonts` field (K10 step 2): text in a non-embedded Helvetica or Symbol, the TrueType and the
/// Type 1 program of the embedding (rows of class `P:fonts`, 6.2.11.4.1-1; part 1 6.3.4-1), is
/// refused under `Remove` without the field; with it the font is embedded, R1 has no font finding,
/// the claim holds and veraPDF accepts.
#[test]
fn fonts_field_embeds_a_missing_font() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    let input = |name: &str| {
        common::content::catalogued(
            "",
            "",
            "/Resources << /Font << /F1 5 0 R >> >>",
            b"BT /F1 12 Tf 10 10 Td (Hello) Tj ET",
            vec![format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} >>").into_bytes()],
        )
    };
    let inputs = [input("Helvetica"), input("Symbol")];
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-fonts-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let parts = [
        (&A2B, "pdfa2:6.2.11.4.1-1", Flavour::A2b),
        (&A1B, "pdfa1:6.3.4-1", Flavour::A1b),
    ];
    let cases = inputs
        .iter()
        .flat_map(|input| parts.map(|part| (input, part)));
    for (input, (part, rule, flavour)) in cases {
        let without = with_fields(part, Some(SRGB), None);
        let refused = ifpdf_pdfa::convert(&mut open(input), &without, &Limits::default())
            .expect_err("refuses");
        assert!(refused.message.contains(rule), "{}", refused.message);
        let target = PdfaTarget {
            fonts: Some(ifpdf_font::embed::Embed::new(
                Vec::new(),
                ifpdf_font::embed::Unavailable::Fail,
            )),
            ..with_fields(part, Some(SRGB), None)
        };
        let mut doc = open(input);
        let converted =
            ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
        assert!(converted.before.findings.iter().any(|f| f.rule == rule));
        assert!(
            converted
                .fixed
                .iter()
                .any(|step| step.kind == "fonts" && step.objects == 1),
            "{:?}",
            converted.fixed
        );
        assert!(converted.claimable, "{}: {:?}", part.name, converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let failed = verapdf_failed(
            &vera,
            &root.join(part.name.replace('/', "")),
            flavour,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "{} {failed:?}", part.name);
    }
}

/// Row 49 (ruling of 2026-12-06, `convert/layers.rs`): an `/Order` by reference that
/// holds itself (directly and through a nested array) ends the walk, an OCG listed twice in
/// `/OCGs` is appended once, and names are given by one growing number past the names
/// taken. Before: the walk recursed without a seen set and appended the OCG per listing.
#[test]
fn layer_order_cycle_and_repeated_ocgs() {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [4 0 R 5 0 R 5 0 R] \
          /D << /Order 6 0 R >> \
          /Configs [<< >> << /Name (Config 1) >> << >> << /Name (Config 3) >>] >> >>"
            .to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        PAGE.to_vec(),
        b"<< /Type /OCG /Name (L1) >>".to_vec(),
        b"<< /Type /OCG /Name (L2) >>".to_vec(),
        b"[4 0 R 6 0 R [7 0 R]]".to_vec(),
        b"[6 0 R 7 0 R]".to_vec(),
    ];
    let mut doc = open(&common::pdf(&objects, common::ID));
    let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    let layers = |report: &ifpdf_conform::Report| -> Vec<&'static str> {
        report
            .findings
            .iter()
            .map(|finding| finding.rule)
            .filter(|rule| rule.contains(":6.9-"))
            .collect()
    };
    assert!(!layers(&converted.before).is_empty());
    assert!(
        layers(&converted.after).is_empty(),
        "{:?}",
        converted.after.findings
    );
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let out = open(&written.saved.bytes);
    let id = |num| ifpdf_cos::ObjId { num, r#gen: 0 };
    let order = out.get(id(6)).expect("reads").expect("object 6");
    let ifpdf_cos::Body::Object(ifpdf_cos::Object::Array(items)) = &order.body else {
        panic!("object 6 is not an array");
    };
    let fives = items
        .iter()
        .filter(|item| item.as_ref_id() == Some(id(5)))
        .count();
    assert_eq!((items.len(), fives), (4, 1), "{items:?}");
    let Some(ifpdf_cos::Object::Dict(ocp)) = out.catalog().get(b"OCProperties") else {
        panic!("no /OCProperties");
    };
    let mut names = Vec::new();
    let name_of = |object: &ifpdf_cos::Object| match object {
        ifpdf_cos::Object::Dict(dict) => match dict.get(b"Name") {
            Some(ifpdf_cos::Object::Str(name)) => String::from_utf8_lossy(name).into_owned(),
            _ => String::new(),
        },
        _ => String::new(),
    };
    names.push(name_of(ocp.get(b"D").expect("/D")));
    let Some(ifpdf_cos::Object::Array(configs)) = ocp.get(b"Configs") else {
        panic!("no /Configs");
    };
    names.extend(configs.iter().map(name_of));
    assert_eq!(
        names,
        ["Default", "Config 2", "Config 1", "Config 4", "Config 3"]
    );
}

/// A budget of steps too small for the configurations ends in `pdf.limit`, not in a
/// partly fixed file that is written (`convert/layers.rs`, one budget from `Limits`).
#[test]
fn layer_fix_is_bounded_by_the_limits() {
    let mut order = String::new();
    for _ in 0..2_000 {
        order.push_str("4 0 R ");
    }
    let objects = vec![
        format!(
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [4 0 R 5 0 R] \
             /D << /Name (D) /Order [{order}] >> >> >>"
        )
        .into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        PAGE.to_vec(),
        b"<< /Type /OCG /Name (L1) >>".to_vec(),
        b"<< /Type /OCG /Name (L2) >>".to_vec(),
    ];
    let input = common::pdf(&objects, common::ID);
    let mut doc = open(&input);
    let free = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    assert!(
        free.before
            .findings
            .iter()
            .any(|finding| finding.rule == "pdfa2:6.9-3")
    );
    assert!(
        !free
            .after
            .findings
            .iter()
            .any(|finding| finding.rule == "pdfa2:6.9-3")
    );
    // The check walks `/Order` within the same ceiling: with it too low 6.9-3 is
    // unchecked and the step leaves `/Order` alone; no ceiling value makes it loop or panic.
    for items in [0u64, 1, 10, 100, 1_000, 2_000, 2_004, 4_000] {
        let mut limits = Limits::default();
        limits.ceiling.items = items;
        let mut doc = open(&input);
        match ifpdf_pdfa::convert(&mut doc, &target(&A2B, Policy::Keep), &limits) {
            Ok(converted) => {
                let fixed = !converted
                    .after
                    .findings
                    .iter()
                    .any(|f| f.rule == "pdfa2:6.9-3")
                    && !converted
                        .after
                        .unchecked
                        .iter()
                        .any(|u| u.rule == "pdfa2:6.9-3");
                assert!(fixed || !converted.claimable, "items {items}");
            }
            Err(error) => assert_eq!(error.code, "pdf.limit", "items {items}: {error:?}"),
        }
    }
}

/// A state in a direct `/Resources` of `/Pages`, which the page inherits and gets as a copy: the copy
/// holds the state as the other fixes leave it, also where `/Pages` is numbered above the page.
/// Catches a copy taken before a fix, which keeps the forbidden key on the page.
#[test]
fn a_state_of_inherited_resources_is_fixed_in_the_copy() {
    let objects = [
        b"<< /Type /Catalog /Pages 4 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 4 0 R /MediaBox [0 0 9 9] /Contents 3 0 R >>".to_vec(),
        b"<< /Length 18 >>\nstream\n/G gs 0 0 1 1 re n\nendstream".to_vec(),
        b"<< /Type /Pages /Kids [2 0 R] /Count 1 /Resources << /ExtGState << /G << /RI /Foo \
          /HT << /HalftoneType 1 /Frequency 60 /Angle 0 /SpotFunction /Round /HalftoneName (x) \
          >> >> >> >> >>"
            .to_vec(),
    ];
    let mut doc = open(&common::pdf(&objects, common::ID));
    let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    for rule in ["pdfa2:6.2.2-2", "pdfa2:6.2.5-5", "pdfa2:6.2.6-1"] {
        let found = converted.before.findings.iter().any(|f| f.rule == rule);
        assert!(found, "{rule}");
    }
    assert!(converted.claimable, "{:?}", converted.kept);
}

/// Row 14 (ruling of 2026-12-06, `convert/keys.rs`): pages that inherit a direct
/// `/Resources` of one `/Pages` node all get a reference to one new object; the output
/// grows by one copy of the dictionary, not by one per page.
#[test]
fn inherited_direct_resources_are_shared() {
    let pages = 40usize;
    let build = |padding: usize| {
        let mut kids = String::new();
        let mut objects = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), Vec::new()];
        for index in 0..pages {
            kids.push_str(&format!("{} 0 R ", index + 3));
            objects.push(
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents {} 0 R >>",
                    pages + 3
                )
                .into_bytes(),
            );
        }
        objects.push(b"<< /Length 7 >>\nstream\n/GS1 gs\nendstream".to_vec());
        objects[1] = format!(
            "<< /Type /Pages /Kids [{kids}] /Count {pages} \
             /Resources << /ExtGState << /GS1 << /Type /ExtGState /LW 1 /Pad ({}) >> >> >> >>",
            "x".repeat(padding)
        )
        .into_bytes();
        common::pdf(&objects, common::ID)
    };
    let written = |padding: usize| {
        let mut doc = open(&build(padding));
        let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
        assert!(
            converted
                .before
                .findings
                .iter()
                .any(|f| f.rule == "pdfa2:6.2.2-2")
        );
        assert!(
            !converted
                .after
                .findings
                .iter()
                .any(|f| f.rule == "pdfa2:6.2.2-2")
        );
        ifpdf_pdfa::write(&mut doc, &converted, &Limits::default())
            .expect("writes")
            .saved
            .bytes
            .to_vec()
    };
    let (small, large) = (written(0), written(10_000));
    let out = open(&large);
    let mut targets = BTreeSet::new();
    for index in 0..pages {
        let id = ifpdf_cos::ObjId {
            num: u32::try_from(index + 3).unwrap(),
            r#gen: 0,
        };
        let page = out.get(id).expect("reads").expect("page");
        let ifpdf_cos::Body::Object(ifpdf_cos::Object::Dict(page)) = &page.body else {
            panic!("page is not a dictionary");
        };
        targets.insert(
            page.get(b"Resources")
                .and_then(ifpdf_cos::Object::as_ref_id),
        );
    }
    assert_eq!(targets.len(), 1, "{targets:?}");
    assert!(targets.iter().all(Option::is_some));
    // 10 000 more bytes in the dictionary: the output grows by the ancestor's dictionary
    // and one copy, not by one copy per page.
    let growth = large.len() - small.len();
    assert!(growth < 3 * 10_000, "growth {growth} for {pages} pages");
}

/// A page with seven annotations and a form of two fields: a hidden `Square` (5) with its
/// `Popup` (6), a widget without `/AP` (7), a good widget (8), a hidden `Popup` (9) of a
/// good `Square` (10), a `Movie` (12); `seven` replaces the widget 7, `more` adds entries
/// to `/Annots`.
fn annotated_file(seven: &str, more: &str) -> Vec<u8> {
    common::content::catalogued(
        "/AcroForm << /Fields [7 0 R 8 0 R] >>",
        "",
        &format!("/Resources << >> /Annots [5 0 R 6 0 R 7 0 R 8 0 R 9 0 R 10 0 R 12 0 R {more}]"),
        b"",
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 2 /Popup 6 0 R \
              /AP << /N 11 0 R >> >>"
                .to_vec(),
            b"<< /Type /Annot /Subtype /Popup /Rect [20 20 40 40] /F 4 /Parent 5 0 R >>".to_vec(),
            seven.as_bytes().to_vec(),
            b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (b) /Rect [30 50 60 60] /F 4 \
              /AP << /N 11 0 R >> >>"
                .to_vec(),
            b"<< /Type /Annot /Subtype /Popup /Rect [70 20 90 40] /F 2 /Parent 10 0 R >>".to_vec(),
            b"<< /Type /Annot /Subtype /Square /Rect [70 70 90 90] /F 4 /Popup 9 0 R \
              /AP << /N 11 0 R >> >>"
                .to_vec(),
            common::content::form("", b""),
            b"<< /Type /Annot /Subtype /Movie /Rect [100 100 120 120] /F 4 >>".to_vec(),
        ],
    )
}

/// The widget 7 of [`annotated_file`]: a field of its own, no `/AP`.
const WIDGET_SEVEN: &str =
    "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [30 30 60 40] /F 4 >>";

/// The `/Annots` entries of page `number`.
fn annots_on(doc: &Document, number: usize) -> Vec<ifpdf_cos::Object> {
    let page = doc.page(number).expect("page").expect("reads");
    match value_at(doc, page.dict(), b"Annots") {
        Some(ifpdf_cos::Object::Array(items)) => items,
        None => Vec::new(),
        other => panic!("{other:?}"),
    }
}

/// The `/Annots` entries of page 1.
fn annots_of(doc: &Document) -> Vec<ifpdf_cos::Object> {
    annots_on(doc, 1)
}

/// Whether `converted` carries the `pdfa.removed` note `text`.
fn removal_noted(converted: &Converted, text: &str) -> bool {
    converted
        .warnings
        .iter()
        .any(|note| note.code == ifpdf_pdfa::REMOVED && note.text == text)
}

/// Annotations of class `Remove` (rows 36, 37, 39; T107): under `Remove` each annotation
/// R0 names leaves `/Annots` with a `pdfa.removed` note, a markup annotation takes its
/// `Popup` along, a removed widget leaves `/Fields`, a staying parent loses the `/Popup`
/// key of a removed popup; the staying annotations keep their order and (but that key)
/// their dictionaries, R1 has no annotation finding, the claim holds and veraPDF accepts
/// the output. `Keep` changes no annotation and gives no claim; `Fail` refuses with no
/// change.
#[test]
fn class_remove_annotations() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    use ifpdf_cos::{ObjId, Object};
    let input = annotated_file(WIDGET_SEVEN, "");
    let id = |num: u32| ObjId { num, r#gen: 0 };
    let refs = |nums: &[u32]| -> Vec<Object> { nums.iter().map(|n| Object::Ref(id(*n))).collect() };
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-annots-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    for (part, flavour) in [
        (&A1B, Flavour::A1b),
        (&A2B, Flavour::A2b),
        (&A3B, Flavour::A3b),
    ] {
        let name = part.name;
        // The annotations R0 names: the removal follows the findings, not a list here.
        let named: BTreeSet<ObjId> = common::content::report(&input, part)
            .findings
            .iter()
            .filter_map(|finding| finding.place.object)
            .filter(|object| (5..=12).contains(&object.num))
            .collect();
        assert_eq!(named, [id(5), id(7), id(9), id(12)].into(), "{name}");

        let error = convert(&mut open(&input), part, Policy::Fail).expect_err("refuses");
        assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM, "{name}");
        let mut doc = open(&input);
        let kept = convert(&mut doc, part, Policy::Keep).expect("keeps");
        assert!(!kept.claimable, "{name}");
        assert!(kept.removed.is_empty(), "{name}: {:?}", kept.removed);
        assert_eq!(annots_of(&doc), annots_of(&open(&input)), "{name}");
        for object in &named {
            assert!(
                kept.kept.iter().any(|item| item.object == Some(*object)),
                "{name}: {object:?} in {:?}",
                kept.kept
            );
        }

        let mut doc = open(&input);
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        // Removed: the named ones and the popup 6 of the markup annotation 5.
        let mut gone = named.clone();
        gone.insert(id(6));
        let step = converted
            .removed
            .iter()
            .find(|step| step.kind == "annotations")
            .unwrap_or_else(|| panic!("{name}: {:?}", converted.removed));
        assert_eq!(step.objects, gone.len(), "{name}");
        for object in &gone {
            let text = format!("annotation {} {} removed", object.num, object.r#gen);
            assert!(
                converted
                    .warnings
                    .iter()
                    .any(|note| note.code == ifpdf_pdfa::REMOVED && note.text == text),
                "{name}: {text} in {:?}",
                converted.warnings
            );
        }
        assert!(
            converted.after.findings.iter().all(|finding| !finding
                .place
                .object
                .is_some_and(|object| gone.contains(&object))),
            "{name}: {:?}",
            converted.after.findings
        );
        // The staying parent 10 of the removed popup 9: its lost key has a note of its own.
        assert!(
            removal_noted(&converted, "/Popup removed from object 10 0"),
            "{name}: {:?}",
            converted.warnings
        );
        assert!(converted.claimable, "{name}: {:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let out = open(&written.saved.bytes);
        let before = open(&input);
        assert_eq!(annots_of(&out), refs(&[8, 10]), "{name}");
        let Some(Object::Dict(form)) = value_at(&out, out.catalog(), b"AcroForm") else {
            panic!("{name}: no /AcroForm");
        };
        assert_eq!(
            value_at(&out, &form, b"Fields"),
            Some(Object::Array(refs(&[8]))),
            "{name}"
        );
        assert_eq!(dict_at(&out, 8), dict_at(&before, 8), "{name}");
        let mut parent = dict_at(&before, 10);
        assert_eq!(parent.remove(b"Popup"), Some(Object::Ref(id(9))));
        assert_eq!(dict_at(&out, 10), parent, "{name}");
        let failed = verapdf_failed(
            &vera,
            &root.join(name.replace('/', "")),
            flavour,
            &written.saved.bytes,
        );
        assert!(failed.is_empty(), "{name} {failed:?}");
    }
}

/// What the annotation removal does not take: a widget with `/Kids` (`unlink` of
/// `ifpdf-content` refuses it) is class `Cannot`: `Remove` refuses with no change, `Keep` removes
/// nothing. An annotation written as a direct dictionary in `/Annots` is removed, and stays under
/// `Keep`.
#[test]
fn annotations_the_removal_refuses() {
    let kids = "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [30 30 60 40] /F 4 \
                /Kids [13 0 R] >>";
    let direct = "<< /Type /Annot /Subtype /Movie /Rect [0 0 5 5] /F 4 >>";
    let reason = "annotation removal refused";
    for part in [&A1B, &A2B] {
        for input in [
            annotated_file(kids, ""),
            annotated_file(WIDGET_SEVEN, direct),
        ] {
            let mut doc = open(&input);
            let kept = convert(&mut doc, part, Policy::Keep).expect("keeps");
            assert!(!kept.claimable && kept.removed.is_empty(), "{reason}");
            assert_eq!(annots_of(&doc), annots_of(&open(&input)), "{reason}");
        }
        let mut doc = open(&annotated_file(kids, ""));
        let error = convert(&mut doc, part, Policy::Remove).expect_err("refuses");
        assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM, "{reason}");
        assert!(
            error.message.contains(reason),
            "{reason}: {}",
            error.message
        );
        assert!(changed(&doc).is_empty(), "{reason}");
        let (mut doc, mut without) = (
            open(&annotated_file(WIDGET_SEVEN, direct)),
            open(&annotated_file(WIDGET_SEVEN, "")),
        );
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        assert!(converted.claimable, "{:?}", converted.kept);
        convert(&mut without, part, Policy::Remove).expect("converts");
        assert_eq!(annots_of(&doc), annots_of(&without));
    }
}

/// Direct annotations in `/Annots`, an array of the page and an object: the Movie leaves, the widget
/// becomes an object without its `/AA` and the `/D` of its `/AP`, the Link with a legal action stays
/// as it is. Under `Keep` all stay. Catches a cut at an index the removal moved, which takes the
/// action of the Link, and an edit of an array no page names any more.
#[test]
fn direct_annotations_are_edited_as_objects() {
    use ifpdf_cos::Object;
    let list = "[<< /Type /Annot /Subtype /Movie /Rect [0 0 5 5] /F 4 >> \
                << /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [9 9 20 20] /F 4 \
                /AA << /E << /S /URI /URI (e:) >> >> /AP << /N 6 0 R /D 6 0 R >> >> \
                << /Type /Annot /Subtype /Link /Rect [30 30 40 40] /F 4 \
                /A << /S /URI /URI (e:) >> >>]";
    for shared in [false, true] {
        let annots = if shared { "5 0 R" } else { list };
        let input = common::content::file(
            "",
            &format!("/Resources << >> /Annots {annots}"),
            b"",
            vec![list.as_bytes().to_vec(), common::content::form("", b"")],
        );
        let before = annots_of(&open(&input));
        for part in [&A1B, &A2B] {
            let name = format!("{} {shared}", part.name);
            let mut doc = open(&input);
            let kept = convert(&mut doc, part, Policy::Keep).expect("keeps");
            assert!(!kept.claimable, "{name}");
            assert_eq!(annots_of(&doc), before, "{name}");
            let mut doc = open(&input);
            let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
            assert!(converted.claimable, "{name}: {:?}", converted.kept);
            let after = annots_of(&doc);
            let [Object::Ref(widget), link] = after.as_slice() else {
                panic!("{name}: {after:?}");
            };
            assert_eq!(*link, before[2], "{name}");
            let mut expected = before[1].as_dict().expect("a widget").clone();
            expected.remove(b"AA");
            let Some(Object::Dict(mut looks)) = expected.remove(b"AP") else {
                panic!("{name}: {expected:?}");
            };
            looks.remove(b"D");
            expected.insert(ifpdf_cos::Name::new("AP"), Object::Dict(looks));
            assert_eq!(dict_at(&doc, widget.num), expected, "{name}");
            let note = format!("/AA, /AP/D removed from object {} 0", widget.num);
            assert!(
                removal_noted(&converted, &note),
                "{name}: {:?}",
                converted.warnings
            );
        }
    }
}

/// One `/Annots` array object of two pages with a direct Movie, part 2: nothing stays in the array, so
/// it is on no second page (5.1-2). With a direct Link beside, it is refused before any edit.
#[test]
fn a_shared_array_of_a_direct_annotation_empties() {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
                /Annots 5 0 R >>";
    for (more, converts) in [
        ("", true),
        (
            "<< /Type /Annot /Subtype /Link /Rect [1 1 2 2] /F 4 >>",
            false,
        ),
    ] {
        let list = format!("[<< /Type /Annot /Subtype /Movie /Rect [0 0 5 5] /F 4 >> {more}]");
        let input = common::pdf(
            &[
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
                page.into(),
                page.into(),
                list.into_bytes(),
            ],
            common::ID,
        );
        let mut doc = open(&input);
        match convert(&mut doc, &A2B, Policy::Remove) {
            Ok(converted) => {
                assert!(converts && converted.claimable, "{:?}", converted.kept);
                assert!(annots_on(&doc, 1).is_empty() && annots_on(&doc, 2).is_empty());
            }
            Err(error) => {
                assert!(!converts, "{}", error.message);
                assert!(
                    error.message.contains("5.1-2 (object 5 0)"),
                    "{}",
                    error.message
                );
                assert!(changed(&doc).is_empty());
            }
        }
    }
}

/// Part 1: annotations that stay and refer to a removed attachment, one an object, one direct, and a
/// pop-up by `/Parent`, lose these links; an attachment that is a direct dictionary leaves too.
/// Catches the attachment kept in the file by such a link: R1 finds its `/EF`.
#[test]
fn links_to_a_removed_attachment_leave() {
    use ifpdf_cos::Object;
    let attachment = "<< /Type /Annot /Subtype /FileAttachment /Rect [1 1 9 9] /F 4 \
                      /FS << /Type /Filespec /F (a) /EF << /F 6 0 R >> >> >>";
    let reply = "<< /Type /Annot /Subtype /Text /Rect [9 9 20 20] /F 4 /IRT 5 0 R /RT /Group >>";
    let input = common::content::file(
        "",
        &format!("/Resources << >> /Annots [5 0 R {attachment} 7 0 R {reply} 8 0 R]"),
        b"",
        vec![
            attachment.into(),
            common::content::stream("/Type /EmbeddedFile", b"hello"),
            reply.into(),
            b"<< /Type /Annot /Subtype /Popup /Rect [1 1 9 9] /F 4 /Parent 5 0 R >>".to_vec(),
        ],
    );
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A1B, Policy::Remove).expect("converts");
    assert!(converted.claimable, "{:?}", converted.kept);
    let after: Vec<u32> = annots_of(&doc)
        .iter()
        .filter_map(Object::as_ref_id)
        .map(|id| id.num)
        .collect();
    let [7, lifted, 8] = after[..] else {
        panic!("{after:?}");
    };
    for (num, keys, note) in [
        (7, [b"IRT".as_slice(), b"RT"], "/IRT, /RT"),
        (lifted, [b"IRT", b"RT"], "/IRT, /RT"),
        (8, [b"Parent", b"Parent"], "/Parent"),
    ] {
        let annotation = dict_at(&doc, num);
        assert!(annotation.contains_key(b"Rect"));
        assert!(
            !keys.iter().any(|key| annotation.contains_key(key)),
            "{num}"
        );
        let note = format!("{note} removed from object {num} 0: a removed annotation");
        assert!(
            removal_noted(&converted, &note),
            "{note}: {:?}",
            converted.warnings
        );
    }
}

/// `/AP` with more than `/N`: `Remove` takes the other keys out, in the annotation and in an object of
/// its own; `Fail` refuses, and so does `Remove` where `/N` is wrong too, each before any edit.
/// Catches a look lost under `Fail`, and an `/N` judged only after the edits.
#[test]
fn other_looks_of_an_appearance_are_removed() {
    use ifpdf_cos::Name;
    let file = |normal: &str| {
        let square = "/Type /Annot /Subtype /Square /F 4";
        common::content::file(
            "",
            "/Resources << >> /Annots [5 0 R 6 0 R]",
            b"",
            vec![
                format!("<< {square} /Rect [1 1 9 9] /AP << /N {normal} /D 8 0 R >> >>").into(),
                format!("<< {square} /Rect [9 9 20 20] /AP 7 0 R >>").into(),
                b"<< /N 8 0 R /R 8 0 R /D 8 0 R >>".to_vec(),
                common::content::form("", b""),
            ],
        )
    };
    let looks =
        |dict: ifpdf_cos::Dict| -> Vec<Name> { dict.iter().map(|(key, _)| key.clone()).collect() };
    for (part, rule) in [(&A1B, "pdfa1:6.5.3-4"), (&A2B, "pdfa2:6.3.3-2")] {
        let mut doc = open(&file("8 0 R"));
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        assert!(converted.claimable, "{:?}", converted.kept);
        assert_eq!(looks(below(&doc, 5, &["AP"])), [Name::new("N")]);
        assert_eq!(looks(dict_at(&doc, 7)), [Name::new("N")]);
        for note in [
            "/AP/D removed from object 5 0",
            "/D, /R removed from object 7 0",
        ] {
            assert!(
                removal_noted(&converted, note),
                "{note}: {:?}",
                converted.warnings
            );
        }
        for (normal, policy) in [("8 0 R", Policy::Fail), ("<< /On 8 0 R >>", Policy::Remove)] {
            let mut doc = open(&file(normal));
            let error = convert(&mut doc, part, policy).expect_err("refuses");
            let expected = if policy == Policy::Fail {
                format!("{rule} (object 5 0)")
            } else {
                "/N is not a stream".to_owned()
            };
            assert!(error.message.contains(&expected), "{}", error.message);
            assert!(changed(&doc).is_empty());
        }
        let found = common::content::report(&file("<< /On 8 0 R >>"), part);
        assert!(found.findings.iter().any(|found| found.rule == rule));
    }
}

/// Part 1 (rows 38, 48): a `FileAttachment` annotation with a direct file specification
/// leaves with its `/EF` (6.1.11-1 names the annotation), and an annotation with `/CA`
/// other than 1 is removed when no `flatten` field is given; the other annotation stays,
/// the claim holds and veraPDF accepts the output.
#[test]
fn part_one_attachment_and_opacity_annotations_are_removed() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    use ifpdf_cos::{ObjId, Object};
    let input = common::content::file(
        "",
        "/Resources << >> /Annots [5 0 R 7 0 R 8 0 R]",
        b"",
        vec![
            b"<< /Type /Annot /Subtype /FileAttachment /Rect [10 10 20 20] /F 4 \
              /FS << /Type /Filespec /F (a.txt) /EF << /F 6 0 R >> >> >>"
                .to_vec(),
            common::content::stream("/Type /EmbeddedFile", b"hello"),
            b"<< /Type /Annot /Subtype /Square /Rect [30 30 50 50] /F 4 /CA 0.5 \
              /AP << /N 9 0 R >> >>"
                .to_vec(),
            b"<< /Type /Annot /Subtype /Square /Rect [60 60 80 80] /F 4 /AP << /N 9 0 R >> >>"
                .to_vec(),
            common::content::form("", b""),
        ],
    );
    let id = |num: u32| ObjId { num, r#gen: 0 };
    let before: BTreeSet<&str> = common::content::report(&input, &A1B)
        .findings
        .iter()
        .map(|finding| finding.rule)
        .collect();
    for rule in ["pdfa1:6.1.11-1", "pdfa1:6.5.2-1", "pdfa1:6.5.3-1"] {
        assert!(before.contains(rule), "{rule} in {before:?}");
    }
    assert!(convert(&mut open(&input), &A1B, Policy::Fail).is_err());
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A1B, Policy::Remove).expect("converts");
    assert!(converted.claimable, "{:?}", converted.kept);
    assert_eq!(annots_of(&doc), vec![Object::Ref(id(8))]);
    assert_eq!(dict_at(&doc, 8), dict_at(&open(&input), 8));
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-annots1-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let failed = verapdf_failed(&vera, &root.join("1b"), Flavour::A1b, &written.saved.bytes);
    assert!(failed.is_empty(), "{failed:?}");
}

/// An annotation two pages list: under `Remove` it leaves the `/Annots` of both pages
/// and counts as one removed annotation; the other annotation of page 1 stays and the
/// claim holds.
#[test]
fn shared_annotation_leaves_every_page() {
    use ifpdf_cos::{ObjId, Object};
    let page = |annots: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> \
             /Annots [{annots}] >>"
        )
        .into_bytes()
    };
    let input = common::pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
            page("5 0 R 6 0 R"),
            page("5 0 R"),
            b"<< /Type /Annot /Subtype /Movie /Rect [100 100 120 120] /F 4 >>".to_vec(),
            b"<< /Type /Annot /Subtype /Square /Rect [70 70 90 90] /F 4 /AP << /N 7 0 R >> >>"
                .to_vec(),
            common::content::form("", b""),
        ],
        common::ID,
    );
    let id = |num: u32| ObjId { num, r#gen: 0 };
    for part in [&A1B, &A2B] {
        let name = part.name;
        let named: BTreeSet<ObjId> = common::content::report(&input, part)
            .findings
            .iter()
            .filter_map(|finding| finding.place.object)
            .filter(|object| (5..=7).contains(&object.num))
            .collect();
        assert_eq!(named, [id(5)].into(), "{name}");
        let mut doc = open(&input);
        assert_eq!(annots_on(&doc, 2), vec![Object::Ref(id(5))], "{name}");
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        assert_eq!(annots_on(&doc, 1), vec![Object::Ref(id(6))], "{name}");
        assert_eq!(annots_on(&doc, 2), Vec::new(), "{name}");
        assert!(
            converted
                .removed
                .iter()
                .any(|step| step.kind == "annotations" && step.objects == 1),
            "{name}: {:?}",
            converted.removed
        );
        assert!(converted.claimable, "{name}: {:?}", converted.kept);
    }
}

/// Two pages with one `/Annots` array (5): when all its annotations leave, the finding 5.1-2 on the
/// array falls with them; an annotation that stays, indirect or direct, keeps it.
#[test]
fn a_shared_array_that_empties_does_not_block() {
    let page =
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Annots 5 0 R >>";
    let square = "<< /Type /Annot /Subtype /Square /Rect [70 70 90 90] /F 4 /AP << /N 8 0 R >> >>";
    let direct = format!("6 0 R {square}");
    for (array, claimable) in [("6 0 R", true), ("6 0 R 7 0 R", false), (&*direct, false)] {
        let input = common::pdf(
            &[
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
                page.as_bytes().to_vec(),
                page.as_bytes().to_vec(),
                format!("[{array}]").into_bytes(),
                b"<< /Type /Annot /Subtype /Movie /Rect [100 100 120 120] /F 4 >>".to_vec(),
                square.as_bytes().to_vec(),
                common::content::form("", b""),
            ],
            common::ID,
        );
        let named: BTreeSet<Option<u32>> = common::content::report(&input, &A2B)
            .findings
            .iter()
            .filter(|finding| finding.rule == "pdfa2:5.1-2")
            .map(|finding| finding.place.object.map(|object| object.num))
            .collect();
        assert_eq!(named, [Some(5)].into(), "{array}");
        match convert(&mut open(&input), &A2B, Policy::Remove) {
            Ok(converted) => assert!(claimable && converted.claimable, "{array}"),
            Err(error) => assert!(
                !claimable && error.message.contains("pdfa2:5.1-2 (object 5 0)"),
                "{array}: {}",
                error.message
            ),
        }
    }
}

/// The notes of the form edits: the only widget (5) of the only field (6) has no `/AP`;
/// under `Remove` the widget, the field node and `/AcroForm` each get a `pdfa.removed`
/// note and `/AcroForm` leaves the catalog. The `annots.xfa` warning of `unlink` is passed
/// on with its code exactly when the form that leaves holds `/XFA`.
///
#[test]
fn removed_fields_and_form_are_noted() {
    // `/XFA` as an array of packets and as one stream (ISO 32000-2, Table 224).
    for (case, form, xfa) in [
        ("plain", "", false),
        ("xfa", " /XFA [(template) 7 0 R]", true),
        ("xfa stream", " /XFA 7 0 R", true),
    ] {
        let mut extras = vec![
            b"<< /Type /Annot /Subtype /Widget /Rect [30 30 60 40] /F 4 /Parent 6 0 R >>".to_vec(),
            b"<< /FT /Tx /T (a) /Kids [5 0 R] >>".to_vec(),
        ];
        if xfa {
            extras.push(common::content::stream("", b"<xdp/>"));
        }
        let input = common::content::catalogued(
            &format!("/AcroForm << /Fields [6 0 R]{form} >>"),
            "",
            "/Resources << >> /Annots [5 0 R]",
            b"",
            extras,
        );
        for part in [&A1B, &A2B] {
            let name = format!("{case} {}", part.name);
            let before = open(&input);
            assert!(value_at(&before, before.catalog(), b"AcroForm").is_some());
            let mut doc = open(&input);
            let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
            for text in [
                "annotation 5 0 removed",
                "form field 6 0 removed: every widget of it is removed",
                "/AcroForm removed: no form field is left",
            ] {
                assert!(
                    removal_noted(&converted, text),
                    "{name}: {text} in {:?}",
                    converted.warnings
                );
            }
            let passed = converted.warnings.iter().any(|note| {
                note.code == ifpdf_pdfa::REMOVED && note.text.starts_with("annots.xfa: ")
            });
            assert_eq!(passed, xfa, "{name}: {:?}", converted.warnings);
            assert_eq!(value_at(&doc, doc.catalog(), b"AcroForm"), None, "{name}");
            assert_eq!(annots_of(&doc), Vec::new(), "{name}");
            assert!(converted.claimable, "{name}: {:?}", converted.kept);
        }
    }
}

/// Part 1, `/CA` of an annotation and the `flatten` field: without the field the
/// annotation is removed (row 38); with the field the rule is left to it: the annotation
/// stays in `/Annots`, no annotation is removed, R1 has no 6.5.3-1, the claim holds and
/// veraPDF accepts the output.
#[test]
fn flatten_field_keeps_the_part_one_opacity_annotation() {
    use common::verapdf::verapdf_utc;
    use ifpdf_conform::testing::verapdf::Flavour;
    use ifpdf_cos::{ObjId, Object};
    let input = common::content::catalogued(
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 \
         /OutputConditionIdentifier (Custom) /DestOutputProfile 5 0 R >>]",
        "",
        "/Resources << >> /Annots [6 0 R]",
        b"0 0 0 1 k 0 0 100 100 re f",
        vec![
            common::content::stream("/N 4", ISO_COATED),
            b"<< /Type /Annot /Subtype /Square /Rect [30 30 50 50] /F 4 /CA 0.5 \
              /AP << /N 7 0 R >> >>"
                .to_vec(),
            common::content::form("", b""),
        ],
    );
    let opacity = |report: &ifpdf_conform::Report| {
        report
            .findings
            .iter()
            .any(|finding| finding.rule == "pdfa1:6.5.3-1")
    };
    assert!(opacity(&common::content::report(&input, &A1B)));
    let listed = vec![Object::Ref(ObjId { num: 6, r#gen: 0 })];

    let mut doc = open(&input);
    let bare = convert(&mut doc, &A1B, Policy::Remove).expect("converts");
    assert!(
        bare.removed.iter().any(|step| step.kind == "annotations"),
        "{:?}",
        bare.removed
    );
    assert_eq!(annots_of(&doc), Vec::new());

    let target = PdfaTarget {
        flatten: Some(ifpdf_flatten::Flatten {
            ppi: 72,
            color: ifpdf_flatten::Color {
                gray: SGREY.into(),
                rgb: SRGB.into(),
                cmyk: ISO_COATED.into(),
                target: ifpdf_flatten::Target::Cmyk,
                bpc: false,
                management: Default::default(),
            },
            annotations: ifpdf_flatten::Annotations::Keep,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 32,
        }),
        ..target(&A1B, Policy::Remove)
    };
    let mut doc = open(&input);
    let converted = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
    assert_eq!(annots_of(&doc), listed);
    // No page is flattened, the key of the annotation is neutralized: one object, not 0.
    let flattened = converted.fixed.iter().find(|step| step.kind == "flatten");
    assert_eq!(flattened.map(|step| step.objects), Some(1));
    assert!(
        converted
            .removed
            .iter()
            .all(|step| step.kind != "annotations"),
        "{:?}",
        converted.removed
    );
    assert!(!opacity(&converted.after), "{:?}", converted.after.findings);
    assert!(converted.claimable, "{:?}", converted.kept);
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-annots-ca-{}", std::process::id()));
    let vera = verapdf_utc(&root);
    let failed = verapdf_failed(&vera, &root.join("1b"), Flavour::A1b, &written.saved.bytes);
    assert!(failed.is_empty(), "{failed:?}");
}

/// What a removed annotation takes along by `/Popup`: only a listed annotation of
/// subtype `Popup`, and only from a markup annotation. The hidden `Square` 5 names the
/// good `Square` 6 (listed, not a popup); the hidden `Square` 7 names the `Popup` 10 no
/// page lists; the hidden `Popup` 8 names the good listed `Popup` 11. Under `Remove`
/// exactly the annotations R0 names are removed and noted; 6 and 11 stay with their
/// dictionaries, 10 is not reported.
#[test]
fn popup_is_taken_along_only_as_a_listed_popup_of_a_markup_annotation() {
    use ifpdf_cos::{ObjId, Object};
    let input = common::content::file(
        "",
        "/Resources << >> /Annots [5 0 R 6 0 R 7 0 R 8 0 R 11 0 R]",
        b"",
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [10 10 20 20] /F 2 /Popup 6 0 R \
              /AP << /N 9 0 R >> >>"
                .to_vec(),
            b"<< /Type /Annot /Subtype /Square /Rect [70 70 90 90] /F 4 /AP << /N 9 0 R >> >>"
                .to_vec(),
            b"<< /Type /Annot /Subtype /Square /Rect [40 10 50 20] /F 2 /Popup 10 0 R \
              /AP << /N 9 0 R >> >>"
                .to_vec(),
            b"<< /Type /Annot /Subtype /Popup /Rect [20 20 40 40] /F 2 /Popup 11 0 R >>".to_vec(),
            common::content::form("", b""),
            b"<< /Type /Annot /Subtype /Popup /Rect [50 20 60 40] /F 4 /Parent 7 0 R >>".to_vec(),
            b"<< /Type /Annot /Subtype /Popup /Rect [70 20 90 40] /F 4 /Parent 6 0 R >>".to_vec(),
        ],
    );
    let id = |num: u32| ObjId { num, r#gen: 0 };
    for part in [&A1B, &A2B] {
        let name = part.name;
        let named: BTreeSet<ObjId> = common::content::report(&input, part)
            .findings
            .iter()
            .filter_map(|finding| finding.place.object)
            .filter(|object| (5..=11).contains(&object.num))
            .collect();
        assert_eq!(named, [id(5), id(7), id(8)].into(), "{name}");
        let mut doc = open(&input);
        let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
        assert_eq!(
            annots_of(&doc),
            vec![Object::Ref(id(6)), Object::Ref(id(11))],
            "{name}"
        );
        let step = converted
            .removed
            .iter()
            .find(|step| step.kind == "annotations")
            .unwrap_or_else(|| panic!("{name}: {:?}", converted.removed));
        assert_eq!(step.objects, named.len(), "{name}");
        for num in 5..=11u32 {
            assert_eq!(
                removal_noted(&converted, &format!("annotation {num} 0 removed")),
                named.contains(&id(num)),
                "{name}: {num} in {:?}",
                converted.warnings
            );
        }
        let before = open(&input);
        assert_eq!(dict_at(&doc, 6), dict_at(&before, 6), "{name}");
        assert_eq!(dict_at(&doc, 11), dict_at(&before, 11), "{name}");
        assert!(converted.claimable, "{name}: {:?}", converted.kept);
    }
}

/// E4 input: a tagged page without content (`/MarkInfo`, structure tree root 4 over a
/// `/Document` element 5) and no XMP, a level B violation `Fix` repairs; `tree` false
/// leaves `/StructTreeRoot` out of the catalog.
fn tagged_input(tree: bool) -> Vec<u8> {
    let root = if tree { "/StructTreeRoot 4 0 R" } else { "" };
    common::pdf(
        &[
            format!("<< /Type /Catalog /Pages 2 0 R /MarkInfo << /Marked true >> {root} >>")
                .into_bytes(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
            b"<< /Type /StructTreeRoot /K 5 0 R >>".to_vec(),
            b"<< /Type /StructElem /S /Document /P 4 0 R >>".to_vec(),
        ],
        common::ID,
    )
}

/// `pdfaid:conformance` values of the written packet.
fn conformance_of(bytes: &[u8]) -> Vec<ifpdf_xmp::Value> {
    packet_of(bytes)
        .expect("packet")
        .properties()
        .iter()
        .filter(|property| property.uri == ifpdf_pdfa::PDFAID && property.name == "conformance")
        .map(|property| property.value.clone())
        .collect()
}

fn letter(text: &str) -> Vec<ifpdf_xmp::Value> {
    vec![ifpdf_xmp::Value::Text(text.to_owned())]
}

/// E4 (a): a tagged input with a level B issue converts to `A2A` under `Remove` with the
/// claim `A`, and veraPDF 2a accepts it. Catches the letter still written as `B`.
#[test]
fn level_a_target_claims_a() {
    let mut doc = open(&tagged_input(true));
    let converted = convert(&mut doc, &A2A, Policy::Remove).expect("converts");
    assert!(converted.claimable, "{:?}", converted.kept);
    assert!(converted.fixed.iter().any(|step| step.kind == "xmp"));
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    assert_eq!(conformance_of(&written.saved.bytes), letter("A"));
    let root = std::env::temp_dir().join(format!("pdfe-pdfa-levela-{}", std::process::id()));
    let Some(vera) = common::verapdf::verapdf_utc(&root) else {
        return;
    };
    let dir = root.join("2a");
    std::fs::create_dir_all(&dir).expect("folder");
    std::fs::write(dir.join("tagged.pdf"), &*written.saved.bytes).expect("file");
    let run = vera.validate(&dir, ifpdf_conform::testing::verapdf::Flavour::A2a);
    let outcome = run.files.get("tagged.pdf").expect("outcome");
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        matches!(
            outcome,
            ifpdf_conform::testing::verapdf::Outcome::Validated {
                compliant: true,
                ..
            }
        ),
        "{outcome:?}"
    );
}

/// E4 (b): without `/StructTreeRoot` an `A2A` target refuses under `Remove` (`Cannot`) and
/// writes no claim under `Keep`. Catches a level rule classed other than `Cannot`.
#[test]
fn level_a_target_without_structure_gets_no_claim() {
    let input = tagged_input(false);
    let mut doc = open(&input);
    let error = convert(&mut doc, &A2A, Policy::Remove).expect_err("refused");
    assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
    assert!(changed(&doc).is_empty());
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A2A, Policy::Keep).expect("converts");
    assert!(!converted.claimable);
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let report =
        ifpdf_pdfa::check(&open(&written.saved.bytes), &Options::default()).expect("checks");
    assert!(report.claims.is_empty(), "{:?}", report.claims);
}

/// The written output of `tagged_input(true)` converted to `part`.
fn claimed_tagged(part: &'static Part) -> Vec<u8> {
    let mut doc = open(&tagged_input(true));
    let converted = convert(&mut doc, part, Policy::Remove).expect("converts");
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    written.saved.bytes.to_vec()
}

/// E4 (c): an input meeting level A and claiming `2U` gets the claim `A` under an `A2A`
/// target with `pdfa.level_changed`; claiming `2A`, it is unchanged under an `A2U` target and
/// keeps its one claim `A`. Catches the claim judged by part number only and a needless
/// rewrite of the claim (principle 1).
#[test]
fn level_claims_by_the_identification_rule() {
    let mut doc = open(&claimed_tagged(&A2U));
    let converted = convert(&mut doc, &A2A, Policy::Remove).expect("converts");
    assert!(!converted.unchanged);
    assert!(
        converted
            .warnings
            .iter()
            .any(|note| note.code == ifpdf_pdfa::LEVEL_CHANGED),
        "{:?}",
        converted.warnings
    );
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    assert_eq!(conformance_of(&written.saved.bytes), letter("A"));
    let mut doc = open(&claimed_tagged(&A2A));
    let converted = convert(&mut doc, &A2U, Policy::Remove).expect("converts");
    assert!(converted.unchanged);
    assert!(changed(&doc).is_empty());
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    assert_eq!(conformance_of(&written.saved.bytes), letter("A"));
}

/// E4 (d): `flatten` with a level A target is refused with `pdfa.field` (D10). Catches the
/// structure tree's marked content dropped by flattening.
#[test]
fn flatten_is_refused_at_level_a() {
    let mut doc = open(&tagged_input(true));
    let target = PdfaTarget {
        flatten: Some(ifpdf_flatten::Flatten {
            ppi: 72,
            color: ifpdf_flatten::Color {
                gray: SGREY.into(),
                rgb: SRGB.into(),
                cmyk: ISO_COATED.into(),
                target: ifpdf_flatten::Target::Cmyk,
                bpc: false,
                management: Default::default(),
            },
            annotations: ifpdf_flatten::Annotations::Keep,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 8,
        }),
        ..target(&A1A, Policy::Remove)
    };
    let error = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect_err("refused");
    assert_eq!(error.code, ifpdf_pdfa::FIELD);
    assert!(changed(&doc).is_empty());
}

/// `/TR` of a state of a Type 3 font that has the name of a good state of the page, and the
/// `/HalftoneName` of the state of a shading pattern, all written directly: under `Remove` each key
/// leaves the dictionary the place names, as with indirect states, and the page's state stays. Catches the state of the page
/// taken for that of the font and a refusal for a state no `/ExtGState` category lists.
#[test]
fn direct_states_are_repaired_where_they_stand() {
    let input = common::content::page(
        "/ColorSpace << /DefaultGray [/CalGray << /WhitePoint [0.95 1 1.09] >>] >> \
         /ExtGState << /G << /LW 2 >> >> \
         /Font << /T << /Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] \
         /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /a 5 0 R >> \
         /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
         /Widths [9] /Resources << /ExtGState << /G << /TR /Identity /LW 5 >> >> >> >> >> \
         /Pattern << /P << /PatternType 2 /ExtGState << /LW 7 /HT << /Type /Halftone \
         /HalftoneType 1 /Frequency 60 /Angle 0 /SpotFunction /Round /HalftoneName (x) >> >> \
         /Shading << /ShadingType 2 /ColorSpace [/CalRGB << /WhitePoint [0.95 1 1.09] >>] \
         /Coords [0 0 9 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] \
         /N 1 >> >> >> >>",
        b"/G gs BT /T 9 Tf (a) Tj ET /Pattern cs /P scn 0 0 9 9 re f",
        vec![common::content::stream("", b"9 0 d0 /G gs 0 0 9 9 re n")],
    );
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A2B, Policy::Remove).expect("converts");
    let states = |report: &ifpdf_conform::Report| {
        let found = report.findings.iter().map(|found| found.rule);
        found
            .filter(|rule| rule.starts_with("pdfa2:6.2.5-"))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        states(&converted.before),
        ["pdfa2:6.2.5-1", "pdfa2:6.2.5-5"]
    );
    assert!(states(&converted.after).is_empty());
    assert!(converted.claimable, "{:?}", converted.kept);
    let page = ["Resources", "ExtGState", "G"];
    let font = ["Resources", "Font", "T", "Resources", "ExtGState", "G"];
    let pattern = ["Resources", "Pattern", "P", "ExtGState"];
    for (way, width) in [(&page[..], 2), (&font, 5), (&pattern, 7)] {
        let state = below(&doc, 3, way);
        assert_eq!(state.get(b"LW"), Some(&ifpdf_cos::Object::Int(width)));
        assert!(!state.contains_key(b"TR"), "{way:?}");
    }
    let halftone = below(&doc, 3, &[&pattern[..], &["HT"]].concat());
    assert!(!halftone.contains_key(b"HalftoneName") && halftone.contains_key(b"Frequency"));
}

/// A state with a violation whose way in the page is too long to be written, below three names of 127
/// bytes (ISO 32000-1, Annex C) that a way writes as `#xx`: the conversion refuses and changes nothing.
/// Catches the key taken out of the page itself, and out of a state whose `/HT` is the page, for that
/// of the state at the end of the way.
#[test]
fn a_state_at_the_end_of_a_long_way_is_not_repaired() {
    let long = "#E9".repeat(127);
    let font = |glyph: u32, resources: &str| {
        format!(
            "/Font << /{long} << /Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] \
             /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /a {glyph} 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
             /Widths [9] /Resources << {resources} >> >> >>"
        )
    };
    let shown = format!("BT /{long} 9 Tf (a) Tj ET");
    let halftone = "/HT << /Type /Halftone /HalftoneType 1 /Frequency 60 /Angle 0 \
                    /SpotFunction /Round /HalftoneName (x) >>";
    for (fault, rule) in [("/TR /Identity", "6.2.5-1"), (halftone, "6.2.5-5")] {
        let state = format!("/ExtGState << /{long} << {fault} >> >>");
        let fonts = font(5, &font(6, &state));
        let input = common::content::file(
            "",
            &format!(
                "/TR /Identity /Resources << {fonts} /ExtGState << /unused << /HT 3 0 R >> >> >>"
            ),
            shown.as_bytes(),
            vec![
                common::content::stream("", format!("9 0 d0 {shown}").as_bytes()),
                common::content::stream("", format!("9 0 d0 /{long} gs").as_bytes()),
            ],
        );
        let mut doc = open(&input);
        let error = convert(&mut doc, &A2B, Policy::Remove).expect_err("refused");
        assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM, "{}", error.message);
        let reasons = error.message.lines();
        let reasons: Vec<_> = reasons
            .filter(|reason| reason.contains(":6.2.5-"))
            .collect();
        assert!(
            matches!(reasons.as_slice(), [only] if only.starts_with(&format!("- pdfa2:{rule} "))),
            "{reasons:?}"
        );
        assert!(changed(&doc).is_empty(), "{fault}");
    }
}

/// A pop-up with an appearance (own rule 5.1-3; ISO 32000-1, 12.5.6.14): the conversion removes `/AP`
/// and nothing else, and the output conforms.
#[test]
fn the_appearance_of_a_popup_is_removed() {
    let input = common::content::file(
        "",
        "/Resources << >> /Annots [5 0 R 6 0 R]",
        b"n",
        vec![
            b"<< /Type /Annot /Subtype /Text /Rect [1 1 9 9] /F 28 /Popup 6 0 R \
              /AP << /N 7 0 R >> >>"
                .to_vec(),
            b"<< /Type /Annot /Subtype /Popup /Rect [1 1 9 9] /Parent 5 0 R /Open false \
              /AP << /N 7 0 R >> >>"
                .to_vec(),
            common::content::form("/Resources << >>", b"0 0 9 9 re n"),
        ],
    );
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A2B, Policy::Fail).expect("converts");
    let found = converted.before.findings.iter();
    assert!(found.clone().any(|found| found.rule == "pdfa2:5.1-3"));
    let popup = dict_at(&doc, 6);
    assert!(
        !popup.contains_key(b"AP") && popup.contains_key(b"Open"),
        "{popup:?}"
    );
    assert!(dict_at(&doc, 5).contains_key(b"AP"));
    assert!(converted.claimable, "{:?}", converted.kept);
}

/// The findings of the appearance that the repair of 5.1-3 removes, DeviceRGB without an output intent
/// in the stream and a `/D` in `/AP`, are not counted by the plan: every policy converts and nothing
/// is said to be kept. A markup annotation with the same stream keeps it in the file, and the finding.
#[test]
fn findings_leave_with_the_appearance_of_a_popup() {
    for (shared, square) in [(false, "8 0 R"), (true, "7 0 R")] {
        let input = common::content::file(
            "",
            "/Resources << >> /Annots [5 0 R 6 0 R]",
            b"n",
            vec![
                format!(
                    "<< /Type /Annot /Subtype /Square /Rect [1 1 9 9] /F 4 /Popup 6 0 R \
                     /AP << /N {square} >> >>"
                )
                .into_bytes(),
                b"<< /Type /Annot /Subtype /Popup /Rect [1 1 9 9] /Parent 5 0 R \
                  /AP << /N 7 0 R /D 7 0 R >> >>"
                    .to_vec(),
                common::content::form("/Resources << >>", b"1 0 0 rg 0 0 9 9 re f"),
                common::content::form("/Resources << >>", b"n"),
            ],
        );
        let report = common::content::report(&input, &A2B);
        for (rule, object) in [("pdfa2:6.2.4.3-2", 7), ("pdfa2:6.3.3-2", 6)] {
            let mut findings = report.findings.iter();
            assert!(
                findings.any(|found| {
                    found.rule == rule && found.place.object.is_some_and(|id| id.num == object)
                }),
                "{shared} {rule}"
            );
        }
        for policy in [Policy::Keep, Policy::Remove, Policy::Fail] {
            let converted = convert(&mut open(&input), &A2B, policy);
            match converted {
                Ok(converted) => {
                    assert!(!shared || policy == Policy::Keep, "{shared} {policy:?}");
                    assert_eq!(converted.claimable, !shared, "{policy:?}");
                    let kept: BTreeSet<_> = converted.kept.iter().map(|item| item.rule).collect();
                    let expected = shared.then_some("pdfa2:6.2.4.3-2");
                    assert_eq!(kept, expected.into_iter().collect(), "{policy:?}");
                    let notes = converted.warnings.iter();
                    let notes = notes.filter(|note| note.code == ifpdf_pdfa::KEPT).count();
                    assert_eq!(notes, usize::from(shared), "{policy:?}");
                }
                Err(error) => assert!(
                    shared
                        && policy != Policy::Keep
                        && error.message.contains("pdfa2:6.2.4.3-2 (object 7 0)")
                        && !error.message.contains("6.3.3-2"),
                    "{shared} {policy:?}: {}",
                    error.message
                ),
            }
        }
    }
}

const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";

/// What a file of [`x4`] is made of.
#[derive(Clone, Copy)]
struct Claiming {
    value: &'static str,
    described: bool,
    /// The intent has its profile, which PDF/X-4 wants (ISO 15930-7, 6.4.2.1).
    profile: bool,
    dated: bool,
    /// The packet claims PDF/A-2b too.
    pdfa: bool,
    content: &'static str,
}

const EARNED: Claiming = Claiming {
    value: "PDF/X-4",
    described: true,
    profile: true,
    dated: true,
    pdfa: false,
    content: "",
};

/// A file with a PDF/X-4 claim of the catalog packet.
fn x4(what: Claiming) -> Vec<u8> {
    let day = "2026-01-01T00:00:00Z";
    let dates = if what.dated {
        format!("xmp:CreateDate=\"{day}\" xmp:ModifyDate=\"{day}\" xmp:MetadataDate=\"{day}\"")
    } else {
        String::new()
    };
    let mut held = format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfxid=\"{PDFXID}\" \
         xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\" pdfxid:GTS_PDFXVersion=\"{}\" \
         xmpMM:VersionID=\"1\" xmpMM:RenditionClass=\"default\" pdf:Trapped=\"False\" \
         xmpMM:DocumentID=\"uuid:00112233-4455-6677-8899-aabbccddeeff\" {dates}>\
         <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">a</rdf:li></rdf:Alt></dc:title>\
         </rdf:Description>",
        what.value
    );
    // `pdf:Trapped`, which PDF/X-4 wants, is not predefined for PDF/A-2.
    let pdf = "http://ns.adobe.com/pdf/1.3/";
    let mut schemas = described_schema(pdf, "pdf", "Trapped", "external", "");
    if what.described {
        schemas += &described_schema(PDFXID, "pdfxid", "GTS_PDFXVersion", "internal", "");
    }
    held += &format!(
        "<rdf:Description rdf:about=\"\" \
         xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
         xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" \
         xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\"><pdfaExtension:schemas>\
         <rdf:Bag>{schemas}</rdf:Bag></pdfaExtension:schemas></rdf:Description>"
    );
    if what.pdfa {
        held += &common::claim_elements("2", "B");
    }
    let days = "/CreationDate (D:20260101000000Z) /ModDate (D:20260101000000Z)";
    let info = format!(
        "<< /Title (a) /Trapped /False {} >>",
        if what.dated { days } else { "" }
    );
    let mut cmyk = gray_v2();
    cmyk[12..20].copy_from_slice(b"prtrCMYK");
    let intent = if what.profile {
        "/DestOutputProfile 7 0 R"
    } else {
        ""
    };
    claiming(
        "/Metadata 5 0 R",
        &info,
        intent,
        vec![
            common::metadata(&common::packet(&held)),
            common::content::stream("/N 4", &cmyk),
            common::content::stream("", what.content.as_bytes()),
        ],
    )
}

/// A page with a `TrimBox` and a `GTS_PDFX` intent (object 6), `/Info` (object 4); `more`:
/// objects 5, 7, 8.
fn claiming(catalog: &str, info: &str, intent: &str, mut more: Vec<Vec<u8>>) -> Vec<u8> {
    let intent = format!(
        "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (CGATS TR 001) \
         /RegistryName (http://www.color.org) /Info (none) {intent} >>"
    );
    more.insert(1, intent.into_bytes());
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /OutputIntents [6 0 R] {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /TrimBox [0 0 100 100] \
          /Resources << >> /Contents 8 0 R >>"
            .to_vec(),
        info.as_bytes().to_vec(),
    ];
    objects.extend(more);
    let mut file = common::pdf(&objects, &format!("{} /Info 4 0 R", common::ID));
    // PDF/X-4 is of PDF 1.6 (ISO 15930-7, 6.2).
    file[5..8].copy_from_slice(b"1.6");
    file
}

/// The texts of the `conform.dropped` warnings.
fn drops(converted: &Converted) -> Vec<&str> {
    let warnings = converted.warnings.iter();
    let dropped = warnings.filter(|note| note.code == ifpdf_conform::DROPPED);
    dropped.map(|note| note.text.as_str()).collect()
}

/// The PDF/X claims of a file, those of unknown values among them.
fn pdfx_claims(bytes: &[u8]) -> Vec<String> {
    use ifpdf_conform::RuleSet;
    let (doc, limits) = (open(bytes), Limits::default());
    let known = ifpdf_pdfx::SET.claims(&doc, &limits).expect("claims");
    let known = known.into_iter().map(|claim| claim.value);
    let unknown = ifpdf_pdfx::unknown_claims(&doc, &limits);
    known.chain(unknown).collect()
}

/// A PDF/X claim that the output does not earn leaves with its line at every policy and the file
/// converts: of `/Info`, of the packet, and one no part of the set has, which is not said to fail.
/// The first has no `/Trapped` (ISO 15930-1, 6.9), the second no profile. Catches the refusal and a claim kept unearned.
#[test]
fn unearned_pdfx_claims_leave() {
    let none = || b"<< >>".to_vec();
    let info = "<< /GTS_PDFXVersion (PDF/X-1:2001) /GTS_PDFXConformance (PDF/X-1a:2001) \
                /Title (a) /CreationDate (D:20260101000000Z) /ModDate (D:20260101000000Z) >>";
    let content = common::content::stream("", b"");
    let of_info = claiming("", info, "", vec![none(), none(), content]);
    let failing = x4(Claiming {
        profile: false,
        ..EARNED
    });
    let unknown = x4(Claiming {
        value: "PDF/X-9",
        ..EARNED
    });
    let fails = "is dropped: the converted file does not conform to it: pdfx.";
    let unchecked = "is dropped: its conformance cannot be checked";
    for (name, input, text) in [
        ("PDF/X-1a:2001", of_info, fails),
        ("PDF/X-4", failing, fails),
        ("PDF/X \"PDF/X-9\"", unknown, unchecked),
    ] {
        assert_eq!(pdfx_claims(&input).len(), 1, "{name}");
        for policy in [Policy::Keep, Policy::Remove, Policy::Fail] {
            let mut doc = open(&input);
            let converted = convert(&mut doc, &A2B, policy).expect("converts");
            let lines = drops(&converted);
            let line = format!("the claim {name} {text}");
            assert!(
                lines.len() == 1 && lines[0].starts_with(&line),
                "{name}: {lines:?}"
            );
            assert!(converted.claimable, "{name}: {:?}", converted.kept);
            let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default());
            let bytes = written.expect("writes").saved.bytes;
            assert_eq!(pdfx_claims(&bytes), Vec::<String>::new(), "{name}");
        }
    }
}

/// A claim that the output earns stays beside the PDF/A claim with the three dates of the edit, one
/// second after the data (ISO 15930-7, 6.10.5); without a date in the file it leaves. Catches the
/// stale dates and a date made up.
#[test]
fn an_earned_pdfx_claim_stays_with_new_dates() {
    let mut doc = open(&x4(EARNED));
    let converted = convert(&mut doc, &A2B, Policy::Fail).expect("converts");
    assert_eq!(drops(&converted), Vec::<&str>::new());
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let verdicts: Vec<_> = written
        .reports
        .iter()
        .map(|report| (report.set, report.verdict))
        .collect();
    let conforms = Verdict::Conforms;
    assert_eq!(verdicts, [("pdfa", conforms), ("pdfx", conforms)]);
    let bytes = &written.saved.bytes;
    assert_eq!(pdfx_claims(bytes), ["PDF/X-4"]);
    let packet = packet_of(bytes).expect("a packet");
    for name in ["ModifyDate", "MetadataDate"] {
        let date = packet.get("http://ns.adobe.com/xap/1.0/", name);
        let Some(ifpdf_xmp::Value::Text(text)) = date.map(|date| &date.value) else {
            panic!("{name}");
        };
        let date = ifpdf_conform::Date::parse_xmp(text).expect("a date");
        assert_eq!(date.seconds(), 1_767_225_601, "{name}");
    }
    let out = open(bytes);
    let date = out.info().and_then(|info| info.get(b"ModDate"));
    let Some(ifpdf_cos::Object::Str(text)) = date else {
        panic!("{date:?}");
    };
    let date = ifpdf_conform::Date::parse_pdf(text).expect("a date");
    assert_eq!(date.seconds(), 1_767_225_601, "ModDate");

    let undated = x4(Claiming {
        dated: false,
        ..EARNED
    });
    let converted = convert(&mut open(&undated), &A2B, Policy::Fail).expect("converts");
    let lines = drops(&converted);
    let line = "the claim PDF/X-4 is dropped: its dates cannot be updated: ";
    assert!(lines.len() == 1 && lines[0].starts_with(line), "{lines:?}");
}

/// A claim whose property the packet does not describe (6.6.2.3.1-1) leaves where it alone keeps
/// the file from PDF/A, at every policy; with another violation (DeviceCMYK, no PDF/A intent)
/// policy 0 writes the file with the PDF/X claim and without the PDF/A one, the others refuse.
/// Catches the property removed as any other and the claim lost for nothing.
#[test]
fn an_undescribed_pdfx_claim_yields_only_to_pdfa() {
    let undescribed = Claiming {
        described: false,
        ..EARNED
    };
    for policy in [Policy::Keep, Policy::Remove, Policy::Fail] {
        let mut doc = open(&x4(undescribed));
        let converted = convert(&mut doc, &A2B, policy).expect("converts");
        let lines = drops(&converted);
        let line = "the claim PDF/X-4 is dropped: PDF/A wants a description of its property";
        assert!(lines.len() == 1 && lines[0].starts_with(line), "{lines:?}");
        assert!(converted.claimable, "{:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default());
        let bytes = written.expect("writes").saved.bytes;
        assert_eq!(pdfx_claims(&bytes), Vec::<String>::new());
    }
    let blocked = x4(Claiming {
        content: "0 0 0 1 k 10 10 20 20 re f",
        ..undescribed
    });
    for policy in [Policy::Remove, Policy::Fail] {
        let error = convert(&mut open(&blocked), &A2B, policy).expect_err("refused");
        assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
    }
    let mut doc = open(&blocked);
    let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    assert_eq!(drops(&converted), Vec::<&str>::new());
    assert!(!converted.claimable);
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    assert_eq!(pdfx_claims(&written.saved.bytes), ["PDF/X-4"]);
    assert_eq!(written.reports[1].verdict, Verdict::Conforms);
}

/// An input that conforms to PDF/A and claims it is not changed while it earns its PDF/X claim;
/// one it does not earn leaves and the PDF/A claim stays. Catches the early return that never
/// judges the claim.
#[test]
fn a_conforming_input_keeps_only_earned_pdfx_claims() {
    let both = Claiming {
        pdfa: true,
        ..EARNED
    };
    let converted = convert(&mut open(&x4(both)), &A2B, Policy::Keep).expect("converts");
    assert!(converted.unchanged && drops(&converted).is_empty());
    let mut doc = open(&x4(Claiming {
        profile: false,
        ..both
    }));
    let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    assert_eq!(converted.before.verdict, Verdict::Conforms);
    assert!(!converted.unchanged && converted.claimable);
    assert_eq!(drops(&converted).len(), 1);
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    assert_eq!(pdfx_claims(&written.saved.bytes), Vec::<String>::new());
    let report = &written.reports[0];
    assert_eq!(
        (report.claims.len(), report.verdict),
        (1, Verdict::Conforms)
    );
}

/// A page tree another reader can read other pages from keeps the claim off, at any policy with a
/// reason that names the call that mends it; after the call the same file is claimed.
#[test]
fn a_page_tree_to_mend_keeps_the_claim_off() {
    let mut bytes = common::minimal(None);
    let at = bytes
        .windows(8)
        .position(|part| part == b"/Count 1")
        .expect("the root /Count");
    bytes[at + 7] = b'2';
    let mut doc = open(&bytes);
    let error = convert(&mut doc, &A2B, Policy::Remove).expect_err("refuses");
    assert!(error.message.contains("drop_null_kids"), "{error:?}");
    assert!(changed(&doc).is_empty());
    let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
    assert!(!converted.claimable);
    assert!(
        converted.kept.iter().any(|item| {
            item.rule == ifpdf_conform::PAGE_TREE_RULE && item.reason.contains("drop_null_kids")
        }),
        "{:?}",
        converted.kept
    );
    let mut doc = open(&bytes);
    doc.drop_null_kids().expect("mends");
    let converted = convert(&mut doc, &A2B, Policy::Remove).expect("converts");
    assert!(converted.claimable, "{:?}", converted.kept);
    ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
}

/// Information written over a direct dictionary in the trailer goes into an object of its own
/// (ISO 32000-2 Table 15).
#[test]
fn information_over_a_direct_dictionary_gets_an_object() {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        PAGE.to_vec(),
    ];
    let input = common::pdf(&objects, &format!("{} /Info << /Title (T) >>", common::ID));
    let mut doc = open(&input);
    let dated = PdfaTarget {
        date: Some(ifpdf_conform::Date::parse_pdf(b"D:20261229120000Z").expect("a date")),
        ..target(&A2B, Policy::Remove)
    };
    let converted = ifpdf_pdfa::convert(&mut doc, &dated, &Limits::default()).expect("converts");
    let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
    let out = open(&written.saved.bytes);
    assert!(matches!(
        out.store().trailer().get(b"Info"),
        Some(ifpdf_cos::Object::Ref(_))
    ));
    let info = out.info().expect("information");
    assert_eq!(
        info.get(b"Title"),
        Some(&ifpdf_cos::Object::Str(b"T".to_vec()))
    );
    assert!(info.contains_key(b"ModDate"));
}

/// The plan edits no object stream and no cross-reference stream of the source: a file with both
/// converts.
#[test]
fn structural_streams_of_the_source_are_not_converted() {
    let input: &[u8] = include_bytes!("../../ifpdf-cos/tests/fixtures/qpdf/hybrid-xref.pdf");
    let kept = PdfaTarget {
        policy: Policy::Keep,
        fonts: Some(ifpdf_font::embed::Embed::new(
            Vec::new(),
            ifpdf_font::embed::Unavailable::Keep,
        )),
        ..with_fields(&A2B, Some(SRGB), None)
    };
    let mut doc = open(input);
    ifpdf_pdfa::convert(&mut doc, &kept, &Limits::default()).expect("converts");
}

/// The PDF/X claims of a file whose `/Info` is a direct dictionary in the trailer: an earned one
/// stays, its date in an object of its own (ISO 32000-2, Table 15); one of `/Info` that is not
/// earned leaves it. Catches the refusal of the store and a claim left behind.
#[test]
fn pdfx_claims_with_a_direct_info() {
    let direct = |bytes: Vec<u8>, info: &str| {
        let text: Vec<u8> = format!("/Info {info}").into_bytes();
        let at = bytes.windows(11).rposition(|w| w == b"/Info 4 0 R");
        let at = at.expect("a trailer");
        let mut out = bytes;
        out.splice(at..at + 11, text);
        out
    };
    let days = "/CreationDate (D:20260101000000Z) /ModDate (D:20260101000000Z)";
    let none = || b"<< >>".to_vec();
    let content = common::content::stream("", b"");
    let of_info = claiming("", "<< >>", "", vec![none(), none(), content]);
    let old = "/GTS_PDFXVersion (PDF/X-1:2001) /GTS_PDFXConformance (PDF/X-1a:2001)";
    for (input, claims) in [
        (
            direct(
                x4(EARNED),
                &format!("<< /Title (a) /Trapped /False {days} >>"),
            ),
            vec!["PDF/X-4"],
        ),
        (
            direct(of_info, &format!("<< /Title (a) {old} {days} >>")),
            vec![],
        ),
    ] {
        assert_eq!(pdfx_claims(&input).len(), 1);
        let mut doc = open(&input);
        let converted = convert(&mut doc, &A2B, Policy::Fail).expect("converts");
        assert_eq!(drops(&converted).len(), 1 - claims.len());
        assert!(converted.claimable, "{:?}", converted.kept);
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default());
        let bytes = written.expect("writes").saved.bytes;
        assert_eq!(pdfx_claims(&bytes), claims);
        let out = open(&bytes);
        let trailer = out.store().trailer().get(b"Info");
        assert!(matches!(trailer, Some(ifpdf_cos::Object::Ref(_))));
        let info = out.info().expect("information");
        assert!(info.contains_key(b"Title") && info.contains_key(b"ModDate"));
        assert!(!info.contains_key(b"GTS_PDFXVersion"));
    }
}

const CAL_GRAY: &str = "/ColorSpace << /DefaultGray [/CalGray << /WhitePoint [0.95 1 1.09] >>] >>";
const HELVETICA: &str = "/Font << /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> >>";
/// Layer 5, off by default.
const OFF_LAYER: &str =
    "/OCProperties << /OCGs [5 0 R] /D << /Name (d) /Order [5 0 R] /OFF [5 0 R] >> >>";

/// `policy` with an order to embed the fonts.
fn embedding(part: &'static Part, policy: Policy) -> PdfaTarget {
    PdfaTarget {
        fonts: Some(ifpdf_font::embed::Embed::new(
            Vec::new(),
            ifpdf_font::embed::Unavailable::Keep,
        )),
        ..target(part, policy)
    }
}

/// The number of fonts the conversion embedded.
fn embedded(converted: &Converted) -> usize {
    let steps = converted.fixed.iter();
    steps
        .filter(|step| step.kind == "fonts")
        .map(|step| step.objects)
        .sum()
}

/// The font of a state the button does not show, and of a form under a layer that is off, is
/// embedded, so the file is written with its claim.
#[test]
fn the_font_of_content_not_shown_is_embedded() {
    let text = format!("/Resources << {CAL_GRAY} {HELVETICA} >>");
    let show = b"BT /H 9 Tf (a) Tj ET";
    let state = common::content::catalogued(
        "/AcroForm << /Fields [5 0 R] >>",
        "",
        "/Resources << >> /Annots [5 0 R]",
        b"n",
        vec![
            b"<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /Rect [10 10 30 30] /F 4 /AS /Off \
              /AP << /N << /On 6 0 R /Off 7 0 R >> >> >>"
                .to_vec(),
            common::content::form(&text, show),
            common::content::form("/Resources << >>", b"n"),
        ],
    );
    let layer = common::content::catalogued(
        OFF_LAYER,
        "",
        &format!("/Resources << {CAL_GRAY} /XObject << /F 6 0 R >> >>"),
        b"/F Do",
        vec![
            b"<< /Type /OCG /Name (l) >>".to_vec(),
            common::content::form(&format!("{text} /OC 5 0 R"), show),
        ],
    );
    // Part 1 forbids layers.
    for (part, input) in [(&A1B, &state), (&A2B, &state), (&A2B, &layer)] {
        let target = embedding(part, Policy::Remove);
        let converted = ifpdf_pdfa::convert(&mut open(input), &target, &Limits::default())
            .unwrap_or_else(|error| panic!("{}: {}", part.name, error.message));
        assert_eq!(embedded(&converted), 1, "{}", part.name);
        assert!(converted.claimable, "{}: {:?}", part.name, converted.kept);
    }
}

/// An item of `/Annots` that is null or refers to no object, beside a state or a hidden layer whose
/// font is not embedded, takes neither the file nor the claim.
#[test]
fn a_null_annotation_beside_content_not_shown_keeps_the_claim() {
    let text = format!("/Resources << {CAL_GRAY} {HELVETICA} >>");
    let show = b"BT /H 9 Tf (a) Tj ET";
    for null in ["null", "99 0 R"] {
        let state = common::content::catalogued(
            "/AcroForm << /Fields [5 0 R] >>",
            "",
            &format!("/Resources << >> /Annots [{null} 5 0 R]"),
            b"n",
            vec![
                b"<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /Rect [10 10 30 30] /F 4 \
                  /AS /Off /AP << /N << /On 6 0 R /Off 7 0 R >> >> >>"
                    .to_vec(),
                common::content::form(&text, show),
                common::content::form("/Resources << >>", b"n"),
            ],
        );
        let layer = common::content::catalogued(
            OFF_LAYER,
            "",
            &format!("/Resources << /XObject << /F 6 0 R >> >> /Annots [{null}]"),
            b"/F Do",
            vec![
                b"<< /Type /OCG /Name (l) >>".to_vec(),
                common::content::form(&format!("{text} /OC 5 0 R"), show),
            ],
        );
        for (name, input) in [("state", state), ("layer", layer)] {
            for policy in [Policy::Keep, Policy::Remove] {
                let target = embedding(&A2B, policy);
                let mut doc = open(&input);
                let converted = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default())
                    .unwrap_or_else(|error| panic!("{name}, {null}: {}", error.message));
                assert_eq!(embedded(&converted), 1, "{name}, {null}");
                assert!(converted.claimable, "{name}, {null}: {:?}", converted.kept);
            }
        }
    }
}

/// The note names the first 20 keys taken out of an object and counts the rest.
#[test]
fn the_note_of_keys_without_effect_is_bounded() {
    let states = (0..25).map(|at| format!("/G{at} << /TR /Identity >> "));
    let states = states.collect::<String>();
    let resources = format!("/ExtGState << {states} >>");
    let content = (0..25).map(|at| format!("/G{at} gs ")).collect::<String>();
    let input = common::content::page(&resources, content.as_bytes(), Vec::new());
    let converted = convert(&mut open(&input), &A2B, Policy::Keep).expect("converts");
    assert!(converted.claimable, "{:?}", converted.kept);
    let mut notes = converted.warnings.iter().map(|note| &note.text);
    let note = notes.find(|text| text.starts_with("without effect"));
    let note = note.expect("a note");
    assert_eq!(note.matches("/TR").count(), 20, "{note}");
    assert!(note.ends_with(" and 5 more"), "{note}");
}

/// A hidden form that paints in the DeviceCMYK of the page has the findings of its shown twin:
/// nothing but this paint uses its `/DefaultCMYK`, a DeviceN over DeviceRGB.
#[test]
fn a_space_only_hidden_content_uses_is_judged_as_shown() {
    let cmyk = "/DefaultCMYK 7 0 R";
    let input = |layer: &str| {
        common::content::catalogued(
            OFF_LAYER,
            "",
            "/Resources << /XObject << /F 6 0 R >> >>",
            b"0 0 0 1 k /F Do",
            vec![
                b"<< /Type /OCG /Name (l) >>".to_vec(),
                common::content::form(
                    &format!("/Resources << /ColorSpace << {cmyk} >> >> {layer}"),
                    b"0 0 5 5 re f",
                ),
                b"[/DeviceN [/A /B /C /D] /DeviceRGB 8 0 R]".to_vec(),
                common::content::stream(
                    "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
                    b"{ pop }",
                ),
            ],
        )
    };
    let rules = |input: &[u8]| {
        let findings = common::content::report(input, &A2B).findings;
        let rules = findings.iter().map(|finding| finding.rule);
        rules.collect::<std::collections::BTreeSet<_>>()
    };
    let shown = rules(&input(""));
    assert!(shown.contains("pdfa2:6.2.4.3-2"), "{shown:?}");
    assert_eq!(rules(&input("/OC 5 0 R")), shown);
}

/// A form nobody sees that cannot be read takes neither the file nor the font of the shown text;
/// it takes the claim.
#[test]
fn a_broken_hidden_form_takes_the_claim_alone() {
    let resources = format!("{CAL_GRAY} {HELVETICA}");
    let input = common::content::catalogued(
        OFF_LAYER,
        "",
        &format!("/Resources << {resources} /XObject << /F 6 0 R >> >>"),
        b"BT /H 9 Tf (a) Tj ET /F Do",
        vec![
            b"<< /Type /OCG /Name (l) >>".to_vec(),
            common::content::form(
                &format!("/Resources << {resources} >> /OC 5 0 R /Filter /Foo"),
                b"n",
            ),
        ],
    );
    let target = embedding(&A2B, Policy::Keep);
    let mut doc = open(&input);
    let converted = ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
    assert_eq!((embedded(&converted), converted.claimable), (1, false));
    ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
}

/// A key that leads to null is no key to the check, and its twin with a value is one.
#[test]
fn a_key_without_a_value_is_no_key_to_the_check() {
    use common::content::{annotated, catalogued, form, page, report};
    let square = |value: &str| {
        let normal = format!("6 0 R /D {value}");
        annotated(
            "/Subtype /Square /F 4",
            &normal,
            vec![form("/Resources << >>", b"n")],
        )
    };
    let layers = |value: &str| {
        let catalog = OFF_LAYER.replace("/OFF [5 0 R]", &format!("/AS {value}"));
        let layer = b"<< /Type /OCG /Name (l) >>".to_vec();
        catalogued(&catalog, "", "/Resources << >>", b"n", vec![layer])
    };
    let filter = |value: &str| {
        let form = form(&format!("/Resources << >> /FFilter {value}"), b"n");
        page("/XObject << /F 5 0 R >>", b"/F Do", vec![form])
    };
    let content = |value: &str| {
        let catalog = format!("/OCProperties {value}");
        catalogued(&catalog, "", "/Resources << >>", b"n", Vec::new())
    };
    let catalog = |entries: String, more: Vec<Vec<u8>>| {
        catalogued(&entries, "", "/Resources << >>", b"n", more)
    };
    let plain = |key: &'static str| move |value: &str| catalog(format!("/{key} {value}"), vec![]);
    let names = |key: &'static str| {
        move |value: &str| catalog(format!("/Names << /{key} {value} >>"), vec![])
    };
    let perms = |value: &str| catalog(format!("/Perms << /X {value} >>"), vec![]);
    let digest = |value: &str| {
        let signature = format!(
            "<< /Type /Sig /Reference [<< /TransformMethod /DocMDP /DigestMethod {value} >>] >>"
        );
        let perms = "/Perms << /DocMDP 5 0 R >>".to_owned();
        catalog(perms, vec![signature.into_bytes()])
    };
    let intent = |value: &str| {
        let intent = "/Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (x)";
        let entries = format!("/OutputIntents [<< {intent} /DestOutputProfileRef {value} >>]");
        catalog(entries, vec![])
    };
    let xfa = |value: &str| catalog(format!("/AcroForm << /Fields [] /XFA {value} >>"), vec![]);
    let fields = |field: String| {
        let parent = b"<< /FT /Sig /T (s) /Kids [6 0 R] >>".to_vec();
        let entries = "/AcroForm << /Fields [5 0 R] >>".to_owned();
        catalog(entries, vec![parent, field.into_bytes()])
    };
    let field = |value: &str| fields(format!("<< /Parent 5 0 R /T (k) /AA {value} >>"));
    // A child without `/FT` and `/T` is a widget of the field: its `/V` is no signature.
    let widget = |value: &str| {
        fields(format!(
            "<< /Parent 5 0 R /T {value} /V << /Type /Sig /ByteRange [0 1] >> >>"
        ))
    };
    let paged = |key: &'static str| {
        move |value: &str| {
            let page = format!("/Resources << >> /{key} {value}");
            catalogued("", "", &page, b"n", vec![])
        }
    };
    let noted = |entries: &'static str| {
        move |value: &str| {
            let form = form("/Resources << >>", b"n");
            annotated(&format!("{entries} {value}"), "6 0 R", vec![form])
        }
    };
    let color = noted("/Subtype /Square /F 4 /C");
    let interior = noted("/Subtype /Square /F 4 /IC");
    let action = noted("/Subtype /Widget /FT /Tx /T (t) /F 4 /A");
    let more = noted("/Subtype /Widget /FT /Tx /T (t) /F 4 /AA");
    let flags = noted("/Subtype /Square /F");
    let embedded = |entries: String| {
        let stream = common::content::stream("/Type /EmbeddedFile", b"hello");
        catalog(format!("/PieceInfo << /X << {entries} >> >>"), vec![stream])
    };
    let files = |value: &str| embedded(format!("/Type /Filespec /F (a) /EF {value}"));
    let unicode = |value: &str| {
        embedded(format!(
            "/Type /Filespec /F (a) /UF {value} /EF << /F 5 0 R >>"
        ))
    };
    let name = |value: &str| {
        embedded(format!(
            "/Type /Filespec /UF (a) /F {value} /EF << /F 5 0 R >>"
        ))
    };
    let shown = |font: String, content: &[u8], properties: &str| {
        let resources = format!("/Font << /H 5 0 R >> /Properties << {properties} >>");
        let map = "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <41> <E000> \
                   endbfchar";
        let map = format!("/CIDInit /ProcSet findresource begin begincmap {map} endcmap end");
        let map = common::content::stream("", map.as_bytes());
        page(&resources, content, vec![font.into_bytes(), map])
    };
    let differences = |value: &str| {
        let encoding = "/Type /Encoding /BaseEncoding /WinAnsiEncoding";
        let font = format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
             /Encoding << {encoding} /Differences {value} >> >>"
        );
        shown(font, b"BT /H 9 Tf (A) Tj ET", "")
    };
    let cover = |value: &str| {
        let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 6 0 R >>";
        let properties = format!("/L << /ActualText {value} >>");
        let content = b"/Span /L BDC BT /H 9 Tf (A) Tj ET EMC";
        shown(font.to_owned(), content, &properties)
    };
    let script = "<< /WC << /S /JavaScript /JS (a) >> >>";
    let file = "<< /F 5 0 R >>";
    type Input<'a> = &'a dyn Fn(&str) -> Vec<u8>;
    // The last: whether the rule is violated without the key, or with it.
    let cases: [(_, _, Input, _, bool); 28] = [
        (&A2B, "pdfa2:6.3.3-2", &square, "6 0 R", false),
        (&A2B, "pdfa2:6.9-4", &layers, "[]", false),
        (&A2B, "pdfa2:6.1.7.1-3", &filter, "/FlateDecode", false),
        (
            &A1B,
            "pdfa1:6.1.13-1",
            &content,
            "<< /OCGs [] /D << >> >>",
            false,
        ),
        (&A2B, "pdfa2:6.5.2-1", &plain("AA"), script, false),
        (
            &A2B,
            "pdfa2:6.4.2-2",
            &plain("NeedsRendering"),
            "true",
            false,
        ),
        (&A2B, "pdfa2:6.11-1", &plain("Requirements"), "[]", false),
        (
            &A2B,
            "pdfa2:6.10-1",
            &names("AlternatePresentations"),
            "<< >>",
            false,
        ),
        (&A2B, "pdfa2:6.1.12-1", &perms, "<< >>", false),
        (&A2B, "pdfa2:6.1.12-2", &digest, "/MD5", false),
        (&A2B, "pdfa2:6.2.3-3", &intent, "<< >>", false),
        (&A2B, "pdfa2:6.4.2-1", &xfa, "(x)", false),
        (&A2B, "pdfa2:6.4.1-2", &field, script, false),
        (&A2B, "pdfa2:6.4.3-1", &widget, "(k)", false),
        (&A2B, "pdfa2:6.5.2-2", &paged("AA"), "<< >>", false),
        (&A2B, "pdfa2:6.10-2", &paged("PresSteps"), "<< >>", false),
        (&A1B, "pdfa1:6.5.3-3", &color, "[1 0 0]", false),
        (&A1B, "pdfa1:6.5.3-3", &interior, "[1 0 0]", false),
        (
            &A2B,
            "pdfa2:6.4.1-1",
            &action,
            "<< /S /GoTo /D [3 0 R /Fit] >>",
            false,
        ),
        (&A2B, "pdfa2:6.4.1-1", &more, script, false),
        (&A1B, "pdfa1:6.1.11-1", &files, file, false),
        (&A2B, "pdfa2:6.8-2", &files, file, false),
        (
            &A1B,
            "pdfa1:6.1.11-2",
            &names("EmbeddedFiles"),
            "<< /Names [] >>",
            false,
        ),
        (&A2U, "pdfa2:6.2.11.7.2-1", &differences, "[65 /g65]", false),
        (&A2B, "pdfa2:6.3.2-1", &flags, "4", true),
        (&A2B, "pdfa2:6.8-2", &unicode, "(a)", true),
        (&A2B, "pdfa2:6.8-2", &name, "(a)", true),
        (&A2A, "pdfa2:6.2.11.7.3-1", &cover, "(x)", true),
    ];
    for (part, rule, input, real, wanted) in cases {
        for (value, given) in [("null", false), ("99 0 R", false), (real, true)] {
            let report = report(&input(value), part);
            let named = report.findings.iter().any(|f| f.rule == rule);
            assert_eq!(named, given != wanted, "{rule}: {value}");
        }
    }
}

/// Whether an object of `doc` refers to object `num`.
fn named(doc: &Document, num: u32) -> bool {
    fn within(value: &ifpdf_cos::Object, num: u32) -> bool {
        match value {
            ifpdf_cos::Object::Ref(id) => id.num == num,
            ifpdf_cos::Object::Array(items) => items.iter().any(|item| within(item, num)),
            ifpdf_cos::Object::Dict(dict) => dict.iter().any(|(_, item)| within(item, num)),
            _ => false,
        }
    }
    (1..doc.store().next_id().num).any(|at| {
        let held = doc.get(ifpdf_cos::ObjId { num: at, r#gen: 0 });
        held.ok().flatten().is_some_and(|held| match &held.body {
            ifpdf_cos::Body::Object(value) => within(value, num),
            ifpdf_cos::Body::Stream(stream) => {
                stream.dict.iter().any(|(_, item)| within(item, num))
            }
        })
    })
}

/// A forbidden key that refers to null (object 99 is not in the file) leaves every type of holder
/// at the policies `Keep` and `Fail`, and the file gets its claim.
#[test]
fn keys_that_refer_to_null_leave_every_holder() {
    use common::content::{catalogued, form, page, stream};
    let gone = |keys: &[&str]| {
        let keys = keys.iter().map(|key| format!("/{key} 99 0 R "));
        keys.collect::<String>()
    };
    let state = |keys: &str| {
        let resources = format!("/ExtGState << /G << {keys} >> >>");
        page(&resources, b"/G gs", Vec::new())
    };
    let catalog = |keys: &str| catalogued(keys, "", "/Resources << >>", b"n", Vec::new());
    let embedded = |keys: &str| {
        catalog(&format!(
            "/Names << /EmbeddedFiles << /Names [(a) << /Type /Filespec /F (a) {keys} >>] >> >>"
        ))
    };
    let widget = format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (t) /Rect [10 10 30 30] /F 4 {} \
         /AP << /N 6 0 R {} >> >>",
        gone(&["A", "AA"]),
        gone(&["D", "R"])
    );
    let config = |name: &str| format!("<< /Name ({name}) /Order [5 0 R] {} >>", gone(&["AS"]));
    let layers = format!(
        "/OCProperties << /OCGs [5 0 R] /D {} /Configs [{}] >>",
        config("d"),
        config("e")
    );
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 \
                 /ImageMask true";
    let cases = [
        ("state", &A2B, state(&gone(&["TR", "TR2", "HTP"]))),
        (
            "state behind references",
            &A2B,
            page(
                "/ExtGState 5 0 R",
                b"/G gs",
                vec![b"<< /G 6 0 R >>".to_vec(), b"<< /TR 99 0 R >>".to_vec()],
            ),
        ),
        (
            "form",
            &A2B,
            page(
                "/XObject << /F 5 0 R >>",
                b"/F Do",
                vec![form(
                    &format!(
                        "/Resources << >> {}",
                        gone(&["OPI", "PS", "Subtype2", "Ref"])
                    ),
                    b"n",
                )],
            ),
        ),
        (
            "image",
            &A2B,
            page(
                &format!("{CAL_GRAY} /XObject << /I 5 0 R >>"),
                b"/I Do",
                vec![stream(
                    &format!("{image} {}", gone(&["Alternates", "OPI"])),
                    b"\0",
                )],
            ),
        ),
        (
            "widget and its /AP",
            &A2B,
            catalogued(
                "/AcroForm << /Fields [5 0 R] >>",
                "",
                "/Resources << >> /Annots [5 0 R]",
                b"n",
                vec![widget.clone().into_bytes(), form("/Resources << >>", b"n")],
            ),
        ),
        (
            "page",
            &A2B,
            catalogued(
                "",
                "",
                &format!("/Resources << >> {}", gone(&["AA", "PresSteps"])),
                b"n",
                Vec::new(),
            ),
        ),
        (
            "catalog",
            &A2B,
            catalog(&gone(&["AA", "NeedsRendering", "Requirements"])),
        ),
        (
            "output intent",
            &A2B,
            catalog(&format!(
                "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX \
                 /OutputConditionIdentifier (CGATS TR 001) /RegistryName (http://www.color.org) \
                 {} >>]",
                gone(&["DestOutputProfileRef"])
            )),
        ),
        (
            "fields by reference and in their holder",
            &A2B,
            catalogued(
                "/AcroForm << /Fields [5 0 R] >>",
                "",
                "/Resources << >>",
                b"n",
                vec![
                    format!(
                        "<< /FT /Tx /T (t) /Kids [<< /T (k) /Parent 5 0 R {0} >>] {0} >>",
                        gone(&["AA"])
                    )
                    .into_bytes(),
                ],
            ),
        ),
        ("file specification", &A2B, embedded(&gone(&["EF"]))),
        (
            "names",
            &A2B,
            catalog(&format!(
                "/Names << {} >>",
                gone(&["AlternatePresentations"])
            )),
        ),
        (
            "interactive form",
            &A2B,
            catalog(&format!(
                "/AcroForm << /Fields [] {} >>",
                gone(&["NeedAppearances", "XFA"])
            )),
        ),
        (
            "layer configurations",
            &A2B,
            catalogued(
                &layers,
                "",
                "/Resources << >>",
                b"n",
                vec![b"<< /Type /OCG /Name (l) >>".to_vec()],
            ),
        ),
        (
            "state in part 1",
            &A1B,
            state(&gone(&["BM", "CA", "ca", "SMask"])),
        ),
        ("catalog in part 1", &A1B, catalog(&gone(&["OCProperties"]))),
        (
            "names in part 1",
            &A1B,
            catalog(&format!("/Names << {} >>", gone(&["EmbeddedFiles"]))),
        ),
        (
            "annotation in part 1",
            &A1B,
            catalogued(
                "",
                "",
                "/Resources << >> /Annots [5 0 R]",
                b"n",
                vec![
                    format!(
                        "<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 {} \
                         /AP << /N 6 0 R >> >>",
                        gone(&["C", "IC"])
                    )
                    .into_bytes(),
                    form("/Resources << >>", b"n"),
                ],
            ),
        ),
    ];
    for (name, part, input) in cases {
        for policy in [Policy::Keep, Policy::Fail] {
            let mut doc = open(&input);
            assert!(named(&doc, 99), "{name}");
            let converted = convert(&mut doc, part, policy)
                .unwrap_or_else(|error| panic!("{name}: {}", error.message));
            assert!(converted.claimable, "{name}: {:?}", converted.kept);
            assert!(!named(&doc, 99), "{name}");
            assert_eq!(changed_keys(&converted), ["null_keys"], "{name}");
        }
    }
}

/// A file that has its claim stays as it is, but for a key that refers to null: the check
/// passes over it, and the conversion must not leave it in.
#[test]
fn a_claimed_file_loses_a_key_that_refers_to_null() {
    let claimed = |page: &str, content: &[u8]| {
        let packet = common::packet(&common::claim_elements("2", "B"));
        let square = b"<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 \
                       /AP << /N 7 0 R /D 99 0 R >> >>";
        common::content::catalogued(
            "/Metadata 5 0 R",
            "",
            page,
            content,
            vec![
                common::metadata(&packet),
                square.to_vec(),
                common::content::form("/Resources << >>", b"n"),
            ],
        )
    };
    for (name, input, plain) in [
        ("claimed", claimed("/Resources << >>", b"n"), true),
        (
            "claimed_ap",
            claimed("/Resources << >> /Annots [6 0 R]", b"n"),
            false,
        ),
        (
            "claimed_tr",
            claimed(
                "/Resources << /ExtGState << /G << /TR 99 0 R >> >> >>",
                b"/G gs",
            ),
            false,
        ),
    ] {
        let mut doc = open(&input);
        let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
        assert_eq!(converted.before.verdict, Verdict::Conforms, "{name}");
        assert!(converted.claimable, "{name}: {:?}", converted.kept);
        assert_eq!(converted.unchanged, plain, "{name}");
        assert_eq!(changed(&doc).is_empty(), plain, "{name}");
        // The annotation of the plain file is on no page.
        let holder = if name == "claimed_ap" { 6 } else { 3 };
        let text = format!("{:?}", dict_at(&doc, holder));
        assert!(!text.contains("num: 99"), "{name}: {text}");
    }
}

/// References that loop leave before the check, at any key and in an array, their objects are not
/// written, and a lawful cycle through dictionaries stays.
#[test]
fn references_that_loop_are_taken_out() {
    let ring = || vec![b"6 0 R".to_vec(), b"5 0 R".to_vec(), b"5 0 R".to_vec()];
    let input = common::content::catalogued(
        "/Version 5 0 R /Foo 7 0 R /Bar [1 6 0 R (a)]",
        "",
        "/Resources << >>",
        b"n",
        ring(),
    );
    for policy in [Policy::Keep, Policy::Fail] {
        let mut doc = open(&input);
        let converted = convert(&mut doc, &A2B, policy).expect("converts");
        assert!(converted.claimable, "{:?}", converted.kept);
        assert_eq!(changed_keys(&converted), ["loops"]);
        let note = converted
            .warnings
            .iter()
            .find(|note| note.text.starts_with("references that loop"));
        let note = &note.expect("a note").text;
        for part in ["/Version", "/Foo", "/Bar[1]", "object 1 0"] {
            assert!(note.contains(part), "{part}: {note}");
        }
        let catalog = dict_at(&doc, 1);
        assert!(!catalog.contains_key(b"Version") && !catalog.contains_key(b"Foo"));
        match catalog.get(b"Bar") {
            Some(ifpdf_cos::Object::Array(items)) => {
                assert_eq!(
                    (items.len(), &items[1]),
                    (3, &ifpdf_cos::Object::Null),
                    "{items:?}"
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(dict_at(&doc, 3).contains_key(b"Parent"));
        let written = ifpdf_pdfa::write(&mut doc, &converted, &Limits::default()).expect("writes");
        let written = open(&written.saved.bytes);
        assert_eq!(written.page_count(), 1);
        for num in 1..written.store().next_id().num {
            let held = written.get(ifpdf_cos::ObjId { num, r#gen: 0 });
            let link = held.ok().flatten().is_some_and(|held| {
                matches!(
                    &held.body,
                    ifpdf_cos::Body::Object(ifpdf_cos::Object::Ref(_))
                )
            });
            assert!(!link, "object {num}");
        }
    }
    // A ring where the census of the content meets it: nothing is refused or kept.
    let state = common::content::page(
        "/ExtGState << /G << /TR2 5 0 R >> >>",
        b"/G gs",
        vec![b"5 0 R".to_vec()],
    );
    let converted = convert(&mut open(&state), &A2B, Policy::Remove).expect("converts");
    assert!(
        converted.claimable && converted.kept.is_empty(),
        "{:?}",
        converted.kept
    );
}

/// The embedding mends the encoding of a TrueType font, so its finding refuses the file only where
/// nothing embeds the font.
#[test]
fn an_encoding_the_embedding_mends_does_not_refuse() {
    let input = |program: bool| {
        let file = if program { "/FontFile2 6 0 R" } else { "" };
        let name = if program { "PdfeTestSans" } else { "Arial" };
        let font = format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /{name} /FirstChar 65 /LastChar 65 \
             /Widths [667] /FontDescriptor << /Type /FontDescriptor /FontName /{name} /Flags 32 \
             /ItalicAngle 0 /Ascent 905 /Descent -212 /FontBBox [-665 -325 2000 1006] \
             /CapHeight 716 /StemV 80 {file} >> >>"
        );
        let sans = common::fonts::SANS;
        common::content::page(
            &format!("{CAL_GRAY} /Font << /H 5 0 R >>"),
            b"BT /H 9 Tf (A) Tj ET",
            vec![
                font.into_bytes(),
                common::content::stream(&format!("/Length1 {}", sans.len()), sans),
            ],
        )
    };
    for (part, rule) in [(&A1B, "pdfa1:6.3.7-1"), (&A2B, "pdfa2:6.2.11.6-2")] {
        let run = |program: bool, embeds: bool| {
            let mut target = embedding(part, Policy::Remove);
            target.fonts = target.fonts.filter(|_| embeds);
            ifpdf_pdfa::convert(&mut open(&input(program)), &target, &Limits::default())
        };
        let converted = run(false, true).unwrap_or_else(|error| panic!("{}", error.message));
        assert!(converted.before.findings.iter().any(|f| f.rule == rule));
        assert!(
            converted.claimable,
            "{}: {:?}",
            part.name, converted.after.findings
        );
        assert_eq!(embedded(&converted), 1);
        for (program, embeds) in [(false, false), (true, true)] {
            let error = run(program, embeds).expect_err("refuses");
            assert!(error.message.contains(rule), "{program}: {}", error.message);
        }
    }
}

/// `/TR` and `/TR2` that change nothing are a fix, unless a state of the document has a function in
/// effect: `/Identity` may switch that off.
#[test]
fn a_transfer_function_that_changes_nothing_is_a_fix() {
    const INVERT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    for (first, second, claim, left) in [
        ("/TR /Identity", "", true, &[][..]),
        ("/TR2 /Identity", "", true, &[]),
        (
            &format!("/TR {INVERT} /TR2 /Default"),
            "",
            true,
            &["TR2"][..],
        ),
        (
            "/TR /Identity",
            // The /TR2 has no value: the function is in effect.
            &format!("/TR {INVERT} /TR2 99 0 R"),
            false,
            &["TR"][..],
        ),
        (
            &format!("/TR /Identity /TR2 {INVERT}"),
            "",
            false,
            &["TR", "TR2"],
        ),
        (&format!("/TR {INVERT} /TR2 99 0 R"), "", false, &["TR"]),
        // The function of a soft mask is none of a graphics state.
        (
            "/TR /Identity",
            &format!("/SMask << /S /Luminosity /G 5 0 R /TR {INVERT} >>"),
            true,
            &[],
        ),
    ] {
        let input = common::content::page(
            &format!("/ExtGState << /G << {first} >> /H << {second} >> >>"),
            b"/G gs",
            vec![common::content::form(
                "/Resources << >> /Group << /S /Transparency /CS [/CalGray << /WhitePoint [0.95 1 1.09] >>] >>",
                b"n",
            )],
        );
        let mut doc = open(&input);
        let converted = convert(&mut doc, &A2B, Policy::Keep).expect("converts");
        assert_eq!(converted.claimable, claim, "{first}: {:?}", converted.kept);
        let state = below(&doc, 3, &["Resources", "ExtGState", "G"]);
        let keys: Vec<_> = state
            .iter()
            .map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
            .collect();
        assert_eq!(keys, left, "{first}");
        let told = converted.warnings.iter();
        let told = told.filter(|note| {
            note.text
                .starts_with("without effect, taken out of object 3 0: /")
        });
        assert_eq!(told.count(), usize::from(claim), "{first}");
    }
}

/// A `/UF` that refers to null is a missing one: part 3 finds it and writes the name of `/F`.
/// Catches the key taken for a name, which the validator does not accept.
#[test]
fn a_unicode_name_that_refers_to_null_is_written() {
    let input = common::content::catalogued(
        "/Names << /EmbeddedFiles << /Names [(a.txt) 5 0 R] >> >>",
        "",
        "/Resources << >>",
        b"n",
        vec![
            b"<< /Type /Filespec /F (a.txt) /UF 99 0 R /EF << /F 6 0 R >> >>".to_vec(),
            common::content::stream("/Type /EmbeddedFile", b"hello"),
        ],
    );
    let mut doc = open(&input);
    let converted = convert(&mut doc, &A3B, Policy::Fail).expect("converts");
    let found = |report: &ifpdf_conform::Report| {
        let mut findings = report.findings.iter();
        findings.any(|finding| finding.rule == "pdfa3:6.8-2")
    };
    assert!(found(&converted.before) && !found(&converted.after));
    let spec = dict_at(&doc, 5);
    assert_eq!(spec.get(b"UF"), spec.get(b"F"));
    assert!(converted.claimable, "{:?}", converted.kept);
}

/// An array is a violation in part 1, whether it names an allowed mode or none (T51), and the state
/// gets the mode a reader takes of it (ISO 32000-1, 11.6.3). Catches the finding without its fix.
///
#[test]
fn a_blend_array_becomes_its_mode_in_part_one() {
    for (value, more) in [
        ("[]", Vec::new()),
        ("5 0 R", vec![b"[]".to_vec()]),
        ("[/Normal]", Vec::new()),
    ] {
        let state = format!("/ExtGState << /G << /BM {value} >> >>");
        let input = common::content::page(&state, b"/G gs", more);
        for policy in [Policy::Keep, Policy::Fail] {
            let mut doc = open(&input);
            let converted = convert(&mut doc, &A1B, policy).expect("converts");
            let mut found = converted.before.findings.iter();
            assert!(found.any(|f| f.rule == "pdfa1:6.4-4"), "{value}");
            assert!(converted.claimable, "{value}: {:?}", converted.kept);
            let state = below(&doc, 3, &["Resources", "ExtGState", "G"]);
            let mode = state.get(b"BM").and_then(ifpdf_cos::Object::as_name);
            assert_eq!(mode, Some(&b"Normal"[..]), "{value}");
        }
    }
}

/// What the write of `input` for part 2 gives under `policy`: the file and whether it has the claim, or
/// the text of the refusal.
fn written(input: &[u8], policy: Policy) -> Result<(Vec<u8>, bool, Vec<String>), String> {
    let mut doc = open(input);
    let converted = convert(&mut doc, &A2B, policy).map_err(|error| {
        assert_eq!(error.code, ifpdf_pdfa::CANNOT_CONFORM);
        error.message
    })?;
    let limits = Limits::default();
    let written = ifpdf_pdfa::write(&mut doc, &converted, &limits).expect("writes");
    let notes = converted.warnings.iter();
    let kept = notes.filter(|note| note.code == ifpdf_pdfa::KEPT);
    let kept = kept.map(|note| note.text.clone()).collect();
    Ok((written.saved.bytes.to_vec(), converted.claimable, kept))
}

/// A hexadecimal string with an odd digit in the data of a content stream (6.1.6-1): no step
/// rewrites it. It leaves with the appearance of a pop-up and with a removed annotation; where it
/// stays there is no claim, and the note names the rule. Catches the claim whose write is refused.
#[test]
fn a_string_of_content_data_is_no_byte_fix() {
    const ODD: &[u8] = b"/Span << /X <48455> >> BDC EMC";
    let input = |content: &[u8], subtype: &str| {
        common::content::file(
            "",
            "/Resources << >> /Annots [5 0 R]",
            content,
            vec![
                format!("<< /Type /Annot /Rect [1 1 9 9] {subtype} /AP << /N 6 0 R >> >>")
                    .into_bytes(),
                common::content::form(
                    "/Resources << >>",
                    if content == ODD { &b"n"[..] } else { ODD },
                ),
            ],
        )
    };
    let popup = written(&input(b"n", "/Subtype /Popup"), Policy::Fail).expect("a pop-up");
    assert!(popup.1);
    let silent = input(b"n", "/Subtype /Square /F 0");
    assert!(written(&silent, Policy::Remove).expect("not printed").1);

    let content = input(ODD, "/Subtype /Square /F 4");
    let (_, claim, kept) = written(&content, Policy::Keep).expect("kept");
    assert!(!claim);
    assert!(
        matches!(kept.as_slice(), [note] if note.contains("pdfa2:6.1.6-1")),
        "{kept:?}"
    );
    let refusal = written(&content, Policy::Fail).expect_err("refused");
    assert!(refusal.contains("pdfa2:6.1.6-1"), "{refusal}");
}

/// A header with a digit above 7 (ISO 19005-2, 6.1.2) is written as 1.7, after the plan: a refusal
/// of the plan leaves the document as it was. A step names the edit, also where the version is that
/// of the catalog. Catches the version kept, one edited early, and one edited without a word.
#[test]
fn a_late_minor_version_becomes_the_last() {
    let input = |catalog: &str| {
        let file = common::content::catalogued(catalog, "", "/Resources << >>", b"n", Vec::new());
        // One digit more in the header and one byte less in its comment: the offsets stay.
        let rest = file
            .strip_prefix(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n")
            .expect("the header of the builder");
        [&b"%PDF-1.70\n\xE2\xE3\xCF\xD3\n"[..], rest].concat()
    };
    let (bytes, claim, _) = written(&input(""), Policy::Fail).expect("converts");
    assert!(claim && bytes.starts_with(b"%PDF-1.7\n"));

    let late =
        common::content::catalogued("/Version /1.9", "", "/Resources << >>", b"n", Vec::new());
    let mut doc = open(&late);
    let converted = convert(&mut doc, &A2B, Policy::Fail).expect("converts");
    assert_eq!(changed_keys(&converted), ["version"]);
    assert_eq!(doc.version().minor, 7);

    let mut doc = open(&input("/AA << /WC << /S /JavaScript /JS (a) >> >>"));
    let before = doc.version();
    convert(&mut doc, &A2B, Policy::Fail).expect_err("refused");
    assert_eq!((before.minor, doc.version()), (70, before));
}

/// The claim is written under the prefix `pdfaid` (ISO 19005-2, 6.6.4). The claim of the file under
/// another prefix and an unused binding of `pdfaid` do not stand in the way; a described property
/// that needs the prefix does. Catches the claim under a foreign prefix.
#[test]
fn the_claim_takes_its_prefix() {
    const OTHER: &str = "http://example.org/other/";
    let input = |description: &str| {
        let metadata = common::metadata(&common::packet(description));
        let entries = "/Metadata 5 0 R";
        common::content::catalogued(entries, "", "/Resources << >>", b"n", vec![metadata])
    };
    let same = common::claim_elements("2", "B").replace("pdfaid", "pdfa");
    let unused = format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"{OTHER}\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:format>application/pdf</dc:format>\
         </rdf:Description>"
    );
    for (name, description) in [("same", same), ("unused", unused)] {
        let (bytes, claim, _) = written(&input(&description), Policy::Fail).expect(name);
        assert!(claim, "{name}");
        let packet = packet_of(&bytes).expect("a packet");
        let mut properties = packet.properties().iter();
        let part = properties.find(|property| property.uri == ifpdf_pdfa::PDFAID);
        assert_eq!(
            part.map(|part| part.prefix.as_str()),
            Some("pdfaid"),
            "{name}"
        );
    }

    let schema = described_schema(OTHER, "pdfaid", "thing", "external", "");
    let taken = format!(
        "<rdf:Description rdf:about=\"\" \
         xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
         xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" \
         xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\" xmlns:pdfaid=\"{OTHER}\">\
         <pdfaExtension:schemas><rdf:Bag>{schema}</rdf:Bag></pdfaExtension:schemas>\
         <pdfaid:thing>1</pdfaid:thing></rdf:Description>"
    );
    let (_, claim, kept) = written(&input(&taken), Policy::Keep).expect("kept");
    assert!(
        !claim && kept.iter().any(|note| note.contains("pdfa2:6.6.4-4")),
        "{kept:?}"
    );
    let refusal = written(&input(&taken), Policy::Fail).expect_err("refused");
    assert!(refusal.contains("pdfa2:6.6.4-4"), "{refusal}");
}
