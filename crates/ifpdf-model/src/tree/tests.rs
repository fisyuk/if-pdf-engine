//! The pinned holder of an entry: all entries of one holder have one `Arc` from the open view
//! build memory, at any `cache_items`.
use std::sync::Arc;

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_cos::{Bytes, Limits, ObjId};

use crate::Document;

mod passed;

/// A shared `/Kids`: N nodes 10…, each with `/Kids 6 0 R`, object 6 has one direct page.
fn shared_kids(n: u32) -> Vec<u8> {
    let kids = (10..10 + n)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, format!("<< /Type /Pages /Kids [{kids}] /Count {n} >>")),
        (
            6,
            "[<< /Type /Page /MediaBox [0 0 1 1] /Junk [0 0 0] >>]".into(),
        ),
    ];
    for node in 10..10 + n {
        bodies.push((
            node,
            "<< /Type /Pages /Parent 2 0 R /Kids 6 0 R /Count 1 >>".to_string(),
        ));
    }
    bodies.sort_by_key(|(number, _)| *number);
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    for (number, body) in &bodies {
        rows.push((
            *number,
            Row::At(builder.obj(*number, 0, body.as_bytes()), 0),
        ));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    builder.startxref(xref);
    builder.0
}

/// Without a cache each `File::get` is a new `Arc`; the N entries with holder 6 are pinned to the
/// same one — from the build memory.
#[test]
fn records_of_one_holder_share_one_arc() {
    const N: u32 = 50;
    let limits = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    let doc = Document::open(Bytes::from(shared_kids(N)), &limits).unwrap();
    let pinned: Vec<_> = doc
        .tree
        .records
        .iter()
        .filter(|record| record.holder == ObjId::new(6, 0))
        .map(|record| record.pinned.as_ref().map(|pinned| pinned.0.clone()))
        .collect();
    assert_eq!(pinned.len(), N as usize);
    let first = pinned.first().cloned().flatten().unwrap();
    for arc in &pinned {
        assert!(arc.as_ref().is_some_and(|arc| Arc::ptr_eq(arc, &first)));
    }
}
