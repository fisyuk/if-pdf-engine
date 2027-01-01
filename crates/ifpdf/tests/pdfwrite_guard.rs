//! `pdfwrite` and the PDF/X claims guard: maintenance dates, dropping claims that cannot be
//! checked or maintained, `%d`, merge, help, policy and output on a toy set. The synthetics —
//! `common::raw_pdf` with `/Info` in the trailer.

mod common;

use std::ffi::OsString;
use std::path::Path;
use std::time::Instant;

use common::{open, raw_pdf, raws, stream};
use ifpdf::pdfwrite::guard::{self, Watch};
use ifpdf::{GsEnv, run};
use ifpdf_conform::testing::toy::DONE;
use ifpdf_conform::{
    Claim, Collector, Date, Edit, Error, Identified, Limits, Part, Rule, RuleSet, Scope,
};
use ifpdf_model::filter::Work;
use ifpdf_model::{Batch, Body, Document, ErrorKind, Name, ObjId, Object, Put, SaveOptions};

/// The outcome of an in-process run.
struct Ran {
    code: i32,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite …` in process; `{d}` in the arguments is the test folder.
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    device(d, "pdfwrite", args)
}

/// [`pdfwrite`] with another device.
fn device(d: &Path, name: &str, args: &[&str]) -> Ran {
    let dir = d.to_str().expect("UTF-8 path");
    let mut all: Vec<OsString> = vec!["-q".into(), format!("-sDEVICE={name}").into()];
    all.extend(args.iter().map(|a| OsString::from(a.replace("{d}", dir))));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn write(d: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(d.join(name), bytes).expect("synthetics");
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// `conform.` lines in stderr.
fn conform_lines(err: &str) -> Vec<&str> {
    err.lines().filter(|l| l.contains("conform.")).collect()
}

/// Exactly one `conform.` line: `Warning: conform.dropped: <input>: …` with `code`.
fn one_dropped(ran: &Ran, input: &str, code: &str) {
    let lines = conform_lines(&ran.err);
    assert_eq!(lines.len(), 1, "{}", ran.err);
    let prefix = format!("Warning: conform.dropped: {input}: ");
    assert!(lines[0].starts_with(&prefix), "{}", lines[0]);
    assert!(lines[0].contains(code), "{}", lines[0]);
}

// --- Synthetics ---

/// The XMP packet: the claim `pdfxid` (if `claim`), the dates `dates` (CreateDate, ModifyDate,
/// MetadataDate) and `xmpMM:DocumentID`.
fn packet(claim: bool, dates: Option<[&str; 3]>) -> String {
    let mut props = String::new();
    if claim {
        props.push_str("<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>\n");
    }
    if let Some([create, modify, metadata]) = dates {
        props.push_str(&format!(
            "<xmp:CreateDate>{create}</xmp:CreateDate>\n<xmp:ModifyDate>{modify}</xmp:ModifyDate>\n\
             <xmp:MetadataDate>{metadata}</xmp:MetadataDate>\n"
        ));
    }
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
         xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\" \
         xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\">\n{props}\
         <xmpMM:DocumentID>uuid:11111111-2222-3333-4444-555555555555</xmpMM:DocumentID>\n\
         </rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>"
    )
}

/// Dates of the X4 base: the latest is 2020-01-02T10:00:00Z.
const DATES: [&str; 3] = [
    "2020-01-01T10:00:00Z",
    "2020-01-02T10:00:00Z",
    "2020-01-02T10:00:00Z",
];
const INFO_DATES: &str = "/CreationDate (D:20200101100000Z) /ModDate (D:20200102100000Z)";

/// Check inputs: `/Info` (without `<< >>`), the `/Metadata` object (body) or none, the intent.
struct Input {
    info: String,
    metadata: Option<String>,
    intent: bool,
    pages: usize,
    header: &'static str,
    /// Rectangles painted per page (1 in the bases).
    ops: usize,
}

impl Input {
    /// The X4 base: two pages with `TrimBox`, XMP with a claim and dates, `/Info` with `Title` and
    /// dates, the intent `/S /GTS_PDFX`, one unreachable object.
    fn x4() -> Input {
        Input {
            info: format!("/Title (X4) {INFO_DATES}"),
            metadata: Some(stream(
                "/Type /Metadata /Subtype /XML",
                &packet(true, Some(DATES)),
            )),
            intent: true,
            pages: 2,
            header: "%PDF-1.7",
            ops: 1,
        }
    }

    /// X-1a:2003 in `/Info` (ISO 15930-4 §6.7), without XMP, `/Info` dates as in X4.
    fn x1a() -> Input {
        Input {
            info: format!(
                "/Title (X1a) {INFO_DATES} /GTS_PDFXVersion (PDF/X-1a:2003) \
                 /GTS_PDFXConformance (PDF/X-1a:2003)"
            ),
            metadata: None,
            ..Input::x4()
        }
    }

    /// `plain.pdf`: one page with `TrimBox`, without XMP, without a claim and an intent.
    fn plain() -> Input {
        Input {
            info: "/ModDate (D:20190101000000Z)".to_string(),
            metadata: None,
            intent: false,
            pages: 1,
            header: "%PDF-1.7",
            ops: 1,
        }
    }

    fn bytes(&self) -> Vec<u8> {
        // 1 catalog, 2 tree, 3 /Info, 4 intent, 5 /Metadata, 6 unreachable, then —
        // the pages and their content.
        let mut objs = vec![
            String::new(),
            String::new(),
            format!("<< {} >>", self.info),
            "<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (FOGRA39) \
             /RegistryName (http://www.color.org) /Info (Offset) >>"
                .to_string(),
            self.metadata.clone().unwrap_or_else(|| "null".to_string()),
            "<< /Unreachable true >>".to_string(),
        ];
        let mut kids = Vec::new();
        for page in 0..self.pages {
            let n = objs.len() + 1;
            objs.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /TrimBox [10 10 190 190] \
                 /Contents {} 0 R /Resources << >> >>",
                n + 1
            ));
            objs.push(stream(
                "",
                &format!(
                    "0 0 0 1 k{}",
                    format!(" {} 10 50 50 re f", 10 + page).repeat(self.ops)
                ),
            ));
            kids.push(format!("{n} 0 R"));
        }
        let mut catalog = "<< /Type /Catalog /Pages 2 0 R".to_string();
        if self.metadata.is_some() {
            catalog.push_str(" /Metadata 5 0 R");
        }
        if self.intent {
            catalog.push_str(" /OutputIntents [4 0 R]");
        }
        objs[0] = catalog + " >>";
        objs[1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            kids.len()
        );
        let mut pdf = raw_pdf(&objs);
        // `/Info` goes to the trailer; the header is a `header` of the same length: the offsets do
        // not change.
        let at = find(&pdf, b"/Root 1 0 R >>").expect("trailer");
        pdf.splice(at..at + 14, b"/Root 1 0 R /Info 3 0 R >>".iter().copied());
        assert_eq!(self.header.len(), 8);
        pdf.splice(0..8, self.header.bytes());
        pdf
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

// --- Reading the output ---

/// The maintenance date d = `after_data` of the X4 base and its bytes.
fn stamp() -> Date {
    Date::new(2020, 1, 2, 10, 0, 1, Some(0)).unwrap()
}

fn d_pdf() -> Option<Object> {
    Some(Object::Str(stamp().pdf().unwrap()))
}

fn info(bytes: &[u8], key: &str) -> Option<Object> {
    open(bytes)
        .info()
        .and_then(|i| i.get(key.as_bytes()).cloned())
}

/// The decompressed XMP packet of the catalog; none — `None`.
fn xmp_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let doc = open(bytes);
    let id = doc.catalog().get(b"Metadata")?.as_ref_id()?;
    let parsed = doc.get(id).unwrap()?;
    let Body::Stream(s) = &parsed.body else {
        return None;
    };
    let budget = ifpdf_xmp::XMP_BUDGET;
    let mut out = Vec::new();
    doc.decode(s, budget, &mut Work::new(budget), |b| {
        out.extend_from_slice(b)
    })
    .unwrap();
    Some(out)
}

/// Values of the property `prefix:name` of the packet (plain text only).
fn xmp(bytes: &[u8], uri: &str, name: &str) -> Vec<String> {
    let Some(raw) = xmp_bytes(bytes) else {
        return Vec::new();
    };
    let Ok(packet) = ifpdf_xmp::parse(&raw) else {
        return Vec::new();
    };
    packet
        .properties()
        .iter()
        .filter(|p| p.uri == uri && p.name == name)
        .map(|p| match &p.value {
            ifpdf_xmp::Value::Text(t) => t.clone(),
            other => format!("{other:?}"),
        })
        .collect()
}

const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const PDFXID: &str = "http://www.npes.org/pdfx/ns/id/";

/// PDF/X claims of the file: the part names.
fn claims(bytes: &[u8]) -> Vec<&'static str> {
    ifpdf_pdfx::SET
        .identify(&open(bytes), &Limits::default())
        .unwrap()
        .claims
        .iter()
        .map(|c| c.part.name)
        .collect()
}

/// 'No claims' (the preamble of 'Checks'): `identify` is empty, there are no `/Info GTS_*` keys and
/// no property `pdfxid:GTS_PDFXVersion`; the intent `/S /GTS_PDFX` is in place if it was in the
/// input.
fn no_claims(out: &[u8], intent: bool) {
    assert!(claims(out).is_empty(), "{:?}", claims(out));
    assert_eq!(info(out, "GTS_PDFXVersion"), None);
    assert_eq!(info(out, "GTS_PDFXConformance"), None);
    assert!(xmp(out, PDFXID, "GTS_PDFXVersion").is_empty());
    if intent {
        let doc = open(out);
        let intents = doc.catalog().get(b"OutputIntents").cloned();
        let Some(Object::Array(items)) = intents else {
            panic!("no intent");
        };
        let id = items[0].as_ref_id().unwrap();
        let parsed = doc.get(id).unwrap().unwrap();
        let Body::Object(Object::Dict(dict)) = &parsed.body else {
            panic!("the intent is not a dictionary");
        };
        assert_eq!(dict.get(b"S"), Some(&Object::Name(Name::new("GTS_PDFX"))));
    }
}

/// The test folder with inputs.
fn setup(name: &str, inputs: &[(&str, Vec<u8>)]) -> std::path::PathBuf {
    let d = common::dir(&format!("p2v_{name}"));
    for (file, bytes) in inputs {
        write(&d, file, bytes);
    }
    d
}

// --- Checks ---

/// Check 1: A copy of X4 without keys — the bytes of `Document::open` + `save(default)`.
#[test]
fn copy_is_plain_save() {
    let input = Input::x4().bytes();
    let d = setup("copy", &[("x4.pdf", input.clone())]);
    let ran = pdfwrite(&d, &["-o", "{d}/out.pdf", "{d}/x4.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let expected = open(&input).save(&SaveOptions::default()).unwrap().bytes;
    assert!(read(&d, "out.pdf") == expected.as_ref());
}

/// Check 2: X4, page 1 selected: the claim is in place, `ModDate`, `xmp:ModifyDate`,
/// `xmp:MetadataDate` = d; `CreationDate`, `xmp:CreateDate`, `Title` — the input's.
#[test]
fn selection_keeps_claim_and_dates() {
    let input = Input::x4().bytes();
    let d = setup("select", &[("x4.pdf", input.clone())]);
    let ran = pdfwrite(
        &d,
        &[
            "-dFirstPage=1",
            "-dLastPage=1",
            "-o",
            "{d}/out.pdf",
            "{d}/x4.pdf",
        ],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "out.pdf");
    assert_eq!(open(&out).page_count(), 1);
    assert_eq!(claims(&out), ["PDF/X-4"]);
    assert_eq!(info(&out, "ModDate"), d_pdf());
    assert_eq!(xmp(&out, XMP, "ModifyDate"), [stamp().xmp().unwrap()]);
    assert_eq!(xmp(&out, XMP, "MetadataDate"), [stamp().xmp().unwrap()]);
    for key in ["CreationDate", "Title"] {
        assert_eq!(info(&out, key), info(&input, key), "{key}");
    }
    assert_eq!(xmp(&out, XMP, "CreateDate"), xmp(&input, XMP, "CreateDate"));
    assert!(conform_lines(&ran.err).is_empty(), "{}", ran.err);
}

/// Check 3: X-1a:2003 in `/Info`, page 2 selected — `ModDate` = d, the claim is in place (T31, the
/// old parts).
#[test]
fn old_part_in_info() {
    let d = setup("x1a", &[("x1a.pdf", Input::x1a().bytes())]);
    let ran = pdfwrite(
        &d,
        &[
            "-dFirstPage=2",
            "-dLastPage=2",
            "-o",
            "{d}/out.pdf",
            "{d}/x1a.pdf",
        ],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "out.pdf");
    assert_eq!(info(&out, "ModDate"), d_pdf());
    assert_eq!(claims(&out), ["PDF/X-1a:2003"]);
}

/// Check 4: Without a claim, page 1 selected: `ModDate` and the XMP packet — the input's.
#[test]
fn no_claim_no_dates() {
    let input = Input {
        metadata: Some(stream(
            "/Type /Metadata /Subtype /XML",
            &packet(false, Some(DATES)),
        )),
        ..Input::x4()
    }
    .bytes();
    let d = setup("noclaim", &[("in.pdf", input.clone())]);
    let ran = pdfwrite(
        &d,
        &[
            "-dFirstPage=1",
            "-dLastPage=1",
            "-o",
            "{d}/out.pdf",
            "{d}/in.pdf",
        ],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "out.pdf");
    assert_eq!(info(&out, "ModDate"), info(&input, "ModDate"));
    assert_eq!(xmp_bytes(&out), xmp_bytes(&input));
}

/// X4 without dates in `/Info` and XMP.
fn x4_undated() -> Input {
    Input {
        info: "/Title (X4)".to_string(),
        metadata: Some(stream("/Type /Metadata /Subtype /XML", &packet(true, None))),
        ..Input::x4()
    }
}

/// Check 5: `%d`: each file has the date of its input; without dates — one line per run.
#[test]
fn per_page_files() {
    let later = Input {
        info: "/Title (X4) /CreationDate (D:20200102100000Z) /ModDate (D:20200103100000Z)"
            .to_string(),
        metadata: Some(stream(
            "/Type /Metadata /Subtype /XML",
            &packet(
                true,
                Some([
                    "2020-01-02T10:00:00Z",
                    "2020-01-03T10:00:00Z",
                    "2020-01-03T10:00:00Z",
                ]),
            ),
        )),
        ..Input::x4()
    };
    let d = setup(
        "pages",
        &[
            ("x4.pdf", Input::x4().bytes()),
            ("x4b.pdf", later.bytes()),
            ("undated.pdf", x4_undated().bytes()),
        ],
    );
    let ran = pdfwrite(&d, &["-o", "{d}/a%d.pdf", "{d}/x4.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    for n in 1..=2 {
        let file = read(&d, &format!("a{n}.pdf"));
        assert_eq!(info(&file, "ModDate"), d_pdf());
        // One guard holds for every file of the input.
        assert_eq!(claims(&file), ["PDF/X-4"]);
        let list = format!("-sPageList={n}");
        let one = pdfwrite(&d, &["-o", "{d}/one.pdf", &list, "{d}/x4.pdf"]);
        assert_eq!(one.code, 0, "{}", one.err);
        assert!(read(&d, "one.pdf") == file, "page {n}");
    }
    let ran = pdfwrite(&d, &["-o", "{d}/b%d.pdf", "{d}/x4.pdf", "{d}/x4b.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let b = Date::new(2020, 1, 3, 10, 0, 1, Some(0))
        .unwrap()
        .pdf()
        .unwrap();
    for (n, date) in [
        (1, d_pdf()),
        (2, d_pdf()),
        (3, Some(Object::Str(b.clone()))),
        (4, Some(Object::Str(b))),
    ] {
        assert_eq!(
            info(&read(&d, &format!("b{n}.pdf")), "ModDate"),
            date,
            "b{n}"
        );
    }
    let ran = pdfwrite(&d, &["-o", "{d}/c%d.pdf", "{d}/undated.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    for n in 1..=2 {
        no_claims(&read(&d, &format!("c{n}.pdf")), true);
    }
    one_dropped(
        &ran,
        &format!("{}/undated.pdf", d.display()),
        "conform.date",
    );
}

/// `%d` checks each input once: a many-page X-4 against its twin without the claim. The guard adds
/// one full check of the input and a check of each one-page output, a cost per page like the write
/// itself; a full check of the input per page would add `PAGES` full checks, quadratic in pages.
/// The twin costs little since an input is opened once for all its files, so the ratio is that of
/// a check of a page to its write. Measured under load (debug build): 5 to 41 with one check per
/// input, 22 in the quietest pair, 119 to 484 with one per page; the bound 60 sits between. A time
/// ratio, not seconds: it holds under any load that slows both runs alike. A burst of load that
/// hits only the guarded run does not, so the pair (twin, claimed) is measured up to three times
/// and the first pair under the bound ends the test.
///
#[test]
fn per_page_guard_checks_each_input_once() {
    const PAGES: usize = 100;
    const OPS: usize = 500;
    let claimed = Input {
        pages: PAGES,
        ops: OPS,
        ..Input::x4()
    };
    let twin = Input {
        metadata: Some(stream(
            "/Type /Metadata /Subtype /XML",
            &packet(false, Some(DATES)),
        )),
        pages: PAGES,
        ops: OPS,
        ..Input::x4()
    };
    let d = setup(
        "dd7",
        &[("x4.pdf", claimed.bytes()), ("twin.pdf", twin.bytes())],
    );
    let time = |input: &str, out: &str| {
        let at = Instant::now();
        let ran = pdfwrite(&d, &["-o", &format!("{{d}}/{out}%d.pdf"), input]);
        assert_eq!(ran.code, 0, "{}", ran.err);
        at.elapsed()
    };
    let mut pairs = Vec::new();
    for _ in 0..3 {
        let plain = time("{d}/twin.pdf", "t");
        let guarded = time("{d}/x4.pdf", "g");
        assert_eq!(claims(&read(&d, &format!("g{PAGES}.pdf"))), ["PDF/X-4"]);
        no_claims(&read(&d, &format!("t{PAGES}.pdf")), true);
        pairs.push((guarded, plain));
        if guarded < plain * 60 {
            return;
        }
    }
    panic!("%d over {PAGES} pages, every pair (guarded, without the claim) over 60: {pairs:?}");
}

/// Check 6: Merge: the claim and dates — from the first part.
#[test]
fn merge_follows_first_input() {
    let plain = Input::plain().bytes();
    let d = setup(
        "merge",
        &[
            ("x4.pdf", Input::x4().bytes()),
            ("plain.pdf", plain.clone()),
        ],
    );
    let ran = pdfwrite(&d, &["-o", "{d}/a.pdf", "{d}/x4.pdf", "{d}/plain.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "a.pdf");
    assert_eq!(open(&out).page_count(), 3);
    assert_eq!(claims(&out), ["PDF/X-4"]);
    assert_eq!(info(&out, "ModDate"), d_pdf());
    assert_eq!(xmp(&out, XMP, "ModifyDate"), [stamp().xmp().unwrap()]);
    let ran = pdfwrite(&d, &["-o", "{d}/b.pdf", "{d}/plain.pdf", "{d}/x4.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "b.pdf");
    no_claims(&out, false);
    assert_eq!(info(&out, "ModDate"), info(&plain, "ModDate"));
}

/// Checks 7, 8: No dates or a date that does not parse: the file is written without claims, one
/// line `conform.dropped` with `conform.date`; without a claim — no `conform.` lines.
#[test]
fn undated_claim_is_dropped() {
    let garbage = Input {
        info: "/Title (X4) /CreationDate (D:20200101100000Z) /ModDate (garbage)".to_string(),
        ..Input::x4()
    };
    let unclaimed = Input {
        metadata: Some(stream(
            "/Type /Metadata /Subtype /XML",
            &packet(false, None),
        )),
        ..x4_undated()
    };
    let version = "<pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion>\n";
    let twice = Input {
        metadata: Some(stream(
            "/Type /Metadata /Subtype /XML",
            &packet(true, None).replace(
                version,
                &(version.to_owned() + &version.replace("X-4", "X-4p")),
            ),
        )),
        ..x4_undated()
    };
    let d = setup(
        "undated",
        &[
            ("undated.pdf", x4_undated().bytes()),
            ("garbage.pdf", garbage.bytes()),
            ("unclaimed.pdf", unclaimed.bytes()),
            ("twice.pdf", twice.bytes()),
        ],
    );
    let runs: [(&str, &[&str]); 3] = [
        ("undated.pdf", &[]),
        ("undated.pdf", &["-dFirstPage=1", "-dLastPage=1"]),
        ("garbage.pdf", &["-dFirstPage=1", "-dLastPage=1"]),
    ];
    for (name, keys) in runs {
        let input = format!("{}/{name}", d.display());
        let mut args = keys.to_vec();
        args.extend(["-o", "{d}/out.pdf", &input]);
        let ran = pdfwrite(&d, &args);
        assert_eq!(ran.code, 0, "{name} {keys:?}: {}", ran.err);
        no_claims(&read(&d, "out.pdf"), true);
        one_dropped(&ran, &input, "conform.date");
    }
    // Two versions in the packet are two claims, both dropped at once.
    let ran = pdfwrite(&d, &["-dLastPage=1", "-o", "{d}/out.pdf", "{d}/twice.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    no_claims(&read(&d, "out.pdf"), true);
    let lines = conform_lines(&ran.err);
    assert_eq!(lines.len(), 2, "{}", ran.err);
    for (line, part) in lines.iter().zip(["PDF/X-4", "PDF/X-4p"]) {
        assert!(line.contains(&format!("claim {part} dropped")), "{line}");
    }
    for keys in [&[][..], &["-dFirstPage=1", "-dLastPage=1"][..]] {
        let mut args = keys.to_vec();
        args.extend(["-o", "{d}/out.pdf", "{d}/unclaimed.pdf"]);
        let ran = pdfwrite(&d, &args);
        assert_eq!(ran.code, 0, "{}", ran.err);
        assert!(conform_lines(&ran.err).is_empty(), "{}", ran.err);
    }
}

/// Checks 8b, 8v: X-1a:2003 in `/Info`, `/Metadata` is not readable: a stream that is not XML
/// (copy, `after_data` — `conform.date`) and a reference to a dictionary (page 1 selected,
/// maintenance — `pdfx.maintain`, (s′)). Code 0, no claims, the `/Metadata` object — the bytes of
/// the input.
#[test]
fn unreadable_metadata_claim_is_dropped() {
    let cases: [(&str, String, &[&str], &str); 2] = [
        (
            "notxml.pdf",
            stream("/Type /Metadata /Subtype /XML", "not xml at all"),
            &[],
            "conform.date",
        ),
        (
            "dict.pdf",
            "<< /Type /Metadata /Subtype /XML >>".to_string(),
            &["-dFirstPage=1", "-dLastPage=1"],
            "pdfx.maintain",
        ),
    ];
    for (name, metadata, keys, code) in cases {
        let input = Input {
            metadata: Some(metadata),
            ..Input::x1a()
        }
        .bytes();
        let d = setup(&format!("unread_{name}"), &[(name, input.clone())]);
        let path = format!("{}/{name}", d.display());
        let mut args = keys.to_vec();
        args.extend(["-o", "{d}/out.pdf", &path]);
        let ran = pdfwrite(&d, &args);
        assert_eq!(ran.code, 0, "{name}: {}", ran.err);
        let out = read(&d, "out.pdf");
        no_claims(&out, true);
        assert_eq!(raws(&out).get(&5), raws(&input).get(&5), "{name}");
        one_dropped(&ran, &path, code);
    }
}

/// Check 9: Help — the line on PDF/X dates and claims.
#[test]
fn help_names_dates() {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let args: Vec<OsString> = vec!["-h".into()];
    run(
        &args,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    let text = String::from_utf8_lossy(&out);
    assert!(
        text.lines()
            .any(|l| l.contains("PDF/X") && l.contains("ModDate")),
        "{text}"
    );
}

// --- 10. Policy and output: a toy set ---

/// A wrapper over `DONE`: `Err` of `identify` at `/FailId`, of `run` (code `pdf.*`) at
/// `/FailRun`, of `maintain` at `/FailKeep`; `drop_claim` at `/FailDrop` removes only
/// the flag, leaves the claim (a repeated call removes it).
struct Faulty;

static FAULTY: Faulty = Faulty;

fn flag(doc: &Document, key: &str) -> bool {
    doc.info().is_some_and(|i| i.get(key.as_bytes()).is_some())
}

/// `/Info` in the transaction, if it holds `key`.
fn batch_flag(batch: &Batch<'_>, key: &str) -> Option<ObjId> {
    let id = batch
        .store()
        .trailer()
        .get(b"Info")
        .and_then(Object::as_ref_id)?;
    match batch.get(id) {
        Ok(Some(parsed)) => matches!(
            &parsed.body,
            Body::Object(Object::Dict(dict)) if dict.get(key.as_bytes()).is_some()
        )
        .then_some(id),
        _ => None,
    }
}

impl RuleSet for Faulty {
    fn set(&self) -> &'static str {
        DONE.set()
    }
    fn parts(&self) -> &'static [&'static Part] {
        DONE.parts()
    }
    fn rules(&self) -> Vec<&'static Rule> {
        DONE.rules()
    }
    fn claims(&self, doc: &Document, limits: &Limits) -> Result<Vec<Claim>, Error> {
        DONE.claims(doc, limits)
    }
    fn identify(&self, doc: &Document, limits: &Limits) -> Result<Identified, Error> {
        if flag(doc, "FailId") {
            return Err(Error::new("toy.fail_id", "identification does not run"));
        }
        DONE.identify(doc, limits)
    }
    fn run(
        &self,
        doc: &Document,
        part: &'static Part,
        scopes: &[Scope],
        limits: &Limits,
        out: &mut Collector,
    ) -> Result<(), Error> {
        if flag(doc, "FailRun") {
            return Err(ifpdf_model::Error::new(ErrorKind::Malformed, "объект не читается").into());
        }
        DONE.run(doc, part, scopes, limits, out)
    }
    fn maintain(
        &self,
        batch: &mut Batch<'_>,
        claim: &Claim,
        edit: Edit,
        date: &Date,
    ) -> Result<(), Error> {
        if batch_flag(batch, "FailKeep").is_some() {
            return Err(Error::new("toy.fail_keep", "maintenance does not run"));
        }
        DONE.maintain(batch, claim, edit, date)
    }
    fn drop_claim(&self, batch: &mut Batch<'_>, claim: &Claim) -> Result<(), Error> {
        if let Some(id) = batch_flag(batch, "FailDrop") {
            return Ok(batch.edit(id, |put| {
                if let Put::Object(Object::Dict(info)) = put {
                    info.remove(b"FailDrop");
                }
                Ok(())
            })?);
        }
        DONE.drop_claim(batch, claim)
    }
}

/// A document with `/Info` `info` (an indirect dictionary).
fn toy_doc(info: &str) -> Document {
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [4 0 R] /Count 1 >>".to_string(),
        format!("<< {info} >>"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] >>".to_string(),
    ];
    let mut pdf = raw_pdf(&objs);
    let at = find(&pdf, b"/Root 1 0 R >>").unwrap();
    pdf.splice(at..at + 14, b"/Root 1 0 R /Info 3 0 R >>".iter().copied());
    open(&pdf)
}

/// An `/Info` edit after `begin`: `key` with the value `[1]`.
fn edit_info(doc: &mut Document, key: &str) {
    let id = doc
        .store()
        .trailer()
        .get(b"Info")
        .and_then(Object::as_ref_id)
        .unwrap();
    doc.batch(|batch| {
        batch.edit(id, |put| {
            if let Put::Object(Object::Dict(info)) = put {
                info.insert(Name::new(key), Object::Array(vec![Object::Int(1)]));
            }
            Ok(())
        })
    })
    .unwrap();
}

/// The write and lines; the output without `/ToyPart`, exactly one line `conform.dropped: in.pdf`
/// with `code`; the result is the line.
fn saved_dropped(watch: Watch, doc: &mut Document, code: &str) -> String {
    let (saved, lines) = guard::save(watch, doc, &SaveOptions::default(), "in.pdf").unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("Warning: conform.dropped: in.pdf: "),
        "{lines:?}"
    );
    assert!(lines[0].contains(code), "{lines:?}");
    assert!(find(&saved.bytes, b"/ToyPart").is_none());
    lines[0].clone()
}

/// Check 10: The `Drop` policy and output; dropping at each class of guard breakage; `Err` of
/// `identify` and `conform.writer` of `Guard::save` — code 1.
#[test]
fn policy_and_output() {
    const DATED: &str = "/ToyPart (Toy-1) /CreationDate (D:20200101100000Z)";
    // The edit breaks the claim: dropping and one line with `toy.error`.
    let mut doc = toy_doc(DATED);
    let watch = guard::begin(&mut doc, &[&DONE], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Guarded(_)));
    edit_info(&mut doc, "ToyError");
    // The guard itself dropped by the `Drop` policy, not the CLI dropping after the
    // `conform.broken` refusal.
    let line = saved_dropped(watch, &mut doc, "toy.error");
    assert!(!line.contains(ifpdf_conform::BROKEN), "{line}");
    // No dates: dropping at `begin`.
    let mut doc = toy_doc("/ToyPart (Toy-1)");
    let watch = guard::begin(&mut doc, &[&DONE], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Dropped(_)));
    let _ = saved_dropped(watch, &mut doc, "conform.date");
    // The full 'before' check does not run: dropping at `begin`.
    let mut doc = toy_doc(&format!("{DATED} /FailRun true"));
    let watch = guard::begin(&mut doc, &[&FAULTY], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Dropped(_)));
    let code = ifpdf_model::Error::new(ErrorKind::Malformed, "").code();
    let _ = saved_dropped(watch, &mut doc, &format!("{code}: "));
    // Maintenance does not run: dropping at the write (s′).
    let mut doc = toy_doc(&format!("{DATED} /FailKeep true"));
    let watch = guard::begin(&mut doc, &[&FAULTY], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Guarded(_)));
    edit_info(&mut doc, "ToyNote");
    let _ = saved_dropped(watch, &mut doc, "toy.fail_keep");
    // Identification does not run: code 1 with the original code.
    let mut doc = toy_doc(&format!("{DATED} /FailId true"));
    let Err(error) = guard::begin(&mut doc, &[&FAULTY], "in.pdf") else {
        panic!("begin at /FailId — Ok");
    };
    assert_eq!(error.code, "toy.fail_id");
    // The guard did not drop the claim (`conform.writer`): code 1, not a CLI drop (s′) — a repeated
    // `drop_claim` would have dropped it.
    let mut doc = toy_doc(&format!("{DATED} /FailDrop true"));
    let watch = guard::begin(&mut doc, &[&FAULTY], "in.pdf").unwrap();
    assert!(matches!(watch, Watch::Guarded(_)));
    edit_info(&mut doc, "ToyError");
    let Err(error) = guard::save(watch, &mut doc, &SaveOptions::default(), "in.pdf") else {
        panic!("save at /FailDrop — Ok");
    };
    assert_eq!(error.code, ifpdf_conform::WRITER);
}

/// Check 11, keys without a break: raising the version is not an edit (input dates, claim kept).
/// `-dUseTrimBox` is an edit (dates = d) that breaks the X-4 claim: the output page has neither
/// TrimBox nor ArtBox (ISO 15930-7 §6.12), so the claim is dropped with `pdfx.boxes.trim_xor_art`.
#[test]
fn keys_without_break() {
    let v16 = Input {
        header: "%PDF-1.6",
        ..Input::x4()
    }
    .bytes();
    let d = setup(
        "keys",
        &[("v16.pdf", v16.clone()), ("x4.pdf", Input::x4().bytes())],
    );
    let ran = pdfwrite(
        &d,
        &["-dCompatibilityLevel=1.7", "-o", "{d}/a.pdf", "{d}/v16.pdf"],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "a.pdf");
    assert_eq!(claims(&out), ["PDF/X-4"]);
    assert_eq!(info(&out, "ModDate"), info(&v16, "ModDate"));
    assert_eq!(xmp(&out, XMP, "ModifyDate"), xmp(&v16, XMP, "ModifyDate"));
    assert_eq!(
        xmp(&out, XMP, "MetadataDate"),
        xmp(&v16, XMP, "MetadataDate")
    );
    let ran = pdfwrite(&d, &["-dUseTrimBox", "-o", "{d}/b.pdf", "{d}/x4.pdf"]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = read(&d, "b.pdf");
    no_claims(&out, true);
    one_dropped(
        &ran,
        &format!("{}/x4.pdf", d.display()),
        "pdfx.boxes.trim_xor_art",
    );
    assert_eq!(info(&out, "ModDate"), d_pdf());
}

// --- PDF/A ---

/// A-2b on two pages: page content `0 0 0 1 k` / `1 0 0 0 k` (DeviceCMYK), a `GTS_PDFA1`
/// output intent with a CMYK profile, the claim and the dates of the X4 base in XMP, the
/// dates in `/Info`. Objects: 1 catalog, 2 pages, 3–4 pages, 5–6 contents, 7 intent,
/// 8 profile, 9 XMP, 10 `/Info`.
fn a2b_cmyk() -> Vec<u8> {
    two_cmyk_pages("GTS_PDFA1", "PSO_Uncoated_ISO12647_bas.ICC", PDFA_2B, "")
}

/// The namespace and the claim PDF/A-2b, as attributes of a packet.
const PDFA_2B: &str = "xmlns:pdfaid='http://www.aiim.org/pdfa/ns/id/' pdfaid:part='2' \
                       pdfaid:conformance='B'";

/// [`a2b_cmyk`] with `/S` and the profile of its intent and the claim of its packet as given, and
/// `entries` in the dictionary of each page.
fn two_cmyk_pages(subtype: &str, profile: &str, claim: &str, entries: &str) -> Vec<u8> {
    let profile = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-icc/tests/fixtures/icc")
            .join(profile),
    )
    .expect("CMYK profile");
    let binary = |dict: &str, data: &[u8]| -> Vec<u8> {
        [
            format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
            data,
            b"\nendstream",
        ]
        .concat()
    };
    let [create, modify, metadata] = DATES;
    let packet = format!(
        "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
         xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description rdf:about='' \
         {claim} \
         xmlns:xmp='{XMP}' xmp:CreateDate='{create}' xmp:ModifyDate='{modify}' \
         xmp:MetadataDate='{metadata}'/></rdf:RDF></x:xmpmeta>"
    );
    let page = |contents: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents {contents} 0 R \
             /Resources << >> {entries} >>"
        )
        .into_bytes()
    };
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 9 0 R /OutputIntents [7 0 R] >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".to_vec(),
        page(5),
        page(6),
        binary("", b"0 0 0 1 k 0 0 10 10 re f"),
        binary("", b"1 0 0 0 k 0 0 5 5 re f"),
        format!(
            "<< /Type /OutputIntent /S /{subtype} /OutputConditionIdentifier (FOGRA39) \
             /DestOutputProfile 8 0 R >>"
        )
        .into_bytes(),
        binary("/N 4", &profile),
        binary("/Type /Metadata /Subtype /XML", packet.as_bytes()),
        format!("<< {INFO_DATES} >>").into_bytes(),
    ];
    let mut pdf = ifpdf_cos::testing::document(&objects);
    let at = find(&pdf, b"/Root 1 0 R >>").expect("trailer");
    pdf.splice(at..at + 14, b"/Root 1 0 R /Info 10 0 R >>".iter().copied());
    pdf
}

/// PDF/A claims of a file: part names.
fn pdfa_claims(bytes: &[u8]) -> Vec<&'static str> {
    ifpdf_pdfa::SET
        .identify(&open(bytes), &Limits::default())
        .unwrap()
        .claims
        .iter()
        .map(|c| c.part.name)
        .collect()
}

/// Rules with findings of `ifpdf_pdfa::check` (part of the claim).
fn pdfa_findings(bytes: &[u8]) -> std::collections::BTreeSet<&'static str> {
    ifpdf_pdfa::check(&open(bytes), &ifpdf_conform::Options::default())
        .unwrap()
        .findings
        .iter()
        .map(|f| f.rule)
        .collect()
}

/// Under `-dPDFX` a claim that a colour conversion drops is told of too, once: the conversion
/// to PDF/X tells only of the claims it finds itself.
#[test]
fn pdfx_tells_of_dropped_claims() {
    // The conversion to CMYK keeps an intent with its own target profile.
    let coated = "ISOcoated_v2_bas.ICC";
    let x9 = format!("xmlns:pdfxid='{PDFXID}' pdfxid:GTS_PDFXVersion='PDF/X-9'");
    let inputs = [
        ("a2b.pdf", two_cmyk_pages("GTS_PDFX", coated, PDFA_2B, "")),
        ("x9.pdf", two_cmyk_pages("GTS_PDFX", coated, &x9, "")),
    ];
    let d = setup("pdfx_dropped", &inputs);
    let run = |input: &str, mode: &str, space: &str| {
        let space = format!("-sColorConversionStrategy={space}");
        let ran = pdfwrite(
            &d,
            &[mode, &space, "-o", "{d}/out.pdf", &format!("{{d}}/{input}")],
        );
        assert_eq!(ran.code, 0, "{}", ran.err);
        ran
    };
    for (input, mode, space, claim) in [
        ("a2b.pdf", "-dPDFX=1", "Gray", "PDF/A-2b"),
        ("x9.pdf", "-dPDFX=4", "CMYK", "PDF/X-9"),
    ] {
        let ran = run(input, mode, space);
        one_dropped(&ran, &format!("{}/{input}", d.display()), claim);
    }
    let ran = run("a2b.pdf", "-dPDFX=4", "CMYK");
    assert!(conform_lines(&ran.err).is_empty(), "{}", ran.err);
    let told = ran.err.lines().filter(|line| line.contains("PDF/A claim"));
    assert_eq!(told.count(), 1, "{}", ran.err);
}

/// A raster device goes by every version of the packet, as it does by those of the two carriers:
/// with PDF/X-6 after PDF/X-4 a page goes by its own output intent (ISO 32000-2, 14.11.5), as with
/// PDF/X-6 alone. The intent of the page has no profile, and the line says so.
#[test]
fn raster_goes_by_every_version() {
    let version = |value| format!("xmlns:pdfxid='{PDFXID}' pdfxid:GTS_PDFXVersion='{value}'");
    let own = "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX \
               /OutputConditionIdentifier (Page) >>]";
    let (x4, x6) = (version("PDF/X-4"), version("PDF/X-6"));
    let both = format!("{x4}/><rdf:Description rdf:about='' {x6}");
    let told = [x4, x6, both].map(|claim| {
        let pdf = two_cmyk_pages("GTS_PDFX", "PSO_Uncoated_ISO12647_bas.ICC", &claim, own);
        let d = setup("raster_versions", &[("in.pdf", pdf)]);
        let ran = device(&d, "pamcmyk32", &["-r36", "-o", "{d}/%d.pam", "{d}/in.pdf"]);
        assert_eq!(ran.code, 0, "{}", ran.err);
        ran.err
    });
    let [x4, x6, both] = told;
    assert!(
        x4.contains("pdf.by_standard") && !x4.contains("page 1: "),
        "{x4}"
    );
    assert!(
        x6.contains("pdf.output_intent") && x6.contains("page 1: "),
        "{x6}"
    );
    assert_eq!(both, x6);
}

/// `pdfwrite` guards PDF/A as well. A-2b with DeviceCMYK under a CMYK intent (ISO 19005-2
/// §6.2.4.3), page 1 of 2: the claim stays, `ifpdf_pdfa::check` finds no rule broken on the
/// output that was kept on the input, no `conform.` lines.
#[test]
fn pdfa_claim_is_kept() {
    let input = a2b_cmyk();
    assert_eq!(pdfa_claims(&input), ["PDF/A-2b"]);
    // ISO 19005 leads no dates (`ifpdf_pdfa` `maintain`): the guard shows itself by `begin`.
    let watch = guard::begin(&mut open(&input), &guard::SETS, "a2b.pdf");
    assert!(matches!(watch, Ok(Watch::Guarded(_))), "not guarded");
    let d = setup("pdfa_kept", &[("a2b.pdf", input.clone())]);
    let ran = pdfwrite(
        &d,
        &[
            "-dFirstPage=1",
            "-dLastPage=1",
            "-o",
            "{d}/out.pdf",
            "{d}/a2b.pdf",
        ],
    );
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(conform_lines(&ran.err).is_empty(), "{}", ran.err);
    let out = read(&d, "out.pdf");
    assert_eq!(open(&out).page_count(), 1);
    assert_eq!(pdfa_claims(&out), ["PDF/A-2b"]);
    let before = pdfa_findings(&input);
    let after = pdfa_findings(&out);
    assert!(after.is_subset(&before), "{before:?} -> {after:?}");
}

/// A PDF/X claimed input whose first `/Kids` item is `null` (padded to the item's length: the
/// offsets hold): the check lists the tree unchecked (`conform.page_tree`), the write drops the
/// item, the output adds no violation, so the guard keeps the claim, as gs writes the file; the
/// pages found are written.
#[test]
fn claimed_input_with_null_kids_keeps_its_claim() {
    let d = common::dir("guard-null-kids");
    let bytes = Input::x4().bytes();
    let (from, to) = (b"/Kids [7 0 R", b"/Kids [null ");
    let at = bytes
        .windows(from.len())
        .position(|w| w == from)
        .expect("the first /Kids item");
    let mut input = bytes.clone();
    input[at..at + to.len()].copy_from_slice(to);
    std::fs::write(d.join("in.pdf"), &input).expect("input");
    let path = format!("{}/in.pdf", d.display());
    let ran = pdfwrite(&d, &["-o", "{d}/out.pdf", &path]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(!ran.err.contains("conform.dropped"), "{}", ran.err);
    let out = read(&d, "out.pdf");
    assert_eq!(claims(&out), ["PDF/X-4"]);
    assert_eq!(open(&out).page_count(), 1);
}

// --- A failed output ---

/// Spools whose first output fails and whose second would succeed: of the three writers that read
/// an error of the save, none saves again and none takes it for a broken claim.
#[test]
fn a_failed_output_is_no_broken_claim() {
    use ifpdf_cos::testing::spool::Kept;

    let limits = Limits::default();
    let failing = |doc: &mut Document| {
        let kept = Kept::gated(|output, piece| match (output, piece) {
            (1, 2) => Err(std::io::Error::other("no space")),
            _ => Ok(()),
        });
        doc.set_spools(Some(std::sync::Arc::new(kept.clone())));
        kept
    };
    let once = |writer: &str, kept: &Kept, code: &str, text: &str| {
        assert_eq!(code, "output.write", "{writer}: {text}");
        assert!(text.ends_with("no space"), "{writer}: {text}");
        assert_eq!(kept.outputs().len(), 1, "{writer}: a second output");
    };

    let x4 = Input::x4().bytes();
    let mut doc = open(&x4);
    let watch = guard::begin(&mut doc, &guard::SETS, "in").unwrap();
    assert!(matches!(watch, Watch::Guarded(_)), "the claim is guarded");
    let kept = failing(&mut doc);
    let error = guard::save(watch, &mut doc, &SaveOptions::default(), "in").unwrap_err();
    once("the guard", &kept, error.code, &error.text);

    let mut doc = open(&x4);
    let target = ifpdf_pdfx::PdfxTarget {
        mode: ifpdf_pdfx::Mode::X4,
        policy: ifpdf_pdfx::Policy::Keep,
        output_intent: Some(ifpdf_pdfx::PdfxIntent {
            profile: ifpdf_model::Bytes::from(
                include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC").to_vec(),
            ),
            condition_identifier: "FOGRA39".to_owned(),
            condition: None,
            registry_name: Some("http://www.color.org".to_owned()),
            info: None,
        }),
        date: None,
        title: None,
        trapped: Some(false),
        fonts: None,
        flatten: None,
    };
    let converted = ifpdf_pdfx::convert(&mut doc, &target, &limits).unwrap();
    assert!(converted.claimable, "{:?}", converted.warnings);
    let kept = failing(&mut doc);
    let error = ifpdf_pdfx::write(&mut doc, &converted, &limits)
        .err()
        .unwrap();
    once("PDF/X", &kept, error.code, &error.message);

    let mut doc = open(&raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> >>".to_string(),
    ]));
    let target = ifpdf_pdfa::PdfaTarget {
        part: &ifpdf_pdfa::A2B,
        policy: ifpdf_pdfa::Policy::Keep,
        output_intent: None,
        device_defaults: None,
        date: None,
        flatten: None,
        fonts: None,
    };
    let converted = ifpdf_pdfa::convert(&mut doc, &target, &limits).unwrap();
    assert!(converted.claimable, "{:?}", converted.warnings);
    let kept = failing(&mut doc);
    let error = ifpdf_pdfa::write_with(&mut doc, &converted, &limits, ifpdf_model::Layout::Auto)
        .err()
        .unwrap();
    once("PDF/A", &kept, error.code, &error.message);
}
