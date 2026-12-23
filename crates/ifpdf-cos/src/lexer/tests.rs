//! The lexer: token boundaries (§7.2) and the values of numbers, names and strings (§7.3.3–7.3.5).
use super::*;
use crate::ErrorKind;

fn tokens(source: &[u8]) -> Vec<(TokenKind, &[u8])> {
    let mut lexer = Lexer::new(source, 0);
    let mut out = Vec::new();
    while let Some(token) = lexer.next().unwrap() {
        out.push((token.kind, token.bytes(source)));
    }
    out
}

#[test]
fn delimiters_whitespace_and_comments_split_tokens() {
    use TokenKind::*;
    let source = b"3 0 obj<</A[1 2.5(x)<41>]%c\r/B{}>>\x00\x0c\tendobj) >";
    assert_eq!(
        tokens(source),
        [
            (Number, &b"3"[..]),
            (Number, b"0"),
            (Word, b"obj"),
            (DictOpen, b"<<"),
            (Name, b"/A"),
            (ArrayOpen, b"["),
            (Number, b"1"),
            (Number, b"2.5"),
            (LiteralString, b"(x)"),
            (HexString, b"<41>"),
            (ArrayClose, b"]"),
            (Name, b"/B"),
            (BraceOpen, b"{"),
            (BraceClose, b"}"),
            (DictClose, b">>"),
            (Word, b"endobj"),
            (Word, b")"),
            (Word, b">"),
        ]
    );
    // The parse continues from a given position.
    let mut lexer = Lexer::new(source, 4);
    assert_eq!(lexer.next().unwrap().unwrap().span, 4..7);
}

#[test]
fn numbers_follow_section_7_3_3() {
    for number in [&b"1"[..], b"-2", b"+3", b"4.", b".5", b"-.5", b"007"] {
        assert!(number_syntax(number), "{number:?}");
    }
    for word in [
        &b"1e5"[..],
        b"1.2.3",
        b"--1",
        b"5-",
        b"+",
        b"-",
        b".",
        b"1..0",
        b"0x1",
    ] {
        assert!(!number_syntax(word), "{word:?}");
    }
    assert_eq!(integer(b"-9223372036854775808").unwrap(), i64::MIN);
    assert_eq!(integer(b"+17").unwrap(), 17);
    let error = integer(b"18446744073386459286").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(error.message.contains("i64"), "{error}");
    assert_eq!(real(b"4.").unwrap(), 4.0);
    assert_eq!(real(b"-.5").unwrap(), -0.5);
    let huge = [b"1".repeat(400), b".0".to_vec()].concat();
    assert_eq!(real(&huge).unwrap_err().kind, ErrorKind::Malformed);
}

#[test]
fn names_expand_hex_escapes() {
    assert_eq!(name(b"A#20B").unwrap(), b"A B");
    assert_eq!(name(b"Lime#20Green").unwrap(), b"Lime Green");
    assert_eq!(name(b"").unwrap(), b"");
    for broken in [&b"A#ZZ"[..], b"A#4", b"A#", b"A#00B"] {
        assert_eq!(
            name(broken).unwrap_err().kind,
            ErrorKind::Malformed,
            "{broken:?}"
        );
    }
    // `#4 ` ends the name at the space: the token `/A#4`.
    assert_eq!(
        tokens(b"/A#4 B"),
        [(TokenKind::Name, &b"/A#4"[..]), (TokenKind::Word, b"B")]
    );
}

#[test]
fn literal_strings_follow_table_3() {
    assert_eq!(literal(br"a\n\r\t\b\f\(\)\\"), b"a\n\r\t\x08\x0c()\\");
    assert_eq!(literal(br"\101\7\0011"), b"A\x07\x011");
    // The high bits beyond a byte are dropped.
    assert_eq!(literal(br"\777"), [0xff]);
    assert_eq!(literal(br"\q"), b"q");
    assert_eq!(literal(b"a\\\r\nb\\\nc\\\rd"), b"abcd");
    assert_eq!(literal(b"a\rb\r\nc\nd"), b"a\nb\nc\nd");
    assert_eq!(
        tokens(br"(a(b)\)c) x"),
        [
            (TokenKind::LiteralString, &br"(a(b)\)c)"[..]),
            (TokenKind::Word, b"x")
        ]
    );
}

#[test]
fn hex_strings_skip_whitespace_and_pad() {
    assert_eq!(hex(b"41 4 2\n4").unwrap(), b"AB@");
    assert_eq!(hex(b"").unwrap(), b"");
    assert_eq!(hex(b"4G").unwrap_err().kind, ErrorKind::Malformed);
}

/// An unclosed string is a boundary: a lexer error with the offset of the start of the string.
#[test]
fn unterminated_strings_are_boundary_errors() {
    for (source, offset) in [
        (&b"1 (abc"[..], 2),
        (b"x (a(b)", 2),
        (br"(a\)", 0),
        (b"[ <41", 2),
    ] {
        let mut lexer = Lexer::new(source, 0);
        let error = loop {
            match lexer.next() {
                Ok(Some(_)) => {}
                Ok(None) => panic!("{source:?}"),
                Err(error) => break error,
            }
        };
        assert_eq!(error.kind, ErrorKind::Malformed);
        assert!(error.message.contains("unclosed"), "{error}");
        assert_eq!(error.offset, Some(offset), "{source:?}");
    }
}

/// Catches the parity counted with white space, the first byte treated as a pair, the partner
/// skipped past the end.
///
///
#[test]
fn hex_go_on_point() {
    let mut closed: Vec<Vec<u8>> = [
        "48G5", "4G", "485G", "G", "48G", "4865G", "48GG", "48G 5", "48 G 5", " 48G5", "48G5 ",
    ]
    .iter()
    .map(|raw| raw.as_bytes().to_vec())
    .collect();
    for white in [0_u8, 9, 10, 12, 13, 32] {
        closed.push([b"48G".as_slice(), &[white], b"5"].concat());
    }
    for raw in &closed {
        assert_eq!(hex_go_on(raw), None, "{:?}", String::from_utf8_lossy(raw));
    }
    // The offset: one past the invalid byte (it is the first byte, or the second of its
    // pair), or one past its partner.
    let inside: [(&str, usize); 9] = [
        ("G5", 1),
        ("GG", 1),
        ("G865", 1),
        ("4G5", 2),
        ("48G55", 4),
        ("48GG65", 4),
        ("48G B 5", 5),
        ("48G(B)5", 4),
        ("4848G55", 6),
    ];
    for (raw, offset) in inside {
        assert_eq!(hex_go_on(raw.as_bytes()), Some(offset), "{raw}");
    }
}

/// One row per shape of a content word that starts like a number; the values, the rest and the
/// class are the measured gs readings (`s1160_place` for the values the clamped `k` probe leaves
/// open).
#[test]
fn gs_words_by_shape() {
    use GsNumber::{Int, Real};
    // The word, the number, the length of the number prefix (the word read after it starts
    // there), silent.
    let read: [(&[u8], GsNumber, usize, bool); 14] = [
        (b"1f", Int(1), 1, false),
        (b"60.0re", Real(60.0), 4, false),
        (b"16#32", Int(16), 2, false),
        (b"5e1f", Real(50.0), 3, false),
        (b"5ef", Real(0.0), 2, false),
        (b"5e", Real(0.0), 2, true),
        (b".", Real(0.0), 1, true),
        (b"-.", Real(0.0), 2, true),
        (b"0.5-2", Real(0.5), 5, false),
        (b"1.2.3", Real(0.0), 5, false),
        (b"++5", Int(5), 3, true),
        (b"+-5", Int(-5), 3, true),
        (b"-+5", Int(-5), 3, false),
        (b"--5", Int(0), 3, false),
    ];
    for (word, number, rest, silent) in read {
        let name = String::from_utf8_lossy(word);
        let expected = GsWord {
            number,
            rest,
            silent,
        };
        assert_eq!(gs_word(word), Some(expected), "{name}");
    }
    for word in [
        &b"5*"[..],
        b"1..2",
        b"+++5",
        b"5-x",
        b"-f",
        b"5e1-",
        b"1null",
        b"1BI",
    ] {
        assert_eq!(gs_word(word), None, "{}", String::from_utf8_lossy(word));
    }
}
