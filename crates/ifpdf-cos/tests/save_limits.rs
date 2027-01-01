//! Bombs and limits of writing: the own output always opens with the same limits. The time
//! measurements on 10⁶ objects are the stand `save_stand --bombs` (release). The limits of
//! appending belong to the product: `pdfe-incremental/tests/save_limits.rs`.
//!
use std::collections::BTreeSet;

mod cpu_time;

use ifpdf_cos::testing::compare::{Failure, roundtrip_with};
use ifpdf_cos::testing::spool::Kept;
use ifpdf_cos::testing::{Builder, RED, Row, object_stream};
use ifpdf_cos::{
    Body, Bytes, Dict, Entry, ErrorKind, File, Layout, Limits, ObjId, Object, Put, SaveOptions,
    Store, StreamData, Version,
};

/// 120,000 objects at the default limits.
fn many(compact: bool) -> Vec<u8> {
    const OBJECTS: u32 = 120_000;
    let value = |number: u32| format!("[{number} true]").into_bytes();
    let mut file = Builder::new("1.7");
    let mut rows = file.base(RED);
    let xref = if compact {
        let numbers: Vec<u32> = (5..OBJECTS).collect();
        let mut own = OBJECTS;
        for numbers in numbers.chunks(100) {
            let members: Vec<(u32, Vec<u8>)> = numbers.iter().map(|&n| (n, value(n))).collect();
            let members: Vec<(u32, &[u8])> =
                members.iter().map(|(n, v)| (*n, v.as_slice())).collect();
            for (index, number) in numbers.iter().enumerate() {
                rows.push((*number, Row::Packed(own, index as u16)));
            }
            let at = file.obj(own, 0, &object_stream(&members));
            rows.push((own, Row::At(at, 0)));
            own += 1;
        }
        file.stream(own, &rows, &format!("/Size {} /Root 1 0 R", own + 1), true)
    } else {
        for number in 5..OBJECTS {
            rows.push((number, Row::At(file.obj(number, 0, &value(number)), 0)));
        }
        // Three times the objects, as in ISO 32000-2 itself.
        file.table(&rows, "/Size 360000 /Root 1 0 R")
    };
    file.startxref(xref);
    file.0
}

/// Files of more than 100,000 objects open, take a new object and save at the default limits; so
/// does an extract of a few of their objects, whose `/Size` stays, and the extract saved again.
#[test]
fn more_than_100_000_objects_open_and_save() {
    let limits = Limits::default();
    let open = |bytes: Bytes| Store::from_file(File::open(bytes, &limits).unwrap());
    let strip = SaveOptions {
        strip_unreachable: true,
        ..SaveOptions::default()
    };
    for compact in [false, true] {
        let mut store = open(Bytes::from(many(compact)));
        let added = store.add(Put::Object(Object::Int(42))).unwrap();
        let saved = store.save(&SaveOptions::default()).unwrap();
        let output = File::open(saved.bytes, &limits).unwrap();
        let value = |number: u32| {
            let parsed = output.get(ObjId::new(number, 0)).unwrap().unwrap();
            match &parsed.body {
                Body::Object(Object::Array(items)) => items.first().cloned(),
                Body::Object(object) => Some(object.clone()),
                Body::Stream(_) => None,
            }
        };
        for number in [5, 60_000, 119_999] {
            assert_eq!(value(number), Some(Object::Int(i64::from(number))));
        }
        assert_eq!(value(added.num), Some(Object::Int(42)));

        let mut bytes = store.save(&strip).unwrap().bytes;
        for _ in 0..2 {
            let extract = open(bytes);
            let index = extract.file().unwrap().index();
            let used = |entry: &Entry| matches!(entry, Entry::Direct { .. } | Entry::Packed { .. });
            let live = index.entries.values().filter(|entry| used(entry)).count();
            assert!(live < 10, "{live} objects in the extract");
            if compact {
                // 0, the objects and the xref stream itself.
                assert_eq!(index.entries.len(), live + 2);
            }
            bytes = extract.save(&SaveOptions::default()).unwrap().bytes;
        }
    }
}

/// The writer reckons the index of its own output: what the reader refuses is not handed out even
/// without the check of the output. The raw streams keep their `/Length` objects, which the reader
/// is charged for too.
#[test]
fn output_whose_index_is_above_the_limit_is_refused() {
    let mut file = Builder::new("1.7");
    let mut rows = file.base(RED);
    let members: Vec<(u32, &[u8])> = (5..105).map(|number| (number, &b"3"[..])).collect();
    rows.extend(
        (0u16..)
            .zip(&members)
            .map(|(at, (n, _))| (*n, Row::Packed(105, at))),
    );
    let at = file.obj(105, 0, &object_stream(&members));
    rows.push((105, Row::At(at, 0)));
    for number in 107..117 {
        let length = number - 102;
        let body = format!("<< /Length {length} 0 R >>\nstream\nq Q\nendstream");
        rows.push((number, Row::At(file.obj(number, 0, body.as_bytes()), 0)));
    }
    let xref = file.stream(106, &rows, "/Size 117 /Root 1 0 R", true);
    file.startxref(xref);
    let source = Bytes::from(file.0);
    let charge = |bytes: &Bytes| {
        let file = File::open(bytes.clone(), &Limits::default()).unwrap();
        file.index_charged()
    };
    let save = |index_bytes: usize| {
        let limits = Limits {
            index_bytes,
            ..Limits::default()
        };
        let options = SaveOptions {
            verify: false,
            ..full()
        };
        Store::from_file(File::open(source.clone(), &limits).unwrap()).save(&options)
    };
    let output = save(Limits::default().index_bytes).unwrap().bytes;
    let (packed, classic) = (charge(&source), charge(&output));
    assert!(packed < classic);
    save(classic).unwrap();
    let error = save(classic - 1).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
}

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
            linearized: false,
            dense: false,
        })
        .unwrap();
    assert_eq!(saved.summary.dropped.unreachable, 1);
    assert_eq!(saved.summary.rewritten, COUNT as usize);
    let output = ifpdf_cos::File::open(saved.bytes, &limits).unwrap();
    assert!(output.get(lost).unwrap().is_none());
}

/// A spool that fails ends the save with the message of the system, and no piece follows: a
/// failure of the kind `Interrupted`, which `write_all` would repeat for ever, and a cancel that
/// comes with the second piece.
#[test]
fn a_failing_spool_ends_the_save() {
    use std::io::{Error, ErrorKind as Io};
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut file = Builder::new("1.7");
    let rows = file.base(RED);
    let xref = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(xref);
    let store = Store::from_file(File::open(Bytes::from(file.0), &Limits::default()).unwrap());
    let interrupted = Kept::gated(|_, piece| match piece {
        2 => Err(Error::from(Io::Interrupted)),
        _ => Ok(()),
    });
    let cancel = AtomicBool::new(false);
    let cancelled = Kept::gated(move |_, piece| {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::other("the signal"));
        }
        cancel.store(piece == 2, Ordering::Relaxed);
        Ok(())
    });
    for (spools, offered, text) in [
        (interrupted, 2, Error::from(Io::Interrupted).to_string()),
        (cancelled, 3, "the signal".to_string()),
    ] {
        let error = store.save_to(&SaveOptions::default(), &spools).unwrap_err();
        assert_eq!((error.kind, error.message), (ErrorKind::Output, text));
        let outputs = spools.outputs();
        assert_eq!(outputs.iter().map(Vec::len).collect::<Vec<_>>(), [offered]);
    }
}
