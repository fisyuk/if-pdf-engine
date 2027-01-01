//! The bounds of a text paint left out ([`Paint::omitted`]): the `/FontBBox` of the font is found
//! where the font descriptor, the box or its numbers are references, as they are in most files.
mod common;

use common::*;
use ifpdf_content::{Flow, Interpreter, Options, Paint, Sink};
use ifpdf_model::Rect;

#[derive(Default)]
struct Bounds(Vec<Option<Rect>>);

impl Sink for Bounds {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let media = Rect {
            left: 0.0,
            bottom: 0.0,
            right: 200.0,
            top: 200.0,
        };
        self.0
            .push(paint.omitted(media, "test", "test", String::new()).bounds);
        Flow::Continue
    }
}

/// The bounds of one glyph of size 10 at (50, 60) in the font `font`, with the objects 20 and up.
fn bounds(font: &str, objects: &[(u32, &str)]) -> Option<Rect> {
    let mut page = Page::new(
        b"BT /F 10 Tf 50 60 Td <0061> Tj ET",
        b"<</Font <</F 10 0 R>>>>",
    )
    .obj(10, font.as_bytes());
    for (number, body) in objects {
        page = page.obj(*number, body.as_bytes());
    }
    let bytes = page.bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = Bounds::default();
    interpreter
        .run(&page, &mut sink)
        .expect("a run without a refusal");
    assert_eq!(sink.0.len(), 1, "one text paint: {font}");
    sink.0[0]
}

const TYPE0: &str = "<</Type /Font /Subtype /Type0 /BaseFont /A /Encoding /Identity-H \
                     /DescendantFonts 11 0 R>>";
const CID: &str = "<</Type /Font /Subtype /CIDFontType2 /BaseFont /A /DW 0 \
                   /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> \
                   /FontDescriptor 20 0 R>>";

fn simple(descriptor: &str) -> String {
    format!(
        "<</Type /Font /Subtype /TrueType /BaseFont /A /FirstChar 0 /LastChar 97 \
         /Widths [{}] /FontDescriptor {descriptor}>>",
        "0 ".repeat(98)
    )
}

fn descriptor(bbox: &str) -> String {
    format!("<</Type /FontDescriptor /FontName /A /Flags 32 /FontBBox {bbox}>>")
}

#[test]
fn the_font_box_is_found_through_references() {
    // [0 -200 1000 800] in thousandths of the size 10, at (50, 60).
    let want = Rect {
        left: 50.0,
        bottom: 58.0,
        right: 60.0,
        top: 68.0,
    };
    let array = "[0 -200 1000 800]";
    let near = |got: Option<Rect>, name: &str| {
        let got = got.unwrap_or_else(|| panic!("{name}: no bounds"));
        for (a, b) in [
            (got.left, want.left),
            (got.bottom, want.bottom),
            (got.right, want.right),
            (got.top, want.top),
        ] {
            assert!((a - b).abs() < 1e-9, "{name}: {got:?}, not {want:?}");
        }
    };
    let direct = descriptor(array);
    let behind = descriptor("21 0 R");
    let numbers = descriptor("[0 22 0 R 1000 23 0 R]");
    near(bounds(&simple(&direct), &[]), "a direct descriptor");
    near(
        bounds(&simple("20 0 R"), &[(20, &direct)]),
        "a referenced descriptor",
    );
    near(
        bounds(&simple("20 0 R"), &[(20, &behind), (21, array)]),
        "a referenced box",
    );
    near(
        bounds(
            &simple("20 0 R"),
            &[(20, &numbers), (22, "-200"), (23, "800")],
        ),
        "referenced numbers",
    );
    near(
        bounds(TYPE0, &[(11, "[12 0 R]"), (12, CID), (20, &direct)]),
        "a Type 0 font",
    );
}

/// A box that cannot be read leaves the bounds out and refuses nothing.
#[test]
fn a_font_box_that_cannot_be_read_gives_no_bounds() {
    for (name, bbox, extra) in [
        ("a loop", "21 0 R", "21 0 R"),
        ("no object", "30 0 R", "null"),
        ("three numbers", "[0 0 1]", "null"),
        ("no area", "[0 0 0 0]", "null"),
    ] {
        let body = descriptor(bbox);
        let got = bounds(&simple("20 0 R"), &[(20, &body), (21, extra)]);
        assert_eq!(got, None, "{name}");
    }
}
