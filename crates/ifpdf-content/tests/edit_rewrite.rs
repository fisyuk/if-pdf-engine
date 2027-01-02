//! The edit of streams by span.
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{build, stream};
use ifpdf_content::edit::{Rewrite, Scope};
use ifpdf_content::{Pos, Span, StreamRef};
use ifpdf_cos::testing::{ascii85, lzw_encode, zlib};
use ifpdf_model::{
    Body, Bytes, Dict, Document, EditOptions, ErrorKind, Limits, ObjId, Object, SaveOptions,
};

/// Pages 10, 11, … under the root 2 (MediaBox `[0 0 100 100]`); `pages[i]` are the keys of the page
/// dictionary; `objects` are the other bodies.
fn file(pages: &[&str], objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut all = BTreeMap::new();
    all.insert(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 10 + i))
        .collect();
    all.insert(
        2,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} /MediaBox [0 0 100 100] >>",
            kids.join(" "),
            pages.len()
        )
        .into_bytes(),
    );
    for (i, page) in pages.iter().enumerate() {
        all.insert(
            10 + i as u32,
            format!("<< /Type /Page /Parent 2 0 R {page} >>").into_bytes(),
        );
    }
    for (number, body) in objects {
        all.insert(*number, body.clone());
    }
    build(&all, b"")
}

fn plain(data: &str) -> Vec<u8> {
    stream(b"", data.as_bytes())
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

/// The unpacked data of a stream.
fn data(doc: &Document, number: u32) -> Vec<u8> {
    let parsed = doc.get(id(number)).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!("not a stream {number}")
    };
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 24);
    doc.decode(stream, 1 << 24, &mut work, |block| {
        out.extend_from_slice(block)
    })
    .unwrap();
    out
}

fn text(doc: &Document, number: u32) -> String {
    String::from_utf8(data(doc, number)).unwrap()
}

fn dict(doc: &Document, number: u32) -> Dict {
    match &doc.get(id(number)).unwrap().unwrap().body {
        Body::Stream(stream) => stream.dict.clone(),
        Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("{other:?}"),
    }
}

/// The parts of the page `/Contents`.
fn parts(doc: &Document, page: usize) -> Vec<u32> {
    doc.page(page)
        .unwrap()
        .unwrap()
        .contents()
        .unwrap()
        .value
        .iter()
        .map(|part| part.id().unwrap().num)
        .collect()
}

fn part(index: u32, number: u32, offset: u64) -> Pos {
    Pos {
        stream: StreamRef::Contents {
            part: index,
            id: id(number),
        },
        offset,
    }
}

fn object(number: u32, offset: u64) -> Pos {
    Pos {
        stream: StreamRef::Object(id(number)),
        offset,
    }
}

fn span(from: Pos, to: Pos) -> Span {
    Span { from, to }
}

/// The offset of the substring `what` in the data `source`.
fn at(source: &str, what: &str) -> u64 {
    source.find(what).unwrap() as u64
}

fn apply(doc: &mut Document, rewrite: Rewrite) -> ifpdf_content::edit::Rewritten {
    rewrite.apply(doc, &EditOptions::default()).unwrap()
}

/// The set of edits of a case.
type Build<'a> = dyn Fn(&mut Rewrite) + 'a;

/// A call error without an edit of the document.
fn refused(bytes: &[u8], build: impl Fn(&mut Rewrite)) -> ErrorKind {
    let mut doc = open(bytes);
    let mut rewrite = Rewrite::new();
    build(&mut rewrite);
    let error = rewrite
        .apply(&mut doc, &EditOptions::default())
        .unwrap_err();
    assert!(
        changed(&doc).is_empty(),
        "the document was edited: {error:?}"
    );
    error.kind
}

const SOURCE: &str = "1 0 0 rg 0 0 10 10 re f 0 g 20 20 5 5 re f";

/// A replacement, a deletion, an insertion; edits out of order; outside a span the same bytes.
#[test]
fn replace_delete_insert_in_one_stream() {
    let bytes = file(&["/Contents 100 0 R"], &[(100, plain(SOURCE))]);
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    // Given out of order: an insertion at the end, then `f` → `n`, then the colour.
    let end = SOURCE.len() as u64;
    rewrite.insert(Scope::Object, part(0, 100, end), b" 1 w".to_vec());
    let f = at(SOURCE, "f 0 g");
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, f), part(0, 100, f + 1)),
        b"n".to_vec(),
    );
    rewrite.replace(
        Scope::Page(1),
        span(part(0, 100, 0), part(0, 100, 8)),
        b"0 0 0 1 k".to_vec(),
    );
    let error = rewrite
        .apply(&mut doc, &EditOptions::default())
        .unwrap_err();
    // One stream with the Object and Page scopes is a call error.
    assert_eq!(error.kind, ErrorKind::Argument);
    let mut rewrite = Rewrite::new();
    rewrite.insert(Scope::Object, part(0, 100, end), b" 1 w".to_vec());
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, f), part(0, 100, f + 1)),
        b"n".to_vec(),
    );
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 0), part(0, 100, 8)),
        b"0 0 0 1 k".to_vec(),
    );
    let done = apply(&mut doc, rewrite);
    assert_eq!(
        text(&doc, 100),
        "0 0 0 1 k 0 0 10 10 re n 0 g 20 20 5 5 re f 1 w"
    );
    assert_eq!(done.streams, [(id(100), id(100))]);
    assert!(done.refiltered.is_empty());
    assert_eq!(changed(&doc), BTreeSet::from([100]));
    // Without a filter: written without a filter.
    assert!(!dict(&doc, 100).contains_key(b"Filter"));
    let saved = doc.save(&SaveOptions::default()).unwrap();
    let again = open(&saved.bytes);
    assert_eq!(
        text(&again, 100),
        "0 0 0 1 k 0 0 10 10 re n 0 g 20 20 5 5 re f 1 w"
    );
    assert!(!dict(&again, 100).contains_key(b"Filter"));
}

/// The join (R14): `/GS1 gs` right after `0 g`, a replacement `1 w`: a space is inserted.
#[test]
fn glued_tokens_get_a_space() {
    let source = "0 g/GS1 gs 0 0 1 1 re f";
    let bytes = file(&["/Contents 100 0 R"], &[(100, plain(source))]);
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    let from = at(source, "/GS1");
    let to = from + "/GS1 gs".len() as u64;
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, from), part(0, 100, to)),
        b"1 w".to_vec(),
    );
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 100), "0 g 1 w 0 0 1 1 re f");
}

/// Two parts; a span across the part boundary (the operands in part 1, the operator in part 2).
#[test]
fn two_parts_and_a_span_across_them() {
    let bytes = file(
        &["/Contents [100 0 R 101 0 R]"],
        &[(100, plain("0 g 1 0 0")), (101, plain("rg 0 0 1 1 re f"))],
    );
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 4), part(1, 101, 2)),
        b"0 1 0 rg".to_vec(),
    );
    rewrite.replace(
        Scope::Page(1),
        span(part(0, 100, 0), part(0, 100, 3)),
        b"0.5 g".to_vec(),
    );
    // One part with the Object and Page scopes is an error; the same edit with the Object scope.
    assert_eq!(
        rewrite
            .apply(&mut doc, &EditOptions::default())
            .unwrap_err()
            .kind,
        ErrorKind::Argument
    );
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 4), part(1, 101, 2)),
        b"0 1 0 rg".to_vec(),
    );
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 0), part(0, 100, 3)),
        b"0.5 g".to_vec(),
    );
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 100), "0.5 g 0 1 0 rg");
    assert_eq!(text(&doc, 101), " 0 0 1 1 re f");
    assert_eq!(parts(&doc, 1), [100, 101]);
}

/// An inline image over a boundary of the parts: the bytes of it are copied, an edit before `BI`
/// and one right after `EI` are written, also where the second part lexes alone as something
/// else; one inside the image bytes is refused.
#[test]
fn an_image_over_two_parts_and_edits_beside_it() {
    let image = |width: usize, data: &str| {
        plain(&format!("0 g BI /W {width} /H 1 /CS /G /BPC 8 ID {data}"))
    };
    let open_with = |first: Vec<u8>, second: &str| {
        let pages = ["/Contents [100 0 R 101 0 R]"];
        open(&file(&pages, &[(100, first), (101, plain(second))]))
    };
    let mut doc = open_with(image(5, "ab"), "(d EI 0 g");
    let first = text(&doc, 100);
    let mut rewrite = Rewrite::new();
    let colour = span(part(0, 100, 0), part(0, 100, 3));
    rewrite.replace(Scope::Object, colour, b"0.5 g".to_vec());
    rewrite.insert(Scope::Object, part(1, 101, 5), b"1 w".to_vec());
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 100), first.replacen("0 g", "0.5 g", 1));
    assert_eq!(text(&doc, 101), "(d EI 1 w 0 g");
    // A deletion does not glue the next operator to `EI`.
    let mut doc = open(&file(
        &["/Contents 100 0 R"],
        &[(100, plain("BI /W 1 /H 1 /CS /G /BPC 8 ID a EI 1 w Q"))],
    ));
    let mut rewrite = Rewrite::new();
    let end = text(&doc, 100).len() as u64;
    rewrite.delete(
        Scope::Object,
        span(part(0, 100, end - 6), part(0, 100, end - 1)),
    );
    apply(&mut doc, rewrite);
    assert!(text(&doc, 100).ends_with("a EI Q"));

    // Alone all after `%` is a comment.
    let comment = "ab%c EI 1 0 0 rg 0 0 9 9 re f";
    let red = |scope: Scope| {
        let mut rewrite = Rewrite::new();
        let colour = span(part(1, 101, 8), part(1, 101, 16));
        rewrite.replace(scope, colour, b"0 0 1 rg".to_vec());
        rewrite
    };
    let blue = comment.replace("1 0 0 rg", "0 0 1 rg");
    let mut doc = open_with(image(6, "x"), comment);
    apply(&mut doc, red(Scope::Object));
    assert_eq!(text(&doc, 101), blue);

    let mut doc = open_with(image(5, "ab"), "(d EI 0 g");
    let mut rewrite = Rewrite::new();
    let at = first.len() as u64 - 1;
    rewrite.insert(Scope::Object, part(0, 100, at), b"1 w".to_vec());
    let error = rewrite.apply(&mut doc, &EditOptions::default());
    assert_eq!(error.unwrap_err().kind, ErrorKind::Unsupported);

    // The part begins inside an image at one of its places and outside one at the other: an edit in
    // place is wrong there. A copy for one page goes by that page; twice in one page there is none.
    for (pages, copied) in [
        (
            &["/Contents [100 0 R 101 0 R]", "/Contents [102 0 R 101 0 R]"][..],
            true,
        ),
        (&["/Contents [100 0 R 101 0 R 101 0 R]"], false),
    ] {
        let objects = [
            (100, image(6, "x")),
            (101, plain(comment)),
            (102, plain("q Q")),
        ];
        let bytes = file(pages, &objects);
        let mut doc = open(&bytes);
        let error = red(Scope::Object).apply(&mut doc, &EditOptions::default());
        assert!(error.is_err() && changed(&doc).is_empty(), "{pages:?}");
        let written = red(Scope::Page(1)).apply(&mut doc, &EditOptions::default());
        assert_eq!(written.is_ok(), copied, "{pages:?}: {written:?}");
        if copied {
            let copy = parts(&doc, 1)[1];
            assert_eq!(
                (text(&doc, copy), text(&doc, 101)),
                (blue.clone(), comment.into())
            );
        }
    }
}

/// An edit of a form with the Object scope is seen by all its users; the page scope only the form
/// of one page; a shared form is `Unsupported`; an unreachable one is `edit.argument`.
#[test]
fn forms_and_scopes() {
    let form = stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
        b"1 0 0 rg 0 0 5 5 re f",
    );
    let bytes = file(
        &[
            "/Contents 100 0 R /Resources << /XObject << /X 50 0 R /Y 51 0 R >> >>",
            "/Contents 101 0 R /Resources << /XObject << /X 50 0 R >> >>",
            "/Contents 102 0 R",
        ],
        &[
            (100, plain("/X Do /Y Do")),
            (101, plain("/X Do")),
            (102, plain("0 g")),
            (50, form.clone()),
            (51, form),
        ],
    );
    let edit = |number: u32| span(object(number, 0), object(number, 8));
    // Object: the form 50 is shared by pages 1 and 2: one is edited for all.
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(Scope::Object, edit(50), b"0 1 0 rg".to_vec());
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 50), "0 1 0 rg 0 0 5 5 re f");
    assert_eq!(changed(&doc), BTreeSet::from([50]));
    // Page(1): the form 51 is only on page 1: in place.
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(Scope::Page(1), edit(51), b"0 1 0 rg".to_vec());
    apply(&mut doc, rewrite);
    assert_eq!(changed(&doc), BTreeSet::from([51]));
    // Page(1) on a shared form is Unsupported; Page(3) on a form of another page is argument.
    let shared = refused(&bytes, |r| {
        r.replace(Scope::Page(1), edit(50), b"0 g".to_vec())
    });
    assert_eq!(shared, ErrorKind::Unsupported);
    let foreign = refused(&bytes, |r| {
        r.replace(Scope::Page(3), edit(51), b"0 g".to_vec())
    });
    assert_eq!(foreign, ErrorKind::Argument);
}

/// A stream shared by two pages: `Scope::Page` copies, the second page is the same as before;
/// overlapping edits `Page(1)` and `Page(2)` make two copies; `Pos.part` is by the `/Contents` of
/// its own page.
#[test]
fn shared_stream_is_copied_per_page() {
    let bytes = file(
        &[
            "/Contents [100 0 R 101 0 R]",
            "/Contents [101 0 R]",
            "/Contents [102 0 R 102 0 R]",
        ],
        &[
            (100, plain("q")),
            (101, plain("1 0 0 rg 0 0 1 1 re f")),
            (102, plain("0 g")),
        ],
    );
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Page(1),
        span(part(1, 101, 0), part(1, 101, 8)),
        b"0 1 0 rg".to_vec(),
    );
    rewrite.replace(
        Scope::Page(2),
        span(part(0, 101, 2), part(0, 101, 8)),
        b"0 1 rg".to_vec(),
    );
    let done = apply(&mut doc, rewrite);
    assert_eq!(
        text(&doc, 101),
        "1 0 0 rg 0 0 1 1 re f",
        "the source stream is as it was"
    );
    let first = parts(&doc, 1);
    let second = parts(&doc, 2);
    assert_eq!(first[0], 100);
    assert!(first[1] != 101 && second[0] != 101 && first[1] != second[0]);
    assert_eq!(text(&doc, first[1]), "0 1 0 rg 0 0 1 1 re f");
    assert_eq!(text(&doc, second[0]), "1 0 1 rg 0 0 1 1 re f");
    assert_eq!(done.streams.len(), 2);
    assert!(
        done.streams
            .iter()
            .all(|(old, new)| old.num == 101 && *new != *old)
    );
    // The wrong part of a page is argument; a part twice on a page: Page is Unsupported, Object
    // edits the object (both occurrences).
    let wrong = refused(&bytes, |r| {
        r.replace(
            Scope::Page(2),
            span(part(1, 101, 0), part(1, 101, 1)),
            b"0".to_vec(),
        )
    });
    assert_eq!(wrong, ErrorKind::Argument);
    let twice = refused(&bytes, |r| {
        r.replace(
            Scope::Page(3),
            span(part(0, 102, 0), part(0, 102, 1)),
            b"1".to_vec(),
        )
    });
    assert_eq!(twice, ErrorKind::Unsupported);
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Object,
        span(part(1, 102, 0), part(1, 102, 1)),
        b"1".to_vec(),
    );
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 102), "1 g");
    assert_eq!(parts(&doc, 3), [102, 102]);
    // A span across a boundary where the part stands on another page is Unsupported.
    let across = refused(&bytes, |r| {
        r.replace(
            Scope::Page(1),
            span(part(0, 100, 0), part(1, 101, 8)),
            b"0 1 0 rg".to_vec(),
        )
    });
    assert_eq!(across, ErrorKind::Unsupported);
}

/// Call errors: an overlap, a place past the end, in the middle of a token, in the middle of the
/// `BI … EI` data, a cut-off replacement string: the document unchanged.
#[test]
fn argument_errors_leave_the_document() {
    let source = "0 g (abc) Tj BI /W 1 /H 1 /CS /G /BPC 8 ID x EI 1 w";
    let bytes = file(&["/Contents 100 0 R"], &[(100, plain(source))]);
    let s = |from: u64, to: u64| span(part(0, 100, from), part(0, 100, to));
    let cases: Vec<(&str, Box<Build<'_>>)> = vec![
        (
            "перекрытие",
            Box::new(|r: &mut Rewrite| {
                r.replace(Scope::Object, s(0, 3), b"1 g".to_vec());
                r.replace(Scope::Object, s(2, 4), b"g".to_vec());
            }),
        ),
        (
            "beyond the end",
            Box::new(|r: &mut Rewrite| r.insert(Scope::Object, part(0, 100, 999), b"q".to_vec())),
        ),
        (
            // The offset u64::MAX is not 'to the end of the data'.
            "end u64::MAX",
            Box::new(|r: &mut Rewrite| r.replace(Scope::Object, s(4, u64::MAX), b"1 g".to_vec())),
        ),
        (
            "start and end u64::MAX",
            Box::new(|r: &mut Rewrite| {
                r.insert(Scope::Object, part(0, 100, u64::MAX), b"q".to_vec())
            }),
        ),
        (
            "in the middle of a token",
            Box::new(move |r: &mut Rewrite| {
                let inside = at(source, "abc") + 1;
                r.insert(Scope::Object, part(0, 100, inside), b"q".to_vec());
            }),
        ),
        (
            "in the middle of BI … EI",
            Box::new(move |r: &mut Rewrite| {
                let inside = at(source, "/CS");
                r.insert(Scope::Object, part(0, 100, inside), b"q".to_vec());
            }),
        ),
        (
            "truncated string",
            Box::new(|r: &mut Rewrite| r.replace(Scope::Object, s(0, 3), b"(abc".to_vec())),
        ),
    ];
    for (label, build) in cases {
        assert_eq!(refused(&bytes, build), ErrorKind::Argument, "{label}");
    }
    // The whole `BI … EI` is allowed.
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    let from = at(source, "BI");
    let to = at(source, " 1 w");
    rewrite.delete(Scope::Object, s(from, to));
    apply(&mut doc, rewrite);
    assert_eq!(text(&doc, 100), "0 g (abc) Tj  1 w");
    // An edit without a data change: the document is untouched.
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(Scope::Object, s(0, 3), b"0 g".to_vec());
    assert!(apply(&mut doc, rewrite).streams.is_empty());
    assert!(changed(&doc).is_empty());
}

/// Filters (R14 'Writing a stream'): Flate is `Plain`; LZW, `[/ASCII85Decode /FlateDecode]`, Flate
/// with a predictor are Flate and `refiltered`; `/DL` is the new length.
#[test]
fn filters_and_dl() {
    let content = b"1 0 0 rg 0 0 1 1 re f";
    let mut predicted = vec![0u8];
    predicted.extend_from_slice(content);
    let encoded: Vec<(&str, Vec<u8>, bool)> = vec![
        ("/Filter /FlateDecode /DL 21", zlib(content), false),
        (
            "/Filter /LZWDecode",
            lzw_encode(content, true, 0).bytes,
            true,
        ),
        (
            "/Filter [/ASCII85Decode /FlateDecode]",
            ascii85(&zlib(content)),
            true,
        ),
        (
            "/Filter /FlateDecode /DecodeParms << /Predictor 10 /Columns 21 >>",
            zlib(&predicted),
            true,
        ),
    ];
    for (filter, data, refilter) in encoded {
        let bytes = file(
            &["/Contents 100 0 R"],
            &[(100, stream(filter.as_bytes(), &data))],
        );
        let mut doc = open(&bytes);
        assert_eq!(
            text(&doc, 100),
            String::from_utf8_lossy(content),
            "{filter}"
        );
        let mut rewrite = Rewrite::new();
        rewrite.replace(
            Scope::Object,
            span(part(0, 100, 0), part(0, 100, 8)),
            b"0 0 0 1 k".to_vec(),
        );
        let done = apply(&mut doc, rewrite);
        assert_eq!(done.refiltered.len(), usize::from(refilter), "{filter}");
        let saved = doc.save(&SaveOptions::default()).unwrap();
        let again = open(&saved.bytes);
        assert_eq!(text(&again, 100), "0 0 0 1 k 0 0 1 1 re f", "{filter}");
        let written = dict(&again, 100);
        assert_eq!(
            written.get(b"Filter"),
            Some(&Object::Name(ifpdf_model::Name::new("FlateDecode"))),
            "{filter}"
        );
        assert!(!written.contains_key(b"DecodeParms"), "{filter}");
        if filter.contains("/DL") {
            assert_eq!(written.get(b"DL"), Some(&Object::Int(22)));
        }
    }
}

/// `/PieceInfo` (R15): an edit of a `/Contents` part: the `/LastModified` of the page = the ticket
/// date; `Scope::Object` on a stream shared by two pages: both; a form: its `/LastModified`.
#[test]
fn piece_info_after_rewrite() {
    let piece = "/PieceInfo << /App << /LastModified (D:20200101000000Z) >> >>";
    let form = stream(
        format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] {piece} \
             /LastModified (D:20200101000000Z)"
        )
        .as_bytes(),
        b"0 g",
    );
    let page_keys = format!("/Contents 100 0 R {piece} /Resources << /XObject << /X 50 0 R >> >>");
    let bytes = file(
        &[&page_keys, &page_keys, "/Contents 101 0 R"],
        &[
            (100, plain("1 0 0 rg /X Do")),
            (101, plain("0 g")),
            (50, form),
        ],
    );
    let options = EditOptions {
        modified: Some(b"D:20251130120000Z".to_vec()),
    };
    let mut doc = open(&bytes);
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Object,
        span(part(0, 100, 0), part(0, 100, 8)),
        b"0 1 0 rg".to_vec(),
    );
    rewrite.replace(
        Scope::Object,
        span(object(50, 0), object(50, 1)),
        b"1".to_vec(),
    );
    let done = rewrite.apply(&mut doc, &options).unwrap();
    let stamp = Some(Object::Str(b"D:20251130120000Z".to_vec()));
    assert_eq!(dict(&doc, 10).get(b"LastModified").cloned(), stamp);
    assert_eq!(dict(&doc, 11).get(b"LastModified").cloned(), stamp);
    assert_eq!(dict(&doc, 50).get(b"LastModified").cloned(), stamp);
    assert!(!dict(&doc, 12).contains_key(b"LastModified"));
    let codes: Vec<&str> = done.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["edit.piece_info"; 3]);
    assert_eq!(text(&doc, 50), "1 g");
}

/// The `/CS0` space of an inline image in a form with its own `/Resources` that lack it is taken
/// from the callers, starting from the nearest to the page, by the first path of the index
/// (decision 2026-11-28): the stream tokens are the same as the interpreter's, and an edit after
/// the image goes through. A search for `EI` (or the page resources before the nearest caller)
/// would end the data otherwise: a cut-off string, a refusal.
#[test]
fn inline_space_of_a_form_from_callers() {
    let rgb = "[/CalRGB << /WhitePoint [0.9505 1 1.089] >>]";
    let gray = "[/CalGray << /WhitePoint [0.9505 1 1.089] >>]";
    let direct = "BI /W 3 /H 1 /CS /CS0 /BPC 8 ID a EI (bcd EI 0 g";
    let nested = "BI /W 3 /H 1 /CS /CS0 /BPC 8 ID EI( EI 0 g";
    let own = Some(&b"<< /ProcSet [/PDF] >>"[..]);
    let bytes = file(
        &[&format!(
            "/Resources << /ColorSpace << /CS0 {rgb} >> /XObject << /A 20 0 R /D 22 0 R >> >> \
             /Contents 30 0 R"
        )],
        &[
            (
                20,
                common::form(
                    b"/B Do",
                    Some(
                        format!("<< /ColorSpace << /CS0 {gray} >> /XObject << /B 21 0 R >> >>")
                            .as_bytes(),
                    ),
                    b"",
                ),
            ),
            (21, common::form(nested.as_bytes(), own, b"")),
            (22, common::form(direct.as_bytes(), own, b"")),
            (30, plain("/A Do /D Do")),
        ],
    );
    for (number, source) in [(21, nested), (22, direct)] {
        let mut doc = open(&bytes);
        let mut rewrite = Rewrite::new();
        let from = at(source, "0 g");
        rewrite.replace(
            Scope::Object,
            span(object(number, from), object(number, from + 3)),
            b"1 g".to_vec(),
        );
        apply(&mut doc, rewrite);
        assert_eq!(text(&doc, number), source.replace("0 g", "1 g"));
    }
}

/// The edit parse limits are those of the document, with which it is open, and the new data of
/// all streams of the call is not more than its `file_bytes`: two streams of 904 bytes each at a
/// limit of 1,500 is `Limit` before the transaction, at the preparation of the new data (not by
/// the memory of the `Store` edits after all the new data has been collected); each alone, and
/// both at the default limits, the edit goes through.
///
#[test]
fn limits_of_the_document() {
    let data = "0 g ".repeat(225);
    let flate = |text: &str| {
        let packed = zlib(text.as_bytes());
        stream(b"/Filter /FlateDecode", &packed)
    };
    let bytes = file(
        &["/Contents 30 0 R", "/Contents 31 0 R"],
        &[(30, flate(&data)), (31, flate(&data))],
    );
    let small = Limits {
        file_bytes: 1_500,
        ..Limits::default()
    };
    assert!(bytes.len() < small.file_bytes, "{}", bytes.len());
    let edits = |rewrite: &mut Rewrite, streams: &[u32]| {
        for number in streams {
            rewrite.insert(Scope::Object, part(0, *number, 0), b"q Q".to_vec());
        }
    };
    let run = |limits: &Limits, streams: &[u32]| {
        let mut doc = Document::open(Bytes::from(bytes.clone()), limits).unwrap();
        let mut rewrite = Rewrite::new();
        edits(&mut rewrite, streams);
        let result = rewrite.apply(&mut doc, &EditOptions::default());
        if result.is_err() {
            assert!(changed(&doc).is_empty());
        }
        result
            .map(|done| done.streams.len())
            .map_err(|e| (e.kind, e.message.contains("new data of the call")))
    };
    assert_eq!(run(&small, &[30, 31]), Err((ErrorKind::Limit, true)));
    assert_eq!(run(&small, &[30]), Ok(1));
    assert_eq!(run(&small, &[31]), Ok(1));
    assert_eq!(run(&Limits::default(), &[30, 31]), Ok(2));
}

/// An edit of a page whose `/Contents` holds a part read from an external file keeps that part:
/// the page still lists it, and the saved file holds its object byte for byte, the file's data
/// not embedded (engine principle 1).
#[test]
fn edit_keeps_an_external_contents_part() {
    let folder = std::env::temp_dir().join(format!(
        "edit_keeps_an_external_contents_part-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let _cleanup = Cleanup(folder.clone());
    std::fs::write(folder.join("d.bin"), b"0 0 1 rg 50 50 9 9 re f").unwrap();
    let external = stream(b"/F (d.bin)", b"q Q");
    let bytes = file(
        &["/Contents [100 0 R 101 0 R]"],
        &[(100, external.clone()), (101, plain(SOURCE))],
    );
    let mut doc = open(&bytes);
    doc.set_external_files(ifpdf_model::ExternalFiles::InFolder(folder.clone()));
    let mut rewrite = Rewrite::new();
    rewrite.replace(
        Scope::Page(1),
        span(part(1, 101, 0), part(1, 101, 8)),
        b"0 0 0 1 k".to_vec(),
    );
    apply(&mut doc, rewrite);
    assert_eq!(changed(&doc), BTreeSet::from([101]));
    let saved = doc.save(&SaveOptions::default()).unwrap();
    let again = open(&saved.bytes);
    assert_eq!(parts(&again, 1), [100, 101]);
    assert!(text(&again, 101).starts_with("0 0 0 1 k"));
    let body = [b"100 0 obj\n".as_slice(), &external].concat();
    let holds = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
    assert!(holds(&bytes, &body) && holds(&saved.bytes, &body));
    assert!(!holds(&saved.bytes, b"50 50 9 9 re"));
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A stream that ends in a torn token gives back its edits with its number, and so the edit that
/// runs into it from the part before; the edit of another stream is written.
#[test]
fn prepare_each_gives_back_the_edits_of_a_torn_stream() {
    let (first, torn, third) = ("q 1 0 0", "1 g 0 0 9 9 re f (torn", "0 0 1 rg");
    let bytes = file(
        &["/Contents [100 0 R 101 0 R]", "/Contents 102 0 R"],
        &[(100, plain(first)), (101, plain(torn)), (102, plain(third))],
    );
    let mut doc = open(&bytes);
    let across = span(part(0, 100, at(first, "1 0 0")), part(1, 101, 3));
    let own = span(
        part(1, 101, at(torn, "0 0 9")),
        part(1, 101, at(torn, " (torn")),
    );
    let other = span(part(0, 102, 0), part(0, 102, third.len() as u64));
    let edits = |spans: &[Span]| {
        let mut rewrite = Rewrite::new();
        for span in spans {
            rewrite.replace(Scope::Object, *span, b"0 g".to_vec());
        }
        rewrite
    };
    let (_, back) = edits(&[across, other, own]).prepare_each(&doc).unwrap();
    let spans: Vec<Span> = back.iter().map(|(span, _)| *span).collect();
    assert_eq!(spans, [across, own]);
    for (_, error) in &back {
        assert_eq!(
            (error.kind, error.object),
            (ErrorKind::Unsupported, Some(id(101)))
        );
    }
    assert_eq!(
        edits(&[other, own]).prepare(&doc).err(),
        Some(back[1].1.clone())
    );
    let (rest, back) = edits(&[other]).prepare_each(&doc).unwrap();
    assert!(back.is_empty());
    doc.edit_pages(|edit| rest.commit(edit, &EditOptions::default(), &[], &[]))
        .unwrap();
    assert_eq!(changed(&doc), BTreeSet::from([102]));
    assert_eq!(text(&doc, 102), "0 g");
}

/// Removes a test's temporary folder when the test ends, also when an assertion fails
/// first.
struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// With several faults in one edit the error named is the first of: a truncated source, a cut
/// token, a truncated replacement, a truncated result, tokens that differ.
#[test]
fn the_first_error_of_several_is_named() {
    /// A replacement of the bytes `.0..1`.
    type Edit = (u64, u64, &'static str);
    let run = |source: &str, edits: &[Edit]| {
        let mut doc = open(&file(&["/Contents 20 0 R"], &[(20, plain(source))]));
        let mut rewrite = Rewrite::new();
        for (from, to, bytes) in edits {
            let place = span(part(0, 20, *from), part(0, 20, *to));
            rewrite.replace(Scope::Object, place, bytes.as_bytes().to_vec());
        }
        match rewrite.apply(&mut doc, &EditOptions::default()) {
            Ok(_) => text(&doc, 20),
            Err(error) => error.message,
        }
    };
    let truncated = "stream 20 ends with a truncated token";
    let replacement = "a truncated replacement";
    let rows: [(&str, &[Edit], &str); 9] = [
        // A comment swallows `b`, and a later edit cuts `cde`.
        (
            "a b\ncde",
            &[(0, 1, "x%"), (5, 6, "y")],
            "span 5..6 of stream 20 cuts",
        ),
        ("a b (c", &[(0, 1, "(z")], truncated),
        ("a b (c", &[(0, 1, "x%"), (2, 3, "")], truncated),
        (
            "a bcd",
            &[(0, 1, "(z"), (3, 4, "y")],
            "span 3..4 of stream 20 cuts",
        ),
        ("% (a\nq", &[(2, 4, "(a")], replacement),
        ("a b", &[(0, 1, "x%"), (2, 3, "(z")], replacement),
        // `(` in a comment of the source begins a string of the result, whose tokens differ too.
        (
            "a %b\nc % (d\n",
            &[(0, 1, "x%"), (7, 8, "\n")],
            "a truncated token in the result",
        ),
        (
            "a b\nc",
            &[(0, 1, "x%")],
            "the tokens of the result are not equal",
        ),
        (
            "a b c",
            &[(0, 0, "x"), (2, 3, "m"), (3, 3, "n"), (5, 5, "y")],
            "x a m n c y",
        ),
    ];
    for (source, edits, want) in rows {
        let found = run(source, edits);
        assert!(found.contains(want), "{source:?}: {found}");
    }
}

/// A page that cannot be read fails only the edits that touch it or what it may use as well.
///
#[test]
fn an_unreadable_page_fails_only_what_touches_it() {
    let page = "/Contents [20 0 R 21 0 R] /Resources << /XObject << /X 30 0 R >> >>";
    let form = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 9 9]", b"a");
    let bytes = file(
        &[page, "/Contents 22 0 R", "/Contents << >>"],
        &[
            (20, plain("a")),
            (21, plain("b")),
            (22, plain("c")),
            (30, form),
        ],
    );
    let error = open(&bytes)
        .page(3)
        .unwrap()
        .unwrap()
        .contents()
        .unwrap_err();
    let run = |scope, place| {
        let mut doc = open(&bytes);
        let mut rewrite = Rewrite::new();
        rewrite.replace(scope, place, b"z".to_vec());
        let done = rewrite.apply(&mut doc, &EditOptions::default());
        done.map(|_| doc)
    };
    let first = span(part(0, 20, 0), part(0, 20, 1));
    let doc = run(Scope::Object, first).unwrap();
    assert_eq!((text(&doc, 20), parts(&doc, 1)), ("z".into(), vec![20, 21]));
    assert!(!changed(&doc).contains(&12), "{:?}", changed(&doc));
    // The unread page may use the part: it is copied.
    let doc = run(Scope::Page(1), first).unwrap();
    let [copy, 21] = parts(&doc, 1)[..] else {
        panic!("{:?}", parts(&doc, 1))
    };
    assert_ne!(copy, 20);
    assert_eq!((text(&doc, 20), text(&doc, copy)), ("a".into(), "z".into()));
    let form = span(object(30, 0), object(30, 1));
    assert_eq!(text(&run(Scope::Object, form).unwrap(), 30), "z");
    let rows = [
        ("a form", Scope::Page(1), form),
        (
            "two parts",
            Scope::Page(1),
            span(part(0, 20, 0), part(1, 21, 1)),
        ),
        ("the page", Scope::Page(3), first),
    ];
    for (label, scope, place) in rows {
        let found = run(scope, place).map(|_| ()).unwrap_err();
        assert_eq!(found.message, error.message, "{label}");
    }
}
