//! Memory of the flattening over many pages that share a list: it grows with the file, not with
//! pages times the list, and the elements of `/Annots` are counted against `Limits::walk`. A binary
//! of its own: the counting allocator is global.
mod common;
mod counting;

use common::{obj, open, params};
use counting::{asked, grows_as_a_sum};
use ifpdf_cos::testing::{document, stream_object};
use ifpdf_flatten::{Flatten, Limits, detect, detect_pages, prepare, transparent};
use ifpdf_model::{Bytes, Document, Repair};

/// `pages` pages with the keys `page`, sharing object 4 as their content; the objects of `rest`
/// have the numbers from 5, the pages stand after them.
fn pages(count: usize, page: &str, content: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let first = 5 + rest.len();
    let kids: String = (0..count).map(|i| format!("{} 0 R ", first + i)).collect();
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        format!("<< /Type /Pages /Count {count} /Kids [{kids}] >>").into_bytes(),
        obj("null"),
        stream_object(content.as_bytes(), ""),
    ];
    objects.extend(rest);
    let page =
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R {page} >>");
    objects.extend(std::iter::repeat_n(page.into_bytes(), count));
    objects
}

fn walk(walk: usize) -> Limits {
    Limits {
        walk,
        ..Limits::for_ppi(72)
    }
}

const LINK: &str = "<< /Type /Annot /Subtype /Link /Rect [0 0 5 5] >>";

/// 100 pages that share one `/Annots` of 100 items take 100 × 100 × 4 of `Limits::walk`, whether the
/// items are annotations or nulls. Catches: records kept without a charge; the annotations charged
/// in place of the items.
#[test]
fn annotations_of_all_pages_are_charged() {
    let list = |item: &str| {
        let items = format!("[6 0 R {}]", format!("{item} ").repeat(99));
        pages(
            100,
            "/Annots 5 0 R",
            "",
            vec![items.into_bytes(), obj(LINK)],
        )
    };
    let nulls = Document::open_gs_reading(
        Bytes::from(document(&list("null"))),
        &ifpdf_model::Limits::default(),
        Repair::off(),
    )
    .expect("opens");
    for (doc, read) in [(open(&list("6 0 R")), 100), (nulls, 1)] {
        let detections = detect_pages(&doc, &walk(40_000)).expect("at the limit");
        assert_eq!(detections.len(), 100);
        assert!(detections.iter().all(|page| page.annotations.len() == read));
        prepare(&doc, &params(), &walk(40_000)).expect("at the limit");
        let errors = [
            detect_pages(&doc, &walk(39_999)).map(drop),
            prepare(&doc, &params(), &walk(39_999)).map(drop),
        ];
        for error in errors {
            let error = error.expect_err("over the limit");
            assert_eq!(error.code, "flatten.limit", "{error}");
            assert!(error.text.contains("annotations"), "{error}");
            assert_eq!(error.pages.first().map(|(page, _)| *page), Some(99));
        }
        detect(&doc, 99, &walk(400)).expect("a page alone");
        assert_eq!(
            detect(&doc, 99, &walk(399)).unwrap_err().code,
            "flatten.limit"
        );
    }
}

/// Over the limit of the annotations [`transparent`] answers `true` before a list is read. Catches:
/// every thread reads the shared list first.
#[test]
fn transparent_reads_no_list_over_the_limit() {
    let run = |items: usize| {
        let list = format!("[{}]", "6 0 R ".repeat(items));
        let doc = open(&pages(
            100,
            "/Annots 5 0 R",
            "",
            vec![list.into_bytes(), obj(LINK)],
        ));
        let limits = walk(400 * items - 1);
        // The first call reads the objects into the memory of the document.
        assert!(transparent(&doc, &limits, 1));
        asked(|| assert!(transparent(&doc, &limits, 1))).1
    };
    let (small, large) = (run(100), run(1_000));
    assert!(
        large < small + small / 2 + 1_000,
        "{small} bytes, then {large}"
    );
}

/// `entries` states that hold nothing transparent.
fn states(entries: usize) -> Vec<u8> {
    let states: String = (0..entries)
        .map(|i| format!("/G{i} << /LW 1 >> "))
        .collect();
    format!("<< /ExtGState << {states} >> >>").into_bytes()
}

/// A hidden annotation (object 6) whose appearance (object 7) takes the resources of object 5.
fn unused_appearance(resources: Vec<u8>) -> Vec<Vec<u8>> {
    vec![
        resources,
        obj("<< /Type /Annot /Subtype /Stamp /Rect [0 0 5 5] /F 2 /AP << /N 7 0 R >> >>"),
        stream_object(
            b"",
            "/Type /XObject /Subtype /Form /BBox [0 0 5 5] /Resources 5 0 R",
        ),
    ]
}

/// Catches: the unused appearances judged on each page, which walks the shared resources again.
#[test]
fn transparent_grows_with_the_file() {
    grows_as_a_sum("transparent", (50, 1_000), |count, entries| {
        let rest = unused_appearance(states(entries));
        let page = "/Annots [6 0 R] /Resources 5 0 R";
        let doc = open(&pages(count, page, "/G0 gs 0 0 5 5 re f", rest));
        asked(|| assert!(!transparent(&doc, &Limits::for_ppi(72), 1))).1
    });
}

/// A transparent page is one whatever its unused appearances are and whatever the threads read
/// before it. Catches: an answer that hangs on the order of the pages.
#[test]
fn transparent_does_not_depend_on_threads() {
    let mut rest = unused_appearance(states(100));
    rest.push(obj("<< /ExtGState << /T << /ca .5 >> >> >>"));
    let mut objects = pages(8, "/Annots [6 0 R]", "0 0 5 5 re f", rest);
    // Object 9 is the first page, 14 the sixth.
    objects[3] = stream_object(b"/T gs 0 0 5 5 re f", "");
    for page in 9..=16 {
        let resources = if page == 14 {
            "8 0 R"
        } else {
            "<< /ExtGState << /T << /LW 1 >> >> >>"
        };
        objects[page - 1] = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R /Annots [6 0 R] /Resources {resources} >>"
        )
        .into_bytes();
    }
    let doc = open(&objects);
    for threads in [1, 2, 8] {
        assert!(transparent(&doc, &walk(50), threads), "{threads} threads");
    }
}

/// The new resources of a flattened page take the names its appearances need, not a copy of the
/// category. Catches: the category of a shared dictionary copied for each page, by reference and
/// direct in the shared `/Resources`.
#[test]
fn rasters_copy_the_kept_resources_alone() {
    for direct in [false, true] {
        grows_as_a_sum("put_raster", (10, 2_000), |count, entries| {
            let names: String = (0..entries).map(|i| format!("/F{i} 8 0 R ")).collect();
            let category = format!("<< {names} >>");
            let (shared, object) = if direct {
                (format!("<< /XObject {category} >>"), "null".to_owned())
            } else {
                ("<< /XObject 9 0 R >>".to_owned(), category)
            };
            let rest = vec![
                shared.into_bytes(),
                obj("<< /Type /Annot /Subtype /Stamp /Rect [0 0 5 5] /F 4 /AP << /N 7 0 R >> >>"),
                stream_object(b"/F1 Do", "/Type /XObject /Subtype /Form /BBox [0 0 5 5]"),
                stream_object(
                    b"0 0 5 5 re f",
                    "/Type /XObject /Subtype /Form /BBox [0 0 5 5] /Resources << >>",
                ),
                object.into_bytes(),
            ];
            let page = "/Annots [6 0 R] /Resources 5 0 R";
            let mut doc = open(&pages(count, page, "0 0 5 5 re f", rest));
            let flatten = Flatten {
                force: (0..count as u32).collect(),
                ..params()
            };
            let prepared = prepare(&doc, &flatten, &Limits::for_ppi(72)).expect("prepared");
            assert_eq!(prepared.pages().len(), count);
            let numbers: Vec<usize> = (1..=count).collect();
            doc.edit_pages(|edit| {
                edit.touch_contents(&numbers, &[], &ifpdf_model::EditOptions::default())?;
                let (report, bytes) = asked(|| prepared.commit(edit));
                assert_eq!(report?.images.len(), count);
                Ok(bytes)
            })
            .expect("committed")
        });
    }
}
