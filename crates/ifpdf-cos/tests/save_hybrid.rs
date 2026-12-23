//! A hybrid in all kinds of the full write: the hidden compressed object of `/XRefStm` is carried
//! over. The appending of a hybrid is the product test
//! `pdfe-incremental/tests/save_incremental.rs` (the test is cut into two).
use std::collections::BTreeSet;

use ifpdf_cos::testing::compare::roundtrip;
use ifpdf_cos::testing::{Builder, RED, Row, object_stream};
use ifpdf_cos::{Bytes, File, Layout, Limits, ObjId, SaveOptions, SectionKind};

/// A hybrid: a table 0–5 and `/XRefStm` with a hidden compressed object 6 in `/ObjStm` 5.
fn hybrid() -> Vec<u8> {
    let mut builder = Builder::new("1.5");
    let mut rows = builder.base(RED);
    let container = builder.obj(5, 0, &object_stream(&[(6, b"<< /Hidden true >>")]));
    rows.push((5, Row::At(container, 0)));
    let hidden = builder.stream(7, &[(6, Row::Packed(5, 0))], "/Size 8", true);
    let table = builder.table(&rows, &format!("/Size 8 /Root 1 0 R /XRefStm {hidden}"));
    builder.startxref(table);
    builder.0
}

#[test]
fn hybrid_in_every_full_kind() {
    let bytes = hybrid();
    let input = File::open(Bytes::from(bytes.clone()), &Limits::default()).unwrap();
    assert!(matches!(
        input.index().revisions[0].kind,
        SectionKind::Hybrid { .. }
    ));
    let hidden = ObjId::new(6, 0);
    let expected = input.get(hidden).unwrap().unwrap().body.clone();
    let full = |layout| SaveOptions {
        layout,
        ..SaveOptions::default()
    };
    for options in [
        full(Layout::Classic),
        full(Layout::Compact),
        full(Layout::Auto),
    ] {
        let done = roundtrip(&bytes, &options, &BTreeSet::new(), |_| Ok(()))
            .unwrap_or_else(|failure| panic!("{options:?}: {failure:?}"));
        assert_eq!(
            done.output.get(hidden).unwrap().unwrap().body,
            expected,
            "{options:?}"
        );
    }
}
