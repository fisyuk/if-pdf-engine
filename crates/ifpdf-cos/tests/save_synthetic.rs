//! Appending (without edits and with the trial edit A4) belongs to the product:
//! `pdfe-incremental/tests/save_synthetic.rs`.
//!
//!
use std::collections::BTreeSet;

use ifpdf_cos::testing::compare::{Failure, roundtrip};
use ifpdf_cos::testing::spool::Kept;
use ifpdf_cos::testing::{Outcome, Step, synthetic};
use ifpdf_cos::{Bytes, Entry, ErrorKind, File, Layout, Limits, ObjId, SaveOptions, Store};

/// The kinds of the full write of the A3 header: `Classic`, `Compact`, `Auto`.
fn kinds() -> Vec<(&'static str, SaveOptions)> {
    let full = |layout| SaveOptions {
        layout,
        ..SaveOptions::default()
    };
    vec![
        ("Classic", full(Layout::Classic)),
        ("Compact", full(Layout::Compact)),
        ("Auto", full(Layout::Auto)),
    ]
}

/// The save of `bytes` through spools has the bytes of the save in memory, and the last output is
/// the result.
fn streamed(name: &str, bytes: &[u8], options: &SaveOptions, whole: &Bytes) {
    let store = Store::from_file(
        File::open(Bytes::from(bytes.to_vec()), &Limits::default())
            .unwrap_or_else(|error| panic!("{name}: {error}")),
    );
    let kept = Kept::default();
    let saved = store
        .save_to(options, &kept)
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!(&saved.bytes, whole, "{name}");
    let last = kept.outputs().pop().unwrap_or_default();
    assert!(last.len() > 1, "{name}: {} pieces", last.len());
    assert!(last.concat() == **whole, "{name}: the pieces differ");
}

#[derive(Default)]
struct Counts {
    written: usize,
    /// A compressed object of /ObjStm with a get error — the full write (R8).
    member: usize,
    /// A reference to a number that is not in use because of a defect — the full write (R8).
    not_live: usize,
}

#[test]
fn every_synthetic_file_that_opens_is_written() {
    let mut opened = 0;
    let mut counts = Counts::default();
    for case in synthetic() {
        let Ok(file) = File::open(Bytes::from(case.bytes.clone()), &Limits::default()) else {
            continue;
        };
        opened += 1;
        let missing: BTreeSet<u32> = ifpdf_cos::testing::compare::linearization(&file);
        // A compressed object of /ObjStm with a get error — a write refusal with this error (R8).
        let broken_member = file.index().entries.iter().find_map(|(&number, entry)| {
            matches!(entry, Entry::Packed { .. })
                .then(|| file.get(ObjId::new(number, 0)).err())
                .flatten()
        });
        for (kind, options) in kinds() {
            let result = roundtrip(&case.bytes, &options, &missing, |_| Ok(()));
            if let Some(expected) = &broken_member {
                let error = result.err().and_then(Failure::save).unwrap_or_else(|| {
                    panic!(
                        "{} {kind}: expected a refusal of the compressed object",
                        case.name
                    )
                });
                assert_eq!(&error, expected, "{}", case.name);
                counts.member += 1;
                continue;
            }
            match case.name {
                "nzero_ref" => {
                    let error = result
                        .err()
                        .and_then(Failure::save)
                        .unwrap_or_else(|| panic!("{} {kind}: expected an R8 refusal", case.name));
                    assert_eq!(error.kind, ErrorKind::Malformed, "{} {kind}", case.name);
                    assert!(
                        error.message.contains("not in use"),
                        "{}: {error}",
                        case.name
                    );
                    counts.not_live += 1;
                }
                // A body under a free entry is not an object: the reference to it reads null and
                // is written as it is.
                "body_noentry_ref" => {
                    let done = result
                        .unwrap_or_else(|failure| panic!("{} {kind}: {failure:?}", case.name));
                    assert_eq!(done.saved.summary.dropped.not_live, 1, "{kind}");
                    streamed(case.name, &case.bytes, &options, &done.saved.bytes);
                    counts.written += 1;
                }
                name => {
                    let done =
                        result.unwrap_or_else(|failure| panic!("{name} {kind}: {failure:?}"));
                    streamed(name, &case.bytes, &options, &done.saved.bytes);
                    counts.written += 1;
                    let vanished = |code: &str| done.report.vanished.contains_key(code);
                    match name {
                        "no_eof" | "eof_garbage" => assert!(vanished("pdf.eof"), "{name}"),
                        "off_ws_ref" | "off_comment_ref" => {
                            assert!(vanished("pdf.xref_offset"), "{name}")
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    //
    let refused_open = synthetic()
        .iter()
        .filter(|case| case.step == Step::Open && matches!(case.outcome, Outcome::Refuse(..)))
        .count();
    assert_eq!(opened, synthetic().len() - refused_open);
    // R8: one case in each kind of the full write.
    assert_eq!(counts.not_live, kinds().len());
    assert_eq!(
        counts.written + counts.member + counts.not_live,
        opened * kinds().len()
    );
}

/// The `/Length` object of an `/ObjStm` container is edited: the full write writes — the container
/// is dropped, the compressed objects are written directly. The refusal of appending belongs to the
/// product.
#[test]
fn length_object_of_an_object_stream_is_dropped_in_a_full_write() {
    let case = synthetic()
        .into_iter()
        .find(|case| case.name == "objstm_length_ref")
        .unwrap();
    let file = File::open(Bytes::from(case.bytes.clone()), &Limits::default()).unwrap();
    // An /ObjStm container with an indirect /Length and the length object.
    let length = file
        .index()
        .entries
        .iter()
        .find_map(|(&number, entry)| match entry {
            Entry::Packed { stream, .. } if number > 0 => file.length_ref(ObjId::new(*stream, 0)),
            _ => None,
        })
        .unwrap();
    let edit = |store: &mut ifpdf_cos::Store| {
        store.put(length, ifpdf_cos::Put::Object(ifpdf_cos::Object::Int(0)))
    };
    for layout in [Layout::Classic, Layout::Compact] {
        let options = SaveOptions {
            layout,
            ..SaveOptions::default()
        };
        let done = roundtrip(&case.bytes, &options, &BTreeSet::new(), edit).unwrap();
        assert_eq!(done.saved.summary.dropped.object_streams, 1);
    }
}
