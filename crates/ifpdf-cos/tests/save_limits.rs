//! Bombs and limits of writing: the own output always opens with the same limits. The time
//! measurements on 10⁶ objects are the stand `save_stand --bombs` (release). The limits of
//! appending belong to the product: `pdfe-incremental/tests/save_limits.rs`.
//!
use std::collections::BTreeSet;

mod cpu_time;

use ifpdf_cos::testing::compare::{Failure, roundtrip_with};
use ifpdf_cos::testing::{Builder, RED, Row};
use ifpdf_cos::{
    Bytes, Dict, ErrorKind, Layout, Limits, ObjId, Object, Put, SaveOptions, Store, StreamData,
    Version,
};

fn full() -> SaveOptions {
    SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    }
}

fn base(trailer: &str, extra: impl FnOnce(&mut Builder, &mut Vec<(u32, Row)>)) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    extra(&mut builder, &mut rows);
    let xref = builder.table(&rows, trailer);
    builder.startxref(xref);
    builder.0
}

fn refusal(
    bytes: &[u8],
    limits: &Limits,
    options: &SaveOptions,
    edit: impl FnOnce(&mut Store) -> Result<(), ifpdf_cos::Error>,
) -> ifpdf_cos::Error {
    match roundtrip_with(bytes, limits, options, &BTreeSet::new(), edit) {
        Err(Failure::Save(error)) => error,
        other => panic!("expected a write refusal, not {:?}", other.map(|_| ())),
    }
}

#[test]
fn hostile_size_is_a_limit_without_a_table() {
    // /Size 4·10⁹ with a couple of objects: the full write is Limit, the table is not built.
    let bytes = base("/Size 4000000000 /Root 1 0 R", |_, _| {});
    // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
    // also measures the load of the machine. The write runs on the calling thread.
    //
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, error) =
            cpu_time::spent(|| refusal(&bytes, &Limits::default(), &full(), |_| Ok(())));
        last = Some(error);
        spent
    });
    let error = last.expect("cpu_time::least takes at least one sample");
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(elapsed.as_secs() < 5);
    // A table 0 51 with /Size 10⁶: the number of a new object is 51, the full write is Limit.
    let bytes = base("/Size 1000000 /Root 1 0 R", |builder, rows| {
        for number in 5..51 {
            let at = builder.obj(number, 0, b"null");
            rows.push((number, Row::At(at, 0)));
        }
    });
    let error = refusal(&bytes, &Limits::default(), &full(), |store| {
        assert_eq!(store.add(Put::Object(Object::Null))?, ObjId::new(51, 0));
        Ok(())
    });
    assert_eq!(error.kind, ErrorKind::Limit);
}

#[test]
fn output_above_file_bytes_is_a_limit() {
    let bytes = base("/Size 5 /Root 1 0 R", |_, _| {});
    let limits = Limits {
        file_bytes: bytes.len() + 1_000,
        ..Limits::default()
    };
    // Without compression: the data is written as is.
    let plain = SaveOptions {
        compress: false,
        ..full()
    };
    let error = refusal(&bytes, &limits, &plain, |store| {
        store.add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(vec![b' '; 900])),
        })?;
        Ok(())
    });
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(error.message.contains("output"), "{error}");
}

#[test]
fn long_reference_chain_is_stripped_without_recursion() {
    // A chain of references 1 → 2 → … → N: the R10 traversal and the write are without recursion
    // over references.
    const COUNT: u32 = 200_000;
    let limits = Limits {
        entries: 2 * COUNT as usize,
        ..Limits::default()
    };
    let mut store = Store::new(Version { major: 1, minor: 7 }, &limits);
    for number in 1..=COUNT {
        let next = if number < COUNT {
            Object::Array(vec![Object::Ref(ObjId::new(number + 1, 0))])
        } else {
            Object::Null
        };
        store.add(Put::Object(next)).unwrap();
    }
    let lost = store.add(Put::Object(Object::Bool(true))).unwrap();
    store
        .set_trailer(
            ifpdf_cos::Name::new("Root"),
            Some(Object::Ref(ObjId::new(1, 0))),
        )
        .unwrap();
    let saved = store
        .save(&SaveOptions {
            layout: Layout::Classic,
            strip_unreachable: true,
            verify: false,
            compress: false,
        })
        .unwrap();
    assert_eq!(saved.summary.dropped.unreachable, 1);
    assert_eq!(saved.summary.rewritten, COUNT as usize);
    let output = ifpdf_cos::File::open(saved.bytes, &limits).unwrap();
    assert!(output.get(lost).unwrap().is_none());
}
