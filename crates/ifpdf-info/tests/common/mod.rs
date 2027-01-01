//! Common to the `ifpdf-info` tests: building a PDF on `ifpdf_cos::testing::Builder`, running
//! `info`, selections from the data.
#![allow(dead_code)]

pub mod painted;
pub mod schema;
pub mod values;

use std::collections::BTreeMap;

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_info::{BoxName, Data, InkData, InkKind, Limits, Pages, Report, ValueKind, info};
use ifpdf_model::{Bytes, Document};

/// Stream: the dictionary `dict` and the data.
pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict} /Length {}>>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Separation with a type 2 function in DeviceCMYK.
pub fn sep(name: &str) -> String {
    format!(
        "[/Separation /{name} /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]"
    )
}

/// Form `/BBox [0 0 100 100]` with resources `resources` (no key if empty).
pub fn form(body: &[u8], resources: &str, extra: &str) -> Vec<u8> {
    let resources = if resources.is_empty() {
        String::new()
    } else {
        format!(" /Resources {resources}")
    };
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100]{resources}{extra}"),
        body,
    )
}

/// Page: content, resources and the other keys of the page dictionary.
#[derive(Clone, Default)]
pub struct Page {
    pub content: Vec<u8>,
    pub resources: String,
    pub extra: String,
}

impl Page {
    pub fn new(content: &[u8], resources: &str) -> Page {
        Page {
            content: content.to_vec(),
            resources: resources.to_string(),
            extra: " /MediaBox [0 0 200 200]".to_string(),
        }
    }

    pub fn extra(mut self, extra: &str) -> Page {
        self.extra = extra.to_string();
        self
    }
}

/// Document: catalog 1, node 2, pages from 3 with two entries each (dictionary, content), the other
/// objects from 100.
#[derive(Clone)]
pub struct Doc {
    pub header: String,
    pub pages: Vec<Page>,
    pub objects: BTreeMap<u32, Vec<u8>>,
    pub catalog: String,
    pub pages_extra: String,
    pub trailer: String,
}

impl Doc {
    pub fn new(pages: Vec<Page>) -> Doc {
        Doc {
            header: "1.7".to_string(),
            pages,
            objects: BTreeMap::new(),
            catalog: String::new(),
            pages_extra: String::new(),
            trailer: String::new(),
        }
    }

    pub fn one(content: &[u8], resources: &str) -> Doc {
        Doc::new(vec![Page::new(content, resources)])
    }

    pub fn obj(mut self, number: u32, body: &[u8]) -> Doc {
        self.objects.insert(number, body.to_vec());
        self
    }

    pub fn catalog(mut self, extra: &str) -> Doc {
        self.catalog = extra.to_string();
        self
    }

    pub fn trailer(mut self, extra: &str) -> Doc {
        self.trailer = extra.to_string();
        self
    }

    pub fn header(mut self, header: &str) -> Doc {
        self.header = header.to_string();
        self
    }

    pub fn pages_extra(mut self, extra: &str) -> Doc {
        self.pages_extra = extra.to_string();
        self
    }

    /// Number of the page dictionary `index` (from 0).
    pub fn page_object(index: usize) -> u32 {
        3 + 2 * index as u32
    }

    /// Object bodies by number.
    pub fn bodies(&self) -> BTreeMap<u32, Vec<u8>> {
        let mut bodies = BTreeMap::new();
        let kids: Vec<String> = (0..self.pages.len())
            .map(|index| format!("{} 0 R", Doc::page_object(index)))
            .collect();
        bodies.insert(
            1,
            format!("<</Type /Catalog /Pages 2 0 R{}>>", self.catalog).into_bytes(),
        );
        bodies.insert(
            2,
            format!(
                "<</Type /Pages /Kids [{}] /Count {}{}>>",
                kids.join(" "),
                self.pages.len(),
                self.pages_extra
            )
            .into_bytes(),
        );
        for (index, page) in self.pages.iter().enumerate() {
            let number = Doc::page_object(index);
            let resources = if page.resources.is_empty() {
                String::new()
            } else {
                format!(" /Resources {}", page.resources)
            };
            bodies.insert(
                number,
                format!(
                    "<</Type /Page /Parent 2 0 R{}{resources} /Contents {} 0 R>>",
                    page.extra,
                    number + 1
                )
                .into_bytes(),
            );
            bodies.insert(number + 1, stream("", &page.content));
        }
        for (number, body) in &self.objects {
            bodies.insert(*number, body.clone());
        }
        bodies
    }

    /// Classic xref table.
    pub fn bytes(&self) -> Vec<u8> {
        let mut builder = Builder::new(&self.header);
        let mut rows = vec![(0, Row::Free(65535))];
        let bodies = self.bodies();
        let size = bodies.keys().max().map_or(1, |max| max + 1);
        for number in 1..size {
            match bodies.get(&number) {
                Some(body) => {
                    let at = builder.obj(number, 0, body);
                    rows.push((number, Row::At(at, 0)));
                }
                None => rows.push((number, Row::Free(0))),
            }
        }
        let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R {}", self.trailer));
        builder.startxref(xref);
        builder.0
    }

    /// An xref stream instead of a table; the trailer is the stream dictionary.
    pub fn stream_bytes(&self) -> Vec<u8> {
        let mut builder = Builder::new(&self.header);
        let mut rows = vec![(0, Row::Free(65535))];
        let bodies = self.bodies();
        let size = bodies.keys().max().map_or(1, |max| max + 1);
        for number in 1..size {
            match bodies.get(&number) {
                Some(body) => {
                    let at = builder.obj(number, 0, body);
                    rows.push((number, Row::At(at, 0)));
                }
                None => rows.push((number, Row::Free(0))),
            }
        }
        let xref = builder.stream(
            size,
            &rows,
            &format!("/Size {} /Root 1 0 R {}", size + 1, self.trailer),
            true,
        );
        builder.startxref(xref);
        builder.0
    }
}

/// ICC profile header (ICC.1:2022 §7.2): version (bytes 8–9), class, space, PCS, `acsp`, bytes
/// 84–99.
pub struct Icc {
    pub version: [u8; 2],
    pub class: [u8; 4],
    pub space: [u8; 4],
    pub pcs: [u8; 4],
    pub id: [u8; 16],
}

impl Icc {
    /// Profile v4.4 `prtr`/`CMYK`/`Lab` with nonzero bytes 84–99.
    pub fn v4() -> Icc {
        Icc {
            version: [4, 0x40],
            class: *b"prtr",
            space: *b"CMYK",
            pcs: *b"Lab ",
            id: *b"0123456789abcdef",
        }
    }

    /// Profile v2.1 `mntr`/`RGB`/`XYZ`, bytes 84–99 are zeros.
    pub fn v2() -> Icc {
        Icc {
            version: [2, 0x10],
            class: *b"mntr",
            space: *b"RGB ",
            pcs: *b"XYZ ",
            id: [0; 16],
        }
    }

    /// Profile bytes: header, tag table in order, tag data one after another; the size field (bytes
    /// 0–3) is the length.
    pub fn bytes(&self, tags: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0u8; 128];
        out[8..10].copy_from_slice(&self.version);
        out[12..16].copy_from_slice(&self.class);
        out[16..20].copy_from_slice(&self.space);
        out[20..24].copy_from_slice(&self.pcs);
        out[36..40].copy_from_slice(b"acsp");
        out[84..100].copy_from_slice(&self.id);
        out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
        let mut offset = 128 + 4 + 12 * tags.len();
        let mut data = Vec::new();
        for (signature, body) in tags {
            out.extend_from_slice(*signature);
            out.extend_from_slice(&(offset as u32).to_be_bytes());
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            data.extend_from_slice(body);
            offset += body.len();
        }
        out.extend_from_slice(&data);
        let size = out.len() as u32;
        out[0..4].copy_from_slice(&size.to_be_bytes());
        out
    }
}

/// Tag `textDescriptionType` (ICC.1:2001-04, Table 68): ASCII with a zero, empty Unicode and
/// ScriptCode.
pub fn desc_tag(text: &[u8]) -> Vec<u8> {
    let mut out = b"desc\0\0\0\0".to_vec();
    out.extend_from_slice(&(text.len() as u32 + 1).to_be_bytes());
    out.extend_from_slice(text);
    out.push(0);
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&[0; 3]);
    out.extend_from_slice(&[0; 67]);
    out
}

/// Tag `multiLocalizedUnicodeType` (ICC.1:2022 §10.15): entries `(language, country, text)`,
/// UTF-16BE strings one after another after the entries.
pub fn mluc_tag(records: &[(&[u8; 2], &[u8; 2], &str)]) -> Vec<u8> {
    let mut out = b"mluc\0\0\0\0".to_vec();
    out.extend_from_slice(&(records.len() as u32).to_be_bytes());
    out.extend_from_slice(&12u32.to_be_bytes());
    let mut offset = 16 + 12 * records.len();
    let mut strings = Vec::new();
    for (language, country, text) in records {
        let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        out.extend_from_slice(*language);
        out.extend_from_slice(*country);
        out.extend_from_slice(&(units.len() as u32).to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        offset += units.len();
        strings.extend_from_slice(&units);
    }
    out.extend_from_slice(&strings);
    out
}

/// XMP `rich()`: `pdfxid:GTS_PDFXVersion` as an element, `pdf:Trapped` as an attribute.
pub const RICH_XMP: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pdfxid="http://www.npes.org/pdfx/ns/id/" xmlns:pdf="http://ns.adobe.com/pdf/1.3/" pdf:Trapped="False"><pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;

/// Output intent profile `rich()`: ICC v4.4 `prtr`/`CMYK`/`Lab`, `mluc` with one entry.
pub fn rich_profile() -> Vec<u8> {
    Icc::v4().bytes(&[(b"desc", mluc_tag(&[(b"en", b"US", "PDF-E CMYK v4")]))])
}

/// Synthetic data with all `data` sections.
pub fn rich() -> Vec<u8> {
    let spot = sep("Spot");
    let resources = format!(
        "<</ColorSpace <</S {spot} /K {black}>> /Font <</F 100 0 R /T 110 0 R>> /XObject <</Im 102 0 R /Fm 104 0 R>> /ExtGState <</G <</ca 0.5 /OP true>>>> /Properties <</L 106 0 R>>>>",
        black = sep("Black")
    );
    let content = b"/S cs 1 scn 0 0 10 10 re f /K cs 1 scn 0 0 5 5 re f /G gs BT /F 12 Tf (a) Tj ET q 10 0 0 10 20 20 cm /Im Do Q /Fm Do /OC /L BDC 0 0 1 rg 0 0 3 3 re f EMC BT /T 1 Tf (a) Tj ET";
    Doc::new(vec![
        Page::new(content, &resources).extra(
            " /MediaBox [0 0 595.276 841.89] /TrimBox [10 10 585.276 831.89] /BleedBox [-5 -5 600.276 846.89] /Rotate 90 /Annots [107 0 R 108 0 R]",
        ),
        Page::new(b"0 g 0 0 10 10 re f", "<<>>"),
        Page::new(b"0 g 0 0 10 10 re f", "<<>>"),
    ])
    .obj(100, b"<</Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Sans /FirstChar 97 /LastChar 97 /Widths [500] /FontDescriptor 101 0 R>>")
    .obj(101, b"<</Type /FontDescriptor /FontName /ABCDEF+Sans /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 109 0 R>>")
    .obj(102, &stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceCMYK /SMask 103 0 R", &[0; 8]))
    .obj(103, &stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray", &[0; 2]))
    .obj(104, &form(b"/I cs 0 sc 0 0 4 4 re f", "<</ColorSpace <</I [/Indexed [/ICCBased 105 0 R] 0 <000000>]>>>>", " /Group <</S /Transparency>>"))
    .obj(105, &stream("/N 3", b"x"))
    .obj(106, b"<</Type /OCG /Name <FEFF041B>>>")
    .obj(107, b"<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AP <</N 111 0 R>>>>")
    .obj(108, b"<</Type /Annot /Subtype /Text /Rect [10 10 20 20] /F 0>>")
    .obj(109, &stream("", b"\x00\x01\x00\x00"))
    .obj(110, b"<</Type /Font /Subtype /Type3 /Name /Glyphs /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 112 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10]>>")
    .obj(111, &form(b"1 0 0 0 k 0 0 10 10 re f", "<<>>", ""))
    .obj(112, &stream("", b"10 0 d0 0 0 10 10 re f"))
    .obj(113, b"<</Title <FEFF0418043D0444043E> /Producer (PDF-E) /Trapped /False /GTS_PDFXVersion (PDF/X-4)>>")
    .obj(114, &stream("/Type /Metadata /Subtype /XML", RICH_XMP.as_bytes()))
    .obj(115, b"<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) /OutputCondition (Coated) /RegistryName (http://www.color.org) /Info (Coated FOGRA39) /DestOutputProfileRef <</ProfileName (ISO Coated v2) /URLs [(http://www.color.org/)]>> /DestOutputProfile 116 0 R>>")
    .obj(116, &stream("/N 4", &rich_profile()))
    .catalog(" /Version /1.7 /Metadata 114 0 R /OutputIntents [115 0 R] /OCProperties <</OCGs [106 0 R] /D <</OFF [106 0 R]>> /Configs [<</Name (Alt) /BaseState /OFF>>]>>")
    .trailer("/Info 113 0 R /ID [<0102> <0304>]")
    .header("1.6")
    .bytes()
}

/// Page 2 of 3 has an RGB fill, then a form `/Fm` with a broken Flate stream; pages 1 and 3 have
/// no RGB. The form is decompressed at run time, after the fill: a broken part of `/Contents`
/// would have dropped the page before the first operator.
pub fn broken_second_page() -> Vec<u8> {
    let mut pages = vec![Page::new(b"0 0 10 10 re f", "<<>>"); 3];
    pages[1] = Page::new(
        b"1 0 0 rg 0 0 5 5 re f /Fm Do",
        "<</XObject <</Fm 101 0 R>>>>",
    );
    Doc::new(pages)
        .obj(
            101,
            &stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Filter /FlateDecode",
                b"\x78\x9c\xff\xff\xff\xff",
            ),
        )
        .bytes()
}

/// `/Title` of the file [`raw_strings`]: `a`, ESC, `b`, DEL, `c`, CSI U+009B, `d`, U+202E, `e`,
/// U+2028, `f`.
pub const RAW_TITLE: &str = "a\u{1b}b\u{7f}c\u{9b}d\u{202e}e\u{2028}f";

/// Spot ink name of the file [`raw_strings`]: `/A#c2#9bB`.
pub const RAW_INK: &str = "A\u{9b}B";

/// Strings with control characters and a direction mark: `/Info /Title` in UTF-8 with a BOM
/// (ESC survives only this way: in PDFDocEncoding 0x1B is U+02D9, in UTF-16BE U+001B is a
/// language tag) and the spot ink `/A#c2#9bB`.
pub fn raw_strings() -> Vec<u8> {
    Doc::one(
        b"/S cs 1 scn 0 0 10 10 re f",
        &format!("<</ColorSpace <</S {}>>>>", sep("A#c2#9bB")),
    )
    .obj(100, b"<</Title <EFBBBF611B627F63C29B64E280AE65E280A866>>>")
    .trailer("/Info 100 0 R")
    .bytes()
}

/// Encrypted file: `/Encrypt` in the trailer.
pub fn encrypted() -> Vec<u8> {
    Doc::one(b"", "<<>>")
        .obj(
            100,
            b"<</Filter /Standard /V 1 /R 2 /O <00> /U <00> /P -4>>",
        )
        .trailer("/Encrypt 100 0 R")
        .bytes()
}

/// A broken xref table that the parser does not repair.
pub fn broken_xref() -> Vec<u8> {
    let mut broken = Doc::one(b"", "<<>>").bytes();
    let at = ifpdf_cos::testing::position(&broken, b"xref\n").expect("xref");
    broken.truncate(at);
    broken.extend_from_slice(b"xref\ngarbage\ntrailer\n<<>>\nstartxref\n0\n%%EOF\n");
    broken
}

pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &ifpdf_model::Limits::default())
        .expect("the file opens")
}

/// Report; the data of every test report passes the schema (A4).
pub fn report_with(bytes: &[u8], limits: &Limits) -> Report {
    let doc = open(bytes);
    let report = info(&doc, limits).expect("info without a refusal");
    schema::check(&report.data);
    report
}

pub fn report(bytes: &[u8]) -> Report {
    report_with(bytes, &Limits::default())
}

pub fn data(bytes: &[u8]) -> Data {
    report(bytes).data
}

/// Invariants of `page_count` and `unread`: `page_count` is the sum of the lengths of the
/// groups `pages[].numbers`; `unread` is the union of the groups of records with `error`,
/// ascending.
pub fn invariants(data: &Data) {
    let length = |groups: &Pages| -> u64 {
        groups
            .iter()
            .map(|[first, last]| u64::from(last - first) + 1)
            .sum()
    };
    let total: u64 = data.pages.iter().map(|page| length(&page.numbers)).sum();
    assert_eq!(
        u64::from(data.page_count),
        total,
        "page_count = the sum of groups"
    );
    let mut numbers: Vec<u32> = data
        .pages
        .iter()
        .filter(|page| page.error.is_some())
        .flat_map(|page| page.numbers.iter().flat_map(|&[first, last]| first..=last))
        .collect();
    numbers.sort_unstable();
    let mut expected = Pages::new();
    for number in numbers {
        match expected.last_mut() {
            Some([_, last]) if last.checked_add(1) == Some(number) => *last = number,
            _ => expected.push([number, number]),
        }
    }
    assert_eq!(data.unread, expected, "unread = entries with error");
    // `declared` — MediaBox and the non-empty fields of `declared_boxes` in the order of kinds.
    //
    for page in &data.pages {
        match (&page.declared, &page.declared_boxes) {
            (Some(declared), Some(own)) => {
                let mut expected = vec![BoxName::MediaBox];
                for (name, rect) in [
                    (BoxName::CropBox, own.crop),
                    (BoxName::BleedBox, own.bleed),
                    (BoxName::TrimBox, own.trim),
                    (BoxName::ArtBox, own.art),
                ] {
                    if rect.is_some() {
                        expected.push(name);
                    }
                }
                assert_eq!(declared, &expected, "declared = declared_boxes");
            }
            (None, None) => {}
            other => panic!("declared and declared_boxes — together: {other:?}"),
        }
    }
    for key in data.document_info.keys() {
        let kind = data.document_info_kinds.get(key);
        assert!(
            matches!(kind, Some(ValueKind::String | ValueKind::Name)),
            "document_info {key}: {kind:?}"
        );
    }
    // Each profile of drawing has the `ICCBased` entry of `color_spaces` with its components,
    // whose contexts and pages include its own. The groups of `pages` are maximal, so a group of
    // a profile lies in one group of the space.
    for profile in &data.profiles {
        let space = data
            .color_spaces
            .iter()
            .find(|space| space.family == "ICCBased" && space.components == profile.components)
            .unwrap_or_else(|| panic!("no ICCBased {} for {profile:?}", profile.components));
        assert!(
            profile
                .contexts
                .iter()
                .all(|context| space.contexts.contains(context)),
            "contexts of {profile:?} in {space:?}"
        );
        assert!(
            profile.pages.iter().all(|&[first, last]| space
                .pages
                .iter()
                .any(|&[from, to]| from <= first && last <= to)),
            "pages of {profile:?} in {space:?}"
        );
    }
    let metadata = &data.metadata;
    assert!(!metadata.read || data.xmp, "metadata.read ⇒ xmp");
    assert!(
        metadata.read || (metadata.gts_pdfx_version.is_none() && metadata.trapped.is_none()),
        "not read — no values"
    );
}

/// Ink record by kind and name.
pub fn ink<'a>(data: &'a Data, kind: InkKind, name: &str) -> Option<&'a InkData> {
    data.inks
        .iter()
        .find(|ink| ink.kind == kind && ink.name == name)
}

/// Drawing spaces as the strings 'family components [contexts]'.
pub fn spaces(data: &Data) -> Vec<String> {
    data.color_spaces
        .iter()
        .map(|space| {
            let contexts: Vec<String> = space
                .contexts
                .iter()
                .map(|context| format!("{context:?}").to_lowercase())
                .collect();
            format!(
                "{} {} [{}]",
                space.family,
                space.components,
                contexts.join(", ")
            )
        })
        .collect()
}

/// Note codes.
pub fn codes(report: &Report) -> Vec<String> {
    report
        .notes
        .iter()
        .map(|note| note.code.to_string())
        .collect()
}

/// Flags of the first record of a page.
pub fn features(data: &Data) -> Vec<String> {
    data.pages
        .first()
        .and_then(|page| page.features.clone())
        .unwrap_or_default()
}

/// `inks` of the first page by the interpreter: plates, dropped.
pub fn interpreter_inks(bytes: &[u8], number: usize) -> (Vec<String>, Vec<String>, bool) {
    let doc = open(bytes);
    let it = ifpdf_content::Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("layers")
        .value;
    let page = doc.page(number).expect("page").expect("page");
    let outcome = it.inks(&page).expect("inks");
    let names = |list: &[ifpdf_model::Name]| {
        list.iter()
            .map(|name| ifpdf_info::name(name.as_bytes()))
            .collect::<Vec<_>>()
    };
    (
        names(&outcome.inks.spots),
        names(&outcome.inks.dropped),
        outcome.inks.all,
    )
}

/// Check of the link between inks and plates on a one-page file: `plates` and `dropped` equal
/// `inks` of the interpreter, `painted` ⊆ `plates` ∪ `dropped` for `spot` and `all`.
pub fn check_plates(bytes: &[u8]) {
    let data = data(bytes);
    let (spots, dropped, all) = interpreter_inks(bytes, 1);
    let mut plates: Vec<String> = data
        .inks
        .iter()
        .filter(|ink| ink.kind == InkKind::Spot && ink.plates.is_some())
        .map(|ink| ink.name.clone())
        .collect();
    let mut expected = spots.clone();
    plates.sort();
    expected.sort();
    assert_eq!(plates, expected, "plates = the plates of inks");
    let mut found_dropped: Vec<String> = data
        .inks
        .iter()
        .filter(|ink| ink.dropped.is_some())
        .map(|ink| ink.name.clone())
        .collect();
    let mut expected_dropped = dropped.clone();
    found_dropped.sort();
    expected_dropped.sort();
    assert_eq!(
        found_dropped, expected_dropped,
        "dropped = the drop of inks"
    );
    assert_eq!(
        ink(&data, InkKind::All, "All").is_some_and(|ink| ink.plates.is_some()),
        all,
        "All = inks.all"
    );
    for ink in &data.inks {
        if ink.kind == InkKind::Process {
            assert!(ink.plates.is_none() && ink.dropped.is_none());
            continue;
        }
        if ink.painted.is_some() {
            assert!(
                ink.plates.is_some() || ink.dropped.is_some(),
                "painted ⊆ plates ∪ dropped: {}",
                ink.name
            );
        }
    }
}
