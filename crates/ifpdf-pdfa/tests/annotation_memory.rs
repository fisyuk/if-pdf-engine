//! The check and the conversion copy nothing that many annotations or direct values share: a step
//! is paid per value, so a copy would cost values times bytes under one step each. Its own target:
//! the allocator counts the bytes of the whole process.
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use common::content::{form, page, report, stream};
use common::{ID, pdf};
use ifpdf_conform::Limits;
use ifpdf_cos::Bytes;
use ifpdf_model::Document;
use ifpdf_pdfa::{A2B, PdfaTarget, Policy};

/// An allocator that counts the bytes ever asked for.
struct Counting;

static ASKED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: all calls are passed to `System` unchanged; the counter only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ASKED.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: the contract of `GlobalAlloc::alloc` is passed to `System` as it is.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the block was allocated by this same allocator with the same `layout`.
        unsafe { System.dealloc(pointer, layout) };
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// `annotations` annotations with `keys`; object 4 is `shared`, object 5 a form.
fn file(annotations: usize, keys: &str, shared: &str) -> Vec<u8> {
    let annots: String = (0..annotations)
        .map(|index| format!("{} 0 R ", index + 6))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> /Annots [{annots}] >>"
        )
        .into_bytes(),
        shared.as_bytes().to_vec(),
        form("", b""),
    ];
    for _ in 0..annotations {
        objects.push(
            format!("<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] {keys} >>").into_bytes(),
        );
    }
    pdf(&objects, ID)
}

/// One measurement at a time: the counter is of the whole process.
static ONE: Mutex<()> = Mutex::new(());

/// The bytes `run` asks for more for `large` than for `small`, with 2 users and with 200 of them.
fn added(
    run: &dyn Fn(&[u8]),
    input: &dyn Fn(usize, &str) -> Vec<u8>,
    [small, large]: [&str; 2],
) -> [usize; 2] {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let asked = |users, text: &str| {
        let input = input(users, text);
        let before = ASKED.load(Ordering::Relaxed);
        run(&input);
        ASKED.load(Ordering::Relaxed) - before
    };
    [2, 200].map(|users| asked(users, large).saturating_sub(asked(users, small)))
}

fn check(input: &[u8]) {
    let _ = report(input, &A2B);
}

/// The conversion that removes what it finds.
fn repair(input: &[u8]) {
    converted(input, Policy::Remove);
}

/// The plan of every removal: a name of more than 127 bytes is itself a fault that `Remove` refuses.
fn plan(input: &[u8]) {
    converted(input, Policy::Keep);
}

fn converted(input: &[u8], policy: Policy) {
    let limits = ifpdf_model::Limits::default();
    let mut doc = Document::open(Bytes::from(input.to_vec()), &limits).expect("opens");
    let target = PdfaTarget {
        part: &A2B,
        policy,
        output_intent: None,
        device_defaults: None,
        date: None,
        flatten: None,
        fonts: None,
    };
    ifpdf_pdfa::convert(&mut doc, &target, &Limits::default()).expect("converts");
}

/// The bytes a large shared value adds to a check do not grow with the annotations that name it.
#[test]
fn a_shared_value_is_not_copied_for_each_annotation() {
    let zeros = "0 ".repeat(10_000);
    let cases = [
        (
            "a state of /N",
            "/F 4 /AS /s /AP << /N 4 0 R >>",
            "<< /s [*] >>",
        ),
        ("/N of /AP", "/F 4 /AP 4 0 R", "<< /N [*] >>"),
        ("/F", "/F 4 0 R /AP << /N 5 0 R >>", "[*]"),
    ];
    let mut copied = Vec::new();
    for (name, keys, shared) in cases {
        let input = |annotations, text: &str| file(annotations, keys, &shared.replace('*', text));
        let [few, many] = added(&check, &input, ["", &zeros]);
        if many >= 2 * few {
            copied.push(format!(
                "{name}: {few} bytes for 2 annotations, {many} for 200"
            ));
        }
    }
    assert!(copied.is_empty(), "{copied:#?}");
}

/// A Type 3 font with the name `name` written in a page, its glyph with the resources `resources` and
/// the content `glyph`: `name` stands in the way of each of them.
fn below_a_font(name: &str, resources: &str, glyph: &str, extras: Vec<Vec<u8>>) -> Vec<u8> {
    let mut objects = vec![stream("", format!("9 0 d0 {glyph}").as_bytes())];
    objects.extend(extras);
    page(
        &format!(
            "/Font << /{name} << /Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] \
             /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /a 5 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
             /Widths [9] /Resources << {resources} >> >> >>"
        ),
        format!("BT /{name} 9 Tf (a) Tj ET").as_bytes(),
        objects,
    )
}

/// `count` entries by their number.
fn each(count: usize, entry: &dyn Fn(usize) -> String) -> String {
    (0..count).map(entry).collect()
}

/// What stands above or beside many direct values of one object adds the same bytes to the check and to
/// the conversion for 2 of the values and for 200: a long name in their ways, the other states of the
/// object. Catches a way written for a value without a finding, a finding with the whole of a long way
/// and a halftone found through a list of all the states.
#[test]
fn what_direct_values_share_is_not_copied_for_each() {
    const HALFTONE: &str = "/Type /Halftone /HalftoneType 1 /Frequency 60 /Angle 0 \
                            /SpotFunction /Round /HalftoneName (x)";
    let long = "n".repeat(100_000);
    // As long as a way that is not cut lets a name be.
    let fitting = "n".repeat(900);
    let others = each(2_000, &|at| format!("/t{at} << /HT 6 0 R >> "));
    let states = |values, state: &str| each(values, &|at| format!("/s{at} << {state} >> "));
    let used = |values| each(values, &|at| format!("/s{at} gs "));
    let good = |values, name: &str| {
        let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
        let fonts = each(values, &|at| format!("/f{at} {font} "));
        let resources = format!(
            "/ExtGState << {} >> /Font << {fonts} >>",
            states(values, "/LW 1")
        );
        let selected = each(values, &|at| format!("/f{at} 1 Tf "));
        let glyph = format!("{} BT {selected} ET", used(values));
        below_a_font(name, &resources, &glyph, Vec::new())
    };
    let faulty = |values, name: &str| {
        let resources = format!("/ExtGState << {} >>", states(values, "/TR /Identity"));
        below_a_font(name, &resources, &used(values), Vec::new())
    };
    let above = |values, name: &str| {
        let held = format!(
            "<< /{name} << /ExtGState << {} >> >> >>",
            states(values, "/HT 6 0 R")
        );
        page(
            "/ExtGState << /G << /HT 6 0 R >> >>",
            b"/G gs",
            vec![held.into_bytes(), format!("<< {HALFTONE} >>").into_bytes()],
        )
    };
    let beside = |values, others: &str| {
        let own = states(values, &format!("/HT << {HALFTONE} >>"));
        page(
            &format!("/ExtGState << {own} {others} >>"),
            used(values).as_bytes(),
            vec![b"null".to_vec(), format!("<< {HALFTONE} >>").into_bytes()],
        )
    };
    type Case<'c> = (
        &'c str,
        &'c dyn Fn(&[u8]),
        &'c dyn Fn(usize, &str) -> Vec<u8>,
        [&'c str; 2],
    );
    let cases: [Case<'_>; 4] = [
        ("values without a finding", &check, &good, ["n", &fitting]),
        ("findings", &check, &faulty, ["n", &long]),
        ("states with /HT", &plan, &above, ["n", &long]),
        (
            "states beside the halftones",
            &repair,
            &beside,
            ["", &others],
        ),
    ];
    let mut copied = Vec::new();
    for (name, run, input, texts) in cases {
        let [few, many] = added(run, input, texts);
        if many >= 2 * few {
            copied.push(format!("{name}: {few} bytes for 2 values, {many} for 200"));
        }
    }
    assert!(copied.is_empty(), "{copied:#?}");
}

/// The walks over the entries without a value copy nothing that many of them share: a long name
/// above references that loop, a category of states that many resources name.
#[test]
fn what_entries_without_a_value_share_is_not_copied_for_each() {
    let long = "n".repeat(100_000);
    let states = each(2_000, &|at| format!("/t{at} << /LW 1 >> "));
    let looped = |values, name: &str| {
        let items = "5 0 R ".repeat(values);
        let held = format!("<< /{name} [{items}] >>");
        page("", b"n", vec![b"5 0 R".to_vec(), held.into_bytes()])
    };
    let category = |values, states: &str| {
        let mut objects = vec![format!("<< /G << /TR 9999 0 R >> {states} >>").into_bytes()];
        objects.extend((0..values).map(|_| b"<< /ExtGState 5 0 R >>".to_vec()));
        page("", b"n", objects)
    };
    type Case<'c> = (&'c str, &'c dyn Fn(usize, &str) -> Vec<u8>, [&'c str; 2]);
    let cases: [Case<'_>; 2] = [
        ("references that loop", &looped, ["n", &long]),
        ("users of a category", &category, ["", &states]),
    ];
    let mut copied = Vec::new();
    for (name, input, texts) in cases {
        let [few, many] = added(&plan, input, texts);
        if many >= 2 * few {
            copied.push(format!("{name}: {few} bytes for 2, {many} for 200"));
        }
    }
    assert!(copied.is_empty(), "{copied:#?}");
}

/// A dictionary of many keys that loop is built anew once, not once for each key: the bytes asked
/// for grow with the keys, not with their square.
#[test]
fn a_dictionary_of_references_that_loop_is_built_once() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let [few, many] = [1_000, 8_000].map(|keys| {
        let held = format!("<< {} >>", each(keys, &|at| format!("/k{at} 5 0 R ")));
        let input = page("", b"n", vec![b"5 0 R".to_vec(), held.into_bytes()]);
        let before = ASKED.load(Ordering::Relaxed);
        plan(&input);
        ASKED.load(Ordering::Relaxed) - before
    });
    assert!(
        many <= 12 * few,
        "{few} bytes for 1,000 keys, {many} for 8,000"
    );
}

/// A place where a name, a number or a dictionary is read costs the same whatever the reference
/// leads to. One row for each reader: the check of an optional content group, the list of the
/// content streams, the filters of an LZW stream, the output intents, the blend mode of an array.
#[test]
fn values_are_not_copied() {
    let zeros = "0 ".repeat(10_000);
    let nulls = "null ".repeat(10_000);
    let shared = |text: &str| format!("[{text}]").into_bytes();
    let objects = |users, text: &str, one: &dyn Fn() -> Vec<u8>| {
        let mut objects = vec![shared(text)];
        objects.extend((0..users).map(|_| one()));
        objects
    };
    let refs = |users| each(users, &|at| format!("{} 0 R ", 6 + at));
    let named = |users| each(users, &|at| format!("/n{at} {} 0 R ", 6 + at));
    let xobjects = |users, text: &str| {
        let extras = objects(users, text, &|| {
            stream("/Type /XObject /Subtype 5 0 R", b"")
        });
        let used = each(users, &|at| format!("/n{at} Do "));
        let resources = format!("/XObject << {} >>", named(users));
        page(&resources, used.as_bytes(), extras)
    };
    let patterns = |users, text: &str| {
        let extras = objects(users, text, &|| b"<< /PatternType 5 0 R >>".to_vec());
        let used = each(users, &|at| format!("/n{at} scn 1 1 1 1 re f "));
        let resources = format!("/Pattern << {} >>", named(users));
        page(&resources, format!("/Pattern cs {used}").as_bytes(), extras)
    };
    let groups = |users, text: &str| {
        let extras = objects(users, text, &|| b"<< /Type /OCG /Name 5 0 R >>".to_vec());
        let list = refs(users);
        let catalog = format!("/OCProperties << /OCGs [{list}] /D << /Name (d) /Order [] >> >>");
        common::content::catalogued(&catalog, "", "/Resources << >>", b"n", extras)
    };
    let filters = |users, text: &str| {
        let mut extras = objects(users, "", &|| stream("/Filter 5 0 R", b"\x80\x0b\x60"));
        extras[0] = format!("[/LZWDecode {text}]").into_bytes();
        let streams = format!("/Resources << >> /Streams [{}]", refs(users));
        common::content::file("", &streams, b"n", extras)
    };
    let intents = |users, text: &str| {
        let mut extras = vec![format!("<< /S /GTS_X /Held [{text}] >>").into_bytes()];
        extras.extend((0..2).map(|_| stream("/N 3", b"profile")));
        let intent = |at| format!("<< /S /GTS_PDFX /DestOutputProfile {at} 0 R >>");
        let list = format!("{} {} {}", intent(6), intent(7), "5 0 R ".repeat(users));
        let catalog = format!("/OutputIntents [{list}]");
        common::content::catalogued(&catalog, "", "/Resources << >>", b"n", extras)
    };
    let modes = |users, text: &str| {
        let state = format!("/BM [{} /Normal]", "5 0 R ".repeat(users));
        let resources = format!("/ExtGState << /G << {state} >> >>");
        page(&resources, b"/G gs 1 1 1 1 re f", vec![shared(text)])
    };
    type Case<'c> = (
        &'c str,
        &'c dyn Fn(&[u8]),
        &'c dyn Fn(usize, &str) -> Vec<u8>,
        &'c str,
    );
    let cases: [Case<'_>; 8] = [
        ("/Subtype, the list", &check, &xobjects, &zeros),
        ("/PatternType, the list", &check, &patterns, &zeros),
        ("/PatternType, the shadings", &plan, &patterns, &zeros),
        ("/Name of a group", &check, &groups, &zeros),
        ("/Filter", &plan, &filters, &nulls),
        ("/OutputIntents", &plan, &intents, &zeros),
        ("/BM, the check", &check, &modes, &zeros),
        ("/BM, the plan", &plan, &modes, &zeros),
    ];
    let mut copied = Vec::new();
    for (name, run, input, text) in cases {
        let [few, many] = added(run, input, ["", text]);
        if many >= 2 * few {
            copied.push(format!("{name}: {few} bytes for 2, {many} for 200"));
        }
    }
    assert!(copied.is_empty(), "{copied:#?}");
}
