//! S1-315 P1: visibility expressions and membership dictionaries without a group (ISO 32000-2
//! §8.11.2.2, Table 97) through `Layers::visible` and `Layers::members`.
mod common;

use std::collections::BTreeMap;

use common::{build, stream};
use ifpdf_model::{Bytes, Document, Error, ErrorKind, Layers, Limits, ObjId, Object, Warning};

/// Groups: `ON` is on, `OFF` in `/OFF` of `/D`; `C` is on, `DESIGN` has the intent `/Design`.
const ON: u32 = 10;
const OFF: u32 = 11;
const C: u32 = 12;
const DESIGN: u32 = 14;
/// A free entry.
const FREE: u32 = 9;
/// An object whose value is null.
const NULL: u32 = 8;
/// The first number free for a test.
const OWN: u32 = 20;

const DECLARED: &str =
    "/OCProperties << /OCGs [10 0 R 11 0 R 12 0 R 14 0 R] /D << /OFF [11 0 R] >> >>";
const BASE_OFF: &str =
    "/OCProperties << /OCGs [10 0 R 11 0 R 12 0 R 14 0 R] /D << /BaseState /OFF /ON [10 0 R] >> >>";

/// A document whose catalog has the keys `catalog`, with the bodies `extra`.
fn doc_with(catalog: &str, extra: &[(u32, String)], limits: &Limits) -> Document {
    let mut list = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string()),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> >>".to_string(),
        ),
        (NULL, "null".to_string()),
        (ON, "<< /Type /OCG /Name (a) >>".to_string()),
        (OFF, "<< /Type /OCG /Name (b) >>".to_string()),
        (C, "<< /Type /OCG /Name (c) >>".to_string()),
        (
            DESIGN,
            "<< /Type /OCG /Name (d) /Intent /Design >>".to_string(),
        ),
    ];
    list.extend_from_slice(extra);
    let bytes = build("1.7", &list, "", &[FREE]);
    Document::open(Bytes::from(bytes), limits).expect("the document opens")
}

fn doc(extra: &[(u32, String)]) -> Document {
    doc_with(DECLARED, extra, &Limits::default())
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn ids(numbers: &[u32]) -> Vec<ObjId> {
    numbers.iter().copied().map(id).collect()
}

/// An OCMD with the keys `keys`.
fn ocmd(keys: &str) -> String {
    format!("<< /Type /OCMD {keys} >>")
}

/// The answer, the groups and the notes of the OCMD `number`.
fn read(layers: &Layers<'_>, number: u32) -> (bool, Vec<ObjId>, Vec<Warning>) {
    let oc = Object::Ref(id(number));
    let visible = layers.visible(&oc).expect("visible");
    let members = layers.members(&oc).expect("members");
    (visible.value, members, visible.warnings)
}

fn codes(warnings: &[Warning]) -> Vec<&'static str> {
    warnings.iter().map(|warning| warning.code).collect()
}

/// T1: each `/P` over `/OCGs [a b c]` equals its expression (Examples 1 and 2 of §8.11.2.2) in all
/// states of the groups; the `/OCGs` beside a `/VE` play no part.
#[test]
fn expressions_equal_policies() {
    let pairs = [
        ("AllOn", "[/And 10 0 R 11 0 R 12 0 R]"),
        ("AnyOn", "[/Or 10 0 R 11 0 R 12 0 R]"),
        ("AnyOff", "[/Not [/And 10 0 R 11 0 R 12 0 R]]"),
        ("AllOff", "[/Not [/Or 10 0 R 11 0 R 12 0 R]]"),
    ];
    let mut extra = vec![(15, "<< /Type /OCG /Name (off) >>".to_string())];
    for (at, (policy, expression)) in (0u32..).zip(pairs) {
        extra.push((
            OWN + at,
            ocmd(&format!("/OCGs [10 0 R 11 0 R 12 0 R] /P /{policy}")),
        ));
        extra.push((
            OWN + 10 + at,
            ocmd(&format!("/OCGs [15 0 R] /VE {expression}")),
        ));
    }
    let doc = doc_with(
        "/OCProperties << /OCGs [10 0 R 11 0 R 12 0 R 15 0 R] /D << /OFF [15 0 R] >> >>",
        &extra,
        &Limits::default(),
    );
    for bits in 0..8u32 {
        let states: BTreeMap<ObjId, bool> = [(ON, 1), (OFF, 2), (C, 4)]
            .into_iter()
            .map(|(group, bit)| (id(group), bits & bit != 0))
            .collect();
        let layers = doc.layers().unwrap().with_states(&states).unwrap();
        for (at, (policy, expression)) in (0u32..).zip(pairs) {
            let (by_policy, named, _) = read(&layers, OWN + at);
            let (visible, members, _) = read(&layers, OWN + 10 + at);
            assert_eq!(visible, by_policy, "{expression} and /{policy}: {states:?}");
            assert_eq!(members, named, "{expression} and /{policy}");
        }
    }
}

/// T2: null, a null or a missing object and a group without the `View` intent are left out of an
/// expression, and so is an operator left without operands. Where optional content has no effect
/// (§8.11.4.2) the expression is not evaluated, its groups are named all the same.
#[test]
fn operands_without_effect() {
    for (x, group) in [
        ("null".to_string(), None),
        (format!("{NULL} 0 R"), None),
        (format!("{FREE} 0 R"), None),
        (format!("{DESIGN} 0 R"), Some(DESIGN)),
    ] {
        let rows = [
            (format!("[/Or 11 0 R {x}]"), false, Some(OFF)),
            (format!("[/And 10 0 R {x}]"), true, Some(ON)),
            (format!("[/Not {x}]"), true, None),
            (format!("[/Or 11 0 R [/Not {x}]]"), false, Some(OFF)),
        ];
        for (expression, visible, named) in rows {
            // By `/OCGs` the answer would be the other one.
            let ocgs = if visible { OFF } else { ON };
            let keys = ocmd(&format!("/OCGs [{ocgs} 0 R] /VE {expression}"));
            let doc = doc(&[(OWN, keys)]);
            let (answer, members, _) = read(&doc.layers().unwrap(), OWN);
            assert_eq!(answer, visible, "{expression}");
            let expected: Vec<ObjId> = named.into_iter().chain(group).map(id).collect();
            assert_eq!(members, expected, "{expression}");
        }
    }
    let extra = [(OWN, ocmd("/VE [/Not 10 0 R]"))];
    let bare = doc_with("", &extra, &Limits::default());
    let declared = doc(&extra);
    for (name, layers) in [
        ("no /OCProperties", bare.layers().unwrap()),
        ("layers_ignored", declared.layers_ignored()),
    ] {
        let (visible, members, _) = read(&layers, OWN);
        assert!(visible, "{name}");
        assert_eq!(members, ids(&[ON]), "{name}");
    }
}

/// T3: a `/VE` that is no expression is passed over: the answer and the groups of the dictionary
/// without it, and one `pdf.oc` that names the kind. `[/And off 5]` is decided by its first
/// operand, and is no expression all the same.
#[test]
fn not_an_expression() {
    let rows = [
        ("5", "integer"),
        ("/And", "name"),
        ("<< /A 1 >>", "dictionary"),
        ("10 0 R", "dictionary"),
        ("31 0 R", "stream"),
        ("[]", "an empty array"),
        ("[/And]", "without operands"),
        ("[/Not 10 0 R 10 0 R]", "/Not with 2 operands"),
        ("[/Xor 10 0 R]", "other than /And, /Or and /Not"),
        ("[10 0 R 10 0 R]", "no operator"),
        ("[/And 11 0 R 5]", "integer at /VE[2]"),
        ("[/Or 10 0 R 32 0 R]", "a membership dictionary at /VE[2]"),
        ("[/Or [/Not << >>]]", "without /Type /OCG at /VE[1][1]"),
        ("33 0 R", "contains itself"),
        ("34 0 R", "chain that loops"),
        ("[/Or 10 0 R 34 0 R]", "chain that loops"),
    ];
    for (expression, kind) in rows {
        let doc = doc(&[
            (OWN, ocmd("/OCGs [11 0 R]")),
            (OWN + 1, ocmd(&format!("/OCGs [11 0 R] /VE {expression}"))),
            (31, stream("", "x")),
            (32, ocmd("/OCGs [10 0 R]")),
            (33, "[/And 10 0 R 33 0 R]".to_string()),
            (34, "35 0 R".to_string()),
            (35, "34 0 R".to_string()),
        ]);
        let layers = doc.layers().unwrap();
        let (visible, members, notes) = read(&layers, OWN);
        let (seen, named, mut own) = read(&layers, OWN + 1);
        assert_eq!((seen, named), (visible, members), "{expression}");
        let note = own.pop().expect("a note");
        assert_eq!(own, notes, "{expression}");
        assert_eq!(note.code, "pdf.oc", "{expression}");
        assert!(note.text.contains(kind), "{expression}: {}", note.text);
    }
}

/// The answer of the OCMD `OWN` under a meter, with the amounts asked.
fn metered(doc: &Document, budget: usize) -> (Result<bool, Error>, Vec<usize>) {
    let mut asked = Vec::new();
    let mut left = budget;
    let answer = doc
        .layers()
        .unwrap()
        .visible_metered(&Object::Ref(id(OWN)), &mut |items| {
            asked.push(items);
            left = left.checked_sub(items).ok_or_else(mine)?;
            Ok(())
        });
    (answer.map(|read| read.value.visible), asked)
}

/// The refusal of the test's meter.
fn mine() -> Error {
    Error {
        kind: ErrorKind::Limit,
        offset: None,
        object: None,
        message: "the test's meter".to_string(),
    }
}

/// `count` objects from `first`, each `[/And next]`, the last one over `leaf`.
fn tower(first: u32, count: u32, leaf: &str) -> Vec<(u32, String)> {
    (0..count)
        .map(|at| {
            let next = match at + 1 == count {
                true => leaf.to_string(),
                false => format!("{} 0 R", first + at + 1),
            };
            (first + at, format!("[/And {next}]"))
        })
        .collect()
}

fn is_limit(answer: &Result<bool, Error>) -> bool {
    matches!(answer, Err(error) if error.kind == ErrorKind::Limit)
}

/// T4: an expression is read once per object, within the levels and elements of one value
/// (`Limits`), and each array is paid for before its elements are read.
#[test]
fn expression_bounds() {
    let free = usize::MAX;

    // 2^40 paths over 40 objects.
    let mut extra: Vec<(u32, String)> = (0..40)
        .map(|at| (100 + at, format!("[/And {0} 0 R {0} 0 R]", 101 + at)))
        .collect();
    extra[39].1 = "[/And 11 0 R 11 0 R]".to_string();
    extra.push((OWN, ocmd("/VE 100 0 R")));
    let (answer, asked) = metered(&doc(&extra), free);
    assert!(matches!(answer, Ok(false)), "{answer:?}");
    assert!(asked.iter().sum::<usize>() <= 3 * 40, "{asked:?}");

    // The levels, by reference.
    for (levels, limited) in [(64, false), (65, true)] {
        let mut extra = tower(100, levels, "11 0 R");
        extra.push((OWN, ocmd("/VE 100 0 R")));
        let (answer, _) = metered(&doc(&extra), free);
        assert_eq!(is_limit(&answer), limited, "{levels} levels: {answer:?}");
        assert!(limited || !answer.unwrap(), "{levels} levels");
    }
    // 40 levels at the top, then the same array under 30 more.
    let mut extra = tower(100, 40, "10 0 R");
    extra.extend(tower(200, 30, "100 0 R"));
    extra.push((OWN, ocmd("/VE [/And 100 0 R 200 0 R]")));
    let (answer, _) = metered(&doc(&extra), free);
    assert!(is_limit(&answer), "a height met again: {answer:?}");

    // The elements of all arrays together.
    let limits = Limits {
        value_items: 1000,
        ..Limits::default()
    };
    let wide = format!("[/Or {}]", "11 0 R ".repeat(600));
    for (expression, limited) in [("[/Or 100 0 R]", false), ("[/Or 100 0 R 101 0 R]", true)] {
        let extra = [
            (100, wide.clone()),
            (101, wide.clone()),
            (OWN, ocmd(&format!("/VE {expression}"))),
        ];
        let (answer, _) = metered(&doc_with(DECLARED, &extra, &limits), free);
        assert_eq!(is_limit(&answer), limited, "{expression}: {answer:?}");
    }

    // A meter that refuses: each array is asked for before what it holds, so the amounts asked are
    // the first ones of the whole reading; its refusal comes back, that of `/OCGs` too, which are
    // read for the comparison with gs alone.
    let extra = [
        (100, "[/Or 11 0 R 11 0 R 11 0 R 101 0 R]".to_string()),
        (101, "[/Or 11 0 R 11 0 R 102 0 R]".to_string()),
        (102, "[/Or 11 0 R]".to_string()),
        (
            OWN,
            ocmd("/OCGs [10 0 R 11 0 R 12 0 R 10 0 R 11 0 R 12 0 R] /VE 100 0 R"),
        ),
    ];
    let doc_of = doc(&extra);
    let (answer, whole) = metered(&doc_of, free);
    assert!(matches!(answer, Ok(false)), "{answer:?}");
    assert_eq!(whole, [5, 4, 2, 6]);
    for budget in 0..whole.iter().sum() {
        let (answer, asked) = metered(&doc_of, budget);
        let error = answer.expect_err("the meter refuses");
        assert_eq!(error.message, mine().message, "{budget}");
        assert_eq!(asked, whole[..asked.len()], "{budget}");
        let before: usize = asked[..asked.len() - 1].iter().sum();
        assert!(before <= budget, "{budget}: {asked:?}");
    }

    // One array of groups costs the same wherever it stands.
    let groups = "10 0 R 11 0 R ".repeat(25);
    for (key, array) in [
        ("OCGs", format!("[{groups}]")),
        ("VE", format!("[/Or {groups}]")),
    ] {
        let sums = [array.as_str(), "100 0 R", "101 0 R"].map(|value| {
            let extra = [
                (100, array.clone()),
                (101, "102 0 R".to_string()),
                (102, "100 0 R".to_string()),
                (OWN, ocmd(&format!("/{key} {value}"))),
            ];
            let (answer, asked) = metered(&doc(&extra), free);
            assert!(answer.unwrap(), "/{key} {value}");
            asked.iter().sum::<usize>()
        });
        assert!(sums[0] >= 50, "/{key}: {sums:?}");
        assert_eq!(sums, [sums[0]; 3], "/{key}");
    }
}

/// T6: an OCMD whose `/OCGs` names only null or missing objects has no group, so `/P` has no effect
/// (Table 97), where gs reads it by `/BaseState`; beside a group such an item is left out.
#[test]
fn membership_without_a_group() {
    let doc = doc_with(
        BASE_OFF,
        &[
            (OWN, ocmd("/P /AllOn /OCGs [8 0 R]")),
            (OWN + 1, ocmd("/P /AllOn /OCGs [9 0 R]")),
            (OWN + 2, ocmd("/P /AllOn /OCGs [10 0 R]")),
            (OWN + 3, ocmd("/P /AllOn /OCGs [8 0 R 10 0 R]")),
            (OWN + 4, ocmd("/P /AllOn /OCGs [11 0 R]")),
            (OWN + 5, ocmd("/P /AllOn /OCGs [11 0 R 8 0 R]")),
        ],
        &Limits::default(),
    );
    let layers = doc.layers().unwrap();
    for (number, expected) in [
        (OWN, vec!["pdf.by_standard"]),
        (OWN + 1, vec!["pdf.missing_object", "pdf.by_standard"]),
    ] {
        let (visible, members, notes) = read(&layers, number);
        assert!(visible, "{number}");
        assert!(members.is_empty(), "{number}");
        assert_eq!(codes(&notes), expected, "{number}");
        let text = &notes.last().unwrap().text;
        assert!(text.contains("Table 97"), "{text}");
    }
    for (alone, beside) in [(OWN + 2, OWN + 3), (OWN + 4, OWN + 5)] {
        assert_eq!(read(&layers, alone), read(&layers, beside), "{beside}");
    }
}
