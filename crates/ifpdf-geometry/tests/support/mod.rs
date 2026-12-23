//! Synthetic pages of the tests, built here: none is stored.
#![allow(dead_code)]

use ifpdf_model::{Bytes, Document};

/// A stream object.
pub fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A document whose objects are numbered from 1 in order: 1 the catalog, then the rest.
pub fn open(objects: &[Vec<u8>]) -> Document {
    let bytes = ifpdf_cos::testing::document(objects);
    Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("a document")
}

/// The Separation `X` and `Y` and the DeviceN `[X Y]` of the pages, all over DeviceCMYK.
pub const SPACES: &str = "/CX [/Separation /X /DeviceCMYK 5 0 R] \
     /CY [/Separation /Y /DeviceCMYK 5 0 R] /CN [/DeviceN [/X /Y] /DeviceCMYK 6 0 R]";

/// A circle of four cubics around `(x, y)` of radius `r`, as content.
pub fn circle(x: f64, y: f64, r: f64) -> String {
    let k = 0.552_284_749_8 * r;
    format!(
        "{} {y} m {} {} {} {} {x} {} c {} {} {} {} {} {y} c {} {} {} {} {x} {} c {} {} {} {} {} {y} c h",
        x + r,
        x + r,
        y + k,
        x + k,
        y + r,
        y + r,
        x - k,
        y + r,
        x - r,
        y + k,
        x - r,
        x - r,
        y - k,
        x - k,
        y - r,
        y - r,
        x + k,
        y - r,
        x + r,
        y - k,
        x + r,
    )
}

/// The content of page S1: spot ink `X`, its objects pairwise disjoint.
pub fn s1_content() -> String {
    let circle = circle(85.0, 85.0, 15.0);
    [
        // 0: Separation X at 0.5.
        "/CX cs 0.5 scn 10 10 40 40 re f",
        // 1: DeviceN [X Y], X > 0.
        "/CN cs 0.625 0.25 scn 70 10 40 40 re f",
        // 2: DeviceN [X Y], X = 0.
        "/CN cs 0 0.75 scn 130 10 40 40 re f",
        // 3: Separation X at tint 0.
        "/CX cs 0 scn 190 10 40 40 re f",
        // 4: a rotated and scaled CTM.
        "q 0.866 0.5 -0.5 0.866 270 10 cm 1.5 0 0 1.5 0 0 cm /CX cs 1 scn 0 0 20 20 re f Q",
        // 5, 6: a form with a /Matrix and its fill.
        "q 1 0 0 1 310 10 cm /Fm Do Q",
        // 7: a rectangle clip.
        "q 10 70 30 30 re W n /CX cs 1 scn 0 60 45 45 re f Q",
        // 8: a circular clip of curves.
        &format!("q {circle} W n /CX cs 1 scn 65 65 40 40 re f Q"),
        // 9: an even-odd ring.
        "/CX cs 1 scn 130 70 40 40 re 140 80 20 20 re f*",
        // 10: `B`: the fill in X, the stroke in Y.
        "q /CX cs 1 scn /CY CS 1 SCN 4 w 195 75 30 30 re B Q",
        // 11, 12: a stroked closed path and an open one.
        "q /CX CS 1 SCN 3 w 250 75 m 280 75 l 265 100 l h S Q",
        "q /CX CS 1 SCN 3 w 310 75 m 330 100 l 350 75 l S Q",
        // 13: a path in a `BDC /OC` that is off.
        "/OC /Off BDC /CX cs 1 scn 10 130 40 40 re f EMC",
        // 14, 15: a form whose /OC is off.
        "q 1 0 0 1 70 130 cm /Foc Do Q",
        // 16, 17: a form that leaves a `BDC /OC` (off) open, a path after its `Do`: hidden.
        "/Fopen Do /CX cs 1 scn 130 130 40 40 re f EMC",
        // 18, 19: a form whose `EMC` closes the page's `BDC /OC` (off), a path after: shown.
        "/OC /Off BDC /Femc Do /CX cs 1 scn 190 130 40 40 re f",
        // 20: a `BDC /OC` with a direct dictionary of a group: shown, no entry.
        "/OC << /Type /OCG /Name (Direct) >> BDC /CX cs 1 scn 250 130 40 40 re f EMC",
        // 21: text in X.
        "BT /F 12 Tf /CX cs 1 scn 10 200 Td (Hi) Tj ET",
        // 22: an image in X.
        "q 30 0 0 30 70 190 cm /Im Do Q",
        // 23: `sh` in X.
        "q 130 190 40 40 re W n /Sh sh Q",
        // 24: a path in Y only.
        "/CY cs 1 scn 190 190 40 40 re f",
    ]
    .join("\n")
}

/// Page S1 in a document: 1 catalog, 2 pages, 3 the page, 4 its content, 5 and 6 the tint
/// transforms, 7 the group `Off` (off), 8 the group `On`, 9 to 12 the forms, 13 the image, 14
/// the shading, 15 its function.
pub fn s1() -> Document {
    with_content(&s1_content())
}

/// A page with the resources of page S1 and `content`.
pub fn with_content(content: &str) -> Document {
    let fill = "/CX cs 1 scn 0 0 40 40 re f";
    let form = |extra: &str, content: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 50 50] {extra} \
                 /Resources << /ColorSpace << {SPACES} >> /Properties << /Off 7 0 R >> >>"
            ),
            content.as_bytes(),
        )
    };
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [7 0 R 8 0 R] \
           /D << /OFF [7 0 R] >> >> >>"
            .to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /Contents 4 0 R \
             /Resources << /ColorSpace << {SPACES} >> /Properties << /Off 7 0 R /On 8 0 R >> \
             /XObject << /Fm 9 0 R /Foc 10 0 R /Fopen 11 0 R /Femc 12 0 R /Im 13 0 R >> \
             /Shading << /Sh 14 0 R >> \
             /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>".to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ add 0 0 0 4 -1 roll }",
        ),
        b"<< /Type /OCG /Name (Off) >>".to_vec(),
        b"<< /Type /OCG /Name (On) >>".to_vec(),
        form("/Matrix [0.8 0 0 0.8 10 0]", fill),
        form("/OC 7 0 R", fill),
        form("", "/OC /Off BDC"),
        form("", "EMC"),
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
             /ColorSpace [/Separation /X /DeviceCMYK 5 0 R]",
            &[0xFF; 4],
        ),
        b"<< /ShadingType 2 /ColorSpace [/Separation /X /DeviceCMYK 5 0 R] \
           /Coords [130 0 170 0] /Function 15 0 R >>"
            .to_vec(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0.25] /C1 [1] /N 1 >>".to_vec(),
    ];
    open(&objects)
}

/// The content of page S2: strokes, text, an image and a form in the spot ink `X`, pairwise
/// disjoint; one rectangle has its left side on `x = 200`.
pub fn s2_content() -> String {
    let text = "il".repeat(40);
    [
        // 0 to 2: the joins 0, 1, 2.
        "q /CX CS 1 SCN 6 w 0 J 0 j 20 20 m 40 50 l 60 20 l S Q".to_owned(),
        "q /CX CS 1 SCN 6 w 0 J 1 j 70 20 m 90 50 l 110 20 l S Q".to_owned(),
        "q /CX CS 1 SCN 6 w 0 J 2 j 120 20 m 140 50 l 160 20 l S Q".to_owned(),
        // 3 to 5: the caps 0, 1, 2.
        "q /CX CS 1 SCN 8 w 0 J 180 25 m 220 25 l S Q".to_owned(),
        "q /CX CS 1 SCN 8 w 1 J 180 45 m 220 45 l S Q".to_owned(),
        "q /CX CS 1 SCN 8 w 2 J 240 25 m 280 25 l S Q".to_owned(),
        // 6: a short segment with a miter join.
        "q /CX CS 1 SCN 4 w 0 j 10 M 300 20 m 303 23 l 306 20 l S Q".to_owned(),
        // 7: a dash with a phase.
        "q /CX CS 1 SCN 3 w [8 4] 2 d 240 50 m 380 50 l S Q".to_owned(),
        // 8: a dashed width-0 line: gaps of 12 px at 144 ppi.
        "q /CX CS 1 SCN 0 w [6 6] 0 d 10 290 m 390 290 l S Q".to_owned(),
        // 9: a CTM scaling x and y differently: an elliptic pen.
        "q 3 0 0 1 20 80 cm /CX CS 1 SCN 2 w 0 0 m 20 15 l S Q".to_owned(),
        // 10: a stroke cut by a clip.
        "q 100 70 30 30 re W n /CX CS 1 SCN 6 w 90 85 m 140 85 l S Q".to_owned(),
        //
        "q 2 0 0 2 130 60 cm /CX CS 1 SCN 4 w 2 j 10 10 m 20 30 l 30 10 l 10 22 l 30 22 l h S Q"
            .to_owned(),
        // 12, 13: a text line of 80 glyphs in `Tr` 0 and one in `Tr` 1.
        format!("BT /F 20 Tf /CX cs 1 scn 10 245 Td ({text}) Tj ET"),
        "q 0.4 w BT 1 Tr /F 24 Tf /CX CS 1 SCN 10 180 Td (ABCDEFGH) Tj ET Q".to_owned(),
        // 14: an image of one constant sample.
        "q 30 0 0 30 300 150 cm /Im Do Q".to_owned(),
        // 15, 16: a form under a clip, and its fill.
        "q 260 200 30 30 re W n 1 0 0 1 250 190 cm /Fm Do Q".to_owned(),
        // 17: a rectangle whose left side lies on x = 200.
        "/CX cs 1 scn 200 100 20 30 re f".to_owned(),
        // 18: a circle of four cubics alone.
        format!("/CX cs 1 scn {} f", circle(340.0, 100.0, 15.0)),
        // 19: a circle under a clip that cuts it.
        format!(
            "q 360 130 40 40 re W n /CX cs 1 scn {} f Q",
            circle(365.0, 150.0, 12.0)
        ),
        // 20: two overlapping subpaths.
        format!(
            "/CX cs 1 scn {} {} f",
            circle(60.0, 220.0, 12.0),
            circle(70.0, 220.0, 12.0)
        ),
        // 21: a dashed closed subpath with a curve.
        "q /CX CS 1 SCN 2 w [5 3] 0 d 120 210 m 120 240 160 240 160 210 c h S Q".to_owned(),
    ]
    .join("\n")
}

/// Page S2 in a document with the resources of page S1.
pub fn s2() -> Document {
    with_content(&s2_content())
}
