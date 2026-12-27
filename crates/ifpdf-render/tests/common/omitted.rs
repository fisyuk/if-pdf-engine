//! The pages of the records tests: the kinds page, shared by `tests/omitted.rs` and the
//! preview's k fall-back case (`ifpdf-preview` `src/tests.rs`).

/// A PDF of the objects `objects` (object 1 the catalog, 2 the pages, 3 the page); a stream
/// object is given as its dictionary and data.
pub fn pdf(objects: &[(String, Option<Vec<u8>>)]) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, (dict, data)) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend(format!("{} 0 obj\n", i + 1).as_bytes());
        match data {
            Some(data) => {
                bytes.extend(format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes());
                bytes.extend(data);
                bytes.extend(b"\nendstream");
            }
            None => bytes.extend(dict.as_bytes()),
        }
        bytes.extend(b"\nendobj\n");
    }
    let xref = bytes.len();
    bytes.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in offsets {
        bytes.extend(format!("{offset:010} 00000 n \n").as_bytes());
    }
    bytes.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    bytes
}

pub fn dict(text: &str) -> (String, Option<Vec<u8>>) {
    (text.to_string(), None)
}

pub fn stream(dict: &str, data: &[u8]) -> (String, Option<Vec<u8>>) {
    (dict.to_string(), Some(data.to_vec()))
}

/// The content of the kinds page: one object per kind, each cause with its own note text, every
/// case in `q`…`Q`. The last but one is drawn with a repair: a fill after a `cs` of a space the
/// page does not have. The last is a note: a form whose `/BBox` has no height.
///
pub const KINDS: &str = "\
q /C1 cs 1 0 0 sc 10 10 20 20 re f Q
q /C2 CS 0 0 1 SC 4 w 40 10 20 20 re S Q
q 0 1 0 rg /C3 CS 0 0 1 SC 2 w 70 10 20 20 re B Q
BT /T3 10 Tf 100 10 Td (ab) Tj ET
q 20 0 0 10 30 40 cm /Im Do Q
q 10 0 0 10 60 40 cm BI /W 2 /H 2 /IM true /BPC 8 ID \x00\x00\x00\x00 EI Q
/Fm Do
q 100 180 0 0 re W n /Sh sh Q
/Missing Do
q /GN gs q 120 10 10 10 re f Q 140 10 10 10 re f Q
q 1 0 0 1 100 100 cm /GM gs 1 0 0 1 5 5 cm 0 0 10 10 re f Q
q 1 0 0 1 50 150 cm /GM gs Q
q 30 0 0 30 160 40 cm /Mi Do Q
q /Nope cs 10 120 10 10 re f Q
/Fe Do
";

/// The kinds page: object 4 its content [`KINDS`], object 5 a second content stream whose
/// external file does not exist.
pub fn kinds_pdf() -> Vec<u8> {
    pdf(&[
        dict("<< /Type /Catalog /Pages 2 0 R >>"),
        dict("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        dict(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents [4 0 R 5 0 R] \
             /Annots [14 0 R] /Resources << \
             /XObject << /Im 6 0 R /Fm 7 0 R /Mi 15 0 R /Fe 20 0 R >> /Shading << /Sh 8 0 R >> \
             /Font << /T3 9 0 R >> /ExtGState << /GN 11 0 R /GM 12 0 R >> \
             /ColorSpace << /C1 [/CalRGB << /Gamma [1 1 1] >>] \
             /C2 [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [1 1] >>] \
             /C3 [/CalRGB << /WhitePoint [0.9505 1 1.089] /Matrix [1 0 0 1 0 0] >>] >> >> >>",
        ),
        stream("", KINDS.as_bytes()),
        stream("/F (missing-part.bin)", b""),
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /DCTDecode",
            // `FF FF D8`: no SOI at the start; a kind drawn as the reference draws it (the
            // page is drawn without the image).
            b"\xff\xff\xd8\xff\xd9",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200] \
             /Resources << /XObject << /Fm 7 0 R >> >>",
            b"/Fm Do",
        ),
        dict(
            "<< /ShadingType 2 /ColorSpace [/Indexed /DeviceRGB 1 <ff000000ff00>] \
             /Coords [0 0 200 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>",
        ),
        dict(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 16 0 R /b 18 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a /b] >> \
             /FirstChar 97 /LastChar 98 /Widths [1000 1000] \
             /Resources << /XObject << /Ig 19 0 R >> >> >>",
        ),
        dict("<< >>"),
        dict("<< /Type /ExtGState /SMask 5 >>"),
        dict("<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 13 0 R >> >>"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Matrix [1 0 0 1 2 3] \
             /Group << /S /Transparency /CS /Foo >>",
            b"0 g 0 0 10 10 re f",
        ),
        dict(
            "<< /Type /Annot /Subtype /Link /F 4 /Rect [150 150 190 190] /Border 5 \
             /AP << /N 17 0 R >> >>",
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Mask [0]",
            b"\x00\x40\x80\xff",
        ),
        stream("", b"1000 0 d0 0 0 1000 1000 re f"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
            b"0 g 0 0 40 40 re f",
        ),
        stream("", b"1000 0 d0 q 1000 0 0 1000 0 0 cm /Ig Do Q"),
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /DCTDecode",
            b"\xff\xd8\xff\xd9",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 50 0]",
            b"0 g 0 0 50 50 re f",
        ),
    ])
}
