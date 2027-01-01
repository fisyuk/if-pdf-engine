//! Editing the page tree and the attributes of a leaf: synthetics on
//! `ifpdf_cos::testing::Builder`. In each case the in-memory document and the same one after a
//! write (a full `Classic`; appending — `pdfe-incremental/tests/pages.rs`) and a new open give the
//! same pages and attributes; the set of changed numbers (`Store::changed()`) is the expected one;
//! the untouched objects of the `Classic` output are the same bytes.
mod common;

use std::collections::BTreeSet;

use common::{build, objects, stream};
use ifpdf_cos::Entry;
use ifpdf_model::page_tree::{
    Inheritable, PageTree, TreeEntry, check_range, dict_of, distinct, kids_of, null_kids_refusal,
    page_labels_warning, page_of, rect_object,
};
use ifpdf_model::{
    BoxKind, Bytes, Dict, Document, Error, ErrorKind, Layout, Limits, Name, ObjId, Object, Put,
    Rect, Repair, SaveOptions, Transfer, Version, Warning,
};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn rect(left: f64, bottom: f64, right: f64, top: f64) -> Rect {
    Rect {
        left,
        bottom,
        right,
        top,
    }
}

/// A flat tree: root 2 with MediaBox `[0 0 200 100]` and empty resources, pages 10, 11, … with
/// content 100, 101, …; `page` — an addition to the page dictionaries, `catalog` — to the catalog,
/// `extra` — the other bodies.
fn flat_with(n: u32, page: &str, catalog: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 10 + i)).collect();
    let mut list = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (
            2,
            format!(
                "<< /Type /Pages /Count {n} /Kids [{}] /MediaBox [0 0 200 100] /Resources << >> >>",
                kids.join(" ")
            ),
        ),
    ];
    for i in 0..n {
        list.push((
            10 + i,
            format!(
                "<< /Type /Page /Parent 2 0 R /Contents {} 0 R {page} >>",
                100 + i
            ),
        ));
        list.push((100 + i, stream("", &format!("0 g {i} 0 10 10 re f"))));
    }
    list.extend(objects(extra));
    build("1.7", &list, "", &[])
}

fn flat(n: u32) -> Vec<u8> {
    flat_with(n, "", "", &[])
}

/// Three levels with unequal nodes and inheritance at different levels: root 2 `[A=3, 20, B=4]`
/// (MediaBox `[0 0 200 100]`, `/Resources 50 0 R`, `/Rotate 90`); A `[21 22]` (CropBox `[10 10 190
/// 90]`, direct `/Resources`, MediaBox by reference 51); B `[C=5, 25]` (`/Rotate 180`, `/CropBox
/// null`); C `[23 24]` (`/Rotate null`). Page order: 21, 22, 20, 23, 24, 25.
fn deep_with(catalog: &str, extra: &[(u32, &str)]) -> Vec<u8> {
    let mut list = objects(&[
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 20 0 R 4 0 R] /Count 6 /MediaBox [0 0 200 100] \
             /Resources 50 0 R /Rotate 90 >>",
        ),
        (
            3,
            "<< /Type /Pages /Parent 2 0 R /Kids [21 0 R 22 0 R] /Count 2 \
             /CropBox [10 10 190 90] /Resources << /Font << >> >> /MediaBox 51 0 R >>",
        ),
        (
            4,
            "<< /Type /Pages /Parent 2 0 R /Kids [5 0 R 25 0 R] /Count 3 /Rotate 180 \
             /CropBox null >>",
        ),
        (
            5,
            "<< /Type /Pages /Parent 4 0 R /Kids [23 0 R 24 0 R] /Count 2 /Rotate null >>",
        ),
        (20, "<< /Type /Page /Parent 2 0 R >>"),
        (21, "<< /Type /Page /Parent 3 0 R >>"),
        (22, "<< /Type /Page /Parent 3 0 R >>"),
        (23, "<< /Type /Page /Parent 5 0 R >>"),
        (24, "<< /Type /Page /Parent 5 0 R >>"),
        (25, "<< /Type /Page /Parent 4 0 R >>"),
        (50, "<< >>"),
        (51, "[0 0 300 300]"),
    ]);
    list.push((1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")));
    list.extend(objects(extra));
    build("1.7", &list, "", &[])
}

fn deep() -> Vec<u8> {
    deep_with("", &[])
}

/// The object numbers of the pages in order.
fn pages(doc: &Document) -> Vec<u32> {
    (1..=doc.page_count())
        .map(|n| doc.page(n).unwrap().unwrap().id().unwrap().num)
        .collect()
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

fn set(numbers: &[u32]) -> BTreeSet<u32> {
    numbers.iter().copied().collect()
}

/// What the model reads of a page: the number, the effective boxes, rotation, `/UserUnit`,
/// resources (a dictionary).
#[derive(Debug, PartialEq)]
struct Seen {
    id: u32,
    boxes: Vec<[f64; 4]>,
    rotate: u16,
    user_unit: f64,
    resources: Dict,
}

fn seen(doc: &Document) -> Vec<Seen> {
    (1..=doc.page_count())
        .map(|n| {
            let page = doc.page(n).unwrap().unwrap();
            let boxes = [
                BoxKind::Media,
                BoxKind::Crop,
                BoxKind::Bleed,
                BoxKind::Trim,
                BoxKind::Art,
            ]
            .iter()
            .map(|kind| {
                let r = page.effective(*kind).unwrap().value;
                [r.left, r.bottom, r.right, r.top]
            })
            .collect();
            Seen {
                id: page.id().unwrap().num,
                boxes,
                rotate: page.rotate(),
                user_unit: page.user_unit(),
                resources: page.resources().dict().clone(),
            }
        })
        .collect()
}

fn classic() -> SaveOptions {
    SaveOptions {
        layout: Layout::Classic,
        ..SaveOptions::default()
    }
}

/// An object body in the file by the xref table.
fn raw(doc: &Document, number: u32) -> Option<Vec<u8>> {
    let file = doc.store().file()?;
    match file.index().entries.get(&number)? {
        Entry::Direct { span, .. } => Some(file.bytes()[span.clone()].to_vec()),
        _ => None,
    }
}

/// Write and a new open: the same pages and attributes; the untouched `Classic` objects — the same
/// bytes.
fn check_saved(doc: &Document) {
    let expected = seen(doc);
    let changed = changed(doc);
    let saved = doc.save(&classic()).unwrap();
    let reopened = open(&saved.bytes);
    assert_eq!(seen(&reopened), expected);
    let numbers: Vec<u32> = doc
        .store()
        .file()
        .unwrap()
        .index()
        .entries
        .keys()
        .copied()
        .collect();
    for number in numbers {
        if changed.contains(&number) {
            continue;
        }
        if let Some(before) = raw(doc, number) {
            assert_eq!(raw(&reopened, number), Some(before), "object {number}");
        }
    }
}

fn kind(error: ifpdf_model::Error) -> ErrorKind {
    error.kind
}

// --- remove_pages ------------------------------------------------------------------------

#[test]
fn remove_one_and_several() {
    let mut doc = open(&flat(4));
    let removed = doc.remove_pages(&[2]).unwrap();
    assert!(removed.warnings.is_empty(), "{:?}", removed.warnings);
    assert_eq!(pages(&doc), vec![10, 12, 13]);
    assert_eq!(changed(&doc), set(&[2]));
    // The page object is in use.
    assert!(doc.get(ObjId::new(11, 0)).unwrap().is_some());
    check_saved(&doc);
    let mut doc = open(&flat(4));
    doc.remove_pages(&[4, 1]).unwrap();
    assert_eq!(pages(&doc), vec![11, 12]);
    check_saved(&doc);
}

/// The last pages of a node: the node leaves the `/Kids` of its node, the `/Count` of the
/// ancestors.
#[test]
fn removing_the_last_pages_of_a_node_removes_the_node() {
    let mut doc = open(&deep());
    doc.remove_pages(&[4, 5]).unwrap();
    assert_eq!(pages(&doc), vec![21, 22, 20, 25]);
    assert_eq!(changed(&doc), set(&[2, 4]));
    let b = doc.get(ObjId::new(4, 0)).unwrap().unwrap();
    let ifpdf_model::Body::Object(Object::Dict(b)) = &b.body else {
        panic!()
    };
    assert_eq!(
        b.get(b"Kids"),
        Some(&Object::Array(vec![Object::Ref(ObjId::new(25, 0))]))
    );
    assert_eq!(b.get(b"Count"), Some(&Object::Int(1)));
    check_saved(&doc);
    // A page from the middle of a node: only the node and the ancestors.
    let mut doc = open(&deep());
    doc.remove_pages(&[4]).unwrap();
    assert_eq!(pages(&doc), vec![21, 22, 20, 24, 25]);
    assert_eq!(changed(&doc), set(&[2, 4, 5]));
    check_saved(&doc);
}

#[test]
fn remove_arguments_and_all_pages() {
    let mut doc = open(&flat(3));
    assert_eq!(
        kind(doc.remove_pages(&[1, 2, 3]).unwrap_err()),
        ErrorKind::Unsupported
    );
    assert_eq!(
        kind(doc.remove_pages(&[1, 1]).unwrap_err()),
        ErrorKind::Argument
    );
    assert_eq!(
        kind(doc.remove_pages(&[0]).unwrap_err()),
        ErrorKind::Argument
    );
    assert_eq!(
        kind(doc.remove_pages(&[4]).unwrap_err()),
        ErrorKind::Argument
    );
    assert!(changed(&doc).is_empty());
}

/// Without external references `strip_unreachable` removes the removed page, with a bookmark it
/// does not, and the `edit.page_referenced` text says so.
#[test]
fn removed_page_and_strip_unreachable() {
    let strip = SaveOptions {
        strip_unreachable: true,
        ..classic()
    };
    let mut doc = open(&flat(2));
    doc.remove_pages(&[2]).unwrap();
    let out = open(&doc.save(&strip).unwrap().bytes);
    assert!(out.get(ObjId::new(11, 0)).unwrap().is_none());
    let mut doc = open(&flat_with(
        2,
        "",
        "/Outlines 30 0 R",
        &[
            (
                30,
                "<< /Type /Outlines /First 31 0 R /Last 31 0 R /Count 1 >>",
            ),
            (31, "<< /Title (b) /Parent 30 0 R /Dest [11 0 R /Fit] >>"),
        ],
    ));
    let removed = doc.remove_pages(&[2]).unwrap();
    assert_eq!(removed.warnings.len(), 1, "{:?}", removed.warnings);
    let warning = &removed.warnings[0];
    assert_eq!(warning.code, "edit.page_referenced");
    assert_eq!(warning.object, Some(ObjId::new(11, 0)));
    assert!(warning.text.contains("removed page 2"), "{}", warning.text);
    assert!(warning.text.contains("31"), "{}", warning.text);
    assert!(
        warning.text.contains("strip_unreachable"),
        "{}",
        warning.text
    );
    let out = open(&doc.save(&strip).unwrap().bytes);
    assert!(out.get(ObjId::new(11, 0)).unwrap().is_some());
}

/// `keep_pages` leaves the page tree `remove_pages` of the other pages leaves, on nested nodes,
/// on a page object that stands twice and on `/Kids` by reference. A page left out that is a
/// direct dictionary refuses in both; the refusals of the list change nothing.
#[test]
fn kept_pages_are_the_rest_of_the_removed() {
    let build = |bodies: &[(u32, &str)]| build("1.7", &objects(bodies), "", &[]);
    let twice = build(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [4 0 R 5 0 R] /Count 4 /MediaBox [0 0 10 10] /Resources << >> >>",
        ),
        (3, "<< /Type /Page /Parent 4 0 R >>"),
        (
            4,
            "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R 10 0 R] /Count 2 >>",
        ),
        (
            5,
            "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R 11 0 R] /Count 2 >>",
        ),
        (10, "<< /Type /Page /Parent 4 0 R >>"),
        (11, "<< /Type /Page /Parent 5 0 R >>"),
    ]);
    let by_reference = build(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids 6 0 R /Count 3 /MediaBox [0 0 10 10] /Resources << >> >>",
        ),
        (4, "<< /Type /Pages /Parent 2 0 R /Kids 7 0 R /Count 2 >>"),
        (6, "[4 0 R 12 0 R]"),
        (7, "[10 0 R 11 0 R]"),
        (10, "<< /Type /Page /Parent 4 0 R >>"),
        (11, "<< /Type /Page /Parent 4 0 R >>"),
        (12, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    let strip = SaveOptions {
        strip_unreachable: true,
        ..classic()
    };
    for source in [deep(), twice, by_reference] {
        let count = open(&source).page_count();
        for mask in 1..1usize << count {
            let (kept, others): (Vec<usize>, Vec<usize>) =
                (1..=count).partition(|number| mask >> (number - 1) & 1 == 1);
            let (mut one, mut two) = (open(&source), open(&source));
            let numbers = pages(&one);
            one.keep_pages(&kept).unwrap();
            two.remove_pages(&others).unwrap();
            assert_eq!(
                pages(&one),
                kept.iter().map(|n| numbers[n - 1]).collect::<Vec<_>>()
            );
            let [one, two] = [one, two].map(|doc| doc.save(&strip).unwrap().bytes);
            assert!(*one == *two, "pages {kept:?}");
        }
        let mut doc = open(&source);
        for (list, expected) in [
            (vec![], ErrorKind::Unsupported),
            (vec![1, 1], ErrorKind::Argument),
            (vec![0], ErrorKind::Argument),
            (vec![count + 1], ErrorKind::Argument),
        ] {
            assert_eq!(kind(doc.keep_pages(&list).unwrap_err()), expected);
        }
        assert!(changed(&doc).is_empty());
    }
    let direct = build(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [<< /Type /Page /Parent 2 0 R >> 4 0 R] \
             /MediaBox [0 0 10 10] >>",
        ),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    let mut doc = open(&direct);
    let refused = doc.keep_pages(&[2]).unwrap_err();
    assert_eq!(kind(refused), kind(doc.remove_pages(&[1]).unwrap_err()));
    assert!(changed(&doc).is_empty());
}

/// R6: references from a bookmark, `/Dests`, `/Names /Dests`, `/OpenAction`, references of another
/// page and `/StructTreeRoot /Pg` — by count; an unreadable object — a skip and a count; a widget
/// and `/PageLabels`; references to the remaining pages — without warnings.
#[test]
fn references_to_removed_pages() {
    let catalog = "/Outlines 30 0 R /Dests 32 0 R /Names << /Dests 33 0 R >> \
                   /OpenAction [11 0 R /Fit] /StructTreeRoot 34 0 R /PageLabels 36 0 R";
    let extra = [
        (
            30,
            "<< /Type /Outlines /First 31 0 R /Last 31 0 R /Count 1 >>",
        ),
        (31, "<< /Title (b) /Parent 30 0 R /Dest [11 0 R /Fit] >>"),
        (32, "<< /a [11 0 R /Fit] /b [10 0 R /Fit] >>"),
        (33, "<< /Names [(x) [11 0 R /XYZ 0 0 0]] >>"),
        (34, "<< /Type /StructTreeRoot /K 35 0 R >>"),
        (35, "<< /Type /StructElem /S /P /P 34 0 R /Pg 11 0 R >>"),
        (36, "<< /Nums [0 << /S /D >>] >>"),
        // A reference of page 10 to page 11, a widget of page 11.
        (
            40,
            "<< /Type /Annot /Subtype /Link /Rect [0 0 1 1] /Dest [11 0 R /Fit] /P 10 0 R >>",
        ),
        (
            41,
            "<< /Type /Annot /Subtype /Widget /Rect [0 0 1 1] /P 11 0 R /FT /Tx >>",
        ),
        // Not readable: an odd number of dictionary items.
        (42, "<< /Type >>"),
    ];
    let source = {
        let kids = "10 0 R 11 0 R 12 0 R";
        let mut list = vec![
            (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
            (
                2,
                format!(
                    "<< /Type /Pages /Count 3 /Kids [{kids}] /MediaBox [0 0 200 100] /Resources << >> >>"
                ),
            ),
            (
                10,
                "<< /Type /Page /Parent 2 0 R /Annots [40 0 R] >>".to_string(),
            ),
            (
                11,
                "<< /Type /Page /Parent 2 0 R /Annots [41 0 R] >>".to_string(),
            ),
            (12, "<< /Type /Page /Parent 2 0 R >>".to_string()),
        ];
        list.extend(objects(&extra));
        build("1.7", &list, "", &[])
    };
    let mut doc = open(&source);
    let removed = doc.remove_pages(&[2]).unwrap();
    let codes: Vec<&str> = removed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(
        codes,
        [
            "edit.page_referenced",
            "edit.page_widgets",
            "edit.page_labels"
        ]
    );
    let text = &removed.warnings[0].text;
    // The catalog (/OpenAction), bookmark 31, /Dests 32, name tree 33, item 35, reference 40.
    assert!(text.contains("1, 31, 32, 33, 35, 40"), "{text}");
    assert!(text.contains("(total 6)"), "{text}");
    assert!(text.contains("objects not read: 1"), "{text}");
    assert_eq!(pages(&doc), vec![10, 12]);
    // Removing a page referred to only by its own annotations and references to the remaining pages
    // — without `edit.page_referenced`.
    let mut doc = open(&source);
    let removed = doc.remove_pages(&[3]).unwrap();
    let codes: Vec<&str> = removed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["edit.page_referenced", "edit.page_labels"]);
    assert!(removed.warnings[0].text.contains("are not checked"));
}

// --- Passed entries and old kids --------------------------------------------------------

/// The root 2 holds MediaBox, `/Rotate`, CropBox and `/Resources`; node N 10 holds them null or
/// missing (`/CropBox 9 0 R`, a free entry) over pages p1 31 (no keys) and p2 32 (its own `/Rotate
/// null`, `/Resources null`); node X 11 holds its own values over node M 12, which holds `/Rotate
/// null`, `/CropBox null`, `/Resources 6 0 R` (object 6 is `null`) over page p3 33.
fn passed_tree() -> Vec<u8> {
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 3 /MediaBox [0 0 200 100] /Rotate 90 \
             /CropBox [10 10 190 90] /Resources 50 0 R >>",
        ),
        (6, "null"),
        (
            10,
            "<< /Type /Pages /Parent 2 0 R /Kids [31 0 R 32 0 R] /Count 2 /MediaBox null \
             /Rotate null /CropBox 9 0 R /Resources null >>",
        ),
        (
            11,
            "<< /Type /Pages /Parent 2 0 R /Kids [12 0 R] /Count 1 /MediaBox [0 0 300 300] \
             /Rotate 180 /CropBox [20 20 180 80] /Resources 51 0 R >>",
        ),
        (
            12,
            "<< /Type /Pages /Parent 11 0 R /Kids [33 0 R] /Count 1 /Rotate null /CropBox null \
             /Resources 6 0 R >>",
        ),
        (31, "<< /Type /Page /Parent 10 0 R >>"),
        (
            32,
            "<< /Type /Page /Parent 10 0 R /Rotate null /Resources null >>",
        ),
        (33, "<< /Type /Page /Parent 12 0 R >>"),
        (50, "<< /ProcSet [/PDF] >>"),
        (51, "<< /ProcSet [/Text] >>"),
    ]);
    build("1.7", &list, "", &[9])
}

/// The chain of page p3 gives the CropBox from X past the nulls of M (`Shape::gives`), so a removed
/// CropBox becomes the MediaBox. The chain of page 25 of `deep` has `/CropBox null` (node B) and no
/// entry that gives a crop box, so removing the CropBox writes none.
///
#[test]
fn edits_past_passed_entries() {
    let mut doc = open(&deep());
    doc.set_box(&[6], BoxKind::Crop, None).unwrap();
    let page = doc.page(6).unwrap().unwrap();
    assert_eq!(page.dict().get(b"CropBox"), None);

    let mut doc = open(&passed_tree());
    doc.set_box(&[3], BoxKind::Crop, None).unwrap();
    let page = doc.page(3).unwrap().unwrap();
    assert_eq!(page.crop_box(), page.media_box());
}

/// The former indirect `/Kids` of a rewritten or departed node is not a reference to a removed
/// page.
#[test]
fn old_indirect_kids_are_not_references() {
    let codes = |bytes: &[u8], numbers: &[usize]| -> Vec<&'static str> {
        let mut doc = open(bytes);
        let removed = doc.remove_pages(numbers).unwrap();
        check_saved(&doc);
        removed.warnings.iter().map(|w| w.code).collect()
    };
    // A root with `/Kids 3 0 R`.
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids 3 0 R /Count 3 /MediaBox [0 0 10 10] /Resources << >> >>",
        ),
        (3, "[10 0 R 11 0 R 12 0 R]"),
        (10, "<< /Type /Page /Parent 2 0 R >>"),
        (11, "<< /Type /Page /Parent 2 0 R >>"),
        (12, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    assert!(codes(&build("1.7", &list, "", &[]), &[2]).is_empty());
    // A node leaves whole, its `/Kids` is by reference.
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Kids [4 0 R 12 0 R] /Count 3 /MediaBox [0 0 10 10] \
             /Resources << >> >>",
        ),
        (4, "<< /Type /Pages /Parent 2 0 R /Kids 5 0 R /Count 2 >>"),
        (5, "[10 0 R 11 0 R]"),
        (10, "<< /Type /Page /Parent 4 0 R >>"),
        (11, "<< /Type /Page /Parent 4 0 R >>"),
        (12, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    assert!(codes(&build("1.7", &list, "", &[]), &[1, 2]).is_empty());
}

// --- A page repeat and a direct dictionary ----------------------------------------------------

type Attempt = dyn Fn(&mut Document) -> Result<(), ifpdf_model::Error>;

#[test]
fn repeated_and_direct_pages_are_unsupported() {
    let repeated = build(
        "1.7",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Count 3 /Kids [3 0 R 3 0 R 4 0 R] /MediaBox [0 0 10 10] >>",
            ),
            (3, "<< /Type /Page /Parent 2 0 R >>"),
            (4, "<< /Type /Page /Parent 2 0 R >>"),
        ]),
        "",
        &[],
    );
    let direct = build(
        "1.7",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Count 2 /Kids [<< /Type /Page /Parent 2 0 R >> 4 0 R] \
                 /MediaBox [0 0 10 10] >>",
            ),
            (4, "<< /Type /Page /Parent 2 0 R >>"),
        ]),
        "",
        &[],
    );
    let r = rect(0.0, 0.0, 5.0, 5.0);
    // `remove_pages` removes an occurrence of an equal repeat whose node stands once
    // (`split.rs`, `an_occurrence_of_an_equal_repeat_is_removed`): tried on `direct` alone.
    for (source, is_repeated) in [(repeated, true), (direct, false)] {
        let mut tries: Vec<Box<Attempt>> = vec![
            Box::new(move |doc| doc.set_box(&[1], BoxKind::Trim, Some(r)).map(drop)),
            Box::new(|doc| doc.remove_user_units(&[1]).map(drop)),
        ];
        if !is_repeated {
            tries.push(Box::new(|doc| doc.remove_pages(&[1]).map(drop)));
        }
        for attempt in tries {
            let mut doc = open(&source);
            let error = attempt(&mut doc).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported, "{error:?}");
            assert!(changed(&doc).is_empty());
        }
    }
}

// --- set_boxes ---------------------------------------------------------------------------

#[test]
fn each_box_on_a_list_of_pages() {
    for kind in [
        BoxKind::Media,
        BoxKind::Crop,
        BoxKind::Bleed,
        BoxKind::Trim,
        BoxKind::Art,
    ] {
        let mut doc = open(&flat(3));
        let edits = [
            (1, kind, Some(rect(1.0, 2.0, 150.0, 90.0))),
            (3, kind, Some(rect(0.5, 0.25, 199.5, 99.75))),
        ];
        let edited = doc.set_boxes(&edits).unwrap();
        assert!(edited.warnings.is_empty(), "{kind:?}");
        assert_eq!(changed(&doc), set(&[10, 12]));
        let page = doc.page(1).unwrap().unwrap();
        assert_eq!(
            page.effective(kind).unwrap().value,
            rect(1.0, 2.0, 150.0, 90.0)
        );
        let page = doc.page(3).unwrap().unwrap();
        assert_eq!(
            page.effective(kind).unwrap().value,
            rect(0.5, 0.25, 199.5, 99.75)
        );
        // Integers — `Int`, the others — `Real`.
        let value = page.dict().get(kind.key_name().as_bytes()).unwrap().clone();
        assert!(matches!(&value, Object::Array(items) if matches!(items[0], Object::Real(_))));
        let value = doc
            .page(1)
            .unwrap()
            .unwrap()
            .dict()
            .get(kind.key_name().as_bytes())
            .unwrap()
            .clone();
        assert!(matches!(&value, Object::Array(items) if items[0] == Object::Int(1)));
        check_saved(&doc);
    }
}

trait KeyName {
    fn key_name(&self) -> &'static str;
}

impl KeyName for BoxKind {
    fn key_name(&self) -> &'static str {
        match self {
            BoxKind::Media => "MediaBox",
            BoxKind::Crop => "CropBox",
            BoxKind::Bleed => "BleedBox",
            BoxKind::Trim => "TrimBox",
            BoxKind::Art => "ArtBox",
        }
    }
}

#[test]
fn removing_boxes() {
    let mut doc = open(&flat_with(
        2,
        "/TrimBox [1 1 9 9] /CropBox [0 0 50 50]",
        "",
        &[],
    ));
    doc.set_boxes(&[(1, BoxKind::Trim, None), (1, BoxKind::Crop, None)])
        .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    assert!(!page.dict().contains_key(b"TrimBox"));
    assert!(!page.dict().contains_key(b"CropBox"));
    assert_eq!(page.crop_box(), page.media_box());
    check_saved(&doc);
    // An ancestor's CropBox: `None` writes the effective MediaBox.
    let mut doc = open(&deep());
    doc.set_box(&[1], BoxKind::Crop, None).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    assert_eq!(page.crop_box(), rect(0.0, 0.0, 300.0, 300.0));
    assert_eq!(changed(&doc), set(&[21]));
    // A page's own CropBox with an ancestor's CropBox — replaced in place (R17).
    //
    let mut doc = open(&deep());
    doc.set_box(&[1], BoxKind::Crop, Some(rect(1.0, 1.0, 9.0, 9.0)))
        .unwrap();
    doc.set_box(&[1], BoxKind::Bleed, Some(rect(1.0, 1.0, 9.0, 9.0)))
        .unwrap();
    doc.set_box(&[1], BoxKind::Crop, None).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let keys: Vec<&[u8]> = page.dict().iter().map(|(key, _)| key.as_bytes()).collect();
    assert_eq!(keys, [&b"Type"[..], b"Parent", b"CropBox", b"BleedBox"]);
    // MediaBox cannot be removed.
    let error = doc.set_box(&[2], BoxKind::Media, None).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
}

#[test]
fn box_arguments_warnings_and_versions() {
    let mut doc = open(&flat(3));
    let r = Some(rect(0.0, 0.0, 10.0, 10.0));
    let error = doc
        .set_boxes(&[(1, BoxKind::Trim, r), (1, BoxKind::Trim, r)])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    // An error in the middle of the list: the third page is NaN; the document as before.
    let mut doc = open(&flat(3));
    let error = doc
        .set_boxes(&[
            (1, BoxKind::Trim, r),
            (2, BoxKind::Trim, r),
            (3, BoxKind::Trim, Some(rect(0.0, f64::NAN, 1.0, 1.0))),
        ])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    assert!(changed(&doc).is_empty());
    let error = doc
        .set_box(&[1], BoxKind::Media, Some(rect(0.0, 0.0, 0.0, 5.0)))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    // Beyond the MediaBox and of zero area — a warning, the value is written as given.
    let edited = doc
        .set_boxes(&[
            (1, BoxKind::Trim, Some(rect(-5.0, 0.0, 10.0, 10.0))),
            (2, BoxKind::Art, Some(rect(5.0, 5.0, 5.0, 10.0))),
        ])
        .unwrap();
    let codes: Vec<&str> = edited.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, ["edit.box_outside_media", "edit.box_outside_media"]);
    assert_eq!(
        doc.page(1)
            .unwrap()
            .unwrap()
            .effective(BoxKind::Trim)
            .unwrap()
            .value,
        rect(0.0, 0.0, 10.0, 10.0)
    );
    // The same value — without an edit.
    let mut doc = open(&flat_with(1, "/TrimBox [0 0 10 10]", "", &[]));
    doc.set_box(&[1], BoxKind::Trim, r).unwrap();
    assert!(changed(&doc).is_empty());
    // Version 1.3 for Bleed/Trim/Art on an input of 1.2.
    let mut doc = open(&build(
        "1.2",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
            (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>"),
        ]),
        "",
        &[],
    ));
    doc.set_box(&[1], BoxKind::Bleed, r).unwrap();
    assert_eq!(doc.version(), Version { major: 1, minor: 3 });
    check_saved(&doc);
    // The same box on an input of 1.2 — neither an edit nor a new version (the same `/UserUnit` —
    // a test of the product `pdfe-assembly`).
    let mut doc = open(&build(
        "1.2",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /BleedBox [0 0 10 10] \
                 /UserUnit 2 >>",
            ),
        ]),
        "",
        &[],
    ));
    doc.set_box(&[1], BoxKind::Bleed, r).unwrap();
    assert!(changed(&doc).is_empty());
    assert_eq!(doc.version(), Version { major: 1, minor: 2 });
}

// --- Rotation -----------------------------------------------------------------------------

/// Removing `/UserUnit` (R7; `-dNoUserUnit` in gs). Setting it belongs to the product
/// (`pdfe-assembly`).
#[test]
fn user_units() {
    let mut doc = open(&flat_with(2, "/UserUnit 3", "", &[]));
    doc.remove_user_units(&[2]).unwrap();
    assert_eq!(doc.page(1).unwrap().unwrap().user_unit(), 3.0);
    let page = doc.page(2).unwrap().unwrap();
    assert_eq!(page.user_unit(), 1.0);
    assert!(!page.dict().contains_key(b"UserUnit"));
    assert_eq!(changed(&doc), set(&[11]));
    assert_eq!(doc.version(), Version { major: 1, minor: 7 });
    check_saved(&doc);
    // A page without the key — without an edit.
    let mut doc = open(&flat(1));
    doc.remove_user_units(&[1]).unwrap();
    assert!(changed(&doc).is_empty());
    // A repeat and a number out of range — `edit.argument`, the document as before.
    let mut doc = open(&flat_with(2, "/UserUnit 3", "", &[]));
    for pages in [&[1, 1][..], &[0], &[3]] {
        assert_eq!(
            kind(doc.remove_user_units(pages).unwrap_err()),
            ErrorKind::Argument,
            "{pages:?}"
        );
    }
    assert!(changed(&doc).is_empty());
}

/// Determinism (A5): each kind of edit twice on a fresh document — the same `Classic` bytes;
/// `save(open(save(x))) == save(x)`.
#[test]
fn edits_are_deterministic() {
    type Edit = fn(&mut Document);
    let edits: [Edit; 2] = [
        |doc| {
            doc.remove_pages(&[2]).unwrap();
        },
        |doc| {
            doc.set_box(&[1, 2], BoxKind::Trim, Some(rect(1.0, 1.0, 9.0, 9.0)))
                .unwrap();
        },
    ];
    let source = deep();
    for edit in edits {
        let first = {
            let mut doc = open(&source);
            edit(&mut doc);
            doc.save(&classic()).unwrap().bytes.to_vec()
        };
        let second = {
            let mut doc = open(&source);
            edit(&mut doc);
            doc.save(&classic()).unwrap().bytes.to_vec()
        };
        assert_eq!(first, second);
        let again = open(&first).save(&classic()).unwrap().bytes.to_vec();
        assert_eq!(again, first);
    }
}

/// The ancestors' `/Count` after removal: the output opens with its own parse (it checks `/Count`
/// against the number of leaves). Page 1 of `deep` is 21 under node 3; the counts of `deep` less
/// one on the path 3, 2; nodes 4 and 5 keep theirs.
#[test]
fn counts_of_ancestors_are_updated() {
    let mut doc = open(&deep());
    doc.remove_pages(&[1]).unwrap();
    let out = open(&doc.save(&classic()).unwrap().bytes);
    assert_eq!(out.page_count(), 5);
    let count = |doc: &Document, number: u32| {
        let parsed = doc.get(ObjId::new(number, 0)).unwrap().unwrap();
        match &parsed.body {
            ifpdf_model::Body::Object(Object::Dict(dict)) => dict.get(b"Count").cloned(),
            _ => None,
        }
    };
    assert_eq!(count(&out, 2), Some(Object::Int(5)));
    assert_eq!(count(&out, 3), Some(Object::Int(1)));
    assert_eq!(count(&out, 4), Some(Object::Int(3)));
    assert_eq!(count(&out, 5), Some(Object::Int(2)));
}

// --- null /Kids items ----------------------------------------------------------

/// A page under node `parent`, `width` x `height`.
fn sized(parent: u32, width: u32, height: u32) -> String {
    format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 {width} {height}] >>")
}

//
//
//
//
//
fn null_kids_shapes() -> Vec<(&'static str, Vec<u8>, BTreeSet<u32>)> {
    let tree = |list: &[(u32, &str)]| {
        let mut all = vec![(1, "<< /Type /Catalog /Pages 2 0 R >>")];
        all.extend_from_slice(list);
        build("1.7", &objects(&all), "", &[])
    };
    let (a, b) = (sized(2, 100, 100), sized(2, 100, 60));
    let (a3, b3, c3) = (sized(3, 100, 100), sized(3, 100, 60), sized(3, 60, 100));
    vec![
        (
            "kids_n_mid",
            tree(&[
                (2, "<< /Type /Pages /Kids [10 0 R null 11 0 R] /Count 2 >>"),
                (10, &a),
                (11, &b),
            ]),
            set(&[2]),
        ),
        (
            "kids_m_last",
            tree(&[
                (2, "<< /Type /Pages /Kids [10 0 R 11 0 R 5 0 R] /Count 3 >>"),
                (10, &a),
                (11, &b),
            ]),
            set(&[2]),
        ),
        (
            "kids_nest_last",
            tree(&[
                (2, "<< /Type /Pages /Kids [10 0 R 3 0 R] /Count 3 >>"),
                (
                    3,
                    "<< /Type /Pages /Parent 2 0 R /Kids [11 0 R null] /Count 2 >>",
                ),
                (10, &a),
                (11, &b3),
            ]),
            set(&[2, 3]),
        ),
        (
            "sz_kids",
            tree(&[
                (2, "<< /Type /Pages /Kids [10 0 R 99 0 R] /Count 2 >>"),
                (10, &a),
            ]),
            set(&[2]),
        ),
        (
            "mix_own",
            tree(&[
                (2, "<< /Type /Pages /Kids [3 0 R 11 0 R] /Count 3 >>"),
                (
                    3,
                    "<< /Type /Pages /Parent 2 0 R /Kids [10 0 R 12 1 R null] /Count 2 >>",
                ),
                (10, &a3),
                (11, &b),
                (12, &c3),
            ]),
            set(&[2, 3]),
        ),
    ]
}

/// The page sizes of the document.
fn sizes(doc: &Document) -> Vec<Rect> {
    (1..=doc.page_count())
        .map(|n| doc.page(n).unwrap().unwrap().media_box())
        .collect()
}

/// The D1 (b) refusal of a page tree edit on `doc`, which holds skipped `/Kids` items.
fn refuses_null_kids(doc: &Document, result: Result<(), ifpdf_model::Error>) {
    let (node, count) = doc.null_kids()[0];
    let error = result.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported, "{error:?}");
    assert_eq!(
        error.message,
        format!(
            "page tree: node {} {} holds {count} skipped /Kids items: drop them first \
             (Document::drop_null_kids)",
            node.num, node.r#gen
        )
    );
}

/// The default reading reads a tree with skipped `/Kids` items as the gs reading does; an insert
/// and a transfer into it refuse until `drop_null_kids`, which leaves the pages found and
/// `/Count` equal to them, changing only the nodes that held the items and their ancestors.
///
#[test]
fn null_kids_items_in_the_default_reading() {
    let media = rect(0.0, 0.0, 30.0, 40.0);
    let plain = open(&flat(1));
    for (name, bytes, nodes) in null_kids_shapes() {
        let mut doc = open(&bytes);
        let gs = Document::open_gs_reading(Bytes::from(bytes), &Limits::default(), Repair::off())
            .unwrap();
        let found = sizes(&doc);
        assert_eq!(found, sizes(&gs), "{name}");
        let held = doc.null_kids();
        assert!(!held.is_empty(), "{name}");
        let at = doc.page_count() + 1;
        let insert = insert_page(&mut doc, at, media).map(drop);
        refuses_null_kids(&doc, insert);
        let transfer = Transfer::new(&plain).pages(&mut doc, &[1], at).map(drop);
        refuses_null_kids(&doc, transfer);
        assert!(changed(&doc).is_empty(), "{name}");
        let dropped = doc.drop_null_kids().unwrap();
        assert_eq!(dropped.warnings.len(), held.len(), "{name}");
        assert_eq!(changed(&doc), nodes, "{name}");
        assert!(doc.null_kids().is_empty(), "{name}");
        assert_eq!(sizes(&doc), found, "{name}");
        let saved = doc.save(&classic()).unwrap();
        let reopened = open(&saved.bytes);
        assert_eq!(sizes(&reopened), found, "{name}");
        assert!(reopened.null_kids().is_empty(), "{name}");
        let notes: Vec<&str> = reopened.warnings().iter().map(|w| w.code).collect();
        assert_eq!(notes, Vec::<&str>::new(), "{name}");
        insert_page(&mut doc, at, media).unwrap();
        assert_eq!(doc.page_count(), at, "{name}");
        assert_eq!(doc.page(at).unwrap().unwrap().media_box(), media, "{name}");
    }
}

/// `drop_null_kids` mends a tree without a skipped item too: the `/Type` of the root, of a page and
/// of a node, a `/Count` that does not fit, a `/Kids` that is no array, a page and a node that are
/// streams, a direct node inside its holder. A stream becomes a new object, and the child of the
/// stream node names it; the dictionaries of another `/Type` below the root keep their numbers, 31
/// because its node 30 does. The pages stay, the written file opens with the note of the direct
/// node alone, and a mended tree is left as it is.
#[test]
fn drop_null_kids_mends_the_whole_tree() {
    let page = |width: u32| sized(2, width, 50);
    let keys = |width: u32| {
        format!("/Type /Page /Parent 2 0 R /MediaBox [0 0 {width} 50] /Resources << >>")
    };
    let bytes = build(
        "1.7",
        &[
            objects(&[
                (1, "<< /Type /Catalog /Pages 2 0 R >>"),
                (
                    2,
                    "<< /Type /Foo /Count 9 /Kids [10 0 R 20 0 R 30 0 R 40 0 R 50 0 R 60 0 R \
                     << /Type /Pages /Parent 2 0 R /Count 5 /Kids [70 0 R 71 0 R] >>] >>",
                ),
                (10, &page(10)),
                (20, &page(20).replace("/Page ", "/Foo ")),
                (30, "<< /Type /Foo /Parent 2 0 R /Count 1 /Kids [31 0 R] >>"),
                (31, &sized(30, 31, 50).replace("/Page ", "/Foo ")),
                (40, "<< /Type /Pages /Parent 2 0 R /Count 0 /Kids 5 >>"),
                (61, &sized(60, 61, 50)),
                (70, &page(70)),
                (71, &page(71)),
            ]),
            vec![
                (50, stream(&keys(50), "x")),
                (
                    60,
                    stream("/Type /Pages /Parent 2 0 R /Count 1 /Kids [61 0 R]", "x"),
                ),
            ],
        ]
        .concat(),
        "",
        &[],
    );
    let widths = |doc: &Document| -> Vec<f64> { sizes(doc).iter().map(|b| b.right).collect() };
    let mut doc = open(&bytes);
    let found = [10.0, 20.0, 31.0, 50.0, 61.0, 70.0, 71.0];
    assert_eq!(widths(&doc), found);
    assert!(doc.null_kids().is_empty());
    assert!(doc.mends_page_tree().is_some());
    let warnings = doc.drop_null_kids().unwrap().warnings;
    assert!(
        matches!(warnings.as_slice(), [note] if note.text.contains("the first in object 2 0")
            && note.text.contains("new objects: 2, the first object 72 0 in place of object 50 0")),
        "{warnings:?}"
    );
    assert_eq!(changed(&doc), set(&[2, 20, 30, 31, 40, 61, 72, 73]));
    assert_eq!(doc.mends_page_tree(), None);
    let saved = doc.save(&classic()).unwrap();
    let mut reopened = open(&saved.bytes);
    assert_eq!(widths(&reopened), found);
    let notes: Vec<&str> = reopened
        .warnings()
        .iter()
        .map(|w| w.text.as_str())
        .collect();
    assert!(
        matches!(notes.as_slice(), [note] if note.contains("direct")),
        "{notes:?}"
    );
    assert!(reopened.drop_null_kids().unwrap().warnings.is_empty());
    assert!(changed(&reopened).is_empty());
}

/// An object that `/Kids` lists as a page or node and that the document can use as something else
/// stays as it is: a form page 3 draws, whatever its `/Type`, the catalog, a form field with its
/// widget. A new object stands in the tree, names its node in `/Parent` and is named by its
/// children; only a child that stands below two nodes keeps the note of the other one.
#[test]
fn drop_null_kids_keeps_an_object_used_elsewhere() {
    const CATALOG: &str = "/Type /Catalog /Pages 2 0 R";
    const FORM: &str = "/Type /XObject";
    let root = |count: u32, kids: &str| {
        format!("<< /Type /Pages /Count {count} /MediaBox [0 0 20 50] /Kids [{kids}] >>")
    };
    let of_form = sized(7, 40, 50);
    let of_catalog = sized(1, 40, 50);
    type Shape<'a> = (
        &'a str,
        String,
        &'a str,
        String,
        &'a [(u32, &'a str)],
        &'a [u32],
        &'a [f64],
        usize,
    );
    let shapes: [Shape<'_>; 9] = [
        (
            "leaves, after a skipped item that moves their places",
            CATALOG.into(),
            FORM,
            root(4, "3 0 R null 7 0 R 1 0 R 7 0 R"),
            &[],
            &[2, 8, 9],
            &[30.0, 70.0, 20.0, 70.0],
            0,
        ),
        (
            "a form as a node",
            CATALOG.into(),
            "/Type /XObject /Kids []",
            root(1, "3 0 R 7 0 R"),
            &[],
            &[2, 8],
            &[30.0],
            0,
        ),
        (
            "a form typed as a page",
            CATALOG.into(),
            "/Type /Page",
            root(2, "3 0 R 7 0 R"),
            &[],
            &[2, 8],
            &[30.0, 70.0],
            0,
        ),
        (
            "a form typed as a node, a direct page in its /Kids",
            CATALOG.into(),
            "/Type /Pages /Count 2 /Kids [4 0 R \
             << /Type /Foo /Parent 7 0 R /MediaBox [0 0 50 50] >>]",
            root(3, "3 0 R 7 0 R"),
            &[(4, &of_form)],
            &[2, 4, 8],
            &[30.0, 40.0, 50.0],
            0,
        ),
        (
            "the catalog as a node",
            format!("{CATALOG} /Kids [4 0 R]"),
            FORM,
            root(2, "3 0 R 1 0 R"),
            &[(4, &of_catalog)],
            &[2, 4, 8],
            &[30.0, 40.0],
            0,
        ),
        (
            "the catalog with a node as its /Parent",
            format!("{CATALOG} /Parent 2 0 R"),
            FORM,
            root(2, "3 0 R 1 0 R"),
            &[],
            &[2, 8],
            &[30.0, 20.0],
            0,
        ),
        (
            "the catalog that holds the root",
            format!("/Type /Catalog /Pages {}", root(2, "3 0 R 1 0 R")),
            FORM,
            "null".into(),
            &[],
            &[1, 8],
            &[30.0, 20.0],
            0,
        ),
        (
            "a form field, whose widget names it in /Parent",
            CATALOG.into(),
            FORM,
            root(2, "3 0 R 5 0 R"),
            &[
                (5, "<< /Type /Annot /FT /Tx /T (a) /Kids [6 0 R] >>"),
                (
                    6,
                    "<< /Type /Annot /Subtype /Widget /Rect [0 0 1 1] /Parent 5 0 R >>",
                ),
            ],
            &[2, 8, 9],
            &[30.0, 20.0],
            0,
        ),
        (
            "a direct page below two nodes with one array",
            CATALOG.into(),
            FORM,
            root(3, "3 0 R 4 0 R 5 0 R"),
            &[
                (4, "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids 6 0 R >>"),
                (5, "<< /Type /Foo /Count 1 /Kids 6 0 R >>"),
                (6, "[<< /Type /Foo /Parent 5 0 R /MediaBox [0 0 40 50] >>]"),
            ],
            &[2, 6, 8],
            &[30.0, 40.0, 40.0],
            1,
        ),
    ];
    for (name, catalog, form, root, more, edited, found, strangers) in shapes {
        let catalog = format!("<< {catalog} >>");
        let mut dicts: Vec<(u32, &str)> = vec![
            (1, &catalog),
            (2, &root),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 30 50] \
                 /Resources << /XObject << /X 7 0 R >> >> >>",
            ),
        ];
        dicts.extend(more);
        let keys = format!("{form} /Subtype /Form /BBox [0 0 70 50] /MediaBox [0 0 70 50]");
        let form = stream(&keys, "0 0 70 50 re f");
        let bytes = build("1.7", &[objects(&dicts), vec![(7, form)]].concat(), "", &[]);
        let widths = |doc: &Document| -> Vec<f64> { sizes(doc).iter().map(|b| b.right).collect() };
        let mut doc = open(&bytes);
        assert_eq!(widths(&doc), found, "{name}");
        let warnings = doc.drop_null_kids().unwrap().warnings;
        assert_eq!(changed(&doc), set(edited), "{name}");
        // The mend names an object it wrote, not one it left alone.
        for note in &warnings {
            let at = note.object.map(|id| id.num);
            assert!(
                at.is_some_and(|num| edited.contains(&num)),
                "{name}: {note:?}"
            );
        }
        let reopened = open(&doc.save(&classic()).unwrap().bytes);
        assert_eq!(widths(&reopened), found, "{name}");
        assert_eq!(reopened.mends_page_tree(), None, "{name}");
        let notes: Vec<&str> = reopened
            .warnings()
            .iter()
            .map(|w| w.text.as_str())
            .filter(|text| text.contains("/Parent"))
            .collect();
        assert_eq!(notes.len(), strangers, "{name}: {notes:?}");
    }
}

/// An edit on a tree that holds a skipped `/Kids` item read at open and creates no new one is
/// governed by D1 (b) only: an edit that rewrites no `/Kids` and no `/Count` passes its view
/// rebuild and the items stay (the page tree edit refusal is T1's).
#[test]
fn an_edit_keeps_the_skipped_items_read_at_open() {
    for (name, bytes, _) in null_kids_shapes() {
        let mut doc = open(&bytes);
        let held = doc.null_kids();
        let trim = rect(0.0, 0.0, 1.0, 1.0);
        doc.set_box(&[1], BoxKind::Trim, Some(trim)).unwrap();
        let page = doc.page(1).unwrap().unwrap();
        assert_eq!(page.effective(BoxKind::Trim).unwrap().value, trim, "{name}");
        assert_eq!(doc.null_kids(), held, "{name}");
    }
}

// --- the page tree view and `insert_with` -------------------------------------------

/// One new page with the MediaBox `media` inserted at `at` by `insert_with`, its `/Parent` the
/// place's node.
fn insert_page(
    doc: &mut Document,
    at: usize,
    media: Rect,
) -> Result<Vec<ObjId>, ifpdf_model::Error> {
    doc.insert_with(at, |batch, place| {
        let mut page = Dict::default();
        page.insert(Name::new("Type"), Object::Name(Name::new("Page")));
        page.insert(Name::new("Parent"), Object::Ref(place.node()));
        page.insert(Name::new("MediaBox"), rect_object(&media)?);
        Ok(vec![batch.add(Put::Object(Object::Dict(page)))?])
    })
}

/// The leaves under `entry` in depth-first order, by `kids` and `is_node`.
fn leaves_of(tree: &PageTree<'_>, entry: TreeEntry, out: &mut Vec<TreeEntry>) {
    if tree.is_node(entry) {
        for kid in tree.kids(entry) {
            leaves_of(tree, kid, out);
        }
    } else {
        out.push(entry);
    }
}

/// A rectangle from a box array of numbers.
fn rect_of(object: &Object) -> Rect {
    let Object::Array(items) = object else {
        panic!("{object:?}")
    };
    let n: Vec<f64> = items
        .iter()
        .map(|item| match item {
            Object::Int(value) => *value as f64,
            Object::Real(value) => value.value(),
            other => panic!("{other:?}"),
        })
        .collect();
    rect(n[0], n[1], n[2], n[3])
}

/// The view against the open view. The root gives `/Rotate 90` and `/Resources`, the middle node 3
/// the MediaBox; leaf 10 has its own CropBox, leaf 11 `/Rotate null` (passed), leaf 12 stands
/// twice. For every leaf and attribute `holds` is the leaf's own non-null value; for the pages that
/// stand once the leaf is `page`'s entry and the effective value by `value` and `source` is what
/// `Page` reports. Catches a wrong attribute index, a `source` that starts at the wrong entry, and
/// `kids` handing out wrong handles.
#[test]
fn page_tree_view_agrees_with_pages() {
    let source = build(
        "1.7",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Kids [3 0 R 12 0 R 12 0 R] /Count 4 /Rotate 90 \
                 /Resources << /Font << >> >> >>",
            ),
            (
                3,
                "<< /Type /Pages /Parent 2 0 R /Kids [10 0 R 11 0 R] /Count 2 \
                 /MediaBox [0 0 200 100] >>",
            ),
            (
                10,
                "<< /Type /Page /Parent 3 0 R /CropBox [10 10 190 90] >>",
            ),
            (11, "<< /Type /Page /Parent 3 0 R /Rotate null >>"),
            (12, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>"),
        ]),
        "",
        &[],
    );
    let doc = open(&source);
    let tree = doc.page_tree();
    let mut leaves = Vec::new();
    leaves_of(&tree, tree.root(), &mut leaves);
    let ids = [10u32, 11, 12, 12];
    assert_eq!(leaves.len(), ids.len());
    let keys = [
        Inheritable::Resources,
        Inheritable::MediaBox,
        Inheritable::CropBox,
        Inheritable::Rotate,
    ];
    for (index, (&leaf, &id)) in leaves.iter().zip(&ids).enumerate() {
        let number = index + 1;
        let own = match &doc.get(ObjId::new(id, 0)).unwrap().unwrap().body {
            ifpdf_model::Body::Object(Object::Dict(dict)) => dict.clone(),
            other => panic!("{other:?}"),
        };
        for key in keys {
            let held = own
                .get(key.name().as_bytes())
                .is_some_and(|value| *value != Object::Null);
            assert_eq!(tree.holds(leaf, key), held, "page {number} {}", key.name());
        }
        if id == 12 {
            let error = tree.page(number).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported, "page {number}");
            continue;
        }
        assert_eq!(tree.page(number).unwrap(), (leaf, ObjId::new(id, 0)));
        let page = doc.page(number).unwrap().unwrap();
        let effective = |key: Inheritable| -> Option<Object> {
            let entry = if tree.holds(leaf, key) {
                Some(leaf)
            } else {
                tree.source(tree.parent_of(leaf).unwrap(), key)
            };
            entry.map(|entry| tree.value(entry, key).unwrap().unwrap())
        };
        let rotate = match effective(Inheritable::Rotate) {
            Some(Object::Int(value)) => value,
            None => 0,
            other => panic!("{other:?}"),
        };
        assert_eq!(rotate, i64::from(page.rotate()), "page {number}");
        let media = effective(Inheritable::MediaBox).unwrap();
        assert_eq!(rect_of(&media), page.media_box(), "page {number}");
        if let Some(crop) = effective(Inheritable::CropBox) {
            assert_eq!(rect_of(&crop), page.crop_box(), "page {number}");
        }
        assert_eq!(
            effective(Inheritable::Resources).is_some(),
            page.resources().holder().is_some(),
            "page {number}"
        );
    }
}

/// `insert_with` on a two-level tree of three pages. `at` 0 and 5 are `edit.argument` and change
/// nothing; a page at 2 and then at 5 lands at the asked number, `page_count` grows by one each
/// time and `/Count` of every node equals its leaves in the open view; a closure that returns no
/// page changes nothing, in the saved bytes and in `Store::changed`. Catches an off-by-one in the
/// bound and a node write for an empty list.
#[test]
fn insert_with_places_pages_and_counts() {
    let source = build(
        "1.7",
        &objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 3 /MediaBox [0 0 100 100] >>",
            ),
            (
                3,
                "<< /Type /Pages /Parent 2 0 R /Kids [10 0 R 11 0 R] /Count 2 >>",
            ),
            (
                4,
                "<< /Type /Pages /Parent 2 0 R /Kids [12 0 R] /Count 1 >>",
            ),
            (10, "<< /Type /Page /Parent 3 0 R >>"),
            (11, "<< /Type /Page /Parent 3 0 R >>"),
            (12, "<< /Type /Page /Parent 4 0 R >>"),
        ]),
        "",
        &[],
    );
    let saved = |doc: &Document| doc.save(&classic()).unwrap().bytes.to_vec();
    let mut doc = open(&source);
    let before = saved(&doc);
    for at in [0, 5] {
        let error = insert_page(&mut doc, at, rect(0.0, 0.0, 10.0, 10.0)).unwrap_err();
        assert_eq!(error.code(), "edit.argument", "{at}");
        assert_eq!(saved(&doc), before, "{at}");
        assert!(changed(&doc).is_empty(), "{at}");
    }
    assert_eq!(
        doc.insert_with(2, |_, _| Ok(Vec::new())).unwrap(),
        Vec::new()
    );
    assert_eq!(saved(&doc), before);
    assert!(changed(&doc).is_empty());
    for (at, count) in [(2, 4), (5, 5)] {
        let ids = insert_page(&mut doc, at, rect(0.0, 0.0, 10.0, 10.0)).unwrap();
        assert_eq!(doc.page_count(), count, "{at}");
        assert_eq!(doc.page(at).unwrap().unwrap().id(), Some(ids[0]), "{at}");
        let out = open(&saved(&doc));
        let tree = out.page_tree();
        let mut nodes = vec![tree.root()];
        while let Some(node) = nodes.pop() {
            let mut leaves = Vec::new();
            leaves_of(&tree, node, &mut leaves);
            let id = tree.node_id(node).unwrap();
            let counted = match &out.get(id).unwrap().unwrap().body {
                ifpdf_model::Body::Object(Object::Dict(dict)) => dict.get(b"Count").cloned(),
                other => panic!("{other:?}"),
            };
            assert_eq!(counted, Some(Object::Int(leaves.len() as i64)), "{at}");
            nodes.extend(tree.kids(node).filter(|kid| tree.is_node(*kid)));
        }
    }
}

// --- the public page tree helpers ---------------------------------------------------

/// A refusal as a whole value.
fn refusal(kind: ErrorKind, message: &str, object: Option<ObjId>) -> Error {
    Error {
        kind,
        message: message.to_string(),
        object,
        offset: None,
    }
}

/// Each public page tree helper gives its whole refusal (kind, text, object, offset), and the
/// two rectangle predicates judge the rectangle as stored.
#[test]
fn page_tree_helpers_pin_their_refusals() {
    let id = |number: u32| ObjId::new(number, 0);
    // Loose objects: 30 an array, 33 -> 31 -> 32 -> 31 a loop.
    let doc = open(&flat_with(
        2,
        "",
        "",
        &[
            (30, "[10 0 R]"),
            (31, "32 0 R"),
            (32, "31 0 R"),
            (33, "31 0 R"),
        ],
    ));
    let root = dict_of(&doc, id(2)).unwrap();
    assert_eq!(root.get(b"Count"), Some(&Object::Int(2)));
    assert_eq!(
        dict_of(&doc, id(30)),
        Err(refusal(
            ErrorKind::Malformed,
            "object 30 0 is not a dictionary",
            Some(id(30))
        ))
    );

    // `kids_of` over a synthetic node; its `id` only names the error.
    let node = id(40);
    let with_kids = |kids: Option<Object>| {
        Dict::from_pairs(
            kids.map(|kids| (Name::new("Kids"), kids))
                .into_iter()
                .collect(),
        )
        .unwrap()
    };
    let items = vec![Object::Ref(id(10))];
    let direct = with_kids(Some(Object::Array(items.clone())));
    assert_eq!(kids_of(&doc, node, &direct), Ok(items.clone()));
    let by_ref = with_kids(Some(Object::Ref(id(30))));
    assert_eq!(kids_of(&doc, node, &by_ref), Ok(items));
    // The chain from 33 meets 31 a second time (`Document::follow`); the error names the
    // reference 33, the text the loop point 31.
    let looping = with_kids(Some(Object::Ref(id(33))));
    assert_eq!(
        kids_of(&doc, node, &looping),
        Err(refusal(
            ErrorKind::Malformed,
            "/Kids refers to a reference chain that loops at object 31 0",
            Some(id(33))
        ))
    );
    let number = with_kids(Some(Object::Int(5)));
    assert_eq!(
        kids_of(&doc, node, &number),
        Err(refusal(
            ErrorKind::Malformed,
            "/Kids of the node is not an array",
            Some(node)
        ))
    );
    assert_eq!(kids_of(&doc, node, &with_kids(None)), Ok(Vec::new()));

    // Page numbers against the document's 2 pages.
    let count = doc.page_count();
    let outside = |number: usize| {
        refusal(
            ErrorKind::Argument,
            &format!("page number {number} is outside 1..={count}"),
            None,
        )
    };
    for number in [0, count + 1] {
        assert_eq!(check_range(number, count), Err(outside(number)));
        assert_eq!(page_of(&doc, number).err(), Some(outside(number)));
    }
    assert_eq!(check_range(1, count), Ok(()));
    assert_eq!(page_of(&doc, 1).map(|page| page.number()).ok(), Some(1));
    assert_eq!(
        distinct(&[1, 1], count),
        Err(refusal(
            ErrorKind::Argument,
            "page 1 is in the list twice",
            None
        ))
    );
    // The range is checked before the repeat.
    assert_eq!(distinct(&[count + 1, 1], count), Err(outside(count + 1)));

    // One direct `null` in the /Kids of root 2.
    let (_, bytes, _) = null_kids_shapes()
        .into_iter()
        .find(|(name, _, _)| *name == "kids_n_mid")
        .unwrap();
    assert_eq!(
        null_kids_refusal(&open(&bytes)),
        Err(Error {
            kind: ErrorKind::Unsupported,
            message: "page tree: node 2 0 holds 1 skipped /Kids items: drop them first \
                      (Document::drop_null_kids)"
                .to_string(),
            object: Some(id(2)),
            offset: None,
        })
    );
    assert_eq!(null_kids_refusal(&doc), Ok(()));

    let labelled = open(&flat_with(
        1,
        "",
        "/PageLabels << /Nums [0 << /S /D >>] >>",
        &[],
    ));
    assert_eq!(
        page_labels_warning(&labelled),
        Some(Warning {
            code: "edit.page_labels",
            text: "/PageLabels sets labels by page numbers — after removal or reordering the \
                   labels shifted"
                .to_string(),
            object: None,
            offset: None,
        })
    );
    assert_eq!(page_labels_warning(&doc), None);

    assert!(rect(0.0, 0.0, 10.0, 10.0).is_finite());
    assert!(!rect(0.0, 0.0, f64::NAN, 10.0).is_finite());
    assert!(!rect(0.0, f64::INFINITY, 10.0, 10.0).is_finite());
    assert!(rect(5.0, 0.0, 5.0, 10.0).is_zero_area());
    assert!(rect(0.0, 5.0, 10.0, 5.0).is_zero_area());
    // Inverted, with unequal sides: not of zero area.
    assert!(!rect(10.0, 20.0, 0.0, 0.0).is_zero_area());
}

/// Nodes over one shared `/Kids` array of a skipped item and a direct page of 100 KB. The page
/// is written once, also where an item of the array gets a new object; the output is bounded by
/// the input.
#[test]
fn a_shared_kids_array_is_written_once() {
    const NODES: usize = 20;
    let long = "0 ".repeat(50_000);
    for (moved, more) in [(false, ""), (true, "7 0 R")] {
        let kids: String = (0..NODES).map(|n| format!("{} 0 R ", 10 + n)).collect();
        let leaves = 1 + usize::from(moved);
        let root = format!(
            "<< /Type /Pages /Kids [{kids}] /Count {} /MediaBox [0 0 9 9] /Resources << >> >>",
            NODES * leaves
        );
        let array = format!("[null << /Type /Page /Parent 10 0 R /Long [{long}] >> {more}]");
        let node = format!("<< /Type /Pages /Parent 2 0 R /Kids 6 0 R /Count {leaves} >>");
        let mut list = objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, &root),
            (6, &array),
            // Another object by its type, so the page gets a new one.
            (7, "<< /Type /Other /MediaBox [0 0 9 9] >>"),
        ]);
        list.extend((0..NODES as u32).map(|n| (10 + n, node.clone())));
        let input = build("1.7", &list, "", &[]);
        let mut doc = open(&input);
        assert_eq!(doc.page_count(), NODES * leaves);
        doc.drop_null_kids().unwrap();
        assert!(doc.null_kids().is_empty());
        let saved = doc.save(&classic()).unwrap().bytes;
        assert!(saved.len() < 2 * input.len(), "{moved}: {}", saved.len());
        let reopened = open(&saved);
        assert_eq!(reopened.page_count(), NODES * leaves);
        let long = |doc: &Document| {
            let page = doc.page_value(1).unwrap().unwrap();
            page.dict().unwrap().get(b"Long").cloned()
        };
        assert!(long(&reopened).is_some());
        assert_eq!(long(&reopened), long(&doc));
    }
}

/// A page that gets a new object takes what leads to it along: a link, a name, a bookmark, `/P`
/// of an annotation and of an article bead, `/Pg`. The object drawn as a form by another page
/// is still drawn.
#[test]
fn what_leads_to_a_moved_page_follows_it() {
    let list = objects(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /Outlines 10 0 R /StructTreeRoot 12 0 R \
             /Dests << /d << /D [4 0 R /XYZ 0 0 0] >> >> >>",
        ),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 9 9] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Resources << /XObject << /X 4 0 R >> >> \
             /Annots [<< /Subtype /Link /Rect [0 0 9 9] /Dest [4 0 R /Fit] >>] >>",
        ),
        (
            4,
            "<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /Annots [13 0 R] /B [14 0 R] \
             /Resources << >> /Length 0 >>\nstream\n\nendstream",
        ),
        (
            10,
            "<< /Type /Outlines /First 11 0 R /Last 11 0 R /Count 1 >>",
        ),
        (11, "<< /Title (b) /Parent 10 0 R /Dest [4 0 R /FitH 3] >>"),
        (
            12,
            "<< /Type /StructTreeRoot /K << /S /P /P 12 0 R /Pg 4 0 R >> >>",
        ),
        (13, "<< /Subtype /Text /Rect [0 0 1 1] /P 4 0 R >>"),
        (
            14,
            "<< /T 15 0 R /N 14 0 R /V 14 0 R /P 4 0 R /R [0 0 9 9] >>",
        ),
        (15, "<< /F 14 0 R /Other [4 0 R 7] >>"),
    ]);
    let mut doc = open(&build("1.7", &list, "", &[]));
    doc.drop_null_kids().unwrap();
    let reopened = open(&doc.save(&classic()).unwrap().bytes);
    let page = reopened.page(2).unwrap().unwrap().id().unwrap();
    assert_ne!(page.num, 4);
    // The references to `id` in the object `number`, wherever they stand.
    let count = |number: u32, id: ObjId| {
        let parsed = reopened.get(ObjId::new(number, 0)).unwrap().unwrap();
        let mut stack: Vec<Object> = match &parsed.body {
            ifpdf_model::Body::Object(object) => vec![object.clone()],
            ifpdf_model::Body::Stream(stream) => vec![Object::Dict(stream.dict.clone())],
        };
        let mut found = 0;
        while let Some(object) = stack.pop() {
            match object {
                Object::Ref(to) => found += usize::from(to == id),
                Object::Array(items) => stack.extend(items),
                Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value.clone())),
                _ => {}
            }
        }
        found
    };
    let old = ObjId::new(4, 0);
    // By object: references to the new page and to the old object.
    for (number, new, kept) in [
        (1, 1, 0),
        (3, 1, 1),
        (11, 1, 0),
        (12, 1, 0),
        (13, 1, 0),
        (14, 1, 0),
        (15, 0, 1),
    ] {
        let found = (count(number, page), count(number, old));
        assert_eq!(found, (new, kept), "object {number}");
    }
}
