//! The check of a list of operators: an operator is known by the object of its stream and the
//! offset of its start, a part of `/Contents` is read within its page.
//!
mod common;

use std::collections::BTreeMap;

use common::{build, stream};
use ifpdf_content::edit::{Selection, Side};
use ifpdf_content::{Pos, Span, StreamRef};
use ifpdf_model::{Bytes, Document, ErrorKind, Limits, ObjId};

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// A document with a page for each entry of `pages`, its `/Contents`, and the bodies `objects`.
fn open(pages: &[&str], objects: &[(u32, Vec<u8>)]) -> Document {
    let mut all: BTreeMap<u32, Vec<u8>> = objects.iter().cloned().collect();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let mut kids = String::new();
    for (number, contents) in (100..).zip(pages) {
        kids += &format!("{number} 0 R ");
        let page = format!("<< /Type /Page /Parent 2 0 R /Contents {contents} >>");
        all.insert(number, page.into_bytes());
    }
    let node = format!(
        "<< /Type /Pages /Kids [{kids}] /Count {} /MediaBox [0 0 100 100] >>",
        pages.len()
    );
    all.insert(2, node.into_bytes());
    Document::open(Bytes::from(build(&all, b"")), &Limits::default()).unwrap()
}

/// The list of the one operator that begins at `offset` of `stream`.
fn one(stream: StreamRef, offset: u64) -> Selection {
    let at = Pos { stream, offset };
    let mut list = Selection::default();
    list.add_operator(Span { from: at, to: at });
    list
}

const IMAGE: &[u8] = b"q BI /W 1 /H 1 /CS /G /BPC 8 ID \x01 EI Q";

/// A stream that is part 1 of page 1 and part 0 of page 2 is given with either index and without
/// one. `(a) Tj` begins in one part and ends in the next. Stream 23 ends in an open string, behind
/// the operator. Page 5 has stream 24 beside a part that cannot be decoded, page 6 has it alone.
#[test]
fn accepts_what_a_reading_shows() {
    let doc = open(
        &[
            "[20 0 R 21 0 R]",
            "[21 0 R]",
            "[22 0 R 26 0 R]",
            "23 0 R",
            "[24 0 R 25 0 R]",
            "24 0 R",
        ],
        &[
            (20, stream(b"", b"q Q")),
            (21, stream(b"", IMAGE)),
            (22, stream(b"", b"BT (a)")),
            (26, stream(b"", b"Tj ET")),
            (23, stream(b"", &[IMAGE, b" (torn"].concat())),
            (24, stream(b"", IMAGE)),
            (25, stream(b"/Filter /Unknown", b"q Q")),
            (
                30,
                stream(b"/Type /XObject /Subtype /Form /BBox [0 0 9 9]", IMAGE),
            ),
        ],
    );
    let part = |part: u32, number: u32| StreamRef::Contents {
        part,
        id: id(number),
    };
    for (place, offset) in [
        (part(1, 21), 2),
        (part(0, 21), 2),
        (StreamRef::Object(id(21)), 2),
        (part(0, 22), 3),
        (part(0, 23), 2),
        (part(0, 24), 2),
        (StreamRef::Object(id(30)), 2),
    ] {
        let list = one(place, offset);
        assert_eq!(
            list.check_operators(&doc, &[b"BI", b"Tj"]),
            Ok(()),
            "{place:?}"
        );
    }
}

/// The start of an operator is its first operand, also where the name begins the next part: read
/// alone, stream 21 shows a `Tj` at 0, but the page has none there.
#[test]
fn refuses_what_no_reading_shows() {
    let doc = open(
        &["[20 0 R 21 0 R]", "22 0 R"],
        &[
            (20, stream(b"", b"BT (a)")),
            (21, stream(b"", b"Tj (BI Q) Tj ET")),
            (22, stream(b"", b"/X Do")),
        ],
    );
    let names: [&[u8]; 2] = [b"BI", b"Tj"];
    for (number, offset, what) in [
        (21, 0, "no operator"),
        (21, 10, "no operator"),
        (21, 4, "no operator"),
        (22, 0, "is Do, not BI, Tj"),
        (99, 0, "cannot be read"),
    ] {
        let list = one(StreamRef::Object(id(number)), offset);
        let error = list.check_operators(&doc, &names).unwrap_err();
        assert_eq!(
            (error.kind, error.object, error.offset),
            (ErrorKind::Argument, Some(id(number)), Some(offset as usize)),
            "{error:?}"
        );
        assert!(error.message.contains(what), "{error:?}");
    }
}

/// The fill and the stroke of one operator, in any order and from any part of `/Contents`, are both
/// sides of one item; an operator added whole has both.
#[test]
fn two_sides_are_one_item() {
    let span = |part, number, offset| {
        let stream = StreamRef::Contents {
            part,
            id: id(number),
        };
        let at = Pos { stream, offset };
        Span { from: at, to: at }
    };
    let mut list = Selection::default();
    list.add_side(span(0, 20, 5), Side::Stroke);
    assert_eq!(list.side(id(20), 5), Some(Side::Stroke));
    list.add_side(span(1, 20, 5), Side::Fill);
    list.add_side(span(0, 20, 7), Side::Fill);
    list.add_side(span(0, 20, 7), Side::Fill);
    list.add_operator(span(0, 20, 9));
    list.add_side(span(0, 20, 9), Side::Fill);
    assert_eq!(
        list.operators().collect::<Vec<_>>(),
        [(id(20), 5), (id(20), 7), (id(20), 9)]
    );
    let sides = [5, 7, 9, 11].map(|offset| list.side(id(20), offset));
    let both = Some(Side::Both);
    assert_eq!(sides, [both, Some(Side::Fill), both, None]);
}
