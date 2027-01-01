//! The open view rebuild decision (R3): what touches the view and what does not.
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_cos::{Bytes, Dict, Error, ErrorKind, Limits, Name, ObjId, Object, Put, Store};

use crate::Document;

/// Catalog 1, root 2, pages 3 and 5 (5 has a MediaBox by reference 9), content 4, font dictionary 7
/// (open does not read it), `/Info` 8.
fn doc() -> Document {
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let bodies: [(u32, &str); 9] = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] /MediaBox [0 0 200 100] /Resources << >> >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>"),
        (4, "<< /Length 0 >>\nstream\n\nendstream"),
        (
            5,
            "<< /Type /Page /Parent 2 0 R /MediaBox 9 0 R /Contents 4 0 R >>",
        ),
        (6, "null"),
        (7, "<< /F1 1 0 R >>"),
        (8, "<< /Producer (pdfe) >>"),
        (9, "[0 0 300 200]"),
    ];
    for (number, body) in bodies {
        let at = builder.obj(number, 0, body.as_bytes());
        rows.push((number, Row::At(at, 0)));
    }
    let xref = builder.table(&rows, "/Size 10 /Root 1 0 R /Info 8 0 R");
    builder.startxref(xref);
    Document::open(Bytes::from(builder.0), &Limits::default()).unwrap()
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// Whether the edit `f` touches the open view; the edit is rolled back.
fn affects(f: impl FnOnce(&mut Store)) -> bool {
    let mut doc = doc();
    let txn = doc.store.begin().unwrap();
    f(&mut doc.store);
    let affected = doc.affected(&txn);
    doc.store.rollback(txn);
    affected
}

fn set(store: &mut Store, number: u32, key: &str, value: Object) {
    store
        .edit(id(number), |put| {
            if let Put::Object(Object::Dict(dict)) = put {
                dict.insert(Name::new(key), value);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn page_content_edits_keep_the_view() {
    assert!(!affects(|store| set(
        store,
        3,
        "Contents",
        Object::Ref(id(6))
    )));
    assert!(!affects(|store| set(
        store,
        3,
        "Annots",
        Object::Array(Vec::new())
    )));
    // An edit without changes of tree keys.
    assert!(!affects(|store| store.edit(id(5), |_| Ok(())).unwrap()));
    // An object that open did not read, and a new object.
    assert!(!affects(|store| set(store, 7, "F2", Object::Null)));
    assert!(!affects(|store| {
        store.add(Put::Object(Object::Int(1))).unwrap();
    }));
    assert!(!affects(|store| store.free(id(6)).unwrap()));
}

/// Two transactions inside [`Document::all_or_nothing`] change one object, then an error: the
/// value of before the first, the next free number and the page count are back.
#[test]
fn error_after_two_commits_takes_both_back() {
    let mut doc = doc();
    let info = |doc: &Document| doc.get(id(8)).unwrap().unwrap().body.clone();
    let (before, next, pages) = (info(&doc), doc.store().next_id(), doc.page_count());
    let result: Result<(), Error> = doc.all_or_nothing(|doc| {
        for n in 1..=2 {
            doc.batch(|batch| {
                batch.put(id(8), Put::Object(Object::Dict(Dict::default())))?;
                batch.add(Put::Object(Object::Int(n)))?;
                Ok(())
            })?;
        }
        // The view changes too: one page is left.
        doc.edit(id(2), |put| {
            if let Put::Object(Object::Dict(dict)) = put {
                dict.insert(Name::new("Kids"), Object::Array(vec![Object::Ref(id(3))]));
                dict.insert(Name::new("Count"), Object::Int(1));
            }
            Ok(())
        })?;
        assert_eq!(doc.page_count(), 1);
        Err(Error::new(ErrorKind::Unsupported, "stop"))
    });
    assert_eq!(result.unwrap_err().message, "stop");
    assert_eq!(info(&doc), before);
    assert_eq!(doc.store().next_id(), next);
    assert_eq!(doc.page_count(), pages);
    assert_eq!(doc.store().changed().count(), 0);
}

/// [`Document::all_or_nothing`] puts back the view and the version of its start: after an edit of
/// the version alone, on a file without `/Version`, then one that a page leaves too; and a call
/// inside another one is taken back alone, or with it.
#[test]
fn view_and_version_come_back() {
    let stop = || Error::new(ErrorKind::Unsupported, "stop");
    let seen = |doc: &Document| {
        let boxes: Vec<_> = (1..=doc.page_count())
            .map(|number| {
                let page = doc.page(number).unwrap().unwrap();
                page.effective(crate::BoxKind::Media).unwrap().value
            })
            .collect();
        let warnings = doc.warnings().to_vec();
        format!("{boxes:?} {warnings:?} {:?}", doc.version())
    };
    let v14 = ifpdf_cos::Version { major: 1, minor: 4 };
    let mut doc = doc();
    let source = seen(&doc);
    let result: Result<(), Error> = doc.all_or_nothing(|doc| {
        doc.set_version(v14)?;
        assert_eq!(doc.version(), v14);
        Err(stop())
    });
    assert!(result.is_err());
    assert_eq!(seen(&doc), source);
    for inner_kept in [false, true] {
        let result: Result<(), Error> = doc.all_or_nothing(|doc| {
            doc.set_version(v14)?;
            let between = seen(doc);
            let inner: Result<(), Error> = doc.all_or_nothing(|doc| {
                doc.keep_pages(&[2])?;
                assert_eq!(doc.page_count(), 1);
                if inner_kept { Ok(()) } else { Err(stop()) }
            });
            assert_eq!(inner.is_ok(), inner_kept);
            assert_eq!(seen(doc) == between, !inner_kept);
            Err(stop())
        });
        assert!(result.is_err());
        assert_eq!(seen(&doc), source);
    }
}

#[test]
fn view_edits_rebuild() {
    // A tree key at a page and at a node.
    assert!(affects(|store| set(store, 3, "Rotate", Object::Int(90))));
    assert!(affects(|store| set(store, 2, "Rotate", Object::Int(90))));
    // The page is freed.
    assert!(affects(|store| store.free(id(3)).unwrap()));
    // The catalog, /Info, an object by reference from a box — any edit.
    assert!(affects(|store| set(store, 1, "Lang", Object::Null)));
    assert!(affects(|store| set(store, 8, "Title", Object::Null)));
    assert!(affects(|store| {
        store
            .put(id(9), Put::Object(Object::Array(Vec::new())))
            .unwrap();
    }));
    // The trailer — any edit.
    assert!(affects(|store| {
        store
            .set_trailer(Name::new("Custom"), Some(Object::Int(1)))
            .unwrap();
    }));
    // A new dictionary in place of a page with the same /Type but without /Parent.
    assert!(affects(|store| {
        let page =
            Dict::from_pairs(vec![(Name::new("Type"), Object::Name(Name::new("Page")))]).unwrap();
        store.put(id(3), Put::Object(Object::Dict(page))).unwrap();
    }));
}
