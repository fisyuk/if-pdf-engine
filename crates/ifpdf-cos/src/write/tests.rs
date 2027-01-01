//! Writing values: write → parse → equality; the kind of tokens; the line length; the `Dict`
//! API and `Real::new`.
use super::*;
use crate::error::{ErrorKind, Limits};
use crate::lexer::Lexer;
use crate::object::{ObjId, Real, Values};

/// Parsing exactly one value with the own parse.
fn parse(bytes: &[u8]) -> Object {
    let mut values = Values::new(Lexer::new(bytes, 0), None, &Limits::default(), |at| at);
    let value = values.single().unwrap();
    assert!(values.warnings.is_empty(), "{:?}", values.warnings);
    value
}

fn written(value: &Object) -> Vec<u8> {
    let mut out = Vec::new();
    object(&mut out, value).unwrap();
    out
}

fn real(lexeme: &str) -> Object {
    parse(lexeme.as_bytes())
}

fn sample() -> Object {
    let names = [
        &b"A#B"[..],
        b"with space",
        b"a/b",
        b"(paren",
        b"\x80\xFF",
        b"",
        b"%#[]{}<>",
    ];
    let strings = [
        &b"(unbalanced"[..],
        b"a)b",
        b"back\\slash",
        b"cr\rhere",
        b"lf\nhere",
        b"\x00zero",
        b"\xFF",
        b"",
        b"plain text",
    ];
    let mut pairs = Vec::new();
    for (index, key) in names.iter().enumerate() {
        pairs.push((Name::new(*key), Object::Int(index as i64)));
    }
    let dict = Dict::from_pairs(pairs).unwrap();
    Object::Array(vec![
        Object::Null,
        Object::Bool(true),
        Object::Bool(false),
        Object::Int(i64::MIN),
        Object::Int(i64::MAX),
        Object::Int(0),
        real("+.5"),
        real("-.002"),
        real("4."),
        Object::Real(Real::new(0.1 + 0.2).unwrap()),
        Object::Ref(ObjId::new(u32::MAX, u16::MAX)),
        Object::Ref(ObjId::new(0, 0)),
        Object::Array(
            names
                .iter()
                .map(|name| Object::Name(Name::new(*name)))
                .collect(),
        ),
        Object::Array(
            strings
                .iter()
                .map(|bytes| Object::Str(bytes.to_vec()))
                .collect(),
        ),
        Object::Array(vec![Object::Array(vec![]), Object::Dict(Dict::default())]),
        Object::Dict(dict),
    ])
}

#[test]
fn every_variant_reads_back_equal() {
    let value = sample();
    let bytes = written(&value);
    assert_eq!(parse(&bytes), value);
    // A dictionary as the top level — the same path.
    let Object::Array(items) = &value else {
        panic!()
    };
    let Some(Object::Dict(dict)) = items.last() else {
        panic!()
    };
    let mut out = Vec::new();
    super::dict(&mut out, dict).unwrap();
    assert_eq!(parse(&out), Object::Dict(dict.clone()));
}

#[test]
fn tokens_have_one_form() {
    assert_eq!(
        written(&Object::Name(Name::new(&b"A#B c/\x80"[..]))),
        b"/A#23B#20c#2F#80"
    );
    assert_eq!(
        written(&Object::Str(b"a(b)c\\".to_vec())),
        b"(a\\(b\\)c\\\\)"
    );
    assert_eq!(written(&Object::Str(b"a\rb".to_vec())), b"<610D62>");
    assert_eq!(written(&Object::Str(b"a\nb".to_vec())), b"<610A62>");
    assert_eq!(written(&Object::Str(Vec::new())), b"()");
    assert_eq!(
        written(&Object::Array(vec![
            Object::Int(1),
            Object::Ref(ObjId::new(2, 0))
        ])),
        b"[1 2 0 R]"
    );
    let dict = Dict::from_pairs(vec![
        (Name::new("Type"), Object::Name(Name::new("Page"))),
        (Name::new("K"), Object::Array(vec![])),
    ])
    .unwrap();
    assert_eq!(written(&Object::Dict(dict)), b"<< /Type /Page /K [] >>");
    assert_eq!(written(&Object::Dict(Dict::default())), b"<< >>");
    for lexeme in ["+.5", "-.002", "4.", "0.50", "-0.0"] {
        assert_eq!(written(&real(lexeme)), lexeme.as_bytes(), "{lexeme}");
    }
}

#[test]
fn name_with_zero_byte_is_an_error() {
    let mut out = Vec::new();
    let error = name(&mut out, b"a\x00b").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    let error = object(&mut out, &Object::Name(Name::new(&b"\x00"[..]))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
}

#[test]
fn real_new_is_the_shortest_exact_form_without_exponent() {
    let lexeme =
        |value: f64| String::from_utf8(Real::new(value).unwrap().lexeme().to_vec()).unwrap();
    assert_eq!(lexeme(0.1 + 0.2), "0.30000000000000004");
    assert_eq!(lexeme(1.0), "1.0");
    assert_eq!(lexeme(-0.0), "-0.0");
    assert_eq!(lexeme(612.0), "612.0");
    for value in [1e21, 5e-324, -1.5e-300, 1e100, 123.456] {
        let text = lexeme(value);
        assert!(!text.contains(['e', 'E']), "{text}");
        let Object::Real(back) = parse(text.as_bytes()) else {
            panic!("{text}")
        };
        assert_eq!(back.value().to_bits(), value.to_bits(), "{text}");
    }
    assert_eq!(lexeme(1e21).len(), "1000000000000000000000.0".len());
    let Object::Real(negative_zero) = parse(b"-0.0") else {
        panic!()
    };
    assert_eq!(negative_zero.value().to_bits(), (-0.0f64).to_bits());
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(Real::new(value).unwrap_err().kind, ErrorKind::Malformed);
    }
}

#[test]
fn lines_are_at_most_255_bytes_except_a_single_longer_token() {
    let long = Object::Str(vec![b'x'; 400]);
    let items = (0..200)
        .map(|index| match index % 4 {
            0 => Object::Int(index),
            1 => Object::Name(Name::new(format!("Name{index}"))),
            2 => Object::Array(vec![Object::Int(index), long.clone()]),
            _ => Object::Ref(ObjId::new(index as u32, 0)),
        })
        .collect::<Vec<_>>();
    let mut pairs = Vec::new();
    for index in 0..100 {
        pairs.push((Name::new(format!("K{index}")), Object::Array(items.clone())));
    }
    let value = Object::Dict(Dict::from_pairs(pairs).unwrap());
    let bytes = written(&value);
    let mut longer = 0;
    for line in bytes.split(|byte| *byte == b'\n') {
        if line.len() > LINE {
            // Only one token: a string of 400 bytes.
            assert_eq!(line.len(), 402, "{}", String::from_utf8_lossy(line));
            longer += 1;
        }
    }
    assert!(longer > 0);
    assert_eq!(parse(&bytes), value);
}

#[test]
fn deep_value_does_not_use_the_stack() {
    let mut value = Object::Int(1);
    for _ in 0..200_000 {
        value = Object::Array(vec![value]);
    }
    let mut out = Vec::new();
    object(&mut out, &value).unwrap();
    assert_eq!(out.iter().filter(|byte| **byte != b'\n').count(), 400_001);
    assert!(
        out.split(|byte| *byte == b'\n')
            .all(|line| line.len() <= LINE)
    );
    // A deep value is also freed without recursion.
    let mut current = value;
    while let Object::Array(mut items) = current {
        current = items.pop().unwrap_or(Object::Null);
    }
}

#[test]
fn dict_insert_remove_and_index() {
    let mut dict = Dict::default();
    assert_eq!(dict.insert(Name::new("A"), Object::Int(1)), None);
    assert_eq!(dict.insert(Name::new("B"), Object::Int(2)), None);
    assert_eq!(
        dict.insert(Name::new("A"), Object::Int(3)),
        Some(Object::Int(1))
    );
    let keys = |dict: &Dict| {
        dict.iter()
            .map(|(key, _)| key.as_bytes().to_vec())
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&dict), [b"A".to_vec(), b"B".to_vec()]);
    assert_eq!(dict.get(b"A"), Some(&Object::Int(3)));
    assert_eq!(dict.remove(b"A"), Some(Object::Int(3)));
    assert_eq!(dict.remove(b"A"), None);
    assert_eq!(keys(&dict), [b"B".to_vec()]);
    // From 32 pairs there is an index: the lookup is correct after insertions at the end,
    // replacements and deletions.
    let mut big = Dict::default();
    for index in (0..100).rev() {
        big.insert(Name::new(format!("K{index:03}")), Object::Int(index));
    }
    big.insert(Name::new("K050"), Object::Int(-50));
    assert_eq!(big.remove(b"K010"), Some(Object::Int(10)));
    big.insert(Name::new("A"), Object::Int(-1));
    for index in 0..100 {
        let key = format!("K{index:03}");
        let expected = match index {
            10 => None,
            50 => Some(Object::Int(-50)),
            _ => Some(Object::Int(index)),
        };
        assert_eq!(big.get(key.as_bytes()).cloned(), expected, "{key}");
    }
    assert_eq!(big.get(b"A"), Some(&Object::Int(-1)));
    assert_eq!(keys(&big).first(), Some(&b"K099".to_vec()));
    assert_eq!(keys(&big).last(), Some(&b"A".to_vec()));
    // Shrunk below 32 pairs — a linear lookup.
    for index in 0..90 {
        big.remove(format!("K{index:03}").as_bytes());
    }
    assert_eq!(big.len(), 11);
    assert_eq!(big.get(b"K095"), Some(&Object::Int(95)));
}

/// The index holds the places of the pairs after every removal and below 32 pairs is none;
/// neither one removal nor a `retain` that keeps all sorts the pairs.
#[test]
fn the_index_follows_removals() {
    use crate::testing::steps;

    let key = |index: i64| format!("K{:02}", index * 7 % 50);
    let mut order: Vec<i64> = (0..40).collect();
    let pairs = order
        .iter()
        .map(|n| (Name::new(key(*n)), Object::Int(*n)))
        .collect();
    let mut dict = Dict::from_pairs(pairs).unwrap();
    let check = |dict: &Dict, order: &[i64]| {
        let found: Vec<_> = dict.iter().map(|(_, value)| value.clone()).collect();
        let expected: Vec<_> = order.iter().map(|n| Object::Int(*n)).collect();
        assert_eq!(found, expected);
        for n in 0..40 {
            let value = order.contains(&n).then_some(Object::Int(n));
            assert_eq!(dict.get(key(n).as_bytes()), value.as_ref(), "{n} {order:?}");
        }
    };
    steps::take();
    dict.retain(|_, _| true);
    // The last pair: none behind it is moved.
    assert_eq!(dict.remove(key(39).as_bytes()), Some(Object::Int(39)));
    let sorted = steps::take();
    order.pop();
    check(&dict, &order);
    for n in [0, 20, 5] {
        dict.remove(key(n).as_bytes());
        order.retain(|other| *other != n);
        check(&dict, &order);
    }
    for (from, to) in [(6, 9), (10, 16)] {
        let goes = |n: i64| (from..to).contains(&n);
        dict.retain(|_, value| !value.as_int().is_some_and(goes));
        order.retain(|n| !goes(*n));
        check(&dict, &order);
    }
    // 27 pairs, and 40 again.
    for n in (0..40).filter(|n| !order.contains(n)).collect::<Vec<_>>() {
        assert_eq!(dict.insert(Name::new(key(n)), Object::Int(n)), None);
        order.push(n);
        check(&dict, &order);
    }
    // One by one through the bound of 32.
    for n in 0..10 {
        dict.remove(key(n).as_bytes());
        order.retain(|other| *other != n);
        check(&dict, &order);
    }
    assert_eq!(sorted, 0);
}

#[test]
fn from_pairs_refuses_a_repeated_key() {
    let error = Dict::from_pairs(vec![
        (Name::new("A"), Object::Int(1)),
        (Name::new("A"), Object::Int(2)),
    ])
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    let dict = Dict::from_pairs(
        (0..40)
            .map(|index| (Name::new(format!("K{index}")), Object::Int(index)))
            .collect(),
    )
    .unwrap();
    assert_eq!(dict.get(b"K39"), Some(&Object::Int(39)));
}
