//! The layer of changes (A2): copy on write, numbers, service streams, trailer, rollback log,
//! edit limits.
use super::*;
use crate::testing::{
    Builder, CATALOG, PAGES, RED, Row, flat, lzw_encode, object_stream, page, paint, stream_object,
    zlib,
};
use crate::{ErrorKind, Repair, RepairKind};

fn open(bytes: Vec<u8>) -> File {
    File::open(Bytes::from(bytes), &Limits::default()).unwrap()
}

fn open_with(bytes: Vec<u8>, limits: &Limits) -> File {
    File::open(Bytes::from(bytes), limits).unwrap()
}

/// Catalog 1, tree 2, page 3, content 4 (a stream), dictionary 5.
fn simple() -> Vec<u8> {
    flat(
        "1.7",
        &[
            (1, 0, CATALOG),
            (2, 0, PAGES),
            (3, 0, &page("4 0 R", "")),
            (4, 0, &paint(RED)),
            (5, 0, b"<< /A 1 >>"),
        ],
    )
}

/// Catalog 1 and dictionary 5 are compressed objects of the `/ObjStm` 6; the section is the xref
/// stream 7.
fn packed() -> Vec<u8> {
    let mut builder = Builder::new("1.5");
    let pages = builder.obj(2, 0, PAGES);
    let page = builder.obj(3, 0, &page("4 0 R", ""));
    let content = builder.obj(4, 0, &paint(RED));
    let container = builder.obj(6, 0, &object_stream(&[(1, CATALOG), (5, b"<< /A 1 >>")]));
    let rows = [
        (0, Row::Free(65535)),
        (1, Row::Packed(6, 0)),
        (2, Row::At(pages, 0)),
        (3, Row::At(page, 0)),
        (4, Row::At(content, 0)),
        (5, Row::Packed(6, 1)),
        (6, Row::At(container, 0)),
    ];
    let xref = builder.stream(7, &rows, "/Size 8 /Root 1 0 R", true);
    builder.startxref(xref);
    builder.0
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn object(store: &Store, number: u32) -> Option<Object> {
    store
        .get(id(number))
        .unwrap()
        .map(|parsed| match &parsed.body {
            Body::Object(object) => object.clone(),
            Body::Stream(_) => panic!("stream"),
        })
}

fn kind(result: Result<impl std::fmt::Debug, Error>) -> ErrorKind {
    result.unwrap_err().kind
}

#[test]
fn edit_is_copy_on_write() {
    let mut store = Store::from_file(open(simple()));
    store
        .edit(id(5), |put| {
            let Put::Object(Object::Dict(dict)) = put else {
                panic!()
            };
            dict.insert(Name::new("B"), Object::Int(2));
            Ok(())
        })
        .unwrap();
    let file = store.file().unwrap().get(id(5)).unwrap().unwrap();
    let Body::Object(Object::Dict(before)) = &file.body else {
        panic!()
    };
    assert_eq!(before.len(), 1);
    let Some(Object::Dict(after)) = object(&store, 5) else {
        panic!()
    };
    assert_eq!(after.get(b"B"), Some(&Object::Int(2)));
    assert_eq!(store.changed().collect::<Vec<_>>(), [id(5)]);
    // A repeated get does not copy.
    let first = store.get(id(5)).unwrap().unwrap();
    let second = store.get(id(5)).unwrap().unwrap();
    assert!(Arc::ptr_eq(&first, &second));
}

#[test]
fn put_free_and_liveness() {
    let mut store = Store::from_file(open(simple()));
    // A number not live, a foreign generation, number 0.
    assert_eq!(
        kind(store.put(id(9), Put::Object(Object::Null))),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(store.put(ObjId::new(5, 1), Put::Object(Object::Null))),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(store.put(id(0), Put::Object(Object::Null))),
        ErrorKind::Unsupported
    );
    store.free(id(5)).unwrap();
    assert_eq!(store.get(id(5)).unwrap(), None);
    assert_eq!(
        kind(store.put(id(5), Put::Object(Object::Null))),
        ErrorKind::Unsupported
    );
    assert_eq!(kind(store.free(id(5))), ErrorKind::Unsupported);
    assert_eq!(kind(store.edit(id(5), |_| Ok(()))), ErrorKind::Unsupported);
    // A number free in the source.
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    rows.push((5, Row::Free(3)));
    let xref = builder.table(&rows, "/Size 6 /Root 1 0 R");
    builder.startxref(xref);
    let mut store = Store::from_file(open(builder.0));
    assert_eq!(
        kind(store.put(ObjId::new(5, 3), Put::Object(Object::Null))),
        ErrorKind::Unsupported
    );
    assert_eq!(store.add(Put::Object(Object::Null)).unwrap(), id(6));
}

#[test]
fn failed_edit_changes_nothing() {
    let mut store = Store::from_file(open(simple()));
    let error = store
        .edit(id(5), |put| {
            *put = Put::Object(Object::Int(1));
            Err(malformed("отказ правки"))
        })
        .unwrap_err();
    assert_eq!(error.message, "отказ правки");
    assert_eq!(store.changed().count(), 0);
    assert_eq!(
        object(&store, 5),
        store
            .file()
            .unwrap()
            .get(id(5))
            .unwrap()
            .map(|parsed| match &parsed.body {
                Body::Object(object) => object.clone(),
                Body::Stream(_) => panic!(),
            })
    );
}

#[test]
fn service_streams_are_not_editable() {
    let mut store = Store::from_file(open(packed()));
    for number in [6, 7] {
        assert_eq!(
            kind(store.put(id(number), Put::Object(Object::Null))),
            ErrorKind::Unsupported
        );
        assert_eq!(
            kind(store.edit(id(number), |_| Ok(()))),
            ErrorKind::Unsupported
        );
        assert_eq!(kind(store.free(id(number))), ErrorKind::Unsupported);
    }
    // Compressed objects are live and are edited.
    store.put(id(5), Put::Object(Object::Int(5))).unwrap();
    assert_eq!(object(&store, 5), Some(Object::Int(5)));
    assert_eq!(store.offset_of(id(5)), None);
    assert!(store.offset_of(id(1)).is_some());
}

#[test]
fn stream_rules() {
    let mut store = Store::from_file(open(simple()));
    let filtered = Dict::from_pairs(vec![(
        Name::new("Filter"),
        Object::Name(Name::new("FlateDecode")),
    )])
    .unwrap();
    let plain = || StreamData::Plain(Bytes::from(b"0 0 m".to_vec()));
    assert_eq!(
        kind(store.put(
            id(4),
            Put::Stream {
                dict: filtered.clone(),
                data: plain()
            }
        )),
        ErrorKind::Malformed
    );
    let params = Dict::from_pairs(vec![(Name::new("DecodeParms"), Object::Null)]).unwrap();
    assert_eq!(
        kind(store.add(Put::Stream {
            dict: params,
            data: plain()
        })),
        ErrorKind::Malformed
    );
    // `/Length` is the length of the data in memory, as a direct number.
    let stale = Dict::from_pairs(vec![(Name::new("Length"), Object::Ref(id(9)))]).unwrap();
    let added = store
        .add(Put::Stream {
            dict: stale,
            data: plain(),
        })
        .unwrap();
    let parsed = store.get(added).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!()
    };
    assert_eq!(stream.dict.get(b"Length"), Some(&Object::Int(5)));
    assert_eq!(&*stream.data, b"0 0 m");
    // An edit of the source stream dictionary keeps a slice of the source; a change of /Filter is a
    // refusal.
    store
        .edit(id(4), |put| {
            let Put::Stream { dict, data } = put else {
                panic!()
            };
            assert!(matches!(data, StreamData::Encoded(_)));
            dict.insert(Name::new("Extra"), Object::Bool(true));
            Ok(())
        })
        .unwrap();
    let error = store.edit(id(4), |put| {
        let Put::Stream { dict, .. } = put else {
            panic!()
        };
        dict.insert(Name::new("Filter"), Object::Name(Name::new("FlateDecode")));
        Ok(())
    });
    assert_eq!(kind(error), ErrorKind::Malformed);
    let parsed = store.get(id(4)).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!()
    };
    assert_eq!(stream.dict.get(b"Extra"), Some(&Object::Bool(true)));
    assert_eq!(
        stream.dict.get(b"Length"),
        Some(&Object::Int(stream.data.len() as i64))
    );
    assert!(store.file().unwrap().owns(&stream.data));
    // A change of the data to decoded ones without /Filter is allowed.
    store
        .edit(id(4), |put| {
            let Put::Stream { data, .. } = put else {
                panic!()
            };
            *data = plain();
            Ok(())
        })
        .unwrap();
}

#[test]
fn decode_reads_filters_through_the_store() {
    let mut store = Store::from_file(open(simple()));
    let mut work = Work::new(1 << 20);
    let encoded = crate::testing::zlib(b"1 0 0 rg");
    let dict = Dict::from_pairs(vec![(Name::new("Filter"), Object::Ref(id(5)))]).unwrap();
    store
        .put(id(5), Put::Object(Object::Name(Name::new("FlateDecode"))))
        .unwrap();
    let added = store
        .add(Put::Stream {
            dict,
            data: StreamData::Encoded(Bytes::from(encoded.clone()).slice(0..encoded.len())),
        })
        .unwrap();
    let parsed = store.get(added).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!()
    };
    let mut out = Vec::new();
    store
        .decode(stream, 1 << 20, &mut work, |block| {
            out.extend_from_slice(block)
        })
        .unwrap();
    assert_eq!(out, b"1 0 0 rg");
}

/// The values a chain reads are charged by their items, each time, above the free ones. Catches: a
/// value, a direct one or a refused target not counted, the room asked for only after the parse, a
/// counter that keeps a rest after the refusal, the refusal of `/F` told as another one, and
/// ordinary chains charged.
#[test]
fn chain_values_are_charged_by_their_items() {
    let pairs: String = (0..1_000).map(|k| format!("/K{k} 1 ")).collect();
    let heavy = format!("<< {pairs}>>").into_bytes();
    let hex = |entries: &str| stream_object(b"41>", entries);
    let plain = (0..4).fold(b"1 0 0 rg".to_vec(), |data, _| {
        lzw_encode(&data, true, 0).bytes
    });
    let distinct = (20..40)
        .map(|num| format!("{num} 0 R "))
        .collect::<String>();
    let mut objects: Vec<(u32, Vec<u8>)> = vec![
        (1, CATALOG.to_vec()),
        (2, PAGES.to_vec()),
        (3, page("4 0 R", "")),
        (4, paint(RED)),
        (5, heavy.clone()),
        (6, hex("/Filter /ASCIIHexDecode /DecodeParms 5 0 R")),
        (
            7,
            hex(&format!(
                "/Filter /ASCIIHexDecode /DecodeParms << {pairs}>>"
            )),
        ),
        (8, stream_object(b"", &pairs)),
        (9, hex("/Filter 8 0 R")),
        (
            10,
            hex(&format!(
                "/Filter /ASCIIHexDecode /DecodeParms [{distinct}]"
            )),
        ),
        (11, hex("/F 5 0 R")),
        (
            12,
            stream_object(&plain, "/Filter 13 0 R /DecodeParms 14 0 R"),
        ),
        (13, b"[40 0 R 41 0 R 42 0 R 43 0 R]".to_vec()),
        (14, b"[44 0 R 45 0 R 46 0 R 47 0 R]".to_vec()),
    ];
    objects.extend((15..20).map(|num| (num, b"1".to_vec())));
    objects.extend((20..40).map(|num| (num, heavy.clone())));
    objects.extend((40..44).map(|num| (num, b"/LZWDecode".to_vec())));
    let params = "<< /Predictor 15 0 R /Colors 16 0 R /BitsPerComponent 17 0 R /Columns 18 0 R \
                  /EarlyChange 19 0 R >>";
    objects.extend((44..48).map(|num| (num, params.as_bytes().to_vec())));
    let bodies: Vec<(u32, u16, &[u8])> = (objects.iter())
        .map(|(num, body)| (*num, 0, &body[..]))
        .collect();
    let store = Store::from_file(open(flat("1.7", &bodies)));
    let decode = |num: u32, room: usize| {
        let parsed = store.get(id(num)).unwrap().unwrap();
        let Body::Stream(stream) = &parsed.body else {
            panic!("{num}: no stream")
        };
        let before = store.file().unwrap().parse_count();
        let mut work = Work::new(room);
        let mut out: Vec<u8> = Vec::new();
        let result = store.decode(stream, 1 << 20, &mut work, |block| out.extend(block));
        let parsed = store.file().unwrap().parse_count() - before;
        (result.map(|_| out), work.left(), parsed)
    };
    let refused = |num: u32, room: usize| {
        let (result, left, parsed) = decode(num, room);
        let error = result.expect_err("a limit");
        assert_eq!(error.kind, ErrorKind::Limit, "{num}: {error}");
        assert!(
            error.message.contains("total decompression budget"),
            "{num}: {error}"
        );
        assert_eq!(left, 0, "{num}");
        parsed
    };
    // An empty counter first: nothing is in the cache yet.
    assert_eq!(refused(6, 0), 0, "a value behind a reference is not read");
    let small = 256 * 500;
    for num in [6, 7, 9, 11] {
        refused(num, small);
    }
    assert_eq!(refused(10, small), 1, "the rest of the array is not read");
    // Each time, not only at the parse.
    assert_eq!(refused(6, small), 0);
    let (result, left, _) = decode(12, 1 << 20);
    assert_eq!(result.unwrap(), b"1 0 0 rg");
    let outputs: usize = (0..4)
        .scan(b"1 0 0 rg".to_vec(), |data, _| {
            let len = data.len();
            *data = lzw_encode(data, true, 0).bytes;
            Some(len)
        })
        .sum();
    assert_eq!((1 << 20) - left, outputs, "an ordinary chain");
}

#[test]
fn trailer_keys() {
    let mut store = Store::from_file(open(simple()));
    for key in WRITER_KEYS {
        assert_eq!(
            kind(store.set_trailer(Name::new(key), Some(Object::Int(1)))),
            ErrorKind::Unsupported,
            "{}",
            String::from_utf8_lossy(key)
        );
    }
    assert_eq!(
        kind(store.set_trailer(Name::new("Root"), None)),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(store.set_trailer(Name::new("Root"), Some(Object::Ref(id(9))))),
        ErrorKind::Malformed
    );
    assert_eq!(
        kind(store.set_trailer(Name::new("Root"), Some(Object::Int(1)))),
        ErrorKind::Malformed
    );
    assert_eq!(
        kind(store.set_trailer(Name::new("Info"), Some(Object::Int(1)))),
        ErrorKind::Malformed
    );
    store
        .set_trailer(Name::new("Root"), Some(Object::Ref(id(5))))
        .unwrap();
    assert_eq!(store.root(), Some(id(5)));
    store
        .set_trailer(Name::new("Info"), Some(Object::Ref(id(5))))
        .unwrap();
    store
        .set_trailer(Name::new("Custom"), Some(Object::Int(7)))
        .unwrap();
    store.set_trailer(Name::new("Info"), None).unwrap();
    let keys = store
        .trailer()
        .iter()
        .map(|(key, _)| key.as_bytes().to_vec())
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [b"Size".to_vec(), b"Root".to_vec(), b"Custom".to_vec()]
    );
    let new = Store::new(Version { major: 1, minor: 7 }, &Limits::default());
    assert_eq!(new.root(), None);
}

#[test]
fn next_number_comes_from_the_sections() {
    // A table 0 51 with /Size 1000000.
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    for number in 5..51 {
        let at = builder.obj(number, 0, b"null");
        rows.push((number, Row::At(at, 0)));
    }
    let xref = builder.table(&rows, "/Size 1000000 /Root 1 0 R");
    builder.startxref(xref);
    let mut store = Store::from_file(open(builder.0));
    assert_eq!(store.add(Put::Object(Object::Null)).unwrap(), id(51));
    assert_eq!(store.add(Put::Object(Object::Null)).unwrap(), id(52));
    // Number 2³² − 2 in the table: the next one would not fit.
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    let at = builder.obj(u32::MAX - 1, 0, b"null");
    rows.push((u32::MAX - 1, Row::At(at, 0)));
    let xref = builder.table(&rows, &format!("/Size {} /Root 1 0 R", u32::MAX));
    builder.startxref(xref);
    let mut store = Store::from_file(open(builder.0));
    assert_eq!(kind(store.add(Put::Object(Object::Null))), ErrorKind::Limit);
    assert_eq!(store.changed().count(), 0);
    // Without a source — from 1.
    let mut new = Store::new(Version { major: 1, minor: 7 }, &Limits::default());
    assert_eq!(new.add(Put::Object(Object::Null)).unwrap(), id(1));
    assert_eq!(new.offset_of(id(1)), None);
}

#[test]
fn journal_rolls_back_and_reports_touched() {
    let mut store = Store::from_file(open(simple()));
    store.put(id(5), Put::Object(Object::Int(50))).unwrap();
    let before_next = store.next;
    let txn = store.begin().unwrap();
    assert_eq!(kind(store.begin()), ErrorKind::Unsupported);
    store.put(id(5), Put::Object(Object::Int(51))).unwrap();
    store.put(id(5), Put::Object(Object::Int(52))).unwrap();
    store.free(id(3)).unwrap();
    let added = store.add(Put::Object(Object::Int(9))).unwrap();
    store
        .set_trailer(Name::new("Custom"), Some(Object::Int(1)))
        .unwrap();
    store.require_version(Version { major: 2, minor: 0 });
    {
        let touched = store.touched(&txn);
        assert!(touched.trailer());
        assert_eq!(touched.numbers().collect::<Vec<_>>(), [3, 5, added.num]);
        assert_eq!(
            touched.before(5).unwrap().map(|parsed| parsed.body.clone()),
            Some(Body::Object(Object::Int(50)))
        );
        assert!(matches!(
            touched.before(3).unwrap().map(|parsed| parsed.body.clone()),
            Some(Body::Object(Object::Dict(_)))
        ));
        assert_eq!(touched.before(added.num).unwrap(), None);
    }
    store.rollback(txn);
    assert_eq!(object(&store, 5), Some(Object::Int(50)));
    assert!(object(&store, 3).is_some());
    assert_eq!(store.get(added).unwrap(), None);
    assert_eq!(store.changed().collect::<Vec<_>>(), [id(5)]);
    assert_eq!(store.trailer().get(b"Custom"), None);
    assert_eq!(store.next, before_next);
    assert_eq!(store.required(), None);
    // A number after a rollback is issued again: the same calls give the same numbers.
    assert_eq!(store.add(Put::Object(Object::Null)).unwrap(), added);
    // Commit resets the log.
    let txn = store.begin().unwrap();
    store.free(id(3)).unwrap();
    store.commit(txn);
    assert_eq!(store.get(id(3)).unwrap(), None);
    let txn = store.begin().unwrap();
    assert_eq!(store.touched(&txn).numbers().count(), 0);
    assert!(!store.touched(&txn).trailer());
    store.rollback(txn);
    assert_eq!(store.get(id(3)).unwrap(), None);
}

#[test]
fn value_limits() {
    let mut store = Store::from_file(open(simple()));
    let mut deep = Object::Int(1);
    for _ in 0..64 {
        deep = Object::Array(vec![deep]);
    }
    store.put(id(5), Put::Object(deep.clone())).unwrap();
    let deeper = Object::Array(vec![deep]);
    assert_eq!(
        kind(store.put(id(5), Put::Object(deeper))),
        ErrorKind::Limit
    );
    let limits = Limits {
        items: 10,
        value_items: 26,
        ..Limits::default()
    };
    let mut store = Store::from_file(open_with(simple(), &limits));
    let row = |count: usize| Object::Array(vec![Object::Int(0); count]);
    store.put(id(5), Put::Object(row(10))).unwrap();
    assert_eq!(
        kind(store.put(id(5), Put::Object(row(11)))),
        ErrorKind::Limit
    );
    store
        .put(
            id(5),
            Put::Object(Object::Array(vec![row(10), row(10), row(3)])),
        )
        .unwrap();
    assert_eq!(
        kind(store.put(
            id(5),
            Put::Object(Object::Array(vec![row(10), row(10), row(4)]))
        )),
        ErrorKind::Limit
    );
    let big = Dict::from_pairs(
        (0..11)
            .map(|index| (Name::new(format!("K{index}")), Object::Null))
            .collect(),
    )
    .unwrap();
    assert_eq!(
        kind(store.put(
            id(4),
            Put::Stream {
                dict: big,
                data: StreamData::Plain(Bytes::from(Vec::new()))
            }
        )),
        ErrorKind::Limit
    );
    // A name with the byte 0 is a call error.
    assert_eq!(
        kind(store.put(id(5), Put::Object(Object::Name(Name::new(&b"a\0"[..]))))),
        ErrorKind::Malformed
    );
    let zero_key = Dict::from_pairs(vec![(Name::new(&b"\0"[..]), Object::Null)]).unwrap();
    assert_eq!(
        kind(store.put(id(5), Put::Object(Object::Dict(zero_key)))),
        ErrorKind::Malformed
    );
    // At most `entries` live ones.
    let limits = Limits {
        entries: 7,
        ..Limits::default()
    };
    let mut store = Store::from_file(open_with(simple(), &limits));
    store.add(Put::Object(Object::Null)).unwrap();
    store.add(Put::Object(Object::Null)).unwrap();
    assert_eq!(kind(store.add(Put::Object(Object::Null))), ErrorKind::Limit);
    store.free(id(5)).unwrap();
    store.add(Put::Object(Object::Null)).unwrap();
}

#[test]
fn edit_memory_budget() {
    let bytes = simple();
    let limits = Limits {
        file_bytes: bytes.len() + 600,
        ..Limits::default()
    };
    let mut store = Store::from_file(open_with(bytes.clone(), &limits));
    // A slice of the source takes no memory: an edit of the stream dictionary passes.
    for round in 0..50 {
        store
            .edit(id(4), |put| {
                let Put::Stream { dict, .. } = put else {
                    panic!()
                };
                dict.insert(Name::new("Round"), Object::Int(round));
                Ok(())
            })
            .unwrap();
    }
    // Decoded data counts.
    let plain = |length: usize| Put::Stream {
        dict: Dict::default(),
        data: StreamData::Plain(Bytes::from(vec![b' '; length])),
    };
    assert_eq!(kind(store.add(plain(bytes.len() + 600))), ErrorKind::Limit);
    let added = store.add(plain(bytes.len())).unwrap();
    // A replacement of the same edit counts the weight once.
    store.put(added, plain(bytes.len())).unwrap();
    store.free(added).unwrap();
    store.add(plain(bytes.len())).unwrap();
}

/// The strings, names and keys of the changes have a bound of their own: `file_bytes`, what the
/// source file can hold and the rooms of transfers. The source's own text, put once, leaves
/// `file_bytes` free, whether it lies in the file or in an object stream.
#[test]
fn text_of_the_changes_has_a_bound() {
    let word = "w".repeat(3000);
    let value = format!("<< /{word} [/{word} ({word})] >>");
    let own = 3 * word.len();
    let direct = flat(
        "1.7",
        &[(1, 0, CATALOG), (2, 0, PAGES), (5, 0, value.as_bytes())],
    );
    // The same value in an object stream that is compressed to less than its text.
    let mut builder = Builder::new("1.5");
    let pages = builder.obj(2, 0, PAGES);
    let directory = format!("1 0 5 {} ", CATALOG.len() + 1);
    let data = [directory.as_bytes(), CATALOG, b"\n", value.as_bytes()].concat();
    let inside = data.len();
    let entries = format!(
        "/Type /ObjStm /N 2 /First {} /Filter /FlateDecode",
        directory.len()
    );
    let container = builder.obj(6, 0, &stream_object(&zlib(&data), &entries));
    let rows = [
        (0, Row::Free(65535)),
        (1, Row::Packed(6, 0)),
        (2, Row::At(pages, 0)),
        (5, Row::Packed(6, 1)),
        (6, Row::At(container, 0)),
    ];
    let xref = builder.stream(7, &rows, "/Size 8 /Root 1 0 R", true);
    builder.startxref(xref);
    let packed = builder.0;

    let string = |length: usize| Put::Object(Object::Str(vec![b'x'; length]));
    for (bytes, inside) in [(direct, 0), (packed, inside)] {
        let limits = Limits {
            file_bytes: 20_000,
            ..Limits::default()
        };
        let long = bytes.len();
        let mut store = Store::from_file(open_with(bytes, &limits));
        assert!(store.file().unwrap().structural_used() >= inside);
        let bound = 20_000 + long + store.file().unwrap().structural_used();
        let same = object(&store, 5).unwrap();
        store.put(id(5), Put::Object(same)).unwrap();
        assert!(bound - own >= 20_000, "the own text leaves file_bytes free");
        assert_eq!(kind(store.add(string(bound - own + 1))), ErrorKind::Limit);
        let added = store.add(string(bound - own)).unwrap();
        // At the bound a string, a name and a key are one byte too many each.
        let one = Name::new("a");
        let mut keyed = Dict::default();
        keyed.insert(one.clone(), Object::Null);
        for more in [
            Object::Str(vec![b'a']),
            Object::Name(one),
            Object::Dict(keyed),
        ] {
            assert_eq!(kind(store.add(Put::Object(more))), ErrorKind::Limit);
        }
        store.add(Put::Object(Object::Int(1))).unwrap();
        // A replaced and a freed value give their text back.
        store.put(id(5), Put::Object(Object::Null)).unwrap();
        store.add(string(own)).unwrap();
        store.free(added).unwrap();
        store.add(string(bound - own)).unwrap();
        assert_eq!(kind(store.add(string(1))), ErrorKind::Limit);
    }
}

/// A room given and text put in a transaction or under a hold go with it, and so do the bytes of a
/// source.
#[test]
fn text_and_rooms_roll_back() {
    let limits = Limits {
        file_bytes: 1000,
        ..Limits::default()
    };
    let string = |length: usize| Put::Object(Object::Str(vec![b'x'; length]));
    let mut store = Store::new(Version { major: 1, minor: 7 }, &limits);
    store.add(string(400)).unwrap();
    let room = store.text_room();
    assert_eq!(room, 400, "a store without a file gives its own text");
    let sources = store.source_bytes();
    for held in [false, true] {
        let txn = match held {
            true => store.hold(),
            false => store.begin(),
        }
        .unwrap();
        store.add_text_room(500);
        store.add_source_bytes(500);
        assert_eq!(store.source_bytes(), sources + 500);
        store.add(string(1100)).unwrap();
        assert_eq!(kind(store.add(string(1))), ErrorKind::Limit);
        match held {
            true => store.undo(txn),
            false => store.rollback(txn),
        }
        assert_eq!((store.text_room(), store.source_bytes()), (room, sources));
        assert_eq!(kind(store.add(string(601))), ErrorKind::Limit);
    }
    store.add(string(600)).unwrap();
}

/// The value of `file_bytes` in force, below the one given, rises by the room of a source up to
/// the one given and falls with a rollback and an undo; the bound of the text counts the room
/// once.
#[test]
fn rooms_raise_the_value_in_force() {
    let string = |length: usize| Put::Object(Object::Str(vec![b'x'; length]));
    let data = |length: usize| Put::Stream {
        dict: Dict::default(),
        data: StreamData::Plain(Bytes::from(vec![b' '; length])),
    };
    let limits = Limits {
        file_bytes: 2000,
        ..Limits::default()
    };
    let mut store = Store::new(Version { major: 1, minor: 7 }, &limits);
    store.opening_bytes = 1000;
    store.set_rooms(0);
    for held in [false, true] {
        assert_eq!(store.limits().file_bytes, 1000);
        assert_eq!(kind(store.add(data(1500))), ErrorKind::Limit);
        let txn = match held {
            true => store.hold(),
            false => store.begin(),
        }
        .unwrap();
        store.add_text_room(700);
        assert_eq!(store.limits().file_bytes, 1700);
        let text = store.add(string(1700)).unwrap();
        assert_eq!(kind(store.add(string(1))), ErrorKind::Limit);
        store.free(text).unwrap();
        store.add_text_room(700);
        assert_eq!(store.limits().file_bytes, 2000);
        store.add(data(1800)).unwrap();
        assert_eq!(kind(store.add(data(300))), ErrorKind::Limit);
        // The key /Length of the stream is 6 bytes of text.
        store.add(string(2400 - 6)).unwrap();
        assert_eq!(kind(store.add(string(1))), ErrorKind::Limit);
        match held {
            true => store.undo(txn),
            false => store.rollback(txn),
        }
    }
    assert_eq!(store.limits().file_bytes, 1000);
}

/// A caller's own document keeps the value as given, and an output longer than the value in force
/// is written and passes the check of the output.
#[test]
fn the_output_has_the_value_as_given() {
    let version = Version { major: 1, minor: 7 };
    let given = Limits {
        file_bytes: 2 << 30,
        ..Limits::default()
    };
    assert_eq!(*Store::new(version, &given).limits(), given);

    let bytes = simple();
    let mut store = Store::from_file(open(bytes.clone()));
    store.opening_bytes = bytes.len() / 2;
    store.set_rooms(0);
    let options = SaveOptions {
        compress: false,
        ..SaveOptions::default()
    };
    let saved = store.save(&options).unwrap();
    assert!(saved.bytes.len() > store.limits().file_bytes);
}

/// A hold in a hold over one number and the trailer. The inner one undone gives the value the
/// outer edit left; released, it leaves the first values to the outer one.
#[test]
fn a_hold_nests_in_a_hold() {
    for inner_kept in [false, true] {
        let mut store = Store::from_file(open(simple()));
        let write = |store: &mut Store, value: i64| {
            store.put(id(5), Put::Object(Object::Int(value))).unwrap();
            store
                .set_trailer(Name::new("Mark"), Some(Object::Int(value)))
                .unwrap();
            store.add(Put::Object(Object::Int(value))).unwrap();
        };
        let read = |store: &Store| {
            let mark = store.trailer().get(b"Mark").cloned();
            (object(store, 5), mark, store.next_id(), store.live())
        };
        let source = read(&store);
        let outer = store.hold().unwrap();
        if !inner_kept {
            write(&mut store, 1);
        }
        let between = read(&store);
        let inner = store.hold().unwrap();
        for value in [2, 3] {
            let txn = store.begin().unwrap();
            assert_eq!(kind(store.hold()), ErrorKind::Unsupported);
            write(&mut store, value);
            store.commit(txn);
        }
        let last = read(&store);
        if inner_kept {
            store.release(inner);
            assert_eq!(read(&store), last);
            store.undo(outer);
            assert_eq!(read(&store), source);
        } else {
            store.undo(inner);
            assert_eq!(read(&store), between);
            store.release(outer);
            assert_eq!(read(&store), between);
        }
    }
}

#[test]
fn editing_works_without_a_value_cache() {
    let limits = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    let mut store = Store::from_file(open_with(simple(), &limits));
    store
        .edit(id(5), |put| {
            *put = Put::Object(Object::Int(3));
            Ok(())
        })
        .unwrap();
    assert_eq!(object(&store, 5), Some(Object::Int(3)));
    assert_eq!(store.file().unwrap().cached_items(), 0);
}

#[test]
fn file_value_bytes_and_length_holders() {
    let data = b"0 0 m 1 1 l S";
    let length = data.len().to_string();
    let stream = |extra: &str| {
        let mut body = format!("<< /Length 6 0 R {extra} >>\nstream\n").into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        body
    };
    let bytes = flat(
        "1.7",
        &[
            (1, 0, CATALOG),
            (2, 0, PAGES),
            (3, 0, &page("[4 0 R 5 0 R]", "")),
            (4, 0, &stream("")),
            (5, 0, &stream("/X 1")),
            (6, 0, length.as_bytes()),
            (7, 0, b"  % comment\n  << /A [1 2] >>  \n "),
        ],
    );
    let file = open(bytes);
    assert_eq!(file.length_holders(id(6)), [id(4), id(5)]);
    assert_eq!(file.length_holders(id(7)), []);
    assert_eq!(file.length_ref(id(4)), Some(id(6)));
    assert_eq!(file.length_ref(id(6)), None);
    assert_eq!(file.length_ref(ObjId::new(4, 1)), None);
    let raw_value = |number| file.raw_value(id(number)).unwrap().unwrap().into_owned();
    assert_eq!(raw_value(7), b"% comment\n  << /A [1 2] >>");
    assert_eq!(raw_value(6), length.as_bytes());
    assert_eq!(raw_value(5), b"<< /Length 6 0 R /X 1 >>");
    assert_eq!(file.raw_value(id(9)).unwrap(), None);
    // A compressed object of an /ObjStm — its bytes, as raw.
    let file = open(packed());
    assert_eq!(file.raw_value(id(5)).unwrap(), file.raw(id(5)).unwrap());
    assert_eq!(
        file.raw_value(id(5)).unwrap().unwrap().as_ref(),
        b"<< /A 1 >>"
    );
}

/// `next_id` is the number of the next `add`, `live` — the live objects: both follow `add` and
/// `free`, a transaction rollback returns them.
#[test]
fn next_id_and_live_follow_add_free_and_rollback() {
    let mut store = Store::from_file(open(simple()));
    assert_eq!(store.live(), 5);
    let next = store.next_id();
    assert_eq!(next, id(6));
    let added = store.add(Put::Object(Object::Int(1))).unwrap();
    assert_eq!(added, next);
    assert_eq!(store.next_id(), id(7));
    assert_eq!(store.live(), 6);
    store.free(id(5)).unwrap();
    assert_eq!(store.live(), 5);
    let txn = store.begin().unwrap();
    let in_txn = store.add(Put::Object(Object::Int(2))).unwrap();
    assert_eq!(in_txn, id(7));
    assert_eq!((store.next_id(), store.live()), (id(8), 6));
    store.rollback(txn);
    assert_eq!((store.next_id(), store.live()), (id(7), 5));
    let empty = Store::new(Version { major: 1, minor: 7 }, &Limits::default());
    assert_eq!((empty.next_id(), empty.live()), (id(1), 0));
}

/// Objects 1–4 of `Builder::base`, 5 with the body `five`, 6–8 `null`, a table with `/Size 9` and
/// the trailer keys `trailer`.
fn sized(five: &[u8], trailer: &str) -> Vec<u8> {
    sized_rows(five, trailer, false)
}

/// [`sized`], with the entry of 5 at offset 0 when `zero` (its body is still in the file).
fn sized_rows(five: &[u8], trailer: &str, zero: bool) -> Vec<u8> {
    sized_as(five, &format!("/Size 9 /Root 1 0 R {trailer}"), zero)
}

/// The same with the whole trailer.
fn sized_as(five: &[u8], trailer: &str, zero: bool) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    for (number, body) in [(5, five), (6, b"null"), (7, b"null"), (8, b"null")] {
        let at = builder.obj(number, 0, body);
        let at = if zero && number == 5 { 0 } else { at };
        rows.push((number, Row::At(at, 0)));
    }
    let xref = builder.table(&rows, trailer);
    builder.startxref(xref);
    builder.0
}

/// The same objects with 5 a member of the `/ObjStm` 6 and the xref stream 8.
fn sized_packed(five: &[u8]) -> Vec<u8> {
    let mut builder = Builder::new("1.5");
    let mut rows = builder.base(RED);
    let container = builder.obj(6, 0, &object_stream(&[(5, five)]));
    let seven = builder.obj(7, 0, b"null");
    rows.extend([
        (5, Row::Packed(6, 0)),
        (6, Row::At(container, 0)),
        (7, Row::At(seven, 0)),
    ]);
    let xref = builder.stream(8, &rows, "/Size 9 /Root 1 0 R", true);
    builder.startxref(xref);
    builder.0
}

/// A new object takes no number the source refers to. Each row reads `next_id()` first and
/// `add` returns that id.
#[test]
fn new_numbers_skip_referenced_ones() {
    let zero = File::open_with(
        Bytes::from(sized_rows(b"<< /Contents 9 0 R >>", "", true)),
        &Limits::default(),
        Repair::only([RepairKind::XrefZero]),
    )
    .unwrap();
    let rows: [(&str, File, u32); 6] = [
        (
            "a body refers to 9",
            open(sized(b"<< /Contents 9 0 R >>", "")),
            10,
        ),
        (
            "the trailer refers to 9",
            open(sized(b"null", "/Info 9 0 R")),
            10,
        ),
        (
            "a packed member refers to 9",
            open(sized_packed(b"<< /X 9 0 R >>")),
            10,
        ),
        (
            "only stream data holds 9 0 R",
            open(sized(b"<< /Length 5 >>\nstream\n9 0 R\nendstream", "")),
            9,
        ),
        (
            "a number beyond next + entries",
            open(sized(b"<< /Foo 4294967294 0 R >>", "")),
            9,
        ),
        ("an offset-0 body found by xref_zero refers to 9", zero, 10),
    ];
    let mut failures = Vec::new();
    for (name, file, want) in rows {
        let mut store = Store::from_file(file);
        let next = store.next_id();
        let added = store.add(Put::Object(Object::Null)).unwrap();
        if next != id(want) || added != next {
            failures.push(format!(
                "{name}: next_id {next:?}, add {added:?}, expected {want}"
            ));
        }
    }
    // The floor is not in the journal: a rollback of the first `add` keeps it.
    let mut store = Store::from_file(open(sized(b"<< /Contents 9 0 R >>", "")));
    let txn = store.begin().unwrap();
    store.add(Put::Object(Object::Null)).unwrap();
    store.rollback(txn);
    if store.next_id() != id(10) {
        failures.push(format!("after a rollback: next_id {:?}", store.next_id()));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A reference beyond the reach moves no number, and no number a new object or a stream of a
/// compact save gets is the target of one: that object would silently become its value.
#[test]
fn no_new_number_is_the_target_of_a_far_reference() {
    let mut store = Store::from_file(open(sized(b"<< /X 150009 0 R >>", "")));
    assert_eq!(store.add(Put::Object(Object::Null)).unwrap(), id(9));

    let compact = SaveOptions {
        layout: crate::Layout::Compact,
        ..SaveOptions::default()
    };
    // The reach of the scan is 3: `next` is 9, so 12 is the last number within it.
    let within = |five: &[u8], size: u32| {
        let store = Store::from_file(open(sized_as(
            five,
            &format!("/Size {size} /Root 1 0 R"),
            false,
        )));
        store.floor.set(floor_scan(&store, 3)).unwrap();
        store
    };
    let refused = |result: Result<ObjId, Error>, number: u32| {
        let error = result.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit);
        assert!(
            error.message.contains(&format!("number {number} ")),
            "{error}"
        );
    };
    let add = |store: &mut Store| store.add(Put::Object(Object::Null));

    // The `/Size` is within the reach. The containers and the xref stream take the numbers after
    // the last object: 13 and 14 for the save before the last `add` that passes, 14 and 15 after.
    let mut store = within(b"<< /X 15 0 R >>", 9);
    for number in 9..=12 {
        assert_eq!(add(&mut store).unwrap(), id(number));
    }
    store.save(&compact).unwrap();
    assert_eq!(add(&mut store).unwrap(), id(13));
    refused(store.save(&compact).map(|_| id(0)), 15);
    assert_eq!(add(&mut store).unwrap(), id(14));
    refused(add(&mut store), 15);

    // The `/Size` is above the reach: the save starts at it and meets the upper reference, `add`
    // starts below it and meets the lower one.
    let mut store = within(b"<< /X 14 0 R /Y 20 0 R >>", 20);
    refused(store.save(&compact).map(|_| id(0)), 20);
    for number in 9..=13 {
        assert_eq!(add(&mut store).unwrap(), id(number));
    }
    refused(add(&mut store), 14);
}

/// An unbounded orphan scan runs to the end of the file from each header (orphans × file size);
/// the bounded one reads each byte of the gap once, and still finds the reference at the end of
/// the region.
///
#[test]
fn floor_scan_of_many_orphans_is_linear() {
    let mut file = Builder::new("1.4");
    let rows = file.base(RED);
    file.0.extend_from_slice(b"1000 0 obj\n");
    for k in 1..4_000 {
        file.0
            .extend_from_slice(format!("%{} 0 obj\n", 1000 + k).as_bytes());
    }
    for _ in 0..4_000 {
        file.0.extend_from_slice(b"[1 2 3] ");
    }
    file.0.extend_from_slice(b"<< /X 9 0 R >>\n");
    let xref = file.table(&rows, "/Size 5 /Root 1 0 R");
    file.startxref(xref);
    let length = file.0.len();
    let store = Store::from_file(open(file.0));
    assert_eq!(store.file.as_ref().unwrap().index().orphans.len(), 4_000);
    let scan = floor_scan(&store, REACH);
    assert_eq!(scan.floor, 10);
    assert!(
        scan.read <= length,
        "the scan read {} bytes of a {length}-byte file",
        scan.read
    );
}
