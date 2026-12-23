//! Own write cases by §7.5: sections and numbers, xref streams and `/ObjStm`, linearization,
//! unreachable and defective numbers, `/ID`, tail and version, generations, an indirect `/Length`,
//! the trailer. Each case in all kinds of the full write: the output opens with the same limits and
//! converges with the input (A3 (a)–(g)); free entries and their generations (d) — by the output
//! table. Appending (without edits and with the trial edit A4) belongs to the product:
//! `pdfe-incremental/tests/save_cases.rs`.
use std::collections::BTreeSet;

use ifpdf_cos::testing::compare::{Failure, Roundtrip, roundtrip};
use ifpdf_cos::testing::{Builder, CATALOG, PAGES, RED, Row, object_stream, page, paint};
use ifpdf_cos::{
    Body, Bytes, Entry, ErrorKind, File, Layout, Limits, Name, ObjId, Object, Put, SaveOptions,
    Version,
};

/// The kinds of the full write of the A3 header: `Classic`, `Compact`, `Auto`.
fn kinds() -> Vec<SaveOptions> {
    [Layout::Classic, Layout::Compact, Layout::Auto]
        .into_iter()
        .map(|layout| SaveOptions {
            layout,
            ..SaveOptions::default()
        })
        .collect()
}

/// The full write `Compact`.
fn compact_full(done: &Roundtrip) -> bool {
    done.saved.summary.layout == Layout::Compact
}

/// The full write `Classic`.
fn classic(done: &Roundtrip) -> bool {
    done.saved.summary.layout == Layout::Classic
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn set(numbers: &[u32]) -> BTreeSet<u32> {
    numbers.iter().copied().collect()
}

/// The write in all kinds without edits.
fn all(bytes: &[u8], missing: &[u32]) -> Vec<Roundtrip> {
    all_edited(bytes, missing, |_| Ok(()))
}

fn all_edited(
    bytes: &[u8],
    missing: &[u32],
    edit: impl Fn(&mut ifpdf_cos::Store) -> Result<(), ifpdf_cos::Error>,
) -> Vec<Roundtrip> {
    kinds()
        .iter()
        .map(|options| {
            roundtrip(bytes, options, &set(missing), &edit)
                .unwrap_or_else(|failure| panic!("{options:?}: {failure:?}"))
        })
        .collect()
}

/// A write refusal in all kinds of the full write.
fn refused(
    bytes: &[u8],
    edit: impl Fn(&mut ifpdf_cos::Store) -> Result<(), ifpdf_cos::Error>,
) -> Vec<ifpdf_cos::Error> {
    kinds()
        .iter()
        .map(
            |options| match roundtrip(bytes, options, &BTreeSet::new(), &edit) {
                Err(Failure::Save(error)) => error,
                other => panic!(
                    "{options:?}: expected a refusal, not {:?}",
                    other.map(|_| ())
                ),
            },
        )
        .collect()
}

/// The entries of the output classic table: (field, generation, `n`).
fn rows(bytes: &[u8]) -> Vec<(u64, u16, bool)> {
    let at = bytes
        .windows(6)
        .rposition(|window| window == b"\nxref\n")
        .expect("no table");
    let text = &bytes[at + 6..];
    let line_end = text.iter().position(|byte| *byte == b'\n').unwrap();
    let header = std::str::from_utf8(&text[..line_end]).unwrap();
    let count: usize = header.split(' ').nth(1).unwrap().parse().unwrap();
    let rows = &text[line_end + 1..];
    (0..count)
        .map(|index| {
            let row = &rows[index * 20..index * 20 + 20];
            assert_eq!(&row[18..], b" \n", "xref entry — 20 bytes with SP LF");
            let field = std::str::from_utf8(&row[..10]).unwrap().parse().unwrap();
            let r#gen = std::str::from_utf8(&row[11..16]).unwrap().parse().unwrap();
            (field, r#gen, row[17] == b'n')
        })
        .collect()
}

/// The free entries of the output with generations; for the table, also the list: head → … → 0 in
/// ascending order (§7.5.4). The xref stream list is built by the same write function.
fn free_list(done: &Roundtrip) -> Vec<(u32, u16)> {
    let free: Vec<(u32, u16)> = done
        .output
        .index()
        .entries
        .iter()
        .filter_map(|(&number, entry)| match entry {
            Entry::Free { r#gen } if number != 0 => Some((number, *r#gen)),
            _ => None,
        })
        .collect();
    if !classic(done) {
        return free;
    }
    let rows = rows(&done.saved.bytes);
    let listed: Vec<(u32, u16)> = rows
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, (_, _, used))| !used)
        .map(|(number, (_, r#gen, _))| (number as u32, *r#gen))
        .collect();
    assert_eq!(listed, free);
    let head = rows.first().unwrap();
    assert_eq!(head.1, 65535);
    assert!(!head.2);
    let mut next = head.0;
    for (number, _) in &free {
        assert_eq!(next, u64::from(*number), "free list");
        next = rows[*number as usize].0;
    }
    assert_eq!(next, 0, "list tail — 0");
    free
}

fn body(file: &File, number: u32) -> Object {
    match &file.get(id(number)).unwrap().unwrap().body {
        Body::Object(object) => object.clone(),
        Body::Stream(_) => panic!("stream"),
    }
}

fn trailer_id(file: &File) -> (Vec<u8>, Vec<u8>) {
    let Some(Object::Array(items)) = file.trailer().get(b"ID") else {
        panic!("no /ID")
    };
    match items.as_slice() {
        [Object::Str(first), Object::Str(second)] => (first.clone(), second.clone()),
        _ => panic!("/ID is not two strings"),
    }
}

/// One file: objects 1–4 (`base`), `extra` and the table with the trailer `trailer`.
fn file_with(version: &str, extra: &[(u32, u16, &[u8])], trailer: &str) -> Vec<u8> {
    let mut builder = Builder::new(version);
    let mut rows = builder.base(RED);
    for (number, r#gen, body) in extra {
        let at = builder.obj(*number, *r#gen, body);
        rows.push((*number, Row::At(at, *r#gen)));
    }
    rows.sort_by_key(|(number, _)| *number);
    let xref = builder.table(&rows, trailer);
    builder.startxref(xref);
    builder.0
}

#[test]
fn free_entries_generations_and_holes() {
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    rows.push((5, Row::Free(3)));
    let six = builder.obj(6, 0, b"<< /Six true >>");
    rows.push((6, Row::At(six, 0)));
    // Number 7 occurs in no section; 8 is in use.
    let eight = builder.obj(8, 2, b"(eight)");
    rows.push((8, Row::At(eight, 2)));
    let xref = builder.table(&rows, "/Size 9 /Root 1 0 R");
    builder.startxref(xref);
    for done in all_edited(&builder.0, &[], |store| store.free(id(6))) {
        // 5 is free in the input — its generation; 6 is freed — +1; 7 did not occur — 0.
        assert_eq!(free_list(&done), [(5, 3), (6, 1), (7, 0)]);
        let eight = ObjId::new(8, 2);
        assert_eq!(
            done.output.get(eight).unwrap().unwrap().body,
            done.store.file().unwrap().get(eight).unwrap().unwrap().body
        );
        assert!(matches!(
            done.output.index().entries.get(&8),
            Some(Entry::Direct { r#gen: 2, .. })
        ));
        assert_eq!(done.saved.summary.freed, 1);
    }
}

#[test]
fn size_above_largest_keeps_references_into_the_gap() {
    let mut extra: Vec<(u32, u16, Vec<u8>)> = (5..=50)
        .map(|number| (number, 0, b"null".to_vec()))
        .collect();
    extra[5].2 = b"<< /Far 75 0 R >>".to_vec();
    let extra: Vec<(u32, u16, &[u8])> = extra
        .iter()
        .map(|(n, g, b)| (*n, *g, b.as_slice()))
        .collect();
    let bytes = file_with("1.7", &extra, "/Size 100 /Root 1 0 R");
    for done in all(&bytes, &[]) {
        if classic(&done) {
            assert_eq!(done.output.index().size, 100);
            assert_eq!(rows(&done.saved.bytes).len(), 100);
        } else if compact_full(&done) {
            // The new /ObjStm and xref stream are beyond the input /Size, not in the gap.
            assert!(done.output.index().size > 100);
        } else {
            assert_eq!(done.output.index().size, 100);
        }
        assert!(matches!(
            done.output.index().entries.get(&75),
            Some(Entry::Free { r#gen: 0 }) | None
        ));
        let Object::Dict(far) = body(&done.output, 10) else {
            panic!()
        };
        assert_eq!(far.get(b"Far"), Some(&Object::Ref(id(75))));
    }
}

/// A chain of `count` sections: each overrides 5; the second adds 6, the third frees 6 (generation
/// +1), the fourth revives it again with generation 1. The sections are xref tables and streams by
/// `streams`.
fn chain(count: usize, streams: impl Fn(usize) -> bool) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    let five = builder.obj(5, 0, b"(r0)");
    rows.push((5, Row::At(five, 0)));
    let mut size = 6;
    let mut previous = builder.table(&rows, "/Size 6 /Root 1 0 R");
    for revision in 1..count {
        let mut rows = Vec::new();
        let five = builder.obj(5, 0, format!("(r{revision})").as_bytes());
        rows.push((5, Row::At(five, 0)));
        match revision {
            1 => {
                let six = builder.obj(6, 0, b"<< /Six 0 >>");
                rows.push((6, Row::At(six, 0)));
                size = size.max(7);
            }
            2 => rows.push((6, Row::Free(1))),
            3 => {
                let six = builder.obj(6, 1, b"<< /Six 1 >>");
                rows.push((6, Row::At(six, 1)));
            }
            _ => {}
        }
        rows.sort_by_key(|(number, _)| *number);
        previous = if streams(revision) {
            let number = size;
            size += 1;
            builder.stream(
                number,
                &rows,
                &format!("/Size {size} /Root 1 0 R /Prev {previous}"),
                true,
            )
        } else {
            builder.table(&rows, &format!("/Size {size} /Root 1 0 R /Prev {previous}"))
        };
    }
    builder.startxref(previous);
    builder.0
}

#[test]
fn chains_of_two_to_nine_sections() {
    for count in 2..=9 {
        for (label, streams) in [
            ("таблицы", (|_| false) as fn(usize) -> bool),
            ("потоки", |_| true),
            ("смесь", |revision| revision % 2 == 1),
        ] {
            let bytes = chain(count, streams);
            let input = File::open(Bytes::from(bytes.clone()), &Limits::default()).unwrap();
            assert_eq!(input.index().revisions.len(), count, "{label}");
            for done in all(&bytes, &[]) {
                assert_eq!(
                    body(&done.output, 5),
                    Object::Str(format!("r{}", count - 1).into_bytes()),
                    "{count} {label}"
                );
                let six = done.output.index().entries.get(&6).cloned();
                let expected = match count {
                    2 => Some(Entry::Direct {
                        r#gen: 0,
                        span: 0..0,
                    }),
                    3 => Some(Entry::Free { r#gen: 1 }),
                    4.. => Some(Entry::Direct {
                        r#gen: 1,
                        span: 0..0,
                    }),
                    _ => None,
                };
                let shape = |entry: Option<Entry>| match entry {
                    Some(Entry::Direct { r#gen, .. }) => Some((r#gen, true)),
                    Some(Entry::Packed { .. }) => Some((0, true)),
                    Some(Entry::Free { r#gen }) => Some((r#gen, false)),
                    _ => None,
                };
                assert_eq!(shape(six), shape(expected), "{count} {label}");
                if classic(&done) {
                    assert_eq!(
                        done.output.index().size,
                        input.index().size,
                        "{count} {label}"
                    );
                }
                assert_eq!(done.output.index().revisions.len(), 1);
            }
        }
    }
}

/// An xref stream with `/ObjStm` 6 (compressed objects 5 and 7) and `/ObjStm` 8 with `/Extends 6 0
/// R` (compressed object 9).
fn object_streams() -> Vec<u8> {
    let mut builder = Builder::new("1.5");
    let pages = builder.obj(2, 0, PAGES);
    let page = builder.obj(3, 0, &page("4 0 R", ""));
    let content = builder.obj(4, 0, &paint(RED));
    let six = builder.obj(
        6,
        0,
        &object_stream(&[(5, b"<< /Five 5 >>"), (1, CATALOG), (7, b"[7 (seven)]")]),
    );
    let mut extended = object_stream(&[(9, b"<< /Nine 9 >>")]);
    let at = extended
        .windows(2)
        .position(|window| window == b">>")
        .unwrap();
    extended.splice(at..at, b" /Extends 6 0 R ".iter().copied());
    let eight = builder.obj(8, 0, &extended);
    let rows = [
        (0, Row::Free(65535)),
        (1, Row::Packed(6, 1)),
        (2, Row::At(pages, 0)),
        (3, Row::At(page, 0)),
        (4, Row::At(content, 0)),
        (5, Row::Packed(6, 0)),
        (6, Row::At(six, 0)),
        (7, Row::Packed(6, 2)),
        (8, Row::At(eight, 0)),
        (9, Row::Packed(8, 0)),
    ];
    let xref = builder.stream(10, &rows, "/Size 11 /Root 1 0 R", true);
    builder.startxref(xref);
    builder.0
}

#[test]
fn xref_stream_and_object_streams() {
    let bytes = object_streams();
    for done in all(&bytes, &[]) {
        assert_eq!(done.saved.summary.dropped.object_streams, 2);
        assert_eq!(done.saved.summary.dropped.xref_streams, 1);
        assert_eq!(done.report.dropped, 2);
        assert_eq!(body(&done.output, 9), body(done.store.file().unwrap(), 9));
    }
    let single = ifpdf_cos::testing::stream_document(
        "1.5",
        &[
            CATALOG.to_vec(),
            PAGES.to_vec(),
            page("4 0 R", ""),
            paint(RED),
        ],
    );
    for done in all(&single, &[]) {
        assert_eq!(done.saved.summary.dropped.xref_streams, 1);
        assert!(matches!(
            done.output.index().entries.get(&5),
            Some(Entry::Free { r#gen: 1 })
        ));
    }
}

/// The offsets of a linearized file for `/H`.
struct Offsets {
    hint: usize,
    end: usize,
    content: usize,
}

/// A linearized file: dictionary 10 as the first body, hint stream 11 with an indirect `/Length`
/// 12, then 1–4. `/H` is by the offsets `h`; `hint` is the keys of the hint stream without
/// `/Length`; `content_length` is the `/Length` of the content 4 with data of the same length as
/// the hint table.
struct Linear {
    h: fn(&Offsets) -> (usize, usize),
    hint: &'static str,
    content_length: &'static str,
    catalog_first: bool,
    update: bool,
}

impl Default for Linear {
    fn default() -> Self {
        Self {
            h: |at| (at.hint, at.end - at.hint),
            hint: "/S 36",
            content_length: "",
            catalog_first: false,
            update: false,
        }
    }
}

const HINT: &[u8] = b"hint table bytes";

fn linearized(spec: &Linear) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let first = if spec.catalog_first {
        builder.obj(1, 0, b"<< /Type /Catalog /Pages 2 0 R /Linearized 1 >>")
    } else {
        builder.obj(
            10,
            0,
            b"<< /Linearized 1 /L 1 /H [9999999999 9999999999] /O 3 /E 1 /N 1 /T 1 >>",
        )
    };
    rows.push((if spec.catalog_first { 1 } else { 10 }, Row::At(first, 0)));
    let hint = builder.obj(
        11,
        0,
        &[
            format!("<< {} /Length 12 0 R >>\nstream\n", spec.hint).as_bytes(),
            HINT,
            b"\nendstream",
        ]
        .concat(),
    );
    let length = builder.obj(12, 0, HINT.len().to_string().as_bytes());
    let end = builder.0.len();
    rows.push((11, Row::At(hint, 0)));
    rows.push((12, Row::At(length, 0)));
    if !spec.catalog_first {
        rows.push((1, Row::At(builder.obj(1, 0, CATALOG), 0)));
    }
    rows.push((2, Row::At(builder.obj(2, 0, PAGES), 0)));
    rows.push((3, Row::At(builder.obj(3, 0, &page("4 0 R", "")), 0)));
    let body = if spec.content_length.is_empty() {
        paint(RED)
    } else {
        [
            format!("<< /Length {} >>\nstream\n", spec.content_length).as_bytes(),
            HINT,
            b"\nendstream",
        ]
        .concat()
    };
    let content = builder.obj(4, 0, &body);
    rows.push((4, Row::At(content, 0)));
    rows.sort_by_key(|(number, _)| *number);
    let xref = builder.table(&rows, "/Size 13 /Root 1 0 R");
    builder.startxref(xref);
    let (offset, size) = (spec.h)(&Offsets { hint, end, content });
    builder.patch(offset);
    builder.patch(size);
    if spec.update {
        let four = builder.obj(4, 0, &paint(ifpdf_cos::testing::BLUE));
        let update = builder.table(
            &[(4, Row::At(four, 0))],
            &format!("/Size 13 /Root 1 0 R /Prev {xref}"),
        );
        builder.startxref(update);
    }
    builder.0
}

fn linearization_warnings(done: &Roundtrip) -> Vec<ObjId> {
    done.saved
        .warnings
        .iter()
        .filter(|warning| warning.code == "pdf.linearization")
        .filter_map(|warning| warning.object)
        .collect()
}

#[test]
fn linearization_dictionary_and_hint_stream_are_dropped() {
    for update in [false, true] {
        let bytes = linearized(&Linear {
            update,
            ..Linear::default()
        });
        for done in all(&bytes, &[10, 11, 12]) {
            assert!(done.saved.warnings.is_empty(), "{:?}", done.saved.warnings);
            assert_eq!(
                done.saved.summary.dropped.linearization,
                [id(10), id(11), id(12)]
            );
            assert_eq!(done.report.dropped, 3);
            for number in [10, 11, 12] {
                assert!(matches!(
                    done.output.index().entries.get(&number),
                    Some(Entry::Free { r#gen: 1 })
                ));
            }
        }
    }
}

#[test]
fn hostile_hint_range_drops_only_the_hint_stream() {
    // The /H range covers the whole file: the other bodies in it are not touched.
    let bytes = linearized(&Linear {
        h: |at| (at.hint, 1_000_000_000),
        ..Linear::default()
    });
    for done in all(&bytes, &[10, 11, 12]) {
        assert_eq!(
            done.saved.summary.dropped.linearization,
            [id(10), id(11), id(12)]
        );
        for number in 1..=4 {
            assert!(done.output.get(id(number)).unwrap().is_some());
        }
    }
    // /H at offset 0: there is no hint stream there — only the dictionary is dropped.
    let bytes = linearized(&Linear {
        h: |_| (0, 1_000_000_000),
        ..Linear::default()
    });
    for done in all(&bytes, &[10]) {
        assert_eq!(done.saved.summary.dropped.linearization, [id(10)]);
    }
}

#[test]
fn referenced_candidates_are_kept_with_a_warning() {
    // /H at a page content stream: the stream stays, the page is intact.
    let bytes = linearized(&Linear {
        h: |at| (at.content, 40),
        ..Linear::default()
    });
    for done in all(&bytes, &[10]) {
        assert!(done.output.get(id(4)).unwrap().is_some());
        assert_eq!(done.saved.summary.dropped.linearization, [id(10)]);
        assert_eq!(linearization_warnings(&done), [id(4)]);
    }
    // A catalog with /Linearized as the first body: /Root refers to it.
    let bytes = linearized(&Linear {
        catalog_first: true,
        ..Linear::default()
    });
    for done in all(&bytes, &[]) {
        assert!(done.saved.summary.dropped.linearization.is_empty());
        assert_eq!(linearization_warnings(&done), [id(1)]);
    }
    // The primary hint stream without /S (Table F.2).
    let bytes = linearized(&Linear {
        hint: "",
        ..Linear::default()
    });
    for done in all(&bytes, &[10]) {
        assert_eq!(done.saved.summary.dropped.linearization, [id(10)]);
        assert_eq!(linearization_warnings(&done), [id(11)]);
        assert!(done.output.get(id(11)).unwrap().is_some());
        assert!(done.output.get(id(12)).unwrap().is_some());
    }
}

#[test]
fn shared_length_object_is_kept() {
    // The content 4 takes the same object /Length 12 as the hint stream.
    let bytes = linearized(&Linear {
        content_length: "12 0 R",
        ..Linear::default()
    });
    for done in all(&bytes, &[10, 11, 12]) {
        assert_eq!(done.saved.summary.dropped.linearization, [id(10), id(11)]);
        assert!(done.output.get(id(12)).unwrap().is_some());
    }
}

#[test]
fn unreachable_objects_and_strip() {
    let bytes = file_with(
        "1.7",
        &[
            (5, 0, b"<< /Lost true >>"),
            (6, 0, b"<< /Custom true >>"),
            (7, 0, b"[5 0 R]"),
        ],
        "/Size 8 /Root 1 0 R /Custom 6 0 R",
    );
    for done in all(&bytes, &[]) {
        assert!(done.output.get(id(5)).unwrap().is_some());
    }
    let strip = SaveOptions {
        layout: Layout::Classic,
        strip_unreachable: true,
        ..SaveOptions::default()
    };
    let done = roundtrip(&bytes, &strip, &set(&[5, 7]), |_| Ok(())).unwrap();
    assert_eq!(done.saved.summary.dropped.unreachable, 2);
    assert!(done.output.get(id(5)).unwrap().is_none());
    assert!(done.output.get(id(7)).unwrap().is_none());
    assert!(done.output.get(id(6)).unwrap().is_some());
    assert_eq!(free_list(&done), [(5, 1), (7, 1)]);
    // A reachable object with a get error — a refusal.
    let broken = file_with(
        "1.7",
        &[(5, 0, b"<< /A 99999999999999999999 >>")],
        "/Size 6 /Root 1 0 R /Custom 5 0 R",
    );
    let error = roundtrip(&broken, &strip, &BTreeSet::new(), |_| Ok(()))
        .err()
        .and_then(Failure::save)
        .unwrap();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(error.message.contains("reachable object 5 0"), "{error}");
}

#[test]
fn zero_offset_and_orphan_bodies() {
    // ZeroOffset without references — a free entry with generation +1.
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    builder.obj(5, 2, b"<< /Body true >>");
    rows.push((5, Row::At(0, 2)));
    let xref = builder.table(&rows, "/Size 6 /Root 1 0 R");
    builder.startxref(xref);
    let bytes = builder.0;
    for done in all(&bytes, &[]) {
        assert_eq!(done.saved.summary.dropped.not_live, 1);
        assert_eq!(free_list(&done), [(5, 3)]);
    }
    // A body outside the sections whose number is in use in another revision is not a defect.
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    let five = builder.obj(5, 0, b"<< /Live true >>");
    rows.push((5, Row::At(five, 0)));
    let six = builder.obj(6, 0, b"[5 0 R]");
    rows.push((6, Row::At(six, 0)));
    builder
        .0
        .extend_from_slice(b"junk 5 0 obj << /Orphan true >> endobj\n");
    let xref = builder.table(&rows, "/Size 7 /Root 1 0 R");
    builder.startxref(xref);
    let input = File::open(Bytes::from(builder.0.clone()), &Limits::default()).unwrap();
    assert!(input.index().orphans.contains(&id(5)));
    for done in all(&builder.0, &[]) {
        assert_eq!(done.saved.summary.dropped.not_live, 0);
        assert!(done.report.vanished.contains_key("pdf.gap"));
    }
}

#[test]
fn stripped_objects_may_reference_defective_numbers() {
    // ZeroOffset 5 and an unreachable 6 with a reference to it: without strip_unreachable — refusal
    // R8; with strip_unreachable 6 is not written, and its reference does not hinder the write.
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    rows.push((5, Row::At(0, 0)));
    let six = builder.obj(6, 0, b"[5 0 R]");
    rows.push((6, Row::At(six, 0)));
    let xref = builder.table(&rows, "/Size 7 /Root 1 0 R");
    builder.startxref(xref);
    let bytes = builder.0;
    for error in refused(&bytes, |_| Ok(())) {
        assert_eq!(error.kind, ErrorKind::Malformed);
        assert!(error.message.contains("from object 6"), "{error}");
    }
    for layout in [Layout::Classic, Layout::Compact] {
        let strip = SaveOptions {
            layout,
            strip_unreachable: true,
            ..SaveOptions::default()
        };
        let done = roundtrip(&bytes, &strip, &set(&[6]), |_| Ok(())).unwrap();
        assert_eq!(done.saved.summary.dropped.unreachable, 1);
        assert!(done.output.get(id(6)).unwrap().is_none());
    }
}

/// A table 1–5 and a body 6 outside the sections (`pdf.gap`): the greatest number in the sections
/// is 5, the orphan's is 6. `dangling` — object 5 refers to 6.
fn orphan_above_sections(dangling: bool) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = builder.base(RED);
    let five: &[u8] = if dangling {
        b"<< /Dangling 6 0 R >>"
    } else {
        b"<< /Five true >>"
    };
    let at = builder.obj(5, 0, five);
    rows.push((5, Row::At(at, 0)));
    builder
        .0
        .extend_from_slice(b"junk 6 0 obj << /Orphan true >> endobj\n");
    let xref = builder.table(&rows, "/Size 6 /Root 1 0 R");
    builder.startxref(xref);
    builder.0
}

#[test]
fn new_objects_are_numbered_above_orphan_bodies() {
    // The number of a new object is above the body outside the sections (a deviation from the
    // letter of R2): otherwise the full write sees a reference to the new object as a reference to
    // a defective number (R8).
    let bytes = orphan_above_sections(false);
    let input = File::open(Bytes::from(bytes.clone()), &Limits::default()).unwrap();
    assert!(input.index().orphans.contains(&id(6)));
    for done in all_edited(&bytes, &[], |store| {
        ifpdf_cos::testing::compare::probe(store).map(|_| ())
    }) {
        assert!(!matches!(
            done.output.index().entries.get(&6),
            Some(Entry::Direct { .. } | Entry::Packed { .. })
        ));
        let Object::Dict(catalog) = body(&done.output, 1) else {
            panic!()
        };
        let Some(Object::Ref(probe)) = catalog.get(b"PDFEProbe") else {
            panic!("no trial edit")
        };
        assert!(probe.num > 6, "{probe:?}");
    }
}

#[test]
fn file_identifier() {
    let first = "00112233445566778899AABBCCDDEEFF";
    // A direct and an indirect /ID: the first part is kept.
    let direct = file_with(
        "1.7",
        &[],
        &format!("/Size 5 /Root 1 0 R /ID [<{first}> <{first}>]"),
    );
    let indirect_body = format!("[<{first}> <FFFF>]");
    let indirect = file_with(
        "1.7",
        &[(5, 0, indirect_body.as_bytes())],
        "/Size 6 /Root 1 0 R /ID 5 0 R",
    );
    for bytes in [&direct, &indirect] {
        for done in all(bytes, &[]) {
            let (one, two) = trailer_id(&done.output);
            assert_eq!(one, hex(first));
            assert_eq!(two.len(), 16);
            assert_ne!(one, two);
            assert!(done.saved.warnings.is_empty());
        }
    }
    // No /ID: both parts are equal (appending — the first part from the bytes of the original, in
    // the product).
    let none = file_with("1.7", &[], "/Size 5 /Root 1 0 R");
    for done in all(&none, &[]) {
        let (one, two) = trailer_id(&done.output);
        assert_eq!(one, two);
        assert!(done.saved.warnings.is_empty());
    }
    // One string — as none, with pdf.id: both parts are equal.
    let single = file_with("1.7", &[], &format!("/Size 5 /Root 1 0 R /ID [<{first}>]"));
    for done in all(&single, &[]) {
        let (one, two) = trailer_id(&done.output);
        assert_eq!(one, two);
        assert!(
            done.saved
                .warnings
                .iter()
                .any(|warning| warning.code == "pdf.id")
        );
    }
    // An edit of the trailer alone changes the second part, the first is the same.
    for options in kinds() {
        let plain = roundtrip(&direct, &options, &BTreeSet::new(), |_| Ok(())).unwrap();
        let edited = roundtrip(&direct, &options, &BTreeSet::new(), |store| {
            store.set_trailer(Name::new("Custom"), Some(Object::Int(1)))
        })
        .unwrap();
        let (one, two) = trailer_id(&plain.output);
        let (edited_one, edited_two) = trailer_id(&edited.output);
        assert_eq!(one, edited_one);
        assert_ne!(two, edited_two);
    }
    // A 2.0 output with a first string shorter than 16 bytes — carried over, pdf.id.
    let short = file_with("2.0", &[], "/Size 5 /Root 1 0 R /ID [<0102> <0304>]");
    for done in all(&short, &[]) {
        assert_eq!(trailer_id(&done.output).0, [1, 2]);
        assert!(
            done.saved
                .warnings
                .iter()
                .any(|warning| warning.code == "pdf.id")
        );
    }
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

#[test]
fn header_versions_are_kept_and_raised() {
    for version in ["2.0", "1.8", "1.4"] {
        let bytes = file_with(version, &[], "/Size 5 /Root 1 0 R");
        for done in all(&bytes, &[]) {
            // Compact — not below 1.5 (§7.5.8.1).
            let expected = if compact_full(&done) && version == "1.4" {
                "1.5"
            } else {
                version
            };
            assert!(
                done.saved
                    .bytes
                    .starts_with(format!("%PDF-{expected}\n").as_bytes())
            );
        }
    }
    let bytes = file_with("1.4", &[], "/Size 5 /Root 1 0 R");
    for done in all_edited(&bytes, &[], |store| {
        store.require_version(Version { major: 2, minor: 0 });
        Ok(())
    }) {
        assert_eq!(done.saved.summary.version, Version { major: 2, minor: 0 });
        assert!(done.saved.bytes.starts_with(b"%PDF-2.0\n"));
    }
    // An input whose catalog /Version is below the required one: the full write does not touch it
    // (appending raises it to 2.0 — in the product).
    let bytes = catalog_with_version("1.4", "1.5", "/Size 5 /Root 1 0 R");
    for done in all_edited(&bytes, &[], |store| {
        store.require_version(Version { major: 2, minor: 0 });
        Ok(())
    }) {
        assert_eq!(done.saved.summary.version, Version { major: 2, minor: 0 });
        let Object::Dict(catalog) = body(&done.output, 1) else {
            panic!()
        };
        assert_eq!(
            catalog.get(b"Version"),
            Some(&Object::Name(Name::new("1.5")))
        );
    }
}

/// Objects 1–4 with `/Version /{catalog}` in the catalog, the header `header`.
fn catalog_with_version(header: &str, catalog: &str, trailer: &str) -> Vec<u8> {
    let body = format!("<< /Type /Catalog /Pages 2 0 R /Version /{catalog} >>");
    let mut builder = Builder::new(header);
    let offsets = [
        builder.obj(1, 0, body.as_bytes()),
        builder.obj(2, 0, PAGES),
        builder.obj(3, 0, &page("4 0 R", "")),
        builder.obj(4, 0, &paint(RED)),
    ];
    let mut rows = vec![(0, Row::Free(65535))];
    rows.extend((1..).zip(offsets.map(|offset| Row::At(offset, 0))));
    let xref = builder.table(&rows, trailer);
    builder.startxref(xref);
    builder.0
}

#[test]
fn catalog_version_is_the_effective_version_of_a_full_output() {
    // The effective version is the greater of the header and the catalog /Version (§7.5.2): from it
    // come compression (Flate from 1.2), pdf.id at 2.0 and Summary::version; the header stays.
    let add = |store: &mut ifpdf_cos::Store| {
        store
            .add(Put::Stream {
                dict: ifpdf_cos::Dict::default(),
                data: ifpdf_cos::StreamData::Plain(Bytes::from(b"0 0 m 1 1 l S".to_vec())),
            })
            .map(|_| ())
    };
    let bytes = catalog_with_version("1.1", "1.4", "/Size 5 /Root 1 0 R");
    let done = roundtrip(&bytes, &SaveOptions::default(), &BTreeSet::new(), add).unwrap();
    assert!(done.saved.bytes.starts_with(b"%PDF-1.1\n"));
    assert_eq!(done.saved.summary.version, Version { major: 1, minor: 4 });
    let Body::Stream(stream) = &done.output.get(id(5)).unwrap().unwrap().body else {
        panic!()
    };
    assert_eq!(
        stream.dict.get(b"Filter"),
        Some(&Object::Name(Name::new("FlateDecode")))
    );
    let bytes = catalog_with_version("1.7", "2.0", "/Size 5 /Root 1 0 R /ID [<0102> <0304>]");
    for options in [SaveOptions::default(), compact()] {
        let done = roundtrip(&bytes, &options, &BTreeSet::new(), |_| Ok(())).unwrap();
        assert!(done.saved.bytes.starts_with(b"%PDF-1.7\n"));
        assert_eq!(done.saved.summary.version, Version { major: 2, minor: 0 });
        assert!(
            done.saved
                .warnings
                .iter()
                .any(|warning| warning.code == "pdf.id"),
            "{options:?}"
        );
    }
}

#[test]
fn generations_are_kept() {
    let bytes = file_with(
        "1.7",
        &[(5, 7, b"<< /Gen 7 >>"), (6, 0, b"[5 7 R]")],
        "/Size 7 /Root 1 0 R",
    );
    for done in all(&bytes, &[]) {
        assert!(matches!(
            done.output.index().entries.get(&5),
            Some(Entry::Direct { r#gen: 7, .. })
        ));
    }
    for done in all_edited(&bytes, &[], |store| {
        store.put(ObjId::new(5, 7), Put::Object(Object::Int(5)))
    }) {
        assert_eq!(
            done.output.get(ObjId::new(5, 7)).unwrap().unwrap().body,
            Body::Object(Object::Int(5))
        );
    }
}

/// Stream 5 with an indirect `/Length` 6.
fn indirect_length() -> Vec<u8> {
    let data = b"0 0 m 10 10 l S";
    let mut stream = b"<< /Length 6 0 R >>\nstream\n".to_vec();
    stream.extend_from_slice(data);
    stream.extend_from_slice(b"\nendstream");
    let length = data.len().to_string();
    file_with(
        "1.7",
        &[(5, 0, &stream), (6, 0, length.as_bytes())],
        "/Size 7 /Root 1 0 R",
    )
}

#[test]
fn stream_with_indirect_length() {
    let bytes = indirect_length();
    // An untouched one — by the bytes of the original, the length object is kept.
    for done in all(&bytes, &[]) {
        // Untouched — all six, except those edited by the trial edit (the catalog).
        let edited = done.store.changed().filter(|id| id.num <= 6).count();
        assert_eq!(done.report.raw, 6 - edited);
        assert_eq!(done.output.length_ref(id(5)), Some(id(6)));
    }
    // The length object is changed or freed — the stream dictionary anew with a direct /Length.
    for edit in [
        (|store: &mut ifpdf_cos::Store| store.put(id(6), Put::Object(Object::Int(999))))
            as fn(&mut ifpdf_cos::Store) -> Result<(), ifpdf_cos::Error>,
        |store| store.free(id(6)),
    ] {
        for done in all_edited(&bytes, &[], edit) {
            assert_eq!(done.output.length_ref(id(5)), None);
            // Stream 5 is rewritten and the live edits are written (for the trial one — the catalog
            // and the stream).
            let written = done
                .store
                .changed()
                .filter(|id| done.output.get(*id).ok().flatten().is_some())
                .count();
            assert_eq!(done.saved.summary.rewritten, 1 + written);
            let parsed = done.output.get(id(5)).unwrap().unwrap();
            let Body::Stream(stream) = &parsed.body else {
                panic!()
            };
            assert_eq!(&*stream.data, b"0 0 m 10 10 l S");
            assert_eq!(stream.dict.get(b"Length"), Some(&Object::Int(15)));
        }
    }
}

#[test]
fn trailer_keys_are_carried() {
    let bytes = file_with(
        "1.7",
        &[(5, 0, b"<< /Foreign true >>")],
        "/Size 6 /Root 1 0 R /CheckSum <00FF> /Foreign 5 0 R",
    );
    for done in all_edited(&bytes, &[], |store| {
        store.set_trailer(Name::new("Added"), Some(Object::Bool(true)))
    }) {
        // The xref stream keys and the /Prev of the update are written by the write.
        let stream_keys = [
            &b"Type"[..],
            b"W",
            b"Index",
            b"Filter",
            b"DecodeParms",
            b"Length",
            b"Prev",
        ];
        let keys: Vec<Vec<u8>> = done
            .output
            .trailer()
            .iter()
            .map(|(key, _)| key.as_bytes().to_vec())
            .filter(|key| !stream_keys.contains(&key.as_slice()))
            .collect();
        assert_eq!(
            keys,
            [
                &b"Size"[..],
                b"Root",
                b"CheckSum",
                b"Foreign",
                b"Added",
                b"ID"
            ]
            .map(<[u8]>::to_vec)
        );
        assert_eq!(
            done.output.trailer().get(b"Foreign"),
            Some(&Object::Ref(id(5)))
        );
    }
    let errors = refused(&bytes, |store| store.free(id(1)));
    assert!(
        errors
            .iter()
            .all(|error| error.kind == ErrorKind::Malformed)
    );
}

const OBJECT_STREAM_KEYS: &str = "/N 3 /First 7 /Extends 4 0 R";

#[test]
fn stream_keys_of_the_input_trailer_are_not_carried() {
    // For an output with an xref stream the trailer is the stream dictionary: a foreign /F, /Filter
    // or /W from the input trailer would be parsed by readers as a stream key (an external file
    // instead of data, another filter, other fields). A foreign /CheckSum key is carried over. The
    // stream dictionary keys (Table 5) are only for the table: an xref stream with /F is not opened
    // by our own parse.
    let table = file_with(
        "1.7",
        &[],
        &format!(
            "/Size 5 /Root 1 0 R /CheckSum <00FF> /Type /XRef /Filter /ASCIIHexDecode /DecodeParms << /Predictor 12 >> /W [9 9 9] /Index [0 1] /Length 3 /DL 5 /F (x.bin) /FFilter /ASCIIHexDecode /FDecodeParms << /Columns 3 >> {OBJECT_STREAM_KEYS}"
        ),
    );
    let mut builder = Builder::new("1.5");
    let rows = builder.base(RED);
    let xref = builder.stream(
        5,
        &rows,
        &format!("/Size 6 /Root 1 0 R /CheckSum <00FF> {OBJECT_STREAM_KEYS}"),
        true,
    );
    builder.startxref(xref);
    let name = |text: &str| Object::Name(Name::new(text));
    let int = |values: &[i64]| Object::Array(values.iter().copied().map(Object::Int).collect());
    for bytes in [table, builder.0] {
        for done in all(&bytes, &[]) {
            let trailer = &done.output.index().revisions[0].trailer;
            for key in [
                &b"F"[..],
                b"FFilter",
                b"FDecodeParms",
                b"N",
                b"First",
                b"Extends",
                b"DL",
            ] {
                assert_eq!(
                    trailer.get(key),
                    None,
                    "{} {:?}",
                    String::from_utf8_lossy(key),
                    done.saved.summary
                );
            }
            assert_ne!(trailer.get(b"Filter"), Some(&name("ASCIIHexDecode")));
            assert_ne!(trailer.get(b"W"), Some(&int(&[9, 9, 9])));
            assert_ne!(trailer.get(b"Index"), Some(&int(&[0, 1])));
            assert_ne!(trailer.get(b"Length"), Some(&Object::Int(3)));
            assert_eq!(trailer.get(b"CheckSum"), Some(&Object::Str(vec![0, 255])));
        }
    }
}

#[test]
fn xref_stream_with_png_predictor() {
    // The input is an xref stream with PNG Up (output Compact with compression): read and written
    // in all kinds.
    let compact = SaveOptions {
        layout: Layout::Compact,
        ..SaveOptions::default()
    };
    let bytes = roundtrip(&object_streams(), &compact, &BTreeSet::new(), |_| Ok(()))
        .unwrap()
        .saved
        .bytes
        .to_vec();
    let input = File::open(Bytes::from(bytes.clone()), &Limits::default()).unwrap();
    let Some(Object::Dict(parameters)) = input.trailer().get(b"DecodeParms") else {
        panic!("no /DecodeParms")
    };
    assert_eq!(parameters.get(b"Predictor"), Some(&Object::Int(12)));
    for done in all(&bytes, &[]) {
        assert_eq!(body(&done.output, 9), body(&input, 9));
    }
}

#[test]
fn broken_member_is_refused_and_broken_direct_is_copied() {
    let mut builder = Builder::new("1.5");
    let pages = builder.obj(2, 0, PAGES);
    let page = builder.obj(3, 0, &page("4 0 R", ""));
    let content = builder.obj(4, 0, &paint(RED));
    let broken_direct = builder.obj(7, 0, b"<< /A 99999999999999999999 >>");
    let six = builder.obj(
        6,
        0,
        &object_stream(&[(1, CATALOG), (5, b"<< /B (open >>")]),
    );
    let rows = [
        (0, Row::Free(65535)),
        (1, Row::Packed(6, 0)),
        (2, Row::At(pages, 0)),
        (3, Row::At(page, 0)),
        (4, Row::At(content, 0)),
        (5, Row::Packed(6, 1)),
        (6, Row::At(six, 0)),
        (7, Row::At(broken_direct, 0)),
    ];
    let xref = builder.stream(8, &rows, "/Size 9 /Root 1 0 R", true);
    builder.startxref(xref);
    let input = File::open(Bytes::from(builder.0.clone()), &Limits::default()).unwrap();
    let member_error = input.get(id(5)).unwrap_err();
    for error in refused(&builder.0, |_| Ok(())) {
        assert_eq!(error, member_error);
    }
    // Without a broken compressed object a direct object with a value error is copied by bytes.
    for done in all_edited(&builder.0, &[], |store| {
        store.put(id(5), Put::Object(Object::Null))
    }) {
        assert_eq!(done.output.raw(id(7)).unwrap(), input.raw(id(7)).unwrap());
        assert_eq!(
            done.output.get(id(7)).unwrap_err().kind,
            input.get(id(7)).unwrap_err().kind
        );
    }
}

fn compact() -> SaveOptions {
    SaveOptions {
        layout: Layout::Compact,
        ..SaveOptions::default()
    }
}

#[test]
fn compact_packs_members_and_raises_the_header() {
    // An xref stream with header 1.4: Auto → Compact, header 1.5, pdf.version goes away.
    let bytes = ifpdf_cos::testing::stream_document(
        "1.4",
        &[
            CATALOG.to_vec(),
            PAGES.to_vec(),
            page("4 0 R", ""),
            paint(RED),
        ],
    );
    let auto = SaveOptions::default();
    let done = roundtrip(&bytes, &auto, &BTreeSet::new(), |_| Ok(())).unwrap();
    assert_eq!(done.saved.summary.layout, Layout::Compact);
    assert!(done.saved.bytes.starts_with(b"%PDF-1.5\n"));
    assert!(done.report.vanished.contains_key("pdf.version"));
    assert!(done.output.warnings().is_empty());
    // 250 small objects: containers of 100, the numbers are beyond the input /Size.
    let extra: Vec<(u32, u16, Vec<u8>)> = (5..255)
        .map(|number| (number, 0, format!("[{number}]").into_bytes()))
        .collect();
    let extra: Vec<(u32, u16, &[u8])> = extra
        .iter()
        .map(|(n, g, b)| (*n, *g, b.as_slice()))
        .collect();
    let bytes = file_with("1.7", &extra, "/Size 255 /Root 1 0 R");
    let done = roundtrip(&bytes, &compact(), &BTreeSet::new(), |_| Ok(())).unwrap();
    // The compressed objects are all objects except stream 4: 253 → 100 + 100 + 53.
    assert_eq!(done.saved.summary.object_streams, 3);
    let packed: Vec<u32> = done
        .output
        .index()
        .entries
        .iter()
        .filter_map(|(&number, entry)| match entry {
            Entry::Packed { stream, index } => Some((number, *stream, *index)),
            _ => None,
        })
        .map(|(number, stream, index)| {
            assert!(stream >= 255, "container {stream} in the gap");
            assert!(index < 100);
            number
        })
        .collect();
    assert_eq!(packed.len(), 253);
    assert!(matches!(
        done.output.index().entries.get(&4),
        Some(Entry::Direct { .. })
    ));
    assert_eq!(done.output.index().size, 255 + 3 + 1);
}

#[test]
fn single_reference_values_stay_direct() {
    let bytes = file_with(
        "1.7",
        &[(5, 0, b"<< /A 1 >>"), (6, 0, b"7")],
        "/Size 7 /Root 1 0 R",
    );
    for done in all_edited(&bytes, &[], |store| {
        store.put(id(6), Put::Object(Object::Ref(id(5))))
    }) {
        assert!(matches!(
            done.output.index().entries.get(&6),
            Some(Entry::Direct { .. })
        ));
        assert_eq!(body(&done.output, 6), Object::Ref(id(5)));
        if compact_full(&done) {
            assert!(matches!(
                done.output.index().entries.get(&5),
                Some(Entry::Packed { .. })
            ));
        }
    }
}

#[test]
fn structural_budget_keeps_the_rest_direct() {
    let extra: Vec<(u32, u16, Vec<u8>)> = (5..400)
        .map(|number| (number, 0, format!("({})", "x".repeat(200)).into_bytes()))
        .collect();
    let extra: Vec<(u32, u16, &[u8])> = extra
        .iter()
        .map(|(n, g, b)| (*n, *g, b.as_slice()))
        .collect();
    let bytes = file_with("1.7", &extra, "/Size 400 /Root 1 0 R");
    let limits = Limits {
        structural: 40_000,
        ..Limits::default()
    };
    let done = ifpdf_cos::testing::compare::roundtrip_with(
        &bytes,
        &limits,
        &compact(),
        &BTreeSet::new(),
        |_| Ok(()),
    )
    .unwrap();
    let entries = &done.output.index().entries;
    let first_direct = (1..400)
        .find(|number| *number > 4 && matches!(entries.get(number), Some(Entry::Direct { .. })))
        .unwrap();
    // Before the first direct one — compressed objects, after it — all direct ones.
    assert!(
        (5..first_direct).all(|number| matches!(entries.get(&number), Some(Entry::Packed { .. })))
    );
    assert!(
        (first_direct..400)
            .all(|number| matches!(entries.get(&number), Some(Entry::Direct { .. })))
    );
    assert!(first_direct > 5);
    assert!(done.output.structural_used() <= limits.structural);
}

#[test]
fn plain_streams_are_compressed_from_pdf_1_2() {
    let data = b"0 0 m 100 100 l S ".repeat(50);
    let add = |store: &mut ifpdf_cos::Store| {
        store
            .add(Put::Stream {
                dict: ifpdf_cos::Dict::default(),
                data: ifpdf_cos::StreamData::Plain(Bytes::from(data.clone())),
            })
            .map(|_| ())
    };
    for (version, compressed) in [("1.7", true), ("1.1", false)] {
        let bytes = file_with(version, &[], "/Size 5 /Root 1 0 R");
        for options in [SaveOptions::default(), compact()] {
            let done = roundtrip(&bytes, &options, &BTreeSet::new(), add).unwrap();
            let parsed = done.output.get(id(5)).unwrap().unwrap();
            let Body::Stream(stream) = &parsed.body else {
                panic!()
            };
            let filter = stream.dict.get(b"Filter").cloned();
            let expected = (compressed || options.layout == Layout::Compact)
                .then(|| Object::Name(Name::new("FlateDecode")));
            assert_eq!(filter, expected, "{version} {options:?}");
        }
    }
    // compress: false — without a filter.
    let bytes = file_with("1.7", &[], "/Size 5 /Root 1 0 R");
    let options = SaveOptions {
        compress: false,
        ..compact()
    };
    let done = roundtrip(&bytes, &options, &BTreeSet::new(), add).unwrap();
    let parsed = done.output.get(id(5)).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!()
    };
    assert_eq!(&*stream.data, data.as_slice());
    assert_eq!(done.output.trailer().get(b"Filter"), None);
}
