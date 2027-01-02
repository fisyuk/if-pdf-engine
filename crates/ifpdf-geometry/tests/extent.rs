//! The box of the marks of a page: one page per path of `extent.rs`, the boxes worked out by hand
//! from the content.
mod support;

use std::sync::Arc;

use ifpdf_content::ColorSpace;
use ifpdf_geometry::{ExtentQuery, Options, PageGeometry};
use support::stream;

const BLACK: [f64; 4] = [10.0, 20.0, 40.0, 60.0];
const PAGE: [f64; 4] = [0.0, 0.0, 200.0, 100.0];

/// The box of a page of 200 x 100 pt and how often the white test ran; white is `1 g`.
/// `resources` may refer to `extra`, numbered from 5.
fn measure(content: &str, resources: &str, extra: &[Vec<u8>]) -> (Option<[f64; 4]>, usize) {
    let mut objects = vec![
        // The layer of the one page that has one: off.
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >> >>"
            .to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R \
             /Resources << {resources} >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    if !resources.contains("/Properties") {
        objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    }
    objects.extend_from_slice(extra);
    let doc = support::open(&objects);
    let page = doc.page(1).expect("page 1").expect("a page");
    let geometry =
        PageGeometry::for_extent(&doc, &page, &Options::default()).expect("a prepared page");
    let mut asked = 0;
    let mut white = |space: &Arc<ColorSpace>, components: &[f64]| {
        asked += 1;
        matches!(**space, ColorSpace::DeviceGray) && components == [1.0]
    };
    let extent = geometry
        .extent(&mut ExtentQuery {
            region: PAGE,
            // Without the right and the top side, as `bbox` asks.
            lines: [0.0, 0.0, 199.99, 99.99],
            tolerance: 0.01,
            white: &mut white,
            cancel: ifpdf_host::Cancel::new(),
        })
        .expect("a box");
    assert_eq!(extent.warnings, [], "{content}");
    (extent.bounds, asked)
}

/// The box of the page is `want`, but for the grid of the polygon operation.
fn check(content: &str, resources: &str, extra: &[Vec<u8>], want: [f64; 4]) {
    let (found, _) = measure(content, resources, extra);
    let near = found.is_some_and(|b| b.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4));
    assert!(near, "{content}\n{found:?}, not {want:?}");
}

/// A page whose marks are the black rectangle and `rest`, of which nothing counts.
fn nothing(rest: &str, resources: &str, extra: &[Vec<u8>]) {
    let content = format!("0 g 10 20 30 40 re f {rest}");
    check(&content, resources, extra, BLACK);
}

#[test]
fn curves_and_strokes() {
    // The top of the curve is 3/4 of the way to its control points.
    let curve = "0 g 10 10 m 10 90 190 90 190 10 c f";
    check(curve, "", &[], [10.0, 10.0, 190.0, 70.0]);
    // A right angle: the mitre is sqrt 2 of the half width long, the bevel 1 / sqrt 2.
    let h = 5.0 * std::f64::consts::FRAC_1_SQRT_2;
    let corner = |limit: &str| format!("0 G 10 w {limit} 40 20 m 100 80 l 160 20 l S");
    let feet = |top: f64| [40.0 - h, 20.0 - h, 160.0 + h, top];
    check(&corner(""), "", &[], feet(80.0 + 2.0 * h));
    check(&corner("1.2 M"), "", &[], feet(80.0 + h));
    let square = "0 G 10 w 2 J 20 50 m 180 50 l S";
    check(square, "", &[], [15.0, 45.0, 185.0, 55.0]);
}

const TYPE3: &str = "/Font << /F << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
     /FontMatrix [0.001 0 0 0.001 0 0] /Encoding << /Differences [98 /b] >> \
     /FirstChar 98 /LastChar 98 /Widths [1000] /CharProcs << /b 5 0 R >> >> >>";

#[test]
fn type_3_glyphs() {
    let glyph = [stream("", b"1000 0 d0 0 g 200 200 300 300 re f")];
    let shown = "0 g BT /F 40 Tf 20 30 Td (b) Tj ET";
    check(shown, TYPE3, &glyph, [28.0, 38.0, 40.0, 50.0]);
    for mode in [3, 7] {
        let hidden = format!("BT {mode} Tr /F 40 Tf 100 30 Td (b) Tj ET");
        nothing(&hidden, TYPE3, &glyph);
    }
}

#[test]
fn clips_and_lines() {
    // Two boxes half a point apart: the second widens the box by less than a point.
    let apart = "10 20 30 40 re f 10.5 20.5 30 40 re f";
    check(apart, "", &[], [10.0, 20.0, 40.5, 60.5]);
    // The slope of the triangle is 50 high at x = 100.
    let cut = "0 g 20 20 m 180 20 l 20 80 l h W n 100 20 80 60 re f";
    check(cut, "", &[], [100.0, 20.0, 180.0, 50.0]);
    // A clip of zero area, a fill of zero height.
    let point = "0 g 10 20 30 40 re f 100 20 0 0 re W n 90 10 50 50 re f";
    check(point, "", &[], [10.0, 20.0, 100.0, 60.0]);
    let thin = "0 g 10 20 100 0 re f";
    check(thin, "", &[], [10.0, 20.0, 110.0, 20.0]);
}

/// A shape that has an area and touches the page or a clip from outside.
#[test]
fn touching_from_outside() {
    for rest in [
        "-30 0 30 100 re f",
        "200 0 30 100 re f",
        "90 18 54 54 re W n 0 18 90 54 re f",
        "-30 0 30 100 re W n -50 -50 500 500 re f",
    ] {
        nothing(rest, "", &[]);
    }
}

#[test]
fn forms_and_shadings() {
    let form = |content: &[u8]| {
        [stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 100]",
            content,
        )]
    };
    let resources = "/XObject << /X 5 0 R >>";
    check("/X Do", resources, &form(b"0 g 10 20 30 40 re f"), BLACK);
    nothing("/X Do", resources, &form(b""));
    let shading = |extra: &str| {
        format!(
            "/Shading << /H << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [50 0 150 0] {extra} \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>"
        )
    };
    let boxed = shading("/BBox [60 20 120 70]");
    check("/H sh", &boxed, &[], [60.0, 20.0, 120.0, 70.0]);
    check("/H sh", &shading(""), &[], PAGE);
}

#[test]
fn white_paints() {
    // Each white object sets its colour anew: the test runs once for black and once for white.
    let two = "0 g 10 20 30 40 re f 1 g 100 30 50 40 re f 1 g 5 5 190 90 re f";
    assert_eq!(measure(two, "", &[]), (Some(BLACK), 2));
    // What has no plain colour counts, white or not.
    let probe = [10.0, 20.0, 150.0, 70.0];
    let cell = "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 50 50] /XStep 50 /YStep 50 \
         /Resources << >>";
    check(
        "0 g 10 20 30 40 re f /U cs 1 /P scn 100 30 50 40 re f",
        "/ColorSpace << /U [/Pattern /DeviceGray] >> /Pattern << /P 5 0 R >>",
        &[stream(cell, b"0 0 50 50 re f")],
        probe,
    );
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
         /ColorSpace /DeviceGray";
    check(
        "0 g 10 20 30 40 re f q 50 0 0 40 100 30 cm /X Do Q",
        "/XObject << /X 5 0 R >>",
        &[stream(image, &[255])],
        probe,
    );
}

#[test]
fn unseen_paints() {
    let none = "/ColorSpace << /N [/Separation /None /DeviceCMYK << /FunctionType 2 \
         /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >>";
    nothing("/N cs 1 scn 100 30 50 40 re f", none, &[]);
    // The group of a soft mask covers the page; it is no mark.
    let group = "/Type /XObject /Subtype /Form /BBox [0 0 200 100] \
         /Group << /S /Transparency /CS /DeviceGray >>";
    check(
        "0 g 10 20 30 40 re f /G gs 100 30 50 40 re f",
        "/ExtGState << /G << /SMask << /S /Luminosity /G 5 0 R >> >> >>",
        &[stream(group, b"0 g 0 0 200 100 re f")],
        [10.0, 20.0, 150.0, 70.0],
    );
    nothing(
        "/OC /O BDC 100 30 50 40 re f EMC",
        "/Properties << /O 5 0 R >>",
        &[b"<< /Type /OCG /Name (off) >>".to_vec()],
    );
}

/// A line of width 0 along a side of a rectangular clip is in the clip; one that only touches
/// the side, or lies beside it, is not.
#[test]
fn a_thin_line_on_a_side_of_a_clip() {
    let at = |rest: &str| {
        let content = format!("20 20 13.58 13.58 re W n 0 G 0 w {rest} S");
        measure(&content, "", &[]).0
    };
    for (path, want) in [
        ("20 15 m 20 50 l", [20.0, 20.0, 20.0, 33.58]),
        ("33.58 15 m 33.58 50 l", [33.58, 20.0, 33.58, 33.58]),
        ("15 20 m 50 20 l", [20.0, 20.0, 33.58, 20.0]),
        ("15 33.58 m 50 33.58 l", [20.0, 33.58, 33.58, 33.58]),
        ("[0 5] 0 d 22 25 m 33 25 l", [22.0, 25.0, 32.0, 25.0]),
    ] {
        let found = at(path);
        let near = found.is_some_and(|b| b.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4));
        assert!(near, "{path}: {found:?}, not {want:?}");
    }
    for path in [
        "10 25 m 20 25 l",
        "33.58 25 m 50 25 l",
        "25 10 m 25 20 l",
        "25 33.58 m 25 50 l",
        // Twice the tolerance outside.
        "19.98 15 m 19.98 50 l",
        "33.6 15 m 33.6 50 l",
    ] {
        assert_eq!(at(path), None, "{path}");
    }
    // A clip without width is a pixel wide (ISO 32000-2, 10.7.4): a line across it leaves a point.
    let across = "50 20 0 60 re W n 0 G 0 w 20 50 m 90 50 l S";
    check(across, "", &[], [50.0, 50.0, 50.0, 50.0]);
}

/// Stroked text under a `Tm` without an inverse is not on the page.
#[test]
fn text_without_an_inverse_has_no_stroke() {
    let font = "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    nothing(
        "BT /F 20 Tf 1 Tr 2 w 1 1 0 0 60 40 Tm (AB) Tj ET",
        font,
        &[],
    );
}
