//! `/Resources` past null and missing entries on a deep path: judged once for each link of the
//! tree, by one test of "absent" for the page, the transfer and the linearized file.
use ifpdf_cos::{Inherited, Object, Put};

use crate::steps::{NODE, PAGE, bytes, deep, id, of, open};
use crate::{Body, Bytes, Document, Limits, Repair, Transfer, Version};

const BOX: &str = "/MediaBox [0 0 9 9]";

/// The notes of page `number` about its resources, `code object: text`, and its resources.
fn page(doc: &Document, number: usize) -> (Vec<String>, String) {
    let page = doc.page(number).expect("a page").expect("the page reads");
    let notes = page.warnings().iter().map(|note| {
        let place = note.object.expect("a place").num;
        format!("{} {place}: {}", note.code, note.text)
    });
    let keys = page.resources().dict().iter();
    let keys = keys.map(|(key, _)| String::from_utf8_lossy(key.as_bytes()).into_owned());
    (notes.collect(), keys.collect())
}

fn target() -> Document {
    Document::new(Version { major: 1, minor: 7 }, &Limits::default()).expect("a target")
}

/// A page asks the links of its path once for the whole document, however many pages and nodes
/// there are; a page with many missing entries names the nearest and counts the others.
#[test]
fn resources_of_many_pages_are_judged_once() {
    let size = (1_000, 1_000);
    let null = deep(size, [BOX, "/Resources 9 0 R", ""], &[(9, "null")]);
    let doc = open(&null);
    let ((), walked, _) = of(|| {
        for number in 1..=doc.page_count() {
            let (notes, _) = page(&doc, number);
            assert_eq!(notes.len(), 1, "{notes:?}");
        }
    });
    eprintln!("T1 null: walked {walked}");
    let pages: Vec<usize> = (1..=doc.page_count()).collect();
    let fresh = open(&null);
    let (moved, transferred, _) = of(|| {
        Transfer::new(&fresh)
            .pages(&mut target(), &pages, 1)
            .map(|_| ())
    });
    moved.expect("the pages are transferred");
    eprintln!("T1 transfer: walked {transferred}");

    let doc = open(&deep(size, [BOX, "/Resources 9 0 R", ""], &[]));
    let (most, missing, _) = of(|| {
        let notes = (1..=doc.page_count()).map(|number| {
            let (notes, _) = page(&doc, number);
            let of_it = |note: &&String| note.starts_with("pdf.missing_object");
            let missing: Vec<&String> = notes.iter().filter(of_it).collect();
            (
                missing.len(),
                missing[0].ends_with(
                    "further /Resources entries above it on the page's path that refer to missing \
                     objects: 999",
                ),
            )
        });
        notes.collect::<std::collections::BTreeSet<_>>()
    });
    eprintln!("T1 missing: walked {missing}, notes {most:?}");
    assert!(walked <= 10_000, "{walked}");
    assert!(transferred <= 10_000, "{transferred}");
    assert!(missing <= 10_000, "{missing}");
    assert_eq!(most.into_iter().collect::<Vec<_>>(), [(1, true)]);
}

/// An entry that leads to null through a chain is absent for the page, for its copy and for the
/// linearized file (ISO 32000-2, 7.3.7 and 7.3.10).
#[test]
fn a_chain_to_null_is_absent_everywhere() {
    let root = format!("{BOX} /Resources << /ProcSet [/PDF] >>");
    let doc = open(&deep(
        (1, 1),
        [&root, "/Resources 9 0 R", ""],
        &[(9, "10 0 R"), (10, "null")],
    ));
    assert_eq!(page(&doc, 1).1, "ProcSet");
    let mut target = target();
    Transfer::new(&doc)
        .pages(&mut target, &[1], 1)
        .expect("the page is transferred");
    let linear = crate::linear::pages(&doc).expect("the pages");
    let values: Vec<Object> = linear.pages[0]
        .inherited
        .iter()
        .filter(|(key, _)| key.as_bytes() == b"Resources")
        .map(|(_, value)| match value {
            Inherited::Value(value) => value.clone(),
            Inherited::Shared(at) => linear.shared[*at].value.clone(),
        })
        .collect();
    assert_eq!(page(&target, 1).1, "ProcSet", "the copy");
    let of_root = doc.page(1).expect("a page").expect("it reads");
    let of_root = Object::Dict(of_root.resources().dict().clone());
    assert_eq!(values, [of_root], "the linearized file");
}

/// The entry of a page, of the node above it and of the node above that one, past null, a missing
/// object and a dictionary in each order, under a root with resources of its own.
#[test]
fn each_order_of_passed_entries() {
    const NULL: &str = "/Resources 9 0 R";
    const GONE: &str = "/Resources 99999 0 R";
    const HELD: &str = "/Resources << /Own 1 >>";
    let missing = |place: u32| {
        format!(
            "pdf.missing_object {place}: /Resources refers to a missing object 99999 0: null \
             (§7.3.10), the key is absent"
        )
    };
    let standard = |why: &str| {
        format!(
            "pdf.by_standard {PAGE}: standard: /Resources {why} an absent key (§7.3.7), resources \
             are inherited from an ancestor (§7.7.3.4)"
        )
    };
    let null = || standard("null is");
    let gone = || standard("a reference to a missing object is null (§7.3.10), so it is");
    let both = || standard("null and a reference to a missing object (§7.3.10) are");
    let (near, far) = (NODE + 1, NODE);
    let none = format!(
        "pdf.resources {PAGE}: the page and its ancestors have no /Resources but null or a missing \
         object (§7.3.7, §7.3.10): resources are empty"
    );
    let cases: [([&str; 4], &str, Vec<String>); 9] = [
        ([HELD, NULL, GONE, "Root"], "Own", vec![]),
        ([HELD, GONE, NULL, "Root"], "Own", vec![]),
        ([NULL, HELD, GONE, "Root"], "Own", vec![null()]),
        (
            [GONE, HELD, NULL, "Root"],
            "Own",
            vec![missing(PAGE), gone()],
        ),
        (
            [NULL, GONE, HELD, "Root"],
            "Own",
            vec![missing(near), both()],
        ),
        (
            [GONE, NULL, HELD, "Root"],
            "Own",
            vec![missing(PAGE), both()],
        ),
        (
            [NULL, NULL, GONE, "Root"],
            "Root",
            vec![missing(far), both()],
        ),
        (
            [NULL, GONE, NULL, "Root"],
            "Root",
            vec![missing(near), both()],
        ),
        ([NULL, GONE, NULL, ""], "", vec![missing(near), none]),
    ];
    for ([own, inner, outer, root], keys, notes) in cases {
        let root = match root {
            "" => String::from(BOX),
            name => format!("{BOX} /Resources << /{name} 1 >>"),
        };
        let mut bodies = deep((2, 1), [&root, "", own], &[(9, "null")]);
        for (number, entry) in [(near, inner), (far, outer)] {
            let body = bodies.iter_mut().find(|(at, _)| *at == number);
            let (_, body) = body.expect("a node");
            *body = body.replace(">>", &format!("{entry} >>"));
            if entry == HELD {
                *body = body.replace("/Own 1 /Resources << /Own 1 >> >>", "/Own 1 >>");
            }
        }
        let doc = open(&bodies);
        for _ in 0..2 {
            assert_eq!(
                page(&doc, 1),
                (notes.clone(), keys.into()),
                "{own} {inner} {outer}"
            );
        }
    }
}

/// An entry that cannot be read ends the walk for every page with the same error, however many were
/// passed below it.
#[test]
fn an_unreadable_entry_is_an_error_on_each_page() {
    let root = format!("{BOX} /Resources 20 0 R");
    let nested = format!("<< /Font {}{} >>", "[".repeat(100), "]".repeat(100));
    let extra = [(9, "null"), (20, nested.as_str())];
    let doc = open(&deep((3, 2), [&root, "/Resources 9 0 R", ""], &extra));
    let error = |number| {
        let error = doc.page(number).expect("a page").err();
        let error = error.expect("the entry cannot be read");
        (error.kind, error.message, error.object)
    };
    assert_eq!(error(1), error(2));
    assert_eq!(error(1).2, Some(id(20)));
}

/// The warnings of reading the null object itself, here one whose xref entry has offset 0, stand on
/// every page past it, in the same order whatever pages were read before.
#[test]
fn a_damaged_null_is_told_on_each_page() {
    let root = format!("{BOX} /Resources << /Root 1 >>");
    let extra = [(9, "null"), (8, "9 0 R"), (7, "null")];
    let mut bodies = deep((4, 3), [&root, "/Resources 9 0 R", ""], &extra);
    for (number, body) in &mut bodies {
        // The link that each page reads by itself has another null; a missing entry lies between
        // the damaged ones.
        if *number == NODE + 3 {
            *body = body.replace("9 0 R", "7 0 R");
        }
        if *number == NODE + 1 {
            *body = body.replace("9 0 R", "99999 0 R");
        }
        if *number == NODE + 2 {
            *body = body.replace("9 0 R", "8 0 R");
        }
    }
    let mut text = bytes(&bodies).to_vec();
    let find = |text: &[u8], part: &[u8]| text.windows(part.len()).position(|at| at == part);
    let body = find(&text, b"\n9 0 obj").expect("object 9") + 1;
    let entry = find(&text, format!("{body:010} 00000 n").as_bytes()).expect("its entry");
    text[entry..entry + 10].fill(b'0');
    let text = Bytes::from(text);
    let open =
        || Document::open_with(text.clone(), &Limits::default(), Repair::gs()).expect("it opens");
    let doc = open();
    for number in 1..=3 {
        let (notes, keys) = page(&doc, number);
        assert_eq!(keys, "Root");
        let told = |note: &&String| note.starts_with("pdf.repair_xref_zero 9");
        assert_eq!(notes.iter().filter(told).count(), 1, "{notes:?}");
        // As the first page that is read.
        assert_eq!(page(&open(), number), (notes, keys));
    }
}

/// The gs reading of a page's own entry that loops: no resources, nothing inherited.
#[test]
fn a_looping_own_entry_under_the_gs_reading() {
    let root = format!("{BOX} /Resources << /Root 1 >>");
    let extra = [(9, "null"), (30, "31 0 R"), (31, "30 0 R")];
    let bodies = deep(
        (2, 1),
        [&root, "/Resources 9 0 R", "/Resources 30 0 R"],
        &extra,
    );
    let doc = Document::open_gs_reading(bytes(&bodies), &Limits::default(), Repair::off());
    let doc = doc.expect("the file opens");
    let note = format!(
        "pdf.gs_repair {PAGE}: /Resources refers to a reference chain that loops at object 30 0: \
         read as no resources"
    );
    assert_eq!(page(&doc, 1), (vec![note], String::new()));
}

/// An edit of the object the entries refer to is seen by the pages read after it.
#[test]
fn an_edit_of_a_passed_object_is_seen() {
    let root = format!("{BOX} /Resources << /Root 1 >>");
    let extra = [(9, "null"), (8, "<< /New 1 >>"), (7, "null")];
    let mut bodies = deep((3, 2), [&root, "/Resources 9 0 R", ""], &extra);
    // The link that each page reads by itself has another null.
    for (_, body) in bodies.iter_mut().filter(|(at, _)| *at == NODE + 2) {
        *body = body.replace("9 0 R", "7 0 R");
    }
    let mut doc = open(&bodies);
    assert_eq!(page(&doc, 1).1, "Root");
    let value = match &doc.get(id(8)).expect("it reads").expect("an object").body {
        Body::Object(value) => value.clone(),
        Body::Stream(_) => panic!("a stream"),
    };
    doc.put(id(9), Put::Object(value)).expect("the edit");
    assert_eq!(page(&doc, 1).1, "New");
    assert_eq!(page(&doc, 2).1, "New");
}
