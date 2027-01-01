//
mod common;

use common::*;

fn spaces_of(doc: Doc) -> Vec<String> {
    spaces(&data(&doc.bytes()))
}

const T3: &str = "<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 105 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10] /Resources 106 0 R>>";

fn type3(content: &[u8], glyph: &[u8], glyph_resources: &str) -> Doc {
    Doc::one(content, "<</Font <</T 104 0 R>> /XObject <</F 107 0 R>>>>")
        .obj(104, T3.as_bytes())
        .obj(105, &stream("", glyph))
        .obj(106, glyph_resources.as_bytes())
}

#[test]
fn simple_paths_and_images() {
    assert_eq!(
        spaces_of(Doc::one(b"0 0 1 rg 0 0 10 10 re f", "<<>>")),
        ["DeviceRGB 3 [page]"]
    );
    assert_eq!(
        spaces_of(Doc::one(
            b"BI /W 1 /H 1 /CS /CMYK /BPC 8 ID \x00\x00\x00\x00 EI",
            "<<>>"
        )),
        ["DeviceCMYK 4 [page]"]
    );
    assert_eq!(
        spaces_of(Doc::one(
            b"BI /W 1 /H 1 /CS [/I /RGB 0 <000000>] /BPC 8 ID \x00 EI",
            "<<>>"
        )),
        ["DeviceRGB 3 [page]"]
    );
    assert_eq!(
        spaces_of(Doc::one(b"0.5 g BI /W 8 /H 1 /IM true ID \x00 EI", "<<>>")),
        ["DeviceGray 1 [page]"]
    );
    assert_eq!(
        spaces_of(Doc::one(b"/DeviceRGB cs 0 0 1 scn 0 0 10 10 re f", "<<>>")),
        ["DeviceRGB 3 [page]"]
    );
}

#[test]
fn icc_lab_and_initial_color() {
    assert_eq!(
        spaces_of(
            Doc::one(
                b"/C cs 0 0 0 scn 0 0 10 10 re f",
                "<</ColorSpace <</C [/ICCBased 100 0 R]>>>>"
            )
            .obj(100, &stream("/N 3", b"x"))
        ),
        ["ICCBased 3 [page]"]
    );
    assert_eq!(
        spaces_of(Doc::one(
            b"/L cs 50 0 0 scn 0 0 10 10 re f",
            "<</ColorSpace <</L [/Lab <</WhitePoint [0.9505 1 1.089]>>]>>>>"
        )),
        ["Lab 3 [page]"]
    );
    assert_eq!(
        spaces_of(Doc::one(b"0 0 10 10 re f", "<<>>")),
        ["DeviceGray 1 [page]"]
    );
    assert!(spaces_of(Doc::one(b"1 0 0 rg", "<<>>")).is_empty());
}

#[test]
fn type3_color() {
    // d1: the glyph colour has no effect — the text colour.
    assert_eq!(
        spaces_of(type3(
            b"0 g BT /T 10 Tf (a) Tj ET",
            b"10 0 0 0 10 10 d1 1 0 0 rg 0 0 10 10 re f",
            "<<>>"
        )),
        ["DeviceGray 1 [page]"]
    );
    // d0: the glyph has its own colour, the text colour (`0 g`) does not count.
    assert_eq!(
        spaces_of(type3(
            b"0 g BT /T 10 Tf (a) Tj ET",
            b"10 0 d0 1 0 0 rg 0 0 10 10 re f",
            "<<>>"
        )),
        ["DeviceRGB 3 [page]"]
    );
    // K4: d0 in a glyph, shown in Tr 3.
    assert!(
        spaces_of(type3(
            b"0 g BT /T 10 Tf 3 Tr (a) Tj ET",
            b"10 0 d0 1 0 0 rg 0 0 10 10 re f",
            "<<>>"
        ))
        .is_empty()
    );
    // K6: form F from a glyph in Tr 3, then from the page with the same Tr 3.
    assert_eq!(
        spaces_of(
            type3(
                b"BT /T 1 Tf 3 Tr (a) Tj ET /F Do",
                b"10 0 d0 /F Do",
                "<</XObject <</F 107 0 R>>>>"
            )
            .obj(107, &form(b"0 0 1 rg 0 0 10 10 re f", "<<>>", ""))
        ),
        ["DeviceRGB 3 [page]"]
    );
}

#[test]
fn patterns() {
    assert_eq!(
        spaces_of(
            Doc::one(
                b"/P cs 0 0 0 1 /T scn 0 0 10 10 re f",
                "<</ColorSpace <</P [/Pattern /DeviceCMYK]>> /Pattern <</T 100 0 R>>>>"
            )
            .obj(
                100,
                &stream(
                    "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
                    b"0 0 5 5 re f",
                ),
            )
        ),
        ["DeviceCMYK 4 [page]"]
    );
    let shading = |space: &str| {
        format!(
            "<</PatternType 2 /Shading <</ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] /Function 101 0 R>>>>"
        )
    };
    let function = stream("/FunctionType 4 /Domain [0 1] /Range [0 1 0 1]", b"{dup}");
    assert!(
        spaces_of(
            Doc::one(
                b"/Pattern cs /Sh scn 0 0 10 10 re f",
                "<</Pattern <</Sh 100 0 R>>>>"
            )
            .obj(
                100,
                shading("[/DeviceN [/SpotA /SpotB] /DeviceCMYK 102 0 R]").as_bytes()
            )
            .obj(101, &function)
            .obj(
                102,
                &stream(
                    "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{pop pop 0 0 0 0}"
                )
            )
        )
        .is_empty()
    );
    assert_eq!(
        spaces_of(
            Doc::one(
                b"/Pattern cs /Sh scn 0 0 10 10 re f",
                "<</Pattern <</Sh 100 0 R>>>>"
            )
            .obj(
                100,
                "<</PatternType 2 /Shading <</ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1>>>>>>".as_bytes()
            )
        ),
        ["DeviceRGB 3 [page]"]
    );
}

fn mask_doc(page_paints_form: bool) -> Doc {
    let content: &[u8] = if page_paints_form {
        b"/G gs 0 0 10 10 re f /F Do"
    } else {
        b"/G gs 0 0 10 10 re f"
    };
    Doc::one(
        content,
        "<</ExtGState <</G <</SMask <</S /Luminosity /G 100 0 R>>>>>> /XObject <</F 101 0 R>>>>",
    )
    .obj(
        100,
        &form(
            b"/F Do",
            "<</XObject <</F 101 0 R>>>>",
            " /Group <</S /Transparency /CS /DeviceGray>>",
        ),
    )
    .obj(101, &form(b"0 0 1 rg 0 0 10 10 re f", "<<>>", ""))
}

#[test]
fn contexts_smask_and_annotation() {
    let spaces = spaces_of(mask_doc(false));
    assert!(
        spaces.contains(&"DeviceRGB 3 [smask]".to_string()),
        "{spaces:?}"
    );
    let spaces = spaces_of(mask_doc(true));
    assert!(
        spaces.contains(&"DeviceRGB 3 [page, smask]".to_string()),
        "{spaces:?}"
    );
    let annotated = |page_content: &[u8]| {
        Doc::new(vec![
            Page::new(page_content, "<</XObject <</F 101 0 R>>>>")
                .extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
        ])
        .obj(
            100,
            b"<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AP <</N 102 0 R>>>>",
        )
        .obj(101, &form(b"0 0 1 rg 0 0 10 10 re f", "<<>>", ""))
        .obj(102, &form(b"/F Do", "<</XObject <</F 101 0 R>>>>", ""))
    };
    assert_eq!(spaces_of(annotated(b"")), ["DeviceRGB 3 [annotation]"]);
    // K2: the same form on the page too.
    assert_eq!(
        spaces_of(annotated(b"/F Do")),
        ["DeviceRGB 3 [page, annotation]"]
    );
}

#[test]
fn inherited_color_k1_k3() {
    let k1 = Doc::one(
        b"/I0 cs 0 sc /F Do /I1 cs 0 sc /F Do",
        "<</ColorSpace <</I0 [/Indexed /DeviceRGB 0 <000000>] /I1 [/Indexed /DeviceCMYK 0 <00000000>]>> /XObject <</F 100 0 R>>>>",
    )
    .obj(100, &form(b"0 0 10 10 re f", "<<>>", ""));
    assert_eq!(spaces_of(k1), ["DeviceCMYK 4 [page]", "DeviceRGB 3 [page]"]);
    let k3 = Doc::one(
        b"/C3 cs 0 0 0 sc /F Do /C4 cs 0 0 0 0 sc /F Do",
        "<</ColorSpace <</C3 [/ICCBased 101 0 R] /C4 [/ICCBased 102 0 R]>> /XObject <</F 100 0 R>>>>",
    )
    .obj(100, &form(b"0 0 10 10 re f", "<<>>", ""))
    .obj(101, &stream("/N 3", b"x"))
    .obj(102, &stream("/N 4", b"x"));
    assert_eq!(spaces_of(k3), ["ICCBased 3 [page]", "ICCBased 4 [page]"]);
}

#[test]
fn invisible_and_unpainted() {
    let off = Doc::one(
        b"/OC /L BDC 0 0 1 rg 0 0 10 10 re f EMC",
        "<</Properties <</L 100 0 R>>>>",
    )
    .obj(100, b"<</Type /OCG /Name (L)>>")
    .catalog(" /OCProperties <</OCGs [100 0 R] /D <</OFF [100 0 R]>>>>");
    assert!(spaces_of(off).is_empty());
    let group = Doc::new(vec![Page::new(b"0 0 0 1 k 0 0 10 10 re f", "<<>>").extra(
        " /MediaBox [0 0 200 200] /Group <</S /Transparency /CS /DeviceRGB>>",
    )]);
    assert_eq!(spaces_of(group), ["DeviceCMYK 4 [page]"]);
    assert_eq!(
        spaces_of(
            Doc::one(
                b"1 0 0 rg BT /F 12 Tf 3 Tr (a) Tj ET",
                "<</Font <</F 100 0 R>>>>"
            )
            .obj(100, b"<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
        ),
        Vec::<String>::new()
    );
}

#[test]
fn image_soft_mask_and_jpx() {
    let image = Doc::one(b"q 10 0 0 10 0 0 cm /Im Do Q", "<</XObject <</Im 100 0 R>>>>")
        .obj(
            100,
            &stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceCMYK /SMask 101 0 R",
                b"\x00\x00\x00\x00",
            ),
        )
        .obj(
            101,
            &stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                b"\x80",
            ),
        );
    assert_eq!(spaces_of(image), ["DeviceCMYK 4 [page]"]);
    let jpx = Doc::one(
        b"q 10 0 0 10 0 0 cm /Im Do Q",
        "<</XObject <</Im 100 0 R>>>>",
    )
    .obj(
        100,
        &stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /Filter /JPXDecode",
            b"\x00\x00\x00\x0cjP  \r\n\x87\n",
        ),
    );
    let report = report(&jpx.bytes());
    assert_eq!(codes(&report), ["info.value"]);
    let data = report.data;
    assert!(spaces(&data).is_empty());
    assert!(features(&data).contains(&"image_jpx".to_string()));
}

fn transparency(doc: Doc) -> (Option<bool>, Option<bool>, Vec<String>) {
    let data = data(&doc.bytes());
    let page = data.pages.first().expect("page");
    (
        page.transparency,
        page.overprint,
        page.features.clone().unwrap_or_default(),
    )
}

#[test]
fn transparency_features() {
    let (t, ..) = transparency(Doc::one(
        b"/G gs 0 0 10 10 re f",
        "<</ExtGState <</G <</ca 0.5>>>>>>",
    ));
    assert_eq!(t, Some(true));
    let (t, ..) = transparency(Doc::one(
        b"0 0 10 10 re f",
        "<</ExtGState <</G <</BM /Multiply>>>>>>",
    ));
    assert_eq!(t, Some(false));
    let (t, _, features) = transparency(Doc::new(vec![
        Page::new(b"1 0 0 rg 0 0 10 10 re f", "<<>>")
            .extra(" /MediaBox [0 0 200 200] /Group <</S /Transparency>>"),
    ]));
    assert_eq!(t, Some(false));
    assert!(features.contains(&"page_group".to_string()));
    let (t, ..) = transparency(Doc::one(b"/F Do", "<</XObject <</F 100 0 R>>>>").obj(
        100,
        &form(b"0 0 10 10 re f", "<<>>", " /Group <</S /Transparency>>"),
    ));
    assert_eq!(t, Some(true));
    let (t, ..) = transparency(
        Doc::one(b"q 10 0 0 10 0 0 cm /Im Do Q", "<</XObject <</Im 100 0 R>>>>")
            .obj(
                100,
                &stream(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 101 0 R",
                    b"\x00",
                ),
            )
            .obj(
                101,
                &stream(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                    b"\x80",
                ),
            ),
    );
    assert_eq!(t, Some(true));
    // `/CA` of an annotation is transparency where the engine draws it itself; beside an appearance
    // stream the key has no use (ISO 32000-2 Table 166).
    for (appearance, expected) in [("/AP <</N 101 0 R>>", false), ("", true)] {
        let (t, ..) = transparency(
            Doc::new(vec![
                Page::new(b"", "<<>>").extra(" /MediaBox [0 0 200 200] /Annots [100 0 R]"),
            ])
            .header("2.0")
            .obj(
                100,
                format!(
                    "<</Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /C [1 0 0] /CA 0.5 \
                     {appearance}>>"
                )
                .as_bytes(),
            )
            .obj(101, &form(b"0 0 10 10 re f", "<<>>", "")),
        );
        assert_eq!(t, Some(expected), "{appearance}");
    }
    let (_, overprint, _) = transparency(Doc::one(
        b"/G gs 0 0 0 1 k 0 0 10 10 re f",
        "<</ExtGState <</G <</OP true>>>>>>",
    ));
    assert_eq!(overprint, Some(true));
    let (t, ..) = transparency(
        Doc::one(b"/F Do", "<</XObject <</F 100 0 R>>>>")
            .obj(100, &form(b"0 0 10 10 re f", "<<>>", " /Group <</S /Foo>>")),
    );
    assert_eq!(t, Some(false));
}
