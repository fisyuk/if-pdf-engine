//! Facts for PDF/X over `info` — kinds of `/Info` values (A1), output intents and the ICC profile
//! (A2), boxes as in the file (A3), XMP (A6).
mod common;

use common::*;
use ifpdf_cos::testing::{zlib, zlib_unfinished};
use ifpdf_info::{ProfileData, Report, output_intents};
use ifpdf_model::ErrorKind;
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Profile as a Flate stream.
fn flate(profile: &[u8]) -> Vec<u8> {
    stream("/N 4 /Filter /FlateDecode", &zlib(profile))
}

/// Output intent dictionary with the profile object `profile` and the keys `extra`.
fn intent(profile: u32, extra: &str) -> Vec<u8> {
    format!(
        "<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Custom) /DestOutputProfile {profile} 0 R{extra}>>"
    )
    .into_bytes()
}

/// A document with output intents — objects from 200 in order — and other objects.
fn intents_doc(intents: Vec<Vec<u8>>, objects: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let refs: Vec<String> = (0..intents.len())
        .map(|index| format!("{} 0 R", 200 + index))
        .collect();
    let mut doc = Doc::one(b"0 g 0 0 10 10 re f", "<<>>")
        .catalog(&format!(" /OutputIntents [{}]", refs.join(" ")));
    for (index, body) in intents.into_iter().enumerate() {
        doc = doc.obj(200 + index as u32, &body);
    }
    for (number, body) in objects {
        doc = doc.obj(number, &body);
    }
    doc.bytes()
}

/// Report of one intent with the profile object 300.
fn one(profile: Vec<u8>) -> Report {
    report(&intents_doc(vec![intent(300, "")], vec![(300, profile)]))
}

fn profile(report: &Report, index: usize) -> Option<&ProfileData> {
    report.data.output_intents[index].profile.as_ref()
}

/// Notes on output intents: `(code, text)`.
fn intent_notes(report: &Report) -> Vec<(String, String)> {
    report
        .notes
        .iter()
        .filter(|note| note.text.starts_with("output intent"))
        .map(|note| (note.code.to_string(), note.text.clone()))
        .collect()
}

fn v4_profile() -> Vec<u8> {
    Icc::v4().bytes(&[
        (b"cprt", b"text\0\0\0\0(c)\0".to_vec()),
        (b"desc", mluc_tag(&[(b"en", b"US", "Профиль v4")])),
    ])
}

fn v2_profile() -> Vec<u8> {
    Icc::v2().bytes(&[(b"desc", desc_tag(b"Monitor v2"))])
}

// --- A2 (R4) ---

#[test]
fn profile_v2_and_v4() {
    let (v4, v2) = (v4_profile(), v2_profile());
    let report = report(&intents_doc(
        vec![intent(300, ""), intent(301, "")],
        vec![(300, flate(&v4)), (301, flate(&v2))],
    ));
    let four = profile(&report, 0).expect("profile v4");
    assert_eq!(four.bytes, v4.len() as u64);
    assert_eq!(four.sha256, sha256(&v4), "SHA-256 of the unpacked bytes");
    assert_eq!(four.version.as_deref(), Some("4.4.0"));
    assert_eq!(four.class.as_deref(), Some("prtr"));
    assert_eq!(four.space.as_deref(), Some("CMYK"));
    assert_eq!(four.pcs.as_deref(), Some("Lab"));
    assert_eq!(four.id.as_deref(), Some(hex(&v4[84..100]).as_str()));
    assert_eq!(four.description.as_deref(), Some("Профиль v4"));
    let two = profile(&report, 1).expect("profile v2");
    assert_eq!(two.sha256, sha256(&v2));
    assert_eq!(two.version.as_deref(), Some("2.1.0"));
    assert_eq!(
        (
            two.class.as_deref(),
            two.space.as_deref(),
            two.pcs.as_deref()
        ),
        (Some("mntr"), Some("RGB"), Some("XYZ"))
    );
    assert_eq!(two.id, None, "bytes 84–99 — zeros");
    assert_eq!(two.description.as_deref(), Some("Monitor v2"));
    assert_eq!(intent_notes(&report), []);
}

#[test]
fn short_profile_keeps_length_and_hash() {
    let bytes = v4_profile()[..100].to_vec();
    let report = one(flate(&bytes));
    let found = profile(&report, 0).expect("profile");
    assert_eq!(
        (found.bytes, found.sha256.as_str()),
        (100, sha256(&bytes).as_str())
    );
    assert_eq!(
        (
            &found.version,
            &found.class,
            &found.space,
            &found.pcs,
            &found.id,
            &found.description
        ),
        (&None, &None, &None, &None, &None, &None)
    );
    let notes = intent_notes(&report);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].0, "info.value");
}

#[test]
fn header_size_and_acsp_notes_keep_fields() {
    let good = v4_profile();
    let whole = one(flate(&good));
    let expected = profile(&whole, 0).expect("profile").clone();
    let mut size = good.clone();
    size[0..4].copy_from_slice(&1u32.to_be_bytes());
    let mut acsp = good.clone();
    acsp[36..40].copy_from_slice(b"xxxx");
    for bytes in [size, acsp] {
        let report = one(flate(&bytes));
        let found = profile(&report, 0).expect("profile");
        assert_eq!(found.sha256, sha256(&bytes));
        assert_eq!(
            (
                &found.version,
                &found.class,
                &found.space,
                &found.pcs,
                &found.id
            ),
            (
                &expected.version,
                &expected.class,
                &expected.space,
                &expected.pcs,
                &expected.id
            )
        );
        assert_eq!(found.description, expected.description);
        let notes = intent_notes(&report);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(notes[0].0, "info.value");
    }
}

#[test]
fn unprintable_signatures_are_hex() {
    let mut icc = Icc::v4();
    icc.class = [0, 1, 2, 3];
    icc.space = *b"    ";
    let report = one(flate(&icc.bytes(&[])));
    let found = profile(&report, 0).expect("profile");
    assert_eq!(found.class.as_deref(), Some("0x00010203"));
    assert_eq!(found.space.as_deref(), Some("0x20202020"));
    assert_eq!(found.description, None, "no desc tag — no note");
    assert_eq!(intent_notes(&report), []);
}

/// Profile `bytes` with the fields of the entry of the tag `index` (offset, length).
fn patch_entry(mut bytes: Vec<u8>, index: usize, offset: u32, length: u32) -> Vec<u8> {
    let at = 132 + 12 * index;
    bytes[at + 4..at + 8].copy_from_slice(&offset.to_be_bytes());
    bytes[at + 8..at + 12].copy_from_slice(&length.to_be_bytes());
    bytes
}

#[test]
fn broken_description_is_null_with_note() {
    let base = v2_profile();
    let offset = u32::from_be_bytes(base[136..140].try_into().expect("4"));
    let mut mluc_odd = Icc::v4().bytes(&[(b"desc", mluc_tag(&[(b"en", b"US", "ab")]))]);
    // The string length of the first `mluc` entry (bytes 20–23 of the tag) is odd.
    let tag = 128 + 4 + 12;
    mluc_odd[tag + 20..tag + 24].copy_from_slice(&3u32.to_be_bytes());
    let cases = [
        patch_entry(base.clone(), 0, offset, base.len() as u32),
        patch_entry(base.clone(), 0, 0xFFFF_FFF0, 0x100),
        Icc::v4().bytes(&[(b"desc", mluc_tag(&[]))]),
        mluc_odd,
        Icc::v4().bytes(&[(b"desc", b"XYZ \0\0\0\0".to_vec())]),
    ];
    for bytes in cases {
        let report = one(flate(&bytes));
        let found = profile(&report, 0).expect("profile");
        assert_eq!(found.description, None);
        assert!(found.version.is_some(), "the header is read");
        let notes = intent_notes(&report);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(notes[0].0, "info.value");
    }
}

#[test]
fn first_desc_tag_wins() {
    let bytes = Icc::v2().bytes(&[
        (b"desc", desc_tag(b"first")),
        (b"desc", desc_tag(b"second")),
    ]);
    let report = one(flate(&bytes));
    assert_eq!(
        profile(&report, 0).and_then(|p| p.description.as_deref()),
        Some("first")
    );
}

#[test]
fn long_description_is_cut() {
    let cases = [
        (desc_tag(&[b'a'; 2000]), "a"),
        (mluc_tag(&[(b"en", b"US", &"ж".repeat(2000))]), "ж"),
    ];
    for (tag, letter) in cases {
        let report = one(flate(&Icc::v4().bytes(&[(b"desc", tag)])));
        let found = profile(&report, 0).and_then(|p| p.description.clone());
        assert_eq!(found, Some(letter.repeat(1024)));
        let notes = intent_notes(&report);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(notes[0].0, "info.value");
    }
}

/// An `/OutputIntents` the core refuses is read as absent by `info`, with a note carrying the
/// refusal code; `output_intents`, which the output-intent edit relies on, still refuses.
#[test]
fn refused_intents_read_as_absent() {
    let bytes = intents_doc(
        vec![b"<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (Custom) /DestOutputProfile <</N 4>>>>".to_vec()],
        vec![],
    );
    let report = report(&bytes);
    assert!(report.data.output_intents.is_empty());
    assert!(report.data.unread.is_empty(), "{:?}", report.data.unread);
    let document: Vec<_> = report.notes.iter().filter(|n| n.page.is_none()).collect();
    assert_eq!(document.len(), 1, "{:?}", report.notes);
    assert_eq!(document[0].code, "pdf.malformed");
    let refused = "/OutputIntents is refused (/DestOutputProfile output intent has the wrong type: dictionary)";
    assert!(
        document[0].text.starts_with(refused),
        "{}",
        document[0].text
    );
    let error = output_intents(&open(&bytes)).expect_err("the core's refusal");
    assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
}

/// The pages' own output intents. The catalog has 15 profiles. Page 1 has its own intent; page 2
/// none, though its `/Pages` node has the key; an item of page 3 is not a dictionary; page 4
/// names two more profiles, one past the 16 of a call; pages 5 and 6 share one indirect array
/// with a null item, which the default reading refuses and the gs reading skips.
#[test]
fn own_output_intents_of_pages() {
    let refs = |numbers: std::ops::Range<u32>| -> String {
        numbers.map(|number| format!("{number} 0 R ")).collect()
    };
    let page = |own: &str| {
        let extra = format!(" /MediaBox [0 0 200 200]{own}");
        Page::new(b"", "<<>>").extra(&extra)
    };
    let own = |name: &str| {
        format!("<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier ({name})>>")
    };
    let mut doc = Doc::new(vec![
        page(&format!(" /OutputIntents [{}]", own("Own"))),
        page(""),
        page(" /OutputIntents [7]"),
        page(" /OutputIntents [215 0 R 216 0 R]"),
        page(" /OutputIntents 400 0 R"),
        page(" /OutputIntents 400 0 R"),
    ])
    .catalog(&format!(" /OutputIntents [{}]", refs(200..215)))
    .pages_extra(&format!(" /OutputIntents [{}]", own("Node")))
    .obj(400, format!("[null {}]", own("Shared")).as_bytes());
    for index in 0..17 {
        doc = doc
            .obj(200 + index, &intent(300 + index, ""))
            .obj(300 + index, &flate(&v4_profile()));
    }
    let bytes = doc.bytes();
    let gs = ifpdf_model::Document::open_gs_reading(
        ifpdf_model::Bytes::from(bytes.clone()),
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .expect("the file opens");
    let found = [(vec![[1, 1]], "Own"), (vec![[4, 4]], "Custom")];
    let shared = [&found[..], &[(vec![[5, 6]], "Shared")]].concat();
    for (model, expected, code) in [
        (open(&bytes), found.to_vec(), "pdf.malformed"),
        (gs, shared, "pdf.gs_repair"),
    ] {
        let report = ifpdf_info::info(&model, &ifpdf_info::Limits::default()).expect("info");
        let data = &report.data;
        assert!(data.unread.is_empty(), "{:?}", data.pages);
        assert_eq!(data.output_intents.len(), 15);
        let entries: Vec<_> = data
            .page_output_intents
            .iter()
            .map(|entry| {
                let first = entry.output_intents[0].condition_identifier.as_deref();
                (entry.pages.clone(), first.unwrap_or_default())
            })
            .collect();
        assert_eq!(entries, expected, "{code}");
        let profiles: Vec<bool> = data.page_output_intents[1]
            .output_intents
            .iter()
            .map(|intent| intent.profile.is_some())
            .collect();
        assert_eq!(profiles, [true, false], "16 profiles in the call");
        let noted: Vec<_> = report
            .notes
            .iter()
            .filter(|note| note.text.contains("/OutputIntents"))
            .map(|note| (note.page, note.code.as_ref()))
            .collect();
        assert_eq!(noted, [(Some(3), code), (Some(5), code)]);
        let limits = codes(&report).iter().filter(|c| *c == "info.limit").count();
        assert_eq!(limits, 1, "{:?}", report.notes);
    }
}

#[test]
fn absent_profile_and_profile_ref() {
    let report = report(&intents_doc(
        vec![
            b"<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39)>>".to_vec(),
            b"<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) /DestOutputProfileRef <</URLs [(http://x)]>>>>".to_vec(),
            b"<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) /DestOutputProfileRef null>>".to_vec(),
        ],
        vec![],
    ));
    let intents = &report.data.output_intents;
    assert_eq!(intents[0].profile, None);
    assert!(!intents[0].profile_ref);
    assert_eq!(intents[1].profile, None);
    assert!(intents[1].profile_ref);
    assert!(!intents[2].profile_ref, "null — as no key (§7.3.7)");
    assert_eq!(intent_notes(&report), []);
}

#[test]
fn image_filter_profile_is_null() {
    let report = one(stream("/N 4 /Filter /DCTDecode", &v4_profile()));
    assert_eq!(profile(&report, 0), None);
    let notes = intent_notes(&report);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].0, "info.value");
}

#[test]
fn truncated_flate_warns_and_reads() {
    let bytes = v4_profile();
    let report = one(stream(
        "/N 4 /Filter /FlateDecode",
        &zlib_unfinished(&bytes),
    ));
    let found = profile(&report, 0).expect("profile by the unpacked");
    assert_eq!(found.sha256, sha256(&bytes));
    let notes = intent_notes(&report);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].0.starts_with("pdf."), "core code: {notes:?}");
    assert!(notes[0].1.starts_with("output intent 1: profile: "));
}

#[test]
fn one_object_is_decoded_once() {
    let broken = stream("/N 4 /Filter /FlateDecode", b"\x78\x9c\xff\xff\xff\xff");
    let report = report(&intents_doc(
        vec![intent(300, ""), intent(300, "")],
        vec![(300, broken)],
    ));
    assert_eq!((profile(&report, 0), profile(&report, 1)), (None, None));
    let notes = intent_notes(&report);
    assert_eq!(notes.len(), 1, "one unpacking: {notes:?}");
    assert!(notes[0].0.starts_with("pdf."));
    let whole = report_both(flate(&v4_profile()));
    assert!(profile(&whole, 0).is_some());
    assert_eq!(profile(&whole, 0), profile(&whole, 1));
}

fn report_both(profile: Vec<u8>) -> Report {
    report(&intents_doc(
        vec![intent(300, ""), intent(300, "")],
        vec![(300, profile)],
    ))
}

#[test]
fn profiles_over_limit_get_one_note() {
    for count in [17usize, 20] {
        let intents = (0..count)
            .map(|index| intent(300 + index as u32, ""))
            .collect();
        let objects = (0..count)
            .map(|index| {
                let mut icc = Icc::v2();
                icc.id[0] = index as u8 + 1;
                (300 + index as u32, flate(&icc.bytes(&[])))
            })
            .collect();
        let report = report(&intents_doc(intents, objects));
        let read: Vec<bool> = report
            .data
            .output_intents
            .iter()
            .map(|intent| intent.profile.is_some())
            .collect();
        let mut expected = vec![true; 16];
        expected.resize(count, false);
        assert_eq!(read, expected, "{count}");
        let limits: Vec<_> = report
            .notes
            .iter()
            .filter(|note| note.code == "info.limit")
            .collect();
        assert_eq!(limits.len(), 1, "{count}: {limits:?}");
        assert!(
            limits[0]
                .text
                .contains(&format!("{} intents have", count - 16))
        );
    }
}

#[test]
fn registry_name_and_info_are_strings() {
    let report = report(&intents_doc(
        vec![
            intent(300, " /RegistryName (http://www.color.org) /Info (Coated)"),
            intent(300, " /Info /Coated"),
        ],
        vec![(300, flate(&v2_profile()))],
    ));
    let intents = &report.data.output_intents;
    assert_eq!(
        intents[0].registry_name.as_deref(),
        Some("http://www.color.org")
    );
    assert_eq!(intents[0].info.as_deref(), Some("Coated"));
    assert_eq!(
        (&intents[1].registry_name, &intents[1].info),
        (&None, &None)
    );
    let notes = intent_notes(&report);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].0, "info.value");
}

// --- A3 (R5) ---

#[test]
fn declared_boxes_as_in_file() {
    let doc = Doc::new(vec![
        Page::new(b"0 g 0 0 10 10 re f", "<<>>")
            .extra(" /MediaBox [0 0 100 100] /TrimBox [110 -5 -5 90]"),
        Page::new(b"0 g 0 0 10 10 re f", "<<>>")
            .extra(" /MediaBox [0 0 100 100] /TrimBox [-5 -5 120 90]"),
        Page::new(b"0 g 0 0 10 10 re f", "<<>>").extra(" /MediaBox [0 0 100 100]"),
    ])
    .pages_extra(" /CropBox [-10 -10 50 50]");
    let data = data(&doc.bytes());
    assert_eq!(
        data.pages.len(),
        3,
        "equal boxes, different declared_boxes — different entries"
    );
    let first = &data.pages[0];
    let own = first.declared_boxes.as_ref().expect("boxes read");
    assert_eq!(own.trim, Some([-5.0, -5.0, 110.0, 90.0]));
    assert_eq!(
        own.crop,
        Some([-10.0, -10.0, 50.0, 50.0]),
        "CropBox of the parent"
    );
    assert_eq!((own.bleed, own.art), (None, None));
    let boxes = first.boxes.as_ref().expect("boxes");
    assert_eq!(boxes.trim, [0.0, 0.0, 100.0, 90.0], "boxes clamped");
    assert_eq!(boxes.crop, [0.0, 0.0, 50.0, 50.0]);
    assert_eq!(first.boxes, data.pages[1].boxes);
    assert_eq!(first.declared, data.pages[1].declared);
    assert_eq!(
        data.pages[1]
            .declared_boxes
            .as_ref()
            .and_then(|own| own.trim),
        Some([-5.0, -5.0, 120.0, 90.0])
    );
    let media_only = Doc::one(b"0 g 0 0 10 10 re f", "<<>>");
    let own = data_of(&media_only).pages[0]
        .declared_boxes
        .clone()
        .expect("boxes read");
    assert_eq!(
        (own.crop, own.bleed, own.trim, own.art),
        (None, None, None, None)
    );
}

fn data_of(doc: &Doc) -> ifpdf_info::Data {
    data(&doc.bytes())
}

// --- A1 (R2) ---

/// Report with the trailer `/Info` 150 — the dictionary `info`.
fn with_info(info: &str) -> Report {
    report(
        &Doc::one(b"0 g 0 0 10 10 re f", "<<>>")
            .obj(150, info.as_bytes())
            .trailer("/Info 150 0 R")
            .bytes(),
    )
}

fn info_notes(report: &Report) -> Vec<(String, String)> {
    report
        .notes
        .iter()
        .filter(|note| note.text.starts_with("/Info"))
        .map(|note| (note.code.to_string(), note.text.clone()))
        .collect()
}

#[test]
fn info_value_kinds() {
    use ifpdf_info::ValueKind::{Boolean, Name, Other, String};
    // (the `/Trapped` value, kind, whether it is in `document_info`, `info.value` notes).
    let cases = [
        ("/False", Some(Name), true, 0),
        ("(False)", Some(String), true, 0),
        ("<FEFF0046>", Some(String), true, 0),
        ("true", Some(Boolean), false, 1),
        ("12", Some(Other), false, 1),
        ("[/False]", Some(Other), false, 1),
        ("null", None, false, 1),
        ("99 0 R", None, false, 1),
    ];
    for (value, kind, listed, notes) in cases {
        let report = with_info(&format!("<</Trapped {value} /Producer (P)>>"));
        let data = &report.data;
        assert_eq!(
            data.document_info_kinds.get("Trapped"),
            kind.as_ref(),
            "{value}"
        );
        assert_eq!(
            data.document_info.contains_key("Trapped"),
            listed,
            "{value}"
        );
        assert_eq!(data.document_info_kinds.get("Producer"), Some(&String));
        let found = info_notes(&report);
        assert_eq!(found.len(), notes, "{value}: {found:?}");
        assert!(found.iter().all(|(code, _)| code == "info.value"));
    }
}

#[test]
fn info_kinds_cover_all_read_keys() {
    let report = with_info(
        "<</GTS_PDFXVersion (PDF/X-1:2001) /GTS_PDFXConformance (PDF/X-1a:2001) /My#20Key /V /Count 3>>",
    );
    let data = &report.data;
    let kinds: Vec<_> = data.document_info_kinds.keys().cloned().collect();
    assert_eq!(kinds.len(), 4, "{kinds:?}");
    for key in data.document_info.keys() {
        assert!(data.document_info_kinds.contains_key(key), "{key}");
    }
    assert_eq!(
        data.document_info_kinds.get("GTS_PDFXVersion"),
        Some(&ifpdf_info::ValueKind::String)
    );
    assert_eq!(
        data.document_info_kinds.get("GTS_PDFXConformance"),
        Some(&ifpdf_info::ValueKind::String)
    );
    assert_eq!(
        data.document_info_kinds.get("Count"),
        Some(&ifpdf_info::ValueKind::Other)
    );
    let without = data_of(&Doc::one(b"0 g 0 0 10 10 re f", "<<>>"));
    assert!(without.document_info_kinds.is_empty());
}

// --- A6 (R3) ---

/// Pre-check limits of R3 (constants of `xmp.rs`).
const XMP_EQ: usize = 65_536;
const XMP_XMLNS: usize = 256;
const XMP_ATTRS: usize = 256;
const XMP_NS_LEN: usize = 1024;

const PDFXID: &str = r#"xmlns:pdfxid="http://www.npes.org/pdfx/ns/id/""#;
const PDF: &str = r#"xmlns:pdf="http://ns.adobe.com/pdf/1.3/""#;

/// XMP packet: the wrapper `x:xmpmeta`, `rdf:RDF` with the body `body`; `before` — before
/// `rdf:RDF`.
fn packet_with(before: &str, body: &str) -> String {
    format!(
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/">{before}<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">{body}</rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#
    )
}

fn packet(body: &str) -> String {
    packet_with("", body)
}

/// `rdf:Description` with the declarations `pdfxid`, `pdf` and the child elements `inner`.
fn description(inner: &str) -> String {
    format!(r#"<rdf:Description rdf:about="" {PDFXID} {PDF}>{inner}</rdf:Description>"#)
}

fn version(value: &str) -> String {
    description(&format!(
        "<pdfxid:GTS_PDFXVersion>{value}</pdfxid:GTS_PDFXVersion>"
    ))
}

/// Report with the catalog `/Metadata` — the object 160 `body`.
fn with_metadata(body: Vec<u8>) -> Report {
    report(
        &Doc::one(b"0 g 0 0 10 10 re f", "<<>>")
            .obj(160, &body)
            .catalog(" /Metadata 160 0 R")
            .bytes(),
    )
}

fn xmp_report(bytes: &[u8]) -> Report {
    with_metadata(stream("/Type /Metadata /Subtype /XML", bytes))
}

fn xmp_notes(report: &Report) -> Vec<(String, String)> {
    report
        .notes
        .iter()
        .filter(|note| note.text.starts_with("XMP") || note.text.starts_with("catalog /Metadata"))
        .map(|note| (note.code.to_string(), note.text.clone()))
        .collect()
}

/// `(read, gts_pdfx_version, trapped)`.
type Metadata = (bool, Option<String>, Option<String>);

/// XMP properties and notes.
fn xmp_of(bytes: &[u8]) -> (Metadata, Vec<(String, String)>) {
    let report = xmp_report(bytes);
    let metadata = &report.data.metadata;
    (
        (
            metadata.read,
            metadata.gts_pdfx_version.clone(),
            metadata.trapped.clone(),
        ),
        xmp_notes(&report),
    )
}

fn some(text: &str) -> Option<String> {
    Some(text.to_string())
}

/// One note with the code `code`, the text contains `part`.
fn one_note(notes: &[(String, String)], code: &str, part: &str) {
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].0, code, "{notes:?}");
    assert!(notes[0].1.contains(part), "{notes:?}");
}

#[test]
fn xmp_properties_by_namespace() {
    let (got, notes) = xmp_of(packet(&version("PDF/X-4")).as_bytes());
    assert_eq!(got, (true, some("PDF/X-4"), None));
    assert_eq!(notes, []);
    let attribute = format!(r#"<rdf:Description rdf:about="" {PDF} pdf:Trapped="False"/>"#);
    assert_eq!(
        xmp_of(packet(&attribute).as_bytes()).0,
        (true, None, some("False"))
    );
    let prefix = r#"<rdf:Description rdf:about="" xmlns:x9="http://www.npes.org/pdfx/ns/id/"><x9:GTS_PDFXVersion>PDF/X-4</x9:GTS_PDFXVersion></rdf:Description>"#;
    assert_eq!(
        xmp_of(packet(prefix).as_bytes()).0,
        (true, some("PDF/X-4"), None)
    );
    let other = r#"<rdf:Description rdf:about="" xmlns:pdfx="http://ns.adobe.com/pdfx/1.3/"><pdfx:GTS_PDFXVersion>PDF/X-4</pdfx:GTS_PDFXVersion></rdf:Description>"#;
    assert_eq!(
        xmp_of(packet(other).as_bytes()),
        ((true, None, None), vec![])
    );
}

#[test]
fn xmp_nested_structures_are_not_read() {
    let history = description(
        r#"<xmpMM:History xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/"><rdf:Seq><rdf:li rdf:parseType="Resource"><pdfxid:GTS_PDFXVersion>PDF/X-1a:2001</pdfxid:GTS_PDFXVersion><pdf:Trapped>True</pdf:Trapped></rdf:li></rdf:Seq></xmpMM:History>"#,
    );
    assert_eq!(
        xmp_of(packet(&history).as_bytes()),
        ((true, None, None), vec![])
    );
    let extension = description(
        r#"<pdfaExtension:schemas xmlns:pdfaExtension="http://www.aiim.org/pdfa/ns/extension/" xmlns:pdfaSchema="http://www.aiim.org/pdfa/ns/schema#" xmlns:pdfaProperty="http://www.aiim.org/pdfa/ns/property#"><rdf:Bag><rdf:li rdf:parseType="Resource"><pdfaSchema:namespaceURI>http://www.npes.org/pdfx/ns/id/</pdfaSchema:namespaceURI><pdfaSchema:property><rdf:Seq><rdf:li rdf:parseType="Resource"><pdfaProperty:name>GTS_PDFXVersion</pdfaProperty:name></rdf:li></rdf:Seq></pdfaSchema:property></rdf:li></rdf:Bag></pdfaExtension:schemas>"#,
    );
    assert_eq!(
        xmp_of(packet(&extension).as_bytes()),
        ((true, None, None), vec![])
    );
}

#[test]
fn xmp_first_value_and_non_simple() {
    let two = format!("{}{}", version("PDF/X-4"), version("PDF/X-1a:2001"));
    let (got, notes) = xmp_of(packet(&two).as_bytes());
    assert_eq!(got, (true, some("PDF/X-4"), None));
    one_note(&notes, "info.value", "is repeated");
    let same = format!("{}{}", version("PDF/X-4"), version("PDF/X-4"));
    assert_eq!(xmp_of(packet(&same).as_bytes()).1, []);
    let alt = description("<pdf:Trapped><rdf:Alt><rdf:li>False</rdf:li></rdf:Alt></pdf:Trapped>");
    let (got, notes) = xmp_of(packet(&alt).as_bytes());
    assert_eq!(got, (true, None, None));
    one_note(&notes, "info.value", "not a simple value");
    let resource = description(r#"<pdf:Trapped rdf:resource="http://x"/>"#);
    let (got, notes) = xmp_of(packet(&resource).as_bytes());
    assert_eq!(got, (true, None, None));
    one_note(&notes, "info.value", "not a simple value");
    // An occurrence of 'not simple text' does not count as a value: the next one is taken.
    let later = format!("{alt}{}", description("<pdf:Trapped>True</pdf:Trapped>"));
    assert_eq!(
        xmp_of(packet(&later).as_bytes()).0,
        (true, None, some("True"))
    );
}

#[test]
fn xmp_empty_element_forms() {
    // An empty element — by ISO 16684-1 Annex C, C.2.12: attribute fields (rule 4) — a
    // structure, that is 'not simple text'; `rdf:value` (rule 1) — the value, other attributes
    // — qualifiers.
    let fields = description(r#"<pdf:Trapped pdf:a="True" pdf:b="False"/>"#);
    let (got, notes) = xmp_of(packet(&fields).as_bytes());
    assert_eq!(got, (true, None, None));
    one_note(&notes, "info.value", "not a simple value");
    let value = description(r#"<pdf:Trapped rdf:value="True" pdf:q="1"/>"#);
    let (got, notes) = xmp_of(packet(&value).as_bytes());
    assert_eq!(got, (true, None, some("True")));
    assert_eq!(notes, []);
}

#[test]
fn xmp_text_as_in_file() {
    let cases = [
        ("PDF/<![CDATA[X-4]]>&amp;", "PDF/X-4&"),
        ("PDF/<!--c-->X-4", "PDF/X-4"),
        ("<!--c-->PDF/X-4", "PDF/X-4"),
        ("PDF/<?pi x?>X-4", "PDF/X-4"),
        (" PDF/X-4\n", " PDF/X-4\n"),
    ];
    for (raw, expected) in cases {
        let (got, notes) = xmp_of(packet(&version(raw)).as_bytes());
        assert_eq!(got, (true, some(expected), None), "{raw}");
        assert_eq!(notes, [], "{raw}");
    }
    let (got, notes) = xmp_of(packet(&version(&"Ж".repeat(2000))).as_bytes());
    assert_eq!(got.1, Some("Ж".repeat(1024)));
    one_note(&notes, "info.value", "is longer than");
}

#[test]
fn xmp_encodings() {
    let text = packet(&version("PDF/X-4"));
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice(text.as_bytes());
    assert_eq!(xmp_of(&bom).0, (true, some("PDF/X-4"), None));
    let mut le = vec![0xFF, 0xFE];
    le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(xmp_of(&le).0, (true, some("PDF/X-4"), None));
    let mut be = vec![0xFE, 0xFF];
    be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
    assert_eq!(xmp_of(&be).0, (true, some("PDF/X-4"), None));
    let mut odd = le.clone();
    odd.push(b'<');
    let mut utf32 = vec![0xFF, 0xFE, 0, 0];
    utf32.extend(text.chars().flat_map(|c| (c as u32).to_le_bytes()));
    let mut invalid = text.clone().into_bytes();
    invalid.insert(10, 0xFF);
    let doctype = format!(
        r#"<!DOCTYPE x:xmpmeta [<!ENTITY e "PDF/X-4">]>{}"#,
        packet(&version("&e;"))
    );
    for bytes in [
        odd,
        utf32,
        invalid,
        doctype.into_bytes(),
        b"not xml at all".to_vec(),
    ] {
        let (got, notes) = xmp_of(&bytes);
        assert_eq!(got, (false, None, None));
        one_note(&notes, "info.value", "XMP: ");
    }
}

/// Start tag `rdf:Description` with `count` `=` characters outside quotes (with `rdf:about` and two
/// declarations) and the value `GTS_PDFXVersion`.
fn wide(count: usize, value: &str) -> String {
    let attrs: Vec<String> = (0..count - 3).map(|i| format!(r#"a{i}="v=w""#)).collect();
    format!(
        r#"<rdf:Description rdf:about="" {PDFXID} {PDF} {}><pdfxid:GTS_PDFXVersion>{value}</pdfxid:GTS_PDFXVersion></rdf:Description>"#,
        attrs.join(" ")
    )
}

#[test]
fn xmp_precheck_limits() {
    let exact = packet_with(
        &format!("<!-- {} -->", "a=b ".repeat(300)),
        &wide(XMP_ATTRS, "PDF/X-4"),
    );
    assert_eq!(
        xmp_of(exact.as_bytes()),
        ((true, some("PDF/X-4"), None), vec![]),
        "exactly XMP_ATTRS; = in quotes and in a comment does not count for a tag"
    );
    let over = packet(&wide(XMP_ATTRS + 1, "PDF/X-4"));
    let (got, notes) = xmp_of(over.as_bytes());
    assert_eq!(got, (false, None, None));
    one_note(&notes, "info.limit", "in a start tag");
    for before in [
        r#"<!-- > <a " -->"#,
        r#"<?p > <a " ?>"#,
        r#"<![CDATA[ > <a " ]]>"#,
    ] {
        let hidden = packet_with(before, &wide(XMP_ATTRS + 1, "PDF/X-4"));
        let (got, notes) = xmp_of(hidden.as_bytes());
        assert_eq!(got, (false, None, None), "{before}");
        one_note(&notes, "info.limit", "in a start tag");
    }
    let xmlns = packet(&version(&"xmlns ".repeat(XMP_XMLNS)));
    let (got, notes) = xmp_of(xmlns.as_bytes());
    assert_eq!(got, (false, None, None));
    one_note(&notes, "info.limit", "xmlns");
    let eq = packet(&version(&"=".repeat(XMP_EQ + 1)));
    let (got, notes) = xmp_of(eq.as_bytes());
    assert_eq!(got, (false, None, None));
    one_note(&notes, "info.limit", "'=' characters");
    // `xmlns:p="…"` — 10 bytes and the URI.
    for (length, read) in [(XMP_NS_LEN, true), (XMP_NS_LEN + 1, false)] {
        let declaration = format!(r#"<p:e xmlns:p="{}"/>"#, "u".repeat(length - 10));
        let (got, notes) = xmp_of(packet(&description(&declaration)).as_bytes());
        assert_eq!(got.0, read, "{length}");
        if read {
            assert_eq!(notes, []);
        } else {
            one_note(&notes, "info.limit", "declaration");
        }
    }
    // `xmlns="…"` — the default namespace, an unprefixed `Trapped` is read; `z:xmlns="…"` is
    // not a declaration (Namespaces in XML 1.0 §3), refused before parsing.
    let trapped = |name: &str| {
        packet(&format!(
            r#"<rdf:Description rdf:about="" {name}="http://ns.adobe.com/pdf/1.3/"><Trapped>True</Trapped></rdf:Description>"#
        ))
    };
    assert_eq!(
        xmp_of(trapped("xmlns").as_bytes()),
        ((true, None, some("True")), vec![])
    );
    for name in ["z:xmlns", "z:xmlns "] {
        let (got, notes) = xmp_of(trapped(name).as_bytes());
        assert_eq!(got, (false, None, None), "{name}");
        one_note(&notes, "info.limit", "xmlns with a prefix");
    }
}

#[test]
fn xmp_streams_and_absence() {
    let text = packet(&version("PDF/X-4"));
    let flate = with_metadata(stream(
        "/Type /Metadata /Subtype /XML /Filter /FlateDecode",
        &zlib(text.as_bytes()),
    ));
    assert_eq!(flate.data.metadata.gts_pdfx_version, some("PDF/X-4"));
    let dct = with_metadata(stream(
        "/Type /Metadata /Subtype /XML /Filter /DCTDecode",
        text.as_bytes(),
    ));
    assert!(dct.data.xmp);
    assert!(!dct.data.metadata.read);
    one_note(&xmp_notes(&dct), "info.value", "image filter");
    let bare = xmp_report(br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"/>"#);
    assert_eq!(
        (
            bare.data.metadata.read,
            &bare.data.metadata.gts_pdfx_version
        ),
        (true, &None)
    );
    assert_eq!(xmp_notes(&bare), []);
    let dict = with_metadata(b"<</Type /Metadata>>".to_vec());
    assert_eq!((dict.data.xmp, dict.data.metadata.read), (false, false));
    one_note(&xmp_notes(&dict), "info.value", "not a stream");
    let none = report(&Doc::one(b"0 g 0 0 10 10 re f", "<<>>").bytes());
    assert_eq!((none.data.xmp, none.data.metadata.read), (false, false));
    assert_eq!(xmp_notes(&none), []);
}

/// B3, synthetic: the profiles of A2 and `rich()` and their `ProfileData` — into the directory
/// `PDFE_INFO_ICC_DIR` for comparison with Pillow.
#[test]
#[ignore]
fn icc_samples() {
    let Some(dir) = std::env::var_os("PDFE_INFO_ICC_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    let samples = [
        ("v4_mluc", v4_profile()),
        ("v2_desc", v2_profile()),
        ("rich", rich_profile()),
    ];
    for (name, bytes) in samples {
        let report = one(flate(&bytes));
        let found = profile(&report, 0).expect("profile");
        std::fs::write(dir.join(format!("{name}.icc")), &bytes).expect("the profile is written");
        let json = serde_json::to_string(found).expect("JSON");
        std::fs::write(dir.join(format!("{name}.json")), json).expect("the JSON is written");
    }
}

#[test]
fn mluc_first_record_wins() {
    let tag = mluc_tag(&[(b"en", b"US", "first"), (b"de", b"DE", "zweite")]);
    let report = one(flate(&Icc::v4().bytes(&[(b"desc", tag)])));
    assert_eq!(
        profile(&report, 0).and_then(|p| p.description.as_deref()),
        Some("first")
    );
}
