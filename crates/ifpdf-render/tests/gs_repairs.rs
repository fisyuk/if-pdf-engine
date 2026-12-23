//! S1-96 P1 (a measured gs repair kind is drawn as gs): the gs repair kinds measured equal to gs 10.08
//! on synthetics are drawn as gs draws them, by default, with the warning `pdf.gs_repair` in
//! `Rendered::repairs`; any other kind fails the page without the draft option and the refusal
//! names it (QUEUE line 1032). The cases are rebuilt from the measures `s196_repair_kinds` and
//! `s196_review_dct` (`docs/tasks/S1-96/method/`); the expected probes are the gs column there.
//! S1-102 P1 (a measured gs repair kind is drawn as gs) adds the kinds of measure
//! `s1102_kinds` (`docs/tasks/S1-102/method/s1102_gen.py`): each case against its twin, the same
//! input with the broken part removed, which gs draws as the case there.

mod common;

use std::collections::BTreeSet;

use common::{Pdf, gs_options, open, stream};
use ifpdf_model::{Bytes, Document, Limits, ObjId, Repair};
use ifpdf_render::{Error, Painted, Rendered, Samples, render};

const MEDIA: &str = "0 0 100 100";

/// The Type 3 font `/F` of the measures: one glyph `o`, a rectangle 900 × 700 (objects 5, 6).
const TYPE3: &str = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix \
                     [0.001 0 0 0.001 0 0] /CharProcs << /o 6 0 R >> /Encoding << /Type \
                     /Encoding /Differences [111 /o] >> /FirstChar 111 /LastChar 111 /Widths \
                     [1000] >>";

/// The 32 × 32 gray JPEG of measure `s1102_kinds` (`GRAY_JPEG` of `s1102_gen.py`); its entropy-coded
/// data starts at [`GRAY_SCAN`].
const GRAY_JPEG: [&str; 19] = [
    "ffd8ffe000104a46494600010100004800480000ffc0000b080020002001011100ffc4001f0000010501010101010100",
    "000000000000000102030405060708090a0bffc400b5100002010303020403050504040000017d010203000411051221",
    "31410613516107227114328191a1082342b1c11552d1f02433627282090a161718191a25262728292a3435363738393a",
    "434445464748494a535455565758595a636465666768696a737475767778797a838485868788898a9293949596979899",
    "9aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1",
    "f2f3f4f5f6f7f8f9faffdb00430002020202020203020203040303030405040404040507050505050507080707070707",
    "0708080808080808080a0a0a0a0a0a0b0b0b0b0b0d0d0d0d0d0d0d0d0d0dffdd00040004ffda0008010100003f00fc7d",
    "f08aa689e77db97c8f2b6fd9fcd2b1fda33bb7797bbaf9795ce33db38dd5fa01e1154d13cefb72f91e56dfb3f9a563fb",
    "46776ef2f775f2f2b9c67b671babf403c22a9a279df6e5f23cadbf67f34ac7f68ceedde5eeebe5e5738cf6ce3757e807",
    "8455344f3bedcbe4795b7ecfe6958fed19ddbbcbddd7cbcae719ed9c6eafffd0fcddbcf825e27f1a7d9ffb12e34f83ec",
    "fbfc9fb4caebb7ccc6fced85faed6eb9c64e3a57a05e7c69f0978cfecffd8965a841f67dfe4fda638176f998df9db2bf",
    "5dadd738c9c74afdc0bcf825e27f1a7d9ffb12e34f83ecfbfc9fb4caebb7ccc6fced85faed6eb9c64e3a57a05e7c69f0",
    "978cfecffd8965a841f67dfe4fda638176f998df9db2bf5dadd738c9c74affd1f9f5d53c23e66f5f3ffb576efc958fec",
    "df66fbb9ceeddbf2b8cede83aeee3f3fdd53c23e66f5f3ff00b576efc958fecdf66fbb9ceeddbf2b8cede83aeee3fb00",
    "754f08f99bd7cffed5dbbf2563fb37d9beee73bb76fcae33b7a0ebbb8fcff754f08f99bd7cff00ed5dbbf2563fb37d9b",
    "eee73bb76fcae33b7a0ebbb8ffd2efb45f857e01f11fdaff00e126d2bed9f64f2fcec5c4b16ef3738c6c913d39e98e7a",
    "e39fa0345fd81ff64bf11fdaff00e126f01fdb3ec9e5f9d8d63538b779b9c6365e27a73d31cf5c73f8ff00a2fede9fb5",
    "7788fed7ff0009378dfed9f64f2fcec693a445bbcdce31b2c93d39e98e7ae39fa0345f8a1e38f11fdaff00e126d47ed9",
    "f64f2fcec416d16ef3738c6c8d3d39e98e7ae39fffd9",
];
const GRAY_SCAN: usize = 334;

/// The content texts of the kinds (the note texts the engine writes).
const RE_TYPE: &str = "invalid operand type for re: operator skipped";
const CS_TYPE: &str = "invalid operand type for cs: operator skipped";
const FORM_LOOP: &str = "form loop: repeated Do skipped";
const ANNOT_ZERO: &str =
    "annotation /Rect of zero width or height: the appearance drawn without scaling";
const DCT_FAILED: &str = "image: DCT: stream did not decompress";
const DCT_ENDS_EARLY: &str = "image: DCT: data ends without EOI (JWRN_JPEG_EOF): drawn as decoded";
const EXPONENT: &str = "number in exponent form: read as its value";
const XXX_DRAWN: &str = "image: filter /XXXDecode: the image is not drawn";

fn bytes(hex: &[&str]) -> Vec<u8> {
    let hex: String = hex.concat();
    (0..hex.len())
        .step_by(2)
        .map(|k| u8::from_str_radix(&hex[k..k + 2], 16).expect("hex"))
        .collect()
}

fn page(content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Pdf {
    let mut pdf = Pdf::new(MEDIA, content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf
}

fn type3(content: &str) -> Pdf {
    page(
        content,
        "/Font << /F 5 0 R >>",
        vec![
            TYPE3.as_bytes().to_vec(),
            stream("", b"1000 0 d0 0 0 900 700 re f"),
        ],
    )
}

/// A page with an image XObject `/Im1` of 2 × 2 gray samples over a 0.3 C background.
fn image(dict: &str, data: &[u8]) -> Pdf {
    page(
        "0.3 0 0 0 k 0 0 100 100 re f q 40 0 0 40 30 50 cm /Im1 Do Q",
        "/XObject << /Im1 5 0 R >>",
        vec![stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 {dict}"
            ),
            data,
        )],
    )
}

/// A page whose form `/X1` runs `Do` on itself (`form_loop`); `before` precedes it.
fn form_loop(before: &str) -> Pdf {
    page(
        &format!("{before} 0 0 0 1 k /X1 Do"),
        "/XObject << /X1 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /X1 5 \
             0 R >> >>",
            b"10 10 20 20 re f 1 0 0 1 40 0 cm /X1 Do",
        )],
    )
}

fn run(pdf: &Pdf, draft: bool) -> Result<Rendered, Error> {
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    let mut options = gs_options(72);
    options.draft = draft;
    render(&doc, &page, &options)
}

/// The composite probe of the measure at (x, y), rows from the top: the ink of Cyan, Magenta,
/// Yellow, Black.
fn probe(rendered: &Rendered, x: u32, y: u32) -> [u8; 4] {
    let plates = &rendered.plates;
    let at = (y * plates.width + x) as usize;
    let ink = |name: &[u8]| {
        plates
            .planes
            .iter()
            .find(|plane| plane.name.as_bytes() == name)
            .and_then(|plane| match &plane.samples {
                Samples::U8(v) => v.get(at).copied(),
                Samples::U16(v) => v.get(at).map(|s| (s >> 8) as u8),
            })
            .unwrap_or(0)
    };
    [ink(b"Cyan"), ink(b"Magenta"), ink(b"Yellow"), ink(b"Black")]
}

/// The page under the stop variant of the gs reading (`Document::open_gs_reading_stop`).
fn run_stop(pdf: &Pdf) -> Result<Rendered, Error> {
    let doc =
        Document::open_gs_reading_stop(Bytes::from(pdf.bytes()), &Limits::default(), Repair::off())
            .expect("the file opens");
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    render(&doc, &page, &gs_options(72))
}

/// S1-263 P5 (coordinator ruling on the step 4 stop): a kind that refused the page is drawn in
/// the normal reading with its note (the case's `kind` in a note of `code`), and under the stop
/// variant keeps today's refusal naming it.
fn drawn_unless_stop(
    name: &str,
    normal: Result<Rendered, Error>,
    stop: Result<Rendered, Error>,
    code: &str,
    kind: &str,
) -> Result<(), String> {
    let rendered = normal.map_err(|e| format!("{name}: {e}"))?;
    let notes: Vec<(&str, &str)> = rendered
        .repairs
        .iter()
        .chain(&rendered.warnings)
        .map(|w| (w.code, w.text.as_str()))
        .collect();
    if !notes.iter().any(|(c, t)| *c == code && t.contains(kind)) {
        return Err(format!("{name}: {code} {kind}: {notes:?}"));
    }
    match stop {
        Err(error @ Error::NotReady(_)) if error.to_string().contains(kind) => Ok(()),
        other => Err(format!(
            "{name}, stop: expected render.not_ready naming the kind: {:?}",
            other.map(|r| r.repairs)
        )),
    }
}

fn repair_texts(rendered: &Rendered) -> Vec<&str> {
    rendered
        .repairs
        .iter()
        .filter(|w| w.code == "pdf.gs_repair")
        .map(|w| w.text.as_str())
        .collect()
}

/// T1. A refusing kind (an invalid operand type for `re`; `cs` without operands is drawn since
/// S1-102, K1) and a drawn one (a form `Do` of itself) on one page. Since S1-263 P5 the `re` kind
/// is drawn too (the operator skipped) outside the stop variant: both notes in `repairs`, with and
/// without the draft; under the stop variant the refusal names the `re` kind and not the form
/// loop. Catches the kind dropped on the refusal, or a drawn kind named as a refusal cause.
#[test]
fn refusal_names_the_refusing_kind_only() {
    let pdf = form_loop("10 10 (x) 10 re");
    for draft in [false, true] {
        let rendered = run(&pdf, draft).unwrap_or_else(|e| panic!("draft {draft}: {e}"));
        let texts = repair_texts(&rendered);
        assert!(
            texts.contains(&RE_TYPE) && texts.contains(&FORM_LOOP),
            "draft {draft}: {texts:?}"
        );
        assert!(
            rendered.skipped.is_empty(),
            "draft {draft}: {:?}",
            rendered.skipped
        );
    }
    // Under the stop variant gs stops on both (`gsrep`, `t1_re_formloop`: exit 1), and the form
    // loop refuses there with the stop mark, as before P5.
    match run_stop(&pdf) {
        Err(Error::NotReady(missing)) => {
            let ilya = missing.iter().find(|m| m.task == "Ilya").expect("Ilya");
            let form_loop = format!("{FORM_LOOP}{}", ifpdf_model::GS_STOP);
            assert_eq!(ilya.kinds, [RE_TYPE, &form_loop], "{missing:?}");
        }
        other => panic!(
            "stop: expected render.not_ready: {:?}",
            other.map(|r| r.repairs)
        ),
    }
}

/// T4. The five drawn kinds, one case each (`cs_number`, `form_loop`, `annot_zero_w`, `dct_png`,
/// `xxx_image` of `s196_repair_kinds`): without the draft the page is drawn, the probes are those
/// of gs there, and `repairs` names the kind. Catches a site that still refuses (each kind is its
/// own site) or a drawn route that loses the warning. `tj_size0_tc` is read by the standard since
/// S1-118 (D4): the 36 pt glyph stands at x = 50, moved by the `20 Tc` of the two codes shown at
/// size 0 (ISO 32000-2 9.4.4), with the `pdf.by_standard` note and no repair.
#[test]
fn drawn_kinds_draw_as_gs() {
    const K: [u8; 4] = [0, 0, 0, 255];
    const C: [u8; 4] = [76, 0, 0, 0];
    const NONE: [u8; 4] = [0, 0, 0, 0];
    let mut annotated = page(
        "",
        "",
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [20 20 20 60] /F 4 /AP << /N 6 0 R >> >>"
                .to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 30 30]",
                b"0 0 0 1 k 0 0 30 30 re f",
            ),
        ],
    );
    annotated.page = format!("/MediaBox [{MEDIA}] /Annots [5 0 R]");
    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let cases: [(&str, Pdf, [[u8; 4]; 4], &str); 5] = [
        (
            "cs_number",
            page(
                "/DeviceCMYK cs 0 0 0 1 sc 10 10 30 30 re f 0 cs 0.3 0 0 0 sc 50 10 30 30 re f",
                "",
                Vec::new(),
            ),
            [K, K, NONE, C],
            CS_TYPE,
        ),
        ("form_loop", form_loop(""), [K, K, NONE, NONE], FORM_LOOP),
        ("annot_zero_w", annotated, [NONE, K, NONE, NONE], ANNOT_ZERO),
        (
            "dct_png",
            image("/Filter /DCTDecode", png),
            [C, C, C, C],
            DCT_FAILED,
        ),
        (
            "xxx_image",
            image("/Filter /XXXDecode", b"\x10\x80\xc0\xff"),
            [C, C, C, C],
            XXX_DRAWN,
        ),
    ];
    let mut reasons = BTreeSet::new();
    for (name, pdf, expected, kind) in cases {
        let rendered = run(&pdf, false).unwrap_or_else(|e| panic!("{name}: {e}"));
        let got = [(11, 70), (20, 70), (45, 30), (60, 70)].map(|(x, y)| probe(&rendered, x, y));
        assert_eq!(got, expected, "{name}");
        let texts = repair_texts(&rendered);
        assert!(
            texts.iter().any(|t| t.starts_with(kind)),
            "{name}: {texts:?}"
        );
        check_told(name, &pdf, &rendered);
        reasons.extend(rendered.repaired.list.iter().map(|r| r.reason));
    }
    let size0 = type3("BT 0 0 0 1 k /F 0 Tf 20 Tc 10 10 Td (oo) Tj /F 36 Tf 0 Tc (o) Tj ET");
    let rendered = run(&size0, false).unwrap_or_else(|e| panic!("tj_size0_tc: {e}"));
    let got = [(11, 70), (48, 70), (51, 70), (60, 70)].map(|(x, y)| probe(&rendered, x, y));
    assert_eq!(got, [NONE, NONE, K, K], "tj_size0_tc");
    assert!(
        rendered
            .warnings
            .iter()
            .any(|w| w.code == "pdf.by_standard"
                && w.text.starts_with("showing at font size 0 or Tz 0")),
        "tj_size0_tc: {:?}",
        rendered.warnings
    );
    assert!(
        rendered.repairs.is_empty(),
        "tj_size0_tc: {:?}",
        rendered.repairs
    );
    for (name, pdf, twin, kinds) in twin_rows() {
        let rendered = run(&pdf, false).unwrap_or_else(|e| panic!("{name}: {e}"));
        let expected = run(&twin, false).unwrap_or_else(|e| panic!("{name} twin: {e}"));
        assert!(raster(&rendered) == raster(&expected), "{name}: raster");
        let texts = repair_texts(&rendered);
        for kind in kinds {
            assert!(
                texts.iter().any(|t| t.starts_with(kind.as_str())),
                "{name}: {kind}: {texts:?}"
            );
        }
        if name.starts_with("d1_") {
            unread_notes(name, &rendered, &expected);
        }
        // S1-254 (brief, "`gs_repairs.rs`"): one record per object the twin leaves out, of its
        // kind, in the content's order; none where the twin reads the operator otherwise.
        let kinds: Vec<Painted> = rendered.omitted.list.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, left_out(name), "{name}: {:#?}", rendered.omitted);
        check_told(name, &pdf, &rendered);
        reasons.extend(rendered.repaired.list.iter().map(|r| r.reason));
    }
    let known: BTreeSet<&str> = ifpdf_model::REPAIR_REASONS.iter().map(|r| r.0).collect();
    assert_eq!(reasons, known, "a reason no row draws");
    // S1-102 P2 (`an_n_mid` against `an_ctl`): a null `/Annots` item skipped by the model under
    // the gs reading is a drawn kind; the page does not refuse for the reader's `pdf.gs_repair`,
    // and a refusal for another kind on the same page does not name it.
    let annots = |items: &str, content: &str| {
        let annotation = |rect: &str| {
            format!("<< /Type /Annot /Subtype /Square /Rect [{rect}] /F 4 /AP << /N 7 0 R >> >>")
                .into_bytes()
        };
        let mut pdf = page(
            content,
            "",
            vec![
                annotation("50 50 80 80"),
                annotation("50 10 80 40"),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 30 30]",
                    b"0 0 0 1 k 0 0 30 30 re f",
                ),
            ],
        );
        pdf.page = format!("/MediaBox [{MEDIA}] /Annots [{items}]");
        pdf
    };
    let fill = "0 0 0 1 k 0 0 30 30 re f";
    let gs_reading = |pdf: &Pdf| {
        let doc =
            Document::open_gs_reading(Bytes::from(pdf.bytes()), &Limits::default(), Repair::off())
                .expect("an_n_mid opens");
        let page = doc.page(1).expect("page 1").expect("the page reads");
        render(&doc, &page, &gs_options(72))
    };
    let rendered =
        gs_reading(&annots("5 0 R null 6 0 R", fill)).unwrap_or_else(|e| panic!("an_n_mid: {e}"));
    let expected =
        run(&annots("5 0 R 6 0 R", fill), false).unwrap_or_else(|e| panic!("an_ctl: {e}"));
    assert!(raster(&rendered) == raster(&expected), "an_n_mid: raster");
    let texts = repair_texts(&rendered);
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with("/Annots: 1 null item skipped")),
        "an_n_mid: {texts:?}"
    );
    // S1-263 P5: the `re` kind beside it is drawn too (the operator skipped, both notes); under
    // the stop variant the refusal names the `re` kind and not the reader's.
    let with_re = annots("5 0 R null 6 0 R", "10 10 (x) 10 re");
    let rendered = gs_reading(&with_re).unwrap_or_else(|e| panic!("an_n_mid with re: {e}"));
    let texts = repair_texts(&rendered);
    assert!(
        texts.contains(&RE_TYPE)
            && texts
                .iter()
                .any(|t| t.starts_with("/Annots: 1 null item skipped")),
        "an_n_mid with re: {texts:?}"
    );
    // Under the stop variant the reader stops at the null item first, as before P5.
    match run_stop(&with_re) {
        Err(Error::Pdf(error)) => {
            let text = error.to_string();
            assert!(
                text.contains("/Annots item is not a dictionary")
                    && text.contains(ifpdf_model::GS_STOP),
                "an_n_mid with re, stop: {text}"
            );
        }
        other => panic!(
            "an_n_mid with re, stop: expected the reader's stop: {:?}",
            other.map(|r| r.repairs)
        ),
    }
    // S1-102 P3, T4 (`c3_split` against `c3_split_ctl`): a null `/Contents` item between two
    // streams is skipped under the gs reading and the stream after it is drawn (the path the
    // first stream ends with is filled by the second); the note is a warning with the code
    // `pdf.beyond_gs`, not an entry of `repairs`: gs draws no stream after the item.
    let split = |contents: &str, gs: bool| {
        let bytes = with_contents(
            &page(
                "0 0 0 1 k 0 0 50 50 re f 50 50 50 50 re",
                "",
                vec![stream("", b"f")],
            ),
            contents,
        );
        let doc = if gs {
            Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
                .expect("c3_split opens")
        } else {
            open(&bytes)
        };
        let page = doc.page(1).expect("page 1").expect("the page reads");
        render(&doc, &page, &gs_options(72)).unwrap_or_else(|e| panic!("{contents}: {e}"))
    };
    let rendered = split("[4 0 R null 5 0 R]", true);
    let expected = split("[4 0 R 5 0 R]", false);
    assert!(raster(&rendered) == raster(&expected), "c3_split: raster");
    let beyond = |warnings: &[ifpdf_model::Warning]| {
        warnings
            .iter()
            .filter(|w| w.code == "pdf.beyond_gs")
            .count()
    };
    assert_eq!(
        (beyond(&rendered.warnings), beyond(&rendered.repairs)),
        (1, 0),
        "c3_split: {:?}",
        rendered.warnings
    );
}

/// The file of `pdf` with `/Contents {contents}` on its page in place of `/Contents 4 0 R`: the
/// page keys are padded by the growth of the value, so no object offset moves.
fn with_contents(pdf: &Pdf, contents: &str) -> Vec<u8> {
    let pad = " ".repeat(contents.len() - "4 0 R".len());
    let mut padded = page("", &pdf.resources, pdf.objects.clone());
    padded.content = pdf.content.clone();
    padded.page = format!("{}{pad}", pdf.page);
    let tail = format!(" /Resources << {} >> /Contents ", pdf.resources);
    let old = format!("{pad}{tail}4 0 R");
    let new = format!("{tail}{contents}");
    let mut bytes = padded.bytes();
    let at = bytes
        .windows(old.len())
        .position(|window| window == old.as_bytes())
        .expect("the page keys");
    bytes[at..at + old.len()].copy_from_slice(new.as_bytes());
    bytes
}

/// The planes of a render: the name and the samples.
fn raster(rendered: &Rendered) -> Vec<(Vec<u8>, Vec<u16>)> {
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| {
            let samples = match &plane.samples {
                Samples::U8(v) => v.iter().map(|s| u16::from(*s)).collect(),
                Samples::U16(v) => v.clone(),
            };
            (plane.name.as_bytes().to_vec(), samples)
        })
        .collect()
}

/// The colour operators of K1 with an invalid operand type or too few operands (`col_*` of
/// `s1102_kinds`) and the note each writes.
const COLOUR: [(&str, &str); 22] = [
    ("cs", "too few operands for cs"),
    ("0 0.6 (x) 0 sc", "invalid operand type for sc"),
    ("0 0.6 0 sc", "too few operands for sc"),
    ("0 0.6 0 scn", "too few operands for scn"),
    ("(x) g", "invalid operand type for g"),
    ("g", "too few operands for g"),
    ("0 (x) 0 rg", "invalid operand type for rg"),
    ("0 0.6 rg", "too few operands for rg"),
    ("0 0.6 (x) 0 k", "invalid operand type for k"),
    ("0 0.6 0 k", "too few operands for k"),
    ("0 CS", "invalid operand type for CS"),
    ("CS", "too few operands for CS"),
    ("0 0.6 (x) 0 SC", "invalid operand type for SC"),
    ("0 0.6 0 SC", "too few operands for SC"),
    ("0 0.6 (x) 0 SCN", "invalid operand type for SCN"),
    ("0 0.6 0 SCN", "too few operands for SCN"),
    ("(x) G", "invalid operand type for G"),
    ("G", "too few operands for G"),
    ("0 (x) 0 RG", "invalid operand type for RG"),
    ("0 0.6 RG", "too few operands for RG"),
    ("0 0.6 (x) 0 K", "invalid operand type for K"),
    ("0 0.6 0 K", "too few operands for K"),
];

/// A form XObject with `/Resources`; `extra` goes into its dictionary.
fn form_object(extra: &str, content: &[u8]) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {extra}"),
        content,
    )
}

/// The kinds of the objects a row of [`twin_rows`] draws and its twin leaves out (the image,
/// form or paint removed, `brief.md` of S1-254), in the content's order; empty for a row whose
/// twin reads the operator otherwise (the colour, text, number and table readings, a font read
/// as not embedded, a state operator removed: the paint after it is drawn alike).
fn left_out(name: &str) -> Vec<Painted> {
    match name {
        // A form that invokes itself: the repeated `Do`.
        "form_cycle" => vec![Painted::Form],
        // `/Nope sh`, `/Nope Do`, the fill whose `/Nope scn` left it without a pattern (`cs`,
        // `gs` and `BDC` set no paint).
        "undef_all" => vec![Painted::Shading, Painted::XObject, Painted::Fill],
        "nodict_do" | "xs_ps" => vec![Painted::XObject],
        // `/S sh` and the fill of `/P scn` (`/C cs`, `/G gs` set no paint).
        "dang_all" => vec![Painted::Shading, Painted::Fill],
        "xform_XXXDecode" => vec![Painted::Form],
        "smask_XXXDecode" | "mask_png" | "imask_ffffd8" | "dct_soi_eoi" | "e5_absent"
        | "ix_image" | "ix_three_image" | "oc_left" => vec![Painted::Image],
        "font_left" => vec![Painted::Text],
        "annot_left" => vec![Painted::Annotation],
        "inline_after_XXXDecode" => vec![Painted::InlineImage],
        _ => Vec::new(),
    }
}

/// A record of an object drawn with a repair, as a row expects it (T3 of brief S1-300): the kind,
/// the reason, the bounds, what the content reads at the painting operator and at the cause (`""`:
/// no place).
type Told = (
    Painted,
    &'static str,
    Option<[f64; 4]>,
    &'static str,
    &'static str,
);

/// The records of the row `name` of this file's tables, in the content's order; empty where every
/// repair left its object out ([`left_out`]) or is of the page.
fn told(name: &str) -> Vec<Told> {
    const LOW: Option<[f64; 4]> = Some([10.0, 10.0, 40.0, 40.0]);
    const E1_UNIT: Option<[f64; 4]> = Some([4.0, 4.0, 52.0, 28.0]);
    const RIGHT: Option<[f64; 4]> = Some([60.0, 10.0, 90.0, 40.0]);
    use Painted::{Annotation, Fill, Image, InlineImage, Shading, Stroke, Text};
    match name {
        // The paint uses the space kept, whatever `sc` follows the skipped `cs`; of several skipped
        // operators the last is the cause.
        "cs_number" => {
            let right = Some([50.0, 10.0, 80.0, 40.0]);
            vec![(Fill, "colour_space", right, "f", "0 cs")]
        }
        "colour_all" => {
            let line = Some([0.0, 60.0, 50.0, 80.0]);
            vec![
                (Fill, "colour_space", LOW, "f 20 w", "0 0.6 0 k 0 CS"),
                (Stroke, "colour_space", line, "S", "0 0.6 0 K 10 10"),
            ]
        }
        "undef_all" => vec![
            (Fill, "graphics_state", LOW, "f EMC", "/Nope gs"),
            (Fill, "graphics_state", RIGHT, "f", "/Nope gs"),
        ],
        "dang_all" => vec![
            (Fill, "graphics_state", LOW, "f q", "/G gs"),
            (Fill, "graphics_state", RIGHT, "f", "/G gs"),
        ],
        "nodict_cs" => vec![(Fill, "colour_space", LOW, "f", "/Nope cs")],
        "ix_absent" | "ix_null" | "ix_nested_pattern" | "icc_n4rgb_a" | "n_ixicc"
        | "icc_n3cmyk_a" | "sh_sc1" => vec![(Fill, "colour_space", LOW, "f", "/CS0 cs")],
        "tint_two" => {
            // The one operand of `scn` is short of the space kept, DeviceCMYK.
            let fill = Some([20.0, 20.0, 80.0, 80.0]);
            vec![
                (Fill, "colour_space", fill, "f", "/CS0 cs"),
                (Fill, "colour", fill, "f", "0.7 scn"),
            ]
        }
        "calgray_no_white" => vec![(Fill, "colour", LOW, "f", "f")],
        "tm_type" => vec![(Text, "text_state", None, "(o) Tj", "1 0 0 1 (x)")],
        "cmap_unknown" => vec![
            (Text, "graphics_state", None, "(H) Tj", "/G gs"),
            (Text, "font", None, "(I) Tj", "/U 24 Tf"),
        ],
        // The entry of a wrong range and the one that holds a name.
        "cmap_entries" => vec![(Text, "font", None, "<0048> Tj", "<0048> Tj"); 2],
        "t3_base" => vec![(Text, "font", LOW, "(o) Tj", "(o) Tj")],
        "exp_forms" => vec![(Fill, "operands", RIGHT, "f", ".6e2")],
        "hex_read_on" => vec![(Text, "operands", None, "(B)> Tj", "<G(B)>")],
        "fill_in_text" => vec![(Fill, "misplaced", LOW, "f", "f")],
        "icc_n4rgb_w2" => {
            let unit = Some([30.0, 50.0, 70.0, 70.0]);
            vec![(Image, "image_dict", unit, "/Im1 Do", "/Im1 Do")]
        }
        "oc_number" => {
            let unit = Some([30.0, 50.0, 70.0, 90.0]);
            vec![(Image, "resource_kind", unit, "/Im1 Do", "/Im1 Do")]
        }
        "dctg_noeoi" | "dctg_trunc" | "mask_dct_trunc" | "smask_dct_trunc" | "matte_dct_trunc" => {
            let unit = Some([30.0, 50.0, 70.0, 90.0]);
            vec![(Image, "image_data", unit, "/Im1 Do", "/Im1 Do")]
        }
        "mask_fl_half_inv" | "smask_png_tail" | "imask_interp_fl_half_inv" => {
            vec![(Image, "image_data", E1_UNIT, "/Im Do", "/Im Do")]
        }
        // The byte before `endstream` taken as data, and the missing rows.
        "g8_half" | "smask_half" => {
            vec![(Image, "image_data", E1_UNIT, "/Im Do", "/Im Do"); 2]
        }
        "inl_half_resume" | "inl_longer" | "inl_half_l" => {
            vec![(InlineImage, "image_data", E1_UNIT, "BI", "BI")]
        }
        // The missing rows, and the bytes past `EI`.
        "inl_half_eos" => vec![(InlineImage, "image_data", E1_UNIT, "BI", "BI"); 2],
        "d1_tt_trunc" => vec![
            (Text, "font", None, "(Ham) Tj", "(Ham) Tj"),
            (Text, "font", None, "(burg) Tj", "(burg) Tj"),
        ],
        "d1_t0_trunc" => vec![
            (Text, "font", None, "<002B0044> Tj", "<002B0044> Tj"),
            (Text, "font", None, "<0050> Tj", "<0050> Tj"),
        ],
        "mesh_flag" | "mesh_decode_odd" | "mesh_decode_no_t" | "mesh_short_table" => {
            vec![(Shading, "shading", LOW, "/S sh", "/S sh")]
        }
        "cut_r2g1" => {
            let whole = Some([0.0, 0.0, 100.0, 100.0]);
            vec![(Shading, "shading", whole, "/S sh", "/S sh")]
        }
        "fill_short_table" => vec![(Fill, "shading", LOW, "f", "f")],
        "annot_zero_w" => {
            let rect = Some([20.0, 20.0, 20.0, 60.0]);
            vec![(Annotation, "annotation", rect, "", "")]
        }
        _ => Vec::new(),
    }
}

/// The code of every record of the row `name`, where the reading decides it and not the note alone:
/// a broken value the page keeps drawing under the stop variant is `pdf.content` (S1-309 P1).
fn told_code(name: &str) -> Option<&'static str> {
    match name {
        "mesh_decode_odd" | "mesh_decode_no_t" => Some("pdf.content"),
        "mesh_short_table" | "fill_short_table" | "cut_r2g1" => Some("pdf.gs_repair"),
        _ => None,
    }
}

/// The records of the row `name` against [`told`] and [`told_code`]; each carries the text of a
/// note of the page.
fn check_told(name: &str, pdf: &Pdf, rendered: &Rendered) {
    let set = &rendered.repaired;
    let want = told(name);
    assert_eq!(set.list.len(), want.len(), "{name}: {set:#?}");
    let reads = |stream: Option<ObjId>, at: Option<usize>, want: &str| match at {
        Some(at) => {
            stream.is_some_and(|id| id.num == 4)
                && !want.is_empty()
                && pdf.content[at..].starts_with(want.as_bytes())
        }
        None => stream.is_none() && want.is_empty(),
    };
    for (record, (kind, reason, bounds, paint, cause)) in set.list.iter().zip(want) {
        assert_eq!((record.kind, record.reason), (kind, reason), "{name}");
        let code = told_code(name).unwrap_or(record.code);
        assert_eq!(record.code, code, "{name}: {record:#?}");
        let sides = record.bounds.map(|b| [b.left, b.bottom, b.right, b.top]);
        assert_eq!(sides, bounds, "{name}: {record:#?}");
        assert!(
            reads(record.stream, record.offset, paint)
                && reads(record.cause_stream, record.cause_offset, cause),
            "{name}: {record:#?}"
        );
        let mut notes = rendered.repairs.iter().chain(&rendered.warnings);
        assert!(
            notes.any(|w| w.code == record.code && w.text == *record.text),
            "{name}: {record:#?}"
        );
    }
}

/// The rows of S1-300 for the repairs no other row draws (T3): a `Tm` skipped, a CalGray space
/// without `/WhitePoint`, a path painted inside a text object, an image whose `/OC` is a number, a
/// mesh broken after its first triangle, a Type 0 font of an unknown CMap at `gs` and at `Tf`, one
/// whose CMap has entries that are dropped, a Type 3 font whose `/BaseEncoding` is not of Table 112.
/// The `*_left` rows are of a repaired object left out whole, by its omission alone: a broken image
/// under a broken `/OC`, a show outside a text object in a font that is refused, an annotation under
/// a broken `/OC` whose appearance has no usable `/BBox`.
fn told_rows() -> Vec<(&'static str, Pdf, Pdf, Vec<String>)> {
    let text = |bad: &str| {
        page(
            &format!("BT 0 0 0 1 k /H 20 Tf 1 0 0 1 10 40 Tm {bad}(o) Tj ET"),
            "/Font << /H 5 0 R >>",
            vec![b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()],
        )
    };
    let gray = |white: &str| {
        page(
            "/CS0 cs 0.5 sc 10 10 30 30 re f",
            &format!("/ColorSpace << /CS0 [/CalGray << /Gamma 2 {white}>>] >>"),
            Vec::new(),
        )
    };
    let samples = b"\x10\x80\xc0\xff";
    let mesh = |tail: &[u8]| {
        // One triangle over the clip, its vertices a flag, two coordinates and a gray each.
        let whole = b"\x00\x00\x00\x40\x00\xff\x00\x40\x00\x00\xff\x40";
        page(
            "10 10 30 30 re W n /S sh",
            "/Shading << /S 5 0 R >>",
            vec![stream(
                "/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 8 \
                 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 100 0 100 0 1]",
                &[&whole[..], tail].concat(),
            )],
        )
    };
    let unread = |show: &str| {
        page(
            &format!("0 0 0 1 k BT /F 20 Tf 10 40 Td ET {show}"),
            "/Font << /F 5 0 R >>",
            vec![
                b"<< /Type /Font /Subtype /Type1 /BaseFont /Foo /FirstChar 97 /LastChar 97 \
                  /Widths [500] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>"
                    .to_vec(),
                b"<< /Type /FontDescriptor /FontName /Foo /Flags 4 /FontBBox [0 0 1000 1000] \
                  /ItalicAngle 0 /Ascent 1000 /Descent 0 /CapHeight 1000 /StemV 80 \
                  /FontFile 7 0 R >>"
                    .to_vec(),
                stream(
                    "/Length1 34 /Length2 2 /Length3 0",
                    b"%!PS-AdobeFont-1.0: Foo 1.0\neexec\nab",
                ),
            ],
        )
    };
    let annotated = |entries: &str| {
        let mut pdf = page(
            "",
            "",
            vec![
                b"<< /Type /Annot /Subtype /Square /Rect [20 20 50 50] /F 4 /AP << /N 6 0 R >> >>"
                    .to_vec(),
                stream(
                    &format!("/Type /XObject /Subtype /Form {entries}"),
                    b"0 0 0 1 k 0 0 30 30 re f",
                ),
            ],
        );
        pdf.page = format!("/MediaBox [{MEDIA}] /Annots [5 0 R]");
        pdf
    };
    let type0 = |content: &str, encoding: &str, entries: &str| {
        page(
            &format!("0 0 0 1 k BT 10 40 Td /H 24 Tf {content} ET"),
            "/Font << /H 5 0 R /U 6 0 R >> /ExtGState << /G << /Font [6 0 R 9] >> >>",
            vec![
                b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding \
                  /WinAnsiEncoding >>"
                    .to_vec(),
                format!(
                    "<< /Type /Font /Subtype /Type0 /BaseFont /Foo /Encoding {encoding} \
                     /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Foo \
                     /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
                     >>] >>"
                )
                .into_bytes(),
                stream(
                    "/Type /CMap /CMapName /Own",
                    format!(
                        "begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange \
                         1 begincidrange <0000> <FFFF> 0 endcidrange {entries} endcmap"
                    )
                    .as_bytes(),
                ),
            ],
        )
    };
    let own = |entries: &str| type0("/U 24 Tf <0048> Tj", "7 0 R", entries);
    let glyph = |base: &str| {
        let mut pdf = type3("0 0 0 1 k BT /F 30 Tf 10 10 Td (o) Tj ET");
        let font = TYPE3.replace("/Encoding <<", &format!("/Encoding << {base}"));
        assert!(font.contains(base), "{font}");
        pdf.objects[0] = font.into_bytes();
        pdf
    };
    vec![
        (
            "cmap_unknown",
            type0("/G gs (H) Tj /U 24 Tf (I) Tj", "/Foo-H", ""),
            type0("(H) Tj (I) Tj", "/Foo-H", ""),
            vec![
                "gs: /Font ExtGState: font not loaded (CMap /Foo-H is unknown".into(),
                "Tf: CMap /Foo-H is unknown".into(),
            ],
        ),
        (
            "cmap_entries",
            own("2 begincidrange <0002> <0001> 0 <0048> <0048> /X endcidrange"),
            own(""),
            vec!["CMap entries that hold a name".into()],
        ),
        (
            "t3_base",
            glyph("/BaseEncoding /Foo "),
            glyph(""),
            vec!["Type 3 font /BaseEncoding is not from Table 112".into()],
        ),
        (
            "tm_type",
            text("1 0 0 1 (x) 0 Tm "),
            text(""),
            vec!["invalid operand type for Tm".into()],
        ),
        (
            "calgray_no_white",
            gray(""),
            gray("/WhitePoint [0.9642 1 0.8249] "),
            vec!["CalGray without /WhitePoint".into()],
        ),
        (
            "fill_in_text",
            page("BT 10 10 30 30 re f ET", "", Vec::new()),
            page("10 10 30 30 re f", "", Vec::new()),
            vec!["re inside a text object: drawn".into()],
        ),
        (
            "oc_number",
            image("/OC 5", samples),
            image("", samples),
            vec!["Do: /OC".into()],
        ),
        (
            "mesh_flag",
            mesh(b"\x03\x0a\x0a\x00"),
            mesh(b""),
            vec!["shading: type 4: the flag is above 2".into()],
        ),
        (
            "oc_left",
            image("/OC 5 /Filter /DCTDecode", b"\xff\xd8\xff\xd9"),
            page("0.3 0 0 0 k 0 0 100 100 re f", "", Vec::new()),
            vec!["Do: /OC".into()],
        ),
        (
            "font_left",
            unread("(aa) Tj"),
            unread(""),
            vec!["Tj".into()],
        ),
        (
            "annot_left",
            annotated("/OC 5 /BBox [0 0 (x) 30]"),
            page("", "", Vec::new()),
            vec!["annotation".into()],
        ),
    ]
}

/// The T4 rows of S1-102: the case, its twin and the note texts the case writes.
fn twin_rows() -> Vec<(&'static str, Pdf, Pdf, Vec<String>)> {
    let mut rows = Vec::new();
    // K1: one page with every broken colour operator between a cyan reference and the paint.
    let reference = "/DeviceCMYK cs 1 0 0 0 sc /DeviceCMYK CS 1 0 0 0 SC";
    let paint = "10 10 30 30 re f 20 w 10 70 m 40 70 l S";
    let broken: Vec<&str> = COLOUR.iter().map(|(op, _)| *op).collect();
    rows.push((
        "colour_all",
        page(
            &format!("{reference} {} {paint}", broken.join(" ")),
            "",
            Vec::new(),
        ),
        page(&format!("{reference} {paint}"), "", Vec::new()),
        COLOUR
            .iter()
            .map(|(_, text)| format!("{text}: operator skipped"))
            .collect(),
    ));
    // K2: `"` at size 0 with Helvetica (`txt_dq0_h`). Its twin writes out the word and character
    // spacing, the line move of `"` and the advance of `(o)` at `30 Tc` by ISO 32000-2 9.4.4 (D4 of
    // S1-118): the valid input is read by the standard, with no repair.
    let helvetica = || vec![b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()];
    rows.push((
        "txt_dq0_h",
        page(
            "BT 0 0 0 1 k 30 TL /H 0 Tf 10 70 Td 0 30 (o) \" /H 20 Tf (oo) Tj ET",
            "/Font << /H 5 0 R >>",
            helvetica(),
        ),
        page(
            "BT 0 0 0 1 k 30 TL /H 0 Tf 10 70 Td 0 Tw 30 Tc T* 30 0 Td /H 20 Tf (oo) Tj ET",
            "/Font << /H 5 0 R >>",
            helvetica(),
        ),
        Vec::new(),
    ));
    // S1-309-P2: an unfiltered inline image whose `EI` is not at its W·H bytes. 6 bytes too many are
    // skipped as data (§8.9.7); an `/L` that holds ends short data: the whole rows of its 54 bytes
    // are painted, those below are not, and the content after `EI` is drawn. gs fills them from the
    // bytes past `EI` (measure `i_short_l36`).
    let inline = |place: &str, size: &str, data: &[u8], tail: &str| {
        let head = format!("q {place} cm BI /W 12 {size} /CS /G /BPC 8 ");
        let body = [head.as_bytes(), data, b"\nEI Q"].concat();
        e1_page(None, vec![], "", &body, tail)
    };
    let id = |data: &[u8]| [&b"ID "[..], data].concat();
    let (unit, full) = ("48 0 0 24 4 4", e1_pattern(0));
    rows.push((
        "inl_longer",
        inline(unit, "/H 6", &id(&[&full[..], b"abcdef"].concat()), ""),
        inline(unit, "/H 6", &id(&full), ""),
        vec!["inline image without a filter: 6 bytes after its W·H bytes skipped".into()],
    ));
    rows.push((
        "inl_half_l",
        inline(unit, "/H 6 /L 54", &id(&e1_half()), E1_SENTINEL),
        inline("48 0 0 16 4 12", "/H 4", &id(&full[..48]), E1_SENTINEL),
        vec![E1_ROWS.into()],
    ));
    // K3: a form cycle through another form (`form_cycle`); the twin without the repeated `Do`.
    let cycle = |repeat: &str| {
        page(
            "/X1 Do",
            "/XObject << /X1 5 0 R >>",
            vec![
                form_object(
                    "/Resources << /XObject << /X2 6 0 R >> >>",
                    b"0 0 0 1 k 10 10 30 30 re f /X2 Do",
                ),
                form_object(
                    "/Resources << /XObject << /X1 5 0 R >> >>",
                    format!("1 0 0 0 k 30 30 30 30 re f {repeat} 0 1 0 0 k 60 60 30 30 re f")
                        .as_bytes(),
                ),
            ],
        )
    };
    rows.push((
        "form_cycle",
        cycle("/X1 Do"),
        cycle(""),
        vec![FORM_LOOP.into()],
    ));
    // K4: `/Nope` at each of the six sites, each category dictionary present (`undef_*`).
    let resources = "/ColorSpace << /C0 /DeviceGray >> /ExtGState << /E << /ca 0.5 >> >> \
                     /Pattern << >> /Shading << >> /XObject << /X1 5 0 R >> /Properties << >>";
    let undef = |content: &str| {
        page(
            content,
            resources,
            vec![form_object("", b"0 1 0 0 k 0 0 5 5 re f")],
        )
    };
    rows.push((
        "undef_all",
        undef(
            "1 0 0 0 k /Nope cs /Nope gs /Nope sh /Nope Do /OC /Nope BDC 0 0 0 1 k 10 10 30 30 \
             re f EMC q /Pattern cs /Nope scn 50 50 30 30 re f Q 1 0 0 0 k 60 10 30 30 re f",
        ),
        undef(
            "1 0 0 0 k 0 0 0 1 k 10 10 30 30 re f q /Pattern cs 50 50 30 30 re f Q 1 0 0 0 k 60 \
             10 30 30 re f",
        ),
        vec![
            "cs: resource /ColorSpace /Nope not found".into(),
            "gs: resource /ExtGState /Nope not found".into(),
            "sh: resource /Shading /Nope not found".into(),
            "Do: resource /XObject /Nope not found".into(),
            "BDC /OC: property /Nope not found: visible".into(),
            "scn: resource /Pattern /Nope not found".into(),
        ],
    ));
    // S1-117 P1, T1 (measure `s1117_names`, `cs_cat_a`, `do_cat_a`): K4 without the category
    // dictionary, `/ColorSpace` at `cs` and `/XObject` at `Do`; the twin is the page without the
    // operator.
    rows.push((
        "nodict_cs",
        page("/Nope cs 10 10 30 30 re f", "", Vec::new()),
        page("10 10 30 30 re f", "", Vec::new()),
        vec!["cs: resource /ColorSpace /Nope not found".into()],
    ));
    rows.push((
        "nodict_do",
        page(
            "/Nope Do 0 0 0 1 k 10 10 30 30 re f",
            "/ExtGState << >>",
            Vec::new(),
        ),
        page("0 0 0 1 k 10 10 30 30 re f", "/ExtGState << >>", Vec::new()),
        vec!["Do: resource /XObject /Nope not found".into()],
    ));
    // S1-102 P2, D5: K4 on a dangling resource item (`99 0 R`, no such object) at each of the
    // four sites, as on a name the resources do not hold (measure `s1102_p2_k4`).
    let dangling = "/ColorSpace << /C 99 0 R >> /ExtGState << /G 99 0 R >> /Shading << /S 99 0 R \
                    >> /Pattern << /P 99 0 R >>";
    rows.push((
        "dang_all",
        page(
            "1 0 0 0 k /C cs /G gs /S sh 0 0 0 1 k 10 10 30 30 re f q /Pattern cs /P scn 50 50 30 \
             30 re f Q 1 0 0 0 k 60 10 30 30 re f",
            dangling,
            Vec::new(),
        ),
        page(
            "1 0 0 0 k 0 0 0 1 k 10 10 30 30 re f q /Pattern cs 50 50 30 30 re f Q 1 0 0 0 k 60 \
             10 30 30 re f",
            dangling,
            Vec::new(),
        ),
        vec![
            "cs: resource /ColorSpace /C not found".into(),
            "gs: resource /ExtGState /G not found".into(),
            "sh: resource /Shading /S not found".into(),
            "scn: resource /Pattern /P not found".into(),
        ],
    ));
    // K5: numbers in exponent form in content (`exp_forms`).
    rows.push((
        "exp_forms",
        page("1 0 0 0 k .6e2 1E+1 3.e1 3000e-2 re f", "", Vec::new()),
        page("1 0 0 0 k 60 10 30 30 re f", "", Vec::new()),
        vec![EXPONENT.into()],
    ));
    // K6: a form with `/XXXDecode` (`xform_XXXDecode`); the twin without its `Do`.
    let xform = |content: &str| {
        page(
            content,
            "/XObject << /X1 5 0 R >>",
            vec![form_object(
                "/Filter /XXXDecode",
                b"0 0 0 1 k 10 10 30 30 re f",
            )],
        )
    };
    rows.push((
        "xform_XXXDecode",
        xform("/X1 Do 1 0 0 0 k 60 60 30 30 re f"),
        xform("1 0 0 0 k 60 60 30 30 re f"),
        vec!["Do: form with filter /XXXDecode: the form is not drawn".into()],
    ));
    // K7, K8 on four paths of measure `s1102_kinds`; gs draws none of the images, so the twin has
    // no image.
    const BACK: &str = "0.3 0 0 0 k 0 0 100 100 re f";
    const PLACE: &str = "q 40 0 0 40 30 50 cm /Im1 Do Q";
    const IMAGE2: &str = "/Type /XObject /Subtype /Image /Width 2 /Height 2";
    let gray4: &[u8] = b"\x10\x80\xc0\xff";
    let png: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let ffffd8: &[u8] = b"\xff\xff\xd8\xff\xe0\x00\x10JFIF\x00";
    let back = || page(BACK, "", Vec::new());
    let with_image =
        |content: &str, objects: Vec<Vec<u8>>| page(content, "/XObject << /Im1 5 0 R >>", objects);
    let gray = format!("{IMAGE2} /ColorSpace /DeviceGray /BitsPerComponent 8");
    rows.push((
        "smask_XXXDecode",
        with_image(
            &format!("{BACK} {PLACE}"),
            vec![
                stream(&format!("{gray} /SMask 6 0 R"), gray4),
                stream(&format!("{gray} /Filter /XXXDecode"), b"\x00\xff\xff\x00"),
            ],
        ),
        back(),
        vec![XXX_DRAWN.into()],
    ));
    rows.push((
        "mask_png",
        with_image(
            &format!("{BACK} {PLACE}"),
            vec![
                stream(&format!("{gray} /Mask 6 0 R"), gray4),
                stream(
                    &format!("{IMAGE2} /ImageMask true /BitsPerComponent 1 /Filter /DCTDecode"),
                    png,
                ),
            ],
        ),
        back(),
        vec![DCT_FAILED.into()],
    ));
    rows.push((
        "imask_ffffd8",
        with_image(
            &format!("{BACK} 0 0 0 1 k {PLACE}"),
            vec![stream(
                &format!("{IMAGE2} /ImageMask true /BitsPerComponent 1 /Filter /DCTDecode"),
                ffffd8,
            )],
        ),
        page(&format!("{BACK} 0 0 0 1 k"), "", Vec::new()),
        vec![DCT_FAILED.into()],
    ));
    let after = "0 0 0 1 k 60 10 30 30 re f";
    rows.push((
        "inline_after_XXXDecode",
        page(
            &format!(
                "{BACK} q 40 0 0 40 30 50 cm BI /W 2 /H 2 /CS /G /BPC 8 /F /XXXDecode ID \
                 1234 EI Q {after}"
            ),
            "",
            Vec::new(),
        ),
        page(
            &format!("{BACK} q 40 0 0 40 30 50 cm Q {after}"),
            "",
            Vec::new(),
        ),
        vec![XXX_DRAWN.into()],
    ));
    // K9: DCT data with SOI and no image (`dct_soi_eoi`).
    rows.push((
        "dct_soi_eoi",
        image("/Filter /DCTDecode", b"\xff\xd8\xff\xd9"),
        back(),
        vec![DCT_FAILED.into()],
    ));
    // DCT data that end early are drawn as decoded (S1-309-P2, decision 1): without EOI
    // (`dctg_noeoi`; gs draws it as the whole JPEG, `dctg_ok`), and with the scan cut
    // (`dctg_trunc`), also as a stencil `/Mask`, an `/SMask` and an `/SMask` with `/Matte` (shapes
    // of measures `ends` and `mask`). The twin has the same data closed by EOI.
    let full = bytes(&GRAY_JPEG);
    let cut = full[..GRAY_SCAN + 250].to_vec();
    let closed = [&cut[..], b"\xff\xd9"].concat();
    let ends_early = || vec![DCT_ENDS_EARLY.into()];
    rows.push((
        "dctg_noeoi",
        gray32(&full[..full.len() - 2]),
        gray32(&full),
        ends_early(),
    ));
    rows.push(("dctg_trunc", gray32(&cut), gray32(&closed), ends_early()));
    let ramp: Vec<u8> = (0..32 * 32).map(|i| (i % 32 * 8) as u8).collect();
    let image32 = "/Type /XObject /Subtype /Image /Height 32";
    let gray32_dict = "/Width 32 /ColorSpace /DeviceGray /BitsPerComponent 8";
    for (name, key, mask) in [
        (
            "mask_dct_trunc",
            "/Mask",
            "/Width 256 /ImageMask true /BitsPerComponent 1".to_string(),
        ),
        ("smask_dct_trunc", "/SMask", gray32_dict.to_string()),
        (
            "matte_dct_trunc",
            "/SMask",
            format!("{gray32_dict} /Matte [0]"),
        ),
    ] {
        let masked = |data: &[u8]| {
            with_image(
                &format!("{BACK} {PLACE}"),
                vec![
                    stream(&format!("{image32} {gray32_dict} {key} 6 0 R"), &ramp),
                    stream(&format!("{image32} {mask} /Filter /DCTDecode"), data),
                ],
            )
        };
        rows.push((name, masked(&cut), masked(&closed), ends_early()));
    }
    // S1-112 P1, T5 (`w_only_lit` of measure `s1112_hexmodel`): the bad hexadecimal
    // string is no operand, its rest is read on and its `>` ignored; the page is drawn as the
    // twin without the broken tokens, the two notes in `repairs`.
    rows.push((
        "hex_read_on",
        page(
            "BT 0 0 0 1 k /H 20 Tf 10 40 Td <G(B)> Tj ET",
            "/Font << /H 5 0 R >>",
            helvetica(),
        ),
        page(
            "BT 0 0 0 1 k /H 20 Tf 10 40 Td (B) Tj ET",
            "/Font << /H 5 0 R >>",
            helvetica(),
        ),
        vec![
            "hexadecimal string with an invalid character: no operand, read on after its bad \
             pair"
                .into(),
            "closing delimiter > without an opening one: ignored".into(),
        ],
    ));
    // T2 of S1-121 (measure `s1121_kinds`): an image XObject without `/ColorSpace` (`e5_absent`,
    // D2) and with a four-member `/Indexed` space whose lookup is null (`ix_image`, D3), the
    // twin without the `Do`; `cs` of an `/Indexed` space without a table, with each of the two
    // texts (`ix_absent`, three members; `ix_null`), the twin without the `cs`.
    let image_page = |space: &str, draw: bool| {
        page(
            if draw {
                "0.3 0 0 0 k 0 0 100 100 re f q 40 0 0 40 30 50 cm /Im1 Do Q"
            } else {
                "0.3 0 0 0 k 0 0 100 100 re f"
            },
            "/XObject << /Im1 5 0 R >>",
            vec![stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 {space}"
                ),
                b"\x01",
            )],
        )
    };
    rows.push((
        "e5_absent",
        image_page("", true),
        image_page("", false),
        vec!["image XObject without /ColorSpace: not drawn".into()],
    ));
    let indexed = "/ColorSpace [/Indexed /DeviceGray 1 null]";
    rows.push((
        "ix_image",
        image_page(indexed, true),
        image_page(indexed, false),
        vec!["Do: image: Indexed table is neither a string nor a stream".into()],
    ));
    let space = |lookup: &str, set: bool| {
        page(
            &format!("{}0 sc 10 10 30 30 re f", if set { "/CS0 cs " } else { "" }),
            &format!("/ColorSpace << /CS0 [/Indexed /DeviceCMYK 0{lookup}] >>"),
            Vec::new(),
        )
    };
    rows.push((
        "ix_absent",
        space("", true),
        space("", false),
        vec!["cs: Indexed has no table".into()],
    ));
    rows.push((
        "ix_null",
        space(" null", true),
        space(" null", false),
        vec!["cs: Indexed table is neither a string nor a stream".into()],
    ));
    // Since S1-138 (D1, D2; measures `s1138_spaces`, `s1138_more`): an image XObject in a
    // three-member `/Indexed` space is not drawn, and `cs` of a Pattern space whose base is an
    // `/Indexed` without a table is skipped (both refused by S1-121 as not measured).
    let three = "/ColorSpace [/Indexed /DeviceRGB 1]";
    rows.push((
        "ix_three_image",
        image_page(three, true),
        image_page(three, false),
        vec!["Do: image: Indexed has no table".into()],
    ));
    let nested = |set: bool| {
        page(
            &format!("{}0 sc 10 10 30 30 re f", if set { "/CS0 cs " } else { "" }),
            "/ColorSpace << /CS0 [/Pattern [/Indexed /DeviceRGB 1]] >>",
            Vec::new(),
        )
    };
    rows.push((
        "ix_nested_pattern",
        nested(true),
        nested(false),
        vec!["cs: Indexed has no table".into()],
    ));
    // An XObject of `/Subtype /PS` without `/BBox`, `/Width` and `/Height` is not drawn, as gs
    // does (measure `s1165_main`, `xs_ps`); the twin without the `Do`.
    let ps = |draw: bool| {
        page(
            if draw {
                "0.3 0 0 0 k 0 0 100 100 re f q 40 0 0 40 30 50 cm /X1 Do Q"
            } else {
                "0.3 0 0 0 k 0 0 100 100 re f"
            },
            "/XObject << /X1 5 0 R >>",
            vec![stream("/Type /XObject /Subtype /PS", b"0 0 moveto")],
        )
    };
    rows.push((
        "xs_ps",
        ps(true),
        ps(false),
        vec!["XObject of /Subtype /PS without /BBox, /Width and /Height: not drawn".into()],
    ));
    rows.extend(icc_count_rows());
    rows.extend(short_table_rows());
    rows.extend(unread_rows());
    rows.extend(told_rows());
    rows.extend(shading_rows());
    rows
}

/// A type 4 mesh of one triangle over [10 40] × [10 40]: 8 bits, coordinates by `/Decode [0 100 0
/// 100 …]`, one colour value per vertex; `keys` is the colour space, the rest of `/Decode` is
/// `colours`.
fn triangle(keys: &str, colours: &str, values: [u8; 3]) -> Vec<u8> {
    let [a, b, c] = values;
    stream(
        &format!(
            "/ShadingType 4 {keys} /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 \
             /Decode [0 100 0 100 {colours}]"
        ),
        &[0, 0, 0, a, 0, 255, 0, b, 0, 0, 255, c],
    )
}

/// T1 of brief S1-309 P1: broken shadings drawn by the measured reading (`p1`, `p1b`) against the
/// page that spells the reading out, each with its record ([`told`], [`told_code`]). A mesh
/// `/Decode` of an odd length and one without the pair of `t` against the array filled with 0; the
/// function is cyan at 0, so a shading left out is not its twin. A short `/Indexed` table against
/// the padded one, at `sh` and in a pattern fill, whose record is the fill's. A lattice with one
/// vertex of its last row (`cut_r2g1` of the measure `p1b`) against its whole rows and the cell up
/// to the vertex above the first missing one (`cut_r2g1_st`).
fn shading_rows() -> Vec<(&'static str, Pdf, Pdf, Vec<String>)> {
    let sh = |shading: Vec<u8>| {
        page(
            "10 10 30 30 re W n /S sh",
            "/Shading << /S 5 0 R >>",
            vec![shading],
        )
    };
    let gray = |colours: &str| sh(triangle("/ColorSpace /DeviceGray", colours, [64, 128, 192]));
    let function = |colours: &str| {
        let keys = "/ColorSpace /DeviceCMYK /Function << /FunctionType 2 /Domain [0 1] \
                    /C0 [1 0 0 0] /C1 [0 1 0 0] /N 1 >>";
        sh(triangle(keys, colours, [64, 128, 192]))
    };
    // The colours of the vertices: an entry the table holds, one cut inside, one it has not.
    let indexed = |table: &str| {
        let keys = format!("/ColorSpace [/Indexed /DeviceCMYK 2 <{table}>]");
        triangle(&keys, "0 255", [0, 1, 2])
    };
    let fill = |shading: Vec<u8>| {
        page(
            "/Pattern cs /P scn 10 10 30 30 re f",
            "/Pattern << /P << /PatternType 2 /Shading 5 0 R >> >>",
            vec![shading],
        )
    };
    let lattice = |rows: &[&[(usize, usize)]]| {
        // Vertex `i` of row `r`: its place, 16 bits each, and its colour, 8 bits each.
        let vertex = |&(r, i): &(usize, usize)| {
            let x = [[8, 40, 70], [20, 52, 92], [6, 46, 80]][r][i];
            let y = [6, 28, 50][r];
            let level = |percent: usize| (percent * 255 / 100) as u8;
            let place = [x, y].map(|v: u32| ((v * 65535 / 100) as u16).to_be_bytes());
            let mut bytes = place.concat();
            bytes.extend([
                level(15 + 17 * r),
                level(20 + 20 * i),
                level(90 - 20 * r),
                0,
            ]);
            bytes
        };
        let data: Vec<u8> = rows
            .iter()
            .flat_map(|row| row.iter())
            .flat_map(vertex)
            .collect();
        let keys = format!(
            "/ShadingType 5 /ColorSpace /DeviceCMYK /BitsPerCoordinate 16 /BitsPerComponent 8 \
             /VerticesPerRow {} /Decode [0 100 0 100 0 1 0 1 0 1 0 1]",
            rows[0].len()
        );
        stream(&keys, &data)
    };
    let whole = [[(0, 0), (0, 1), (0, 2)], [(1, 0), (1, 1), (1, 2)]];
    let cut = lattice(&[&whole[0], &whole[1], &[(2, 0)]]);
    let ends = lattice(&[&whole[1][..2], &[(2, 0), (1, 1)]]);
    let (short, padded) = ("FF00000000FF", "FF00000000FF000000000000");
    let table = || vec![format!("shading: {SHORT_TABLE}")];
    vec![
        (
            "mesh_short_table",
            sh(indexed(short)),
            sh(indexed(padded)),
            table(),
        ),
        (
            "fill_short_table",
            fill(indexed(short)),
            fill(indexed(padded)),
            table(),
        ),
        (
            "cut_r2g1",
            page("/S sh", "/Shading << /S 5 0 R >>", vec![cut]),
            page(
                "/S sh /S2 sh",
                "/Shading << /S 5 0 R /S2 6 0 R >>",
                vec![lattice(&[&whole[0], &whole[1]]), ends],
            ),
            vec!["shading: type 5: an incomplete lattice row".into()],
        ),
        ("mesh_decode_odd", gray("0.4"), gray("0.4 0"), Vec::new()),
        (
            "mesh_decode_no_t",
            function(""),
            function("0 0"),
            Vec::new(),
        ),
    ]
}

/// T3 of brief S1-309 P1: a broken value of a shading's dictionary read by its rule is a repair of
/// each object drawn with it. Five `sh`, the first two with the same defect, which the page notes
/// once: five records in the content's order. No raster shows it: the picture is the reading's.
#[test]
fn dictionary_values_of_shadings_are_repairs_of_each_object() {
    const FUNCTION: &str = "/Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>";
    let rows: [(&str, &str, &str); 5] = [
        (
            "/S1 sh",
            "/ShadingType 2 /Coords [0 0 100 0] /BBox [0 0 50 100 7]",
            "/BBox",
        ),
        (
            "/S2 sh",
            "/ShadingType 2 /Coords [0 0 0 100] /BBox [50 0 100 100 7]",
            "/BBox",
        ),
        (
            "/S3 sh",
            "/ShadingType 3 /Coords [50 50 0 50 50 40] /Domain [0 1 0 1]",
            "/Domain",
        ),
        (
            "/S4 sh",
            "/ShadingType 2 /Coords [0 0 100 0] /Extend [true]",
            "/Extend",
        ),
        ("/S5 sh", "/ShadingType 2 /Coords [10 20 90]", "/Coords"),
    ];
    let content = rows.map(|(paint, ..)| paint).join(" ");
    let shadings = rows
        .iter()
        .map(|(_, keys, _)| format!("<< {keys} /ColorSpace /DeviceGray {FUNCTION} >>").into_bytes())
        .collect();
    let pdf = page(
        &content,
        "/Shading << /S1 5 0 R /S2 6 0 R /S3 7 0 R /S4 8 0 R /S5 9 0 R >>",
        shadings,
    );
    let rendered = run(&pdf, false).expect("drawn");
    assert!(rendered.repairs.is_empty(), "{:?}", rendered.repairs);
    let got: Vec<_> = (rendered.repaired.list.iter())
        .map(|r| (r.kind, r.reason, r.code, r.offset, r.text.split(' ').next()))
        .collect();
    let want = rows.map(|(paint, _, key)| {
        let at = content.find(paint);
        (Painted::Shading, "shading", "pdf.content", at, Some(key))
    });
    assert_eq!(got, want, "{:#?}", rendered.repaired);
}

/// The D1 note of brief S1-168 for the font `/FooSans`.
const UNREAD: &str = "font /FooSans: embedded program not read (sfnt: table past the end of the program): read as not embedded";

/// T2 of brief S1-168, D1 (measure `s1168_bk`, `bk_tt_trunc`, `bk_t0_trunc`): a `/TrueType` font
/// and a `/Type0` font over a `/CIDFontType2` whose `/FontFile2` is the first 3,000 bytes of
/// Liberation Sans, against their twins without the program, at 72 ppi.
fn unread_rows() -> Vec<(&'static str, Pdf, Pdf, Vec<String>)> {
    let lib = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf"),
    )
    .expect("Liberation Sans");
    let program = stream(&format!("/Length1 {}", 3000), &lib[..3000]);
    let descriptor = |embedded: bool, file: u32| {
        format!(
            "<< /Type /FontDescriptor /FontName /FooSans /Flags 32 /FontBBox [0 -200 1000 900] \
             /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80{} >>",
            if embedded {
                format!(" /FontFile2 {file} 0 R")
            } else {
                String::new()
            }
        )
        .into_bytes()
    };
    let widths = vec!["556"; 95].join(" ");
    let simple = |embedded: bool| {
        page(
            "BT /F1 24 Tf 10 40 Td (Ham) Tj (burg) Tj ET",
            "/Font << /F1 5 0 R >>",
            vec![
                format!(
                    "<< /Type /Font /Subtype /TrueType /BaseFont /FooSans /FirstChar 32 \
                     /LastChar 126 /Widths [{widths}] /Encoding /WinAnsiEncoding \
                     /FontDescriptor 6 0 R >>"
                )
                .into_bytes(),
                descriptor(embedded, 7),
                program.clone(),
            ],
        )
    };
    let type0 = |embedded: bool| {
        page(
            "BT /F1 24 Tf 10 40 Td <002B0044> Tj <0050> Tj ET",
            "/Font << /F1 5 0 R >>",
            vec![
                b"<< /Type /Font /Subtype /Type0 /BaseFont /FooSans /Encoding /Identity-H \
                   /DescendantFonts [7 0 R] >>"
                    .to_vec(),
                descriptor(embedded, 8),
                b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /FooSans /CIDSystemInfo \
                   << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
                   /FontDescriptor 6 0 R /DW 556 /CIDToGIDMap /Identity >>"
                    .to_vec(),
                program.clone(),
            ],
        )
    };
    vec![
        (
            "d1_tt_trunc",
            simple(true),
            simple(false),
            vec![UNREAD.into()],
        ),
        (
            "d1_t0_trunc",
            type0(true),
            type0(false),
            vec![UNREAD.into()],
        ),
    ]
}

/// T2 of brief S1-168, D1: the D1 note once in `repairs` for two shows, no class 2 "is not
/// embedded" note where the twin has one, and the CJK count of glyphs drawn blank as the twin's.
/// Catches the note missing, repeated per glyph or doubled by the class 2 note, and the blank
/// count lost for a Type 0 fallback.
fn unread_notes(name: &str, rendered: &Rendered, expected: &Rendered) {
    let unread = rendered
        .repairs
        .iter()
        .filter(|w| w.text.starts_with(UNREAD))
        .count();
    assert_eq!(unread, 1, "{name}: {:?}", rendered.repairs);
    let not_embedded = |r: &Rendered| {
        r.warnings
            .iter()
            .any(|w| w.text.contains("is not embedded"))
    };
    assert!(
        !not_embedded(rendered) && not_embedded(expected),
        "{name}: {:?} {:?}",
        rendered.warnings,
        expected.warnings
    );
    let blank = |r: &Rendered| -> Vec<String> {
        r.warnings
            .iter()
            .filter(|w| w.text.contains(ifpdf_render::SUBSTITUTE_CJK_BLANK))
            .map(|w| w.text.clone())
            .collect()
    };
    assert_eq!(blank(rendered), blank(expected), "{name}");
    if name == "d1_t0_trunc" {
        assert_eq!(blank(expected).len(), 1, "{name}: {:?}", expected.warnings);
    }
}

/// The note of an `/Indexed` table shorter than (hival + 1)·m bytes (brief S1-148, D7).
const SHORT_TABLE: &str = "Indexed table is shorter than (hival + 1)·m bytes";

/// T2 of S1-148 (D7; measure `s1148` `sh_sc1`): a short `/Indexed` table at `1 sc` against its
/// twin padded with zeros (the render's fill path). Catches a fallback that is not zero-padded, or
/// a fill path that drops the mark (the page refused). The palette path is
/// `image_palette.rs` `short_table_is_the_same_repair_with_interpolate`; the cut `None` of D5 is
/// `cases.rs` `null_byte_in_name_is_the_name_up_to_it` (diff review P1).
fn short_table_rows() -> Vec<(&'static str, Pdf, Pdf, Vec<String>)> {
    let filled = |table: &str| {
        page(
            "/CS0 cs 1 sc 10 10 30 30 re f",
            &format!("/ColorSpace << /CS0 [/Indexed /DeviceCMYK 1 <{table}>] >>"),
            Vec::new(),
        )
    };
    vec![(
        "sh_sc1",
        filled("FF000000"),
        filled("FF00000000000000"),
        vec![format!("cs: {SHORT_TABLE}")],
    )]
}

/// T2 of S1-138 (D6; measures `s1138_more`, `s1138_third`): an ICCBased space whose `/N`
/// disagrees with its profile against its twin in the valid space of the profile's count P. Each
/// row is one code path the interpreter's tests cannot see: the operands taken from the top, the
/// samples per pixel and the `/Indexed` lookup stride by P, the first min(N, P) components from
/// the first operands with K 0 (ISO 32000-2 Table 73; gs keeps 1.0 there, a departure).
fn icc_count_rows() -> Vec<(&'static str, Pdf, Pdf, Vec<String>)> {
    use common::{ISOCOATED, SRGB};
    const SRGB_N4: &str = "ICCBased /N 4 does not match the 3-component profile";
    const COATED_N3: &str = "ICCBased /N 3 does not match the 4-component profile";
    let filled = |space: &str, fill: &str, n: u8, profile: &[u8]| {
        page(
            &format!("/CS0 cs {fill} sc 10 10 30 30 re f"),
            &format!("/ColorSpace << /CS0 {space} >>"),
            vec![stream(&format!("/N {n}"), profile)],
        )
    };
    let image = |n: u8, data: &[u8]| {
        page(
            "q 40 0 0 20 30 50 cm /Im1 Do Q",
            "/XObject << /Im1 5 0 R >>",
            vec![
                stream(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                     /ColorSpace [/ICCBased 6 0 R]",
                    data,
                ),
                stream(&format!("/N {n}"), SRGB),
            ],
        )
    };
    let group = |n: u8| {
        page(
            "0.2 0.6 0.3 0.1 k 0 0 100 100 re f /X0 Do",
            "/XObject << /X0 5 0 R >>",
            vec![
                form_object(
                    "/Resources << /ExtGState << /GS0 << /BM /Multiply /ca 0.8 >> >> >> \
                     /Group << /S /Transparency /I true /CS [/ICCBased 6 0 R] >>",
                    b"q /GS0 gs 1 0 0 rg 10 10 60 60 re f 0 0 1 rg 30 30 60 60 re f Q",
                ),
                stream(&format!("/N {n}"), SRGB),
            ],
        )
    };
    let icc = "[/ICCBased 5 0 R]";
    vec![
        (
            "icc_n4rgb_a",
            filled(icc, "0.5 0 0 1", 4, SRGB),
            filled(icc, "0 0 1", 3, SRGB),
            vec![SRGB_N4.into()],
        ),
        (
            "icc_n4rgb_w2",
            image(4, b"\xff\x00\x00\x00\x00\xff\x00\x00"),
            image(3, b"\xff\x00\x00\x00\x00\xff"),
            vec![SRGB_N4.into()],
        ),
        (
            "n_ixicc",
            filled(
                "[/Indexed [/ICCBased 5 0 R] 1 <0000FF00FF000000>]",
                "1",
                4,
                SRGB,
            ),
            filled(
                "[/Indexed [/ICCBased 5 0 R] 1 <0000FF00FF00>]",
                "1",
                3,
                SRGB,
            ),
            vec![SRGB_N4.into()],
        ),
        (
            "icc_n3cmyk_a",
            filled(icc, "0.2 0.4 0.6 0.8", 3, ISOCOATED),
            filled(icc, "0.2 0.4 0.6 0", 4, ISOCOATED),
            vec![COATED_N3.into()],
        ),
        // A group `/CS` is outside D6's sites (brief "Sites"; diff review P1, F1): it blends by
        // its profile as before S1-138, so `/N` 4 on an RGB profile draws as `/N` 3.
        ("grp_icc_n4rgb", group(4), group(3), Vec::new()),
    ]
}

/// A page with the 32 × 32 gray DCT image `/Im1` of measure `s1102_kinds` (`dctg_*`).
fn gray32(data: &[u8]) -> Pdf {
    page(
        "0.3 0 0 0 k 0 0 100 100 re f q 40 0 0 40 30 50 cm /Im1 Do Q",
        "/XObject << /Im1 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 32 /Height 32 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /DCTDecode",
            data,
        )],
    )
}

/// T5. One case per narrowing: another operator with an invalid operand type (a JPEG after one
/// `00` byte is drawn since S1-172 D1, T1), the filter `/BrotliDecode`, a soft mask group running
/// `Do` on its own form; of S1-102: K9 on an `/ImageMask true` image XObject. Since S1-263 P5
/// (coordinator ruling on the step 4 stop) each is drawn in the normal reading with its note
/// (the object skipped or left out), and under the stop variant keeps its `render.not_ready`
/// naming the kind; the `R7+` kind is left out in every reading. The image of
/// `flate_reserved_smask` is left out with its record; the content after the bad inline image of
/// `inline_after_png` stays drawn with a `pdf.by_standard` note naming 8.9.7. Then two forms with a
/// filter outside the six names of K6: a `/BrotliDecode` form still `pdf.unsupported`, and a
/// filter array with an unknown first item skipped with the K6 note (S1-165 D8). Catches a kind
/// still failing the page by default, or the stop variant's refusal lost.
#[test]
fn narrowings_refuse_only_under_stop() {
    let gray = "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
                /BitsPerComponent 8";
    // K9 off the own data of an image XObject: `dct_soi` as an `/SMask`.
    let mut soi_smask = image("/SMask 6 0 R", b"\x10\x80\xc0\xff");
    soi_smask
        .objects
        .push(stream(&format!("{gray} /Filter /DCTDecode"), b"\xff\xd8"));
    // K9 on an `/ImageMask true` image XObject: not the own data of a sampled image (diff review
    // of S1-102 P1, item 1).
    let soi_stencil = page(
        "0.3 0 0 0 k 0 0 100 100 re f q 0 0 0 1 k 40 0 0 40 30 50 cm /Im1 Do Q",
        "/XObject << /Im1 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true \
             /BitsPerComponent 1 /Filter /DCTDecode",
            b"\xff\xd8\xff\xd9",
        )],
    );
    // An image's own `/SMask` whose Flate data holds its first row in a stored block that is not
    // the last, then a block of the reserved type 3 (RFC 1951, 3.2.3: BTYPE 11 is an error):
    // S1-165 D6 is not applied to soft masks, so it refuses as on `main` (coordinator ruling 4).
    let mut flate_smask = image("/SMask 6 0 R", b"\x10\x80\xc0\xff");
    flate_smask.objects.push(stream(
        &format!("{gray} /Filter /FlateDecode"),
        &[0x78, 0x01, 0x00, 0x02, 0x00, 0xfd, 0xff, 0x10, 0x80, 0x07],
    ));
    // `inline_after_png`: gs paints nothing more of the stream.
    let mut inline_png = page("", "", Vec::new());
    inline_png.content = [
        &b"q 40 0 0 40 30 50 cm BI /W 2 /H 2 /CS /G /BPC 8 /F /DCT ID "[..],
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR",
        b" EI Q 0 0 0 1 k 60 10 30 30 re f",
    ]
    .concat();
    let mask_loop = page(
        "q /SM gs 0 0 0 1 k 10 10 50 50 re f Q",
        "/ExtGState << /SM 5 0 R >>",
        vec![
            b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >>".to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
                 /CS /DeviceGray >> /Resources << /XObject << /G 6 0 R >> >>",
                b"1 g 0 0 100 100 re f /G Do",
            ),
        ],
    );
    // A mask group that runs `Do` on itself (refused) and a form that does the same (drawn): one
    // note text, and the refusal still names its kind (diff review of S1-96 P1, item 2).
    let mask_and_own = page(
        "q /SM gs 0 0 0 1 k 10 10 50 50 re f Q /X1 Do",
        "/ExtGState << /SM 5 0 R >> /XObject << /X1 7 0 R >>",
        vec![
            b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >>".to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency \
                 /CS /DeviceGray >> /Resources << /XObject << /G 6 0 R >> >>",
                b"1 g 0 0 100 100 re f /G Do",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << \
                 /X1 7 0 R >> >>",
                b"10 10 20 20 re f /X1 Do",
            ),
        ],
    );
    // S1-148 D7 (`sh_cs` with a shading at `sh`): the fill and, since S1-309 P1, the shading in the
    // same short `/Indexed` are drawn, each with its note, and the stop variant refuses for them.
    let short_sh = page(
        "/CS0 cs 1 sc 10 10 30 30 re f /Sh0 sh",
        "/ColorSpace << /CS0 [/Indexed /DeviceCMYK 1 <FF000000>] >> /Shading << /Sh0 5 0 R >>",
        vec![stream(
            "/ShadingType 4 /ColorSpace [/Indexed /DeviceCMYK 1 <FF000000>] /BitsPerCoordinate 8 \
             /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 100 0 100 0 1]",
            b"\x00\x00\x00\x00\x00\x64\x00\x01\x00\x00\x64\x01",
        )],
    );
    let cases: [(&str, Pdf, &str); 9] = [
        (
            "re",
            page("/A 10 10 10 re f", "", Vec::new()),
            "invalid operand type for re: operator skipped",
        ),
        (
            "brotli",
            image("/Filter /BrotliDecode", b"\x10\x80\xc0\xff"),
            "filter /BrotliDecode",
        ),
        ("inline_after_png", inline_png, DCT_FAILED),
        ("dct_soi_smask", soi_smask, DCT_FAILED),
        ("flate_reserved_smask", flate_smask, "FlateDecode"),
        ("imask_soi", soi_stencil, DCT_FAILED),
        ("mask_loop", mask_loop, FORM_LOOP),
        ("mask_and_own", mask_and_own, FORM_LOOP),
        ("sh_cs_sh", short_sh, SHORT_TABLE),
    ];
    let mut failed = Vec::new();
    for (name, pdf, kind) in cases {
        // The `R7+` kind (P5-5: `brotli`, `unmodelled`): left out in every reading, the note
        // drawn; gs does not stop on it either (`gsrep`: exit 0 under `-dPDFSTOPONERROR`).
        let r7 = (name == "brotli").then_some("render.unmodelled");
        if let Some(code) = r7 {
            for (reading, result) in [("normal", run(&pdf, false)), ("stop", run_stop(&pdf))] {
                match result {
                    Ok(rendered)
                        if (rendered.repairs.iter().chain(&rendered.warnings))
                            .any(|w| w.code == code && w.text.contains(kind)) => {}
                    other => failed.push(format!(
                        "{name}, {reading}: {code} {kind}: {:?}",
                        other.map(|r| (r.repairs, r.warnings))
                    )),
                }
            }
            continue;
        }
        if let Err(e) = drawn_unless_stop(
            name,
            run(&pdf, false),
            run_stop(&pdf),
            "pdf.gs_repair",
            kind,
        ) {
            failed.push(e);
        }
        // The ruling on the step 4 stop (measure `gsrep`): an image decoded with a repair note is
        // left out with its record (P5-5); the content after a bad inline image whose `EI` the
        // syntax found stays drawn with a `pdf.by_standard` note naming 8.9.7.
        let expected = match name {
            "flate_reserved_smask" => Some(("image_data", None)),
            "inline_after_png" => Some(("image_data", Some("(ISO 32000-2 8.9.7)"))),
            _ => None,
        };
        if let Some((reason, standard)) = expected {
            let rendered = run(&pdf, false).expect("drawn");
            let reasons: Vec<_> = rendered.omitted.list.iter().map(|o| o.reason).collect();
            let by_standard = rendered.warnings.iter().any(|w| {
                w.code == "pdf.by_standard" && standard.is_some_and(|c| w.text.contains(c))
            });
            if reasons != [reason] || by_standard != standard.is_some() {
                failed.push(format!("{name}: {reasons:?}, {:?}", rendered.warnings));
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    // A form with a filter outside the six names of K6, and a filter array whose first item is one
    // of them (diff review of S1-102 P1, item 2). S1-165 D8 (measure `s1165_main`, `uf_arr2`)
    // skips the form with the K6 note for an unknown name in an array: `Ok` with that note.
    // `/BrotliDecode` stays `pdf.unsupported`: gs 10.08 draws such a form when its data are Brotli
    // (measure `s1165_brotli`, `br_cli`, `br_gs`; coordinator ruling 3 of S1-165), so D8 leaves it
    // out like an image codec name.
    for (filter, expected) in [
        ("/BrotliDecode", Err("/BrotliDecode")),
        (
            "[/XXXDecode /FlateDecode]",
            Ok("Do: form with filter /XXXDecode: the form is not drawn"),
        ),
    ] {
        let form = page(
            "/X1 Do",
            "/XObject << /X1 5 0 R >>",
            vec![form_object(
                &format!("/Filter {filter}"),
                b"0 0 0 1 k 10 10 30 30 re f",
            )],
        );
        match (run(&form, false), expected) {
            (Err(error), Err(name)) => {
                assert_eq!(error.code(), "pdf.unsupported", "{filter}: {error}");
                assert!(error.to_string().contains(name), "{filter}: {error}");
            }
            (Ok(rendered), Ok(note)) => {
                let notes: Vec<_> = rendered
                    .repairs
                    .iter()
                    .map(|w| (w.code, w.text.as_str()))
                    .collect();
                assert_eq!(notes, [("pdf.gs_repair", note)], "{filter}");
            }
            (Ok(rendered), Err(_)) => panic!("{filter} form: drawn: {:?}", rendered.repairs),
            (Err(error), Ok(_)) => panic!("{filter} form: refused: {error}"),
        }
    }
}

// ---- S1-96 P2: image data shorter than its declared size (E1) ----

/// The `/Backdrop` space of `s196_e1_gen.py` (`BACK`).
const E1_BACK: &str = "[/Separation /Backdrop /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 \
                       0 0] /C1 [0 0 0 0.5] /N 1 >>]";
const E1_GRAY: &str = "/Type /XObject /Subtype /Image /Width 12 /Height 6 /ColorSpace /DeviceGray \
                       /BitsPerComponent 8";
const E1_MASK: &str = "/Type /XObject /Subtype /Image /ImageMask true /Width 12 /Height 6";
/// 1-bit rows of 2 bytes (`s196_e1_gen2.py`, `bits`): four whole rows and the first byte of row 4.
const E1_BITS: [u8; 9] = [0xA5, 0xA0, 0x5A, 0x50, 0xC3, 0xC0, 0xFF, 0xF0, 0x00];
const E1_INLINE: &[u8] = b"q 48 0 0 24 4 4 cm BI /W 12 /H 6 /CS /G /BPC 8 ID ";
const E1_SENTINEL: &str = " 0 0 0 1 k 52 0 4 4 re f";
const E1_ROWS: &str = "image: data is less than W·H";
const E1_PAST_EI: &str = "inline image without a filter: W·H bytes taken past EI";

/// The 12 × 6 8-bit pattern of `s196_e1_gen.py` (`value`), component `k`.
fn e1_pattern(k: usize) -> Vec<u8> {
    (0..6usize)
        .flat_map(|r| (0..12usize).map(move |c| ((37 + 29 * r + 17 * c + 61 * k) % 256) as u8))
        .collect()
}

/// "half" of `s196_e1_gen.py`: four whole rows and half of row 4 (54 bytes).
fn e1_half() -> Vec<u8> {
    e1_pattern(0)[..54].to_vec()
}

/// PNG Sub predictor rows (RFC 2083 §6.3) of `columns` bytes, bpp 1; a last partial row is
/// encoded over its own bytes, as `png(.., 1)` of `s196_e1_gen.py`.
fn e1_png_sub(data: &[u8], columns: usize) -> Vec<u8> {
    data.chunks(columns)
        .flat_map(|row| {
            std::iter::once(1u8).chain(
                row.iter()
                    .enumerate()
                    .map(|(j, &x)| x.wrapping_sub(if j > 0 { row[j - 1] } else { 0 })),
            )
        })
        .collect()
}

/// The page of `s196_e1_gen.py` (`page`): 56 × 32 pt, the Backdrop fill over it, `mid`, then
/// `body` (by default the image `/Im` at `48 0 0 24 4 4 cm`) and `tail`; objects 5 the Backdrop
/// space, 6 the image, 7… `extra`.
fn e1_page(image: Option<Vec<u8>>, extra: Vec<Vec<u8>>, mid: &str, body: &[u8], tail: &str) -> Pdf {
    let xobject = if image.is_some() {
        " /XObject << /Im 6 0 R >>"
    } else {
        ""
    };
    let mut pdf = Pdf::new("0 0 56 32", "");
    pdf.content = [
        format!("/Bk cs 1 scn 0 0 56 32 re f {mid}").as_bytes(),
        if body.is_empty() {
            b"q 48 0 0 24 4 4 cm /Im Do Q"
        } else {
            body
        },
        tail.as_bytes(),
    ]
    .concat();
    pdf.resources = format!("/ColorSpace << /Bk 5 0 R >>{xobject}");
    pdf.objects = vec![
        E1_BACK.as_bytes().to_vec(),
        image.unwrap_or_else(|| stream("", b"")),
    ];
    pdf.objects.extend(extra);
    pdf
}

/// An unfiltered inline 12 × 6 gray image of `data` after `E1_INLINE`.
fn e1_inline(data: &[u8], after: &[u8]) -> Vec<u8> {
    [E1_INLINE, data, after].concat()
}

/// The value of the plate `name` at (x, y), rows from the top, as the measure gives it (255 = no
/// ink, `tiffsep`).
fn plate(rendered: &Rendered, name: &[u8], x: u32, y: u32) -> u8 {
    let plates = &rendered.plates;
    let at = (y * plates.width + x) as usize;
    let plane = plates
        .planes
        .iter()
        .find(|plane| plane.name.as_bytes() == name)
        .unwrap_or_else(|| panic!("no plate {}", String::from_utf8_lossy(name)));
    let ink = match &plane.samples {
        Samples::U8(v) => v[at],
        Samples::U16(v) => (v[at] >> 8) as u8,
    };
    255 - ink
}

/// T3 (brief S1-96 P2). One case per engine route that changes for short image data, rebuilt with
/// the bytes of the generators: drawn without the draft at 72 ppi, `repairs` holds the note of the
/// route, and the Backdrop / Black plates at the probes are those of gs (measures `s196_e1_shapes`,
/// `s196_e1_fill`, `s196_e1_edges`) within 1, 0 and 255 exactly. Catches a route that still
/// refuses or skips, or paints the missing rows: E1 drawn (`g8_half`), the `/Mask` skip
/// (`mask_fl_half_inv`), the `/SMask` skip and alpha 0 in its missing rows (`smask_half`), P
/// through a soft mask (`smask_png_tail`, the corpus shape, no E1 left), U with fill 1
/// (`imask_interp_fl_half_inv`), I resuming after the W·H bytes (`inl_half_resume`) and I to the
/// end of the content, then R (`inl_half_eos`).
#[test]
fn short_image_data_draws_as_gs() {
    type Probe = ((u32, u32), (u8, u8));
    let fl = "/Filter /FlateDecode";
    let zlib = ifpdf_cos::testing::zlib;
    let masked = |key: &str, mask: Vec<u8>| {
        e1_page(
            Some(stream(&format!("{E1_GRAY} {key} 7 0 R"), &e1_pattern(1))),
            vec![mask],
            "",
            b"",
            "",
        )
    };
    let png4 = "/Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors 1 /BitsPerComponent 4 \
                /Columns 9 >>";
    let resume = [&b"\nEI"[..], &[b' '; 15], b" Q"].concat();
    let cases: Vec<(&str, Pdf, Vec<Probe>, &str)> = vec![
        (
            "g8_half",
            e1_page(Some(stream(E1_GRAY, &e1_half())), vec![], "", b"", ""),
            vec![
                ((6, 18), (255, 124)),
                ((6, 22), (0, 255)),
                ((6, 26), (0, 255)),
            ],
            E1_ROWS,
        ),
        (
            "mask_fl_half_inv",
            masked(
                "/Mask",
                stream(&format!("{E1_MASK} {fl} /Decode [1 0]"), &zlib(&E1_BITS)),
            ),
            vec![
                ((6, 6), (255, 98)),
                ((6, 18), (255, 185)),
                ((6, 22), (0, 255)),
                ((6, 26), (0, 255)),
            ],
            E1_ROWS,
        ),
        (
            "smask_half",
            masked("/SMask", stream(E1_GRAY, &e1_half())),
            vec![
                ((6, 6), (37, 232)),
                ((6, 18), (124, 221)),
                ((6, 22), (0, 255)),
                ((6, 26), (0, 255)),
            ],
            E1_ROWS,
        ),
        (
            "smask_png_tail",
            masked(
                "/SMask",
                stream(
                    &format!("{E1_GRAY} {png4}"),
                    &zlib(&e1_png_sub(&e1_pattern(0), 5)),
                ),
            ),
            vec![((6, 22), (153, 230)), ((6, 26), (182, 246))],
            "image: incomplete last predictor row",
        ),
        (
            "imask_interp_fl_half_inv",
            e1_page(
                Some(stream(
                    &format!("{E1_MASK} /Interpolate true {fl} /Decode [1 0]"),
                    &zlib(&E1_BITS),
                )),
                vec![],
                "0 0 0 1 k ",
                b"",
                "",
            ),
            vec![
                ((6, 6), (255, 0)),
                ((6, 22), (0, 255)),
                ((38, 22), (255, 0)),
                ((6, 26), (255, 0)),
            ],
            E1_ROWS,
        ),
        (
            "inl_half_resume",
            e1_page(
                None,
                vec![],
                "",
                &e1_inline(&e1_half(), &resume),
                E1_SENTINEL,
            ),
            vec![
                ((38, 22), (255, 73)),
                ((6, 26), (255, 32)),
                ((54, 30), (255, 0)),
            ],
            E1_PAST_EI,
        ),
        (
            "inl_half_eos",
            e1_page(None, vec![], "", &e1_inline(&e1_half(), b"\nEI Q"), ""),
            vec![((6, 18), (255, 124)), ((6, 22), (0, 255))],
            E1_PAST_EI,
        ),
    ];
    for (name, pdf, probes, note) in cases {
        let rendered = run(&pdf, false).unwrap_or_else(|e| panic!("{name}: {e}"));
        for ((x, y), (backdrop, black)) in probes {
            let got = (
                plate(&rendered, b"Backdrop", x, y),
                plate(&rendered, b"Black", x, y),
            );
            let near = |got: u8, want: u8| match want {
                0 | 255 => got == want,
                _ => got.abs_diff(want) <= 1,
            };
            assert!(
                near(got.0, backdrop) && near(got.1, black),
                "{name} ({x},{y}): {got:?}, gs ({backdrop}, {black})"
            );
        }
        let texts = repair_texts(&rendered);
        assert!(
            texts.iter().any(|t| t.starts_with(note)),
            "{name}: {texts:?}"
        );
        check_told(name, &pdf, &rendered);
        if name == "smask_png_tail" {
            assert!(
                !texts.iter().any(|t| t.contains("data is less than W·H")),
                "{texts:?}"
            );
        }
    }
}

/// T4 (brief S1-96 P2). The narrowing of short image data that is left: a JBIG2 image XObject whose
/// `/Height` (12) is above its output (8 rows; JBIG2 and JPX output not measured). Since S1-263 P5
/// (coordinator ruling on the step 4 stop) it is drawn in the normal reading with its
/// `pdf.gs_repair` note, and under the stop variant keeps its `render.not_ready` naming the kind.
/// Catches the kind still failing the page by default, or the stop variant's refusal lost.
#[test]
fn short_image_narrowing_refuses_only_under_stop() {
    let jbig2 = std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-image/tests/fixtures/K22.jb2"),
    )
    .expect("the JBIG2 fixture K22 (32 × 8, no globals)");
    let pdf = e1_page(
        Some(stream(
            "/Type /XObject /Subtype /Image /Width 32 /Height 12 /ColorSpace /DeviceGray \
             /BitsPerComponent 1 /Filter /JBIG2Decode",
            &jbig2,
        )),
        vec![],
        "",
        b"",
        "",
    );
    drawn_unless_stop(
        "jbig2_short",
        run(&pdf, false),
        run_stop(&pdf),
        "pdf.gs_repair",
        "data is less than W·H: rows 8 of 12",
    )
    .unwrap();
}

/// The tint function of `tint_*` (measure `s1172_main`, brief S1-172): one input, four outputs, and
/// a program that leaves three results.
fn few_results() -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup dup }",
    )
}

/// A page with a 0.2 C background and `paint`, `/CS0` a Separation `/Spot` through
/// [`few_results`] (object 5); `/Im` an image of two samples in that space (object 6).
fn tint_page(paint: &str) -> Pdf {
    page(
        &format!("0.2 0 0 0 k 0 0 100 100 re f {paint}"),
        "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK 5 0 R] >> /XObject << /Im 6 0 R >>",
        vec![
            few_results(),
            stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace [/Separation \
                 /Spot /DeviceCMYK 5 0 R] /BitsPerComponent 8",
                b"\x40\xc0",
            ),
        ],
    )
}

/// The render of `pdf` with the spot colourant `Spot` off the device (`tiff32nc`) or on its own
/// plate (`tiffsep`).
fn tint_run(pdf: &Pdf, composite: bool) -> Result<Rendered, Error> {
    let bytes = pdf.bytes();
    let doc = open(&bytes);
    let page = doc.page(1).expect("page 1").map_err(Error::Pdf)?;
    let mut options = gs_options(72);
    if composite {
        options.unavailable = vec![b"Spot".to_vec()];
    }
    render(&doc, &page, &options)
}

/// T3 (brief S1-172, D3): a tint function that leaves fewer results than outputs is drawn as the
/// 'draft' draws it, with a drawn note. `tint_spot` on `tiff32nc`: the raster of the page without
/// the fill; on `tiffsep`: the plate drawn, the equivalent's drawn note only; `tint_img` on
/// `tiff32nc`: drawn, with its note. Catches the note lost in the merge (the page still refused),
/// the equivalent still pushed into the equivalent kinds, or a note counted as refusing.
#[test]
fn few_tint_results_draw_as_gs() {
    let fill = "/CS0 cs 0.7 scn 20 20 60 60 re f";
    let note = "error evaluating the tint function: fewer results than outputs, drawn";
    let equivalent = format!("equivalent: {note}");
    let empty = tint_run(&tint_page(""), true).expect("the page without the fill");
    let spot = tint_run(&tint_page(fill), true).expect("tint_spot, tiff32nc");
    assert_eq!(raster(&spot), raster(&empty), "tint_spot, tiff32nc");
    assert_eq!(repair_texts(&spot), [note], "tint_spot, tiff32nc");
    let sep = tint_run(&tint_page(fill), false).expect("tint_spot, tiffsep");
    assert_eq!(
        repair_texts(&sep),
        [equivalent.as_str()],
        "tint_spot, tiffsep"
    );
    let image = tint_run(&tint_page("q 40 0 0 40 30 30 cm /Im Do Q"), true).expect("tint_img");
    assert_eq!(repair_texts(&image), [note], "tint_img, tiff32nc");
    // T3 of S1-300, the request of ifPDF View: a function of two outputs for the four components of
    // the alternate; the skipped `cs` is the cause at the fill drawn in the space kept.
    let mut two = tint_page(fill);
    two.objects[0] = stream("/FunctionType 4 /Domain [0 1] /Range [0 1 0 1]", b"{ dup }");
    let rendered = tint_run(&two, false).expect("tint_two");
    assert!(rendered.omitted.is_empty(), "{:?}", rendered.omitted);
    check_told("tint_two", &two, &rendered);
}

/// T8 (brief S1-172, D8): `ink_v3k` of `s1172_more` (the census shape `b8409fca4c8d59d7`): a
/// DeviceN `[/S1 /S2 /S3]` whose `/Colorants` names Red, Green and Blue, so its own names are
/// beyond the page capacity. On a target without spot plates (`tiff32nc`: every colourant
/// unavailable) it equals its twin without `/Colorants`: both paint through the alternate. Catches
/// the capacity still applied there (the white fill of the draft).
#[test]
fn spots_beyond_capacity_off_device_equal_twin() {
    let f3 = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop pop pop 0 1 0 0 }",
    );
    let f1 = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ pop 0 0 1 0 }",
    );
    let sep = |name: &str| format!("/{name} [/Separation /{name} /DeviceCMYK 6 0 R]");
    let colorants = format!(
        " << /Colorants << {} {} {} >> >>",
        sep("Red"),
        sep("Green"),
        sep("Blue")
    );
    let ink = |attributes: &str| {
        page(
            "0.2 0 0 0 k 0 0 100 100 re f /DN cs 1 1 1 scn 20 20 60 60 re f",
            &format!(
                "/ColorSpace << /DN [/DeviceN [/S1 /S2 /S3] /DeviceCMYK 5 0 R{attributes}] >>"
            ),
            vec![f3.clone(), f1.clone()],
        )
    };
    let composite = |pdf: &Pdf| {
        let bytes = pdf.bytes();
        let doc = open(&bytes);
        let page = doc.page(1).expect("page 1").expect("the page is readable");
        let mut options = gs_options(72);
        options.unavailable = ["S1", "S2", "S3", "Red", "Green", "Blue"]
            .map(|name| name.as_bytes().to_vec())
            .to_vec();
        render(&doc, &page, &options)
    };
    let v3k = composite(&ink(&colorants)).expect("ink_v3k, tiff32nc");
    let twin = composite(&ink("")).expect("ink_v3k_t, tiff32nc");
    assert_eq!(raster(&v3k), raster(&twin), "ink_v3k = ink_v3k_t, tiff32nc");
}
