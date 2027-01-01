//! Page transfer: dictionary, tree, annotations, the R4 set, references, destinations,
//! structure, determinism.
use ifpdf_cos::testing::{Builder, Row, flat, stream_object, zlib};
use ifpdf_model::{
    Body, Bytes, Dict, Document, ErrorKind, Layout, Limits, Name, ObjId, Object, Put, Real,
    SaveOptions, Transfer, Version,
};

const V17: Version = Version { major: 1, minor: 7 };

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn doc(objects: &[(u32, &str)]) -> Document {
    let list: Vec<(u32, u16, &[u8])> = objects.iter().map(|(n, b)| (*n, 0, b.as_bytes())).collect();
    open(&flat("1.7", &list))
}

fn empty() -> Document {
    Document::new(V17, &Limits::default()).unwrap()
}

fn get(doc: &Document, id: ObjId) -> Object {
    match &doc.get(id).unwrap().unwrap().body {
        Body::Object(object) => object.clone(),
        Body::Stream(stream) => Object::Dict(stream.dict.clone()),
    }
}

fn dict(doc: &Document, id: ObjId) -> Dict {
    match get(doc, id) {
        Object::Dict(dict) => dict,
        other => panic!("not a dictionary: {other:?}"),
    }
}

fn keys(dict: &Dict) -> Vec<String> {
    dict.iter()
        .map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
        .collect()
}

fn reference(dict: &Dict, key: &str) -> ObjId {
    dict.get(key.as_bytes())
        .and_then(Object::as_ref_id)
        .unwrap_or_else(|| panic!("no reference /{key}: {dict:?}"))
}

fn page_id(doc: &Document, number: usize) -> ObjId {
    doc.page(number).unwrap().unwrap().id().unwrap()
}

fn annots(doc: &Document, page: ObjId) -> Vec<Object> {
    match dict(doc, page).get(b"Annots") {
        Some(Object::Array(items)) => items.clone(),
        other => panic!("no /Annots: {other:?}"),
    }
}

fn codes(warnings: &[ifpdf_model::Warning]) -> Vec<&'static str> {
    warnings.iter().map(|w| w.code).collect()
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default()).unwrap().bytes.to_vec()
}

/// A2 'dictionary': inherited attributes, a shared object of direct `/Resources`, removed keys.
#[test]
fn page_dict_and_inherited_attributes() {
    let source = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /Resources << /Font << /F1 6 0 R >> >> \
             /MediaBox [0 0 100 200] /CropBox [0 0 90 190] /Rotate 450 >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 7 0 R /StructParents 4 /B [8 0 R] /DPart 9 0 R >>",
        ),
        (4, "<< /Type /Page /Parent 2 0 R /Contents 7 0 R >>"),
        (6, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        (7, "<< /Length 0 >>\nstream\n\nendstream"),
        (8, "<< /P 3 0 R >>"),
        (9, "<< /Type /DPart >>"),
    ]);
    let mut target = empty();
    let mut transfer = Transfer::new(&source);
    let moved = transfer.pages(&mut target, &[1, 2], 1).unwrap();
    assert_eq!(moved.value.len(), 2);
    assert_eq!(moved.report.pages, 2);
    assert_eq!(moved.report.beads, 1);
    assert_eq!(moved.report.document_refs, 1);
    let warned = codes(&moved.warnings);
    assert!(warned.contains(&"transfer.beads") && warned.contains(&"transfer.document_ref"));
    let first = dict(&target, moved.value[0]);
    assert_eq!(
        keys(&first),
        [
            "Type",
            "Parent",
            "Contents",
            "Resources",
            "MediaBox",
            "CropBox",
            "Rotate"
        ]
    );
    assert_eq!(first.get(b"Rotate"), Some(&Object::Int(90)));
    let resources = reference(&first, "Resources");
    let second = dict(&target, moved.value[1]);
    assert_eq!(
        reference(&second, "Resources"),
        resources,
        "one object per holder"
    );
    assert_eq!(
        reference(&first, "Contents"),
        reference(&second, "Contents")
    );
    assert_eq!(target.page_count(), 2);
    assert_eq!(page_id(&target, 1), moved.value[0]);
    // A second call — its own object of direct `/Resources`.
    let again = transfer.pages(&mut target, &[2], 3).unwrap();
    assert_ne!(
        reference(&dict(&target, again.value[0]), "Resources"),
        resources
    );
}

/// A2 'dictionary': a target node chain with `/CropBox` and `/Rotate` does not apply; without
/// resources — `<< >>`.
/// A page whose own `/Rotate`, `/MediaBox`, `/Resources` are null, under a node whose `/CropBox`
/// refers to a free entry, moves into a flat target with the values it reads in the source; its
/// copy holds no null and no reference to a missing object for these keys.
#[test]
fn page_past_passed_entries() {
    let source = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [5 0 R] /Count 1 /MediaBox [0 0 200 100] /Rotate 90 \
             /CropBox [10 10 190 90] /Resources 6 0 R >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 5 0 R /Rotate null /MediaBox null /Resources null \
             /Contents 7 0 R >>",
        ),
        (
            5,
            "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /CropBox 9 0 R >>",
        ),
        (6, "<< /ProcSet [/PDF] >>"),
        (7, "<< /Length 0 >>\nstream\n\nendstream"),
        (10, "<< >>"),
    ]);
    let page = source.page(1).unwrap().unwrap();
    let mut target = empty();
    let moved = Transfer::new(&source).pages(&mut target, &[1], 1).unwrap();
    let copy = target.page(1).unwrap().unwrap();
    assert_eq!(copy.rotate(), page.rotate());
    assert_eq!(copy.crop_box(), page.crop_box());
    assert_eq!(copy.media_box(), page.media_box());
    assert_eq!(copy.resources().dict(), page.resources().dict());
    let dict = dict(&target, moved.value[0]);
    for key in ["Rotate", "MediaBox", "CropBox", "Resources"] {
        let value = dict.get(key.as_bytes());
        assert!(
            value.is_some_and(|value| *value != Object::Null),
            "/{key}: {value:?}"
        );
        if let Some(Object::Ref(id)) = value {
            assert!(
                target.get(*id).unwrap().is_some(),
                "/{key} refers to a missing object"
            );
        }
    }
}

#[test]
fn target_chain_does_not_leak() {
    let source = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 30 40] >>"),
    ]);
    let mut target = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /Rotate 90 /CropBox [0 0 5 5] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Resources << >> >>",
        ),
    ]);
    let moved = Transfer::new(&source).pages(&mut target, &[1], 2).unwrap();
    let page = dict(&target, moved.value[0]);
    assert_eq!(page.get(b"Rotate"), Some(&Object::Int(0)));
    assert_eq!(
        page.get(b"CropBox"),
        Some(&Object::Array(vec![
            Object::Int(0),
            Object::Int(0),
            Object::Int(30),
            Object::Int(40)
        ]))
    );
    assert_eq!(page.get(b"Resources"), Some(&Object::Dict(Dict::default())));
    let read = target.page(2).unwrap().unwrap();
    assert_eq!(read.rotate(), 0);
    assert_eq!(
        dict(&target, ObjId::new(2, 0)).get(b"Count"),
        Some(&Object::Int(2))
    );
}

/// A2 'tree': the insertion place, a direct page dictionary and a page repeat in `/Kids`.
#[test]
fn tree_places_and_odd_sources() {
    let source = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 3 0 R << /Type /Page /Parent 2 0 R /MediaBox [0 0 7 7] >>] \
             /Count 3 /MediaBox [0 0 50 50] >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    for at in 1..=3 {
        let mut target = doc(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
            (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
            (4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
        ]);
        let moved = Transfer::new(&source)
            .pages(&mut target, &[1, 2, 3], at)
            .unwrap();
        assert_eq!(target.page_count(), 5);
        for (offset, id) in moved.value.iter().enumerate() {
            assert_eq!(page_id(&target, at + offset), *id);
        }
        assert_ne!(
            moved.value[0], moved.value[1],
            "a repeated page — two pages"
        );
        let direct = target.page(at + 2).unwrap().unwrap();
        assert_eq!(direct.media_box().right, 7.0);
    }
    let mut target = empty();
    let moved = Transfer::new(&source).pages(&mut target, &[3], 1).unwrap();
    assert_eq!(target.page_count(), 1);
    assert_eq!(page_id(&target, 1), moved.value[0]);
    assert!(matches!(
        Transfer::new(&source)
            .pages(&mut target, &[1], 3)
            .unwrap_err()
            .kind,
        ErrorKind::Argument
    ));
    assert!(matches!(
        Transfer::new(&source)
            .pages(&mut target, &[4], 1)
            .unwrap_err()
            .kind,
        ErrorKind::Argument
    ));
}

/// The annotation source: page 3 — `Text` with `Popup`, a direct `Square`, `/IRT`, `TrapNet` last;
/// page 4 — the same `Text` 10 (§12.5.2 violated).
fn annotated() -> Document {
    doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 100 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 20 0 R /Annots [10 0 R 11 0 R \
             << /Subtype /Square /Rect [0 0 5 5] /P 3 0 R >> 13 0 R 12 0 R] >>",
        ),
        (4, "<< /Type /Page /Parent 2 0 R /Annots [10 0 R] >>"),
        (
            10,
            "<< /Type /Annot /Subtype /Text /Rect [1 1 2 2] /P 4 0 R /Popup 11 0 R /StructParent 3 >>",
        ),
        (
            11,
            "<< /Type /Annot /Subtype /Popup /Rect [3 3 9 9] /Parent 10 0 R >>",
        ),
        (
            12,
            "<< /Type /Annot /Subtype /TrapNet /Rect [0 0 100 100] /LastModified (D:2026) >>",
        ),
        (
            13,
            "<< /Type /Annot /Subtype /Text /Rect [4 4 5 5] /IRT 10 0 R >>",
        ),
        (20, "<< /Length 0 >>\nstream\n\nendstream"),
    ])
}

/// A2 'annotations' and 'repeat'.
#[test]
fn annotations_stay_annotations() {
    let source = annotated();
    let mut target = empty();
    let mut transfer = Transfer::new(&source);
    let first = transfer.pages(&mut target, &[1], 1).unwrap();
    let second = transfer.pages(&mut target, &[1], 2).unwrap();
    // R13: a page and four indirect annotations.
    assert_eq!(second.report.copied, 1 + 4);
    assert_eq!(second.report.carried.get(&Name::new("Text")), Some(&2));
    for (moved, page) in [(&first, first.value[0]), (&second, second.value[0])] {
        assert_eq!(moved.report.carried.values().sum::<usize>(), 5);
        let items = annots(&target, page);
        assert_eq!(items.len(), 5);
        let text = dict(&target, items[0].as_ref_id().unwrap());
        assert_eq!(reference(&text, "P"), page, "/P is the new page");
        assert!(text.get(b"StructParent").is_none());
        let popup = reference(&text, "Popup");
        assert_eq!(popup, items[1].as_ref_id().unwrap());
        assert_eq!(
            reference(&dict(&target, popup), "Parent"),
            items[0].as_ref_id().unwrap()
        );
        let Object::Dict(square) = &items[2] else {
            panic!("a direct dictionary stays direct");
        };
        assert_eq!(reference(square, "P"), page);
        let irt = dict(&target, items[3].as_ref_id().unwrap());
        assert_eq!(reference(&irt, "IRT"), items[0].as_ref_id().unwrap());
        let last = dict(&target, items[4].as_ref_id().unwrap());
        assert_eq!(
            last.get(b"Subtype").and_then(Object::as_name),
            Some(&b"TrapNet"[..])
        );
    }
    let a = annots(&target, first.value[0]);
    let b = annots(&target, second.value[0]);
    assert!(
        a.iter().zip(&b).all(|(x, y)| x != y),
        "the copies have their own annotation dictionaries"
    );
    assert_eq!(
        reference(&dict(&target, first.value[0]), "Contents"),
        reference(&dict(&target, second.value[0]), "Contents")
    );
    // An annotation on two pages — two copies.
    let mut other = empty();
    let both = Transfer::new(&source)
        .pages(&mut other, &[1, 2], 1)
        .unwrap();
    let on_one = annots(&other, both.value[0])[0].clone();
    let on_two = annots(&other, both.value[1])[0].clone();
    assert_ne!(on_one, on_two);
    assert_eq!(
        reference(&dict(&other, on_two.as_ref_id().unwrap()), "P"),
        both.value[1]
    );
}

/// A2: a dangling reference in `/Annots` — `Malformed`, the target byte-for-byte as before.
#[test]
fn dangling_annotation_refuses() {
    let source = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 10 10] >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R /Annots [40 0 R] >>"),
    ]);
    let mut target = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>"),
    ]);
    let before = saved(&target);
    let error = Transfer::new(&source)
        .pages(&mut target, &[1], 1)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert_eq!(saved(&target), before);
}

/// The R4 set source: field 30 with widgets 31 (p. 1) and 32 (p. 3); on p. 1 — button 33 with
/// `Hide` on 32, `Link` 34 with `GoTo3DView /TA` on 3D 35 (p. 3), `Link` 36 with `Movie
/// /Annotation` on 37 (p. 3), `Screen` 38 with `Rendition /AN` on itself, button 39 with `Hide /T
/// [31 32]`.
fn members_source() -> Document {
    doc(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [30 0 R 33 0 R 39 0 R] >> >>",
        ),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /MediaBox [0 0 100 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Annots [31 0 R 33 0 R 34 0 R 36 0 R 38 0 R 39 0 R] >>",
        ),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
        (
            5,
            "<< /Type /Page /Parent 2 0 R /Annots [32 0 R 35 0 R 37 0 R] >>",
        ),
        (30, "<< /FT /Tx /T (f) /Kids [31 0 R 32 0 R] >>"),
        (
            31,
            "<< /Type /Annot /Subtype /Widget /Rect [0 0 9 9] /Parent 30 0 R /AP << /N 40 0 R >> >>",
        ),
        (
            32,
            "<< /Type /Annot /Subtype /Widget /Rect [0 0 9 9] /Parent 30 0 R /AP << /N 41 0 R >> >>",
        ),
        (
            33,
            "<< /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (b) /Rect [0 0 9 9] \
             /A << /S /Hide /T 32 0 R >> >>",
        ),
        (
            34,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A << /S /GoTo3DView /TA 35 0 R /V 0 >> >>",
        ),
        (
            35,
            "<< /Type /Annot /Subtype /3D /Rect [0 0 9 9] /AP << /N 42 0 R >> >>",
        ),
        (
            36,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A << /S /Movie /Annotation 37 0 R >> >>",
        ),
        (
            37,
            "<< /Type /Annot /Subtype /Movie /Rect [0 0 9 9] /AP << /N 43 0 R >> >>",
        ),
        (
            38,
            "<< /Type /Annot /Subtype /Screen /Rect [0 0 9 9] /A << /S /Rendition /OP 0 /AN 38 0 R >> >>",
        ),
        (
            39,
            "<< /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (c) /Rect [0 0 9 9] \
             /A << /S /Hide /T [31 0 R 32 0 R] >> >>",
        ),
        (
            40,
            "<< /Subtype /Form /BBox [0 0 9 9] /Length 0 >>\nstream\n\nendstream",
        ),
        (
            41,
            "<< /Subtype /Form /BBox [0 0 9 9] /Length 0 >>\nstream\n\nendstream",
        ),
        (
            42,
            "<< /Subtype /Form /BBox [0 0 9 9] /Length 0 >>\nstream\n\nendstream",
        ),
        (
            43,
            "<< /Subtype /Form /BBox [0 0 9 9] /Length 0 >>\nstream\n\nendstream",
        ),
    ])
}

fn action(target: &Document, annot: &Object) -> Option<Object> {
    dict(target, annot.as_ref_id().unwrap()).get(b"A").cloned()
}

/// Fields in a page transfer by the engine (as in gs `strict-fields-merge`): widgets are not
/// transferred, the target has no `/AcroForm`; other annotations — in source order; widgets not
/// transferred — as many as there are on the page. New objects — the page and three non-widgets
/// (`Link` 34, `Link` 36, `Screen` 38); the `Link` actions on annotations without a copy (`3D` 35,
/// `Movie` 37 — on page 3) are removed (R4).
#[test]
fn widgets_and_acroform_are_not_carried() {
    let source = members_source();
    let page = dict(&source, page_id(&source, 1));
    let is_widget =
        |id: &ObjId| dict(&source, *id).get(b"Subtype") == Some(&Object::Name(Name::new("Widget")));
    let all: Vec<ObjId> = match page.get(b"Annots") {
        Some(Object::Array(items)) => items.iter().filter_map(Object::as_ref_id).collect(),
        other => panic!("{other:?}"),
    };
    let (widgets, others): (Vec<ObjId>, Vec<ObjId>) = all.iter().partition(|id| is_widget(id));
    assert!(!widgets.is_empty() && !others.is_empty());
    let mut target = empty();
    let moved = Transfer::new(&source).pages(&mut target, &[1], 1).unwrap();
    assert_eq!(moved.report.widgets_dropped, widgets.len());
    assert!(codes(&moved.warnings).contains(&"transfer.widget_dropped"));
    assert!(target.catalog().get(b"AcroForm").is_none());
    let items = annots(&target, moved.value[0]);
    assert_eq!(items.len(), others.len());
    for (copy, original) in items.iter().zip(&others) {
        let copy = dict(&target, copy.as_ref_id().unwrap());
        assert_eq!(
            copy.get(b"Subtype"),
            dict(&source, *original).get(b"Subtype")
        );
    }
    assert_eq!(moved.report.carried.get(&Name::new("Widget")), None);
    assert_eq!(moved.report.copied, 1 + others.len());
    assert_eq!(moved.report.annot_refs, 2, "3D 35 and Movie 37");
}

/// The destination source: `Link` 10 (p. 1) with a direct `/Dest` to p. 2, `Link` 11 with an
/// indirect `/A` 12 to p. 2; `Link` 13 with `/A` to p. 3 and a `/Next` chain; page 1 with `/AA`;
/// `Link` 14 with named ones; `Link` 15 with `/SD` and `Thread`.
fn dests_source() -> Document {
    doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /MediaBox [0 0 100 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Annots [10 0 R 11 0 R 13 0 R 14 0 R 15 0 R 16 0 R] \
             /AA << /O << /S /GoTo /D [5 0 R /Fit] >> /C << /S /GoTo /D [4 0 R /Fit] >> >> >>",
        ),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
        (5, "<< /Type /Page /Parent 2 0 R >>"),
        (
            10,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /Dest [4 0 R /Fit] >>",
        ),
        (
            11,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A 12 0 R >>",
        ),
        (12, "<< /S /GoTo /D [4 0 R /XYZ 0 0 0] >>"),
        (
            13,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A << /S /URI /URI (u) \
             /Next [<< /S /GoTo /D [5 0 R /Fit] >> 17 0 R << /S /GoTo /D [4 0 R /Fit] >>] >> >>",
        ),
        (
            14,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /Dest /Chapter /A << /S /GoTo /D (Sec) >> >>",
        ),
        (
            15,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A << /S /GoTo /D [4 0 R /Fit] /SD [18 0 R] \
             /Next << /S /Thread /D 19 0 R >> >> >>",
        ),
        (
            16,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A 21 0 R >>",
        ),
        (17, "<< /S /URI /URI (v) >>"),
        (18, "<< /Type /StructElem >>"),
        (19, "<< /Type /Thread >>"),
        (21, "<< /S /GoTo /D [5 0 R /Fit] /Next 17 0 R >>"),
    ])
}

/// A2 'destinations' (decisions 5, 6, 7; R5).
#[test]
fn destinations_follow_copies() {
    let source = dests_source();
    let mut target = empty();
    let moved = Transfer::new(&source)
        .pages(&mut target, &[1, 2, 1, 2], 1)
        .unwrap();
    let [p1, p2, q1, q2] = moved.value[..] else {
        panic!("four pages");
    };
    let dest = |page: ObjId, index: usize| -> Object {
        let items = annots(&target, page);
        dict(&target, items[index].as_ref_id().unwrap())
            .get(b"Dest")
            .cloned()
            .unwrap()
    };
    let first_item = |object: Object| match object {
        Object::Array(items) => items[0].clone(),
        other => panic!("{other:?}"),
    };
    // The rule k: the direct `/Dest` of the second copy — to the second copy of p. 2.
    assert_eq!(first_item(dest(p1, 0)), Object::Ref(p2));
    assert_eq!(first_item(dest(q1, 0)), Object::Ref(q2));
    // An indirect `/A` is shared, to the first copy.
    let a1 = reference(
        &dict(&target, annots(&target, p1)[1].as_ref_id().unwrap()),
        "A",
    );
    let a2 = reference(
        &dict(&target, annots(&target, q1)[1].as_ref_id().unwrap()),
        "A",
    );
    assert_eq!(a1, a2);
    assert_eq!(
        first_item(dict(&target, a1).get(b"D").cloned().unwrap()),
        Object::Ref(p2)
    );
    // `GoTo` to the untransferred p. 3: the `/Next` items are removed, `/AA /O` is removed, the
    // indirect action 21 is not copied, `/A` is removed.
    let link = dict(&target, annots(&target, p1)[2].as_ref_id().unwrap());
    let Some(Object::Dict(uri)) = link.get(b"A") else {
        panic!("URI in place");
    };
    let Some(Object::Array(next)) = uri.get(b"Next") else {
        panic!("/Next");
    };
    assert_eq!(next.len(), 2);
    let aa = match dict(&target, p1).get(b"AA") {
        Some(Object::Dict(aa)) => aa.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(keys(&aa), ["C"]);
    let link16 = dict(&target, annots(&target, p1)[5].as_ref_id().unwrap());
    assert!(link16.get(b"A").is_none());
    // Named ones — as is.
    let named = dict(&target, annots(&target, p1)[3].as_ref_id().unwrap());
    assert_eq!(
        named.get(b"Dest"),
        Some(&Object::Name(Name::new("Chapter")))
    );
    assert!(moved.report.named_dests >= 2);
    assert!(codes(&moved.warnings).contains(&"transfer.named_dest"));
    // `/SD` is removed, `/D` in place; `Thread` with a reference is removed.
    let sd = dict(&target, annots(&target, p1)[4].as_ref_id().unwrap());
    let Some(Object::Dict(goto)) = sd.get(b"A") else {
        panic!("GoTo");
    };
    assert!(goto.get(b"SD").is_none() && goto.get(b"D").is_some());
    assert!(goto.get(b"Next").is_none());
    assert!(moved.report.document_refs >= 2 * 2);
    // Removed `GoTo` (to p. 3): per copy of p. 1 — two in `/Next`, `/AA /O`, action 21.
    assert_eq!(moved.report.page_refs, 2 * 2 + 1);
    // References between calls: to a former one — the first copy, to the next — removed.
    let mut target = empty();
    let mut transfer = Transfer::new(&source);
    let two = transfer.pages(&mut target, &[2], 1).unwrap();
    let one = transfer.pages(&mut target, &[1], 2).unwrap();
    assert_eq!(
        first_item(dest_of(&target, one.value[0])),
        Object::Ref(two.value[0])
    );
    let mut target = empty();
    let mut transfer = Transfer::new(&source);
    let one = transfer.pages(&mut target, &[1], 1).unwrap();
    assert_eq!(dest_of(&target, one.value[0]), Object::Null);
    assert!(codes(&one.warnings).contains(&"transfer.page_ref"));
    // A direct removed `GoTo` in `/A` is removed with its `/Next` (R5) and is not walked (R12):
    // neither `URI` 9 nor the removable `GoTo` 10 of the chain are in the target or in the count.
    let source = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 100 100] >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R /Annots [7 0 R] >>"),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
        (
            7,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] \
             /A << /S /GoTo /D [4 0 R /Fit] /Next [9 0 R 10 0 R] >> >>",
        ),
        (9, "<< /S /URI /URI (u) >>"),
        (10, "<< /S /GoTo /D [4 0 R /Fit] >>"),
    ]);
    let mut target = empty();
    let moved = Transfer::new(&source).pages(&mut target, &[1], 1).unwrap();
    assert!(
        dict(
            &target,
            annots(&target, moved.value[0])[0].as_ref_id().unwrap()
        )
        .get(b"A")
        .is_none()
    );
    assert_eq!(moved.report.copied, 2, "page and Link, without 9");
    assert_eq!(moved.report.page_refs, 1, "one removed action");
}

fn dest_of(target: &Document, page: ObjId) -> Object {
    let items = annots(target, page);
    dict(target, items[0].as_ref_id().unwrap())
        .get(b"Dest")
        .cloned()
        .unwrap_or(Object::Null)
}

/// A2 'structure' and 'determinism'.
#[test]
fn structure_and_determinism() {
    // Six field widgets: the engine does not transfer them and does not write the target's
    // `/AcroForm`; the `/Fields` order of merged fields (A8) — `pdfe-assembly`,
    // `fields_merge_is_deterministic`.
    let widgets: Vec<String> = (20..26)
        .map(|n| format!("<< /Type /Annot /Subtype /Widget /Rect [0 0 1 1] /FT /Tx /T (f{n}) >>"))
        .collect();
    let mut objects: Vec<(u32, &str)> = vec![
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 9 0 R /AcroForm << /Fields [20 0 R 21 0 R 22 0 R 23 0 R 24 0 R 25 0 R] >> >>",
        ),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 10 10] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /StructParents 0 /Annots [10 0 R 20 0 R 21 0 R 22 0 R 23 0 R 24 0 R 25 0 R] >>",
        ),
        (9, "<< /Type /StructTreeRoot >>"),
        (
            10,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] /StructParent 1 >>",
        ),
    ];
    objects.extend((20..26).zip(widgets.iter()).map(|(n, w)| (n, w.as_str())));
    let source = doc(&objects);
    let run = || {
        let mut target = empty();
        let mut transfer = Transfer::new(&source);
        let moved = transfer.pages(&mut target, &[1, 1], 1).unwrap();
        transfer.pages(&mut target, &[1], 2).unwrap();
        (moved, saved(&target))
    };
    let (moved, bytes) = run();
    assert_eq!(run().1, bytes, "byte for byte the same");
    assert_eq!(
        codes(&moved.warnings)
            .iter()
            .filter(|code| **code == "transfer.structure")
            .count(),
        1
    );
    let target = open(&bytes);
    let link = annots(&target, page_id(&target, 1))[0].as_ref_id().unwrap();
    assert!(dict(&target, link).get(b"StructParent").is_none());
    assert!(target.catalog().get(b"StructTreeRoot").is_none());
}

/// R4, Table 210: `Hide /T` as an array all of whose items were removed — the action is removed
/// whole, as for a single reference; a direct one — the key is removed, an indirect one — is
/// not copied. A string in the array stays, and so does the action with it.
#[test]
fn hide_without_targets_is_dropped() {
    let source = doc(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [11 0 R 12 0 R] >> >>",
        ),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 100 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Annots [10 0 R 13 0 R 14 0 R] >>",
        ),
        (4, "<< /Type /Page /Parent 2 0 R /Annots [11 0 R 12 0 R] >>"),
        (
            10,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A << /S /Hide /T [11 0 R 12 0 R] >> >>",
        ),
        (
            11,
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [0 0 9 9] >>",
        ),
        (
            12,
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (b) /Rect [0 0 9 9] >>",
        ),
        (
            13,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A << /S /Hide /T [11 0 R (a)] >> >>",
        ),
        (
            14,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A 20 0 R >>",
        ),
        (20, "<< /S /Hide /T [12 0 R] >>"),
    ]);
    let mut target = empty();
    let moved = Transfer::new(&source).pages(&mut target, &[1], 1).unwrap();
    let items = annots(&target, moved.value[0]);
    assert_eq!(
        action(&target, &items[0]),
        None,
        "the direct action is removed"
    );
    assert_eq!(
        action(&target, &items[2]),
        None,
        "the reference to the removed action is removed"
    );
    let Some(Object::Dict(hide)) = action(&target, &items[1]) else {
        panic!("Hide with a string in place");
    };
    assert_eq!(
        hide.get(b"T"),
        Some(&Object::Array(vec![Object::Str(b"a".to_vec())]))
    );
    assert_eq!(
        moved.report.copied,
        1 + 3,
        "page and three Links, without action 20"
    );
    assert_eq!(moved.report.annot_refs, 3, "two actions and an element");
}

/// R12 'freed copy': `objects` after `pages` of the same registry leads a page reference to its
/// copy; the copy is freed in the target — `Argument`, the target as before.
#[test]
fn freed_page_copy_refuses_objects() {
    let source = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /MediaBox [0 0 100 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Resources << /Properties << /P0 20 0 R >> >> >>",
        ),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
        (5, "<< /Type /Page /Parent 2 0 R >>"),
        (20, "<< /D [4 0 R /Fit] >>"),
        (21, "<< /D [4 0 R /Fit] >>"),
    ]);
    let mut target = empty();
    let mut transfer = Transfer::new(&source);
    let copies = transfer.pages(&mut target, &[2, 3], 1).unwrap().value;
    // The copy is in use — a reference to it.
    let mut alive = empty();
    let mut probe = Transfer::new(&source);
    let copy = probe.pages(&mut alive, &[2], 1).unwrap().value[0];
    let moved = probe.objects(&mut alive, &[ObjId::new(21, 0)]).unwrap();
    assert_eq!(
        dict(&alive, moved.value[0]).get(b"D"),
        Some(&Object::Array(vec![
            Object::Ref(copy),
            Object::Name(Name::new("Fit"))
        ]))
    );
    // The target removed the copy of p. 2 from its tree and freed it.
    target
        .batch(|batch| {
            let catalog = batch.store().root().unwrap();
            let node = match &batch.get(catalog)?.unwrap().body {
                Body::Object(Object::Dict(dict)) => reference(dict, "Pages"),
                other => panic!("{other:?}"),
            };
            batch.edit(node, |put| {
                if let ifpdf_model::Put::Object(Object::Dict(dict)) = put {
                    dict.insert(
                        Name::new("Kids"),
                        Object::Array(vec![Object::Ref(copies[1])]),
                    );
                    dict.insert(Name::new("Count"), Object::Int(1));
                }
                Ok(())
            })?;
            batch.free(copies[0])
        })
        .unwrap();
    let before = saved(&target);
    let error = transfer
        .objects(&mut target, &[ObjId::new(21, 0)])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    assert_eq!(saved(&target), before);
}

/// Four pages, each with a note of 20,000 bytes, in one compressed object stream: the text is
/// twice the `file_bytes` of the test.
fn packed_notes(limits: &Limits) -> Document {
    let mut members = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R 6 0 R] /Count 4 >>".to_owned(),
        ),
    ];
    for number in 3..7 {
        members.push((
            number,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> \
                 /Annots [{} 0 R] >>",
                number + 4
            ),
        ));
    }
    for number in 7..11 {
        let text = "x".repeat(NOTE);
        members.push((
            number,
            format!("<< /Type /Annot /Subtype /Text /Rect [0 0 1 1] /Contents ({text}) >>"),
        ));
    }
    let (mut directory, mut body) = (String::new(), String::new());
    let mut rows = vec![(0, Row::Free(65535))];
    for (index, (number, member)) in members.iter().enumerate() {
        directory.push_str(&format!("{number} {} ", body.len()));
        body.push_str(member);
        body.push('\n');
        rows.push((*number, Row::Packed(11, index as u16)));
    }
    let entries = format!(
        "/Type /ObjStm /N {} /First {} /Filter /FlateDecode",
        members.len(),
        directory.len()
    );
    let mut file = Builder::new("1.7");
    let data = zlib((directory + &body).as_bytes());
    rows.push((
        11,
        Row::At(file.obj(11, 0, &stream_object(&data, &entries)), 0),
    ));
    let xref = file.stream(12, &rows, "/Size 13 /Root 1 0 R", true);
    file.startxref(xref);
    Document::open(Bytes::from(file.0), limits).unwrap()
}

const NOTE: usize = 20_000;

/// The text of a source has room in the target once a registry: a file whose text in object
/// streams is over `file_bytes` moves, in one call and page by page; what repeats beyond
/// `file_bytes` is refused, and the target stays.
#[test]
fn text_of_the_source_has_room_once() {
    let limits = Limits {
        file_bytes: 2 * NOTE,
        by_length: false,
        ..Limits::default()
    };
    let source = packed_notes(&limits);
    for calls in [
        vec![vec![1, 2, 3, 4]],
        vec![vec![1], vec![2], vec![3], vec![4]],
    ] {
        let mut target = Document::new(V17, &limits).unwrap();
        let mut transfer = Transfer::new(&source);
        for pages in &calls {
            transfer.pages(&mut target, pages, 1).unwrap();
        }
        assert_eq!(target.page_count(), 4);
        // The free `file_bytes` hold fewer than two notes more: their keys take text too.
        let mut before: Vec<ObjId> = target.store().changed().collect();
        let refused = (1..=4).find_map(|time| match transfer.pages(&mut target, &[1], 1) {
            Ok(_) => {
                before = target.store().changed().collect();
                None
            }
            Err(error) => Some((time, error.kind)),
        });
        let (time, kind) = refused.expect("the repeats end");
        assert!(time <= 1 + limits.file_bytes / NOTE, "refused at {time}");
        assert_eq!(kind, ErrorKind::Limit);
        assert_eq!(target.store().changed().collect::<Vec<_>>(), before);
        assert_eq!(target.page_count(), 3 + time);
    }
    // The same in the first call.
    let mut target = Document::new(V17, &limits).unwrap();
    let error = Transfer::new(&source)
        .pages(&mut target, &[1, 2, 3, 4, 1, 2, 3], 1)
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!((target.page_count(), target.store().changed().count()), {
        let fresh = Document::new(V17, &limits).unwrap();
        (0, fresh.store().changed().count())
    });
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// A page 3 with `annots` and a page 9 with `other`; note 4, the chain 6 → 5 → 4 and a link 8 → 4 of
/// its own.
fn chained(annots: &str, other: &str, more: &[(u32, &str)]) -> Document {
    let first = format!("<< /Type /Page /Parent 2 0 R /Annots [{annots}] >>");
    let second = format!("<< /Type /Page /Parent 2 0 R /Annots [{other}] >>");
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 9 0 R] /Count 2 /MediaBox [0 0 9 9] >>",
        ),
        (3, first.as_str()),
        (
            4,
            "<< /Type /Annot /Subtype /Text /Rect [0 0 1 1] /Contents (a) >>",
        ),
        (5, "4 0 R"),
        (6, "5 0 R"),
        (8, "4 0 R"),
        (9, second.as_str()),
    ];
    objects.extend(more);
    objects.sort_by_key(|(number, _)| *number);
    doc(&objects)
}

/// A member is known by the end of its chain (ISO 32000-2 §7.3.10): whichever link names an
/// annotation or a field, the reference leads to its one copy of the same k, and where there is no
/// copy the rule of a direct reference holds. Every row is checked, the failed ones are named.
#[test]
fn chains_lead_to_the_one_copy() {
    let link = |target: &str| {
        format!(
            "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] /IRT {target} \
             /A << /S /Hide /T {target} >> /More 10 0 R >>"
        )
    };
    let mut failed = Vec::new();
    // The note stands on the page: `/Annots` names it by a chain or directly.
    for (row, annots, by) in [
        ("the start, as /Annots", "6 0 R 7 0 R", "6 0 R"),
        ("the middle", "6 0 R 7 0 R", "5 0 R"),
        ("the end", "6 0 R 7 0 R", "4 0 R"),
        ("a link of its own", "4 0 R 7 0 R", "8 0 R"),
        ("no chain", "4 0 R 7 0 R", "4 0 R"),
    ] {
        let more = format!("<< /Note {by} >>");
        let source = chained(annots, "", &[(7, &link(by)), (10, &more)]);
        let mut target = empty();
        let moved = Transfer::new(&source)
            .pages(&mut target, &[1, 1], 1)
            .unwrap();
        let notes: Vec<Object> = moved
            .value
            .iter()
            .map(|page| self::annots(&target, *page)[0].clone())
            .collect();
        for (page, note) in moved.value.iter().zip(&notes) {
            let hide = dict(
                &target,
                self::annots(&target, *page)[1].as_ref_id().unwrap(),
            );
            let shown = |dict: &Dict, key: &str| dict.get(key.as_bytes()) == Some(note);
            let act = hide.get(b"A").and_then(Object::as_dict);
            if !act.is_some_and(|act| shown(act, "T")) {
                failed.push(format!("{row}: /T {act:?}, not {note:?}"));
            }
            if !shown(&hide, "IRT") {
                failed.push(format!("{row}: /IRT {:?}", hide.get(b"IRT")));
            }
        }
        // An indirect object has one copy, of the first k.
        let hide = dict(
            &target,
            self::annots(&target, moved.value[1])[1]
                .as_ref_id()
                .unwrap(),
        );
        let more = dict(&target, reference(&hide, "More"));
        if more.get(b"Note") != Some(&notes[0]) {
            failed.push(format!("{row}: an indirect object {more:?}"));
        }
        // Two pages, two notes, two links and object 10; no link is copied.
        if moved.report.copied != 7 || !moved.warnings.is_empty() {
            failed.push(format!("{row}: {:?} {:?}", moved.report, moved.warnings));
        }
    }
    // The note stands on a page outside the call: the action goes.
    for (row, other, by) in [
        ("no copy, a link of its own", "4 0 R", "8 0 R"),
        ("no copy, as /Annots", "6 0 R", "6 0 R"),
        ("no copy, no chain", "4 0 R", "4 0 R"),
    ] {
        let source = chained("7 0 R", other, &[(7, &link(by)), (10, "<< >>")]);
        let mut target = empty();
        let moved = Transfer::new(&source).pages(&mut target, &[1], 1).unwrap();
        let act = action(&target, &self::annots(&target, moved.value[0])[0]);
        if act.is_some()
            || codes(&moved.warnings) != ["transfer.annot_ref"]
            || (moved.report.annot_refs, moved.report.copied) != (2, 3)
        {
            failed.push(format!("{row}: {act:?} {:?}", moved.report));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The same for the fields a caller transfers in the session: `/Fields`, `/Kids`, `/Parent`
/// and the caller itself name node 20 and widget 10 by links.
#[test]
fn chains_lead_to_the_one_field() {
    let source = doc(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [21 0 R] >> >>",
        ),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 9 9] >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R /Annots [10 0 R] >>"),
        (
            10,
            "<< /Type /Annot /Subtype /Widget /FT /Tx /Rect [0 0 1 1] /Parent 22 0 R \
             /A << /S /ResetForm /Fields [23 0 R] >> >>",
        ),
        (11, "10 0 R"),
        (12, "10 0 R"),
        (20, "<< /T (g) /Kids [11 0 R] >>"),
        (21, "20 0 R"),
        (22, "20 0 R"),
        (23, "20 0 R"),
        (24, "20 0 R"),
    ]);
    let widget = [10, 11, 12];
    let node = [20, 21, 22, 23, 24];
    let mut target = empty();
    let mut transfer = Transfer::new(&source);
    let mut failed = Vec::new();
    let call = transfer.prepare_pages(&target, &[1], 1).unwrap().unwrap();
    let (value, done) = target
        .batch(|batch| {
            let mut step = transfer.plan_pages(batch, call)?;
            let session = step.session();
            for (planned, numbers) in [(12, &widget[..]), (24, &node[..])] {
                session.plan_form(id(planned), 1);
                for number in numbers {
                    if !session.form_exists(id(*number), 1) {
                        failed.push(format!("form_exists {number}"));
                    }
                }
            }
            step.place(batch)?;
            let session = step.session();
            for (placed, end, numbers) in [(12, 10, &widget[..]), (24, 20, &node[..])] {
                let index = session.reserve()?;
                session.place_form(id(placed), 1, index);
                for number in numbers {
                    if !session.form_copy_exists(id(*number), 1) {
                        failed.push(format!("form_copy_exists {number}"));
                    }
                }
                let value = Object::Dict(dict(&source, id(end)));
                session.walk_live(batch, &value, 1)?;
                session.fill(
                    index,
                    Box::new(move |rw| Ok(Put::Object(rw.object(&value)?))),
                );
            }
            step.finish(batch)
        })
        .unwrap();
    let moved = transfer.absorb_pages(&target, value, done);
    let copies = |number: u32| transfer.field_copy(id(number), 1);
    for (numbers, end) in [(&widget[..], 10), (&node[..], 20)] {
        for number in numbers {
            if copies(*number).is_none() || copies(*number) != copies(end) {
                failed.push(format!("field_copy {number}: {:?}", copies(*number)));
            }
        }
    }
    let (Some(widget), Some(node)) = (copies(12), copies(24)) else {
        panic!("no copies: {failed:?}");
    };
    let copy = dict(&target, widget);
    if copy.get(b"Parent") != Some(&Object::Ref(node)) {
        failed.push(format!("/Parent {copy:?}"));
    }
    let reset = copy.get(b"A").and_then(Object::as_dict);
    if reset.and_then(|act| act.get(b"Fields")) != Some(&Object::Array(vec![Object::Ref(node)])) {
        failed.push(format!("/Fields {reset:?}"));
    }
    let copy = dict(&target, node);
    if copy.get(b"Kids") != Some(&Object::Array(vec![Object::Ref(widget)])) {
        failed.push(format!("/Kids {copy:?}"));
    }
    assert_eq!(moved.report.copied, 3, "a page, a widget and a node");
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A `/Subtype` by reference is the name: the widget is dropped, a note is counted under its name.
///
#[test]
fn subtype_by_reference() {
    let source = chained(
        "7 0 R 10 0 R",
        "",
        &[
            (7, "<< /Type /Annot /Subtype 11 0 R /Rect [0 0 1 1] >>"),
            (10, "<< /Type /Annot /Subtype 13 0 R /Rect [0 0 1 1] >>"),
            (11, "12 0 R"),
            (12, "/Widget"),
            (13, "/Text"),
        ],
    );
    let mut target = empty();
    let mut transfer = Transfer::new(&source);
    let moved = transfer.pages(&mut target, &[1], 1).unwrap();
    assert_eq!(moved.report.widgets_dropped, 1);
    assert_eq!(codes(&moved.warnings), ["transfer.widget_dropped"]);
    let text = Name::new("Text");
    assert_eq!(
        moved.report.carried.into_iter().collect::<Vec<_>>(),
        [(text, 1)]
    );
}

/// A node that is a stream gives the page below it its direct `/Resources`: in the copy of the
/// page in another document and in an edit of the pages.
#[test]
fn a_page_below_a_stream_node_keeps_its_resources() {
    let mut source = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [5 0 R] /Count 1 >>"),
        (
            5,
            "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /MediaBox [0 0 9 9] \
             /Resources << /Font << /F1 6 0 R >> >> /Length 1 >>\nstream\nx\nendstream",
        ),
        (3, "<< /Type /Page /Parent 5 0 R >>"),
        (6, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ]);
    let mut target = empty();
    let moved = Transfer::new(&source).pages(&mut target, &[1], 1).unwrap();
    let page = dict(&target, moved.value[0]);
    assert_eq!(
        keys(&dict(&target, reference(&page, "Resources"))),
        ["Font"]
    );
    let resources = source.edit_pages(|edit| edit.resources(1)).unwrap();
    assert_eq!(keys(&resources), ["Font"]);
}

/// A destination on a structure element is written as one on the page of its first content, or on
/// the first page without content; nothing of the structure comes along.
#[test]
fn a_destination_on_an_element_leads_to_its_page() {
    let link = |rest: &str| format!("<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] {rest} >>");
    let links = [
        link("/Dest [20 0 R /Fit]"),
        link("/Dest 15 0 R"),
        link("/A << /S /GoTo /D [20 0 R /Fit] >>"),
        link("/Dest [21 0 R /Fit]"),
        link("/Dest [23 0 R /Fit]"),
    ];
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 9 9] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Annots [10 0 R 11 0 R 12 0 R 13 0 R 14 0 R] >>",
        ),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
        (6, "<< /Type /StructTreeRoot /K [20 0 R 23 0 R] >>"),
        (15, "[20 0 R /XYZ 1 2 0]"),
        // Without content first, then content whose page is not that of its element.
        (
            20,
            "<< /Type /StructElem /S /Sect /P 6 0 R /Pg 3 0 R /K [21 0 R 22 0 R] >>",
        ),
        (21, "<< /Type /StructElem /S /P /P 20 0 R /Pg 4 0 R >>"),
        (
            22,
            "<< /S /P /P 20 0 R /Pg 3 0 R /K << /Type /MCR /Pg 4 0 R /MCID 0 >> >>",
        ),
        // A loop.
        (23, "<< /Type /StructElem /S /P /P 6 0 R /K 24 0 R >>"),
        (24, "<< /Type /StructElem /S /P /P 23 0 R /K [23 0 R] >>"),
    ];
    objects.extend((10..15).zip(links.iter().map(String::as_str)));
    let source = doc(&objects);
    let mut target = empty();
    let moved = Transfer::new(&source)
        .pages(&mut target, &[1, 2], 1)
        .unwrap();
    let [first, second] = moved.value[..] else {
        panic!("two pages");
    };
    let to: Vec<Object> = annots(&target, first)
        .iter()
        .map(|link| {
            let link = dict(&target, link.as_ref_id().unwrap());
            let action = link.get(b"A").and_then(Object::as_dict);
            let dest = link.get(b"Dest").or_else(|| action?.get(b"D"));
            match dest {
                Some(Object::Array(items)) => items[0].clone(),
                other => panic!("no destination in place: {other:?}"),
            }
        })
        .collect();
    assert_eq!(to, [second, second, second, first, first].map(Object::Ref));
    assert_eq!(
        moved.report.copied,
        2 + links.len(),
        "pages and links alone"
    );
}

/// Two pages of which the second is that of the element 20, `annots` on the first; 10 is a
/// destination array on the element with a dictionary and an action that name 10 again; `more`.
fn self_naming(annots: &str, more: &[(u32, &str)]) -> Document {
    let first = format!("<< /Type /Page /Parent 2 0 R /Annots [{annots}] >>");
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 9 9] >>",
        ),
        (3, first.as_str()),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
        (6, "<< /Type /StructTreeRoot /K 20 0 R >>"),
        (
            10,
            "[20 0 R /XYZ 1 << /Dest 10 0 R >> [<< /S /GoTo /D 10 0 R >>] 0.5]",
        ),
        (20, "<< /Type /StructElem /S /P /P 6 0 R /Pg 4 0 R /K 0 >>"),
    ];
    objects.extend(more);
    doc(&objects)
}

/// What a destination that names array 10 of [`self_naming`] becomes on the copy `page`: the
/// numbers keep their places.
fn cut(page: ObjId) -> Object {
    Object::Array(vec![
        Object::Ref(page),
        Object::Name(Name::new("XYZ")),
        Object::Int(1),
        Object::Null,
        Object::Null,
        Object::Real(Real::new(0.5).unwrap()),
    ])
}

//
//
#[test]
fn a_self_naming_destination_ends_in_an_object() {
    let source = self_naming("", &[(11, "<< /X << /Dest 10 0 R >> >>")]);
    let mut target = empty();
    let moved = Transfer::new(&source)
        .objects(&mut target, &[id(11)])
        .unwrap();
    assert_eq!(moved.report.copied, 1, "neither the array nor the element");
}

/// The same in the walk of a stream dictionary, from a direct array that leads to array 10 by a
/// reference below it.
#[test]
fn a_self_naming_destination_ends_in_a_stream() {
    let source = self_naming(
        "",
        &[(
            11,
            "<< /X << /Dest [20 0 R /Fit << /Dest 10 0 R >>] >> /Length 1 >>\nstream\nx\nendstream",
        )],
    );
    let mut target = empty();
    let moved = Transfer::new(&source)
        .objects(&mut target, &[id(11)])
        .unwrap();
    assert_eq!(moved.report.copied, 1, "neither the array nor the element");
}

/// The same in the walk of a page's annotations, with what is written.
#[test]
fn a_self_naming_destination_ends_in_a_page() {
    let link = |rest: &str| format!("<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] {rest} >>");
    let links = [
        link("/Dest 10 0 R"),
        link("/A << /S /GoTo /D 10 0 R >>"),
        link("/Dest [20 0 R /Fit << /Dest 10 0 R >>]"),
    ];
    let source = self_naming(
        "11 0 R 12 0 R 13 0 R",
        &[
            (11, links[0].as_str()),
            (12, links[1].as_str()),
            (13, links[2].as_str()),
        ],
    );
    let mut target = empty();
    let moved = Transfer::new(&source)
        .pages(&mut target, &[1, 2], 1)
        .unwrap();
    let [first, second] = moved.value[..] else {
        panic!("two pages");
    };
    let list = annots(&target, first);
    let link = |at: usize| dict(&target, list[at].as_ref_id().unwrap());
    assert_eq!(link(0).get(b"Dest"), Some(&cut(second)));
    let action = link(1).get(b"A").and_then(Object::as_dict).cloned();
    assert_eq!(action.unwrap().get(b"D"), Some(&cut(second)));
    let Some(Object::Array(direct)) = link(2).get(b"Dest").cloned() else {
        panic!("no destination");
    };
    let below = direct[2].as_dict().and_then(|below| below.get(b"Dest"));
    assert_eq!(below, Some(&cut(second)));
    assert_eq!(
        moved.report.copied,
        2 + links.len(),
        "pages and links alone"
    );
}

/// The same in the write alone: the value of a caller is written without a walk.
#[test]
fn a_self_naming_destination_ends_in_the_write() {
    let source = self_naming("", &[]);
    let mut target = empty();
    let mut transfer = Transfer::new(&source);
    let call = transfer.prepare_pages(&target, &[2], 1).unwrap().unwrap();
    let (pages, done) = target
        .batch(|batch| {
            let mut step = transfer.plan_pages(batch, call)?;
            step.place(batch)?;
            step.session().extra_build(Box::new(|rewriter| {
                let dest = Object::Ref(id(10));
                rewriter.object(&Object::Dict(Dict::from_pairs(vec![(
                    Name::new("Dest"),
                    dest,
                )])?))
            }));
            step.finish(batch)
        })
        .unwrap();
    let written = done.extra()[0].as_dict().and_then(|own| own.get(b"Dest"));
    assert_eq!(written, Some(&cut(pages[0])));
}

/// Many links that name one destination array do not write its heavy items again each: neither
/// a string, an array or a dictionary, nor a name or a number of a great length. The output is
/// no longer than the input.
#[test]
fn a_heavy_destination_is_not_multiplied() {
    const LINKS: u32 = 50;
    let heavy = "1".repeat(20_000);
    let link = "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /Dest 10 0 R >>";
    let plain = |doc: &Document| {
        let options = SaveOptions {
            layout: Layout::Classic,
            compress: false,
            ..SaveOptions::default()
        };
        doc.save(&options).unwrap().bytes.len()
    };
    for item in [
        format!("({heavy})"),
        format!("[({heavy})]"),
        format!("<< /X ({heavy}) >>"),
        format!("/N{heavy}"),
        format!("0.{heavy}"),
    ] {
        let array = format!("[20 0 R /XYZ {item} 1]");
        let annots: String = (100..100 + LINKS).map(|n| format!("{n} 0 R ")).collect();
        let first = format!("<< /Type /Page /Parent 2 0 R /Annots [{annots}] >>");
        let mut objects = vec![
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 9 9] >>",
            ),
            (3, first.as_str()),
            (10, array.as_str()),
            (20, "<< /Type /StructElem /S /P /Pg 3 0 R /K 0 >>"),
        ];
        objects.extend((100..100 + LINKS).map(|n| (n, link)));
        let source = doc(&objects);
        let mut target = empty();
        Transfer::new(&source).pages(&mut target, &[1], 1).unwrap();
        let (before, after) = (plain(&source), plain(&target));
        assert!(after <= before, "{after} of {before}: {item:.9}");
    }
}

/// The copy of a page written as a stream is a dictionary: no key of the stream comes along, nor
/// what one refers to.
#[test]
fn a_page_as_a_stream_leaves_the_keys_of_the_stream() {
    let source = doc(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 9 9] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Rotate 90 /Filter /FlateDecode /DecodeParms 5 0 R \
             /DL 1 /Length 1 >>\nstream\nx\nendstream",
        ),
        (5, "<< /Predictor 1 >>"),
    ]);
    let mut target = empty();
    let moved = Transfer::new(&source).pages(&mut target, &[1], 1).unwrap();
    assert_eq!(
        keys(&dict(&target, moved.value[0])),
        ["Type", "Parent", "Rotate", "Resources", "MediaBox"]
    );
    assert_eq!(moved.report.copied, 1, "the page alone");
}
