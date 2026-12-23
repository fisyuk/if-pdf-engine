//! The work of a page run does not depend on the structure of the page tree. The same page in
//! different trees: a direct value of a page in a foreign holder (a `/Pages` node) is written off
//! by its own subtree, not by the whole node (R1).
//!
//!
mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{build, form, stream};
use ifpdf_content::{ColorSpace, Feature, Inks, Interpreter, NoSink, Options, Outcome, Spent};
use ifpdf_model::{Bytes, Document, Limits, Name, ObjId, Page, Warning};

/// The page content: a space, an ExtGState and a form from the resources by name.
const CONTENT: &[u8] = b"/CS0 cs 1 sc 0 0 10 10 re f /G gs /F Do";

/// The resources D: direct subdictionaries of the categories, the form 9 by reference.
const D: &str = "<</ColorSpace <</CS0 [/Separation /SpotA /DeviceCMYK <</FunctionType 2 \
                 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>]>> /ExtGState <</G \
                 <</CA 1>>>> /XObject <</F 9 0 R>>>>";

/// The direct `/Group` and `/Annots` in the page dictionary of all variants: the `/Group` paths
/// (`run.rs`) and the annotation paths (`memo.rs`) with a foreign holder.
const EXTRA: &str = "/Group <</S /Transparency>> /Annots [<</Type /Annot /Subtype /Square \
                     /Rect [0 0 1 1] /F 4 /AP <</N 9 0 R>>>>]";

/// The first indirect page.
const FIRST: u32 = 1000;

/// The page dictionary: `/Parent`, its own `/Resources` (or no key) and `extra`.
fn page(parent: &str, resources: Option<&str>, extra: &str) -> String {
    let own = resources.map_or(String::new(), |found| format!(" /Resources {found}"));
    format!(
        "<</Type /Page /Parent {parent} /MediaBox [0 0 100 100] /Contents 4 0 R{own} {EXTRA}{extra}>>"
    )
}

/// The catalog 1, the content 4, the form 9 with its own `/Resources <<>>`.
fn base() -> BTreeMap<u32, Vec<u8>> {
    let mut objects = BTreeMap::new();
    objects.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    objects.insert(4, stream(b"", CONTENT));
    objects.insert(9, form(b"0 0 1 1 re f", Some(b"<<>>"), b""));
    objects
}

/// The node 2 with `count` indirect pages with `FIRST`; `node` are the other keys of the node.
fn indirect(count: u32, node: &str, resources: Option<&str>) -> BTreeMap<u32, Vec<u8>> {
    let mut objects = base();
    let kids: String = (0..count)
        .map(|index| format!("{} 0 R ", FIRST + index))
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{kids}] /Count {count} {node}>>").into_bytes(),
    );
    for index in 0..count {
        objects.insert(FIRST + index, page("2 0 R", resources, "").into_bytes());
    }
    objects
}

/// The node 2 with `count` direct page dictionaries in `/Kids`; `node` are the other keys of the
/// node.
fn direct(count: u32, node: &str, resources: Option<&str>, extra: &str) -> BTreeMap<u32, Vec<u8>> {
    let mut objects = base();
    let kids: String = (0..count)
        .map(|_| page("2 0 R", resources, extra) + " ")
        .collect();
    objects.insert(
        2,
        format!("<</Type /Pages /Kids [{kids}] /Count {count} {node}>>").into_bytes(),
    );
    objects
}

/// The variants A1: the name, the file, the number of pages.
fn variants() -> Vec<(&'static str, Vec<u8>, u32)> {
    let resources = format!("/Resources {D}");
    let mut v2 = indirect(1, "", Some("30 0 R"));
    v2.insert(30, D.as_bytes().to_vec());
    let mut v4 = indirect(1, "/Resources 30 0 R", None);
    v4.insert(30, D.as_bytes().to_vec());
    let mut v5 = base();
    v5.insert(
        2,
        format!("<</Type /Pages /Kids [3 0 R] /Count 1 {resources}>>").into_bytes(),
    );
    v5.insert(
        3,
        b"<</Type /Pages /Parent 2 0 R /Kids [1000 0 R] /Count 1>>".to_vec(),
    );
    v5.insert(FIRST, page("3 0 R", None, "").into_bytes());
    let mut v8 = base();
    v8.insert(
        2,
        format!(
            "<</Type /Pages /Kids [<</Type /Pages /Parent 2 0 R /Kids [1000 0 R] /Count 1 \
             {resources}>>] /Count 1>>"
        )
        .into_bytes(),
    );
    v8.insert(FIRST, page("2 0 R", None, "").into_bytes());
    vec![
        ("V1", build(&indirect(1, "", Some(D)), b""), 1),
        ("V2", build(&v2, b""), 1),
        ("V6(1)", build(&direct(1, "", Some(D), ""), b""), 1),
        ("V6(2000)", build(&direct(2000, "", Some(D), ""), b""), 2000),
        ("V3(1)", build(&indirect(1, &resources, None), b""), 1),
        (
            "V3(2000)",
            build(&indirect(2000, &resources, None), b""),
            2000,
        ),
        ("V4", build(&v4, b""), 1),
        ("V5", build(&v5, b""), 1),
        ("V7", build(&direct(1, &resources, None, ""), b""), 1),
        ("V8", build(&v8, b""), 1),
    ]
}

/// The variants with its own `/Resources` in the page dictionary and with an inherited one.
const OWN: [&str; 4] = ["V1", "V2", "V6(1)", "V6(2000)"];
const INHERITED: [&str; 6] = ["V3(1)", "V3(2000)", "V4", "V5", "V7", "V8"];

fn open(bytes: &[u8], cached: bool) -> Document {
    let limits = if cached {
        Limits::default()
    } else {
        Limits {
            cache_items: 0,
            ..Limits::default()
        }
    };
    Document::open(Bytes::from(bytes.to_vec()), &limits).expect("the file opens")
}

/// The runs that are compared.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Mode {
    Inks,
    Census,
    Run,
}

const MODES: [Mode; 3] = [Mode::Inks, Mode::Census, Mode::Run];

fn measured(interpreter: &Interpreter<'_>, page: &Page<'_>, mode: Mode) -> (Outcome, Spent) {
    let (result, spent) = match mode {
        Mode::Inks => interpreter.inks_measured(page),
        Mode::Census => interpreter.census_measured(page, &mut NoSink),
        Mode::Run => interpreter.run_measured(page, &mut NoSink),
    };
    let outcome = result.expect("a run without a refusal");
    assert_eq!(outcome.spent, spent);
    (outcome, spent)
}

/// Warnings without the place: the place differs among the variants (`pdf.annots` is the page
/// holder and its offset in the file), the edit does not change it.
fn texts(list: &[Warning]) -> Vec<(&'static str, String)> {
    list.iter()
        .map(|warning| (warning.code, warning.text.clone()))
        .collect()
}

/// The colourants without the place of the values: `First` compares also the place of the tint
/// function (`Src::same`: the holder and the number), and it differs among the variants by the
/// structure: object 30, the page, the node. The content is compared: the names, the capacity, the
/// component, the rendering intent, the family, the alternate space and the function value.
type InksKey = (
    Vec<Name>,
    Vec<Name>,
    bool,
    Option<usize>,
    Vec<Option<(usize, Name, String)>>,
);

fn inks_key(inks: &Inks) -> InksKey {
    let first = inks
        .first
        .iter()
        .map(|first| {
            first.as_ref().map(|first| {
                let space = match first.space.as_ref() {
                    ColorSpace::Separation {
                        name,
                        alternate,
                        tint,
                        ..
                    } => format!("Separation {name:?} {alternate:?} {:?}", tint.object()),
                    other => format!("иное {other:?}"),
                };
                (first.component, first.intent.clone(), space)
            })
        })
        .collect();
    (
        inks.spots.clone(),
        inks.dropped.clone(),
        inks.all,
        inks.capacity,
        first,
    )
}

/// The outcome of the run of page `number` without the place of warnings and of colourant values.
#[derive(Clone, Debug, PartialEq)]
struct Got {
    spent: Spent,
    inks: InksKey,
    features: BTreeSet<Feature>,
    warnings: Vec<(&'static str, String)>,
    repairs: Vec<(&'static str, String)>,
}

fn got(bytes: &[u8], number: usize, mode: Mode, cached: bool) -> Got {
    let doc = open(bytes, cached);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("layers")
        .value;
    let page = doc
        .page(number)
        .expect("page")
        .expect("the page is readable");
    let (outcome, spent) = measured(&interpreter, &page, mode);
    // `pdf.annots` about a direct annotation: in the page holder.
    for warning in outcome.warnings.iter().filter(|w| w.code == "pdf.annots") {
        assert_eq!(warning.object, Some(page.holder()), "{warning:?}");
    }
    Got {
        spent,
        inks: inks_key(&outcome.inks),
        features: outcome.features,
        warnings: texts(&outcome.warnings),
        repairs: texts(&outcome.repairs),
    }
}

/// The outcomes of all variants (page 1) by runs, with the cache and without.
fn table() -> BTreeMap<(&'static str, Mode, bool), Got> {
    let mut table = BTreeMap::new();
    for (name, bytes, _) in variants() {
        for mode in MODES {
            for cached in [true, false] {
                table.insert((name, mode, cached), got(&bytes, 1, mode, cached));
            }
        }
    }
    table
}

/// A1: `items` by groups, `held`, `memory`, without the cache, the run outcome.
#[test]
fn a1_tree_shape_does_not_change_page_work() {
    let table = table();
    for ((name, mode, cached), found) in &table {
        let spent = found.spent;
        eprintln!(
            "{name:9} {mode:?} cache {cached:5}: items {} held {} memory {}",
            spent.items, spent.held, spent.memory
        );
    }
    for mode in MODES {
        let get = |name: &'static str| &table[&(name, mode, true)];
        // Groups: direct = by reference, a direct page = an indirect one, the width and depth of
        // the tree are irrelevant (R4).
        let own = get(OWN[0]).spent.items;
        for name in OWN {
            assert_eq!(get(name).spent.items, own, "{name} {mode:?}");
        }
        let inherited = get(INHERITED[0]).spent.items;
        for name in INHERITED {
            assert_eq!(get(name).spent.items, inherited, "{name} {mode:?}");
        }
        // Between groups, exactly the pair of `/Resources` of the page dictionary.
        assert_eq!(own, inherited + 1, "{mode:?}");
        // `held` is equal in all variants: the set of foreign holders does not enter it.
        let held = get("V1").spent.held;
        for (name, _, _) in variants() {
            assert_eq!(get(name).spent.held, held, "held {name} {mode:?}");
        }
        // The memory does not depend on the node width.
        assert_eq!(
            get("V3(1)").spent.memory,
            get("V3(2000)").spent.memory,
            "{mode:?}"
        );
        assert_eq!(
            get("V6(1)").spent.memory,
            get("V6(2000)").spent.memory,
            "{mode:?}"
        );
        // The run outcome: the colourants by content, the features equal; the warnings and repairs
        // by code and text.
        let first = get("V1");
        for (name, _, _) in variants() {
            let other = get(name);
            assert_eq!(other.inks, first.inks, "{name} {mode:?}");
            assert_eq!(other.features, first.features, "{name} {mode:?}");
            assert_eq!(other.warnings, first.warnings, "{name} {mode:?}");
            assert_eq!(other.repairs, first.repairs, "{name} {mode:?}");
        }
        assert_eq!(first.inks.0.len(), 1, "{:?}", first.inks);
        assert!(first.inks.4[0].is_some(), "{:?}", first.inks);
        // The annotation path is passed: a direct annotation in `/Annots` gives `pdf.annots`.
        assert!(
            first.warnings.iter().any(|(code, _)| *code == "pdf.annots"),
            "{:?}",
            first.warnings
        );
    }
    // Without the cache: the same outcome and the same work.
    for ((name, mode, cached), found) in &table {
        if !cached {
            assert_eq!(
                found,
                &table[&(*name, *mode, true)],
                "{name} {mode:?} without cache"
            );
        }
    }
}

/// A1, order: pages K, 1, K of one interpreter in a row and in two threads give the same work as
/// page 1 alone.
#[test]
fn a1_order_and_threads_do_not_change_page_work() {
    for (name, bytes, count) in variants() {
        if count == 1 {
            continue;
        }
        for mode in MODES {
            let alone = got(&bytes, 1, mode, true).spent;
            let doc = open(&bytes, true);
            let interpreter = Interpreter::new(&doc, Options::default())
                .expect("layers")
                .value;
            let last = count as usize;
            let run = |number: usize| {
                let page = doc.page(number).expect("page").expect("page");
                measured(&interpreter, &page, mode).1
            };
            for number in [last, 1, last] {
                assert_eq!(run(number), alone, "{name} {mode:?} page {number}");
            }
            std::thread::scope(|scope| {
                let handles = [last, 1].map(|first| {
                    let run = &run;
                    scope.spawn(move || [first, 1 + last - first].map(run))
                });
                for handle in handles {
                    for spent in handle.join().expect("stream") {
                        assert_eq!(spent, alone, "{name} {mode:?} streams");
                    }
                }
            });
        }
    }
}

/// A3: a form with `/Resources 2 0 R` pointing at the node itself: the node is written off whole
/// (R1 (v)), exactly as its byte copy as a separate object 41.
///
/// The calculation: the page + the subtree D (by rule (b)) + the whole resources object of the form
/// 40. `Parsed::items(2)` = `Parsed::items(41)`: the bodies are byte-equal. So `items(A3) =
/// items(A3′)`. Skipping the node (R3) gives A3 < A3′, a double write-off gives A3 > A3′.
#[test]
fn a3_reference_to_foreign_holder_reads_it_whole() {
    let content = [CONTENT, b" /H Do".as_slice()].concat();
    let resources = D.replace("/F 9 0 R", "/F 9 0 R /H 40 0 R");
    let node = format!("/Resources {resources}");
    let mut a3 = indirect(2000, &node, None);
    a3.insert(4, stream(b"", &content));
    let mut copy = a3.clone();
    a3.insert(40, form(b"0 0 1 1 re f", Some(b"2 0 R"), b""));
    copy.insert(40, form(b"0 0 1 1 re f", Some(b"41 0 R"), b""));
    let body = copy[&2].clone();
    copy.insert(41, body);
    for mode in MODES {
        for cached in [true, false] {
            let self_ref = got(&build(&a3, b""), 1, mode, cached).spent.items;
            let copied = got(&build(&copy, b""), 1, mode, cached).spent.items;
            eprintln!("A3 {mode:?} cache {cached}: A3 {self_ref}, A3′ {copied}");
            assert_eq!(self_ref, copied, "{mode:?} cache {cached}");
            // A node with 2,000 references in `/Kids` is really read whole here.
            assert!(self_ref > 2000, "{self_ref}");
        }
    }
}

/// The work of page 1 without checking the place of the warnings: in a holder copy `pdf.annots`
/// stands in the copy, not in `page.holder()`.
fn spent(bytes: &[u8], mode: Mode, cached: bool) -> Spent {
    let doc = open(bytes, cached);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("layers")
        .value;
    let page = doc.page(1).expect("page").expect("the page is readable");
    measured(&interpreter, &page, mode).1
}

/// `/Kids 7 0 R` are direct pages in the indirect array 7, and each has `/Annots 7 0 R`, the same
/// array; the page dictionaries are at the same time Square annotations with the appearance 9. The
/// model dereferences `/Annots` itself, and the run sees only the direct values of the array 7. The
/// array is read whole (R1 (v)), exactly as its byte copy 8 in `/Annots 8 0 R`.
///
/// The calculation: the subtree of the page dictionary (b) + the whole array, `Parsed::items(7)` =
/// `Parsed::items(8)`: the bodies are byte-equal. Skipping the array gives less, a double write-off
/// gives more; the annotations are all executed in both files.
#[test]
fn c1_page_reference_to_foreign_holder_reads_it_whole() {
    let file = |count: usize, annots: u32| {
        let one = format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources {D} /Subtype /Square /Rect [0 0 1 1] /F 4 /AP <</N 9 0 R>> \
             /Annots {annots} 0 R>> "
        );
        let array = format!("[{}]", one.repeat(count)).into_bytes();
        let mut objects = base();
        objects.insert(
            2,
            format!("<</Type /Pages /Kids 7 0 R /Count {count}>>").into_bytes(),
        );
        if annots != 7 {
            objects.insert(annots, array.clone());
        }
        objects.insert(7, array);
        build(&objects, b"")
    };
    for count in [1, 200] {
        let (shared, copied) = (file(count, 7), file(count, 8));
        for mode in MODES {
            for cached in [true, false] {
                let found = spent(&shared, mode, cached);
                let copy = spent(&copied, mode, cached);
                eprintln!(
                    "S1 K {count} {mode:?} cache {cached}: items {} / {}, memory {} / {}",
                    found.items, copy.items, found.memory, copy.memory
                );
                assert_eq!(found, copy, "K {count} {mode:?} cache {cached}");
                // An array of K dictionaries of 45 elements is really read here.
                assert!(found.items > 20 * count, "{}", found.items);
            }
        }
    }
}

/// A category entry `/N 2 0 R` pointing at the node itself and `/N gs`: the node is written off
/// whole through `hold` (R1 (v)), exactly as its byte copy 41 in `/N 41 0 R`. The calculation is
/// as for A3, without the form 40: the page + the subtree D′ + the whole `/N` object.
///
#[test]
fn a3_category_entry_to_foreign_holder_reads_it_whole() {
    let content = [CONTENT, b" /N gs".as_slice()].concat();
    let tree = |target: u32| {
        let resources = D.replace("<</CA 1>>", &format!("<</CA 1>> /N {target} 0 R"));
        let mut objects = indirect(2000, &format!("/Resources {resources}"), None);
        objects.insert(4, stream(b"", &content));
        objects
    };
    let self_ref = build(&tree(2), b"");
    let mut copy = tree(41);
    let body = copy[&2].clone();
    copy.insert(41, body);
    let copy = build(&copy, b"");
    for mode in MODES {
        for cached in [true, false] {
            let found = spent(&self_ref, mode, cached);
            let copied = spent(&copy, mode, cached);
            eprintln!(
                "Zh1 {mode:?} cache {cached}: items {} / {}, memory {} / {}",
                found.items, copied.items, found.memory, copied.memory
            );
            assert_eq!(
                (found.items, found.memory),
                (copied.items, copied.memory),
                "{mode:?} cache {cached}"
            );
            // A node with 2,000 references in `/Kids` is really read whole here.
            assert!(found.items > 2000, "{}", found.items);
        }
    }
}

fn duplicate(warnings: &[Warning]) -> Vec<&Warning> {
    warnings
        .iter()
        .filter(|warning| warning.code == "pdf.duplicate_key")
        .collect()
}

/// A4: the parse warnings of a holder are not repeated by a run (R4).
#[test]
fn a4_holder_parse_warnings_stay_in_document() {
    // A repeated key in a `/Pages` node: a direct D at the node (as V3) and D by reference (as V4).
    let resources = format!("/Count 2 /Resources {D}");
    let mut by_ref = indirect(1, "/Count 2 /Resources 30 0 R", None);
    by_ref.insert(30, D.as_bytes().to_vec());
    for mode in MODES {
        let mut seen = Vec::new();
        for objects in [indirect(1, &resources, None), by_ref.clone()] {
            let bytes = build(&objects, b"");
            let doc = open(&bytes, true);
            assert_eq!(duplicate(doc.warnings()).len(), 1, "{mode:?}");
            let found = got(&bytes, 1, mode, true);
            assert!(
                !found
                    .warnings
                    .iter()
                    .any(|(code, _)| *code == "pdf.duplicate_key"),
                "{mode:?}: {:?}",
                found.warnings
            );
            seen.push(found.warnings);
        }
        assert_eq!(seen[0], seen[1], "{mode:?}");
    }
    // A repeated key in a page dictionary: for an indirect page the parse warning of its object is
    // in the run outcome; for a direct one only in the document warnings.
    let mut indirect_page = indirect(1, "", Some(D));
    indirect_page.insert(FIRST, page("2 0 R", Some(D), " /X 1 /X 2").into_bytes());
    let direct_page = direct(1, "", Some(D), " /X 1 /X 2");
    for mode in MODES {
        let bytes = build(&indirect_page, b"");
        let doc = open(&bytes, true);
        let interpreter = Interpreter::new(&doc, Options::default())
            .expect("layers")
            .value;
        let page = doc.page(1).expect("page").expect("page");
        let (outcome, _) = measured(&interpreter, &page, mode);
        let found = duplicate(&outcome.warnings);
        assert_eq!(found.len(), 1, "{mode:?}: {:?}", outcome.warnings);
        assert_eq!(found[0].object, Some(ObjId::new(FIRST, 0)));

        let bytes = build(&direct_page, b"");
        let doc = open(&bytes, true);
        assert_eq!(duplicate(doc.warnings()).len(), 1, "{mode:?}");
        let found = got(&bytes, 1, mode, true);
        assert!(
            !found
                .warnings
                .iter()
                .any(|(code, _)| *code == "pdf.duplicate_key"),
            "{mode:?}: {:?}",
            found.warnings
        );
    }
}
