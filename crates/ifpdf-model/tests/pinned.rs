//! `Page::read` does not parse the entry's holder anew. The holder of a direct page and of an
//! inherited direct `/Resources` is pinned at open by one `Arc` from the build memory. The count
//! is the `File::get` parses at `cache_items: 0`; the expected numbers are by calculation in the
//! comments.
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_model::{Bytes, Document, Limits, Name, ObjId, Object, Page, Put};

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

fn refs(numbers: std::ops::Range<u32>) -> String {
    numbers
        .map(|number| format!("{number} 0 R"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn open(pdf: &[u8], cache_items: usize) -> Document {
    let limits = Limits {
        cache_items,
        ..Limits::default()
    };
    Document::open(Bytes::from(pdf.to_vec()), &limits).unwrap()
}

/// The `File::get` parses since the file was opened.
fn parses(doc: &Document) -> usize {
    doc.store().file().map_or(0, |file| file.parse_count())
}

/// `doc.page` of all pages: the parses for them.
fn read_all(doc: &Document) -> usize {
    let before = parses(doc);
    for number in 1..=doc.page_count() {
        doc.page(number).unwrap().unwrap();
    }
    parses(doc) - before
}

/// The page values that `Page::read` gives.
fn summary(page: &Page<'_>) -> String {
    format!(
        "{:?} {:?} {} {} {:?} {:?} {:?} {:?} {:?}",
        page.media_box(),
        page.crop_box(),
        page.rotate(),
        page.user_unit(),
        page.resources().dict(),
        page.resources().holder(),
        page.holder(),
        page.id(),
        page.warnings()
    )
}

/// The values of all pages with the default cache and without a cache are equal.
fn same_with_and_without_cache(pdf: &[u8]) {
    let cached = open(pdf, Limits::default().cache_items);
    let uncached = open(pdf, 0);
    assert_eq!(cached.page_count(), uncached.page_count());
    for number in 1..=cached.page_count() {
        let a = cached.page(number).unwrap().unwrap();
        let b = uncached.page(number).unwrap().unwrap();
        assert_eq!(summary(&a), summary(&b), "page {number}");
    }
}

/// A flat tree: K indirect pages, a direct `/Resources << >>` at `/Pages`.
fn flat(k: u32, resources: &str) -> Vec<u8> {
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!(
                "<< /Type /Pages /Kids [{}] /Count {k} /Resources {resources} >>",
                refs(10..10 + k)
            ),
        ),
    ];
    for number in 10..10 + k {
        bodies.push((
            number,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] >>".to_string(),
        ));
    }
    file(&bodies)
}

/// A flat tree, K = 2,000: for `doc.page` of all pages there are exactly K parses — the page
/// objects; the node with an inherited direct `/Resources` is pinned (without this — 2K).
#[test]
fn flat_tree_parses_only_page_objects() {
    const K: u32 = 2_000;
    let pdf = flat(K, "<< >>");
    let doc = open(&pdf, 0);
    assert_eq!(read_all(&doc), K as usize);
    let page = doc.page(1).unwrap().unwrap();
    assert_eq!(page.resources().holder(), Some(id(2)));
    assert_eq!(page.resources().id(), None);
    assert!(page.resources().dict().is_empty());
    same_with_and_without_cache(&pdf);
}

/// Direct pages: K = 2,000 direct dictionaries in the root's `/Kids` with their own direct
/// `/MediaBox` and `/Resources`, no references except `/Contents` (`Page::read` does not read it).
/// The holder is the root, pinned: parses for `doc.page` of all pages 0.
#[test]
fn direct_pages_parse_nothing() {
    const K: usize = 2_000;
    let kids = vec![
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << >> /Contents 3 0 R >>";
        K
    ]
    .join(" ");
    let pdf = file(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (2, format!("<< /Type /Pages /Kids [{kids}] /Count {K} >>")),
        (3, "<< /Length 0 >>\nstream\n\nendstream".into()),
    ]);
    let doc = open(&pdf, 0);
    assert_eq!(doc.page_count(), K);
    assert_eq!(read_all(&doc), 0);
    let page = doc.page(K).unwrap().unwrap();
    assert_eq!(page.holder(), id(2));
    assert_eq!(page.id(), None);
    same_with_and_without_cache(&pdf);
}

/// A shared `/Kids`: N nodes, each with `/Kids 6 0 R`, object 6 has one direct page with `/Junk
/// [J]`.
fn shared_kids(n: u32) -> Vec<u8> {
    let mut bodies = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!("<< /Type /Pages /Kids [{}] /Count {n} >>", refs(10..10 + n)),
        ),
        (
            6,
            format!(
                "[<< /Type /Page /MediaBox [0 0 1 1] /Junk {} >>]",
                junk(100)
            ),
        ),
    ];
    for node in 10..10 + n {
        bodies.push((
            node,
            "<< /Type /Pages /Parent 2 0 R /Kids 6 0 R /Count 1 >>".to_string(),
        ));
    }
    file(&bodies)
}

/// A shared `/Kids`, N = 50: the build parses object 6 once — the open parses 1 (catalog) + 1
/// (root) + N nodes + 1 = N + 3 = 53, not 2N + 2 = 102; for `doc.page` of all pages — 0. The pages
/// are equal.
#[test]
fn shared_kids_array_is_parsed_once() {
    const N: u32 = 50;
    let pdf = shared_kids(N);
    let doc = open(&pdf, 0);
    assert_eq!(parses(&doc), N as usize + 3);
    assert_eq!(doc.page_count(), N as usize);
    assert_eq!(read_all(&doc), 0);
    let first = summary(&doc.page(1).unwrap().unwrap());
    for number in 2..=N as usize {
        assert_eq!(summary(&doc.page(number).unwrap().unwrap()), first);
    }
    assert_eq!(doc.page(1).unwrap().unwrap().holder(), id(6));
    same_with_and_without_cache(&pdf);
}

/// An edit of the key `key` of the dictionary `dict`.
fn set(dict: &mut ifpdf_model::Dict, key: &str, value: Object) {
    dict.insert(Name::new(key), value);
}

fn rect(values: [i64; 4]) -> Object {
    Object::Array(values.into_iter().map(Object::Int).collect())
}

/// `/Resources << /ExtGState << >> >>`.
fn ext_gstate() -> Object {
    let mut resources = ifpdf_model::Dict::default();
    set(
        &mut resources,
        "ExtGState",
        Object::Dict(Default::default()),
    );
    Object::Dict(resources)
}

/// A document edit outside a transaction, then `doc.page`: the page sees the new value of the
/// pinned holder — the edit touches the open view, and it is rebuilt. The boxes come from the view
/// entry (`Record.attrs`), so for direct pages the page's own `/Resources` is also checked —
/// `Page::read` reads it through the pinned holder.
#[test]
fn pages_see_edits_of_pinned_holders() {
    for cache in [Limits::default().cache_items, 0] {
        // The node's `/Resources`.
        let mut doc = open(&flat(3, "<< >>"), cache);
        doc.edit(id(2), |put| {
            if let Put::Object(Object::Dict(dict)) = put {
                set(dict, "Resources", ext_gstate());
            }
            Ok(())
        })
        .unwrap();
        for number in 1..=3 {
            let page = doc.page(number).unwrap().unwrap();
            assert!(page.resources().dict().contains_key(b"ExtGState"));
        }

        // The dictionary of a direct page inside the node's `/Kids`.
        let kids =
            ["<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << >> >>"; 2].join(" ");
        let mut doc = open(
            &file(&[
                (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
                (2, format!("<< /Type /Pages /Kids [{kids}] /Count 2 >>")),
            ]),
            cache,
        );
        doc.edit(id(2), |put| {
            if let Put::Object(Object::Dict(dict)) = put
                && let Some(Object::Array(mut items)) = dict.get(b"Kids").cloned()
            {
                if let Some(Object::Dict(page)) = items.first_mut() {
                    set(page, "MediaBox", rect([0, 0, 5, 7]));
                    set(page, "Resources", ext_gstate());
                }
                set(dict, "Kids", Object::Array(items));
            }
            Ok(())
        })
        .unwrap();
        let first = doc.page(1).unwrap().unwrap();
        let second = doc.page(2).unwrap().unwrap();
        assert_eq!(first.media_box().right, 5.0);
        assert_eq!(second.media_box().right, 1.0);
        assert_eq!(first.resources().holder(), Some(id(2)));
        assert!(first.resources().dict().contains_key(b"ExtGState"));
        assert!(second.resources().dict().is_empty());

        // Object 6 is the shared `/Kids` of N nodes.
        const N: u32 = 5;
        let mut doc = open(&shared_kids(N), cache);
        doc.edit(id(6), |put| {
            if let Put::Object(Object::Array(items)) = put
                && let Some(Object::Dict(page)) = items.first_mut()
            {
                set(page, "MediaBox", rect([0, 0, 9, 9]));
                set(page, "Resources", ext_gstate());
            }
            Ok(())
        })
        .unwrap();
        for number in 1..=N as usize {
            let page = doc.page(number).unwrap().unwrap();
            assert_eq!(page.media_box().top, 9.0);
            assert_eq!(page.resources().holder(), Some(id(6)));
            assert!(page.resources().dict().contains_key(b"ExtGState"));
        }
    }
}
