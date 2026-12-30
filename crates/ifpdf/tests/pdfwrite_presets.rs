//! `pdfwrite`: `-dPDFSETTINGS` in a run: the set reaches the document, the note on what is left
//! out, the version kept. The table of the sets is held by the unit tests of `pdfwrite/preset.rs`.
//!

mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{dir, open, page_pdf, raw_pdf, raws, stream};
use ifpdf::{GsEnv, run};
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, ObjId, Object};

/// The outcome of an in-process run; `out` is the file written.
struct Ran {
    code: i32,
    err: String,
    out: Option<Vec<u8>>,
}

/// `gs -q -sDEVICE=pdfwrite <keys> -o <d>/o.pdf <d>/in.pdf` in process on `input`.
fn pdfwrite(d: &Path, input: &[u8], keys: &[&str]) -> Ran {
    std::fs::write(d.join("in.pdf"), input).expect("input");
    let _ = std::fs::remove_file(d.join("o.pdf"));
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into()];
    all.extend(keys.iter().map(OsString::from));
    all.extend(["-o".into(), d.join("o.pdf").into(), d.join("in.pdf").into()]);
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
        out: std::fs::read(d.join("o.pdf")).ok(),
    }
}

impl Ran {
    /// The output of a run that must succeed.
    fn file(&self) -> &[u8] {
        assert_eq!(self.code, 0, "{}", self.err);
        self.out.as_deref().expect("an output file")
    }

    /// The notes of the set.
    fn notes(&self) -> Vec<&str> {
        self.err
            .lines()
            .filter(|l| l.starts_with("Warning: switch.ignored: -dPDFSETTINGS="))
            .collect()
    }

    /// Exactly one note holds each of `texts`, and there are no others.
    fn has_notes(&self, texts: &[&str]) {
        assert_eq!(self.code, 0, "{}", self.err);
        let notes = self.notes();
        assert_eq!(notes.len(), texts.len(), "{}", self.err);
        for text in texts {
            let found = notes.iter().filter(|n| n.contains(text)).count();
            assert_eq!(found, 1, "{text}: {}", self.err);
        }
    }
}

/// The bytes of the content stream of page 1.
fn content(pdf: &[u8]) -> String {
    let doc = open(pdf);
    let page = doc.page(1).expect("page").expect("page");
    let id = match page.dict().get(b"Contents") {
        Some(Object::Ref(id)) => *id,
        Some(Object::Array(parts)) => parts[0].as_ref_id().expect("a stream"),
        other => panic!("/Contents {other:?}"),
    };
    let parsed = doc.get(id).expect("object").expect("object");
    let Body::Stream(s) = &parsed.body else {
        panic!("/Contents is not a stream");
    };
    let mut bytes = Vec::new();
    doc.decode(s, 1 << 20, &mut Work::new(1 << 20), |b| {
        bytes.extend_from_slice(b)
    })
    .expect("content");
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Images by object number: width, height and the first quantizer of a `/DCTDecode` one.
fn images(pdf: &[u8]) -> Vec<(i64, i64, Option<u8>)> {
    let doc = open(pdf);
    let mut found = Vec::new();
    for number in raws(pdf).into_keys() {
        let Some(parsed) = doc.get(ObjId::new(number, 0)).expect("object") else {
            continue;
        };
        let Body::Stream(s) = &parsed.body else {
            continue;
        };
        let name = |key: &[u8]| s.dict.get(key).and_then(Object::as_name);
        if name(b"Subtype") != Some(b"Image") {
            continue;
        }
        let side = |key: &[u8]| match s.dict.get(key) {
            Some(Object::Int(n)) => *n,
            other => panic!("a side {other:?}"),
        };
        // A `DQT` segment: FF DB, two bytes of length, one of precision and number, the table.
        let data: &[u8] = s.data.as_ref();
        let first = (name(b"Filter") == Some(b"DCTDecode")).then(|| {
            let at = data.windows(2).position(|w| w == [0xFF, 0xDB]);
            data[at.expect("DQT") + 5]
        });
        found.push((side(b"Width"), side(b"Height"), first));
    }
    found
}

/// A CMYK 8-bit photograph: gradients with a little noise.
fn photo(w: u32, h: u32) -> String {
    let mut x: u32 = 7;
    let mut hex = String::new();
    for y in 0..h {
        for i in 0..w {
            for base in [i * 255 / w, y * 255 / h, (i + y) * 127 / (w + h), 0] {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7FFF_FFFF;
                let noise = i64::from((x >> 16) % 41) - 20;
                hex.push_str(&format!("{:02X}", (i64::from(base) + noise).clamp(0, 255)));
            }
        }
    }
    hex.push('>');
    hex
}

/// T3. `/screen` on a page with a CMYK fill, a Separation and two lossless CMYK photographs, at
/// 216 and at 72 ppi: PDF 1.5, RGB, the first one third as wide, both JPEG of the set's quality
/// (`QFactor` 0.76: 16 · 0.76 = 12, ISO/IEC 10918-1, Table K.1). Catches a set that stops at the
/// plan, and Flate left after the conversion, which only the second photograph shows.
#[test]
fn screen_reaches_the_document() {
    let d = dir("presets_screen");
    let data = photo(300, 300);
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 300 /Height 300 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /Filter /ASCIIHexDecode",
        &data,
    );
    let input = page_pdf(
        "1 0 0 0 k 0 0 9 9 re f /S cs 0.5 scn 9 0 9 9 re f \
         q 100 0 0 100 0 0 cm /A Do Q q 300 0 0 300 0 0 cm /B Do Q",
        "/ColorSpace << /S [/Separation /Orange /DeviceCMYK 7 0 R] >> \
         /XObject << /A 5 0 R /B 6 0 R >>",
        "",
        "",
        &[
            image.clone(),
            image,
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>".to_owned(),
        ],
    );
    let ran = pdfwrite(&d, &input, &["-dPDFSETTINGS=/screen"]);
    let out = ran.file();
    assert!(out.starts_with(b"%PDF-1.5"), "the version of the set");
    let ops = content(out);
    assert!(ops.contains(" rg") && !ops.contains(" k "), "{ops}");
    let spots: Vec<String> = raws(out)
        .values()
        .map(|raw| String::from_utf8_lossy(raw).into_owned())
        .filter(|raw| raw.contains("/Separation"))
        .collect();
    assert!(!spots.is_empty(), "the spot colour stays");
    for spot in &spots {
        assert!(spot.contains("/DeviceRGB"), "{spot}");
    }
    let mut got = images(out);
    got.sort_unstable();
    assert_eq!(got, [(100, 100, Some(12)), (300, 300, Some(12))]);
}

/// T4. `/prepress` embeds Helvetica, one of the 14 names other runs leave out;
/// `-dEmbedSubstituteFonts=false` still turns embedding off. Catches the list left in force.
#[test]
fn prepress_embeds_the_base_fonts() {
    let d = dir("presets_fonts");
    let input = page_pdf(
        "BT /F1 9 Tf 5 5 Td (Hamburg) Tj ET",
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned()],
    );
    for (keys, embeds) in [
        (&["-dPDFSETTINGS=/prepress"][..], true),
        (
            &["-dPDFSETTINGS=/prepress", "-dEmbedSubstituteFonts=false"],
            false,
        ),
    ] {
        let ran = pdfwrite(&d, &input, keys);
        let found = raws(ran.file())
            .values()
            .any(|raw| String::from_utf8_lossy(raw).contains("/FontFile"));
        assert_eq!(found, embeds, "{keys:?}: {}", ran.err);
    }
}

const TAGGING: &str = "/printer: colours stay";

/// T5: `/printer` has the one note left, silenced by the key of its part and an error with
/// `-difPDFStrict`. Catches a silent loss and a note no key stops.
#[test]
fn notes_by_switch() {
    let d = dir("presets_notes_switch");
    let plain = page_pdf("0 0 9 9 re f", "", "", "", &[]);
    let ran = |keys: &[&str]| pdfwrite(&d, &plain, keys);
    ran(&["-dPDFSETTINGS=/printer"]).has_notes(&[TAGGING]);
    let keep = "-sColorConversionStrategy=LeaveColorUnchanged";
    ran(&["-dPDFSETTINGS=/printer", keep]).has_notes(&[]);
    ran(&["-dPDFSETTINGS=/screen", "-difPDFStrict"]).has_notes(&[]);
    ran(&["-dPDFSETTINGS=/ebook", "-difPDFStrict"]).has_notes(&[]);
    let strict = ran(&["-dPDFSETTINGS=/printer", "-difPDFStrict"]);
    assert_eq!(strict.code, 1, "{}", strict.err);
    assert!(strict.err.contains("Error: switch.ignored: "));
    assert!(strict.out.is_none(), "a file is written");
}

/// `/Rotate` of every page.
fn rotations(pdf: &[u8]) -> Vec<Option<i64>> {
    let doc = open(pdf);
    (1..=3)
        .map(|n| {
            let page = doc.page(n).expect("page").expect("page");
            match page.dict().get(b"Rotate") {
                Some(Object::Int(turn)) => Some(*turn),
                None => None,
                other => panic!("/Rotate {other:?}"),
            }
        })
        .collect()
}

/// `/ebook` turns all the pages by the majority of the text, `/screen` does not and takes
/// overprint and undercolour removal out of the graphics states, in a form too; no note is left;
/// an explicit key has its way. Catches a set that stops at the switches.
#[test]
fn sets_turn_pages_and_clean_states() {
    let d = dir("presets_turn");
    let page = |content: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {content} 0 R \
             /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
             /ExtGState << /O << /OP true >> >> /XObject << /X 8 0 R >> >> >>"
        )
    };
    let input = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Count 3 /Kids [3 0 R 4 0 R 5 0 R] >>".to_owned(),
        page(6),
        page(6),
        page(7),
        stream("", "/X Do BT 0 1 -1 0 50 10 Tm /F1 9 Tf (Sideways) Tj ET"),
        stream("", "BT 10 50 Td /F1 9 Tf (Upright) Tj ET"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << /ExtGState << /G \
             << /UCR << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >>",
            "/G gs 0 0 9 9 re f",
        ),
    ]);
    let keep = [
        "-dAutoRotatePages=/None",
        "-dPreserveOverprintSettings=true",
        "-dUCRandBGInfo=/Preserve",
    ];
    for (set, turned) in [("/ebook", Some(90)), ("/screen", None)] {
        let set = format!("-dPDFSETTINGS={set}");
        for (keys, turn, stays) in [
            (vec![&set[..]], turned, false),
            ([&[&set[..]], &keep[..]].concat(), None, true),
        ] {
            let ran = pdfwrite(&d, &input, &keys);
            ran.has_notes(&[]);
            assert_eq!(rotations(ran.file()), [turn; 3], "{keys:?}");
            for entry in ["/OP", "/UCR"] {
                let held = raws(ran.file())
                    .values()
                    .any(|raw| String::from_utf8_lossy(raw).contains(entry));
                assert_eq!(held, stays, "{keys:?}: {entry}");
            }
        }
    }
}

/// T6. A page `/UserUnit` has no form in PDF 1.5: the level of a set gives way with a note, an
/// explicit level and `-difPDFStrict` refuse. Catches the fallback spread to the explicit key.
#[test]
fn version_kept_under_a_set() {
    let d = dir("presets_version");
    let input = page_pdf("0 0 9 9 re f", "", "/UserUnit 2", "", &[]);
    let ran = pdfwrite(&d, &input, &["-dPDFSETTINGS=/screen"]);
    ran.has_notes(&["PDF 1.7 is kept: "]);
    assert!(ran.file().starts_with(b"%PDF-1.7"));
    for keys in [
        &["-dPDFSETTINGS=/screen", "-dCompatibilityLevel=1.5"][..],
        &["-dPDFSETTINGS=/screen", "-difPDFStrict"],
    ] {
        let ran = pdfwrite(&d, &input, keys);
        assert_eq!(ran.code, 1, "{keys:?}: {}", ran.err);
        assert!(ran.err.contains("Error: version."), "{keys:?}: {}", ran.err);
        assert!(ran.out.is_none(), "{keys:?}: a file is written");
    }
}
