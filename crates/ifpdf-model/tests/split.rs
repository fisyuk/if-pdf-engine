//
//
mod common;

use common::{MARK, build, stream};
use ifpdf_model::{
    Body, Bytes, Document, Edited, ErrorKind, Limits, ObjId, Object, SaveOptions, Transfer, Version,
};

/// Page 3 stands in the `/Kids` of the nodes 11 and 12 under the root 2 (`/Kids [11 0 R 12 0 R]
/// /Count 2`): the root keys `root`, the node keys `n11` and `n12`, the page keys `page`; 5 and 6
/// are forms, 7 a `/Square` annotation.
fn rp(root: &str, n11: &str, n12: &str, page: &str) -> Vec<u8> {
    rp_in("", root, n11, n12, page)
}

/// [`rp`] with the catalog keys `catalog`.
fn rp_in(catalog: &str, root: &str, n11: &str, n12: &str, page: &str) -> Vec<u8> {
    let node =
        |keys: &str| format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {keys} >>");
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100]";
    let list = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (
            2,
            format!("<< /Type /Pages /Kids [11 0 R 12 0 R] /Count 2 {root} >>"),
        ),
        (3, format!("<< /Type /Page {page} /Contents 4 0 R >>")),
        (4, stream("", MARK)),
        (5, stream(form, MARK)),
        (6, stream(form, MARK)),
        (
            7,
            "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] >>".to_owned(),
        ),
        (11, node(n11)),
        (12, node(n12)),
    ];
    build("1.7", &list, "", &[])
}

/// Node 13 with page 3 stands under the nodes 11 and 12; the root gives `/MediaBox [0 0 100
/// 60]`, node 12 `/MediaBox [0 0 60 100]`.
fn rn_media() -> Vec<u8> {
    rn("/MediaBox [0 0 60 100]")
}

/// [`rn_media`] with the node 12 keys `n12`.
fn rn(n12: &str) -> Vec<u8> {
    let list = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            "<< /Type /Pages /Kids [11 0 R 12 0 R] /Count 2 /MediaBox [0 0 100 60] >>".to_owned(),
        ),
        (
            3,
            "<< /Type /Page /Parent 13 0 R /Resources << >> /Contents 4 0 R >>".to_owned(),
        ),
        (4, stream("", MARK)),
        (
            11,
            "<< /Type /Pages /Parent 2 0 R /Kids [13 0 R] /Count 1 >>".to_owned(),
        ),
        (
            12,
            format!("<< /Type /Pages /Parent 2 0 R /Kids [13 0 R] /Count 1 {n12} >>"),
        ),
        (
            13,
            "<< /Type /Pages /Parent 11 0 R /Kids [3 0 R] /Count 1 >>".to_owned(),
        ),
    ];
    build("1.7", &list, "", &[])
}

const MEDIA_P12: (&str, &str, &str, &str) = (
    "",
    "/MediaBox [0 0 100 60]",
    "/MediaBox [0 0 60 100]",
    "/Parent 12 0 R /Resources << >>",
);

fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &Limits::default()).expect("the document opens")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("saved")
        .bytes
        .to_vec()
}

/// The dictionary of object `id`.
fn dict(doc: &Document, id: ObjId) -> ifpdf_model::Dict {
    match doc
        .get(id)
        .expect("reads")
        .as_deref()
        .map(|parsed| &parsed.body)
    {
        Some(Body::Object(Object::Dict(dict))) => dict.clone(),
        other => panic!("object {id:?} is not a dictionary: {other:?}"),
    }
}

/// Per page: its object number, its `/Parent`, whether that node's `/Kids` names it, its
/// `/Contents` and its own `/MediaBox`.
#[derive(Debug, PartialEq)]
struct Leaf {
    id: u32,
    parent: u32,
    named: bool,
    contents: Option<u32>,
    media: Option<String>,
}

fn leaves(doc: &Document) -> Vec<Leaf> {
    (1..=doc.page_count())
        .map(|number| {
            let page = doc.page(number).expect("a page").expect("the page reads");
            let id = page.id().expect("an indirect page");
            let own = dict(doc, id);
            let parent = own
                .get(b"Parent")
                .and_then(Object::as_ref_id)
                .expect("/Parent");
            let named = match dict(doc, parent).get(b"Kids") {
                Some(Object::Array(kids)) => kids.iter().any(|kid| kid.as_ref_id() == Some(id)),
                _ => false,
            };
            Leaf {
                id: id.num,
                parent: parent.num,
                named,
                contents: own
                    .get(b"Contents")
                    .and_then(Object::as_ref_id)
                    .map(|id| id.num),
                media: own.get(b"MediaBox").map(|media| format!("{media:?}")),
            }
        })
        .collect()
}

/// The width and height of each page.
fn sizes(doc: &Document) -> Vec<(f64, f64)> {
    (1..=doc.page_count())
        .map(|number| {
            let media = doc
                .page(number)
                .expect("a page")
                .expect("reads")
                .media_box();
            (media.right - media.left, media.top - media.bottom)
        })
        .collect()
}

/// Split, save and open the bytes anew.
fn split(mut doc: Document) -> Document {
    doc.split_repeated_pages().expect("the split");
    let reopened = open(saved(&doc));
    let notes: Vec<_> = reopened
        .warnings()
        .iter()
        .filter(|warning| warning.code == "pdf.gs_repair" || warning.code == "pdf.page_tree")
        .collect();
    assert!(notes.is_empty(), "{notes:?}");
    reopened
}

const WIDE: (f64, f64) = (100.0, 60.0);
const TALL: (f64, f64) = (60.0, 100.0);

#[test]
fn split_places_each_occurrence_with_its_run_value() {
    let (root, n11, n12, page) = MEDIA_P12;
    let wide = format!(
        "{:?}",
        Object::Array(vec![
            Object::Int(0),
            Object::Int(0),
            Object::Int(100),
            Object::Int(60)
        ])
    );
    // All pages: the copy under node 11 reads its own path; the object under node 12, its
    // `/Parent`, takes node 11's box as its own.
    let doc = split(open(rp(root, n11, n12, page)));
    let got = leaves(&doc);
    assert_eq!(got.len(), 2);
    let copy = got[0].id;
    assert_ne!(copy, 3);
    assert_eq!(
        got,
        [
            Leaf {
                id: copy,
                parent: 11,
                named: true,
                contents: Some(4),
                media: None
            },
            Leaf {
                id: 3,
                parent: 12,
                named: true,
                contents: Some(4),
                media: Some(wide)
            },
        ]
    );
    assert_eq!(sizes(&doc), [WIDE; 2]);

    // The run of page 2 alone: each occurrence reads its own path, no own box on either.
    let mut doc = open(rp(root, n11, n12, page));
    doc.set_run(&[2]);
    let doc = split(doc);
    let got = leaves(&doc);
    assert_eq!(
        got.iter()
            .map(|leaf| leaf.media.clone())
            .collect::<Vec<_>>(),
        [None, None]
    );
    assert_eq!(sizes(&doc), [WIDE, TALL]);

    // `/Parent` names the root, which no occurrence stands under: the first occurrence keeps the
    // object and its `/Parent` becomes node 11.
    let doc = split(open(rp(root, n11, n12, "/Parent 2 0 R /Resources << >>")));
    let got = leaves(&doc);
    assert_eq!(
        got.iter()
            .map(|leaf| (leaf.id == 3, leaf.parent, leaf.named))
            .collect::<Vec<_>>(),
        [(true, 11, true), (false, 12, true)]
    );
    assert_eq!(sizes(&doc), [WIDE; 2]);
}

#[test]
fn split_copies_a_repeated_node_once() {
    let doc = split(open(rn_media()));
    let got = leaves(&doc);
    assert_eq!(got[0].id, 3);
    assert_eq!(got[0].parent, 13);
    let node = ObjId::new(got[1].parent, 0);
    assert_ne!(node.num, 13);
    let copy = dict(&doc, node);
    assert_eq!(
        copy.get(b"Parent")
            .and_then(Object::as_ref_id)
            .map(|id| id.num),
        Some(12)
    );
    assert_eq!(copy.get(b"Count"), Some(&Object::Int(1)));
    let kids = match dict(&doc, ObjId::new(12, 0)).get(b"Kids") {
        Some(Object::Array(kids)) => kids
            .iter()
            .filter_map(Object::as_ref_id)
            .map(|id| id.num)
            .collect(),
        _ => Vec::new(),
    };
    assert_eq!(kids, [node.num]);
    assert_eq!(sizes(&doc), [WIDE; 2]);
}

#[test]
fn split_writes_the_run_value_past_an_own_null() {
    // rp_rotnull: the own `/Rotate null` passes to the path (§7.3.7); gs would read 0 past a kept
    // null, so both page objects get the value.
    let doc = split(open(rp(
        "/MediaBox [0 0 100 60]",
        "/Rotate 90",
        "/Rotate 180",
        "/Parent 11 0 R /Rotate null /Resources << >>",
    )));
    for number in [1, 2] {
        let page = doc.page(number).expect("a page").expect("reads");
        assert_eq!(
            page.dict().get(b"Rotate"),
            Some(&Object::Int(90)),
            "page {number}"
        );
    }
}

#[test]
fn split_refuses_annotations_and_leaves_equal_repeats() {
    let res = |form: u32| format!("/Resources << /XObject << /X0 {form} 0 R >> >>");
    let bytes = rp(
        "/MediaBox [0 0 100 100]",
        &res(5),
        &res(6),
        "/Parent 11 0 R /Annots [7 0 R]",
    );
    let mut doc = open(bytes.clone());
    let before = saved(&doc);
    let refusal = doc
        .split_repeated_pages()
        .expect_err("annotations of two pages");
    assert_eq!(refusal.kind, ErrorKind::Unsupported);
    assert!(
        refusal.message.contains("has /Annots"),
        "{}",
        refusal.message
    );
    assert_eq!(saved(&doc), before);

    // rp_rot_same: equal values on both paths, not split.
    let same = rp(
        "/MediaBox [0 0 100 60]",
        "/Rotate 90",
        "/Rotate 90",
        "/Parent 11 0 R /Resources << >>",
    );
    let mut doc = open(same.clone());
    assert_eq!(
        doc.split_repeated_pages().expect("no edit"),
        Edited::default()
    );
    assert_eq!(saved(&doc), saved(&open(same)));
}

#[test]
fn transfer_of_an_unsplit_occurrence_refuses() {
    let (root, n11, n12, page) = MEDIA_P12;
    let source = open(rp(root, n11, n12, page));
    let mut target =
        Document::new(Version { major: 1, minor: 7 }, &Limits::default()).expect("new");
    let refusal = Transfer::new(&source)
        .pages(&mut target, &[2], 1)
        .expect_err("the occurrence's own path is not the run's");
    assert_eq!(refusal.kind, ErrorKind::Unsupported);
    assert!(
        refusal.message.contains("split the repeated pages first"),
        "{}",
        refusal.message
    );
}

/// `remove_pages` removes an occurrence of a page object that stands twice with equal values
/// (`rp_rot_same`) from its own slot, keeps the object while an occurrence stays and points its
/// `/Parent` at a node that holds it; the first kind unsplit and an occurrence under a repeated
/// node keep the refusal.
#[test]
fn an_occurrence_of_an_equal_repeat_is_removed() {
    let same = |catalog: &str| {
        rp_in(
            catalog,
            "/MediaBox [0 0 100 60]",
            "/Rotate 90",
            "/Rotate 90",
            "/Parent 11 0 R /Resources << >>",
        )
    };
    let refers = |id: u32| Some(ObjId::new(id, 0));
    let kids = |doc: &Document| match dict(doc, ObjId::new(2, 0)).get(b"Kids") {
        Some(Object::Array(items)) => items.iter().map(Object::as_ref_id).collect::<Vec<_>>(),
        other => panic!("root /Kids: {other:?}"),
    };
    let count = |doc: &Document| dict(doc, ObjId::new(2, 0)).get(b"Count").cloned();
    let parent = |doc: &Document| dict(doc, ObjId::new(3, 0)).get(b"Parent").cloned();
    // Page 1 leaves node 11: the object stays under node 12, its `/Parent` follows.
    let mut doc = open(same("/OpenAction [3 0 R /Fit]"));
    let removed = doc.remove_pages(&[1]).expect("an equal repeat");
    let codes: Vec<_> = removed.warnings.iter().map(|w| w.code).collect();
    assert!(!codes.contains(&"edit.page_referenced"), "{codes:?}");
    let doc = open(saved(&doc));
    assert_eq!(doc.page_count(), 1);
    assert_eq!(doc.page(1).expect("a page").expect("reads").rotate(), 90);
    assert_eq!(parent(&doc), Some(Object::Ref(ObjId::new(12, 0))));
    assert_eq!(kids(&doc), [refers(12)]);
    assert_eq!(count(&doc), Some(Object::Int(1)));
    // Page 2 leaves node 12: `/Parent` 11 still holds an occurrence.
    let mut doc = open(same(""));
    doc.remove_pages(&[2]).expect("an equal repeat");
    let doc = open(saved(&doc));
    assert_eq!(parent(&doc), Some(Object::Ref(ObjId::new(11, 0))));
    assert_eq!(kids(&doc), [refers(11)]);
    assert_eq!(count(&doc), Some(Object::Int(1)));
    // `rp_rot_p11`: values differ on the paths, unsplit; `rn_same`: node 13 stands twice.
    let differing = rp(
        "/MediaBox [0 0 100 60]",
        "",
        "/Rotate 90",
        "/Parent 11 0 R /Resources << >>",
    );
    for (name, bytes) in [("rp_rot_p11", differing), ("rn_same", rn(""))] {
        let refusal = open(bytes).remove_pages(&[1]).expect_err(name);
        assert_eq!(refusal.kind, ErrorKind::Unsupported, "{name}");
        assert!(
            refusal
                .message
                .contains("stands in the tree more than once"),
            "{name}: {}",
            refusal.message
        );
    }
}

/// Each occurrence is made from the page as read before the edit: page 3 of the root turns 90, 180
/// and 270 on its paths, its `/Parent` is the second node, the run is pages 1 and 2. The occurrence
/// that keeps the object gets the 90 of the run, and a copy made from it later would carry that 90
/// in place of its own 270.
#[test]
fn a_copy_does_not_take_the_values_of_the_kept_page() {
    let node = |turn: u16| {
        format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /Rotate {turn} >>")
    };
    let list = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            "<< /Type /Pages /Kids [10 0 R 11 0 R 12 0 R] /Count 3 >>".to_owned(),
        ),
        (
            3,
            "<< /Type /Page /Parent 11 0 R /MediaBox [0 0 9 9] /Resources << >> >>".to_owned(),
        ),
        (10, node(90)),
        (11, node(180)),
        (12, node(270)),
    ];
    let mut doc = open(build("1.7", &list, "", &[]));
    doc.set_run(&[1, 2]);
    let turns = |doc: &Document| [1, 2, 3].map(|n| doc.page(n).unwrap().unwrap().rotate());
    let before = turns(&doc);
    assert_eq!(turns(&split(doc)), before);
    assert_eq!(before, [90, 90, 270]);
}
