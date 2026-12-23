//! The conversion to PDF/X: synthetic CMYK inputs with the repository's `ISOcoated_v2_bas.ICC`
//! as the `GTS_PDFX` output intent. Each case checks the written bytes by the part's own rules
//! (a second path to the claim) and the edits D4–D8 name.
use std::sync::Arc;

use ifpdf_conform::{Date, Limits, Options, Part, Verdict};
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{Body, Bytes, Document, ObjId, Object, Version};
use ifpdf_pdfx::{
    CANNOT_CONFORM, Converted, Mode, NO_CLAIM, PdfxTarget, Policy, X3_2002, X4, check_bytes,
    convert, write,
};

const GRAY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");
const RGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const COATED: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

const INFO: &str = "/Title (Test) /Creator (Tool) /Producer (Producer) \
    /CreationDate (D:20260101120000Z) /ModDate (D:20260102100000Z)";

fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A file of `version` with a classic table; object 1 is the catalog, 9 is `/Info`.
fn pdf(version: &str, objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut builder = Builder::new(version);
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = objects.to_vec();
    sorted.sort_by_key(|(number, _)| *number);
    let mut last = 0;
    for (number, body) in &sorted {
        for gap in last + 1..*number {
            rows.push((gap, Row::Free(0)));
        }
        let at = builder.obj(*number, 0, body);
        rows.push((*number, Row::At(at, 0)));
        last = *number;
    }
    let xref = builder.table(
        &rows,
        &format!(
            "/Size {} /Root 1 0 R /Info 9 0 R /ID [<00112233445566778899AABBCCDDEEFF> <00112233445566778899AABBCCDDEEFF>]",
            last + 1
        ),
    );
    builder.startxref(xref);
    builder.0
}

/// A one-page CMYK file: `page` adds to the page dictionary (object 3), `gstate` is the
/// graphics state `/G` (object 7), `info` the `/Info` dictionary (object 9), `more` other
/// objects.
fn input(version: &str, page: &str, gstate: &str, info: &str, more: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut objects = vec![
        (
            1,
            b"<< /Type /Catalog /Pages 2 0 R /OutputIntents [5 0 R] >>".to_vec(),
        ),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
                 /Resources << /ExtGState << /G 7 0 R >> >> /Contents 4 0 R {page} >>"
            )
            .into_bytes(),
        ),
        (4, stream("", b"/G gs 0 0 0 1 k 10 10 50 50 re f")),
        (
            5,
            b"<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) \
              /RegistryName (http://www.color.org) /OutputCondition (Offset) /Info (Offset) \
              /DestOutputProfile 6 0 R >>"
                .to_vec(),
        ),
        (6, stream("/N 4", COATED)),
        (7, format!("<< /Type /ExtGState {gstate} >>").into_bytes()),
        (9, format!("<< {info} >>").into_bytes()),
    ];
    objects.extend(more.iter().cloned());
    pdf(version, &objects)
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default()).unwrap()
}

fn flatten() -> ifpdf_flatten::Flatten {
    ifpdf_flatten::Flatten {
        ppi: 72,
        color: ifpdf_flatten::Color {
            gray: Arc::from(GRAY),
            rgb: Arc::from(RGB),
            output: Arc::from(COATED),
        },
        annotations: ifpdf_flatten::Annotations::Keep,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 8,
    }
}

fn target(mode: Mode, policy: Policy) -> PdfxTarget {
    PdfxTarget {
        mode,
        policy,
        output_intent: None,
        date: Some(Date::parse_pdf(b"D:20261207120000Z").unwrap()),
        title: None,
        trapped: None,
        fonts: None,
        flatten: Some(flatten()),
    }
}

/// Convert and write; the written bytes.
fn run(bytes: &[u8], target: &PdfxTarget) -> (Converted, Vec<u8>) {
    let mut doc = open(bytes);
    let limits = Limits::default();
    let converted = convert(&mut doc, target, &limits).unwrap();
    let written = write(&mut doc, &converted, &limits).unwrap();
    (converted, written.saved.bytes.to_vec())
}

fn verdict(bytes: &[u8], part: &'static Part) -> Verdict {
    let options = Options {
        part: Some(part),
        limits: Limits::default(),
    };
    let report = check_bytes(Bytes::from(bytes.to_vec()), &options).unwrap();
    assert!(
        report.verdict == Verdict::Conforms || report.verdict == Verdict::Fails,
        "{:?}",
        report.unchecked
    );
    report.verdict
}

/// The value of `key` of the first page, resolved.
fn page_key(doc: &Document, key: &[u8]) -> Option<Object> {
    let page = doc.page(1)?.ok()?;
    page.dict().get(key).cloned()
}

fn numbers(object: Option<Object>) -> Vec<f64> {
    match object {
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match item {
                Object::Int(value) => *value as f64,
                Object::Real(real) => real.value(),
                _ => f64::NAN,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn dict(doc: &Document, num: u32) -> ifpdf_model::Dict {
    let parsed = doc.get(ObjId { num, r#gen: 0 }).unwrap().unwrap();
    match &parsed.body {
        Body::Object(Object::Dict(dict)) => dict.clone(),
        Body::Stream(stream) => stream.dict.clone(),
        _ => panic!("object {num} is not a dictionary"),
    }
}

/// The decoded catalog packet.
fn packet(doc: &Document) -> String {
    let Some(Object::Ref(id)) = doc.catalog().get(b"Metadata").cloned() else {
        return String::new();
    };
    let parsed = doc.get(id).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!("not a stream")
    };
    let mut bytes = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(usize::MAX);
    doc.store()
        .decode(stream, usize::MAX, &mut work, |block| {
            bytes.extend_from_slice(block)
        })
        .unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// (a) `X4`, `Keep`: boxes from the MediaBox, `/TR` removed (not applied), the D6 packet, the
/// claim, and the written bytes conform to PDF/X-4 by its own check.
#[test]
fn x4_keep_fixes_and_claims() {
    let bytes = input(
        "1.6",
        "",
        "/TR /Identity",
        &format!("{INFO} /Trapped /False"),
        &[],
    );
    let (converted, out) = run(&bytes, &target(Mode::X4, Policy::Keep));
    assert!(converted.claimable, "{:?}", converted.kept);
    assert_eq!(verdict(&out, &X4), Verdict::Conforms);
    let doc = open(&out);
    let media = numbers(page_key(&doc, b"MediaBox"));
    assert_eq!(numbers(page_key(&doc, b"TrimBox")), media);
    assert_eq!(numbers(page_key(&doc, b"BleedBox")), media);
    assert!(dict(&doc, 7).get(b"TR").is_none());
    let packet = packet(&doc);
    for property in [
        "GTS_PDFXVersion",
        "CreateDate",
        "ModifyDate",
        "MetadataDate",
        "dc:title",
        "pdf:Trapped",
        "DocumentID",
        "VersionID",
        "RenditionClass",
    ] {
        assert!(packet.contains(property), "{property} missing");
    }
}

/// (b) Without `/Trapped` the engine invents none: `Keep` writes no claim with
/// `pdfx.no_claim`; `Fail` refuses with `pdfx.cannot_conform`.
#[test]
fn x4_without_trapped_gets_no_claim() {
    let bytes = input("1.6", "", "", INFO, &[]);
    let (converted, out) = run(&bytes, &target(Mode::X4, Policy::Keep));
    assert!(!converted.claimable);
    assert!(converted.warnings.iter().any(|note| note.code == NO_CLAIM));
    assert!(!packet(&open(&out)).contains("GTS_PDFXVersion"));
    let mut doc = open(&bytes);
    let error = convert(
        &mut doc,
        &target(Mode::X4, Policy::Fail),
        &Limits::default(),
    )
    .expect_err("refused");
    assert_eq!(error.code, CANNOT_CONFORM);
}

/// (c) `X3` lowers to 1.3 and flattens; the `/Info` claim PDF/X-3:2002 still conforms and is
/// kept. Under `X4` the same claim is dropped for its conflict with the PDF/X-4 claim written
/// (deviation 7: one `GTS_PDFXVersion` per file, ISO 15930-7, 6.10.2, Table 3), whichever part
/// judges it.
#[test]
fn x3_keeps_the_claim_x4_drops_another_part() {
    let info = format!("{INFO} /Trapped /False /GTS_PDFXVersion (PDF/X-3:2002)");
    let bytes = input("1.4", "", "/ca 0.5", &info, &[]);
    let (converted, out) = run(&bytes, &target(Mode::X3, Policy::Keep));
    assert!(out.starts_with(b"%PDF-1.3"));
    let lowered = converted.lowered.as_ref().unwrap();
    assert_eq!(lowered.flattened, vec![1]);
    assert!(converted.dropped.is_empty(), "{:?}", converted.kept);
    assert_eq!(verdict(&out, &X3_2002), Verdict::Conforms);
    let doc = open(&out);
    assert_eq!(doc.version(), Version { major: 1, minor: 3 });

    let (converted, out) = run(&bytes, &target(Mode::X4, Policy::Keep));
    assert_eq!(converted.dropped.len(), 1);
    assert_eq!(*converted.dropped[0].part, X3_2002);
    assert!(
        converted
            .warnings
            .iter()
            .any(|note| note.code == NO_CLAIM && note.text.contains("PDF/X-3:2002"))
    );
    assert!(converted.claimable, "{:?}", converted.kept);
    assert_eq!(verdict(&out, &X4), Verdict::Conforms);
}

/// The boxes of the first page after `mode` (D4).
fn boxes_after(mode: Mode, page: &str) -> [Vec<f64>; 3] {
    let bytes = input("1.6", page, "", &format!("{INFO} /Trapped /False"), &[]);
    let (_, out) = run(&bytes, &target(mode, Policy::Keep));
    let doc = open(&out);
    [
        numbers(page_key(&doc, b"TrimBox")),
        numbers(page_key(&doc, b"BleedBox")),
        numbers(page_key(&doc, b"ArtBox")),
    ]
}

/// (d) Boxes under `X1` and `X3` (D4): input boxes kept; TrimBox only under `X1`, TrimBox and
/// BleedBox under `X3`; the effective CropBox, not the MediaBox; ArtBox dropped beside a
/// TrimBox.
#[test]
fn boxes_by_mode() {
    let given = "/TrimBox [10 10 190 190] /BleedBox [5 5 195 195]";
    for mode in [Mode::X1, Mode::X3] {
        let [trim, bleed, _] = boxes_after(mode, given);
        assert_eq!(trim, vec![10.0, 10.0, 190.0, 190.0]);
        assert_eq!(bleed, vec![5.0, 5.0, 195.0, 195.0]);
    }
    let media = vec![0.0, 0.0, 200.0, 200.0];
    let [trim, bleed, _] = boxes_after(Mode::X1, "");
    assert_eq!((trim, bleed), (media.clone(), Vec::new()));
    let [trim, bleed, _] = boxes_after(Mode::X3, "");
    assert_eq!((trim, bleed), (media.clone(), media));
    let crop = vec![20.0, 20.0, 180.0, 180.0];
    let [trim, bleed, _] = boxes_after(Mode::X3, "/CropBox [20 20 180 180]");
    assert_eq!((trim, bleed), (crop.clone(), crop));
    let [trim, _, art] = boxes_after(Mode::X3, "/TrimBox [10 10 190 190] /ArtBox [10 10 190 190]");
    assert_eq!(trim, vec![10.0, 10.0, 190.0, 190.0]);
    assert!(art.is_empty());
}

/// A page with its own ArtBox under `X3` (ISO 15930-6 6.8, ISO 15930-7 6.12): the step writes a
/// BleedBox only where it writes the TrimBox, and keeps the ArtBox, where Ghostscript moves it
/// to the TrimBox and adds a BleedBox (`s1144_pdfx_box`).
#[test]
fn boxes_own_art() {
    let [trim, bleed, art] = boxes_after(Mode::X3, "/ArtBox [10 10 190 190]");
    assert_eq!(art, vec![10.0, 10.0, 190.0, 190.0]);
    assert!(trim.is_empty(), "{trim:?}");
    assert!(bleed.is_empty(), "{bleed:?}");
}

/// A TrimBox, ArtBox or BleedBox of another type than an array: ISO 32000-2 Table 31 gives
/// the boxes as rectangles, so the step removes the entry, which every reading takes as
/// absent, or replaces it where D4 writes that box; an entry absent by the standard (`null`)
/// stays.
#[test]
fn boxes_of_another_type() {
    let given = |page: &str| input("1.6", page, "", &format!("{INFO} /Trapped /False"), &[]);
    let trim = vec![10.0, 10.0, 190.0, 190.0];

    // 1. A TrimBox of another type beside an ArtBox is removed; the claim is written.
    let (converted, out) = run(
        &given("/TrimBox 5 /ArtBox [10 10 190 190]"),
        &target(Mode::X4, Policy::Keep),
    );
    let doc = open(&out);
    assert_eq!(page_key(&doc, b"TrimBox"), None);
    assert_eq!(numbers(page_key(&doc, b"ArtBox")), trim);
    assert!(converted.claimable, "{:?}", converted.kept);
    assert_eq!(verdict(&out, &X4), Verdict::Conforms);

    // 2. A BleedBox of another type beside a TrimBox is removed.
    let (converted, out) = run(
        &given("/TrimBox [10 10 190 190] /BleedBox (x)"),
        &target(Mode::X4, Policy::Keep),
    );
    let doc = open(&out);
    assert_eq!(page_key(&doc, b"BleedBox"), None);
    assert_eq!(numbers(page_key(&doc, b"TrimBox")), trim);
    assert!(converted.claimable, "{:?}", converted.kept);

    // 3. An entry of another type converts as an absent one.
    assert_eq!(
        boxes_after(Mode::X4, "/TrimBox 5"),
        boxes_after(Mode::X4, "")
    );

    // 4. A null entry, absent by the standard, stays.
    let mut doc = open(&given("/TrimBox null /ArtBox [10 10 190 190]"));
    convert(
        &mut doc,
        &target(Mode::X4, Policy::Keep),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(page_key(&doc, b"TrimBox"), Some(Object::Null));
}

/// The plan leaves R0's page-box rules to R1 when the box step drops an entry of another type:
/// the input of `boxes_of_another_type` row 1 converts under every policy, and `Keep` keeps no
/// item of these rules.
#[test]
fn box_rules_after_the_step() {
    let bytes = input(
        "1.6",
        "/TrimBox 5 /ArtBox [10 10 190 190]",
        "",
        &format!("{INFO} /Trapped /False"),
        &[],
    );
    // 1. `Remove` and `Fail` do not refuse it before the step.
    for policy in [Policy::Remove, Policy::Fail] {
        let mut doc = open(&bytes);
        let limits = Limits::default();
        let converted = convert(&mut doc, &target(Mode::X4, policy), &limits)
            .unwrap_or_else(|error| panic!("{policy:?}: {error:?}"));
        assert!(converted.claimable, "{policy:?}: {:?}", converted.kept);
        let out = write(&mut doc, &converted, &limits)
            .unwrap()
            .saved
            .bytes
            .to_vec();
        assert_eq!(page_key(&open(&out), b"TrimBox"), None, "{policy:?}");
    }
    // 2. `Keep` keeps no item of a page-box rule.
    let (converted, _) = run(&bytes, &target(Mode::X4, Policy::Keep));
    let boxes = [
        "pdfx.boxes.trim_xor_art",
        "pdfx.boxes.nesting",
        "pdfx.boxes.prefer_trim",
        "pdfx.annot.outside",
        "pdfx.viewer_prefs",
    ];
    assert!(
        converted
            .kept
            .iter()
            .all(|item| !boxes.contains(&item.rule)),
        "{:?}",
        converted.kept
    );
}

/// (e) Annotations against the BleedBox (ISO 15930-7, 6.17): `Remove` removes the one inside
/// and keeps the one entirely outside, and the claim is written; `Keep` keeps both, no claim.
#[test]
fn annotations_outside_the_bleed_box_stay() {
    let page = "/MediaBox [0 0 400 400] /TrimBox [10 10 190 190] /BleedBox [0 0 200 200] \
                /Annots [10 0 R 11 0 R]";
    let square = |rect: &str| {
        format!("<< /Type /Annot /Subtype /Square /Rect [{rect}] /F 4 /C [0 0 0] >>").into_bytes()
    };
    let more = [(10, square("20 20 60 60")), (11, square("300 300 350 350"))];
    let bytes = input("1.6", page, "", &format!("{INFO} /Trapped /False"), &more);
    let annots = |out: &[u8]| -> Vec<ObjId> {
        match page_key(&open(out), b"Annots") {
            Some(Object::Array(items)) => items
                .iter()
                .filter_map(|item| match item {
                    Object::Ref(id) => Some(*id),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let (converted, out) = run(&bytes, &target(Mode::X4, Policy::Remove));
    assert!(converted.claimable, "{:?}", converted.kept);
    assert_eq!(annots(&out).len(), 1);
    assert_eq!(verdict(&out, &X4), Verdict::Conforms);
    let doc = open(&out);
    let kept = dict(&doc, annots(&out)[0].num);
    assert_eq!(
        numbers(kept.get(b"Rect").cloned()),
        vec![300.0, 300.0, 350.0, 350.0]
    );
    let (converted, out) = run(&bytes, &target(Mode::X4, Policy::Keep));
    assert!(!converted.claimable);
    assert_eq!(annots(&out).len(), 2);
}
