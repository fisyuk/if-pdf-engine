//! Document editing (R2, R3, R12): lazy reads see the edits, the open view is rebuilt when an edit
//! touches it, an edit is all or nothing, the written document opens with the same edits.
//! Appending belongs to the product: `pdfe-incremental/tests/edit.rs`.
//!
//!
//! The R3 rebuild keys — one test per key (`*_key_rebuilds`): rolling back a key of the list fails
//! its test (A7).
mod common;

use common::{MARK, build, objects, stream};
use ifpdf_model::{
    Body, Bytes, Dict, Document, ErrorKind, Layout, Limits, Name, ObjId, Object, Put, Repair,
    SaveOptions, StreamData, Version,
};

/// Two pages 3 and 5 under root 2 (MediaBox and empty `/Resources` are at the root), content 4 and
/// 6, resource dictionary 7, trailer `/Info` 8. `extra` replaces or adds bodies.
fn two_pages(extra: &[(u32, &str)]) -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] /MediaBox [0 0 200 100] /Resources << >> >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>"),
        (5, "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>"),
        (7, "<< /Font << >> >>"),
        (8, "<< /Producer (pdfe) >>"),
    ]);
    list.push((4, stream("", MARK)));
    list.push((6, stream("", MARK)));
    for (number, body) in extra {
        list.retain(|(known, _)| known != number);
        list.push((*number, (*body).to_string()));
    }
    build("1.7", &list, "/Info 8 0 R", &[])
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// An edit of a key of the dictionary of object `number`.
fn set(
    doc: &mut Document,
    number: u32,
    key: &str,
    value: Object,
) -> Result<(), ifpdf_model::Error> {
    doc.edit(id(number), |put| {
        match put {
            Put::Object(Object::Dict(dict)) | Put::Stream { dict, .. } => {
                dict.insert(Name::new(key), value);
            }
            Put::Object(_) => panic!("not a dictionary"),
        }
        Ok(())
    })
}

fn rect(values: [i64; 4]) -> Object {
    Object::Array(values.into_iter().map(Object::Int).collect())
}

fn dict_of(doc: &Document, number: u32) -> Dict {
    match &doc.get(id(number)).unwrap().unwrap().body {
        Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("not a dictionary: {other:?}"),
    }
}

/// An edit of a node or page key after which the tree cannot be built: an error, and the document
/// and `Store` are as before.
fn refused(doc: &mut Document, number: u32, key: &str, value: Object) {
    let before = dict_of(doc, number);
    let pages = doc.page_count();
    let error = set(doc, number, key, value).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed, "{error:?}");
    assert_eq!(dict_of(doc, number), before);
    assert_eq!(doc.page_count(), pages);
    assert_eq!(doc.store().changed().count(), 0);
}

#[test]
fn type_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    refused(&mut doc, 3, "Type", Object::Name(Name::new("Foo")));
}

#[test]
fn kids_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    // /Kids without /Count: the node's /Count is not equal to the number of leaves.
    refused(&mut doc, 2, "Kids", Object::Array(vec![Object::Ref(id(3))]));
}

#[test]
fn count_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    refused(&mut doc, 2, "Count", Object::Int(3));
}

/// What the file already had survives an edit elsewhere, per object: an edit that moves a
/// wrong `/Count` from one node to another refuses, as does a defect outside the tree.
#[test]
fn an_edit_makes_no_new_defect() {
    let mut doc = open(&two_pages(&[
        (
            2,
            "<< /Type /Pages /Count 5 /Kids [3 0 R 9 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (9, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [5 0 R] >>"),
        (5, "<< /Type /Page /Parent 9 0 R /Contents 6 0 R >>"),
    ]));
    set(&mut doc, 3, "Rotate", Object::Int(90)).unwrap();
    assert_eq!(doc.page(1).unwrap().unwrap().rotate(), 90);
    let count = |put: &mut Put, value: i64| {
        if let Put::Object(Object::Dict(dict)) = put {
            dict.insert(Name::new("Count"), Object::Int(value));
        }
        Ok(())
    };
    let error = doc
        .batch(|batch| {
            batch.edit(id(2), |put| count(put, 2))?;
            batch.edit(id(9), |put| count(put, 4))
        })
        .unwrap_err();
    assert_eq!(
        (error.kind, error.object),
        (ErrorKind::Malformed, Some(id(9)))
    );
    let error = set(&mut doc, 1, "OutputIntents", Object::Int(5)).unwrap_err();
    assert_eq!(
        (error.kind, error.object),
        (ErrorKind::Malformed, Some(id(1)))
    );
}

#[test]
fn parent_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    let tree = |doc: &Document| {
        doc.warnings()
            .iter()
            .filter(|warning| warning.code == "pdf.page_tree")
            .map(|warning| warning.object)
            .collect::<Vec<_>>()
    };
    assert!(tree(&doc).is_empty());
    set(&mut doc, 5, "Parent", Object::Ref(id(1))).unwrap();
    assert_eq!(tree(&doc), vec![Some(id(5))]);
    // The reverse edit — the rebuild warning goes away.
    set(&mut doc, 5, "Parent", Object::Ref(id(2))).unwrap();
    assert!(tree(&doc).is_empty());
}

#[test]
fn resources_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    assert_eq!(
        doc.page(1).unwrap().unwrap().resources().holder(),
        Some(id(2))
    );
    set(&mut doc, 3, "Resources", Object::Ref(id(7))).unwrap();
    assert_eq!(
        doc.page(1).unwrap().unwrap().resources().holder(),
        Some(id(7))
    );
    assert_eq!(
        doc.page(2).unwrap().unwrap().resources().holder(),
        Some(id(2))
    );
}

#[test]
fn media_box_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 3, "MediaBox", rect([0, 0, 300, 400])).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    assert_eq!(
        (page.media_box().right, page.media_box().top),
        (300.0, 400.0)
    );
    let other = doc.page(2).unwrap().unwrap();
    assert_eq!(
        (other.media_box().right, other.media_box().top),
        (200.0, 100.0)
    );
}

#[test]
fn crop_box_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 3, "CropBox", rect([10, 10, 100, 90])).unwrap();
    let crop = doc.page(1).unwrap().unwrap().crop_box();
    assert_eq!(
        (crop.left, crop.bottom, crop.right, crop.top),
        (10.0, 10.0, 100.0, 90.0)
    );
}

#[test]
fn rotate_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 3, "Rotate", Object::Int(90)).unwrap();
    assert_eq!(doc.page(1).unwrap().unwrap().rotate(), 90);
    assert_eq!(doc.page(2).unwrap().unwrap().rotate(), 0);
}

#[test]
fn user_unit_key_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 3, "UserUnit", Object::Int(2)).unwrap();
    assert_eq!(doc.page(1).unwrap().unwrap().user_unit(), 2.0);
}

/// Lazy reads see the edits at once; the source `File` is as before (copy on write).
#[test]
fn lazy_reads_see_edits() {
    let mut doc = open(&two_pages(&[]));
    let data = b"0 g 0 0 50 50 re f".to_vec();
    let contents = doc
        .add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(data.clone())),
        })
        .unwrap();
    set(&mut doc, 3, "Contents", Object::Ref(contents)).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let streams = page.contents().unwrap().value;
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].id(), Some(contents));
    let mut decoded = Vec::new();
    let stream = streams[0].stream().unwrap();
    doc.decode(
        stream,
        usize::MAX,
        &mut ifpdf_model::filter::Work::new(usize::MAX),
        |chunk| decoded.extend_from_slice(chunk),
    )
    .unwrap();
    assert_eq!(decoded, data);
    // The original is not touched.
    let file = doc.store().file().unwrap();
    let source = file.get(id(3)).unwrap().unwrap();
    match &source.body {
        Body::Object(Object::Dict(dict)) => {
            assert_eq!(dict.get(b"Contents"), Some(&Object::Ref(id(4))));
        }
        other => panic!("{other:?}"),
    }
}

/// The trailer — any edit: the new `/Info` is visible to `info()`.
#[test]
fn trailer_edit_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    let info = Dict::from_pairs(vec![(Name::new("Title"), Object::Str(b"t".to_vec()))]).unwrap();
    let new = doc.add(Put::Object(Object::Dict(info))).unwrap();
    assert_eq!(
        doc.info().unwrap().get(b"Producer"),
        Some(&Object::Str(b"pdfe".to_vec()))
    );
    doc.set_trailer(Name::new("Info"), Some(Object::Ref(new)))
        .unwrap();
    assert_eq!(
        doc.info().unwrap().get(b"Title"),
        Some(&Object::Str(b"t".to_vec()))
    );
    // A reference to a non-dictionary: the rebuild refuses, the trailer is as before.
    let number = doc.add(Put::Object(Object::Int(1))).unwrap();
    let error = doc
        .set_trailer(Name::new("Info"), Some(Object::Ref(number)))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert_eq!(doc.store().trailer().get(b"Info"), Some(&Object::Ref(new)));
    assert_eq!(
        doc.info().unwrap().get(b"Title"),
        Some(&Object::Str(b"t".to_vec()))
    );
}

/// The error place of the trailer `/Info` after an edit (deviation 19): without a trailer edit —
/// the offset of the original's trailer section; with a trailer edit — no offset: the
/// former would point at the original's trailer, not the edited one.
#[test]
fn info_error_offset_is_the_source_trailer_only_without_trailer_edits() {
    let mut doc = open(&two_pages(&[]));
    let trailer = doc.store().file().unwrap().index().revisions[0].offset;
    // An edit of the /Info itself: the trailer is not edited.
    let error = doc.put(id(8), Put::Object(Object::Int(1))).unwrap_err();
    assert_eq!(
        (error.kind, error.object, error.offset),
        (ErrorKind::Malformed, Some(id(8)), Some(trailer))
    );
    // The same edit together with a trailer edit.
    let error = doc
        .batch(|batch| {
            batch.set_trailer(Name::new("Custom"), Some(Object::Int(1)))?;
            batch.put(id(8), Put::Object(Object::Int(1)))
        })
        .unwrap_err();
    assert_eq!(
        (error.kind, error.object, error.offset),
        (ErrorKind::Malformed, Some(id(8)), None)
    );
    // Opening the same defect gives a note, at the object.
    let bad = two_pages(&[(8, "1")]);
    let opened = open(&bad);
    let [note] = opened.warnings() else {
        panic!("{:?}", opened.warnings());
    };
    let at = bad.windows(7).position(|part| part == b"8 0 obj");
    assert_eq!(
        (note.code, note.object, note.offset),
        ("pdf.gs_repair", Some(id(8)), at)
    );
}

/// The catalog and `/Info` — any edit.
#[test]
fn catalog_and_info_edits_rebuild() {
    let mut doc = open(&two_pages(&[]));
    set(&mut doc, 1, "Lang", Object::Str(b"ru".to_vec())).unwrap();
    assert_eq!(
        doc.catalog().get(b"Lang"),
        Some(&Object::Str(b"ru".to_vec()))
    );
    set(&mut doc, 8, "Creator", Object::Str(b"x".to_vec())).unwrap();
    assert_eq!(
        doc.info().unwrap().get(b"Creator"),
        Some(&Object::Str(b"x".to_vec()))
    );
    // The catalog's /Version: the document version.
    set(&mut doc, 1, "Version", Object::Name(Name::new("2.0"))).unwrap();
    assert_eq!(doc.version(), Version { major: 2, minor: 0 });
}

/// An object by reference from a box (`derefs`) — any edit.
#[test]
fn deref_edit_rebuilds() {
    let mut doc = open(&two_pages(&[
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox 9 0 R /Contents 4 0 R >>",
        ),
        (9, "[0 0 200 100]"),
    ]));
    doc.put(id(9), Put::Object(rect([0, 0, 500, 600]))).unwrap();
    let media = doc.page(1).unwrap().unwrap().media_box();
    assert_eq!((media.right, media.top), (500.0, 600.0));
}

/// `/Info` — any edit, even if it is a page dictionary (the edit touches no tree keys).
#[test]
fn info_that_is_a_page_rebuilds() {
    // The same length: the xref offsets are as before.
    let mut bytes = two_pages(&[]);
    let at = bytes
        .windows(11)
        .position(|window| window == b"/Info 8 0 R")
        .unwrap();
    bytes[at + 6] = b'3';
    let mut doc = open(&bytes);
    set(&mut doc, 3, "Title", Object::Str(b"t".to_vec())).unwrap();
    assert_eq!(
        doc.info().unwrap().get(b"Title"),
        Some(&Object::Str(b"t".to_vec()))
    );
}

/// A page `/Contents` that refers to object 9 beyond `/Size` reads as an empty page with
/// `pdf.missing_object`. A new object does not take number 9 (N7): `next_id()` read before `add`
/// is the added id, above 9, and the page then reads the same.
#[test]
fn dangling_contents_reference_keeps_its_meaning() {
    let mut doc = open(&two_pages(&[(
        3,
        "<< /Type /Page /Parent 2 0 R /Contents 9 0 R >>",
    )]));
    let read = |doc: &Document| {
        let contents = doc.page(1).unwrap().unwrap().contents().unwrap();
        let codes: Vec<_> = contents.warnings.iter().map(|w| w.code).collect();
        (contents.value.len(), codes)
    };
    let before = read(&doc);
    assert_eq!(before, (0, vec!["pdf.missing_object"]));
    let next = doc.store().next_id();
    let added = doc.add(Put::Object(rect([0, 0, 300, 200]))).unwrap();
    assert_eq!(added, next);
    assert!(added.num > 9, "{added:?}");
    assert_eq!(read(&doc), before);
}

/// Another object read at open (`/Kids` by reference) — any edit; an edit of several objects — a
/// `batch` with one rebuild.
#[test]
fn opened_object_edit_rebuilds() {
    let bytes = two_pages(&[
        (
            2,
            "<< /Type /Pages /Count 2 /Kids 9 0 R /MediaBox [0 0 200 100] /Resources << >> >>",
        ),
        (9, "[3 0 R 5 0 R]"),
    ]);
    let mut doc = open(&bytes);
    // One array without /Count — the tree is wrong: a refusal, the document as before.
    let error = doc
        .put(id(9), Put::Object(Object::Array(vec![Object::Ref(id(3))])))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert_eq!(doc.page_count(), 2);
    assert_eq!(doc.store().changed().count(), 0);
    doc.batch(|batch| {
        batch.put(id(9), Put::Object(Object::Array(vec![Object::Ref(id(3))])))?;
        batch.edit(id(2), |put| {
            if let Put::Object(Object::Dict(dict)) = put {
                dict.insert(Name::new("Count"), Object::Int(1));
            }
            Ok(())
        })?;
        batch.free(id(5))
    })
    .unwrap();
    assert_eq!(doc.page_count(), 1);
    assert!(doc.get(id(5)).unwrap().is_none());
}

/// A tree entry inside another object — any edit of the holder.
#[test]
fn record_inside_holder_rebuilds() {
    let bytes = two_pages(&[
        (
            2,
            "<< /Type /Pages /Count 1 /Kids 9 0 R /MediaBox [0 0 200 100] /Resources << >> >>",
        ),
        (
            9,
            "[<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 60] /Contents 4 0 R >>]",
        ),
    ]);
    let mut doc = open(&bytes);
    let page = Object::Dict(
        Dict::from_pairs(vec![
            (Name::new("Type"), Object::Name(Name::new("Page"))),
            (Name::new("Parent"), Object::Ref(id(2))),
            (Name::new("MediaBox"), rect([0, 0, 70, 80])),
            (Name::new("Contents"), Object::Ref(id(4))),
        ])
        .unwrap(),
    );
    doc.put(id(9), Put::Object(Object::Array(vec![page])))
        .unwrap();
    let media = doc.page(1).unwrap().unwrap().media_box();
    assert_eq!((media.right, media.top), (70.0, 80.0));
}

/// `free` of a page that stands in the tree — a rebuild and a refusal: the edit would create a
/// skipped `/Kids` item.
///
#[test]
fn freeing_a_page_rebuilds() {
    let mut doc = open(&two_pages(&[]));
    let error = doc.free(id(5)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(doc.get(id(5)).unwrap().is_some());
    let bytes = Bytes::from(two_pages(&[]));
    let mut doc = Document::open_gs_reading(bytes, &Limits::default(), Repair::off()).unwrap();
    doc.edits_for_drawing();
    doc.free(id(5)).unwrap();
    assert_eq!(doc.page_count(), 1);
    assert_eq!(doc.null_kids(), vec![(id(2), 1)]);
}

/// A `batch` closure error — all edits are rolled back, the numbers of new objects too.
#[test]
fn batch_error_rolls_back() {
    let mut doc = open(&two_pages(&[]));
    let error = doc
        .batch(|batch| {
            batch.add(Put::Object(Object::Int(1)))?;
            batch.edit(id(3), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.insert(Name::new("Rotate"), Object::Int(90));
                }
                Ok(())
            })?;
            batch.require_version(Version { major: 2, minor: 0 });
            batch.set_trailer(Name::new("Size"), None)
        })
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(doc.store().changed().count(), 0);
    assert_eq!(doc.page(1).unwrap().unwrap().rotate(), 0);
    assert_eq!(doc.version(), Version { major: 1, minor: 7 });
    assert_eq!(doc.add(Put::Object(Object::Null)).unwrap(), id(9));
    // The handle does not open a nested transaction: `Batch` has no `begin` (a `Store` refusal is
    // the `ifpdf-cos` test, `store/tests.rs`).
}

/// The `batch` handle reads the edits of its transaction; `require_version` in it takes effect
/// after success.
#[test]
fn batch_reads_its_own_edits() {
    let mut doc = open(&two_pages(&[]));
    let added = doc
        .batch(|batch| {
            let added = batch.add(Put::Object(Object::Int(7)))?;
            assert_eq!(
                batch.get(added)?.map(|parsed| parsed.body.clone()),
                Some(Body::Object(Object::Int(7)))
            );
            batch.set_trailer(Name::new("Custom"), Some(Object::Ref(added)))?;
            assert_eq!(
                batch.store().trailer().get(b"Custom"),
                Some(&Object::Ref(added))
            );
            batch.require_version(Version { major: 2, minor: 0 });
            Ok(added)
        })
        .unwrap();
    assert_eq!(
        doc.store().trailer().get(b"Custom"),
        Some(&Object::Ref(added))
    );
    assert_eq!(doc.version(), Version { major: 2, minor: 0 });
}

/// A panic in the `batch` closure rolls back the edits: the document as before, the journal closed,
/// the write does not see half a `batch`: a full write — as for a fresh open (appending without
/// edits — the input: a product test).
#[test]
fn panic_in_batch_rolls_back() {
    let bytes = two_pages(&[]);
    let mut doc = open(&bytes);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        doc.batch::<()>(|batch| {
            batch.add(Put::Object(Object::Int(1)))?;
            batch.edit(id(3), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.insert(Name::new("Rotate"), Object::Int(90));
                }
                Ok(())
            })?;
            panic!("failure in the middle of the batch")
        })
    }));
    assert!(caught.is_err());
    assert_eq!(doc.store().changed().count(), 0);
    assert_eq!(doc.page(1).unwrap().unwrap().rotate(), 0);
    assert_eq!(
        doc.save(&SaveOptions::default()).unwrap().bytes,
        open(&bytes).save(&SaveOptions::default()).unwrap().bytes
    );
    // The journal is closed: the next edit goes through, the number of a new object is not spent.
    assert_eq!(doc.add(Put::Object(Object::Null)).unwrap(), id(9));
}

/// R12: `require_version` raises the version of the document and the output, does not lower it
/// (appending — a product test).
#[test]
fn require_version_raises_the_version() {
    let v20 = Version { major: 2, minor: 0 };
    let mut doc = open(&two_pages(&[]));
    doc.require_version(v20);
    doc.require_version(Version { major: 1, minor: 4 });
    assert_eq!(doc.version(), v20);
    assert_eq!(doc.header(), Version { major: 1, minor: 7 });
    let full = doc.save(&SaveOptions::default()).unwrap();
    assert!(full.bytes.as_ref().starts_with(b"%PDF-2.0\n"));
    assert_eq!(open(full.bytes.as_ref()).version(), v20);
}

/// After `set_version` a later requirement above it is not a silent raise — the save refuses
/// naming both versions (an XMP write asks 1.4).
#[test]
fn set_version_caps_a_later_requirement() {
    let (v13, v14) = (
        Version { major: 1, minor: 3 },
        Version { major: 1, minor: 4 },
    );
    let mut doc = open(&two_pages(&[]));
    doc.set_version(v13).unwrap();
    doc.batch(|batch| {
        batch.require_version(v14);
        Ok(())
    })
    .unwrap();
    let error = doc.save(&SaveOptions::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    let text = error.to_string();
    assert!(text.contains("1.4") && text.contains("1.3"), "{text}");
}

/// `set_version` replaces a requirement recorded before it, gives the new `version()` at once
/// although no object changed, and caps the layout floor: a source with an xref stream is saved
/// with a classic table, an explicit compact layout refuses naming 1.5 and the cap.
#[test]
fn set_version_replaces_requirements_and_caps_the_layout() {
    let (v14, v17) = (
        Version { major: 1, minor: 4 },
        Version { major: 1, minor: 7 },
    );
    let compact = SaveOptions {
        layout: Layout::Compact,
        ..SaveOptions::default()
    };
    let source = open(&two_pages(&[])).save(&compact).unwrap().bytes;
    let mut doc = open(source.as_ref());
    assert!(doc.catalog().get(b"Version").is_none());
    doc.require_version(v17);
    doc.set_version(v14).unwrap();
    assert_eq!(doc.version(), v14);
    let saved = doc.save(&SaveOptions::default()).unwrap().bytes;
    let bytes = saved.as_ref();
    assert!(bytes.starts_with(b"%PDF-1.4\n"));
    assert!(bytes.windows(5).any(|window| window == b"\nxref"));
    assert!(
        !bytes
            .windows(10)
            .any(|window| window == b"/Type/XRef" || window == b"/Type /XRe")
    );
    assert_eq!(open(bytes).version(), v14);
    let error = doc.save(&compact).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    let text = error.to_string();
    assert!(text.contains("1.5") && text.contains("1.4"), "{text}");
}

/// The written document opens with the same edits (a full write; appending — a product test).
#[test]
fn saved_document_has_the_edits() {
    let mut doc = open(&two_pages(&[]));
    let contents = doc
        .add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(b"0 g 1 1 5 5 re f".to_vec())),
        })
        .unwrap();
    doc.batch(|batch| {
        batch.edit(id(3), |put| {
            if let Put::Object(Object::Dict(dict)) = put {
                dict.insert(Name::new("Contents"), Object::Ref(contents));
                dict.insert(Name::new("MediaBox"), rect([0, 0, 300, 300]));
            }
            Ok(())
        })
    })
    .unwrap();
    for options in [
        SaveOptions::default(),
        SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        },
    ] {
        let saved = doc.save(&options).unwrap();
        let reopened = open(saved.bytes.as_ref());
        assert_eq!(reopened.page_count(), 2);
        let page = reopened.page(1).unwrap().unwrap();
        assert_eq!(page.media_box(), doc.page(1).unwrap().unwrap().media_box());
        assert_eq!(page.contents().unwrap().value[0].id(), Some(contents));
        assert_eq!(dict_of(&reopened, 3), dict_of(&doc, 3));
    }
}

/// An edit and a save copy a stream with `/F` as an untouched object, byte for byte, though its
/// external file reads (ISO 32000-2, 7.3.8.2; engine principle 1); the file's data are never
/// embedded.
#[test]
fn save_copies_an_external_stream() {
    let folder = std::env::temp_dir().join(format!(
        "save_copies_an_external_stream-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    let data = b"0 0 0 1 k 1 1 5 5 re f % the data of the external file";
    std::fs::write(folder.join("d.bin"), data).unwrap();
    let external = stream("/F (d.bin)", "junk bytes between stream and endstream");
    let bytes = two_pages(&[(4, &external)]);
    let mut doc = open(&bytes);
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
    let mut read = Vec::new();
    let page = doc.page(1).unwrap().unwrap();
    let part = page.contents().unwrap().value.remove(0);
    let stream_of = part.stream().unwrap().clone();
    doc.decode(
        &stream_of,
        usize::MAX,
        &mut ifpdf_model::filter::Work::new(usize::MAX),
        |b| read.extend_from_slice(b),
    )
    .unwrap();
    assert_eq!(read, data);
    set(&mut doc, 8, "Title", Object::Str(b"t".to_vec())).unwrap();
    let saved = doc.save(&SaveOptions::default()).unwrap().bytes;
    let object = |bytes: &[u8]| {
        let from = bytes
            .windows(8)
            .position(|w| w == b"4 0 obj\n")
            .expect("object 4");
        let len = bytes[from..]
            .windows(9)
            .position(|w| w == b"endstream")
            .expect("its end");
        bytes[from..from + len].to_vec()
    };
    assert_eq!(object(saved.as_ref()), object(&bytes));
    assert!(!saved.as_ref().windows(data.len()).any(|w| w == data));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Removes a test's temporary folder when the test ends, also when an assertion fails
/// first.
struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A page's `/Resources` by the chain 20 -> 21: an added resource lands beside the resources at
/// the chain's end, as with `/Resources 21 0 R` (it refused before); the chain objects stay as
/// they are. F4: a chain that loops refuses with the loop text.
#[test]
fn an_edit_through_chained_resources_reads_the_end() {
    let page = "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources 20 0 R >>";
    let resources = "<< /Font << /F0 9 0 R >> >>";
    let added = |more: &[(u32, &str)]| {
        let mut doc = open(&two_pages(more));
        let names = doc
            .edit_pages(|edit| {
                let name = edit.add_resource(
                    1,
                    ifpdf_model::Category::Font,
                    Object::Ref(id(99)),
                    None,
                    &std::collections::BTreeSet::new(),
                )?;
                let fonts = edit.resources(1)?.get(b"Font").cloned();
                Ok((name, fonts))
            })
            .map_err(|error| error.message);
        (doc, names)
    };
    let (doc, chained) = added(&[(3, page), (20, "21 0 R"), (21, resources)]);
    let twin = page.replace("20 0 R", "21 0 R");
    let (_, direct) = added(&[(3, &twin), (21, resources)]);
    assert!(chained.is_ok(), "{chained:?}");
    assert_eq!(chained, direct);
    let body = |number| {
        doc.get(id(number))
            .unwrap()
            .map(|parsed| parsed.body.clone())
    };
    assert_eq!(body(20), Some(Body::Object(Object::Ref(id(21)))));
    let (_, looped) = added(&[(3, page), (20, "21 0 R"), (21, "20 0 R")]);
    assert_eq!(
        looped.unwrap_err(),
        "/Resources refers to a reference chain that loops at object 20 0"
    );
}

/// The reads of one `PageEdit` share one chain memo, and every write through the batch empties
/// it: after the chain 20 -> 21 is turned to 20 -> 22, the next read of the page's `/Resources`
/// gives the new end, not the one walked before.
#[test]
fn a_write_in_a_page_edit_forgets_the_chains_walked() {
    let page = "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources 20 0 R >>";
    let mut doc = open(&two_pages(&[
        (3, page),
        (20, "21 0 R"),
        (21, "<< /Font << /F0 9 0 R >> >>"),
        (22, "<< /Font << /F1 9 0 R >> >>"),
    ]));
    let fonts = doc
        .edit_pages(|edit| {
            let font = |dict: Dict| dict.get(b"Font").cloned();
            let before = font(edit.resources(1)?);
            let again = font(edit.resources(1)?);
            edit.batch().put(id(20), Put::Object(Object::Ref(id(22))))?;
            let after = font(edit.resources(1)?);
            Ok((before, again, after))
        })
        .unwrap();
    let fonts_of = |text: &str| {
        let mut dict = Dict::default();
        dict.insert(Name::new(text), Object::Ref(id(9)));
        Some(Object::Dict(dict))
    };
    assert_eq!(fonts.0, fonts_of("F0"));
    assert_eq!(fonts.1, fonts_of("F0"));
    assert_eq!(fonts.2, fonts_of("F1"));
}

/// A `/Subtype` by reference is the name (ISO 32000-2 §7.3.10): a page removed with such a widget
/// gives the warning.
#[test]
fn a_removed_page_knows_a_widget_by_reference() {
    let mut doc = open(&two_pages(&[
        (3, "<< /Type /Page /Parent 2 0 R /Annots [9 0 R] >>"),
        (9, "<< /Type /Annot /Subtype 10 0 R /Rect [0 0 1 1] >>"),
        (10, "11 0 R"),
        (11, "/Widget"),
    ]));
    let removed = doc.remove_pages(&[1]).unwrap();
    let codes: Vec<&str> = removed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["edit.page_widgets"]);
}
