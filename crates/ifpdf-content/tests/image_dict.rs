//! The data slice of an inline image in the event, `/Alternates` and the task of the feature
//! `image_soft_mask`.
mod common;

use common::*;
use ifpdf_content::{Feature, Flow, Interpreter, Options, Paint, PaintKind, Sink};

/// The image data from the events: for an inline one the slice, for an XObject `None`.
#[derive(Default)]
struct Grab(Vec<Option<Vec<u8>>>);

impl Sink for Grab {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Image(image) = paint.kind {
            self.0.push(image.inline_data().map(<[u8]>::to_vec));
        }
        Flow::Continue
    }
}

fn grab(bytes: &[u8]) -> Vec<Option<Vec<u8>>> {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Grab::default();
    interpreter.run(&page, &mut sink).unwrap();
    sink.0
}

#[test]
fn inline_event_carries_its_data_slice() {
    // Data with bytes of an 'EI'-like look inside: the slice is exactly from the byte after `ID`
    // and the space to `EI` by the length W·H.
    let page = Page::new(
        b"q 4 0 0 1 0 0 cm BI /W 4 /H 1 /CS /G /BPC 8 ID \x10EI\x90 EI Q\nq 2 0 0 1 0 0 cm BI /W 2 /H 1 /CS /G /BPC 8 /F /AHx ID 40C0> EI Q",
        b"<<>>",
    );
    let got = grab(&page.bytes());
    assert_eq!(
        got,
        vec![Some(b"\x10EI\x90".to_vec()), Some(b"40C0>".to_vec())]
    );
}

#[test]
fn xobject_event_has_no_inline_data() {
    let page = Page::new(b"/Im1 Do", b"<</XObject <</Im1 11 0 R>>>>").obj(
        11,
        &stream(
            b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
            b"\x80",
        ),
    );
    assert_eq!(grab(&page.bytes()), vec![None]);
}

#[test]
fn soft_mask_belongs_to_transparency_task() {
    assert_eq!(Feature::ImageSoftMask.task(), "R10");
}

/// The fields of the images of page 1 and the notes of the run, but the dictionary.
#[derive(Default)]
struct Fields(Vec<String>);

impl Sink for Fields {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Image(image) = paint.kind {
            self.0.push(format!(
                "{} {} {:?} {:?} {:?} {:?} {} {} {:?}",
                image.width,
                image.height,
                image.bits,
                image.space,
                image.masks,
                image.filters,
                image.decode,
                image.interpolate,
                image.inline_data()
            ));
        }
        Flow::Continue
    }
}

/// The images of page 1 and the notes of its run ([`Fields`]).
fn read(bytes: &[u8], gs: bool) -> Vec<String> {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    interpreter.set_gs_reading(gs);
    let mut sink = Fields::default();
    let page = doc.page(1).unwrap().unwrap();
    let outcome = interpreter.run(&page, &mut sink).unwrap();
    for warning in outcome.warnings.iter().chain(&outcome.repairs) {
        sink.0.push(format!("{} {}", warning.code, warning.text));
    }
    sink.0
}

/// A page with the image XObject of `keys`; object 12 is null.
fn xobject(keys: &str) -> Vec<u8> {
    let dict = format!("/Type /XObject /Subtype /Image {keys}");
    Page::new(b"/Im1 Do", b"<</XObject <</Im1 11 0 R>>>>")
        .obj(11, &stream(dict.as_bytes(), b"\x80"))
        .obj(12, b"null")
        .bytes()
}

/// The full name beside its abbreviation of another value in an image XObject (ISO 32000-2
/// 8.9.7): the image of the full names with one `pdf.by_standard` note for all the pairs; an
/// equal value and `/F`, the file specification, give none.
#[test]
fn a_full_name_wins_over_its_abbreviation_with_one_note() {
    let gray = "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    let alone = read(&xobject(gray), false);
    let both = read(&xobject(&format!("{gray} /W 2 /H 1 /CS /DeviceRGB")), false);
    let [images @ .., note] = &both[..] else {
        panic!("{both:?}");
    };
    assert_eq!(images, alone);
    let pairs = "/Width beside /W, /ColorSpace beside /CS:";
    assert!(
        note.starts_with("pdf.by_standard ") && note.contains(pairs) && note.contains("8.9.7"),
        "{note}"
    );
    let equal = format!("{gray} /W 1 /H 1 /BPC 8 /CS /DeviceGray /D 12 0 R");
    assert_eq!(read(&xobject(&equal), false), alone);
}

/// A null value, and a reference to a null object, is an absent key (ISO 32000-2 7.3.7, 7.3.10), so
/// the other name of the key speaks: the image and the notes are those of the page without it.
#[test]
fn a_null_key_is_an_absent_one() {
    let size = "/Width 1 /Height 1";
    let gray = "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    let stencil = "/Width 1 /Height 1 /ImageMask true";
    for (keys, null) in [
        (gray, "/Decode null"),
        (gray, "/Decode 12 0 R"),
        (&format!("{gray} /D [1 0]"), "/Decode null"),
        (gray, "/ImageMask null"),
        (gray, "/Interpolate null"),
        (gray, "/Intent null"),
        (gray, "/Mask null"),
        (gray, "/SMask null"),
        (gray, "/Filter null"),
        (gray, "/Alternates null"),
        (
            &format!("{size} /BPC 8 /CS /DeviceGray"),
            "/ColorSpace null",
        ),
        (
            &format!("{size} /BPC 8 /CS /DeviceGray"),
            "/BitsPerComponent null",
        ),
        ("/W 1 /Height 1 /ImageMask true", "/Width null"),
        (stencil, "/Decode null"),
        (stencil, "/BitsPerComponent null"),
        (stencil, "/ColorSpace null"),
        (&format!("{size} /Filter /JPXDecode"), "/ColorSpace null"),
        (
            &format!("{size} /Filter /JPXDecode"),
            "/BitsPerComponent 12 0 R",
        ),
        (&format!("{size} /BitsPerComponent 8"), "/ColorSpace null"),
    ] {
        for gs in [false, true] {
            let (without, with) = (xobject(keys), xobject(&format!("{keys} {null}")));
            assert_eq!(
                read(&with, gs),
                read(&without, gs),
                "{keys} {null}, gs {gs}"
            );
        }
    }
    let gray = "/W 1 /H 1 /BPC 8 /CS /G";
    let inline = |keys: &str| {
        let content = format!("BI {keys} ID 80 EI");
        Page::new(content.as_bytes(), b"<<>>").bytes()
    };
    for (keys, null) in [
        (gray, "/D null"),
        (gray, "/Decode null"),
        (&format!("{gray} /Decode [1 0]"), "/D null"),
        (&format!("{gray} /Filter /AHx"), "/F null"),
        (&format!("{gray} /F /AHx"), "/DP null"),
        (gray, "/L null"),
        (gray, "/IM null"),
        (gray, "/I null"),
        (gray, "/Intent null"),
        ("/W 1 /H 1 /BPC 8 /ColorSpace /G", "/CS null"),
        ("/W 1 /H 1 /BPC 8", "/CS null"),
        ("/W 1 /H 1 /IM true", "/BPC null"),
        ("/W 1 /H 1 /IM true", "/CS null"),
    ] {
        for gs in [false, true] {
            let (without, with) = (inline(keys), inline(&format!("{keys} {null}")));
            assert_eq!(
                read(&with, gs),
                read(&without, gs),
                "{keys} {null}, gs {gs}"
            );
        }
    }
}
