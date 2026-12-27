//! Transfer unit tests: a walk panic rolls back the target, the map as before (A2 'rollback'; the
//! `cfg(test)` hook is not visible from `tests/`); the work of the member build and its sets,
//! what the page plan shares and how it counts repeats (D5, D6).
use std::sync::Arc;

use ifpdf_cos::testing::flat;

use super::annots::{Members, WORK};
use super::walk::PANIC_AT;
use super::*;
use crate::{Bytes, Limits, Version};

fn source() -> Document {
    let bytes = flat(
        "1.7",
        &[
            (1, 0, b"<< /Type /Catalog /Pages 2 0 R >>"),
            (2, 0, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            (
                3,
                0,
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>",
            ),
            (4, 0, b"<< /A 5 0 R /B 6 0 R >>"),
            (5, 0, b"<< /C 6 0 R >>"),
            (6, 0, b"[1 2 3]"),
        ],
    );
    Document::open(Bytes::from(bytes), &Limits::default()).unwrap()
}

fn target() -> Document {
    Document::new(Version { major: 1, minor: 7 }, &Limits::default()).unwrap()
}

/// A panic in the walk at the second object: the target as before, the next call gives the numbers
/// of a fresh registry.
#[test]
fn panic_in_walk_rolls_back_and_keeps_map() {
    let source = source();
    let mut fresh_target = target();
    let mut fresh = Transfer::new(&source);
    let expected = fresh
        .objects(&mut fresh_target, &[ObjId::new(4, 0)])
        .unwrap();

    let mut target = target();
    let before: Vec<ObjId> = target.store().changed().collect();
    let mut transfer = Transfer::new(&source);
    PANIC_AT.with(|cell| cell.set(Some(1)));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        transfer.objects(&mut target, &[ObjId::new(4, 0)])
    }));
    PANIC_AT.with(|cell| cell.set(None));
    assert!(caught.is_err(), "the panic hook fired");
    assert_eq!(target.store().changed().collect::<Vec<_>>(), before);
    assert!(transfer.map.is_empty(), "the map is as before");
    let again = transfer.objects(&mut target, &[ObjId::new(4, 0)]).unwrap();
    assert_eq!(again.value, expected.value);
    assert_eq!(again.report, expected.report);
}

/// The call budget also charges a stream without filters (its `Work` does not charge): two
/// decompressions of 600 bytes out of 1,000 — the second is `Limit`.
#[test]
fn budget_charges_unfiltered_bytes() {
    let plain = ifpdf_cos::Stream {
        dict: ifpdf_cos::Dict::default(),
        data: Bytes::from(vec![b'x'; 600]).slice(0..600),
    };
    let doc = target();
    let mut budget = Budget::new(1000);
    let mut total = 0;
    budget
        .decode(&doc, &plain, |chunk| total += chunk.len())
        .unwrap();
    let error = budget
        .decode(&doc, &plain, |chunk| total += chunk.len())
        .unwrap_err();
    assert_eq!((error.kind, total), (ErrorKind::Limit, 600));
}

fn open(objects: &[(u32, String)], limits: &Limits) -> Document {
    let list: Vec<(u32, u16, &[u8])> = objects.iter().map(|(n, b)| (*n, 0, b.as_bytes())).collect();
    Document::open(Bytes::from(flat("1.7", &list)), limits).unwrap()
}

/// Catalog 1 with `catalog`, page 3, and `more`.
fn one_page(catalog: &str, page: &str, more: Vec<(u32, String)>) -> Vec<(u32, String)> {
    let mut objects = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {page} >>"),
        ),
    ];
    objects.extend(more);
    objects
}

fn refs(numbers: impl Iterator<Item = u32>) -> String {
    numbers.map(|n| format!("{n} 0 R ")).collect()
}

/// The build is linear in the file: objects read, items stepped over and items cloned are at most
/// twice the items of the file, whatever many fields and pages share.
#[test]
fn build_is_linear() {
    const N: u32 = 200;
    let ids = || 10..10 + N;
    let form = format!("/AcroForm << /Fields [{}] >>", refs(ids()));
    let shared = |body: String| {
        let mut more = vec![(4, body), (5, "<< /T (k) >>".to_owned())];
        more.extend(ids().map(|n| (n, "<< /T (f) /Kids 4 0 R >>".to_owned())));
        one_page(&form, "", more)
    };
    let names: String = (0..N).map(|n| format!("/K{n} 0 ")).collect();
    let mut ints = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            format!("<< /Type /Pages /Kids [{}] /Count {N} >>", refs(ids())),
        ),
        (3, format!("[{}]", "0 ".repeat(N as usize))),
    ];
    ints.extend(ids().map(|n| {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Annots 3 0 R >>";
        (n, page.to_owned())
    }));
    for (what, objects) in [
        ("fields", shared(format!("[{}]", refs(ids())))),
        ("names", shared(format!("<< {names} >>"))),
        (
            "fresh",
            shared(format!("[{}]", "5 0 R ".repeat(N as usize))),
        ),
        ("ints", ints),
    ] {
        let source = open(&objects, &Limits::default());
        let items: usize = objects
            .iter()
            .map(|(n, _)| source.get(ObjId::new(*n, 0)).unwrap().unwrap().items)
            .sum();
        WORK.with(|cell| cell.set(0));
        Members::build(&source);
        let work = WORK.with(std::cell::Cell::get);
        assert!(work > 0 && work <= 2 * items, "{what}: {work} of {items}");
    }
}

/// The set asks where a number leads once: `/Hide` actions that name one object heavier than the
/// cache do not parse it again for each action.
#[test]
fn a_target_is_followed_once() {
    let parsed = |actions: usize| {
        let next = "<< /S /Hide /T 8 0 R >> ".repeat(actions);
        let objects = one_page(
            "",
            "/Annots [7 0 R]",
            vec![
                (
                    7,
                    format!(
                        "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] \
                         /A << /S /Hide /T 8 0 R /Next [{next}] >> >>"
                    ),
                ),
                (8, format!("[{}]", "0 ".repeat(2000))),
            ],
        );
        let limits = Limits {
            cache_items: 1000,
            ..Limits::default()
        };
        let source = open(&objects, &limits);
        let file = source.store().file().unwrap();
        let before = file.parse_count();
        Transfer::new(&source)
            .pages(&mut target(), &[1], 1)
            .unwrap();
        file.parse_count() - before
    };
    assert_eq!(parsed(10), parsed(100));
}

/// The sets of the build: array 20 is both `/Annots` and `/Fields`, its item 30 has `/Kids` with a
/// loop, 40 is a field and a widget, 60 climbs to nodes outside `/Fields` with a loop in `/Parent`;
/// page 4 names a widget of the group, an annotation and 71, a widget by a reference in `/Subtype`
/// (D8).
#[test]
fn the_sets_of_the_build() {
    let widget = "/Type /Annot /Subtype /Widget /Rect [0 0 1 1]";
    let objects: Vec<(u32, String)> = [
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields 20 0 R >> >>",
        ),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 9 9] >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R /Annots 20 0 R >>"),
        (
            4,
            "<< /Type /Page /Parent 2 0 R /Annots [31 0 R 70 0 R 71 0 R] >>",
        ),
        (20, "[30 0 R 40 0 R 50 0 R 60 0 R]"),
        (30, "<< /T (g) /Kids [31 0 R 32 0 R] >>"),
        (31, "<< W /Parent 30 0 R >>"),
        (32, "<< /T (n) /Parent 30 0 R /Kids [30 0 R] >>"),
        (40, "<< W /FT /Tx /T (w) >>"),
        (50, "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] >>"),
        (60, "<< W /Parent 61 0 R >>"),
        (61, "<< /T (o) /Parent 62 0 R >>"),
        (62, "<< /T (p) /Parent 61 0 R >>"),
        (70, "<< /Type /Annot /Subtype /Text /Rect [0 0 1 1] >>"),
        (71, "<< /Type /Annot /Subtype 72 0 R /Rect [0 0 1 1] >>"),
        (72, "/Widget"),
    ]
    .map(|(n, body)| (n, body.replace("<< W", &format!("<< {widget}"))))
    .into();
    let members = Members::build(&open(&objects, &Limits::default()));
    let numbers = |set: &BTreeSet<ObjId>| set.iter().map(|id| id.num).collect::<Vec<_>>();
    assert_eq!(numbers(&members.annots), [30, 50, 70]);
    assert_eq!(numbers(&members.form), [30, 31, 32, 40, 50, 60, 61, 62, 71]);
}

/// The plan of `numbers` with the bound `bound` of the repeats.
fn planned(
    source: &Document,
    numbers: &[usize],
    bound: usize,
) -> Result<(Vec<page::PagePlan>, Vec<PageWidget>), Error> {
    let mut transfer = Transfer::new(source);
    transfer.members = Some(Members::build(source));
    target().batch(|batch| {
        let mut session = Session::new(&transfer, batch)?;
        session.members = transfer.members.as_ref();
        page::plan(&mut session, numbers, (false, false), bound)
    })
}

/// Pages 3 and 4 under one direct `/MediaBox`, with `first` and `second` in their dictionaries; a
/// shared array 5, a widget 6, a note 7 of 11 items and a note 8.
fn two_pages(first: &str, second: &str) -> Document {
    two_pages_in("", first, second)
}

/// The same with `root` in the node above the pages.
fn two_pages_in(root: &str, first: &str, second: &str) -> Document {
    let page = |more: &str| format!("<< /Type /Page /Parent 2 0 R /Resources << >> {more} >>");
    let objects = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_owned()),
        (
            2,
            format!("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 9 9] {root} >>"),
        ),
        (3, page(first)),
        (4, page(second)),
        (5, "[6 0 R 7 0 R]".to_owned()),
        (
            6,
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (w) /Rect [0 0 1 1] >>".to_owned(),
        ),
        (
            7,
            "<< /Type /Annot /Subtype /Text /Rect [0 0 1 1] /C [0 0 1] >>".to_owned(),
        ),
        (8, "<< /Subtype /Text /Rect [0 0 1 1] >>".to_owned()),
    ];
    open(&objects, &Limits::default())
}

/// The plan holds a dictionary, a list and an inherited value once, whatever the places: the
/// output is the same without it, only the memory is not.
#[test]
fn the_plan_shares_its_dictionaries() {
    let source = two_pages("/Annots 5 0 R", "/Annots 5 0 R");
    let (plans, widgets) = planned(&source, &[1, 2, 1], usize::MAX).unwrap();
    let [first, second, again] = &plans[..] else {
        panic!("{} plans", plans.len());
    };
    assert!(Arc::ptr_eq(&first.source, &again.source), "one page");
    assert!(
        Arc::ptr_eq(&first.source.list, &second.source.list),
        "one array of /Annots"
    );
    let (_, one, _) = &first.source.inherited[0];
    let (_, other, _) = &second.source.inherited[0];
    assert!(Arc::ptr_eq(one, other), "one /MediaBox of the root");
    assert_eq!(widgets.len(), 3);
    assert!(
        widgets
            .iter()
            .all(|w| Arc::ptr_eq(&w.dict, &widgets[0].dict)),
        "one widget"
    );
}

/// What repeats in a call is counted, and nothing else: a page by its items without those of
/// `/Annots` and with the inherited `/MediaBox`, an annotation by its items, 8 at least, a widget
/// by 2.
#[test]
fn repeats_of_a_call_are_counted() {
    // Five pairs with `/Annots`, the pair and four numbers of `/MediaBox`.
    const PAGE: usize = 4 + 5;
    for (what, first, second, numbers, repeats) in [
        (
            "a page with /Annots, two widgets in it",
            "/Annots [6 0 R 6 0 R]",
            "",
            vec![1, 1],
            PAGE + 3 * 2,
        ),
        (
            "a note twice on a page",
            "/Annots [7 0 R 7 0 R]",
            "",
            vec![1],
            11,
        ),
        ("a small note", "/Annots [8 0 R 8 0 R]", "", vec![1], 8),
        (
            "a note of two pages",
            "/Annots [7 0 R]",
            "/Annots [8 0 R 7 0 R]",
            vec![1, 2],
            11,
        ),
        (
            "a shared array",
            "/Annots 5 0 R",
            "/Annots 5 0 R",
            vec![1, 2, 1],
            PAGE + 2 * (2 + 11),
        ),
        (
            "nothing",
            "/Annots [6 0 R 7 0 R]",
            "/Annots [8 0 R]",
            vec![1, 2],
            0,
        ),
    ] {
        let source = two_pages(first, second);
        if let Err(error) = planned(&source, &numbers, repeats) {
            panic!("{what}: {error}");
        }
        if let Some(under) = repeats.checked_sub(1) {
            let refused = planned(&source, &numbers, under).map(|_| ()).unwrap_err();
            assert_eq!(refused.kind, ErrorKind::Limit, "{what}");
            let said = format!("take {repeats} items, the limit is {under}");
            assert!(refused.message.ends_with(&said), "{what}: {refused}");
        }
    }
}

/// An inherited value counts for each page after the first under its holder, by what it has over
/// the four items of a rectangle: pages that inherit their boxes repeat nothing.
#[test]
fn a_long_inherited_value_counts_for_every_page() {
    // Two pairs and three array items in one of them: five items.
    let long = "/CropBox << /A 0 /B [0 0 0] >>";
    for (what, root, numbers, repeats) in [
        ("rectangles", "/CropBox [0 0 5 5]", vec![1, 2], 0),
        ("a long dictionary", long, vec![1, 2], 1),
        // The page twice: three pairs, two for the boxes and four items of each.
        (
            "and a page twice",
            long,
            vec![1, 2, 1],
            1 + (3 + 2 + 2 * 4) + 1,
        ),
    ] {
        let source = two_pages_in(root, "", "");
        if let Err(error) = planned(&source, &numbers, repeats) {
            panic!("{what}: {error}");
        }
        if let Some(under) = repeats.checked_sub(1) {
            let refused = planned(&source, &numbers, under).map(|_| ()).unwrap_err();
            assert_eq!(refused.kind, ErrorKind::Limit, "{what}");
        }
    }
}
