//! The full `Classic` write on small files; the synthetics by §7.5 are in `tests/save_*.rs`.
//!
use super::*;
use crate::error::{ErrorKind, Limits};
use crate::file::File;
use crate::store::{Put, StreamData};
use crate::testing::{Builder, CATALOG, PAGES, RED, Row, flat, object_stream, page, paint};

fn open(bytes: &[u8]) -> File {
    File::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn classic() -> SaveOptions {
    SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    }
}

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

#[test]
fn untouched_file_keeps_bodies_and_numbers() {
    let input = simple();
    let store = Store::from_file(open(&input));
    let saved = store.save(&classic()).unwrap();
    let output = File::open(saved.bytes.clone(), &Limits::default()).unwrap();
    for number in 1..=5 {
        let id = ObjId::new(number, 0);
        assert_eq!(
            output.raw(id).unwrap(),
            store.file().unwrap().raw(id).unwrap()
        );
    }
    assert_eq!(output.index().size, 6);
    assert_eq!(saved.summary.raw, 5);
    assert_eq!(saved.summary.rewritten, 0);
    assert!(saved.warnings.is_empty(), "{:?}", saved.warnings);
    assert!(saved.bytes.starts_with(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n"));
    // /ID: without /ID in the input both parts are equal.
    let Some(Object::Array(id)) = output.trailer().get(b"ID") else {
        panic!()
    };
    assert_eq!(id.len(), 2);
    assert_eq!(id.first(), id.get(1));
    // Idempotence: save(open(save(x))) == save(x).
    let again = Store::from_file(output).save(&classic()).unwrap();
    assert_eq!(again.bytes, saved.bytes);
}

#[test]
fn members_become_direct_bodies() {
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
    let store = Store::from_file(open(&builder.0));
    let saved = store.save(&classic()).unwrap();
    let output = File::open(saved.bytes.clone(), &Limits::default()).unwrap();
    assert_eq!(output.index().size, 8);
    assert_eq!(
        output
            .raw_value(ObjId::new(5, 0))
            .unwrap()
            .unwrap()
            .as_ref(),
        b"<< /A 1 >>"
    );
    assert!(matches!(
        output.index().entries.get(&6),
        Some(crate::file::Entry::Free { r#gen: 1 })
    ));
    assert!(matches!(
        output.index().entries.get(&7),
        Some(crate::file::Entry::Free { r#gen: 1 })
    ));
    assert_eq!(saved.summary.dropped.object_streams, 1);
    assert_eq!(saved.summary.dropped.xref_streams, 1);
}

#[test]
fn new_store_writes_a_document() {
    let mut store = Store::new(Version { major: 1, minor: 7 }, &Limits::default());
    let error = store.save(&classic()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    let catalog = store
        .add(Put::Object(Object::Dict(
            Dict::from_pairs(vec![(
                Name::new("Type"),
                Object::Name(Name::new("Catalog")),
            )])
            .unwrap(),
        )))
        .unwrap();
    store
        .add(Put::Stream {
            dict: Dict::default(),
            data: StreamData::Plain(Bytes::from(b"0 0 m".to_vec())),
        })
        .unwrap();
    store
        .set_trailer(Name::new("Root"), Some(Object::Ref(catalog)))
        .unwrap();
    let saved = store.save(&classic()).unwrap();
    let output = File::open(saved.bytes.clone(), &Limits::default()).unwrap();
    assert_eq!(output.index().size, 3);
    assert!(output.warnings().is_empty());
    assert_eq!(saved.summary.added, 2);
    // A freed catalog without a new /Root is a write refusal.
    store.free(catalog).unwrap();
    assert_eq!(
        store.save(&classic()).unwrap_err().kind,
        ErrorKind::Malformed
    );
}

#[test]
fn strip_queue_holds_each_object_once() {
    // 10 000 references to one object: in the strip_unreachable (R10) walk queue the number enters
    // once — the queue is no longer than the number of objects, not the number of references.
    let many = format!("[{}]", "6 0 R ".repeat(10_000));
    let input = flat(
        "1.7",
        &[
            (1, 0, b"<< /Type /Catalog /Pages 2 0 R /Many 5 0 R >>"),
            (2, 0, PAGES),
            (3, 0, &page("4 0 R", "")),
            (4, 0, &paint(RED)),
            (5, 0, many.as_bytes()),
            (6, 0, b"<< /Six true >>"),
        ],
    );
    let store = Store::from_file(open(&input));
    let (reached, peak) = full::Plan::new(&store).reachable().unwrap();
    assert_eq!(reached.len(), 6);
    assert!(peak <= reached.len(), "queue {peak}");
}

/// The `/ObjStm` containers and the xref stream of a compact save take no number the source refers
/// to: object 5 refers to 9 beyond `/Size 9`, the output defines no object 9.
#[test]
fn compact_save_numbers_skip_referenced_ones() {
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    for (number, body) in [
        (5, &b"<< /Contents 9 0 R >>"[..]),
        (6, b"null"),
        (7, b"null"),
        (8, b"null"),
    ] {
        let at = builder.obj(number, 0, body);
        rows.push((number, Row::At(at, 0)));
    }
    let xref = builder.table(&rows, "/Size 9 /Root 1 0 R");
    builder.startxref(xref);
    let store = Store::from_file(open(&builder.0));
    let saved = store
        .save(&SaveOptions {
            layout: Layout::Compact,
            ..SaveOptions::default()
        })
        .unwrap();
    assert!(saved.summary.object_streams > 0, "the save packs objects");
    let output = File::open(saved.bytes.clone(), &Limits::default()).unwrap();
    assert!(output.get(ObjId::new(9, 0)).unwrap().is_none());
}

/// The full save of a file whose `/ObjStm` lost compressed objects where its FlateDecode data
/// breaks (opened with `gs()`). (a) A written object refers to a lost one: the R8 refusal. (b)
/// Only unreferenced ones are lost: the kept ones are written with equal values, the lost numbers
/// are free, and the output opens with `off()` without warnings.
#[test]
fn broken_object_stream_saves_kept_members_and_refuses_a_reference_to_a_lost_one() {
    use crate::repair::Repair;
    use crate::testing::broken::cases::{BROKEN_MEMBERS, objstm_broken, objstm_upto, os_brk_mid};
    let open = |bytes: Vec<u8>, repair: Repair| {
        File::open_with(Bytes::from(bytes), &Limits::default(), repair).unwrap()
    };
    // (a) Page 4 refers to 9, which is beyond the break.
    let members = [BROKEN_MEMBERS[1], BROKEN_MEMBERS[0]];
    let keep = objstm_upto(&members, 0) + 1;
    let file = open(objstm_broken(&members, keep, true), Repair::gs());
    let error = Store::from_file(file)
        .save(&SaveOptions::default())
        .unwrap_err();
    assert!(
        error.message.contains("reference to object 9 0")
            && error.message.contains("not in use in the input")
            && error.message.contains("from object 4"),
        "{error}"
    );
    // (b) 11 and 12 are beyond the break and nothing refers to them.
    let input = open(os_brk_mid(), Repair::gs());
    let kept = [9, 10].map(|number| {
        let parsed = input.get(ObjId::new(number, 0)).unwrap().unwrap();
        parsed.body.clone()
    });
    let saved = Store::from_file(input)
        .save(&SaveOptions::default())
        .unwrap();
    let output = open(saved.bytes.to_vec(), Repair::off());
    assert!(output.warnings().is_empty(), "{:?}", output.warnings());
    for (number, body) in [9, 10].into_iter().zip(kept) {
        let read = output.get(ObjId::new(number, 0)).unwrap().unwrap();
        assert_eq!(read.body, body, "{number}");
    }
    for number in [11, 12] {
        assert!(output.get(ObjId::new(number, 0)).unwrap().is_none());
        assert!(matches!(
            output.index().entries.get(&number),
            None | Some(crate::Entry::Free { .. })
        ));
    }
}
