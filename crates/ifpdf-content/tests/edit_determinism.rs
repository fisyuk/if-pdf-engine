//! Determinism and idempotence of the edit of parts 3a–4: each kind of edit twice on a fresh
//! document: the same `Classic` bytes; `save(open(save(x))) == save(x)`. The overlay case (`place`)
//! is in the product, `pdfe-overlay/tests/determinism.rs`.
mod common;

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use common::{build, stream};
use ifpdf_content::edit::{Rewrite, Scope, isolate};
use ifpdf_content::{Pos, Span, StreamRef};
use ifpdf_model::{
    Bytes, Category, Dict, Document, EditOptions, Layout, Limits, Name, ObjId, Object, SaveOptions,
};

fn source() -> Vec<u8> {
    let mut all = BTreeMap::new();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    all.insert(
        2,
        b"<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 /MediaBox [0 0 100 100] >>".to_vec(),
    );
    all.insert(
        10,
        b"<< /Type /Page /Parent 2 0 R /Contents 100 0 R /Annots [20 0 R] \
          /Resources << /Font << /F1 30 0 R >> >> >>"
            .to_vec(),
    );
    all.insert(
        11,
        b"<< /Type /Page /Parent 2 0 R /Contents [100 0 R 101 0 R] >>".to_vec(),
    );
    all.insert(100, stream(b"", b"2 0 0 2 0 0 cm 1 0 0 rg 0 0 5 5 re f"));
    all.insert(101, stream(b"", b"q 0 g"));
    all.insert(
        20,
        b"<< /Type /Annot /Subtype /Square /Rect [0 0 5 5] /P 10 0 R >>".to_vec(),
    );
    all.insert(
        30,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    );
    build(&all, b"")
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn classic() -> SaveOptions {
    SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    }
}

fn saved(edit: &dyn Fn(&mut Document)) -> Vec<u8> {
    let mut doc = open(&source());
    edit(&mut doc);
    doc.save(&classic()).unwrap().bytes.to_vec()
}

/// The edit of a case.
type Edit = dyn Fn(&mut Document);

#[test]
fn edits_are_deterministic_and_idempotent_on_save() {
    let at = |part: u32, id: u32, offset: u64| Pos {
        stream: StreamRef::Contents {
            part,
            id: ObjId::new(id, 0),
        },
        offset,
    };
    let cases: Vec<(&str, Box<Edit>)> = vec![
        (
            "add_resource",
            Box::new(|doc: &mut Document| {
                doc.add_resource(
                    2,
                    Category::Font,
                    Object::Ref(ObjId::new(30, 0)),
                    Some(Name::new("F9")),
                    &BTreeSet::new(),
                )
                .unwrap();
            }),
        ),
        (
            "add_annotation",
            Box::new(|doc: &mut Document| {
                let mut dict = Dict::default();
                dict.insert(Name::new("Subtype"), Object::Name(Name::new("Text")));
                dict.insert(
                    Name::new("Rect"),
                    Object::Array([1, 1, 2, 2].map(Object::Int).to_vec()),
                );
                doc.add_annotation(2, dict).unwrap();
            }),
        ),
        (
            "remove_annotation",
            Box::new(|doc: &mut Document| {
                doc.remove_annotation(1, ObjId::new(20, 0)).unwrap();
            }),
        ),
        (
            "isolate",
            Box::new(|doc: &mut Document| {
                isolate(doc, &[1, 2], &EditOptions::default()).unwrap();
            }),
        ),
        (
            "rewrite",
            Box::new(move |doc: &mut Document| {
                let mut rewrite = Rewrite::new();
                rewrite.replace(
                    Scope::Page(1),
                    Span {
                        from: at(0, 100, 15),
                        to: at(0, 100, 23),
                    },
                    b"0 0 0 1 k".to_vec(),
                );
                rewrite.insert(Scope::Object, at(1, 101, 5), b" 1 w".to_vec());
                rewrite.apply(doc, &EditOptions::default()).unwrap();
            }),
        ),
    ];
    for (label, edit) in cases {
        let first = saved(edit.as_ref());
        let second = saved(edit.as_ref());
        assert_eq!(first, second, "{label}: two edits give different bytes");
        let again = open(&first).save(&classic()).unwrap().bytes.to_vec();
        assert_eq!(again, first, "{label}: save(open(save(x))) != save(x)");
    }
}
