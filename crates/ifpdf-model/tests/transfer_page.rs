//! Page transfer: dictionary, tree, annotations, the R4 set, references, destinations,
//! structure, determinism.
use ifpdf_cos::testing::flat;
use ifpdf_model::{
    Body, Bytes, Dict, Document, ErrorKind, Limits, Name, ObjId, Object, SaveOptions, Transfer,
    Version,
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
