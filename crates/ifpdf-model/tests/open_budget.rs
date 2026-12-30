//! The work of the open view build. The count of `File::get` parses at `cache_items: 0` (the
//! build parses each object, except leaf objects, at most once), the budget `Limits::open_items`
//! — logical reads without leaf objects, an overflow is not swallowed, lazy steps carry no
//! budget, the view rebuild after an edit does. The expected numbers are by calculation in the
//! comments.
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{Bytes, Document, Error, ErrorKind, Limits, Name, ObjId, Object, Put, Warning};

/// A file from bodies (number, body); the catalog is object 1.
fn file(bodies: &[(u32, String)]) -> Vec<u8> {
    let mut builder = Builder::new("1.7");
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted = bodies.to_vec();
    sorted.sort_by_key(|(number, _)| *number);
    for (number, body) in &sorted {
        rows.push((
            *number,
            Row::At(builder.obj(*number, 0, body.as_bytes()), 0),
        ));
    }
    let size = rows.last().map_or(1, |(number, _)| number + 1);
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R"));
    builder.startxref(xref);
    builder.0
}

fn junk(items: usize) -> String {
    format!("[{}]", "0 ".repeat(items))
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

/// The default cache and no cache: the open result does not depend on the cache.
const CACHES: [usize; 2] = [4_000_000, 0];

fn limits(cache_items: usize, open_items: usize) -> Limits {
    Limits {
        cache_items,
        open_items,
        ..Limits::default()
    }
}

fn open(pdf: &[u8], limits: &Limits) -> Result<Document, Error> {
    Document::open(Bytes::from(pdf.to_vec()), limits)
}

/// The `File::get` parses since the file was opened. `File::open` does not call `get` itself: after
/// `Document::open` these are the parses of the view build.
fn parses(doc: &Document) -> usize {
    doc.store().file().map_or(0, |file| file.parse_count())
}

fn uncached() -> Limits {
    limits(0, Limits::default().open_items)
}

/// A circular walk of nodes: the root `/Kids` — K = 5 nodes in a circle R = 80 times (400
/// references), a node has `/Resources << >>`, `/Junk [J]` and one indirect page. A node repeat is
/// recognized by number before reading: parses 1 (catalog) + 1 (root) + 5 nodes + 5 pages = 12, not
/// 2 + 400 + 5 = 407.
#[test]
fn round_robin_nodes_are_parsed_once() {
    const K: u32 = 5;
    const R: u32 = 80;
    let kids = (0..R)
        .flat_map(|_| 3..3 + K)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", K * R),
        ),
    ];
    for node in 3..3 + K {
        let page = node + K;
        bodies.push((
            node,
            format!(
                "<< /Type /Pages /Parent 2 0 R /Kids [{page} 0 R] /Count 1 /Resources << >> /Junk {} >>",
                junk(100)
            ),
        ));
        bodies.push((
            page,
            format!("<< /Type /Page /Parent {node} 0 R /MediaBox [0 0 1 1] >>"),
        ));
    }
    let doc = open(&file(&bodies), &uncached()).unwrap();
    assert_eq!(parses(&doc), 12);
    assert_eq!(doc.page_count(), (K * R) as usize);
}

/// A circular walk of leaves: the root `/Kids` — 5 indirect pages in a circle R = 80 times. The
/// build does not hold a leaf object, so a repeat is caught only by the number check before
/// reading: parses 1 + 1 + 5 = 7, not 2 + 400 = 402.
#[test]
fn round_robin_leaves_are_parsed_once() {
    const K: u32 = 5;
    const R: u32 = 80;
    let kids = (0..R)
        .flat_map(|_| 3..3 + K)
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", K * R),
        ),
    ];
    for page in 3..3 + K {
        bodies.push((
            page,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Junk {} >>",
                junk(100)
            ),
        ));
    }
    let doc = open(&file(&bodies), &uncached()).unwrap();
    assert_eq!(parses(&doc), 7);
    assert_eq!(doc.page_count(), (K * R) as usize);
}

/// The budget fixture. The weight is `Parsed::items`: a dictionary pair and an array item — 1.
///
///
/// | No. | Body | Weight |
/// |---|---|---|
/// | 1 | catalog `/Type /Pages /OCProperties` | 3 |
/// | 2 | root `/Type /Kids [3 4] /Count` | 3 + 2 = 5 |
/// | 3, 4 | nodes `/Type /Parent /Kids 6 0 R /Count` | 4 and 4 |
/// | 5 | a page — a leaf | not counted |
/// | 6 | `[5 0 R]` — the shared `/Kids` of nodes 3 and 4 | 1, read twice |
/// | 7 | `[0 0 1 1]` — the page's `/MediaBox 7 0 R`, read in `derefs` | 4 |
/// | 8–11 | the content stream, `/OCProperties`, an annotation, an OCG | open does not read them |
///
/// Logical reads: 1, 2, 3, 6, (5 is a leaf), 4, 6 (build memory), 7. P = 3 + 5 + 4 + 1 + 4 + 1 + 4
/// = 22. Parses without a cache — 7: 1, 2, 3, 6, 5, 4, 7.
fn budget_bodies() -> Vec<(u32, String)> {
    vec![
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /OCProperties 9 0 R >>".into(),
        ),
        (2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into()),
        (
            3,
            "<< /Type /Pages /Parent 2 0 R /Kids 6 0 R /Count 1 >>".into(),
        ),
        (
            4,
            "<< /Type /Pages /Parent 2 0 R /Kids 6 0 R /Count 1 >>".into(),
        ),
        (
            5,
            "<< /Type /Page /Parent 3 0 R /MediaBox 7 0 R /Contents 8 0 R /Annots [10 0 R] >>"
                .into(),
        ),
        (6, "[5 0 R]".into()),
        (7, "[0 0 1 1]".into()),
        (
            8,
            "<< /Length 18 >>\nstream\n0 g 0 0 20 20 re f\nendstream".into(),
        ),
        (9, "<< /OCGs [11 0 R] >>".into()),
        (
            10,
            "<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] >>".into(),
        ),
        (11, "<< /Type /OCG /Name (L) >>".into()),
    ]
}

/// The sum of the logical reads of the budget fixture.
const P: usize = 22;

/// The budget equals the logical count: with `open_items = P` the file opens, with `P − 1` —
/// `Limit` at object 7, where the sum crosses the limit. This read is in `derefs`, which swallows
/// the read error; the build returns the overflow anyway. The result does not depend on the cache.
#[test]
fn budget_is_the_logical_read_count() {
    let pdf = file(&budget_bodies());
    let mut refusals = Vec::new();
    for cache in CACHES {
        let doc = open(&pdf, &limits(cache, P)).unwrap();
        assert_eq!(doc.page_count(), 2);
        if cache == 0 {
            assert_eq!(parses(&doc), 7);
        }
        let error = open(&pdf, &limits(cache, P - 1)).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
        assert_eq!(error.kind.code(), "pdf.limit");
        assert_eq!(error.object, Some(id(7)), "{error}");
        assert_eq!(error.offset, doc.store().offset_of(id(7)), "{error}");
        assert!(error.message.contains("Limits::open_items"), "{error}");
        refusals.push(error);
    }
    assert_eq!(refusals[0], refusals[1]);
}

/// Lazy steps carry no budget: after open with `open_items = P` the pages, annotations, `/Contents`
/// and layers are read in both cache modes.
#[test]
fn lazy_steps_do_not_spend_the_budget() {
    let pdf = file(&budget_bodies());
    for cache in CACHES {
        let doc = open(&pdf, &limits(cache, P)).unwrap();
        let first = doc.page(1).unwrap().unwrap();
        let second = doc.page(2).unwrap().unwrap();
        assert_eq!(first.id(), Some(id(5)));
        assert_eq!(second.id(), Some(id(5)));
        assert_eq!(first.annotations().unwrap().value.len(), 1);
        assert_eq!(first.contents().unwrap().value.len(), 1);
        assert_eq!(doc.layers().unwrap().groups(), &[id(11)]);
    }
}

/// The view rebuild after an edit carries the budget: the pair `/Foo 1` in the catalog has weight
/// 4, the rebuild sum P + 1 = 23, a refusal at object 7. The edit is rolled back, the document as
/// before.
#[test]
fn rebuild_after_edit_spends_the_budget() {
    let pdf = file(&budget_bodies());
    for cache in CACHES {
        let mut doc = open(&pdf, &limits(cache, P)).unwrap();
        let warnings: Vec<Warning> = doc.warnings().to_vec();
        let catalog = doc.get(id(1)).unwrap().unwrap();
        let error = doc
            .edit(id(1), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    dict.insert(Name::new("Foo"), Object::Int(1));
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
        assert_eq!(error.object, Some(id(7)), "{error}");
        let after = doc.store().get(id(1)).unwrap().unwrap();
        assert_eq!(after.body, catalog.body);
        assert_eq!(doc.page_count(), 2);
        assert_eq!(doc.warnings(), warnings.as_slice());
        assert!(doc.page(1).unwrap().is_ok());
    }
}

/// After an overflow the build reads nothing more: `derefs` swallows the read error, but the next
/// entries do not parse their values and do not hold them in the build memory. K = 5 indirect
/// pages, the i-th has `/MediaBox Bi 0 R`, Bi = `[0 0 1 1]` (numbers 3 + K … 2 + 2K).
///
///
/// Weight: the catalog 2, the root 3 + K, the pages are leaves, Bi 4 each. Open with `open_items` =
/// P = 2 + (3 + K) + 4K = 5 + 5K = 30 passes. An edit of the catalog — `/Foo` with an array of 4K −
/// 1 zeros, weight 4K: before B1 the rebuild sum is 2 + 4K + (3 + K) = P, at B1 — P + 4, a refusal
/// at B1.
///
/// `File::get` parses without a cache for the failed edit: the catalog by the edit, the root, K
/// pages, B1 — K + 3 = 8. A read after the overflow would add B2 … BK: 2K + 2 = 12.
#[test]
fn rebuild_stops_reading_after_the_overflow() {
    const K: u32 = 5;
    let first_box = 3 + K;
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!(
                "<< /Type /Pages /Kids [{}] /Count {K} >>",
                (3..3 + K)
                    .map(|number| format!("{number} 0 R"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        ),
    ];
    for page in 3..3 + K {
        bodies.push((
            page,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox {} 0 R >>", page + K),
        ));
        bodies.push((page + K, "[0 0 1 1]".to_string()));
    }
    let pdf = file(&bodies);
    let budget = 5 + 5 * K as usize;
    for cache in CACHES {
        let mut doc = open(&pdf, &limits(cache, budget)).unwrap();
        assert_eq!(doc.page_count(), K as usize);
        let before = parses(&doc);
        let error = doc
            .edit(id(1), |put| {
                if let Put::Object(Object::Dict(dict)) = put {
                    let zeros = vec![Object::Int(0); 4 * K as usize - 1];
                    dict.insert(Name::new("Foo"), Object::Array(zeros));
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
        assert_eq!(error.object, Some(id(first_box)), "{error}");
        if cache == 0 {
            assert_eq!(parses(&doc) - before, K as usize + 3);
        }
        assert_eq!(doc.page_count(), K as usize);
        assert!(doc.page(1).unwrap().is_ok());
    }
}

/// The number check before reading keeps the former results: a cycle through a repeat (`[A]`, A →
/// `[A]`) — an item skipped with no page left, so the refusal 'no pages'; a node repeat — one
/// warning `pdf.page_tree` 'stands in the tree more than once', the pages — once more.
#[test]
fn cycle_and_repeat_after_the_early_check() {
    let cycle = file(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into()),
        (
            3,
            "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 >>".into(),
        ),
    ]);
    let repeat = file(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (2, "<< /Type /Pages /Kids [3 0 R 3 0 R] /Count 2 >>".into()),
        (
            3,
            "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 >>".into(),
        ),
        (
            4,
            "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 1 1] >>".into(),
        ),
    ]);
    for cache in CACHES {
        let limits = limits(cache, Limits::default().open_items);
        let error = open(&cycle, &limits).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
        assert!(
            error.message.contains("no pages in the page tree"),
            "{error}"
        );
        let doc = open(&repeat, &limits).unwrap();
        assert_eq!(doc.page_count(), 2);
        let warnings: Vec<(&str, &str, Option<ObjId>)> = doc
            .warnings()
            .iter()
            .map(|warning| (warning.code, warning.text.as_str(), warning.object))
            .collect();
        assert_eq!(
            warnings,
            [(
                "pdf.page_tree",
                "object 3 0 stands in the page tree more than once",
                Some(id(3))
            )]
        );
    }
}
