//! A new document without an original: `Document::new`, an empty tree only for a document
//! without an original, a refusal to write without pages, the instance number.
mod common;

use common::{build, objects, pdf};
use ifpdf_model::{
    Bytes, Dict, Document, ErrorKind, Limits, Name, ObjId, Object, Put, SaveOptions, Version,
};

const V14: Version = Version { major: 1, minor: 4 };

fn dict(pairs: Vec<(&str, Object)>) -> Dict {
    Dict::from_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (Name::new(key), value))
            .collect(),
    )
    .unwrap()
}

fn name(value: &str) -> Object {
    Object::Name(Name::new(value))
}

/// The root of a new document's tree: the catalog's `/Pages`.
fn root(doc: &Document) -> ObjId {
    doc.catalog()
        .get(b"Pages")
        .and_then(Object::as_ref_id)
        .unwrap()
}

/// A page to the end of the root's `/Kids` in one transaction.
fn add_page(doc: &mut Document) -> ObjId {
    let root = root(doc);
    doc.batch(|batch| {
        let page = batch.add(Put::Object(Object::Dict(dict(vec![
            ("Type", name("Page")),
            ("Parent", Object::Ref(root)),
            ("Resources", Object::Dict(Dict::default())),
            (
                "MediaBox",
                Object::Array(vec![
                    Object::Int(0),
                    Object::Int(0),
                    Object::Int(200),
                    Object::Int(100),
                ]),
            ),
        ]))))?;
        batch.edit(root, |put| {
            let Put::Object(Object::Dict(node)) = put else {
                panic!("root is not a dictionary");
            };
            let mut kids = match node.get(b"Kids") {
                Some(Object::Array(kids)) => kids.clone(),
                _ => Vec::new(),
            };
            kids.push(Object::Ref(page));
            let count = kids.len() as i64;
            node.insert(Name::new("Kids"), Object::Array(kids));
            node.insert(Name::new("Count"), Object::Int(count));
            Ok(())
        })?;
        Ok(page)
    })
    .unwrap()
}

#[test]
fn new_document_is_empty_and_clean() {
    let doc = Document::new(V14, &Limits::default()).unwrap();
    assert_eq!(doc.page_count(), 0);
    assert!(doc.warnings().is_empty(), "{:?}", doc.warnings());
    assert_eq!(doc.header(), V14);
    assert_eq!(doc.version(), V14);
    assert_eq!(doc.catalog().get(b"Type"), Some(&name("Catalog")));
    let tree = doc.get(root(&doc)).unwrap().unwrap();
    let ifpdf_model::Body::Object(Object::Dict(node)) = &tree.body else {
        panic!("root is not a dictionary");
    };
    assert_eq!(node.get(b"Type"), Some(&name("Pages")));
    assert_eq!(node.get(b"Count"), Some(&Object::Int(0)));
    assert!(doc.store().file().is_none());
}

#[test]
fn catalog_and_trailer_edits_before_first_page() {
    let mut doc = Document::new(V14, &Limits::default()).unwrap();
    let catalog = doc.store().root().unwrap();
    doc.edit(catalog, |put| {
        let Put::Object(Object::Dict(catalog)) = put else {
            panic!("the catalog is not a dictionary");
        };
        catalog.insert(Name::new("PageLayout"), name("SinglePage"));
        Ok(())
    })
    .unwrap();
    assert_eq!(doc.catalog().get(b"PageLayout"), Some(&name("SinglePage")));
    let info = doc
        .add(Put::Object(Object::Dict(dict(vec![(
            "Title",
            Object::Str(b"t".to_vec()),
        )]))))
        .unwrap();
    doc.set_trailer(Name::new("Info"), Some(Object::Ref(info)))
        .unwrap();
    assert_eq!(
        doc.info().unwrap().get(b"Title"),
        Some(&Object::Str(b"t".to_vec()))
    );
    assert_eq!(doc.page_count(), 0);
    assert!(doc.warnings().is_empty());
}

#[test]
fn save_without_pages_refused() {
    let doc = Document::new(V14, &Limits::default()).unwrap();
    let error = doc.save(&SaveOptions::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
}

#[test]
fn first_page_then_save_and_open() {
    let mut doc = Document::new(V14, &Limits::default()).unwrap();
    add_page(&mut doc);
    assert_eq!(doc.page_count(), 1);
    add_page(&mut doc);
    assert_eq!(doc.page_count(), 2);
    let saved = doc.save(&SaveOptions::default()).unwrap();
    let back = Document::open(Bytes::from(saved.bytes.to_vec()), &Limits::default()).unwrap();
    assert!(back.warnings().is_empty(), "{:?}", back.warnings());
    assert_eq!(back.page_count(), 2);
    assert_eq!(back.catalog().get(b"Type"), Some(&name("Catalog")));
    assert!(
        back.catalog()
            .get(b"Pages")
            .and_then(Object::as_ref_id)
            .is_some()
    );
    assert_eq!(back.header(), V14);
}

/// An empty tree that loses nothing opens with 0 pages; one that lost its only item still
/// refuses.
#[test]
fn an_empty_tree_opens_when_nothing_is_lost() {
    let bytes = pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [] /Count 0 >>"),
    ]);
    let doc = Document::open(Bytes::from(bytes), &Limits::default()).unwrap();
    assert_eq!(doc.page_count(), 0);
    let codes: Vec<&str> = doc.warnings().iter().map(|warning| warning.code).collect();
    assert_eq!(codes, ["pdf.page_tree"]);
    let bytes = pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [null] /Count 0 >>"),
    ]);
    let error = Document::open(Bytes::from(bytes), &Limits::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
}

#[test]
fn removing_all_pages_of_opened_refused() {
    let bytes = build(
        "1.7",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 10 10] >>",
            ),
            (3, "<< /Type /Page /Parent 2 0 R >>"),
        ]),
        "",
        &[],
    );
    let mut doc = Document::open(Bytes::from(bytes), &Limits::default()).unwrap();
    let before = doc.save(&SaveOptions::default()).unwrap().bytes;
    let result = doc.edit(ObjId::new(2, 0), |put| {
        let Put::Object(Object::Dict(node)) = put else {
            panic!("root is not a dictionary");
        };
        node.insert(Name::new("Kids"), Object::Array(Vec::new()));
        node.insert(Name::new("Count"), Object::Int(0));
        Ok(())
    });
    assert_eq!(result.unwrap_err().kind, ErrorKind::Malformed);
    assert_eq!(doc.page_count(), 1);
    assert_eq!(doc.save(&SaveOptions::default()).unwrap().bytes, before);
}

#[test]
fn instances_differ() {
    let first = Document::new(V14, &Limits::default()).unwrap();
    let second = Document::new(V14, &Limits::default()).unwrap();
    let mut third = Document::new(V14, &Limits::default()).unwrap();
    add_page(&mut third);
    let saved = third.save(&SaveOptions::default()).unwrap();
    let opened = Document::open(Bytes::from(saved.bytes.to_vec()), &Limits::default()).unwrap();
    let numbers = [
        first.instance(),
        second.instance(),
        third.instance(),
        opened.instance(),
    ];
    for (i, a) in numbers.iter().enumerate() {
        for b in &numbers[i + 1..] {
            assert_ne!(a, b);
        }
    }
    // An edit does not change the number.
    let before = third.instance();
    add_page(&mut third);
    assert_eq!(third.instance(), before);
}

#[test]
fn same_calls_same_bytes() {
    let make = || {
        let mut doc = Document::new(V14, &Limits::default()).unwrap();
        add_page(&mut doc);
        doc.save(&SaveOptions::default()).unwrap().bytes
    };
    assert_eq!(make(), make());
}
