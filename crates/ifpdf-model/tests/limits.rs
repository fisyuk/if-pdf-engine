//! A6: time on heavy trees. The tests are `#[ignore]`, run: `cargo test --release -p ifpdf-model
//! --features probes --test limits -- --ignored <name>`.
use std::time::{Duration, Instant};

use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{Bytes, Document, ErrorKind, Limits};

/// A file from bodies (number, body); the catalog is object 1.
fn file(bodies: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = bodies;
    sorted.sort_by_key(|(number, _)| *number);
    for (number, body) in &sorted {
        rows.push((*number, Row::At(builder.obj(*number, 0, body), 0)));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    builder.startxref(xref);
    builder.0
}

fn junk(items: usize) -> String {
    format!("[{}]", "0 ".repeat(items))
}

const CONTENT: &[u8] = b"<< /Length 18 >>\nstream\n0 g 0 0 20 20 re f\nendstream";

/// `open` and `page(n)` of all pages; the time and the number of pages.
fn open_all(pdf: Vec<u8>) -> (Duration, usize, Document) {
    let started = Instant::now();
    let document = Document::open(Bytes::from(pdf), &Limits::default()).unwrap();
    for number in 1..=document.page_count() {
        document.page(number).unwrap().unwrap();
    }
    (started.elapsed(), document.page_count(), document)
}

/// A `/Pages` root with `/Resources` of 900,000 items and 50,000 pages with a shared `/Contents`:
/// `open` and `page(n)` of all pages — under 5 s.
#[test]
#[ignore]
fn heavy_root_resources_and_fifty_thousand_pages() {
    const PAGES: u32 = 50_000;
    let kids = (10..10 + PAGES)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            format!(
                "<< /Type /Pages /Count {PAGES} /Kids [{kids}] /MediaBox [0 0 200 100] /Resources << /Junk {} >> >>",
                junk(900_000)
            )
            .into_bytes(),
        ),
        (3, CONTENT.to_vec()),
    ];
    for number in 10..10 + PAGES {
        bodies.push((
            number,
            b"<< /Type /Page /Parent 2 0 R /Contents 3 0 R >>".to_vec(),
        ));
    }
    let (elapsed, pages, _) = open_all(file(bodies));
    eprintln!("900 000 elements in /Resources, {pages} pages: {elapsed:?}");
    assert_eq!(pages, PAGES as usize);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// Four heavy source nodes: a root with `/Resources` of 990,000 items, under it nodes with
/// MediaBox, CropBox and `/Rotate`, each with `/Junk` of 990,000; 10,000 pages in intermediate
/// nodes of 100. `page(n)` does not read the nodes anew: `open` and `page(n)` of all pages —
/// under 5 s.
#[test]
#[ignore]
fn four_heavy_source_nodes() {
    let mut bodies = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            format!(
                "<< /Type /Pages /Count 10000 /Kids [4 0 R] /Resources << /Junk {} >> >>",
                junk(990_000)
            )
            .into_bytes(),
        ),
        (3, CONTENT.to_vec()),
        (
            4,
            format!(
                "<< /Type /Pages /Parent 2 0 R /Count 10000 /Kids [5 0 R] /MediaBox [0 0 200 100] /Junk {} >>",
                junk(990_000)
            )
            .into_bytes(),
        ),
        (
            5,
            format!(
                "<< /Type /Pages /Parent 4 0 R /Count 10000 /Kids [6 0 R] /CropBox [10 10 190 90] /Junk {} >>",
                junk(990_000)
            )
            .into_bytes(),
        ),
    ];
    let middle = (100..200u32)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    bodies.push((
        6,
        format!(
            "<< /Type /Pages /Parent 5 0 R /Count 10000 /Kids [{middle}] /Rotate 90 /Junk {} >>",
            junk(990_000)
        )
        .into_bytes(),
    ));
    for (index, node) in (100..200u32).enumerate() {
        let first = 1000 + index as u32 * 100;
        let kids = (first..first + 100)
            .map(|number| format!("{number} 0 R"))
            .collect::<Vec<_>>()
            .join(" ");
        bodies.push((
            node,
            format!("<< /Type /Pages /Parent 6 0 R /Count 100 /Kids [{kids}] >>").into_bytes(),
        ));
        for number in first..first + 100 {
            bodies.push((
                number,
                format!("<< /Type /Page /Parent {node} 0 R /Contents 3 0 R >>").into_bytes(),
            ));
        }
    }
    let (elapsed, pages, document) = open_all(file(bodies));
    eprintln!("four heavy nodes, {pages} pages: {elapsed:?}");
    assert_eq!(pages, 10_000);
    let page = document.page(10_000).unwrap().unwrap();
    assert_eq!(page.rotate(), 90);
    assert_eq!(page.crop_box().left, 10.0);
    assert_eq!(page.resources().holder().map(|id| id.num), Some(2));
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

/// The same four heavy nodes at `cache_items: 0`: the holder of the root's inherited direct
/// `/Resources` is pinned at open, the boxes and `/Rotate` of the nodes are raw values of the
/// entries. For `page(n)` of all pages there are exactly 10,000 `File::get` parses — the page
/// objects, without nodes.
#[test]
#[ignore]
fn four_heavy_source_nodes_uncached() {
    let node = |number: u32, parent: u32, kids: &str, own: &str| {
        (
            number,
            format!(
                "<< /Type /Pages /Parent {parent} 0 R /Count 10000 /Kids [{kids}] {own} /Junk {} >>",
                junk(990_000)
            )
            .into_bytes(),
        )
    };
    let middle = (100..200u32)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            format!(
                "<< /Type /Pages /Count 10000 /Kids [4 0 R] /Resources << /Junk {} >> >>",
                junk(990_000)
            )
            .into_bytes(),
        ),
        (3, CONTENT.to_vec()),
        node(4, 2, "5 0 R", "/MediaBox [0 0 200 100]"),
        node(5, 4, "6 0 R", "/CropBox [10 10 190 90]"),
        node(6, 5, &middle, "/Rotate 90"),
    ];
    for (index, node) in (100..200u32).enumerate() {
        let first = 1000 + index as u32 * 100;
        let kids = (first..first + 100)
            .map(|number| format!("{number} 0 R"))
            .collect::<Vec<_>>()
            .join(" ");
        bodies.push((
            node,
            format!("<< /Type /Pages /Parent 6 0 R /Count 100 /Kids [{kids}] >>").into_bytes(),
        ));
        for number in first..first + 100 {
            bodies.push((
                number,
                format!("<< /Type /Page /Parent {node} 0 R /Contents 3 0 R >>").into_bytes(),
            ));
        }
    }
    let limits = Limits {
        cache_items: 0,
        ..Limits::default()
    };
    let started = Instant::now();
    let document = Document::open(Bytes::from(file(bodies)), &limits).unwrap();
    let parses = || document.store().file().map_or(0, |file| file.parse_count());
    let before = parses();
    for number in 1..=document.page_count() {
        document.page(number).unwrap().unwrap();
    }
    let read = parses() - before;
    eprintln!(
        "four heavy nodes without a cache, {} pages: {:?}, parses per page(n) {read}",
        document.page_count(),
        started.elapsed()
    );
    assert_eq!(document.page_count(), 10_000);
    assert_eq!(read, 10_000);
    let page = document.page(10_000).unwrap().unwrap();
    assert_eq!(page.rotate(), 90);
    assert_eq!(page.crop_box().left, 10.0);
    assert_eq!(page.resources().holder().map(|id| id.num), Some(2));
}

/// A repeat bomb: a node `[X X]` in 20 levels — 2^20 pages. `Limit` faster than 1 s.
#[test]
#[ignore]
fn a_bomb_of_repeats_is_a_limit() {
    let mut bodies = vec![(1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec())];
    // The node of level k is object 2 + k; the leaf is object 100.
    for level in 0..20u32 {
        let number = 2 + level;
        let child = if level == 19 { 100 } else { number + 1 };
        let count = 1u64 << (20 - level);
        bodies.push((
            number,
            format!("<< /Type /Pages /Count {count} /Kids [{child} 0 R {child} 0 R] >>")
                .into_bytes(),
        ));
    }
    bodies.push((
        100,
        b"<< /Type /Page /MediaBox [0 0 1 1] /Contents 99 0 R >>".to_vec(),
    ));
    bodies.push((99, CONTENT.to_vec()));
    let started = Instant::now();
    let error = Document::open(Bytes::from(file(bodies)), &Limits::default()).unwrap_err();
    let elapsed = started.elapsed();
    eprintln!("bomb [X X] of 20 levels: {elapsed:?}, {error}");
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(error.message.contains("too many pages"), "{error}");
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
}
