//! Pages of the `op.` rows (brief S1-263, P5-3): content operators the standard forbids in a
//! shape the engine skips with its note, drawing the rest of the page. `op.j_frac` and `op.tr9`
//! are the `jfrac` and `tr9` pages of measure `p5` (`docs/tasks/S1-263/method/p5.json`) on the
//! table's media, each beside its twin without the operator; `op.inline_noid` is a `BI` with
//! nothing after it, its inline image left out; `op.sh_nocoords` is `sh` of a type 2 shading
//! without `/Coords`, the shading left out; `op.cmap_unknown` is a Type0 show whose `/Encoding`
//! names no predefined CMap (9.7.5.2), drawn in the stand-in of a missing font, beside its twin in
//! Helvetica (S1-296 P2).

use crate::{Objs, Page, page};

/// A Helvetica font resource `/H` and its object.
fn helvetica() -> (String, Objs) {
    let mut objs = Objs::default();
    let font = objs.add(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    (format!("/Font << /H {font} >>"), objs)
}

/// A blue stroke with bevel joins, with `extra` before the path (8.4.3.4: `j` takes 0, 1 or 2).
fn joined(cell: &str, extra: &str) -> Page {
    let content = format!("0 0 1 RG 2 w 2 j {extra}3 3 m 13 13 l 13 3 l S");
    page(cell.into(), "", content.as_bytes(), Objs::default(), "")
}

/// An `I` shown at 12 pt from (3, 3), filled red and stroked blue (`2 Tr`), with `extra` after
/// the `Tr` (9.3.6: the mode is 0 to 7).
fn shown(cell: &str, extra: &str) -> Page {
    let (resources, objs) = helvetica();
    let content = format!("BT /H 12 Tf 2 Tr 0 0 1 RG 1 0 0 rg 0.5 w {extra}3 3 Td (I) Tj ET");
    page(cell.into(), &resources, content.as_bytes(), objs, "")
}

pub fn pages() -> Vec<Page> {
    vec![
        joined("op.j_frac", "1.5 j "),
        joined("op.twin.j_frac", ""),
        shown("op.tr9", "9 Tr "),
        shown("op.twin.tr9", ""),
        letters("op.twin.cmap_unknown", helvetica()),
        page(
            "op.inline_noid".into(),
            "",
            b"0 0 1 rg BI /W 1 /H 1 /CS /G /BPC 8",
            Objs::default(),
            "",
        ),
        // `sh` of a type 2 shading without `/Coords` (8.7.4.5.3: required): the shading left out
        // with its `pdf.gs_repair` note (S1-263 P5-5).
        page(
            "op.sh_nocoords".into(),
            "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceGray \
             /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >> >>",
            b"/S sh",
            Objs::default(),
            "",
        ),
        // A Type0 font whose `/Encoding` names no predefined CMap (9.7.5.2): Helvetica with
        // WinAnsiEncoding in its place, with the `pdf.gs_repair` note naming the clause (S1-296 P2).
        cmap_unknown(),
    ]
}

/// The bytes `41 42` shown at 12 pt from (3, 3) in the font resource `/H`.
fn letters(cell: &str, (resources, objs): (String, Objs)) -> Page {
    let content = b"BT /H 12 Tf 3 3 Td <4142> Tj ET";
    page(cell.into(), &resources, content, objs, "")
}

/// `op.cmap_unknown`: a Type0 show with `/Encoding /Foo-H` and nothing else.
fn cmap_unknown() -> Page {
    let mut objs = Objs::default();
    let descendant = objs.add(
        b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Foo /CIDSystemInfo << /Registry \
          (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor << /Type \
          /FontDescriptor /FontName /Foo /Flags 4 /FontBBox [0 0 1000 1000] /ItalicAngle 0 \
          /Ascent 1000 /Descent 0 /CapHeight 1000 /StemV 80 >> /DW 1000 >>"
            .to_vec(),
    );
    let font = objs.add(
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Foo /Encoding /Foo-H /DescendantFonts \
             [{descendant}] >>"
        )
        .into_bytes(),
    );
    letters("op.cmap_unknown", (format!("/Font << /H {font} >>"), objs))
}
