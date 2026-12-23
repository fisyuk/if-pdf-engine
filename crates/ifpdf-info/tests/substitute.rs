//! The field `substitute` of fonts — the engine's substitution file for a non-embedded font (the
//! choice — `ifpdf_content::substitute`, the same as the renderer's; Type0 — R7; equality with the
//! renderer — `ifpdf-render/tests/substitute.rs`), `null` for an embedded font and for a refusal.
//! `corpus` (`#[ignore]`) — files of the list `PDFE_INFO_SUBSTITUTE` (a line is a path): fonts
//! without a program and their `substitute`; for any non-embedded simple font — a file (for
//! `Symbol`); two runs of the info are byte-equal (A8).
//!

mod common;

use common::*;

fn font(base: &str, descriptor: &str) -> Vec<u8> {
    format!(
        "<</Type /Font /Subtype /Type1 /BaseFont /{base}{descriptor} /Encoding /WinAnsiEncoding>>"
    )
    .into_bytes()
}

#[test]
fn field() {
    let bytes = Doc::one(
        b"BT /A 9 Tf (a) Tj /B 9 Tf (a) Tj /C 9 Tf (a) Tj /D 9 Tf (a) Tj ET",
        "<</Font <</A 100 0 R /B 101 0 R /C 102 0 R /D 103 0 R>>>>",
    )
    .obj(100, &font("Helvetica", ""))
    .obj(101, &font("Myriad-Bold", " /FontDescriptor 104 0 R"))
    .obj(102, &font("ZapfDingbats", ""))
    .obj(103, &font("ABCDEF+Sans", " /FontDescriptor 105 0 R"))
    .obj(
        104,
        b"<</Type /FontDescriptor /FontName /Myriad-Bold /Flags 262176 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80>>",
    )
    .obj(
        105,
        b"<</Type /FontDescriptor /FontName /ABCDEF+Sans /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 106 0 R>>",
    )
    .obj(106, &stream("", b"\x00\x01\x00\x00"))
    .bytes();
    let data = data(&bytes);
    let got: Vec<(Option<&str>, Option<&str>)> = data
        .fonts
        .iter()
        .map(|f| (f.name.as_deref(), f.substitute.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            (Some("ABCDEF+Sans"), None),
            (Some("Helvetica"), Some("LiberationSans-Regular.ttf")),
            (Some("Myriad-Bold"), Some("LiberationSans-Bold.ttf")),
            (Some("ZapfDingbats"), Some("PDFEDingbats-Regular.pfa")),
        ]
    );
}

/// Type0 with a non-embedded descendant — PDFE CJK Sans, with an unknown CMap — `null` (a font
/// refusal).
#[test]
fn cid_field() {
    let type0 = |base: &str, encoding: &str| {
        format!(
            "<</Type /Font /Subtype /Type0 /BaseFont /{base} /Encoding /{encoding} \
             /DescendantFonts [110 0 R]>>"
        )
        .into_bytes()
    };
    let bytes = Doc::one(
        b"BT /A 9 Tf <0041> Tj /B 9 Tf <0041> Tj ET",
        "<</Font <</A 100 0 R /B 101 0 R>>>>",
    )
    .obj(100, &type0("KozMinPr6N-Regular", "UniJIS-UCS2-H"))
    .obj(101, &type0("Unknown-CMap", "No-Such-CMap-H"))
    .obj(
        110,
        b"<</Type /Font /Subtype /CIDFontType0 /BaseFont /KozMinPr6N-Regular /CIDSystemInfo <</Registry (Adobe) /Ordering (Japan1) /Supplement 2>> /FontDescriptor 111 0 R>>",
    )
    .obj(
        111,
        b"<</Type /FontDescriptor /FontName /KozMinPr6N-Regular /Flags 4 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80>>",
    )
    .bytes();
    let data = data(&bytes);
    let got: Vec<(Option<&str>, Option<&str>)> = data
        .fonts
        .iter()
        .filter(|f| f.subtype.as_deref() == Some("Type0"))
        .map(|f| (f.name.as_deref(), f.substitute.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            (
                Some("KozMinPr6N-Regular"),
                Some(ifpdf_content::substitute::CJK_FILE)
            ),
            (Some("Unknown-CMap"), None),
        ]
    );
}

#[test]
#[ignore]
fn corpus() {
    let Ok(list) = std::env::var("PDFE_INFO_SUBSTITUTE") else {
        eprintln!("PDFE_INFO_SUBSTITUTE is not set — skipped");
        return;
    };
    for path in std::fs::read_to_string(list).unwrap().lines() {
        let bytes = std::fs::read(path).unwrap();
        let data = data(&bytes);
        // A8: two runs of the info are byte-equal.
        let json = |d: &ifpdf_info::Data| serde_json::to_string(d).unwrap();
        assert_eq!(json(&data), json(&common::data(&bytes)), "two runs");
        for f in data.fonts.iter().filter(|f| !f.embedded) {
            let name = f.name.as_deref().unwrap_or("-");
            eprintln!(
                "{name}\t{}\t{}",
                f.subtype.as_deref().unwrap_or("-"),
                f.substitute.as_deref().unwrap_or("null")
            );
            let simple = matches!(f.subtype.as_deref(), Some("Type1" | "TrueType"));
            if simple {
                assert!(f.substitute.is_some(), "{name}");
            }
            // A non-embedded Type0 with a known CMap — PDFE CJK Sans (R7).
            if f.subtype.as_deref() == Some("Type0") && f.cmap.is_some() {
                assert_eq!(
                    f.substitute.as_deref(),
                    Some(ifpdf_content::substitute::CJK_FILE),
                    "{name}"
                );
            }
        }
    }
}
