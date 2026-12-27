use super::*;

fn scan(bytes: &[u8], from: usize, limits: &Limits) -> Result<Scan, Error> {
    super::scan(bytes, from, limits, &Ledger::new(limits, bytes.len()))
}

fn find(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
        .unwrap()
}

fn ids(bytes: &[u8]) -> Vec<(u32, u16)> {
    scan(bytes, 0, &Limits::default())
        .unwrap()
        .headers
        .iter()
        .map(|header| (header.id.num, header.id.r#gen))
        .collect()
}

/// Headers and `trailer` inside strings, comments and stream data are not visible (items 2, 3);
/// outside — visible anywhere, without a line start (item 1).
#[test]
fn hidden_where_the_lexer_hides() {
    let bytes = b"%PDF-1.7\n1 0 obj (2 0 obj (3 0 obj) trailer << /Root 2 0 R >>) endobj\n\
        % 4 0 obj\n\
        5 0 obj << /Length 99 >> stream\n6 0 obj trailer << /Root 6 0 R >>\nendstream\nendobj 7 0 obj 1 endobj\n\
        trailer << /Root 1 0 R >>";
    assert_eq!(ids(bytes), [(1, 0), (5, 0), (7, 0)]);
    let found = scan(bytes, 0, &Limits::default()).unwrap();
    assert_eq!(found.trailers.len(), 1);
    assert!(found.headers.iter().all(|header| header.end.is_some()));
}

/// `5 0obj` is one token `0obj`, not a header (item 1).
#[test]
fn glued_obj_is_not_a_header() {
    assert_eq!(ids(b"%PDF-1.7\n5 0obj 1 endobj 6 0 obj 2 endobj"), [(6, 0)]);
}

/// An unclosed string swallows the rest of the file (item 2).
#[test]
fn unterminated_string_hides_the_rest() {
    assert_eq!(
        ids(b"%PDF-1.7\n1 0 obj (a) endobj 2 0 obj (b endobj 3 0 obj 1 endobj"),
        [(1, 0), (2, 0)]
    );
}

/// The stream data is up to the first `endstream` by bytes, not by `/Length` (item 3); if it is not
/// followed by `endobj` — to the next `endobj`; no `endstream` — the rest of the file is the data
/// (item 4).
#[test]
fn stream_data_ends_at_the_first_endstream() {
    let bytes =
        b"%PDF-1.7\n1 0 obj << /Length 40 >> stream\nab endstream endobj 2 0 obj 1 endobj\n\
        3 0 obj << >> stream\nx\nendstream 4 0 obj 1 endobj 5 0 obj 1 endobj\n\
        6 0 obj << >> stream\n7 0 obj 1 endobj";
    let found = scan(bytes, 0, &Limits::default()).unwrap();
    let ids = found
        .headers
        .iter()
        .map(|header| header.id.num)
        .collect::<Vec<_>>();
    assert_eq!(ids, [1, 2, 3, 5, 6]);
    assert!(matches!(found.headers[0].data, Some(Data::Ended { .. })));
    let keyword = find(bytes, b"stream\n7");
    assert_eq!(found.headers[4].data, Some(Data::Truncated { keyword }));
    assert_eq!(found.headers[4].end, None);
}

/// `startxref` with a number; a dictionary after `trailer` — only a closed one.
#[test]
fn trailers_and_startxrefs() {
    let bytes = b"%PDF-1.7\ntrailer << /Size 3 /Root 1 0 R >> startxref 17\n\
        trailer << /A << /B 1 >> /Root 2 0 R >>\nstartxref\nx\ntrailer << /Root 3 0 R 4 0 obj";
    let found = scan(bytes, 0, &Limits::default()).unwrap();
    let roots = found
        .trailers
        .iter()
        .map(|trailer| format!("{:?}", trailer.dict.get(b"Root".as_slice())))
        .collect::<Vec<_>>();
    assert_eq!(roots.len(), 2, "{roots:?}");
    assert_eq!(found.startxrefs, [(find(bytes, b"startxref 17"), 17)]);
    assert_eq!(found.headers.len(), 1);
}

/// At most `chain_entries` headers and keyword positions (R8).
#[test]
fn counts_are_limited() {
    let limits = Limits {
        chain_entries: 3,
        ..Limits::default()
    };
    let headers = b"%PDF-1.7\n1 0 obj 2 0 obj 3 0 obj 4 0 obj".as_slice();
    let error = scan(headers, 0, &limits).unwrap_err();
    assert_eq!(error.kind, crate::ErrorKind::Limit, "{error}");
    let words = b"%PDF-1.7\n(endobj endobj endobj endobj)".as_slice();
    let error = scan(words, 0, &limits).unwrap_err();
    assert_eq!(error.kind, crate::ErrorKind::Limit, "{error}");
    assert!(scan(b"%PDF-1.7\n1 0 obj 2 0 obj 3 0 obj", 0, &limits).is_ok());
}

/// Lone `<` without `>` to the end of the file are token errors: the byte is skipped, the headers
/// after them are visible (item 5); after the first such `<` the others are not parsed (R8).
#[test]
fn lone_angles_are_skipped() {
    let mut bytes = b"%PDF-1.7\n1 0 obj 1 endobj\n".to_vec();
    bytes.extend(std::iter::repeat_n(b"< ".as_slice(), 4).flatten());
    bytes.extend_from_slice(b"2 0 obj");
    assert_eq!(ids(&bytes), [(1, 0), (2, 0)]);
}

/// Catalog 1, stream 2 and after its `endstream` — `tail`, a line break and `endobj`; catalog 3 and
/// a trailer with `/Root 3 0 R`.
fn after_endstream(tail: &str) -> Vec<u8> {
    format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog >> endobj\n\
         2 0 obj << /Length 1 >> stream\nX\nendstream{tail}\nendobj\n\
         3 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 3 0 R >>\n"
    )
    .into_bytes()
}

/// A comment after `endstream` is white space (ISO 32000-2, 7.2.4): the next token is the `endobj` after it,
/// body 2 ends with it (item 3). `endobj`, `(` and a header inside a comment are not visible:
/// bodies 3 and the trailer are not lost, body 7 is not there.
#[test]
fn comment_after_endstream_is_whitespace() {
    for tail in [
        " % endobj (draft",
        " % endobj 7 0 obj << /Type /Catalog >> endobj",
        " % (draft",
    ] {
        let bytes = after_endstream(tail);
        let found = scan(&bytes, 0, &Limits::default()).unwrap();
        assert_eq!(ids(&bytes), [(1, 0), (2, 0), (3, 0)], "{tail}");
        assert_eq!(found.trailers.len(), 1, "{tail}");
        let endobj = find(&bytes, b"\nendobj\n3 0 obj") + 1;
        assert_eq!(found.headers[1].end, Some(endobj + ENDOBJ.len()), "{tail}");
    }
}
