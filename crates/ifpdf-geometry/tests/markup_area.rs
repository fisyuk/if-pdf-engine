//! `markup_on_screen` against the two renders it speaks of: a pixel outside the boxes, each grown
//! by two pixels, is the same with the comments and without them.
mod support;

use ifpdf_geometry::{AnnotationChoice, MarkupArea, Options, markup_on_screen};
use ifpdf_model::Document;
use ifpdf_render::{Composes, Plates, Samples, render};

/// A page of 200 × 200 pt with one comment `annot`; objects 6 and 7 are the `more` ones.
fn document(page: &str, content: &str, annot: &str, more: [Vec<u8>; 2]) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {page} /Contents 4 0 R \
             /Annots [5 0 R] >>"
        )
        .into_bytes(),
        support::stream("", content.as_bytes()),
        format!("<< /Type /Annot {annot} >>").into_bytes(),
    ];
    objects.extend(more);
    support::open(&objects)
}

fn plates(doc: &Document, annotations: AnnotationChoice) -> Plates {
    let page = doc.page(1).expect("page 1").expect("page 1");
    let mut options = ifpdf_render::Options::new(72);
    options.annotations = annotations;
    render(doc, &page, &options).expect("renders").plates
}

fn area(doc: &Document) -> MarkupArea {
    let page = doc.page(1).expect("page 1").expect("page 1");
    markup_on_screen(doc, &page, &Options::default()).expect("an area")
}

/// The pixels, from the upper left corner, that differ between the two choices.
fn changed(doc: &Document) -> Vec<[f64; 2]> {
    let without = plates(doc, AnnotationChoice::WithoutMarkup);
    let with = plates(doc, AnnotationChoice::MarkupOnScreen);
    assert_eq!((with.width, with.height), (200, 200));
    assert_eq!(with.planes.len(), without.planes.len());
    let mut found = vec![false; 200 * 200];
    for (a, b) in with.planes.iter().zip(&without.planes) {
        let (Samples::U8(a), Samples::U8(b)) = (&a.samples, &b.samples) else {
            panic!("8 bits");
        };
        for (at, found) in found.iter_mut().enumerate() {
            *found |= a[at] != b[at];
        }
    }
    let places = found.iter().enumerate().filter(|(_, differs)| **differs);
    places
        .map(|(at, _)| [(at % 200) as f64, (at / 200) as f64])
        .collect()
}

const PAPER: &str = "0 0.1 0.2 0.1 k 0 0 200 200 re f";

/// The comment changes pixels, and none of them lies outside its box; `turned`: `/Rotate 90`.
fn within(name: &str, doc: &Document, turned: bool) {
    let MarkupArea::Boxes(boxes) = area(doc) else {
        panic!("{name}: boxes expected");
    };
    let &[[x0, y0, x1, y1]] = &boxes[..] else {
        panic!("{name}: one box expected, not {boxes:?}");
    };
    // The box on the raster, its rows from the top.
    let [left, top, right, bottom] = if turned {
        [y0, x0, y1, x1]
    } else {
        [x0, 200.0 - y1, x1, 200.0 - y0]
    };
    let changed = changed(doc);
    assert!(!changed.is_empty(), "{name}: the comment is not drawn");
    let outside = changed.iter().filter(|[x, y]| {
        x + 1.0 <= left - 2.0 || *x >= right + 2.0 || y + 1.0 <= top - 2.0 || *y >= bottom + 2.0
    });
    assert_eq!(outside.count(), 0, "{name}: outside {boxes:?}");
}

/// The appearances the engine makes: each leaves `/Rect` in a way of its own.
#[test]
fn own_appearances() {
    const SMALL: &str = "/Rect [90 90 110 110]";
    const QUADS: &str = "/QuadPoints [50 120 150 120 50 80 150 80]";
    for (name, annot) in [
        (
            "Highlight",
            format!("/Subtype /Highlight {SMALL} {QUADS} /C [1 1 0]"),
        ),
        (
            "Underline",
            format!("/Subtype /Underline {SMALL} {QUADS} /C [1 0 0]"),
        ),
        (
            "Squiggly",
            format!("/Subtype /Squiggly {SMALL} {QUADS} /C [1 0 0]"),
        ),
        (
            "Line",
            format!(
                "/Subtype /Line {SMALL} /L [50 100 150 100] /LE [/OpenArrow /Square] /C [1 0 0] \
                 /IC [0 0 1] /BS << /W 6 >>"
            ),
        ),
        (
            "Square",
            "/Subtype /Square /Rect [60 60 140 140] /C [1 0 0] /BS << /W 24 >>".to_owned(),
        ),
        (
            "Polygon",
            format!(
                "/Subtype /Polygon {SMALL} /Vertices [60 60 140 60 100 150] /C [1 0 0] \
                 /BS << /W 9 >>"
            ),
        ),
        (
            "Ink",
            format!("/Subtype /Ink {SMALL} /InkList [[40 100 160 100]] /C [1 0 0] /BS << /W 16 >>"),
        ),
        (
            "FreeText",
            "/Subtype /FreeText /Rect [80 80 150 130] /DA (/Helv 12 Tf 1 0 0 rg) /Contents (Text) \
             /IT /FreeTextCallout /CL [20 20 50 100 80 100] /LE /OpenArrow /BS << /W 3 >>"
                .to_owned(),
        ),
        // No border: the text alone, placed by the height of its font.
        (
            "FreeText, the text",
            "/Subtype /FreeText /Rect [40 40 160 160] /DA (/Helv 12 Tf 1 0 0 rg) \
             /Contents (Hy\rHy\rHy) /Border [0 0 0]"
                .to_owned(),
        ),
        (
            "Text",
            "/Subtype /Text /Rect [90 90 95 95] /Name /Comment /C [1 0 0]".to_owned(),
        ),
        (
            "Stamp",
            "/Subtype /Stamp /Rect [50 80 150 120] /Name /Approved /C [1 0 0]".to_owned(),
        ),
    ] {
        let doc = document("", PAPER, &annot, [b"null".to_vec(), b"null".to_vec()]);
        within(name, &doc, false);
    }
}

/// The error of the height an own text is placed by grows with the text above 97 pt, so the area
/// of one line at 194 pt is twice as high as at 97 pt.
#[test]
fn the_margin_grows_with_the_text() {
    let height = |size: u32| {
        let annot = format!(
            "/Subtype /FreeText /Rect [0 0 200 200] /DA (/Helv {size} Tf) /Contents (H) /Border [0 \
             0 0]"
        );
        let doc = document("", "", &annot, [b"null".to_vec(), b"null".to_vec()]);
        match area(&doc) {
            MarkupArea::Boxes(boxes) => boxes[0][3] - boxes[0][1],
            page => panic!("{page:?}"),
        }
    };
    let (small, large) = (height(97), height(194));
    assert!((large / small - 2.0).abs() < 1e-3, "{small}, {large}");
}

/// An appearance stream: the clip of its `/BBox` as it is placed.
#[test]
fn appearance_streams() {
    let paint = b"0 1 1 0 k -500 -500 1000 1000 re f";
    for (name, page, form, turned) in [
        (
            "a turned /Matrix",
            "",
            "/BBox [0 0 40 20] /Matrix [0.8 0.6 -0.6 0.8 5 9]",
            false,
        ),
        (
            "a /BBox larger than /Rect",
            "",
            "/BBox [-90 -90 300 300]",
            false,
        ),
        ("NoRotate", "/Rotate 90", "/BBox [0 0 40 20]", true),
    ] {
        let flags = if turned { "/F 20" } else { "/F 4" };
        let annot = format!("/Subtype /Stamp /Rect [60 90 120 120] {flags} /AP << /N 6 0 R >>");
        let form = support::stream(&format!("/Type /XObject /Subtype /Form {form}"), paint);
        let doc = document(page, PAPER, &annot, [form, b"null".to_vec()]);
        within(name, &doc, turned);
    }
}

/// The page is composed for the comment alone, drawn or not, so its boxes hold.
#[test]
fn only_sign_of_the_page() {
    let annot = "/Subtype /Square /Rect [60 60 140 140] /C [1 0 0] /IC [0 1 0] /BM /Multiply";
    let doc = document("", PAPER, annot, [b"null".to_vec(), b"null".to_vec()]);
    let page = doc.page(1).expect("page 1").expect("page 1");
    for choice in [
        AnnotationChoice::WithoutMarkup,
        AnnotationChoice::MarkupOnScreen,
    ] {
        let composes = Composes::new(&doc, choice).expect("layers");
        assert!(composes.page(&page).expect("an answer"), "{choice:?}");
    }
    within("Multiply", &doc, false);
}

/// What a comment changes beyond its place gives the whole page.
#[test]
fn the_whole_page() {
    let stamp = "/Subtype /Stamp /Rect [60 90 120 120] /AP << /N 6 0 R >>";
    let form = |resources: &str, content: &[u8]| {
        support::stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 20] /Resources << {resources} >>"
            ),
            content,
        )
    };
    let blend = form(
        "/ExtGState << /G << /BM [/Multiply] >> >>",
        b"/G gs 0 1 1 0 k 0 0 40 20 re f",
    );
    let doc = document("", PAPER, stamp, [blend, b"null".to_vec()]);
    assert_eq!(area(&doc), MarkupArea::Page, "a /BM array");
    // The page paints `/All`: the plane the comment adds takes it over the whole page.
    let tint = support::stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0 exch 0 exch }",
    );
    let spot = form(
        "/ColorSpace << /X [/Separation /X /DeviceCMYK 7 0 R] >>",
        b"/X cs 1 scn 0 0 40 20 re f",
    );
    let page = "/Resources << /ColorSpace << /A [/Separation /All /DeviceCMYK 7 0 R] >> >>";
    let content = "/A cs 0.5 scn 0 0 200 200 re f";
    let doc = document(page, content, stamp, [spot, tint]);
    assert_eq!(area(&doc), MarkupArea::Page, "a spot colour");
}
