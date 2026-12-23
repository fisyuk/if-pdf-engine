//
mod common;

use common::*;
use ifpdf_info::{Context, FontData, ImageData, Role};

fn fonts(doc: Doc) -> Vec<FontData> {
    data(&doc.bytes()).fonts
}

fn images(doc: Doc) -> Vec<ImageData> {
    data(&doc.bytes()).images
}

fn show(font: &[u8]) -> Doc {
    Doc::one(b"BT /F 12 Tf (a) Tj ET", "<</Font <</F 100 0 R>>>>").obj(100, font)
}

#[test]
fn font_kinds() {
    let found = fonts(show(
        b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>",
    ));
    assert_eq!(found.len(), 1);
    let font = &found[0];
    assert_eq!(font.object.as_deref(), Some("100 0"));
    assert_eq!(font.name.as_deref(), Some("Helvetica"));
    assert_eq!(font.subtype.as_deref(), Some("Type1"));
    assert_eq!(
        (font.program.clone(), font.embedded, font.subset),
        (None, false, false)
    );
    assert_eq!(font.contexts, [Context::Page]);
    assert_eq!(font.pages, [[1, 1]]);

    let found = fonts(
        show(b"<</Type /Font /Subtype /TrueType /BaseFont /ABCDEF+Name /FirstChar 97 /LastChar 97 /Widths [500] /FontDescriptor 101 0 R>>")
            .obj(101, b"<</Type /FontDescriptor /FontName /ABCDEF+Name /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 102 0 R>>")
            .obj(102, &stream("", b"\x00\x01\x00\x00")),
    );
    let font = &found[0];
    assert_eq!(font.name.as_deref(), Some("ABCDEF+Name"));
    assert_eq!(
        (font.program.as_deref(), font.subset, font.embedded),
        (Some("TrueType"), true, true)
    );

    let found = fonts(
        Doc::one(b"BT /F 12 Tf <0001> Tj ET", "<</Font <</F 100 0 R>>>>")
            .obj(100, b"<</Type /Font /Subtype /Type0 /BaseFont /CID /Encoding /Identity-H /DescendantFonts [101 0 R]>>")
            .obj(101, b"<</Type /Font /Subtype /CIDFontType0 /BaseFont /CID /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /FontDescriptor 102 0 R /DW 1000>>")
            .obj(102, b"<</Type /FontDescriptor /FontName /CID /Flags 4 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile3 103 0 R>>")
            .obj(103, &stream("/Subtype /CIDFontType0C", b"\x01\x00\x04\x01")),
    );
    let font = &found[0];
    assert_eq!(
        (
            font.subtype.as_deref(),
            font.descendant.as_deref(),
            font.program.as_deref()
        ),
        (Some("Type0"), Some("CIDFontType0"), Some("CIDFontType0C"))
    );

    let found = fonts(show(b"<</Type /Font /Subtype /Type3 /Name /Glyphs /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 101 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10]>>")
        .obj(101, &stream("", b"10 0 d0 0 0 10 10 re f")));
    let font = &found[0];
    assert_eq!(
        (font.name.as_deref(), font.embedded),
        (Some("Glyphs"), true)
    );
}

#[test]
fn direct_shown_and_hidden_fonts() {
    let direct = Doc::one(
        b"BT /F 12 Tf (a) Tj ET",
        "<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>",
    );
    assert_eq!(fonts(direct)[0].object, None);
    assert!(
        fonts(
            Doc::one(b"BT /F 12 Tf ET", "<</Font <</F 100 0 R>>>>")
                .obj(100, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
        )
        .is_empty()
    );
    let tr7 = Doc::one(b"BT /F 12 Tf 7 Tr (a) Tj ET", "<</Font <</F 100 0 R>>>>")
        .obj(100, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>");
    assert_eq!(fonts(tr7).len(), 1);
    let mask = Doc::one(
        b"/G gs 0 0 10 10 re f",
        "<</ExtGState <</G <</SMask <</S /Luminosity /G 101 0 R>>>>>>>>",
    )
    .obj(100, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
    .obj(
        101,
        &form(
            b"BT /F 12 Tf (a) Tj ET",
            "<</Font <</F 100 0 R>>>>",
            " /Group <</S /Transparency /CS /DeviceGray>>",
        ),
    );
    assert_eq!(fonts(mask)[0].contexts, [Context::Smask]);
}

fn image(extra: &str) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 {extra}"),
        b"\x00\x00",
    )
}

fn draw(name_content: &[u8]) -> Doc {
    Doc::one(name_content, "<</XObject <</Im 100 0 R>>>>")
}

#[test]
fn image_records() {
    let found = images(draw(b"/Im Do").obj(
        100,
        &stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true",
            b"\x00",
        ),
    ));
    assert!(found[0].image_mask && found[0].space.is_none());

    let found = images(draw(b"/Im Do").obj(
        100,
        &stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /Filter /JPXDecode",
            b"\x00",
        ),
    ));
    assert_eq!(found[0].space, None);

    let found = images(
        draw(b"/Im Do")
            .obj(100, &image("/ColorSpace /DeviceCMYK /SMask 101 0 R"))
            .obj(101, &image("/ColorSpace /DeviceGray"))
            .obj(102, &image("/ColorSpace /DeviceGray /Mask 103 0 R"))
            .obj(
                103,
                &stream(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ImageMask true",
                    b"\x00",
                ),
            ),
    );
    let roles: Vec<(String, Vec<Role>)> = found
        .iter()
        .map(|image| (image.object.clone(), image.roles.clone()))
        .collect();
    assert_eq!(
        roles,
        [
            ("100 0".to_string(), vec![Role::Image]),
            ("101 0".to_string(), vec![Role::Smask])
        ]
    );
    assert_eq!(
        found[1].space.as_ref().map(|s| s.family.as_str()),
        Some("DeviceGray")
    );

    let found = images(
        Doc::one(b"/Im Do", "<</XObject <</Im 102 0 R>>>>")
            .obj(102, &image("/ColorSpace /DeviceGray /Mask 103 0 R"))
            .obj(
                103,
                &stream(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ImageMask true",
                    b"\x00",
                ),
            ),
    );
    assert_eq!(found[1].roles, [Role::Mask]);
    assert!(found[1].image_mask);
}

#[test]
fn image_pages_and_visibility() {
    let doc = Doc::new(vec![
        Page::new(b"/Im Do", "<</XObject <</Im 100 0 R>>>>"),
        Page::new(b"0 0 10 10 re f", "<<>>"),
        Page::new(b"/Im Do", "<</XObject <</Im 100 0 R>>>>"),
    ])
    .obj(100, &image("/ColorSpace /DeviceGray"));
    assert_eq!(images(doc)[0].pages, [[1, 1], [3, 3]]);
    let inline = Doc::one(b"BI /W 1 /H 1 /CS /G /BPC 8 ID \x00 EI", "<<>>");
    let data = data(&inline.bytes());
    assert!(data.images.is_empty());
    assert!(features(&data).contains(&"inline_image".to_string()));
    let off = Doc::one(
        b"/OC /L BDC /Im Do EMC",
        "<</XObject <</Im 100 0 R>> /Properties <</L 101 0 R>>>>",
    )
    .obj(100, &image("/ColorSpace /DeviceGray"))
    .obj(101, b"<</Type /OCG /Name (L)>>")
    .catalog(" /OCProperties <</OCGs [101 0 R] /D <</OFF [101 0 R]>>>>");
    assert!(images(off).is_empty());
    assert!(images(draw(b"0 0 10 10 re f").obj(100, &image("/ColorSpace /DeviceGray"))).is_empty());
}

fn glyph_doc(content: &[u8]) -> Doc {
    Doc::one(content, "<</Font <</T 104 0 R>> /XObject <</F 107 0 R>>>>")
        .obj(104, b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 105 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10] /Resources <</XObject <</F 107 0 R>>>>>>")
        .obj(105, &stream("", b"10 0 d0 /F Do"))
        .obj(107, &form(b"/Im Do", "<</XObject <</Im 100 0 R>>>>", ""))
        .obj(100, &image("/ColorSpace /DeviceGray"))
}

#[test]
fn image_in_hidden_glyph() {
    assert!(images(glyph_doc(b"BT /T 1 Tf 3 Tr (a) Tj ET")).is_empty());
    // K6: the same form from the page with the same Tr 3.
    let found = images(glyph_doc(b"BT /T 1 Tf 3 Tr (a) Tj ET /F Do"));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].contexts, [Context::Page]);
}
