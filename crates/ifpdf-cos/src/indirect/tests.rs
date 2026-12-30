//! An indirect object: the boundaries on open, the value on read.
//!
use super::*;
use crate::ErrorKind;

/// The object boundary at the start of `source` and the stream frame, if it is a stream.
fn open(source: &[u8], closing: Closing) -> Result<(Head, Vec<Warning>, Option<Frame>), Error> {
    let (head, warnings) = scan(source, 0, source.len(), None, false)?;
    let frame = match head.kind {
        HeadKind::Plain { .. } => None,
        HeadKind::Stream {
            keyword,
            length: Length::Direct(length),
            ..
        } => Some(frame(
            source,
            &head,
            keyword,
            length,
            source.len(),
            closing,
        )?),
        HeadKind::Stream { .. } => panic!("indirect /Length"),
    };
    Ok((head, warnings, frame))
}

/// Warnings of the object boundary and the frame.
fn codes(source: &[u8], closing: Closing) -> Vec<&'static str> {
    let (_, warnings, frame) = open(source, closing).unwrap();
    warnings
        .iter()
        .chain(frame.iter().flat_map(|frame| &frame.warnings))
        .map(|warning| warning.code)
        .collect()
}

fn refused(source: &[u8], text: &str) -> Error {
    let error = open(source, Closing::Endobj).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed, "{source:?}");
    assert!(error.message.contains(text), "{source:?}: {error}");
    assert!(error.offset.is_some(), "{error}");
    error
}

fn stream(dict: &str, between: &[u8]) -> Vec<u8> {
    [format!("3 0 obj\n<< {dict} >>\nstream").as_bytes(), between].concat()
}

#[test]
fn plain_objects_accept_comments_and_obj_without_space() {
    // `3 0 obj<<` without a space: `<` is a delimiter (§7.2.2), case 1.
    let source = b"3 0 obj<</A 1>>endobj";
    let (head, _, _) = open(source, Closing::Endobj).unwrap();
    assert_eq!(head.id, ObjId::new(3, 0));
    assert_eq!((head.start, head.value.clone()), (0, 7..15));
    assert!(matches!(head.kind, HeadKind::Plain { end: 21 }));
    // Comments between tokens, a CR in a string, an odd hex string — case 1.
    let source = b"3 0 obj % c\n<< /A (x\ry) /B <414> >> % d\nendobj";
    assert!(codes(source, Closing::Endobj).is_empty());
}

#[test]
fn broken_headers_and_offsets_are_refused() {
    // `3 0obj` — Ghostscript repairs the xref: case 3.
    refused(b"3 0obj<<>>endobj", "N G obj");
    refused(b"0 0 obj 1 endobj", "N G obj");
    refused(b"3 70000 obj 1 endobj", "N G obj");
    let source = b"3 1 obj 1 endobj";
    let error = scan(source, 0, source.len(), Some(ObjId::new(3, 0)), false).unwrap_err();
    assert!(error.message.contains("different number"), "{error}");
    // An offset to white space or a comment before `N G obj` — case 2.
    let source = b" % c\n 3 0 obj 1 endobj";
    let (head, warnings) = scan(source, 0, source.len(), None, true).unwrap();
    assert_eq!(head.start, 6);
    assert_eq!(
        warnings.iter().map(|w| w.code).collect::<Vec<_>>(),
        ["pdf.xref_offset"]
    );
    scan(source, 0, source.len(), None, false).unwrap_err();
    // An offset into the object.
    scan(b"13 0 obj 1 endobj", 1, 17, Some(ObjId::new(13, 0)), true).unwrap_err();
}

#[test]
fn value_boundaries_are_checked_at_open() {
    refused(b"3 0 obj << /A [1 >> endobj", "unbalanced");
    refused(b"3 0 obj << /A 1 endobj", "no endobj");
    refused(b"3 0 obj 1 endobx\n4 0 obj 2 endobj", "no endobj");
    refused(b"3 0 obj 1", "no endobj");
    let error = refused(b"3 0 obj (abc endobj", "unclosed literal string");
    assert_eq!(error.offset, Some(8));
    refused(b"3 0 obj <41 endobj", "unclosed hexadecimal string");
    // Value errors are not visible on open.
    open(
        b"3 0 obj [1e0 /A#ZZ 99999999999999999999 { ] endobj",
        Closing::Endobj,
    )
    .unwrap();
}

#[test]
fn stream_frames_follow_the_table() {
    let (_, _, frame) = open(
        &stream("/Length 3", b"\nabc\nendstream\nendobj"),
        Closing::Endobj,
    )
    .unwrap();
    let frame = frame.unwrap();
    assert_eq!(frame.data.len(), 3);
    assert!(frame.warnings.is_empty());
    assert!(
        codes(
            &stream("/Length 3", b"\r\nabc\r\nendstream endobj"),
            Closing::Endobj
        )
        .is_empty()
    );
    // No EOL before endstream, a CR before endstream — case 1.
    assert!(
        codes(
            &stream("/Length 3", b"\nabcendstream\nendobj"),
            Closing::Endobj
        )
        .is_empty()
    );
    assert!(
        codes(
            &stream("/Length 3", b"\nabc\rendstream\nendobj"),
            Closing::Endobj
        )
        .is_empty()
    );
    // `stream`, a space, LF; extra white space before endstream — case 2.
    assert_eq!(
        codes(
            &stream("/Length 3", b" \nabc\nendstream\nendobj"),
            Closing::Endobj
        ),
        ["pdf.stream_keyword"]
    );
    assert_eq!(
        codes(
            &stream("/Length 3", b"\nabc\n\n endstream\nendobj"),
            Closing::Endobj
        ),
        ["pdf.stream_end"]
    );
    // `stream` and only CR; without an EOL — case 3.
    refused(
        &stream("/Length 3", b"\rabc\nendstream\nendobj"),
        "missing end-of-line",
    );
    refused(
        &stream("/Length 3", b" abc\nendstream\nendobj"),
        "missing end-of-line",
    );
    // `/Length` shorter or longer — case 3.
    refused(
        &stream("/Length 2", b"\nabc\nendstream\nendobj"),
        "/Length does not match",
    );
    refused(
        &stream("/Length 5", b"\nabc\nendstream\nendobj"),
        "/Length does not match",
    );
    refused(
        &stream("/Length 99", b"\nabc\nendstream\nendobj"),
        "/Length is beyond",
    );
    // A comment between endstream and endobj is white space (§7.2.4); a comment swallows endobj to
    // the end of the line — no endobj, case 3.
    assert!(
        codes(
            &stream("/Length 3", b"\nabc\nendstream % c\nendobj"),
            Closing::Endobj
        )
        .is_empty()
    );
    refused(
        &stream("/Length 3", b"\nabc\nendstream % c endobj\n4 0 obj"),
        "no endobj",
    );
    refused(
        &stream("/Length 3", b"\nabc\nendstream\n4 0 obj"),
        "no endobj",
    );
    // An xref stream section has no endobj — case 2.
    assert_eq!(
        codes(
            &stream("/Length 3", b"\nabc\nendstream\nstartxref"),
            Closing::Section
        ),
        ["pdf.endobj"]
    );
}

#[test]
fn length_is_the_first_top_level_entry() {
    let length = |dict: &str| match scan(&stream(dict, b"\n"), 0, 999, None, false)
        .map(|(head, _)| head.kind)
    {
        Ok(HeadKind::Stream { length, .. }) => Ok(length),
        Ok(_) => panic!(),
        Err(error) => Err(error),
    };
    assert_eq!(length("/Length 3 /Length 5").unwrap(), Length::Direct(3));
    assert_eq!(
        length("/D << /Length 5 >> /Length 3").unwrap(),
        Length::Direct(3)
    );
    assert_eq!(length("/L#65ngth 4").unwrap(), Length::Direct(4));
    assert_eq!(
        length("/A [1 0 R] /Length 9 0 R").unwrap(),
        Length::Ref(ObjId::new(9, 0))
    );
    // Value errors of other keys do not interfere.
    assert_eq!(length("/A#ZZ 1e0 /Length 2").unwrap(), Length::Direct(2));
    for broken in [
        "",
        "/Length -1",
        "/Length 1.0",
        "/Length /X",
        "/Length 1 70000 R",
    ] {
        // The error is at the frame: with the kind `length` the boundary is by
        // `endstream`.
        assert_eq!(length(broken).unwrap(), Length::Missing, "{broken}");
        let (head, _) = scan(&stream(broken, b"\n"), 0, 999, None, false).unwrap();
        let error = missing_length(&head);
        assert!(error.message.contains("/Length"), "{broken}: {error}");
    }
    let error = scan(b"3 0 obj 1 << >> stream\n", 0, 23, None, false).unwrap_err();
    assert!(error.message.contains("stream dictionary"), "{error}");
}

#[test]
fn values_are_parsed_on_read() {
    let limits = Limits::default();
    let bytes = Bytes::from(b"3 0 obj << /A 1 /A 2 >> endobj".to_vec());
    let (head, _) = scan(&bytes, 0, bytes.len(), None, false).unwrap();
    let parsed = parse(&bytes, &head, None, &limits).unwrap();
    let Body::Object(Object::Dict(dict)) = &parsed.body else {
        panic!()
    };
    assert_eq!(dict.get(b"A"), Some(&Object::Int(1)));
    assert_eq!(parsed.warnings.len(), 1);
    assert_eq!(parsed.warnings[0].object, Some(ObjId::new(3, 0)));

    let bytes = Bytes::from(stream("/Length 3 /F [1]", b"\nabc\nendstream\nendobj"));
    let (head, _) = scan(&bytes, 0, bytes.len(), None, false).unwrap();
    let HeadKind::Stream { keyword, .. } = head.kind else {
        panic!()
    };
    let frame = frame(&bytes, &head, keyword, 3, bytes.len(), Closing::Endobj).unwrap();
    let parsed = parse(&bytes, &head, Some(frame.data), &limits).unwrap();
    let Body::Stream(stream) = parsed.body else {
        panic!()
    };
    assert_eq!(&*stream.data, b"abc");
    assert!(stream.dict.contains_key(b"F"));

    let bytes = Bytes::from(b"3 0 obj [1 99999999999999999999] endobj".to_vec());
    let (head, _) = scan(&bytes, 0, bytes.len(), None, false).unwrap();
    let error = parse(&bytes, &head, None, &limits).unwrap_err();
    assert_eq!(
        (error.object, error.offset),
        (Some(ObjId::new(3, 0)), Some(11))
    );
}

/// What one body takes from the room, for each of its two looks over blanks. Catches: a look that
/// is not paid, an error by one, a `/Length` that is only wrong and pays all the same.
#[test]
fn scanned_body_pays_for_what_is_past_the_next_header() {
    let next = "4 0 obj\nxx\n";
    let body = |length: usize, tail: &str| {
        let head = format!("3 0 obj\n<< /Length {length:03} >>\nstream\n");
        (head.len(), format!("{head}{tail}").into_bytes())
    };
    // The frame of the body, whose next header is that of `next`, and what is left of `room`.
    let framed = |source: &[u8], room: usize| {
        let limit = crate::testing::position(source, next.as_bytes()).unwrap();
        let mut left = room;
        let fix = Fix::of(Repair::gs());
        let (head, _) = scan_with(source, 0, limit, None, false, fix).unwrap();
        let HeadKind::Stream {
            keyword,
            length: Length::Direct(length),
            ..
        } = head.kind
        else {
            panic!("no stream")
        };
        let mut find = |word: Word, at: usize| {
            let word: &[u8] = match word {
                Word::Endstream => b"endstream",
                Word::Endobj => b"endobj",
            };
            Ok(crate::testing::position(&source[at..], word).map(|found| at + found))
        };
        let reach = Reach::Scan(&mut left);
        let length = Ok(length);
        let frame = frame_fixed(source, &head, keyword, length, limit, reach, fix, &mut find);
        (frame.map(|frame| frame.data), left)
    };
    // The data end by `/Length` past `next`; then blanks and `endobj`, with no `endstream` or after
    // it. The room is what lies past `next`, without the keywords. With one byte less the body is
    // refused and pays only for the look: all 6 bytes before the data, or the 5 the data leave.
    let own = "ab\n";
    let paid = next.len() + 6;
    for (tail, look) in [(" %c\n  endobj\n", 6), ("\nendstream %c\n  endobj\n", 5)] {
        let data = own.len() + next.len();
        let (start, source) = body(data, &format!("{own}{next}{tail}"));
        let (frame, left) = framed(&source, paid);
        assert_eq!((frame.unwrap(), left), (start..start + data, 0), "{tail:?}");
        let (frame, left) = framed(&source, paid - 1);
        assert_eq!(
            (frame.unwrap_err().kind, left),
            (ErrorKind::Malformed, paid - 1 - look),
            "{tail:?}"
        );
    }
    // The end by `/Length` is inside `next`, at no keyword and no blank: the own `endstream`, free.
    let own = "ab\nendstream endobj\n";
    let (start, source) = body(own.len() + 2, &format!("{own}{next}"));
    let (frame, left) = framed(&source, 100);
    assert_eq!((frame.unwrap(), left), (start..start + 2, 100));
}
