//! Inherited values and lost pages on a deep page tree: the work is the sum of the pages and the
//! nodes, not their product.
use ifpdf_cos::{Name, Object, Put};

use crate::steps::{NODE, PAGE, deep, id, of, open};
use crate::{Body, BoxKind, Document, PageEdit};

const ROOT: &str = "/MediaBox [0 0 9 9] /CropBox [0 0 8 8] /Rotate 90 /Resources << /Root 1 >>";

/// The pages for a linearized file, and the write of each page's `/CropBox`.
#[test]
fn the_holder_of_an_inherited_value_is_found_once() {
    let mut doc = open(&deep((1_000, 1_000), [ROOT, "", ""], &[]));
    let (linear, pages, _) = of(|| crate::linear::pages(&doc));
    assert!(
        linear
            .expect("the pages")
            .pages
            .iter()
            .all(|page| page.inherited.len() == 4)
    );
    let edits: Vec<_> = (1..=doc.page_count())
        .map(|page| (page, BoxKind::Crop, None))
        .collect();
    let (edited, boxes, _) = of(|| doc.set_boxes(&edits));
    edited.expect("the boxes are written");
    eprintln!("T2 linear: walked {pages}; set_boxes: walked {boxes}");
    assert!(pages <= 20_000, "{pages}");
    assert!(boxes <= 10_000, "{boxes}");
}

/// In one transaction the resources of each page are asked for and its dictionary is written: no
/// write makes the next page walk the nodes again.
#[test]
fn a_write_does_not_forget_the_holders() {
    let extra = [(9, "10 0 R"), (10, "null")];
    let mut doc = open(&deep((100, 100), [ROOT, "/Resources 9 0 R", ""], &extra));
    let (edited, walked, _) = of(|| {
        doc.edit_pages(|edit| {
            for page in 1..=edit.page_count() {
                assert_eq!(keys(edit, page), "Root");
                write(edit, PAGE + page as u32 - 1, "Mark", Object::Int(1));
            }
            Ok(())
        })
    });
    edited.expect("the edit");
    eprintln!("T2 transaction: walked {walked}");
    assert!(walked <= 2_000, "{walked}");
}

/// The names of the resources of `page` in the transaction.
fn keys(edit: &PageEdit<'_>, page: usize) -> String {
    let dict = edit.resources(page).expect("the resources");
    let keys = dict.iter();
    keys.map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned())
        .collect()
}

/// Write `key` of the dictionary of object `number`.
fn write(edit: &mut PageEdit<'_>, number: u32, key: &str, value: Object) {
    let batch = edit.batch();
    let edited = batch.edit(id(number), |put| {
        if let Put::Object(Object::Dict(dict)) = put {
            dict.insert(Name::new(key), value);
        }
        Ok(())
    });
    edited.expect("the write");
}

/// The value of object `number`.
fn value(doc: &Document, number: u32) -> Object {
    match &doc
        .get(id(number))
        .expect("it reads")
        .expect("an object")
        .body
    {
        Body::Object(value) => value.clone(),
        Body::Stream(_) => panic!("a stream"),
    }
}

/// An object that the nodes lead to, edited in the transaction, changes the answer at once; the
/// pages 1 and 2 ask, the object `edited` gets a dictionary, page 2 asks again. The node above the
/// pages has the entry `last`, page 1 the entry `first`.
fn seen_after_an_edit(extra: &[(u32, &str)], [entry, last]: [&str; 2], first: &str, edited: u32) {
    let mut extra = extra.to_vec();
    extra.push((7, "<< /New 1 >>"));
    let mut bodies = deep((3, 2), [ROOT, entry, ""], &extra);
    for (number, body) in &mut bodies {
        if *number == NODE + 2 {
            *body = body.replace(entry, last);
        }
        if *number == PAGE {
            *body = body.replace(">>", &format!("{first} >>"));
        }
    }
    let mut doc = open(&bodies);
    let new = value(&doc, 7);
    let done = doc.edit_pages(|edit| {
        assert_eq!(keys(edit, 1), "Root");
        assert_eq!(keys(edit, 2), "Root");
        edit.batch().put(id(edited), Put::Object(new))?;
        assert_eq!(keys(edit, 2), "New", "{entry}, object {edited}");
        Ok(())
    });
    done.expect("the edit");
}

#[test]
fn an_edit_of_a_judged_object_is_seen_in_its_transaction() {
    let (of_8, of_9) = ("/Resources 8 0 R", "/Resources 9 0 R");
    seen_after_an_edit(&[(9, "null")], [of_9, of_9], "", 9);
    // The chain 8, 9, 10 that the first page walked itself: its middle object is one of it.
    let chain = [(8, "9 0 R"), (9, "10 0 R"), (10, "null")];
    for edited in [8, 9, 10] {
        seen_after_an_edit(&chain, [of_8, of_8], of_8, edited);
    }
    // Object 9 is met first by another generation, which gives no object and no chain.
    let chain = [(9, "10 0 R"), (10, "null")];
    seen_after_an_edit(&chain, [of_9, "/Resources 9 1 R"], "", 10);
}

/// A write to a node whose entry is null leaves the value from above.
#[test]
fn a_write_to_a_node_leaves_the_value_from_above() {
    let mut doc = open(&deep(
        (3, 2),
        [ROOT, "/Resources 9 0 R", ""],
        &[(9, "null")],
    ));
    let done = doc.edit_pages(|edit| {
        assert_eq!(keys(edit, 1), "Root");
        write(edit, NODE + 2, "Mark", Object::Int(1));
        assert_eq!(keys(edit, 1), "Root");
        assert_eq!(keys(edit, 2), "Root");
        Ok(())
    });
    done.expect("the edit");
}

/// The entry `key` of object `number` as it is written.
fn entry(doc: &Document, number: u32, key: &[u8]) -> Object {
    let dict = value(doc, number);
    let value = dict.as_dict().and_then(|dict| dict.get(key)).cloned();
    value.expect("the entry")
}

/// The pages that leave are added up once from the bottom of the tree.
#[test]
fn lost_pages_are_added_up_once() {
    let mut doc = open(&deep((1_000, 1_000), [ROOT, "", ""], &[]));
    let (kept, walked, _) = of(|| doc.keep_pages(&[1]));
    kept.expect("page 1 stays");
    eprintln!("T3: walked {walked}");
    for node in std::iter::once(2).chain(NODE..NODE + 1_000) {
        assert_eq!(entry(&doc, node, b"Count"), Object::Int(1), "node {node}");
    }
    assert!(walked <= 5_000, "{walked}");
}

/// Two branches of 3 and 4 pages under one node, 2 and 4 of them removed.
#[test]
fn counts_of_two_branches() {
    let node = |parent: u32, count: u32, kids: std::ops::Range<u32>| {
        let kids = crate::steps::refs(kids);
        format!("<< /Type /Pages /Parent {parent} 0 R /Count {count} /Kids [{kids}] >>")
    };
    let mut bodies = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (
            2,
            format!("<< /Type /Pages /Count 8 /Kids [3 0 R 20 0 R] {ROOT} >>"),
        ),
        (3, node(2, 7, 4..6)),
        (4, node(3, 3, 10..13)),
        (5, node(3, 4, 13..17)),
    ];
    for page in 10..17 {
        let parent = if page < 13 { 4 } else { 5 };
        bodies.push((page, format!("<< /Type /Page /Parent {parent} 0 R >>")));
    }
    bodies.push((20, String::from("<< /Type /Page /Parent 2 0 R >>")));
    let mut doc = open(&bodies);
    doc.remove_pages(&[1, 3, 4, 5, 6, 7]).expect("they leave");
    let kids = |number| match entry(&doc, number, b"Kids") {
        Object::Array(items) => items
            .iter()
            .filter_map(Object::as_ref_id)
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    for (number, count, expected) in [
        (2, 2, vec![id(3), id(20)]),
        (3, 1, vec![id(4)]),
        (4, 1, vec![id(11)]),
    ] {
        assert_eq!(
            entry(&doc, number, b"Count"),
            Object::Int(count),
            "{number}"
        );
        assert_eq!(kids(number), expected, "{number}");
    }
}
