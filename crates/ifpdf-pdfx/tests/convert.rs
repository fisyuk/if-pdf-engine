//! The conversion to PDF/X: synthetic CMYK inputs with the repository's `ISOcoated_v2_bas.ICC`
//! as the `GTS_PDFX` output intent. Each case checks the written bytes by the part's own rules
//! (a second path to the claim) and the edits D4–D8 name.
use std::sync::Arc;

use ifpdf_conform::{Date, Limits, Options, Part, Verdict};
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{Body, Bytes, Document, ObjId, Object, Version};
use ifpdf_pdfx::{
    CANNOT_CONFORM, Converted, FIXED, KEPT, Mode, NO_CLAIM, PdfxIntent, PdfxTarget, Policy,
    X3_2002, X4, check_bytes, convert, write,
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
    pdf(version, &objects(page, gstate, info, more))
}

/// The objects of [`input`]; one of `more` replaces that of its number.
fn objects(page: &str, gstate: &str, info: &str, more: &[(u32, Vec<u8>)]) -> Vec<(u32, Vec<u8>)> {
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
    objects.retain(|(number, _)| !more.iter().any(|(own, _)| own == number));
    objects.extend(more.iter().cloned());
    objects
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
            cmyk: Arc::from(COATED),
            target: ifpdf_flatten::Target::Cmyk,
            bpc: false,
            management: Default::default(),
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
    let advice = "; only the author can state this: /Trapped in the /DOCINFO of a definition file \
        after the input";
    let note = format!("the file is written without the PDF/X-4 claim{advice}");
    assert_eq!(notes(&converted, NO_CLAIM, ""), [note.as_str()]);
    assert!(!packet(&open(&out)).contains("GTS_PDFXVersion"));
    let mut doc = open(&bytes);
    let error = convert(
        &mut doc,
        &target(Mode::X4, Policy::Fail),
        &Limits::default(),
    )
    .expect_err("refused");
    assert_eq!(error.code, CANNOT_CONFORM);
    assert!(error.message.ends_with(advice), "{}", error.message);
}

/// An XMP packet with `properties` in one `rdf:Description`.
fn xmp(properties: &str) -> Vec<u8> {
    let text = format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">{properties}</rdf:Description>\
         </rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
    );
    stream("/Type /Metadata /Subtype /XML", text.as_bytes())
}

/// The catalog of [`objects`] with `/Metadata 8 0 R`.
fn with_metadata() -> (u32, Vec<u8>) {
    let catalog = "<< /Type /Catalog /Pages 2 0 R /OutputIntents [5 0 R] /Metadata 8 0 R >>";
    (1, catalog.as_bytes().to_vec())
}

/// Without a date of the edit the note names the date key of `/Info` that is no date, and
/// nothing where the bad date is in the packet: `/DOCINFO` would not repair that one.
#[test]
fn undated_input_names_the_key_that_helps() {
    let base = "/Title (Test) /Trapped /False";
    let bad_info = input("1.6", "", "", &format!("{base} /ModDate (yesterday)"), &[]);
    let packet = xmp("<xmp:CreateDate>yesterday</xmp:CreateDate>");
    // Both dates are bad: a key of `/Info` alone would not help.
    let info = format!("{base} /ModDate (yesterday)");
    let bad_packet = input("1.6", "", "", &info, &[with_metadata(), (8, packet)]);
    let old = "the file is written without the PDF/X-4 claim";
    let mod_date = format!(
        "{old}; only the author can state this: /ModDate in the /DOCINFO of a definition file \
         after the input"
    );
    for (bytes, note) in [(bad_info, mod_date.as_str()), (bad_packet, old)] {
        let mut target = target(Mode::X4, Policy::Keep);
        target.date = None;
        let (converted, _) = run(&bytes, &target);
        assert_eq!(notes(&converted, NO_CLAIM, ""), [note]);
    }
}

/// A PDF/A claim goes with one note, under `X4`, where the metadata step rewrites the packet,
/// and under `X3`, where it is edited by span; the property between its parts stays, and so does
/// the PDF/X-3 claim.
#[test]
fn pdfa_claim_dropped() {
    let info = format!("{INFO} /Trapped /False /GTS_PDFXVersion (PDF/X-3:2002)");
    let properties = "<pdfaid:part>1</pdfaid:part><dc:format>application/pdf</dc:format>\
        <pdfaid:conformance>B</pdfaid:conformance>";
    let bytes = input(
        "1.4",
        "",
        "",
        &info,
        &[with_metadata(), (8, xmp(properties))],
    );
    for (mode, part) in [(Mode::X4, &X4), (Mode::X3, &X3_2002)] {
        let (converted, out) = run(&bytes, &target(mode, Policy::Keep));
        let packet = packet(&open(&out));
        assert!(!packet.contains("pdfaid:part"), "{packet}");
        assert!(!packet.contains("pdfaid:conformance"), "{packet}");
        assert!(packet.contains("application/pdf"), "{packet}");
        assert_eq!(notes(&converted, NO_CLAIM, "PDF/A").len(), 1);
        assert_eq!(converted.dropped.is_empty(), mode == Mode::X3);
        assert_eq!(verdict(&out, part), Verdict::Conforms);
    }
}

/// Values of `/Info` behind references are read as the check reads them: the file's own title
/// and date reach the packet, and the claim is earned.
#[test]
fn info_behind_references() {
    let info = "/Title 10 0 R /CreationDate 11 0 R /Trapped 12 0 R /Producer 13 0 R";
    let more = [
        (10, b"(Own title)".to_vec()),
        (11, b"(D:20260101120000Z)".to_vec()),
        (12, b"/False".to_vec()),
        (13, b"(Own producer)".to_vec()),
    ];
    let mut target = target(Mode::X4, Policy::Keep);
    target.title = Some("Untitled".into());
    let (converted, out) = run(&input("1.6", "", "", info, &more), &target);
    assert!(converted.claimable, "{:?}", converted.kept);
    assert_eq!(verdict(&out, &X4), Verdict::Conforms);
    let packet = packet(&open(&out));
    for own in ["Own title", "Own producer", ">2026-01-01T12:00:00Z<"] {
        assert!(packet.contains(own), "{own}: {packet}");
    }
}

/// An empty title is filled on both sides; a date without a zone reaches the packet as it is.
///
#[test]
fn info_title_and_date_completed() {
    let mut target = target(Mode::X4, Policy::Keep);
    target.title = Some("Untitled".into());
    let converted = |title: &str, date: &str| {
        let info =
            format!("/Title ({title}) /CreationDate (D:20260101120000{date}) /Trapped /False");
        let (converted, out) = run(&input("1.6", "", "", &info, &[]), &target);
        assert!(converted.claimable, "{:?}", converted.kept);
        assert_eq!(verdict(&out, &X4), Verdict::Conforms);
        let doc = open(&out);
        let title = doc.info().unwrap().get(b"Title").cloned();
        (title, packet(&doc))
    };
    let (title, packet) = converted("", "Z");
    assert_eq!(title, Some(Object::Str(b"Untitled".to_vec())));
    assert!(packet.contains(">Untitled<"), "{packet}");
    let (_, packet) = converted("Test", "");
    let created = "<xmp:CreateDate>2026-01-01T12:00:00</xmp:CreateDate>";
    assert!(packet.contains(created), "{packet}");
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

/// Page 3 with the graphics states 7 and 13.
fn two_states() -> (u32, Vec<u8>) {
    let page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
        /Resources << /ExtGState << /G 7 0 R /H 13 0 R >> >> >>";
    (3, page.to_vec())
}

/// A complete type 1 halftone with `more` entries.
fn screen(angle: u32, more: &str) -> Vec<u8> {
    format!(
        "<< /Type /Halftone /HalftoneType 1 /Frequency 150 /Angle {angle} /SpotFunction /Round {more} >>"
    )
    .into_bytes()
}

/// The texts of the notes of `code` that speak of `what`.
fn notes<'c>(converted: &'c Converted, code: &str, what: &str) -> Vec<&'c str> {
    let notes = converted.warnings.iter();
    let ours = notes.filter(|note| note.code == code && note.text.contains(what));
    ours.map(|note| note.text.as_str()).collect()
}

/// `dict` without `keys`.
fn without(mut dict: ifpdf_model::Dict, keys: &[&str]) -> ifpdf_model::Dict {
    for key in keys {
        dict.remove(key.as_bytes());
    }
    dict
}

/// The number of the object `key` of `dict` refers to.
fn reference(dict: &ifpdf_model::Dict, key: &str) -> u32 {
    match dict.get(key.as_bytes()) {
        Some(Object::Ref(id)) => id.num,
        other => panic!("/{key} is {other:?}"),
    }
}

/// The number of type 1 halftones among the objects.
fn screens(doc: &Document) -> usize {
    let numbers = 1..doc.store().next_id().num;
    let parsed = numbers.filter_map(|num| doc.get(ObjId { num, r#gen: 0 }).ok()?);
    let one = Some(Object::Int(1));
    let ours = parsed.filter(|parsed| match &parsed.body {
        Body::Object(Object::Dict(dict)) => dict.get(b"HalftoneType").cloned() == one,
        _ => false,
    });
    ours.count()
}

/// The keys 15930-7, 6.13 forbids go from a halftone. One component serves the primary ink /Black,
/// which must not have `/TransferFunction`, and /Spot1 and /Default, which must (ISO 32000-2,
/// 10.6.5): it stays, /Black gets one copy without the key, though two graphics states use the
/// halftone. The condition is the intent the target gives, or that of the file under `X3`.
#[test]
fn halftone_keys_removed() {
    let identity = "/TransferFunction /Identity";
    let five = "<< /Type /Halftone /HalftoneType 5 /HalftoneName (Own) /Cyan 11 0 R \
                /Black 12 0 R /Spot1 12 0 R /Default 12 0 R >>";
    let more = [
        two_states(),
        (10, five.as_bytes().to_vec()),
        (11, screen(15, identity)),
        (12, screen(45, identity)),
        (13, b"<< /Type /ExtGState /HT 10 0 R /LW 2 >>".to_vec()),
    ];
    let check = |bytes: &[u8], target: &PdfxTarget, part: &'static Part| {
        let (before, mut doc) = (open(bytes), open(bytes));
        let converted = convert(&mut doc, target, &Limits::default()).unwrap();
        let halftone = dict(&doc, 10);
        let copy = dict(&doc, reference(&halftone, "Black"));
        let plain = |num| without(dict(&before, num), &["TransferFunction"]);
        assert_eq!(copy, plain(12));
        assert_eq!(dict(&doc, 11), plain(11));
        assert_eq!(dict(&doc, 12), dict(&before, 12));
        assert_eq!(
            without(halftone, &["Black"]),
            without(dict(&before, 10), &["Black", "HalftoneName"])
        );
        assert_eq!(screens(&doc), screens(&before) + 1);
        assert_eq!(notes(&converted, FIXED, "halftones").len(), 1);
        assert!(
            notes(&converted, KEPT, "").is_empty(),
            "{:?}",
            converted.warnings
        );
        let written = write(&mut doc, &converted, &Limits::default()).unwrap();
        assert_eq!(verdict(&written.saved.bytes, part), Verdict::Conforms);
        converted
    };
    let info = format!("{INFO} /Trapped /False");
    let mut plain = more.to_vec();
    plain.push((1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()));
    // No paint: without the condition the plan cannot judge a device colour.
    let unpainted = (4, stream("", b"/G gs /H gs 10 10 50 50 re n"));
    plain.push(unpainted.clone());
    let bytes = input("1.6", "", "/HT 10 0 R", &info, &plain);
    // The halftone is clean under the intent of the file: /Black is no primary ink of gray.
    let mut gray = more.to_vec();
    gray[1].1 = five.replace("/HalftoneName (Own)", "").into_bytes();
    gray.extend([(6, stream("/N 1", GRAY)), unpainted]);
    let gray = input("1.6", "", "/HT 10 0 R", &info, &gray);
    for (bytes, policy) in [
        (&bytes, Policy::Keep),
        (&bytes, Policy::Fail),
        (&gray, Policy::Keep),
    ] {
        let mut target = target(Mode::X4, policy);
        target.output_intent = Some(PdfxIntent {
            profile: Bytes::from(COATED.to_vec()),
            condition_identifier: "FOGRA39".into(),
            condition: Some("Offset".into()),
            registry_name: Some("http://www.color.org".into()),
            info: Some("Offset".into()),
        });
        assert!(check(bytes, &target, &X4).claimable);
    }
    let info = format!("{info} /GTS_PDFXVersion (PDF/X-3:2002)");
    let bytes = input("1.3", "", "/HT 10 0 R", &info, &more);
    let converted = check(&bytes, &target(Mode::X3, Policy::Keep), &X3_2002);
    assert!(converted.dropped.is_empty(), "{:?}", converted.kept);
}

/// A tone the author set (a function as `/TransferFunction` of a primary ink) and the name of a
/// halftone that does not define its screens without it (no `/Default`) stay; the claim is
/// withheld and a note says why.
#[test]
fn halftone_left_alone() {
    let function = "/TransferFunction << /FunctionType 2 /Domain [0 1] /N 2 >>";
    let toned = b"<< /Type /Halftone /HalftoneType 5 /Cyan 11 0 R /Default 12 0 R >>";
    let named = b"<< /Type /Halftone /HalftoneType 5 /HalftoneName (Own) /Cyan 12 0 R >>";
    let rows = [
        (toned.to_vec(), 11, "a tone the author set"),
        (named.to_vec(), 10, "without /Default"),
    ];
    for (five, object, reason) in rows {
        let more = [(10, five), (11, screen(15, function)), (12, screen(45, ""))];
        let info = format!("{INFO} /Trapped /False");
        let bytes = input("1.6", "", "/HT 10 0 R", &info, &more);
        let (converted, _) = run(&bytes, &target(Mode::X4, Policy::Keep));
        assert!(!converted.claimable);
        assert_eq!(
            notes(&converted, KEPT, reason).len(),
            1,
            "{:?}",
            converted.warnings
        );
        let mut doc = open(&bytes);
        convert(
            &mut doc,
            &target(Mode::X4, Policy::Keep),
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(dict(&doc, object), dict(&open(&bytes), object));
    }
}

/// The default configuration without a name gets one, its nested `/Order` the group it lacks at
/// the end, the nesting as it was. With a variant that has the name already, or with `/D` itself
/// in `/Configs`, `/D` stays without one and the claim is withheld.
#[test]
fn default_configuration_repaired() {
    let info = format!("{INFO} /Trapped /False");
    let own = "<< /Order [(Print) [10 0 R]] /OFF [11 0 R] >>";
    let catalog = |own: &str, configs: &str| {
        let text = format!(
            "<< /Type /Catalog /Pages 2 0 R /OutputIntents [5 0 R] /OCProperties << \
             /OCGs [10 0 R 11 0 R] /D {own} {configs} >> >>"
        );
        (1, text.into_bytes())
    };
    let group = |name: &str| format!("<< /Type /OCG /Name ({name}) >>").into_bytes();
    let default = |doc: &Document| -> ifpdf_model::Dict {
        let Some(Object::Dict(props)) = doc.catalog().get(b"OCProperties").cloned() else {
            panic!("no /OCProperties")
        };
        match props.get(b"D") {
            Some(Object::Ref(id)) => dict(doc, id.num),
            direct => direct.and_then(Object::as_dict).unwrap().clone(),
        }
    };
    let rows = [
        (own, "", None),
        (
            own,
            "/Configs [<< /Name (Default) >>]",
            Some("already has the name"),
        ),
        ("13 0 R", "/Configs [13 0 R]", Some("also listed in")),
    ];
    for (place, configs, reason) in rows {
        let claim = reason.is_none();
        let more = [
            catalog(place, configs),
            (10, group("One")),
            (11, group("Two")),
            (13, own.as_bytes().to_vec()),
        ];
        let bytes = input("1.6", "", "", &info, &more);
        let before = default(&open(&bytes));
        let mut doc = open(&bytes);
        let converted = convert(
            &mut doc,
            &target(Mode::X4, Policy::Keep),
            &Limits::default(),
        );
        let converted = converted.unwrap();
        assert_eq!(converted.claimable, claim, "{:?}", converted.kept);
        let after = default(&doc);
        let name = claim.then(|| Object::Str(b"Default".to_vec()));
        assert_eq!(after.get(b"Name").cloned(), name);
        assert_eq!(after.get(b"OFF"), before.get(b"OFF"));
        let Some(Object::Array(mut order)) = before.get(b"Order").cloned() else {
            panic!("no /Order")
        };
        let Some(reason) = reason else {
            order.push(Object::Ref(ObjId { num: 11, r#gen: 0 }));
            assert_eq!(after.get(b"Order"), Some(&Object::Array(order)));
            let written = write(&mut doc, &converted, &Limits::default()).unwrap();
            assert_eq!(verdict(&written.saved.bytes, &X4), Verdict::Conforms);
            continue;
        };
        assert_eq!(notes(&converted, FIXED, reason).len(), 1);
    }
}

/// A tint transform to DeviceCMYK of `count` inks by a type 4 function.
fn tint(count: usize) -> Vec<u8> {
    let domain = "0 1 ".repeat(count);
    let program = format!("{{ {}0 0 0 }}", "pop ".repeat(count - 1));
    let entries = format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]");
    stream(&entries, program.as_bytes())
}

/// An entry of `/Colorants` is the file's own Separation. Two spaces that share attributes get
/// their own ink each, by reference, though the Separation of /Spot1 is there twice with equal
/// tints; a space of which one ink has a Separation with another alternate stays as it is.
///
#[test]
fn colorants_from_own_separations() {
    let info = format!("{INFO} /Trapped /False");
    let separation = |ink: &str, alternate: &str, tint: u32| {
        format!("[/Separation /{ink} /{alternate} {tint} 0 R]").into_bytes()
    };
    let device_n = |inks: &str| format!("[/DeviceN [{inks}] /DeviceCMYK 20 0 R 14 0 R]");
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
        /Resources << /ColorSpace << /A 10 0 R /B 11 0 R /C 12 0 R /D 13 0 R >> >> >>";
    let paint = b"/A cs 1 1 scn 9 9 9 9 re f /B cs 1 1 scn 9 9 9 9 re f \
        /C cs 1 scn 9 9 9 9 re f /D cs 1 scn 9 9 9 9 re f";
    let file = |first: &str, second: &str, alternate: &str| {
        let more = [
            (3, page.as_bytes().to_vec()),
            (4, stream("", paint)),
            (10, device_n(first).into_bytes()),
            (11, device_n(second).into_bytes()),
            (12, separation("Spot1", "DeviceCMYK", 21)),
            (13, separation("Spot2", alternate, 21)),
            (14, b"<< /Subtype /DeviceN >>".to_vec()),
            (15, separation("Spot1", "DeviceCMYK", 22)),
            (20, tint(2)),
            (21, tint(1)),
            (22, tint(1)),
        ];
        input("1.6", "", "", &info, &more)
    };
    let items = |doc: &Document, num| match &doc.get(ObjId { num, r#gen: 0 }).unwrap().unwrap().body
    {
        Body::Object(Object::Array(items)) => items.clone(),
        other => panic!("{other:?}"),
    };
    let convert = |bytes: &[u8]| {
        let mut doc = open(bytes);
        let target = target(Mode::X4, Policy::Keep);
        let converted = convert(&mut doc, &target, &Limits::default()).unwrap();
        (converted, doc)
    };

    let bytes = file("/Black /Spot1", "/Black /Spot2", "DeviceCMYK");
    let (converted, mut doc) = convert(&bytes);
    assert!(converted.claimable, "{:?}", converted.warnings);
    let before = open(&bytes);
    for (space, ink, separation) in [(10, "Spot1", 12), (11, "Spot2", 13)] {
        let (was, now) = (items(&before, space), items(&doc, space));
        assert_eq!(now[..4], was[..4]);
        let attributes = now[4].as_dict().unwrap();
        assert_eq!(
            without(attributes.clone(), &["Colorants"]),
            dict(&before, 14)
        );
        let colorants = attributes.get(b"Colorants").unwrap();
        let colorants = colorants.as_dict().unwrap();
        assert_eq!(colorants.len(), 1, "{colorants:?}");
        assert_eq!(reference(colorants, ink), separation);
    }
    assert_eq!(dict(&doc, 14), dict(&before, 14));
    let written = write(&mut doc, &converted, &Limits::default()).unwrap();
    assert_eq!(verdict(&written.saved.bytes, &X4), Verdict::Conforms);

    let bytes = file("/Spot1 /Spot2", "/Black", "DeviceGray");
    let (converted, doc) = convert(&bytes);
    assert!(!converted.claimable);
    assert_eq!(items(&doc, 10), items(&open(&bytes), 10));
    assert_eq!(notes(&converted, KEPT, "another alternate space").len(), 1);
}

/// Many spaces refer to one large attributes dictionary, nested below its first level. The
/// copies they get stay within `Limits::ceiling.items`, in bytes; the rest of the spaces is left
/// as it is, with the reason.
#[test]
fn colorants_copies_are_bounded() {
    const SPACES: u32 = 20;
    const ITEMS: usize = 5000;
    const TEXT: usize = 400_000;
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
        /Resources << /ColorSpace << /A 20 0 R >> >> >>";
    let own = format!(
        "<< /Subtype /DeviceN /Own << /List [{}] /Text ({}) >> >>",
        "0 ".repeat(ITEMS),
        "x".repeat(TEXT)
    );
    let mut more = vec![
        (3, page.as_bytes().to_vec()),
        (4, stream("", b"/A cs 1 1 scn 9 9 9 9 re f")),
        (10, own.into_bytes()),
        (11, b"[/Separation /Spot1 /DeviceCMYK 12 0 R]".to_vec()),
        (12, tint(1)),
        (13, tint(2)),
    ];
    let space = b"[/DeviceN [/Black /Spot1] /DeviceCMYK 13 0 R 10 0 R]";
    more.extend((20..20 + SPACES).map(|num| (num, space.to_vec())));
    let bytes = input("1.6", "", "", &format!("{INFO} /Trapped /False"), &more);
    let mut limits = Limits::default();
    limits.ceiling.items = 1_000_000;
    let mut doc = open(&bytes);
    let converted = convert(&mut doc, &target(Mode::X4, Policy::Keep), &limits).unwrap();

    let copied = |num: &u32| {
        let parsed = doc.get(ObjId::new(*num, 0)).unwrap().unwrap();
        let Body::Object(Object::Array(items)) = &parsed.body else {
            panic!("{num} is no array");
        };
        items[4].as_dict().is_some()
    };
    let copies = (20..20 + SPACES).filter(copied).count();
    let size = copies * (ITEMS * size_of::<Object>() + TEXT);
    assert!(
        copies > 0 && size as u64 <= limits.ceiling.items,
        "{copies}"
    );
    let left = format!("left {} (", SPACES as usize - copies);
    let found = notes(&converted, FIXED, "past the cap of names and entries");
    assert!(found.len() == 1 && found[0].contains(&left), "{found:?}");
}

/// A Separation written in place becomes one new object, and every space that names its ink
/// refers to it: its large tint function is in the output twice, as found and in the new object,
/// not once per space. One that has not four elements makes no object.
#[test]
fn direct_separation_becomes_one_object() {
    const SPACES: u32 = 20;
    let page = |more: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources \
             << /ColorSpace << /A 20 0 R /B [/Separation /Spot1 /DeviceCMYK \
             << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [0 1 0 0] \
             /Own (Large{}) >> {more}] >> >> >>",
            "x".repeat(10_000)
        )
    };
    let file = |page: String| {
        let mut more = vec![
            (3, page.into_bytes()),
            (4, stream("", b"/A cs 1 1 scn 9 9 9 9 re f")),
            (13, tint(2)),
        ];
        let space = b"[/DeviceN [/Black /Spot1] /DeviceCMYK 13 0 R]";
        more.extend((20..20 + SPACES).map(|num| (num, space.to_vec())));
        input("1.6", "", "", &format!("{INFO} /Trapped /False"), &more)
    };
    let colorants = |doc: &Document, num: u32| {
        let parsed = doc.get(ObjId::new(num, 0)).unwrap().unwrap();
        let Body::Object(Object::Array(items)) = &parsed.body else {
            panic!("{num} is no array");
        };
        let attributes = items.get(4)?.as_dict().unwrap();
        attributes.get(b"Colorants").unwrap().as_dict().cloned()
    };

    let bytes = file(page(""));
    let mut doc = open(&bytes);
    let next = doc.store().next_id().num;
    let limits = Limits::default();
    let converted = convert(&mut doc, &target(Mode::X4, Policy::Keep), &limits).unwrap();
    assert!(converted.claimable, "{:?}", converted.warnings);
    let of = |num| reference(&colorants(&doc, num).unwrap(), "Spot1");
    let shared = of(20);
    assert!(shared >= next);
    assert!((20..20 + SPACES).all(|num| of(num) == shared));
    let parsed = doc.get(ObjId::new(shared, 0)).unwrap().unwrap();
    let resources = dict(&doc, 3).get(b"Resources").cloned().unwrap();
    let spaces = resources.as_dict().unwrap().get(b"ColorSpace").cloned();
    let found = spaces.unwrap().as_dict().unwrap().get(b"B").cloned();
    assert!(matches!(&parsed.body, Body::Object(object) if Some(object) == found.as_ref()));
    let written = write(&mut doc, &converted, &limits).unwrap();
    let bytes = &written.saved.bytes;
    assert_eq!(verdict(bytes, &X4), Verdict::Conforms);
    assert_eq!(bytes.windows(6).filter(|at| at == b"(Large").count(), 2);

    let mut doc = open(&file(page("null")));
    let converted = convert(&mut doc, &target(Mode::X4, Policy::Keep), &limits).unwrap();
    assert!((20..20 + SPACES).all(|num| colorants(&doc, num).is_none()));
    assert_eq!(notes(&converted, KEPT, "of four elements").len(), 1);
}
