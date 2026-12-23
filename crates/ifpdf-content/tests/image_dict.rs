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
