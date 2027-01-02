//! The layer lists of a transfer: an array, a dictionary or a name that many others refer to is
//! taken once, by the object at the end of the chain.
use ifpdf_cos::{Body, ErrorKind, Object};

use crate::steps::{bytes, of, open};
use crate::{Document, Error, Limits, ObjId, Transfer, Version, Warning};

/// A page that uses the layers `used`, `/D` with the lists `d`, the names of the layers from 10 on
/// and further objects.
fn bodies(
    used: std::ops::Range<u32>,
    d: &str,
    names: &[&str],
    extra: &[(u32, String)],
) -> Vec<(u32, String)> {
    let all = crate::steps::refs(10..10 + names.len() as u32);
    let properties: String = used.map(|at| format!("/p{at} {at} 0 R ")).collect();
    let mut bodies = vec![
        (
            1,
            format!(
                "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [{all}] /D << {d} >> >> >>"
            ),
        ),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
        (
            3,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << /Properties << \
                 {properties}>> >> >>"
            ),
        ),
    ];
    bodies.extend(
        names
            .iter()
            .zip(10..)
            .map(|(name, at)| (at, format!("<< /Type /OCG /Name {name} >>"))),
    );
    bodies.extend(extra.iter().cloned());
    bodies
}

/// The page of `source` into `target`: the notes and what was copied.
fn moved(source: &Document, target: &mut Document) -> (Result<Vec<Warning>, Error>, usize) {
    let (moved, _, copied) = of(|| Transfer::new(source).pages(target, &[1], 1));
    (moved.map(|moved| moved.warnings), copied)
}

fn empty() -> Document {
    Document::new(Version { major: 1, minor: 7 }, &Limits::default()).expect("a target")
}

/// A value of the target as text, a layer by its name.
fn show(doc: &Document, object: &Object) -> String {
    let of_ref = |id: ObjId| match &doc.get(id).expect("it reads").expect("an object").body {
        Body::Object(object) => match object.as_dict().and_then(|dict| dict.get(b"Name")) {
            Some(name) => show(doc, name),
            None => show(doc, object),
        },
        Body::Stream(_) => panic!("a stream"),
    };
    match object {
        Object::Ref(id) => of_ref(*id),
        Object::Array(items) => {
            let items: Vec<String> = items.iter().map(|item| show(doc, item)).collect();
            format!("[{}]", items.join(" "))
        }
        Object::Dict(dict) => {
            let pairs: Vec<String> = dict
                .iter()
                .map(|(key, value)| {
                    let key = String::from_utf8_lossy(key.as_bytes()).into_owned();
                    format!("/{key} {}", show(doc, value))
                })
                .collect();
            format!("<<{}>>", pairs.join(" "))
        }
        Object::Str(text) => String::from_utf8_lossy(text).into_owned(),
        Object::Name(name) => format!("/{}", String::from_utf8_lossy(name.as_bytes())),
        other => format!("{other:?}"),
    }
}

/// The list `key` of `/D` of the target as text; without one — empty.
fn list(doc: &Document, key: &[u8]) -> String {
    let object = |object: &Object| match object {
        Object::Ref(id) => match &doc.get(*id).expect("it reads").expect("an object").body {
            Body::Object(object) => object.clone(),
            Body::Stream(_) => panic!("a stream"),
        },
        other => other.clone(),
    };
    let props = object(doc.catalog().get(b"OCProperties").expect("layers"));
    let d = object(
        props
            .as_dict()
            .and_then(|props| props.get(b"D"))
            .expect("/D"),
    );
    let list = d.as_dict().and_then(|d| d.get(key)).map(object);
    list.map_or(String::new(), |list| show(doc, &list))
}

/// 999 references to object 9 and one to object 8, which refers to it.
fn thousand() -> String {
    format!("{}8 0 R", "9 0 R ".repeat(999))
}

#[test]
fn a_shared_list_is_copied_once() {
    let group = format!("[{}]", "10 0 R ".repeat(10_000));
    let entry = format!("<< /Event /View /Category [/View] /OCGs {group} >>");
    let mut counts = Vec::new();
    for (key, body) in [("RBGroups", &group), ("AS", &entry), ("Order", &group)] {
        let extra = [(8, String::from("9 0 R")), (9, body.clone())];
        let list_of_all = format!("/{key} [{}]", thousand());
        let source = open(&bodies(10..11, &list_of_all, &["(a)"], &extra));
        let mut target = empty();
        let (notes, copied) = moved(&source, &mut target);
        eprintln!("T4 {key}: copied {copied}");
        counts.push((key, copied));
        let notes = notes.expect("the page is transferred");
        assert!(notes.is_empty(), "{key}: {notes:?}");
        let text = list(&target, key.as_bytes());
        // `/Category` has the letter too.
        let layers = text.replace("/Category", "").matches('a').count();
        assert_eq!(layers, 10_000, "{key}: one list");
    }
    assert!(
        counts.iter().all(|(_, copied)| *copied <= 50_000),
        "{counts:?}"
    );
}

#[test]
fn a_shared_name_is_compared_once() {
    let long = format!("({})", "n".repeat(10_000));
    let mut names = vec!["9 0 R"; 99];
    names.push("8 0 R");
    let extra = [(8, String::from("9 0 R")), (9, long)];
    let layers = bodies(10..110, "", &names, &extra);
    let (source, mut target) = (open(&layers), open(&layers));
    let (notes, copied) = moved(&source, &mut target);
    assert!(notes.expect("the page is transferred").is_empty());
    eprintln!("T4 names: copied {copied}");
    // The name once on each side; a second time on one of them is more.
    assert!(copied <= 25_000, "{copied}");
}

/// Each entry of `/AS` gets its own copy of a shared `/OCGs`: their sum is bounded.
#[test]
fn lists_copied_out_of_a_shared_array_are_bounded() {
    let entries = "<< /Event /View /Category [/View] /OCGs 9 0 R >> ".repeat(20);
    let extra = [(9, format!("[{}]", "10 0 R ".repeat(1_000)))];
    let source = bytes(&bodies(
        10..11,
        &format!("/AS [{entries}]"),
        &["(a)"],
        &extra,
    ));
    let limits = Limits {
        items: 5_000,
        ..Limits::default()
    };
    let source = Document::open(source, &limits).expect("the file opens");
    let (notes, copied) = moved(&source, &mut empty());
    eprintln!("T4 /AS limit: copied {copied}");
    let error = notes.expect_err("a refusal");
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(error.message.contains("/AS"), "{}", error.message);
    // The members found once and five lists: the sixth is refused before its copy.
    assert!(copied <= 6_000, "{copied}");
}

/// The lists of a source whose layers c and d stay behind.
#[test]
fn selected_lists_word_for_word() {
    let d = "/RBGroups [[10 0 R 11 0 R] 20 0 R 21 0 R [12 0 R 11 0 R]] \
             /AS [22 0 R << /Event /Print /Category [/Print /Zoom] /OCGs 23 0 R >>] \
             /Order [(top) 12 0 R [11 0 R [13 0 R]] 10 0 R [(label) 11 0 R] 24 0 R 13 0 R 25 0 R]";
    let extra = [
        (20, "[11 0 R 10 0 R 13 0 R]".into()),
        (21, "[12 0 R 13 0 R]".into()),
        (
            22,
            "<< /Event /View /Category [/View] /OCGs [12 0 R 10 0 R] >>".into(),
        ),
        (23, "[11 0 R 12 0 R 10 0 R]".into()),
        (24, "[11 0 R]".into()),
        (25, "[10 0 R]".into()),
    ];
    let source = open(&bodies(10..12, d, &["(a)", "(b)", "(c)", "(d)"], &extra));
    let mut target = empty();
    moved(&source, &mut target)
        .0
        .expect("the page is transferred");
    assert_eq!(list(&target, b"RBGroups"), "[[a b] [b a] [b]]");
    assert_eq!(
        list(&target, b"AS"),
        "[<</Event /View /Category [/View] /OCGs [a]>> \
         <</Event /Print /Category [/Print /Zoom] /OCGs [b a]>>]"
    );
    assert_eq!(list(&target, b"Order"), "[top b a [label b] [b] a]");
}

/// Of two names in both files the one with another state in the target is told.
#[test]
fn the_clashing_name_is_told() {
    let layers = |d: &str| {
        let extra = [
            (20, "(one)".into()),
            (21, "20 0 R".into()),
            (22, "(two)".into()),
        ];
        open(&bodies(
            10..14,
            d,
            &["20 0 R", "21 0 R", "22 0 R", "(two)"],
            &extra,
        ))
    };
    let (source, mut target) = (layers(""), layers("/OFF [13 0 R]"));
    let (notes, _) = moved(&source, &mut target);
    let notes: Vec<String> = notes
        .expect("the page is transferred")
        .into_iter()
        .map(|note| format!("{}: {}", note.code, note.text))
        .collect();
    assert_eq!(
        notes,
        [
            "transfer.layer_name: layers of the target and the source with the same name but \
          different states stay different OCGs: two"
        ]
    );
}
