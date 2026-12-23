//! The field `cmap` of fonts — the name of a predefined CMap (and an unknown one),
//! `Identity-H`/`-V`, `stream` for a CMap stream; for simple fonts — `null`. `corpus` (`#[ignore]`)
//! — files of the list `PDFE_INFO_CMAP` (a line is a path): Type0 has the field, simple ones —
//! `null`; printing 'file, font, cmap' for comparison with `pdffonts`; two runs are byte-equal
//! (A8).

mod common;

use common::*;

fn type0(encoding: &str, descendant: u32) -> Vec<u8> {
    format!(
        "<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding {encoding} /DescendantFonts [{descendant} 0 R]>>"
    )
    .into_bytes()
}

#[test]
fn field() {
    let child = b"<</Type /Font /Subtype /CIDFontType0 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Japan1) /Supplement 2>>>>";
    let cmap = stream(
        "/Type /CMap /CMapName /T /CIDSystemInfo <</Registry (Adobe) /Ordering (Japan1) /Supplement 2>>",
        b"begincmap 1 begincodespacerange <00> <FF> endcodespacerange endcmap",
    );
    let bytes = Doc::one(
        b"BT /A 9 Tf <41> Tj /B 9 Tf <0041> Tj /C 9 Tf <41> Tj /D 9 Tf <0041> Tj /E 9 Tf (a) Tj ET",
        "<</Font <</A 100 0 R /B 101 0 R /C 102 0 R /D 103 0 R /E 104 0 R>>>>",
    )
    .obj(100, &type0("/90ms-RKSJ-H", 110))
    .obj(101, &type0("/Identity-V", 111))
    .obj(102, &type0("112 0 R", 113))
    .obj(103, &type0("/UniAKR-UTF16-H", 114))
    .obj(104, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
    .obj(110, child)
    .obj(111, child)
    .obj(112, &cmap)
    .obj(113, child)
    .obj(114, child)
    .bytes();
    let data = data(&bytes);
    let mut got: Vec<(Option<&str>, Option<&str>)> = data
        .fonts
        .iter()
        .map(|f| (f.object.as_deref(), f.cmap.as_deref()))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            (Some("100 0"), Some("90ms-RKSJ-H")),
            (Some("101 0"), Some("Identity-V")),
            (Some("102 0"), Some("stream")),
            (Some("103 0"), Some("UniAKR-UTF16-H")),
            (Some("104 0"), None),
        ]
    );
}

#[test]
#[ignore]
fn corpus() {
    let Ok(list) = std::env::var("PDFE_INFO_CMAP") else {
        eprintln!("PDFE_INFO_CMAP is not set — skipped");
        return;
    };
    for (line, path) in std::fs::read_to_string(list).unwrap().lines().enumerate() {
        let bytes = std::fs::read(path).unwrap();
        let data = data(&bytes);
        let json = |d: &ifpdf_info::Data| serde_json::to_string(d).unwrap();
        assert_eq!(json(&data), json(&common::data(&bytes)), "two runs");
        for f in &data.fonts {
            let type0 = f.subtype.as_deref() == Some("Type0");
            assert_eq!(f.cmap.is_some(), type0, "{path}");
            if let Some(cmap) = &f.cmap {
                println!("{}\t{}\t{cmap}", line + 1, f.name.as_deref().unwrap_or("-"));
            }
        }
    }
}
