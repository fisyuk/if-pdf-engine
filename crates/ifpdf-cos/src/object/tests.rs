//! Parsing values: references, dictionaries, a repeated key, nesting and value errors.
use super::*;
use crate::ErrorKind;

fn parse(source: &[u8]) -> Result<(Object, Vec<Warning>), Error> {
    parse_with(source, &Limits::default())
}

fn parse_with(source: &[u8], limits: &Limits) -> Result<(Object, Vec<Warning>), Error> {
    let mut values = Values::new(
        Lexer::new(source, 0),
        Some(ObjId::new(7, 0)),
        limits,
        |at| 100 + at,
    );
    let value = values.single()?;
    Ok((value, values.warnings))
}

fn value(source: &[u8]) -> Object {
    let (value, warnings) = parse(source).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    value
}

#[test]
fn scalars_arrays_and_references() {
    assert_eq!(value(b"null"), Object::Null);
    assert_eq!(value(b" true "), Object::Bool(true));
    assert_eq!(value(b"-12"), Object::Int(-12));
    let Object::Real(real) = value(b"0.50") else {
        panic!()
    };
    assert_eq!((real.lexeme(), real.value()), (&b"0.50"[..], 0.5));
    assert_eq!(value(b"(a\\)b)"), Object::Str(b"a)b".to_vec()));
    assert_eq!(value(b"<414>"), Object::Str(b"A@".to_vec()));
    assert_eq!(value(b"/A#42"), Object::Name(Name::new("AB")));
    assert_eq!(
        value(b"[1 0 R 0 0 R 4294967295 65535 R 2 3]"),
        Object::Array(vec![
            Object::Ref(ObjId::new(1, 0)),
            Object::Ref(ObjId::new(0, 0)),
            Object::Ref(ObjId::new(u32::MAX, u16::MAX)),
            Object::Int(2),
            Object::Int(3),
        ])
    );
    let Object::Dict(dict) = value(b"<</Type/Page/Kids[4 0 R]/N 1>>") else {
        panic!()
    };
    assert_eq!(dict.len(), 3);
    assert_eq!(dict.get(b"Type"), Some(&Object::Name(Name::new("Page"))));
    assert_eq!(dict.get(b"N").and_then(Object::as_int), Some(1));
    assert_eq!(dict.get(b"Missing"), None);
}

/// §7.3.7 is violated, Ghostscript takes the first value: case 2.
#[test]
fn duplicate_key_keeps_the_first_value_and_warns() {
    let (value, warnings) = parse(b"<< /ca 0.2 /K [1] /ca 1 /K [2] >>").unwrap();
    let dict = value.as_dict().unwrap();
    assert_eq!(dict.len(), 2);
    assert!(matches!(dict.get(b"ca"), Some(Object::Real(real)) if real.value() == 0.2));
    assert_eq!(dict.get(b"K"), Some(&Object::Array(vec![Object::Int(1)])));
    assert_eq!(warnings.len(), 2);
    assert_eq!(warnings[0].code, "pdf.duplicate_key");
    assert!(warnings[0].text.contains("/ca"), "{}", warnings[0]);
    assert_eq!(warnings[0].object, Some(ObjId::new(7, 0)));
    assert_eq!(warnings[0].offset, Some(100 + 18));
    // The value of a repeat is parsed: its error is a value error.
    assert_eq!(
        parse(b"<< /A 1 /A 1e0 >>").unwrap_err().kind,
        ErrorKind::Malformed
    );
}

/// With `RepairKind::Number` the six exponent forms gs reads are reals of the `f64` that
/// `str::parse` gives for the token, one `pdf.repair_number`; without the kind the refusal as
/// before; what gs does not read as a number and an infinite value stay refusals.
#[test]
fn exponent_numbers_with_the_kind() {
    let numbers = |source: &[u8]| {
        let mut values = Values::new(
            Lexer::new(source, 0),
            Some(ObjId::new(7, 0)),
            &Limits::default(),
            |at| 100 + at,
        )
        .numbers(true);
        let value = values.single()?;
        Ok::<_, Error>((value, values.warnings))
    };
    for token in ["5e1", "5E+1", ".5e2", "5.e1", "5000e-2", "-3.05176e-05"] {
        let (value, warnings) = numbers(format!("[{token}]").as_bytes()).unwrap();
        let Object::Array(items) = value else {
            panic!("{token}: {value:?}")
        };
        let expected = token.parse::<f64>().unwrap();
        assert!(
            matches!(items.as_slice(), [Object::Real(real)] if real.value() == expected),
            "{token}: {items:?}"
        );
        assert_eq!(warnings.len(), 1, "{token}");
        assert_eq!(warnings[0].code, "pdf.repair_number", "{token}");
        assert_eq!(warnings[0].offset, Some(101), "{token}");
    }
    let error = parse(b"[5e1]").unwrap_err();
    assert!(error.message.contains("unknown word '5e1'"), "{error}");
    for (token, text) in [
        ("5e", "unknown word"),
        ("16#32", "unknown word"),
        ("1e+", "unknown word"),
        ("1e400", "real number out of range"),
    ] {
        let error = numbers(format!("[{token}]").as_bytes()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{token}");
        assert!(error.message.contains(text), "{token}: {error}");
    }
}

/// Unsigned references out of range are `null`, `#00` is the byte 0x00; one warning of each code
/// per value, at the first place.
#[test]
fn references_out_of_range_and_nul_names_are_read() {
    for (source, read, code, at) in [
        (
            &b"[3 70000 R 3 70001 R]"[..],
            Object::Array(vec![Object::Null, Object::Null]),
            "pdf.reference_range",
            1,
        ),
        (
            b"<< /Pg 18446744073386459286 0 R >>",
            Object::Dict(Dict::new(vec![(Name::new("Pg"), Object::Null)])),
            "pdf.reference_range",
            7,
        ),
        (
            b"<< /A#00B /C#00 >>",
            Object::Dict(Dict::new(vec![(
                Name::new(*b"A\0B"),
                Object::Name(Name::new(*b"C\0")),
            )])),
            "pdf.name_nul",
            3,
        ),
    ] {
        let (value, warnings) = parse(source).unwrap();
        assert_eq!(value, read, "{source:?}");
        assert_eq!(warnings.len(), 1, "{source:?}: {warnings:?}");
        assert_eq!(warnings[0].code, code, "{source:?}");
        assert_eq!(warnings[0].offset, Some(100 + at), "{source:?}");
    }
}

#[test]
fn value_errors_carry_object_and_offset() {
    for (source, at, text) in [
        (&b"[1 18446744073386459286]"[..], 3, "i64"),
        (b"<< /A#ZZ 1 >>", 3, "#xx"),
        (b"[1e0]", 1, "1e0"),
        (b"[1..0]", 1, "1..0"),
        (b"[-1 0 R]", 1, "invalid reference"),
        (b"{1}", 0, "curly"),
        (b"[<4G>]", 1, "invalid character in a hexadecimal"),
        (b"<< 1 2 >>", 3, "key"),
        (b"<< /A >>", 3, "has no value"),
        (b"[1 R]", 3, "R"),
        (b"1 2", 2, "extra"),
        (b"<< >> stream", 6, "stream"),
        (b"", 0, "missing object value"),
    ] {
        let error = parse(source).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{source:?}");
        assert_eq!(error.object, Some(ObjId::new(7, 0)), "{source:?}");
        assert_eq!(error.offset, Some(100 + at), "{source:?}: {error}");
        assert!(error.message.contains(text), "{source:?}: {error}");
    }
}

#[test]
fn nesting_deeper_than_64_is_a_limit() {
    let nested = |depth: usize| [b"[".repeat(depth), b"1".to_vec(), b"]".repeat(depth)].concat();
    value(&nested(64));
    let error = parse(&nested(65)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert_eq!(error.offset, Some(100 + 64));
}

/// A repeated key is looked up in a set: a dictionary of 300 000 keys with a repeat at the end is
/// parsed in linear time, not quadratic (principle 7).
#[test]
fn large_dictionaries_are_parsed_in_linear_time() {
    const KEYS: usize = 300_000;
    let mut source = b"<<".to_vec();
    for key in 0..KEYS {
        source.extend_from_slice(format!("/K{key} {key} ").as_bytes());
    }
    source.extend_from_slice(b"/K0 1 >>");
    let started = std::time::Instant::now();
    let (value, warnings) = parse(&source).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(value.as_dict().unwrap().len(), KEYS);
    assert_eq!(value.as_dict().unwrap().get(b"K0"), Some(&Object::Int(0)));
    assert_eq!(warnings.len(), 1);
    assert!(elapsed < std::time::Duration::from_secs(20), "{elapsed:?}");
}

/// The limit of items of one array or dictionary — `Limit` with the offset of the item.
#[test]
fn items_beyond_the_limit_are_a_limit() {
    let limits = Limits {
        items: 3,
        ..Limits::default()
    };
    parse_with(b"[1 2 3]", &limits).unwrap();
    parse_with(b"<</A 1/B 2/C 3>>", &limits).unwrap();
    for (source, at) in [(&b"[1 2 3 4]"[..], 7), (b"<</A 1/B 2/C 3/D 4>>", 14)] {
        let error = parse_with(source, &limits).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{source:?}");
        assert_eq!(error.offset, Some(100 + at), "{source:?}");
    }
}

/// `Limits::value_items` is the sum of the items of arrays and the pairs of dictionaries of the
/// whole value, the bound is inclusive; beyond it — `Limit` with the object and the offset of the
/// item.
#[test]
fn value_items_bound_the_whole_value() {
    let limits = Limits {
        value_items: 6,
        ..Limits::default()
    };
    // Exactly 6: an array of 6 items; 2 + 4 in the nested ones; 2 pairs and 4 items.
    parse_with(b"[1 2 3 4 5 6]", &limits).unwrap();
    parse_with(b"[[1 2] [3 4]]", &limits).unwrap();
    parse_with(b"<</A [1 2] /B [3 4]>>", &limits).unwrap();
    // A repeated key is also parsed and counted.
    parse_with(b"<</A 1 /A 2 /A 3 /A 4 /A 5 /A 6>>", &limits).unwrap();
    for (source, at) in [
        (&b"[1 2 3 4 5 6 7]"[..], 13),
        (b"[[1 2] [3 4 5]]", 12),
        (b"<</A [1 2] /B [3 4 5]>>", 19),
    ] {
        let error = parse_with(source, &limits).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{source:?}");
        assert!(
            error.message.contains("too many elements in a PDF value"),
            "{error}"
        );
        assert_eq!(error.object, Some(ObjId::new(7, 0)), "{source:?}");
        assert_eq!(error.offset, Some(100 + at), "{source:?}");
    }
}

/// An array of exactly `value_items` items by default (1 000 000) is accepted.
#[test]
fn an_array_of_exactly_value_items_is_accepted() {
    let limits = Limits::default();
    let mut source = b"[".to_vec();
    source.extend(b"0 ".repeat(limits.value_items));
    source.push(b']');
    let (value, _) = parse_with(&source, &limits).unwrap();
    let Object::Array(items) = value else {
        panic!("not an array")
    };
    assert_eq!(items.len(), limits.value_items);
    let mut over = b"[[0] ".to_vec();
    over.extend(b"0 ".repeat(limits.value_items - 1));
    over.push(b']');
    assert_eq!(
        parse_with(&over, &limits).unwrap_err().kind,
        ErrorKind::Limit
    );
}

/// The index of a large dictionary finds the same as a walk over the pairs: each key — the value of
/// the first occurrence, a foreign key — nothing. The index bounds are 31, 32 and 33 pairs.
#[test]
fn a_large_dictionary_finds_every_key_like_a_small_one() {
    for pairs in [1usize, 31, 32, 33, 200] {
        let mut source = b"<<".to_vec();
        // Keys out of order and of different length; a repeat of the first key at the end.
        for key in (0..pairs).rev() {
            source.extend_from_slice(format!("/K{} {key} ", key * 7919 % 1000).as_bytes());
        }
        source.extend_from_slice(format!("/K{} -1 >>", (pairs - 1) * 7919 % 1000).as_bytes());
        let (value, warnings) = parse(&source).unwrap();
        let dict = value.as_dict().unwrap();
        assert_eq!(dict.len(), pairs);
        assert_eq!(warnings.len(), 1);
        for (name, object) in dict.iter() {
            assert_eq!(dict.get(name.as_bytes()), Some(object), "{pairs}");
        }
        for absent in [&b""[..], b"K", b"K1000", b"K00", b"k0", b"\xff"] {
            let by_pairs = dict
                .iter()
                .find(|(name, _)| name.as_bytes() == absent)
                .map(|(_, object)| object);
            assert_eq!(dict.get(absent), by_pairs, "{pairs}");
        }
    }
}

/// A key lookup in a large dictionary is O(log n): 20 000 lookups in a dictionary of 300 000 pairs.
/// By a walk that is 3·10⁹ name comparisons.
#[test]
fn key_lookup_in_a_large_dictionary_is_logarithmic() {
    const KEYS: usize = 300_000;
    let mut source = b"<<".to_vec();
    for key in 0..KEYS {
        source.extend_from_slice(format!("/K{key:07} {key} ").as_bytes());
    }
    source.extend_from_slice(b">>");
    let (value, _) = parse(&source).unwrap();
    let dict = value.as_dict().unwrap();
    let started = std::time::Instant::now();
    for lookup in 0..20_000usize {
        let key = KEYS - 1 - lookup;
        let name = format!("K{key:07}");
        assert_eq!(dict.get(name.as_bytes()), Some(&Object::Int(key as i64)));
    }
    let elapsed = started.elapsed();
    assert!(elapsed < std::time::Duration::from_secs(5), "{elapsed:?}");
}

/// A key quote in the text of a warning is at most 64 bytes: a key of 64 bytes — whole; of 65 and
/// of 1 000 000 — the first 64 bytes, '…' and the full length; a UTF-8 character at the boundary is
/// not cut.
#[test]
fn a_long_duplicate_key_is_quoted_with_its_length() {
    let warned = |key: &str| {
        let source = format!("<< /{key} 1 /{key} 2 >>");
        let (_, warnings) = parse(source.as_bytes()).unwrap();
        assert_eq!(warnings[0].code, "pdf.duplicate_key");
        warnings[0].text.clone()
    };
    let whole = "K".repeat(64);
    assert!(warned(&whole).contains(&format!("/{whole} ")));
    for len in [65, 1_000_000] {
        let text = warned(&"K".repeat(len));
        assert!(
            text.contains(&format!("/{}… ({len} bytes) ", "K".repeat(64))),
            "{text}"
        );
        assert!(text.len() < 200, "{}", text.len());
    }
    // 1 + 40 × 2 bytes: the 65th byte is a continuation of U+0416, the quote is 'K' and 31 of
    // U+0416.
    let text = warned(&format!("K{}", "Ж".repeat(40)));
    assert!(
        text.contains(&format!("/K{}… (81 bytes) ", "Ж".repeat(31))),
        "{text}"
    );
}

/// At most 16 warnings about a repeated key in one value, the rest — in one summary warning with
/// the same code and their number.
#[test]
fn duplicate_key_warnings_are_capped_per_value() {
    for repeats in [16, 17, 1_000] {
        let source = format!("<< /A 0 {}>>", "/A 1 ".repeat(repeats));
        let (value, warnings) = parse(source.as_bytes()).unwrap();
        assert_eq!(value.as_dict().unwrap().len(), 1);
        assert!(
            warnings
                .iter()
                .all(|warning| warning.code == "pdf.duplicate_key")
        );
        assert_eq!(warnings.len(), repeats.min(16) + usize::from(repeats > 16));
        if repeats > 16 {
            let summary = &warnings.last().unwrap().text;
            assert!(
                summary.contains(&format!(": {};", repeats - 16)),
                "{summary}"
            );
        }
    }
}

fn first_operand(source: &[u8]) -> (Result<(Object, Vec<Warning>), Error>, usize) {
    let mut lexer = Lexer::new(source, 0);
    let token = lexer.next().unwrap().unwrap();
    let result = operand(&mut lexer, token, &Limits::default());
    (result, lexer.position())
}

/// A content operand is parsed by the rules of values: the same value as that of `Values`, and
/// the lexer stands after the operand.
#[test]
fn operands_follow_the_value_rules() {
    for source in [
        &b"0.5 g"[..],
        b"<</MCID 0 /A [1 (x) <41>]>> BDC",
        b"[(A) -120 (B)] TJ",
        b"<</W 2 /H 2 /CS /G>> pop",
        b"true x",
    ] {
        let (result, position) = first_operand(source);
        let (object, warnings) = result.unwrap();
        assert!(warnings.is_empty());
        let end = source.iter().rposition(|byte| *byte == b' ').unwrap();
        assert_eq!(position, end, "{}", String::from_utf8_lossy(source));
        let (expected, _) = parse(&source[..end]).unwrap();
        assert_eq!(object, expected);
    }
}

/// A repeated key — the first value and `pdf.duplicate_key` with the offset in the slice; the
/// limits `items` and `depth` — `Limit`, as for object values.
#[test]
fn operand_duplicates_and_limits() {
    let (result, _) = first_operand(b"<</A 1 /A 2>> BDC");
    let (object, warnings) = result.unwrap();
    assert_eq!(object.as_dict().unwrap().get(b"A"), Some(&Object::Int(1)));
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].code, "pdf.duplicate_key");
    assert_eq!((warnings[0].object, warnings[0].offset), (None, Some(7)));

    let limits = Limits {
        items: 3,
        ..Limits::default()
    };
    let mut lexer = Lexer::new(b"[1 2 3 4] TJ", 0);
    let token = lexer.next().unwrap().unwrap();
    let error = operand(&mut lexer, token, &limits).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);

    let deep = format!("{}{} x", "[".repeat(70), "]".repeat(70));
    let (result, _) = first_operand(deep.as_bytes());
    assert_eq!(result.unwrap_err().kind, ErrorKind::Limit);

    let (result, position) = first_operand(b"[1 2");
    assert_eq!(result.unwrap_err().kind, ErrorKind::Malformed);
    assert_eq!(position, 4);
}

/// A quote of file bytes is public: up to 64 bytes as they are, longer — 64 bytes and the length.
#[test]
fn quote_is_public_and_bounded() {
    assert_eq!(crate::quote(b"SpotA"), "SpotA");
    let long = crate::quote(&[b'x'; 100]);
    assert_eq!(long, format!("{}… (100 bytes)", "x".repeat(64)));
}

fn real(lexeme: &[u8]) -> Real {
    let Object::Real(real) = value(lexeme) else {
        panic!("{}", String::from_utf8_lossy(lexeme))
    };
    real
}

//
#[test]
fn gs_reading_examples() {
    assert_eq!(real(b"1000010.97").gs(), (1_000_011.0, false));
    let (value, beyond) = real(b"1000010.90").gs();
    assert_eq!((f64::from(value), beyond), (1_000_010.875, false));
    assert_eq!(real(b"10.001953125").gs(), (10.0 + 1.0 / 512.0, false));
    // MediaBox `71.84` — 71,83999634 (§1.1).
    let (value, beyond) = real(b"71.84").gs();
    assert!(!beyond);
    assert!((f64::from(value) - 71.839_996_34).abs() < 5e-9, "{value}");
    assert_eq!(real(b"-0.5").gs(), (-0.5, false));
    assert_eq!(real(b".5").gs(), (0.5, false));
    assert_eq!(real(b"+5.").gs(), (5.0, false));
}

/// Long fractions: u = ⌊v·65535⌋ — 4625 for `0.070588235` and 5140 for `0.078431373`; for `f32`
/// of the exact `0.070588235` — 4626. `0.261699855` and `0.261715114` — u 17 150 and 17 151.
///
#[test]
fn gs_reading_long_fractions() {
    let u = |lexeme: &[u8]| (f64::from(real(lexeme).gs().0) * 65535.0).floor() as u32;
    assert_eq!(u(b"0.070588235"), 4625);
    assert_eq!(u(b"0.078431373"), 5140);
    assert_eq!(u(b"0.261699855"), 17150);
    assert_eq!(u(b"0.261715114"), 17151);
    let exact = (0.070_588_235f64 as f32, false);
    assert_ne!(real(b"0.070588235").gs(), exact);
    assert_eq!((f64::from(exact.0) * 65535.0).floor(), 4626.0);
}

/// The integer part is a signed 32-bit one: from 2³¹ — the gs limit, the value by the standard.
///
#[test]
fn gs_reading_limits() {
    assert_eq!(
        real(b"2147483647.5").gs(),
        (2_147_483_647.5f64 as f32, false)
    );
    assert!(!real(b"-2147483647.25").gs().1);
    for lexeme in [
        &b"2147483648.5"[..],
        b"-2147483648.0",
        b"3000000000.5",
        b"4294967296.0",
        b"4294967306.0",
        b"123450000000000000000678.5",
    ] {
        let real = real(lexeme);
        assert_eq!(real.gs(), (real.value() as f32, true), "{real:?}");
    }
    // Leading zeros of the integer part do not count.
    assert_eq!(real(b"0000000000002.5").gs(), (2.5, false));
}

/// A real token: a sign, digits before the point, the point, digits after.
fn random_real(state: &mut u64) -> Vec<u8> {
    let mut next = || {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    };
    let mut out = Vec::new();
    match next() % 3 {
        0 => out.push(b'-'),
        1 => out.push(b'+'),
        _ => {}
    }
    // more often short, sometimes long (beyond 2⁵³, more than 22 digits after the point, a token >
    // 22 bytes)
    let long = next() % 8 == 0;
    let int_digits = (next() % if long { 26 } else { 7 }) as usize;
    let frac_digits = (next() % if long { 30 } else { 7 }) as usize;
    let zeros = next() % 4 == 0;
    for i in 0..int_digits {
        let digit = if zeros && i == 0 { 0 } else { next() % 10 };
        out.push(b'0' + digit as u8);
    }
    out.push(b'.');
    for _ in 0..frac_digits {
        out.push(b'0' + (next() % 10) as u8);
    }
    if int_digits + frac_digits == 0 {
        out.push(b'0' + (next() % 10) as u8);
    }
    out
}

/// The fast parse of a real: bit for bit the same `f64` as `str::parse`, the same token and the
/// same `Real::gs` — for the value from the parse and for the fast path separately.
#[test]
fn real_fast_path_equals_parse() {
    let fixed: [&[u8]; 12] = [
        b".5",
        b"5.",
        b"-.25",
        b"+.5",
        b"-0.0",
        b"0.",
        b"-0.",
        b"9007199254740991.5",
        b"900719925474099.1",
        b"0.0000000000000000000001",
        b"1.00000000000000000000001",
        b"-123456789012345678901234567890.123456789",
    ];
    let mut state = 0x5137_0008u64;
    let mut fast = 0usize;
    let total = 1_000_000usize;
    for case in 0..total + fixed.len() {
        let lexeme = match fixed.get(case) {
            Some(lexeme) => lexeme.to_vec(),
            None => random_real(&mut state),
        };
        let text = std::str::from_utf8(&lexeme).unwrap();
        let want: f64 = text.parse().unwrap();
        if let Some(got) = crate::lexer::exact_real(&lexeme) {
            fast += 1;
            assert_eq!(got.to_bits(), want.to_bits(), "{text}");
        }
        assert_eq!(
            crate::lexer::real(&lexeme).unwrap().to_bits(),
            want.to_bits(),
            "{text}"
        );
        let parsed = real(&lexeme);
        assert_eq!(parsed.value().to_bits(), want.to_bits(), "{text}");
        assert_eq!(parsed.lexeme(), &lexeme[..], "{text}");
        let (gs, beyond) = gs_real(&lexeme).unwrap_or((want as f32, true));
        let (got, got_beyond) = parsed.gs();
        assert_eq!(
            (got.to_bits(), got_beyond),
            (gs.to_bits(), beyond),
            "{text}"
        );
    }
    assert!(fast > total / 2, "by the fast path {fast} of {total}");
}

/// A token in `Real` itself and on the heap: the same token, the same comparison and the same
/// `Debug` as the former `Vec<u8>` token.
#[test]
fn real_lexeme_short_and_long_compare_and_print_as_bytes() {
    for lexeme in [
        &b"1.5"[..],
        b"-1234567890.12345678901",
        b"-1234567890.123456789012",
    ] {
        let a = real(lexeme);
        assert_eq!(a.lexeme(), lexeme);
        assert_eq!(a, real(lexeme));
        assert_ne!(a, real(b"2.5"));
        let bytes: Vec<String> = lexeme.iter().map(u8::to_string).collect();
        let want = format!(
            "Real {{ lexeme: [{}], value: {:?} }}",
            bytes.join(", "),
            a.value()
        );
        assert_eq!(format!("{a:?}"), want);
    }
    let made = Real::new(0.1 + 0.2).unwrap();
    assert_eq!(made.lexeme(), b"0.30000000000000004");
    let long = Real::new(1e300).unwrap();
    assert_eq!(long.lexeme().len(), 303);
    assert_eq!(long.value(), 1e300);
}

/// A reading of a content operand: [`operand`] and its gs forms.
type OperandRead = fn(&mut Lexer<'_>, Token, &Limits) -> Result<(Object, Vec<Warning>), Error>;

/// The first operand of `source` read by `read` under `limits`, and where the lexer stands.
fn first_with(
    source: &[u8],
    limits: &Limits,
    read: OperandRead,
) -> (Result<(Object, Vec<Warning>), Error>, usize) {
    let mut lexer = Lexer::new(source, 0);
    let token = lexer.next().unwrap().unwrap();
    let result = read(&mut lexer, token, limits);
    (result, lexer.position())
}

/// The offset of the first hexadecimal string (a `<` that is not part of `<<`).
fn first_hex(source: &[u8]) -> usize {
    (0..source.len())
        .find(|&index| {
            source[index] == b'<'
                && source.get(index + 1) != Some(&b'<')
                && (index == 0 || source[index - 1] != b'<')
        })
        .unwrap()
}

/// Under the gs reading a hexadecimal string with an invalid character inside an array or a
/// dictionary operand is no item; the tokens after its bad pair are items of the same array or
/// dictionary, the `>` met later nothing, `>>` there at a key position the closer of the
/// dictionary. Each shape is read as its twin (the page 2 of the measured cases): the same
/// value, the lexer at the end of the shape, one warning `pdf.gs_repair` at the first bad
/// string, the twin's limits and errors. The shapes outside the measured reading fail at the
/// string. `operand` and object values of a file keep the error.
///
#[test]
fn gs_reading_of_a_bad_hexadecimal_string_inside_a_composite() {
    let gs = Object::operand_gs;
    let all = Limits::default();
    let items = |value_items| Limits {
        value_items,
        ..Limits::default()
    };
    let twins: [(&[u8], &[u8], Limits); 14] = [
        (b"[(A) <4Z> (B)]", b"[(A) (B)]", all),
        (b"[(A) <G(B) -500 (C)> (D)]", b"[(A) (B) -500 (C) (D)]", all),
        (b"[(A) <G(B)>(C)]", b"[(A) (B) (C)]", all),
        (b"[(A) <G(B)>]", b"[(A) (B)]", all),
        (b"[(A) <4Z> <G(B)> <G(C)> (D)]", b"[(A) (B) (C) (D)]", all),
        (b"[1 [<G2> 3]]", b"[1 [2 3]]", all),
        (b"<< <G/W> 2 >>", b"<< /W 2 >>", all),
        (b"<< <4Z> /A 1 >>", b"<< /A 1 >>", all),
        (b"<< /W <4Z> 2 >>", b"<< /W 2 >>", all),
        (b"<< /D <G[1 0]> >>", b"<< /D [1 0] >>", all),
        (b"<< /A <G/B>>", b"<< /A /B >>", all),
        (b"[(A) <4Z> (B)]", b"[(A) (B)]", items(2)),
        (b"[(A) <G(B)>]", b"[(A) (B)]", items(2)),
        (b"<< <4Z> /A 1 >>", b"<< /A 1 >>", items(1)),
    ];
    for (shape, twin, limits) in twins {
        let name = String::from_utf8_lossy(shape);
        let source = [shape, b" TJ"].concat();
        let (result, position) = first_with(&source, &limits, gs);
        let (object, warnings) = result.unwrap_or_else(|error| panic!("{name}: {error}"));
        let (expected, none) = first_with(twin, &limits, gs).0.unwrap();
        assert!(none.is_empty());
        assert_eq!(object, expected, "{name}");
        assert_eq!(position, shape.len(), "{name}");
        let found: Vec<_> = warnings.iter().map(|w| (w.code, w.offset)).collect();
        assert_eq!(found, [("pdf.gs_repair", Some(first_hex(shape)))], "{name}");
    }

    // The twin's error: a dropped value moves the pairing.
    for (shape, twin) in [
        (&b"<< /A <4Z> >>"[..], &b"<< /A >>"[..]),
        (b"<< /A <4Z> /B 1 >>", b"<< /A /B 1 >>"),
    ] {
        let error = first_with(shape, &all, gs).0.unwrap_err();
        let expected = first_with(twin, &all, gs).0.unwrap_err();
        assert_eq!(
            error.message,
            expected.message,
            "{}",
            String::from_utf8_lossy(shape)
        );
    }

    // `>>` at the `>` inside the array that is the operand: its own message, the lexer after it.
    let source = b"[(A) <G(B)>> (C)] TJ";
    let (result, position) = first_with(source, &all, gs);
    let error = result.unwrap_err();
    assert_eq!(error.message, lexer::HEX_CLOSED_BY_DICT_CLOSE);
    assert_eq!(error.offset, Some(5));
    assert_eq!(position, 12);

    //
    //
    for shape in [
        &b"<< /A <G/B /C>>>"[..],
        b"[(A) <G]> (B)]",
        b"[(A) <G(B> C)]",
        b"[(A) <G %>\n(B)]",
        b"[(A) <G<4Z>> (B)]",
        b"[(A) <G[<H1> ] (B)]",
        b"[(A) <G[1> 2] (B)]",
        // A token of the rest the reader rejects (item 2); the reference lookahead past
        // the `>` (item 3).
        b"[(A) <G)> (B)]",
        b"[<G1 %>\n0 R]",
    ] {
        let name = String::from_utf8_lossy(shape);
        let error = first_with(shape, &all, gs).0.unwrap_err();
        assert_eq!(error.message, lexer::HEX_CHARACTER, "{name}");
        assert_eq!(error.offset, Some(first_hex(shape)), "{name}");
    }

    // The dictionary of an inline image: the hexadecimal strings only.
    let inline = Object::inline_dict_gs;
    let (object, warnings) = first_with(b"<< /D [<4Z> 1 0] >>", &all, inline).0.unwrap();
    assert_eq!(object, value(b"<< /D [1 0] >>"));
    assert_eq!(warnings.len(), 1);
    let error = first_with(b"<< /W 5e0 >>", &all, inline).0.unwrap_err();
    let expected = first_with(b"<< /W 5e0 >>", &all, operand).0.unwrap_err();
    assert_eq!(error.message, expected.message);

    // As before: `operand` (a key that is not a name fails before its string is decoded) and
    // object values of a file.
    for (shape, message) in [
        (&b"[(A) <4Z> (B)]"[..], lexer::HEX_CHARACTER),
        (b"<< <G/W> 2 >>", "dictionary key is not a name"),
    ] {
        let error = first_with(shape, &all, operand).0.unwrap_err();
        assert_eq!(error.message, message);
    }
    assert_eq!(
        parse(b"[(A) <4Z> (B)]").unwrap_err().message,
        lexer::HEX_CHARACTER
    );
}

/// Under the gs reading a dictionary whose items do not pair is no item of its array or
/// dictionary, read as its twin (the page 2 of the measured cases) with one warning at its first
/// `<<`; as the operand itself it fails with its own message at its `<<`, the lexer after its
/// last `>>`. `>>` at the `>` of a bad string in an array held only by arrays drops that array
/// where its items do not pair. Every other fault and `operand` as before.
///
///
#[test]
fn gs_reading_drops_an_unpaired_dictionary() {
    let gs = Object::operand_gs;
    let all = Limits::default();
    let unpaired = |warning: &Warning| warning.text == lexer::DICT_UNPAIRED_ITEM;

    // As the twin, with one warning at the first dropped `<<`.
    for (shape, twin, at) in [
        (&b"[(A) << /B >> (C)]"[..], &b"[(A) (C)]"[..], 5),
        (b"<< /A [<< /B >>] >>", b"<< /A [] >>", 7),
        (b"<< << /k >> /A 1 >>", b"<< /A 1 >>", 3),
        (b"[<< /A >> << /B >>]", b"[]", 1),
    ] {
        let name = String::from_utf8_lossy(shape);
        let source = [shape, b" BDC"].concat();
        let (result, position) = first_with(&source, &all, gs);
        let (object, warnings) = result.unwrap_or_else(|error| panic!("{name}: {error}"));
        let (expected, none) = first_with(twin, &all, gs).0.unwrap();
        assert!(none.is_empty());
        assert_eq!(object, expected, "{name}");
        assert_eq!(position, shape.len(), "{name}");
        let found: Vec<_> = warnings
            .iter()
            .map(|w| (w.code, w.offset, unpaired(w)))
            .collect();
        assert_eq!(found, [("pdf.gs_repair", Some(at), true)], "{name}");
    }

    // Both warnings, each once: the bad string's at 5, the dropped dictionary's at 10.
    let (object, warnings) = first_with(b"[(A) <4Z> << /B >> (C)] TJ", &all, gs)
        .0
        .unwrap();
    assert_eq!(object, value(b"[(A) (C)]"));
    let found: Vec<_> = warnings
        .iter()
        .map(|w| (w.code, w.offset, unpaired(w)))
        .collect();
    assert_eq!(
        found,
        [
            ("pdf.gs_repair", Some(5), false),
            ("pdf.gs_repair", Some(10), true)
        ]
    );

    // As the operand itself: its own message at its `<<`, the lexer after its last `>>`.
    for shape in [
        &b"<< /A >>"[..],
        b"<< /A /B 1 >>",
        b"<< (k) /A >>",
        b"<< [/k 1] /A >>",
        b"<< << /k 1 >> /A >>",
        b"<< /A << /B >> >>",
        b"<< /A <4Z> >>",
        b"<< /A <4Z> /B 1 >>",
        b"<< 1 2 /A <G/B>>",
    ] {
        let name = String::from_utf8_lossy(shape);
        let source = [shape, b" BDC"].concat();
        let (result, position) = first_with(&source, &all, gs);
        let error = result.unwrap_err();
        assert_eq!(error.message, lexer::DICT_UNPAIRED, "{name}");
        assert_eq!(error.offset, Some(0), "{name}");
        assert_eq!(position, shape.len(), "{name}");
    }

    // D2: the nested array whose items do not pair is no item; the lexer after the holder's `]`.
    for (shape, twin, end) in [
        (&b"[12 [<G6>> 3]]"[..], &b"[12 3]"[..], 13),
        (b"[(A) [(B) <G(C)>> (D)] (E)]", b"[(A) (D)]", 22),
    ] {
        let name = String::from_utf8_lossy(shape);
        let (result, position) = first_with(shape, &all, gs);
        let (object, warnings) = result.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(object, value(twin), "{name}");
        assert_eq!(position, end, "{name}");
        let found: Vec<_> = warnings
            .iter()
            .map(|w| (w.code, w.offset, unpaired(w)))
            .collect();
        assert_eq!(
            found,
            [("pdf.gs_repair", Some(first_hex(shape)), false)],
            "{name}"
        );
    }

    //

    // Kept: an unclosed dictionary, any other fault of an item.
    let error = first_with(b"<< /A", &all, gs).0.unwrap_err();
    assert_eq!(error.message, "unclosed array or dictionary");
    let error = first_with(b"<< /A foo /B >>", &all, gs).0.unwrap_err();
    assert_eq!(error.message, "unknown word 'foo' in the value");

    // The limits see every key position read, after the deferred fault at `1`.
    let one = Limits {
        items: 1,
        ..Limits::default()
    };
    let error = first_with(b"<< 1 2 3 4 >>", &one, gs).0.unwrap_err();
    assert_eq!(
        (error.message.as_str(), error.offset),
        ("too many elements in a PDF array or dictionary", Some(7))
    );

    // The dictionary of an inline image.
    let error = first_with(b"<< /W 2 /X >>", &all, Object::inline_dict_gs)
        .0
        .unwrap_err();
    assert_eq!(error.message, lexer::DICT_UNPAIRED);

    // `operand`: the first fault's message, as before.
    for (shape, message) in [
        (&b"<< /A >>"[..], "dictionary key has no value"),
        (b"<< /A /B 1 >>", "dictionary key is not a name"),
        (b"[(A) << /B >> (C)]", "dictionary key has no value"),
    ] {
        let error = first_with(shape, &all, operand).0.unwrap_err();
        assert_eq!(error.message, message, "{}", String::from_utf8_lossy(shape));
    }
}

/// Under the gs reading a `]` closes the innermost open dictionary as an array of the items read
/// since its `<<`, at any depth, the lexer after it (a `>>` written for that dictionary is left to
/// the holder, here the run); `>>` at the `>` of a bad string in an array below the operand's own
/// drops the array whose items do not pair and reads one whose items pair as a dictionary,
/// whatever its holders; a `]` at the own level of an inline image dictionary is no item. One
/// warning per value; `operand` refuses as before.
///
///
///
#[test]
fn gs_reading_closes_the_innermost_composite() {
    let gs = Object::operand_gs;
    let all = Limits::default();
    let closed = |warnings: &[Warning]| {
        warnings
            .iter()
            .filter(|w| w.code == "pdf.gs_repair" && w.text == lexer::DICT_CLOSED_BY_ARRAY_CLOSE)
            .count()
    };
    // The shape, the value it reads as, what follows the lexer, the D2 (a) warnings.
    for (shape, twin, after, warned) in [
        (&b"<< 12 3 ] 0 d"[..], &b"[12 3]"[..], &b"0 d"[..], 1),
        (b"<< /A 1 ] >>", b"[/A 1]", b">>", 1),
        (b"<< /A << /B 1 ] >> >>", b"<< /A [/B 1] >>", b">>", 1),
        (b"<< ] /A 1 >>", b"[]", b"/A 1 >>", 1),
        (
            b"<< /A << /B 1 ] /C << 2 ] >>",
            b"<< /A [/B 1] /C [2] >>",
            b"",
            1,
        ),
        (b"<< /A [<G1>> 2] >> BDC", b"[/A 2]", b">> BDC", 1),
        (b"<< /A [/B <G1>> 2] >>", b"[/A << /B 1 >> 2]", b">>", 1),
        (b"[12 [/A <G6>> 3]] d", b"[12 << /A 6 >> 3]", b"] d", 0),
        (b"[12 [/A 1 /A <G6>> 3]] d", b"[12 << /A 1 >> 3]", b"] d", 0),
    ] {
        let name = String::from_utf8_lossy(shape);
        let (result, position) = first_with(shape, &all, gs);
        let (object, warnings) = result.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(object, value(twin), "{name}");
        assert_eq!(shape[position..].trim_ascii_start(), after, "{name}");
        assert_eq!(closed(&warnings), warned, "{name}: {warnings:?}");
    }
    // The repeated key of the pairing items is warned once, as a dictionary's
    // (`duplicate_key_keeps_the_first_value_and_warns`).
    let (result, _) = first_with(b"[12 [/A 1 /A <G6>> 3]] d", &all, gs);
    let warnings = result.unwrap().1;
    let repeats = warnings.iter().filter(|w| w.code == "pdf.duplicate_key");
    assert_eq!(repeats.count(), 1, "{warnings:?}");

    // The dictionary of an inline image: a `]` at its own level is no item.
    let source = b"<< /W 2 /H 2 ] /BPC 8 >>";
    let (result, position) = first_with(source, &all, Object::inline_dict_gs);
    let (object, warnings) = result.unwrap();
    assert_eq!(object, value(b"<< /W 2 /H 2 /BPC 8 >>"));
    assert_eq!(position, source.len());
    let stray: Vec<_> = warnings.iter().map(|w| (w.code, w.text.as_str())).collect();
    assert_eq!(stray, [("pdf.gs_repair", lexer::STRAY_ARRAY_CLOSE)]);

    // `operand` refuses as before.
    for shape in [&b"<< 12 3 ] 0 d"[..], b"<< /A [<G1>> 2] >> BDC"] {
        let name = String::from_utf8_lossy(shape);
        assert!(first_with(shape, &all, operand).0.is_err(), "{name}");
    }
}

/// Under the gs reading a content name holding `#00` and a reference out of range up to
/// 4294967299 are read as in an object (the warnings of
/// `references_out_of_range_and_nul_names_are_read`), and a word in exponent form beyond the
/// 32-bit float range is the real 0 (`3e38`, within it, keeps its value). `operand` and the
/// object path keep their errors. Catches the content flag kept under the gs reading, the D6
/// bounds off by one or open, the f64 bound instead of the f32 one, the object path changed.
///
#[test]
fn gs_reading_of_names_references_and_exponents() {
    let all = Limits::default();
    let read = |source: &[u8], how: OperandRead| first_with(source, &all, how).0;
    let codes = |warnings: &[Warning]| warnings.iter().map(|w| w.code).collect::<Vec<_>>();

    let (object, warnings) = read(b"[/A#00]", Object::operand_gs).unwrap();
    assert_eq!(
        object,
        Object::Array(vec![Object::Name(Name::new(*b"A\0"))])
    );
    assert_eq!(codes(&warnings), ["pdf.name_nul"]);
    let error = read(b"[/A#00]", operand).unwrap_err();
    assert!(error.message.contains("#00 in a name"), "{error}");

    for source in [
        &b"[1 70000 R]"[..],
        b"[4294967299 0 R]",
        b"[1 4294967299 R]",
    ] {
        let name = String::from_utf8_lossy(source);
        let (object, warnings) = read(source, Object::operand_gs).unwrap();
        assert_eq!(object, Object::Array(vec![Object::Null]), "{name}");
        assert_eq!(codes(&warnings), ["pdf.reference_range"], "{name}");
    }
    // Beyond 4294967299, bare or an item of an array operand, null with its own warning;
    // nested or in a dictionary an error.
    let beyond = |warnings: &[Warning]| {
        warnings.len() == 1
            && warnings[0].code == "pdf.gs_repair"
            && warnings[0].text.ends_with(crate::lexer::REFERENCE_BEYOND)
    };
    for (source, expected) in [
        (&b"[4294967300 0 R]"[..], Object::Array(vec![Object::Null])),
        (b"[1 4294967300 R]", Object::Array(vec![Object::Null])),
        (
            b"[(A) 1 0 99999999999 R]",
            Object::Array(vec![
                Object::Str(b"A".to_vec()),
                Object::Int(1),
                Object::Null,
            ]),
        ),
        (
            b"[99999999999999999999 0 R]",
            Object::Array(vec![Object::Null]),
        ),
        (b"99999999999999999999 0 R", Object::Null),
    ] {
        let name = String::from_utf8_lossy(source);
        let (object, warnings) = read(source, Object::operand_gs).unwrap();
        assert_eq!(object, expected, "{name}");
        assert!(beyond(&warnings), "{name}: {warnings:?}");
        assert!(read(source, operand).is_err(), "{name}");
    }
    for source in [&b"[[1 4294967300 R]]"[..], b"<</A 1 4294967300 R>>"] {
        let name = String::from_utf8_lossy(source);
        assert!(read(source, Object::operand_gs).is_err(), "{name}");
    }
    let error = read(b"<</W 1 4294967300 R>>", Object::inline_dict_gs).unwrap_err();
    assert!(error.message.contains("invalid reference N G R"), "{error}");
    assert!(read(b"[1 70000 R]", operand).is_err());

    // An integer beyond 64 bits that is the operand itself is the real of its value; inside an
    // array or a dictionary an error, as with `operand`.
    let long = format!("1{}", "0".repeat(30));
    let (object, warnings) = read(long.as_bytes(), Object::operand_gs).unwrap();
    assert!(
        matches!(&object, Object::Real(real) if real.value() == 1e30),
        "{object:?}"
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].text, crate::lexer::INTEGER_AS_REAL);
    for source in [format!("[{long}]"), format!("<</A {long}>>")] {
        let error = read(source.as_bytes(), Object::operand_gs).unwrap_err();
        assert!(
            error.message.contains("integer out of i64 range"),
            "{source}: {error}"
        );
    }
    let error = read(long.as_bytes(), operand).unwrap_err();
    assert!(
        error.message.contains("integer out of i64 range"),
        "{error}"
    );

    for (word, expected) in [
        ("1e400", 0.0),
        ("-1e400", 0.0),
        ("1e39", 0.0),
        ("3e38", 3e38),
    ] {
        let (object, warnings) = read(word.as_bytes(), Object::operand_gs).unwrap();
        assert!(
            matches!(&object, Object::Real(real) if real.value() == expected),
            "{word}: {object:?}"
        );
        assert_eq!(codes(&warnings), ["pdf.repair_number"], "{word}");
    }
    let mut values = Values::new(Lexer::new(b"1e400", 0), None, &all, |at| at).numbers(true);
    let error = values.single().unwrap_err();
    assert!(
        error.message.contains("real number out of range"),
        "{error}"
    );
}

/// T2 (`s1165_more`, `pl_i357r5`, `pl_i512`, `pl_i600`; gs drops the first 256 characters of a
/// content number token, repeating while 256 or more remain). (a) A valid number of 256 characters
/// keeps its value under both readers, with the length warning; 255 characters have none. (b)
/// Under `operand_gs` an unsigned integer token beyond the f64 range is read from what follows its
/// first 256·(N div 256) characters; nothing left is null with the drop warning. A signed token,
/// an array item and `operand` keep the refusal. Catches the bound off by one, the chunk count
/// wrong, (b) applied to signed tokens, inside arrays or without the gs reading.
///
#[test]
fn long_number_tokens() {
    let all = Limits::default();
    let read = |source: &[u8], how: OperandRead| first_with(source, &all, how).0;
    let long = |warnings: &[Warning]| {
        warnings
            .iter()
            .filter(|w| w.code == "pdf.gs_limit" && w.text.ends_with(crate::lexer::LONG_NUMBER))
            .count()
    };
    let half = |length: usize| [b"0.5".as_slice(), &vec![b'0'; length - 3]].concat();
    let value = |object: &Object| match object {
        Object::Real(real) => Some(real.value),
        _ => None,
    };
    let how: [(&str, OperandRead); 2] = [("operand", operand), ("operand_gs", Object::operand_gs)];
    for (name, how) in how {
        let (object, warnings) = read(&half(256), how).unwrap();
        assert_eq!(value(&object), Some(0.5), "{name}");
        assert_eq!(long(&warnings), 1, "{name}: {warnings:?}");
        assert!(
            warnings[0]
                .text
                .starts_with("number token of 256 characters")
        );
        let (object, warnings) = read(&half(255), how).unwrap();
        assert_eq!(value(&object), Some(0.5), "{name}");
        assert!(warnings.is_empty(), "{name}: {warnings:?}");
    }
    let digits = |head: &[u8], zeros: usize, tail: &[u8]| [head, &vec![b'0'; zeros], tail].concat();
    let beyond = |warnings: &[Warning], end: &str| {
        warnings.iter().any(|w| {
            w.code == "pdf.gs_repair"
                && w.text.contains(crate::lexer::BEYOND_F64)
                && w.text.ends_with(end)
        })
    };
    let (object, warnings) = read(&digits(b"1", 400, b""), Object::operand_gs).unwrap();
    assert_eq!(object, Object::Int(0));
    assert!(beyond(&warnings, "the rest read as 0"), "{warnings:?}");
    let nines = [vec![b'9'; 256], digits(b"", 100, b"5")].concat();
    let (object, warnings) = read(&nines, Object::operand_gs).unwrap();
    assert_eq!(object, Object::Int(5));
    assert!(beyond(&warnings, "the rest read as 5"), "{warnings:?}");
    let (object, warnings) = read(&digits(b"1", 511, b""), Object::operand_gs).unwrap();
    assert_eq!(object, Object::Null);
    assert!(
        beyond(&warnings, crate::lexer::NUMBER_DROPPED),
        "{warnings:?}"
    );
    for (source, how) in [
        (digits(b"-1", 400, b""), Object::operand_gs as OperandRead),
        (digits(b"[1", 400, b"]"), Object::operand_gs),
        (digits(b"1", 400, b""), operand),
    ] {
        assert!(read(&source, how).is_err(), "{}", source.len());
    }
}
