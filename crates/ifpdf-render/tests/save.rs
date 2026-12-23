//! The model sees edits. A document edited in memory (a new `/Contents` stream of the page and a
//! new MediaBox) is rendered the same way as the same document after saving and reopening:
//! `render(doc) == render(open(save(doc)))` byte for byte, with a full save. An incremental update
//! belongs to the product: `pdfe-incremental/tests/render_save.rs`.
//!
mod common;

use common::{Pdf, open, stream};
use ifpdf_model::{
    Bytes, Dict, Document, Layout, Name, ObjId, Object, Put, SaveOptions, StreamData,
};
use ifpdf_render::{Options, Plates, render};

fn plates(doc: &Document) -> Plates {
    let page = doc.page(1).unwrap().unwrap();
    render(doc, &page, &Options::new(72)).unwrap().plates
}

/// Saves: full `Auto`, `Compact`.
fn options() -> [SaveOptions; 2] {
    [
        SaveOptions::default(),
        SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        },
    ]
}

/// Edit in memory: new content and a new MediaBox of page 3.
fn edited() -> Document {
    let mut doc = open(&Pdf::new("0 0 60 40", "0 0 0 1 k 5 5 20 10 re f").bytes());
    let contents = doc
        .add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(
                b"1 0 0 0 k 10 10 50 30 re f 0 1 0 0 k 40 5 30 20 re f".to_vec(),
            )),
        })
        .unwrap();
    doc.edit(ObjId::new(3, 0), |put| {
        if let Put::Object(Object::Dict(dict)) = put {
            dict.insert(Name::new("Contents"), Object::Ref(contents));
            dict.insert(
                Name::new("MediaBox"),
                Object::Array([0, 0, 80, 50].into_iter().map(Object::Int).collect()),
            );
        }
        Ok(())
    })
    .unwrap();
    doc
}

#[test]
fn render_sees_edits_as_the_saved_file() {
    let original = plates(&open(
        &Pdf::new("0 0 60 40", "0 0 0 1 k 5 5 20 10 re f").bytes(),
    ));
    let doc = edited();
    let before = plates(&doc);
    // The edit is visible: a different size and different plates than the source has.
    assert_eq!((before.width, before.height), (80, 50));
    assert_ne!(before, original);
    for options in options() {
        let saved = doc.save(&options).unwrap();
        let after = plates(&open(saved.bytes.as_ref()));
        assert_eq!(after, before, "{options:?}");
    }
}

/// Result of rendering page 1: plates, or an error without an offset; after a full save the place
/// of the error in the file is different.
fn outcome(doc: &Document) -> Result<Plates, String> {
    let page = doc.page(1).unwrap().unwrap();
    render(doc, &page, &Options::new(72))
        .map(|rendered| rendered.plates)
        .map_err(|error| match error {
            ifpdf_render::Error::Pdf(error) => {
                format!("{:?} {} {:?}", error.kind, error.message, error.object)
            }
            other => format!("{other:?}"),
        })
}

/// Second kind of edit: the dictionary of the form stream `/X1` is edited without changing its
/// data (the data stay `Encoded`, the source's ASCIIHex as is; a new `/Matrix`), form `/X2` is
/// freed (`free`). The in-memory render equals the render after saving and reopening: the plates
/// byte for byte, also when the content draws `/X2` too: a resource that refers to a missing
/// object is an undefined name, and `Do` of an undefined name with `/XObject` present is skipped
/// with a gs repair, as gs draws it.
#[test]
fn render_sees_stream_dict_edits_and_freed_resources_as_the_saved_file() {
    let hex: String = b"1 0 0 0 k 0 0 20 10 re f"
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    for content in ["/X1 Do", "/X1 Do /X2 Do"] {
        let mut pdf = Pdf::new("0 0 80 50", content);
        pdf.resources = "/XObject << /X1 5 0 R /X2 6 0 R >>".into();
        pdf.objects = vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 80 50] /Filter /ASCIIHexDecode",
                format!("{hex}>").as_bytes(),
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 80 50]",
                b"0 1 0 0 k 40 20 30 20 re f",
            ),
        ];
        let bytes = pdf.bytes();
        let original = outcome(&open(&bytes));
        let mut doc = open(&bytes);
        doc.edit(ObjId::new(5, 0), |put| {
            let Put::Stream { dict, data } = put else {
                panic!("not a stream");
            };
            assert!(matches!(data, StreamData::Encoded(_)));
            dict.insert(
                Name::new("Matrix"),
                Object::Array([1, 0, 0, 1, 30, 20].into_iter().map(Object::Int).collect()),
            );
            Ok(())
        })
        .unwrap();
        doc.free(ObjId::new(6, 0)).unwrap();
        let before = outcome(&doc);
        // The edit is visible: the result differs from the source's.
        assert!(original.is_ok(), "{content}");
        assert_ne!(before, original, "{content}");
        if content.contains("X2") {
            let page = doc.page(1).unwrap().unwrap();
            let repairs = render(&doc, &page, &Options::new(72)).unwrap().repairs;
            assert!(
                repairs
                    .iter()
                    .any(|w| w.code == "pdf.gs_repair" && w.text.contains("/X2")),
                "{repairs:?}"
            );
        }
        for options in options() {
            let saved = doc.save(&options).unwrap();
            let reopened = open(saved.bytes.as_ref());
            assert!(
                reopened.get(ObjId::new(6, 0)).unwrap().is_none(),
                "{options:?}"
            );
            assert_eq!(outcome(&reopened), before, "{content}, {options:?}");
        }
    }
}
