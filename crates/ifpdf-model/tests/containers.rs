//! The page edit handle, containers, resources, annotations and dates: synthetics on
//! `ifpdf_cos::testing::Builder`.
mod common;

use std::collections::BTreeSet;

use common::{build, objects, stream};
use ifpdf_model::{
    Body, Bytes, Category, Dict, Document, EditOptions, ErrorKind, Limits, Name, ObjId, Object,
    Put, SaveOptions, StreamData, free_pdfe, largest_pdfe,
};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

fn set(numbers: &[u32]) -> BTreeSet<u32> {
    numbers.iter().copied().collect()
}

fn name(text: &str) -> Name {
    Name::new(text)
}

fn dict_of(doc: &Document, number: u32) -> Dict {
    match &doc.get(id(number)).unwrap().unwrap().body {
        Body::Object(Object::Dict(dict)) => dict.clone(),
        Body::Stream(stream) => stream.dict.clone(),
        other => panic!("not a dictionary: {other:?}"),
    }
}

fn pairs(list: &[(&str, Object)]) -> Dict {
    Dict::from_pairs(list.iter().map(|(k, v)| (name(k), v.clone())).collect()).unwrap()
}

/// Two pages 3 and 4 under root 2 with shared indirect containers: `/Contents` 10 (an array [11
/// 12]), `/Annots` 20 (an array [21]), `/Resources` 30 with `/Font` 31 by reference.
fn shared() -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 10 0 R /Annots 20 0 R /Resources 30 0 R >>",
        ),
        (
            4,
            "<< /Type /Page /Parent 2 0 R /Contents 10 0 R /Annots 20 0 R /Resources 30 0 R >>",
        ),
        (10, "[11 0 R 12 0 R]"),
        (20, "[21 0 R]"),
        (21, "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] >>"),
        (30, "<< /Font 31 0 R /ProcSet [/PDF] >>"),
        (31, "<< /F1 32 0 R >>"),
        (32, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
    ]);
    list.push((11, stream("", "0 g")));
    list.push((12, stream("", "0 0 10 10 re f")));
    build("1.7", &list, "", &[])
}

// --- Handle (R2) --------------------------------------------------------------------------

#[test]
fn handle_reads_its_own_edits_and_rolls_back() {
    let mut doc = open(&shared());
    let font = Object::Ref(id(32));
    let error = doc
        .edit_pages(|edit| {
            let first = edit.add_resource(
                1,
                Category::Font,
                Object::Ref(id(99)),
                None,
                &BTreeSet::new(),
            )?;
            assert_eq!(first, name("pdfe1"));
            // A read inside sees its own edit.
            let resources = edit.resources(1)?;
            let fonts = resources.get(b"Font").unwrap().as_dict().unwrap().clone();
            assert!(fonts.contains_key(b"pdfe1"));
            assert!(
                edit.page_dict(1)?
                    .get(b"Resources")
                    .unwrap()
                    .as_dict()
                    .is_some()
            );
            // An equal value — the former name.
            let same =
                edit.add_resource(1, Category::Font, font.clone(), None, &BTreeSet::new())?;
            assert_eq!(same, name("F1"));
            edit.set_contents(2, &[id(12)])?;
            edit.add_annotation(1, Dict::default()).map(drop)
        })
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    assert!(changed(&doc).is_empty());
    assert_eq!(
        dict_of(&doc, 3).get(b"Resources"),
        Some(&Object::Ref(id(30)))
    );
    // A panic in the closure — the same rollback.
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = doc.edit_pages(|edit| -> Result<(), ifpdf_model::Error> {
            edit.set_contents(1, &[])?;
            panic!("probe");
        });
    }));
    assert!(panicked.is_err());
    assert!(changed(&doc).is_empty());
    assert!(dict_of(&doc, 3).contains_key(b"Contents"));
    // A successful edit — visible after the exit.
    doc.edit_pages(|edit| edit.set_contents(1, &[id(12), id(11)]))
        .unwrap();
    assert_eq!(changed(&doc), set(&[3]));
    let contents: Vec<u32> = doc
        .page(1)
        .unwrap()
        .unwrap()
        .contents()
        .unwrap()
        .value
        .iter()
        .map(|value| value.id().unwrap().num)
        .collect();
    assert_eq!(contents, [12, 11]);
}

// --- Containers (R9) ---------------------------------------------------------------------

#[test]
fn container_edits_copy_into_the_page() {
    let source = shared();
    // /Resources and /Font by reference, shared by two pages.
    let mut doc = open(&source);
    let added = doc
        .add_resource(
            1,
            Category::Font,
            Object::Ref(id(99)),
            Some(name("F1")),
            &BTreeSet::new(),
        )
        .unwrap();
    assert_eq!(added, name("pdfe1"));
    assert_eq!(changed(&doc), set(&[3]));
    let resources = dict_of(&doc, 3)
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    assert_eq!(resources.get(b"ProcSet"), dict_of(&doc, 30).get(b"ProcSet"));
    let fonts = resources.get(b"Font").unwrap().as_dict().unwrap().clone();
    assert_eq!(fonts.get(b"F1"), Some(&Object::Ref(id(32))));
    assert_eq!(fonts.get(b"pdfe1"), Some(&Object::Ref(id(99))));
    assert_eq!(
        dict_of(&doc, 4).get(b"Resources"),
        Some(&Object::Ref(id(30)))
    );
    // /Annots by reference: a new annotation goes into a copy of the array for the page.
    let mut doc = open(&source);
    let annot = doc
        .add_annotation(
            1,
            pairs(&[
                ("Subtype", Object::Name(name("Square"))),
                ("Rect", Object::Array(vec![Object::Int(1); 4])),
            ]),
        )
        .unwrap();
    assert_eq!(changed(&doc), set(&[3, annot.num]));
    assert_eq!(
        dict_of(&doc, 3).get(b"Annots"),
        Some(&Object::Array(vec![
            Object::Ref(id(21)),
            Object::Ref(annot)
        ]))
    );
    assert_eq!(
        dict_of(&doc, annot.num).get(b"P"),
        Some(&Object::Ref(id(3)))
    );
    assert_eq!(dict_of(&doc, 4).get(b"Annots"), Some(&Object::Ref(id(20))));
    // /Contents by reference to an array; an empty list — no key.
    let mut doc = open(&source);
    doc.edit_pages(|edit| {
        assert_eq!(edit.contents(1)?, [id(11), id(12)]);
        edit.set_contents(1, &[])
    })
    .unwrap();
    assert_eq!(changed(&doc), set(&[3]));
    assert!(!dict_of(&doc, 3).contains_key(b"Contents"));
    assert_eq!(
        dict_of(&doc, 4).get(b"Contents"),
        Some(&Object::Ref(id(10)))
    );
    // The output opens, the pages are the same.
    let out = open(&doc.save(&SaveOptions::default()).unwrap().bytes);
    assert!(
        out.page(1)
            .unwrap()
            .unwrap()
            .contents()
            .unwrap()
            .value
            .is_empty()
    );
}

/// Pages 3… under root 2, each with the entries `page`, and the objects `rest`.
fn pages(count: u32, page: &str, rest: &[(u32, &str)]) -> Vec<u8> {
    let kids: String = (0..count).map(|k| format!("{} 0 R ", 3 + k)).collect();
    let tree = format!("<< /Type /Pages /Count {count} /Kids [{kids}] /MediaBox [0 0 9 9] >>");
    let page = format!("<< /Type /Page /Parent 2 0 R {page} >>");
    let mut list = vec![(1, "<< /Type /Catalog /Pages 2 0 R >>"), (2, &tree)];
    list.extend((0..count).map(|k| (3 + k, page.as_str())));
    list.extend_from_slice(rest);
    build("1.7", &objects(&list), "", &[])
}

/// The value of `category` in the direct `/Resources` of the object `page`.
fn category(doc: &Document, page: u32, category: &str) -> Object {
    let resources = dict_of(doc, page).get(b"Resources").unwrap().clone();
    let resources = resources.as_dict().expect("a direct /Resources");
    resources.get(category.as_bytes()).unwrap().clone()
}

/// The entries of [`category`], direct or by reference.
fn entries(doc: &Document, page: u32, key: &str) -> Dict {
    match category(doc, page, key) {
        Object::Ref(id) => dict_of(doc, id.num),
        Object::Dict(dict) => dict,
        other => panic!("{other:?}"),
    }
}

/// Pages of one call with equal new category dictionaries refer to one new object; another page
/// keeps its own, the former objects stay, and a further addition to one page does not reach the
/// others. The entries are those of the pages edited alone. The second row adds an `/XObject`, and
/// the large direct `/Font` that comes along in the copy is shared as well.
#[test]
fn pages_with_one_category_share_the_new_one() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let rows = [
        (Category::Font, "<< /Font 31 0 R /ProcSet [/PDF] >>"),
        (Category::XObject, "<< /Font << /F1 32 0 R >> >>"),
    ];
    for (added, resources) in rows {
        let source = pages(
            4,
            "/Resources 30 0 R",
            &[(30, resources), (31, "<< /F1 32 0 R >>"), (32, font)],
        );
        let none = BTreeSet::new();
        let key = if added == Category::Font {
            "Font"
        } else {
            "XObject"
        };
        let values = [(1, 98), (2, 98), (3, 97)];
        let mut doc = open(&source);
        doc.edit_pages(|edit| {
            for (page, value) in values {
                edit.add_resource(page, added, Object::Ref(id(value)), None, &none)?;
            }
            Ok(())
        })
        .unwrap();
        let shared = category(&doc, 3, key);
        assert!(
            matches!(shared, Object::Ref(id) if id.num > 32),
            "{shared:?}"
        );
        assert_eq!(category(&doc, 4, key), shared);
        assert!(matches!(category(&doc, 5, key), Object::Dict(_)));
        let new = shared.as_ref_id().unwrap().num;
        if added == Category::XObject {
            let fonts = category(&doc, 3, "Font");
            assert!(
                matches!(fonts, Object::Ref(id) if id.num != 31),
                "{fonts:?}"
            );
            assert_eq!(category(&doc, 4, "Font"), fonts);
            assert_eq!(category(&doc, 5, "Font"), fonts);
            let fonts = fonts.as_ref_id().unwrap().num;
            assert_eq!(changed(&doc), set(&[3, 4, 5, new, fonts]));
        } else {
            assert_eq!(changed(&doc), set(&[3, 4, 5, new]));
        }
        for (page, value) in values {
            let mut alone = open(&source);
            alone
                .add_resource(page, added, Object::Ref(id(value)), None, &none)
                .unwrap();
            let number = 2 + page as u32;
            for key in ["Font", key] {
                assert_eq!(entries(&doc, number, key), entries(&alone, number, key));
            }
        }
        // One more to page 2 of the same call: page 1 has not got it.
        let mut doc = open(&source);
        doc.edit_pages(|edit| {
            for (page, value) in [(1, 98), (2, 98), (2, 96)] {
                edit.add_resource(page, added, Object::Ref(id(value)), None, &none)?;
            }
            Ok(())
        })
        .unwrap();
        let has = |page: u32| {
            let entries = entries(&doc, page, key);
            entries
                .iter()
                .any(|(_, value)| *value == Object::Ref(id(96)))
        };
        assert_eq!((has(3), has(4)), (false, true));
    }
}

/// A page whose dictionary was changed through `batch()` after its addition is not taken for an
/// equal one: it keeps the raw edit, the next page is right.
#[test]
fn a_page_that_moved_on_is_not_taken() {
    let mut doc = open(&shared());
    let none = BTreeSet::new();
    doc.edit_pages(|edit| {
        edit.add_resource(1, Category::Font, Object::Ref(id(98)), None, &none)?;
        edit.batch().edit(id(3), |put| {
            if let Put::Object(Object::Dict(page)) = put {
                let fonts = Object::Dict(pairs(&[("Raw", Object::Ref(id(32)))]));
                let own = Object::Dict(pairs(&[("Font", fonts)]));
                page.insert(name("Resources"), own);
            }
            Ok(())
        })?;
        edit.add_resource(2, Category::Font, Object::Ref(id(98)), None, &none)
    })
    .unwrap();
    assert_eq!(
        entries(&doc, 3, "Font"),
        pairs(&[("Raw", Object::Ref(id(32)))])
    );
    assert_eq!(
        entries(&doc, 4, "Font"),
        pairs(&[("F1", Object::Ref(id(32))), ("pdfe1", Object::Ref(id(98)))])
    );
}

/// One resource for 60 pages over 500 shared names is one new dictionary, so the call stays within
/// `file_bytes` of 1 MiB, where a copy per page ends at about page 32; with a resource of its own
/// for each page the copies are due, the call is `Limit` and the document whole.
#[test]
fn shared_names_of_many_pages_fit() {
    let names: String = (0..500).map(|k| format!("/N{k} 99 0 R ")).collect();
    let source = pages(
        60,
        "/Resources << /Font 98 0 R >>",
        &[(98, &format!("<< {names} >>"))],
    );
    let limits = Limits {
        file_bytes: 1 << 20,
        ..Limits::default()
    };
    for own in [false, true] {
        let mut doc = Document::open(Bytes::from(source.clone()), &limits).unwrap();
        let result = doc.edit_pages(|edit| {
            for page in 1..=60 {
                let value = Object::Ref(id(if own { 200 + page as u32 } else { 200 }));
                edit.add_resource(page, Category::Font, value, None, &BTreeSet::new())?;
            }
            Ok(())
        });
        if own {
            assert_eq!(result.unwrap_err().kind, ErrorKind::Limit);
            assert!(changed(&doc).is_empty());
        } else {
            result.unwrap();
            assert_eq!(changed(&doc).len(), 61);
        }
    }
}

/// A `/Resources` that is `null`, a missing object or a chain to `null` is absent (ISO 32000-2,
/// 7.3.7 and 7.3.10), of the page and of a node: the result is that of the twin without the
/// key, with the fonts of the root.
#[test]
fn a_null_resources_is_absent() {
    let file = |page: &str, node: &str| {
        let list = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
            (
                2,
                "<< /Type /Pages /Count 1 /Kids [4 0 R] /MediaBox [0 0 9 9] \
                 /Resources << /Font << /F1 32 0 R >> >> >>"
                    .to_string(),
            ),
            (3, format!("<< /Type /Page /Parent 4 0 R {page} >>")),
            (
                4,
                format!("<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [3 0 R] {node} >>"),
            ),
            (6, "7 0 R".to_string()),
            (7, "null".to_string()),
            (
                32,
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            ),
        ];
        let list: Vec<(u32, &str)> = list.iter().map(|(n, body)| (*n, body.as_str())).collect();
        build("1.7", &objects(&list), "", &[])
    };
    let edited = |page: &str, node: &str| {
        let mut doc = open(&file(page, node));
        doc.add_resource(
            1,
            Category::Font,
            Object::Ref(id(98)),
            None,
            &BTreeSet::new(),
        )
        .unwrap_or_else(|error| panic!("{page} {node}: {error}"));
        dict_of(&doc, 3)
    };
    let twin = edited("", "");
    for value in ["null", "77 0 R", "6 0 R"] {
        assert_eq!(edited(&format!("/Resources {value}"), ""), twin, "{value}");
    }
    assert_eq!(edited("", "/Resources 6 0 R"), twin, "a node");
}

#[test]
fn inherited_resources_are_copied_into_the_page() {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 100] \
             /Resources << /XObject << /X1 9 0 R >> >> >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R >>"),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    list.push((
        9,
        stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", ""),
    ));
    let mut doc = open(&build("1.7", &list, "", &[]));
    let name = doc
        .add_resource(
            2,
            Category::XObject,
            Object::Ref(id(9)),
            None,
            &BTreeSet::new(),
        )
        .unwrap();
    // An equal value at an inherited resource — without an edit.
    assert_eq!(name, self::name("X1"));
    assert!(changed(&doc).is_empty());
    let avoid: BTreeSet<Name> = [self::name("X1")].into();
    let name = doc
        .add_resource(2, Category::XObject, Object::Ref(id(9)), None, &avoid)
        .unwrap();
    assert_eq!(name, self::name("pdfe1"));
    assert_eq!(changed(&doc), set(&[4]));
    let resources = dict_of(&doc, 4)
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    let xobjects = resources
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    assert_eq!(xobjects.len(), 2);
    let page = doc.page(1).unwrap().unwrap();
    assert!(!page.dict().contains_key(b"Resources"));
}

// --- add_resource (R12) ------------------------------------------------------------------

#[test]
fn resource_names() {
    let mut doc = open(&shared());
    let none = BTreeSet::new();
    // A used `hint` in the category — `pdfeN`; a free one — itself.
    let taken = doc
        .add_resource(
            1,
            Category::Font,
            Object::Ref(id(98)),
            Some(name("F1")),
            &none,
        )
        .unwrap();
    assert_eq!(taken, name("pdfe1"));
    let free = doc
        .add_resource(
            1,
            Category::Font,
            Object::Ref(id(97)),
            Some(name("Mark")),
            &none,
        )
        .unwrap();
    assert_eq!(free, name("Mark"));
    // A used `hint` in `avoid` — `pdfeN` from the greatest used.
    let avoid: BTreeSet<Name> = [name("Free"), name("pdfe7")].into();
    let next = doc
        .add_resource(
            1,
            Category::Font,
            Object::Ref(id(96)),
            Some(name("Free")),
            &avoid,
        )
        .unwrap();
    assert_eq!(next, name("pdfe8"));
    // Byte 0 — a call error; longer than 127 bytes — `pdfeN`.
    let error = doc
        .add_resource(
            1,
            Category::Font,
            Object::Int(1),
            Some(Name::new(vec![b'a', 0])),
            &none,
        )
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Argument);
    let long = doc
        .add_resource(
            1,
            Category::Font,
            Object::Int(2),
            Some(Name::new(vec![b'a'; 128])),
            &none,
        )
        .unwrap();
    assert_eq!(long, name("pdfe9"));
}

/// `pdfeN` — from the greatest used `pdfeN` + 1; names not of the form `pdfeN` do not count.
#[test]
fn pdfe_names_follow_the_largest() {
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 10 10] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << /pdfe3 1 /pdfe10 2 \
             /pdfeX 3 /pdfe 4 /pdfe99a 5 >> >> >>",
        ),
    ]);
    let mut doc = open(&build("1.7", &list, "", &[]));
    let first = doc
        .add_resource(
            1,
            Category::ExtGState,
            Object::Int(0),
            None,
            &BTreeSet::new(),
        )
        .unwrap();
    assert_eq!(first, name("pdfe11"));
    let second = doc
        .add_resource(
            1,
            Category::ExtGState,
            Object::Int(-1),
            None,
            &BTreeSet::new(),
        )
        .unwrap();
    assert_eq!(second, name("pdfe12"));
}

/// The published `pdfeN` helpers. `pdfe+11` is the one name of the list whose tail `u64::from_str`
/// takes (an optional `+` sign,
/// <https://doc.rust-lang.org/std/primitive.u64.html#method.from_str_radix>) but which is no ASCII
/// digits; `avoid` counts like the keys; past the top of the counter the smallest free number is
/// taken.
#[test]
fn pdfe_names_take_the_next_free_number() {
    let names = [name("pdfe3"), name("pdfe10"), name("pdfe+11"), name("Foo")];
    assert_eq!(largest_pdfe(names.iter()), 10);
    let keys = pairs(&[("pdfe1", Object::Int(1)), ("pdfe2", Object::Int(2))]);
    let avoid: BTreeSet<Name> = [name("pdfe3")].into();
    assert_eq!(free_pdfe(&keys, &avoid), Some(name("pdfe4")));
    let top = pairs(&[
        ("pdfe1", Object::Int(1)),
        ("pdfe18446744073709551615", Object::Int(2)),
    ]);
    assert_eq!(free_pdfe(&top, &BTreeSet::new()), Some(name("pdfe2")));
}

/// The top of the `pdfeN` counter: the name `/pdfe18446744073709551615` in the resources or in
/// `avoid` — the new name is free, the former resource is intact.
#[test]
fn pdfe_counter_at_the_top_never_overwrites() {
    let top = name("pdfe18446744073709551615");
    let page = |resources: &str| {
        let list = objects(&[
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (
                2,
                "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 10 10] >>",
            ),
            (
                3,
                &format!(
                    "<< /Type /Page /Parent 2 0 R /Resources << /ExtGState << {resources} >> >> >>"
                ),
            ),
        ]);
        open(&build("1.7", &list, "", &[]))
    };
    let states = |doc: &Document| -> Dict {
        let resources = dict_of(doc, 3)
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap()
            .clone();
        resources
            .get(b"ExtGState")
            .unwrap()
            .as_dict()
            .unwrap()
            .clone()
    };
    // The top is in the page resources.
    let mut doc = page("/pdfe18446744073709551615 1");
    let added = doc
        .add_resource(
            1,
            Category::ExtGState,
            Object::Int(0),
            None,
            &BTreeSet::new(),
        )
        .unwrap();
    assert_ne!(added, top);
    let after = states(&doc);
    assert_eq!(after.get(top.as_bytes()), Some(&Object::Int(1)));
    assert_eq!(after.get(added.as_bytes()), Some(&Object::Int(0)));
    assert_eq!(after.len(), 2);
    // The top is in `avoid`, `pdfe1` is used in the resources.
    let mut doc = page("/pdfe1 1");
    let avoid: BTreeSet<Name> = [top.clone()].into();
    let added = doc
        .add_resource(1, Category::ExtGState, Object::Int(0), None, &avoid)
        .unwrap();
    assert!(!avoid.contains(&added));
    assert_ne!(added, name("pdfe1"));
    let after = states(&doc);
    assert_eq!(after.get(b"pdfe1"), Some(&Object::Int(1)));
    assert_eq!(after.get(added.as_bytes()), Some(&Object::Int(0)));
    assert_eq!(after.len(), 2);
}

// --- Annotations (R13) ---------------------------------------------------------------------

#[test]
fn annotation_arguments() {
    let mut doc = open(&shared());
    let square = |extra: &[(&str, Object)]| {
        let mut list = vec![
            ("Subtype", Object::Name(name("Square"))),
            ("Rect", Object::Array(vec![Object::Int(0); 4])),
        ];
        list.extend(extra.iter().cloned());
        let mut seen = BTreeSet::new();
        list.retain(|(key, _)| seen.insert(*key));
        pairs(&list)
    };
    for bad in [
        pairs(&[("Rect", Object::Array(vec![Object::Int(0); 4]))]),
        pairs(&[("Subtype", Object::Name(name("Square")))]),
        square(&[("P", Object::Ref(id(4)))]),
    ] {
        assert_eq!(
            doc.add_annotation(1, bad).unwrap_err().kind,
            ErrorKind::Argument
        );
    }
    let widget = pairs(&[
        ("Subtype", Object::Name(name("Widget"))),
        ("Rect", Object::Array(vec![Object::Int(0); 4])),
    ]);
    assert_eq!(
        doc.add_annotation(1, widget).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    assert!(changed(&doc).is_empty());
    // `/P` of this page — allowed.
    doc.add_annotation(1, square(&[("P", Object::Ref(id(3)))]))
        .unwrap();
}

/// `/Subtype` direct and by reference (§7.3.10).
#[test]
fn removing_annotations() {
    for [text, popup, widget] in [
        ["/Text", "/Popup", "/Widget"],
        ["20 0 R", "21 0 R", "22 0 R"],
    ] {
        removed_annotations(text, popup, widget);
    }
}

fn removed_annotations(text: &str, popup: &str, widget: &str) {
    let annot = |kind: &str, keys: &str| format!("<< /Subtype {kind} {keys} >>");
    let bodies = [
        annot(text, "/Rect [0 0 1 1] /Popup 11 0 R"),
        annot(popup, "/Rect [0 0 9 9] /Parent 10 0 R"),
        annot(widget, "/Rect [0 0 1 1] /FT /Tx"),
        annot(popup, "/Rect [0 0 9 9] /Parent 14 0 R"),
        annot(text, "/Rect [0 0 1 1] /Popup 13 0 R"),
    ];
    let list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Annots [10 0 R 11 0 R 12 0 R 13 0 R 14 0 R] >>",
        ),
        (10, bodies[0].as_str()),
        (11, bodies[1].as_str()),
        (12, bodies[2].as_str()),
        (13, bodies[3].as_str()),
        (14, bodies[4].as_str()),
        (20, "/Text"),
        (21, "/Popup"),
        (22, "/Widget"),
    ]);
    let mut doc = open(&build("1.7", &list, "", &[]));
    let annots = |doc: &Document| -> Vec<u32> {
        match dict_of(doc, 3).get(b"Annots") {
            Some(Object::Array(items)) => {
                items.iter().map(|i| i.as_ref_id().unwrap().num).collect()
            }
            None => Vec::new(),
            other => panic!("{other:?}"),
        }
    };
    // Markup leaves with its own popup.
    let removed = doc.remove_annotation(1, id(10)).unwrap();
    assert!(removed.warnings.is_empty());
    assert_eq!(annots(&doc), [12, 13, 14]);
    // A popup alone — a warning, the parent is not edited.
    let removed = doc.remove_annotation(1, id(13)).unwrap();
    assert_eq!(removed.warnings[0].code, "edit.annot_popup");
    assert_eq!(annots(&doc), [12, 14]);
    assert!(!changed(&doc).contains(&14));
    // A widget — the field stays.
    let removed = doc.remove_annotation(1, id(12)).unwrap();
    assert_eq!(removed.warnings[0].code, "edit.page_widgets");
    // Not in /Annots — a call error.
    assert_eq!(
        doc.remove_annotation(1, id(10)).unwrap_err().kind,
        ErrorKind::Argument
    );
    // The last one — there is no /Annots key; the objects are in use.
    doc.remove_annotation(1, id(14)).unwrap();
    assert!(!dict_of(&doc, 3).contains_key(b"Annots"));
    assert!(doc.get(id(14)).unwrap().is_some());
    assert_eq!(changed(&doc), set(&[3]));
}

// --- /PieceInfo and dates (R15) -------------------------------------------------------------

/// Page 3 with a `/PieceInfo` from data with the dates `dates` and the former `/LastModified`.
fn piece(
    dates: &[&str],
    previous: Option<&str>,
    catalog: &str,
    trailer: &str,
    extra: &[(u32, &str)],
) -> Vec<u8> {
    let data: Vec<String> = dates
        .iter()
        .enumerate()
        .map(|(i, date)| format!("/App{i} << /LastModified ({date}) /Private 7 >>"))
        .collect();
    let previous = previous.map_or(String::new(), |date| format!("/LastModified ({date})"));
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /PieceInfo << {} >> {previous} >>",
        data.join(" ")
    );
    let catalog = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
    let mut list = objects(&[
        (1, catalog.as_str()),
        (
            2,
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (3, page.as_str()),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    list.extend(objects(extra));
    build("1.7", &list, trailer, &[])
}

fn touch(
    bytes: &[u8],
    modified: Option<&str>,
) -> (Document, Result<ifpdf_model::Edited, ifpdf_model::Error>) {
    let mut doc = open(bytes);
    let options = EditOptions {
        modified: modified.map(|text| text.as_bytes().to_vec()),
    };
    let result = doc.edit_pages(|edit| edit.touch_contents(&[1, 2], &[], &options));
    (doc, result)
}

fn last_modified(doc: &Document, number: u32, key: &str) -> Option<String> {
    match dict_of(doc, number).get(key.as_bytes()) {
        Some(Object::Str(text)) => Some(String::from_utf8(text.clone()).unwrap()),
        _ => None,
    }
}

#[test]
fn last_modified_from_the_ticket_and_fallback() {
    // The ticket date.
    let (doc, edited) = touch(
        &piece(&["D:20240101120000Z"], None, "", "", &[]),
        Some("D:20251130101500+01'00"),
    );
    let edited = edited.unwrap();
    assert_eq!(
        last_modified(&doc, 3, "LastModified").as_deref(),
        Some("D:20251130101500+01'00")
    );
    assert_eq!(edited.warnings.len(), 1);
    assert_eq!(edited.warnings[0].code, "edit.piece_info");
    assert!(edited.warnings[0].text.contains("of page 1"));
    // A page without /PieceInfo is not touched.
    assert_eq!(changed(&doc), set(&[3]));
    // The fallback path: the greatest date + 1 s, calendar carries, time zones.
    for (dates, previous, expected) in [
        (&["D:20231231235959Z"][..], None, "D:20240101000000Z"),
        (&["D:20240228235959"][..], None, "D:20240229000000Z"),
        (&["D:20230228235959Z"][..], None, "D:20230301000000Z"),
        (
            &["D:20240101003000+01'00", "D:20231231232959Z"][..],
            None,
            "D:20231231233001Z",
        ),
        (&["D:2024"][..], Some("D:20240615"), "D:20240615000001Z"),
        (&["junk"][..], Some("also junk"), "D:19700101000000Z"),
        // The year is four digits (§7.9.4): after 9999-12-31T23:59:59Z and before 0000 — the edge.
        (&["D:99991231235959Z"][..], None, "D:99991231235959Z"),
        (&["D:99991231235959-23'59"][..], None, "D:99991231235959Z"),
        (&["D:00000101000000+14'00"][..], None, "D:00000101000000Z"),
    ] {
        let (doc, edited) = touch(&piece(dates, previous, "", "", &[]), None);
        edited.unwrap();
        assert_eq!(
            last_modified(&doc, 3, "LastModified").as_deref(),
            Some(expected),
            "{dates:?}"
        );
    }
    // The ticket date equals the data date — the fallback path and a mark.
    let (doc, edited) = touch(
        &piece(&["D:20240101120000Z"], None, "", "", &[]),
        Some("D:20240101130000+01'00"),
    );
    let edited = edited.unwrap();
    assert_eq!(
        last_modified(&doc, 3, "LastModified").as_deref(),
        Some("D:20240101120001Z")
    );
    assert!(edited.warnings[0].text.contains("matches"));
    // An illegible ticket date — a call error.
    let (doc, edited) = touch(&piece(&[], None, "", "", &[]), Some("вчера"));
    assert_eq!(edited.unwrap_err().kind, ErrorKind::Argument);
    assert!(changed(&doc).is_empty());
}

#[test]
fn piece_info_of_forms_and_catalog() {
    // A form XObject with /PieceInfo — its /LastModified.
    let mut list = objects(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /PieceInfo << /App << /LastModified (D:20240101000000Z) >> >> >>",
        ),
        (
            2,
            "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 100] >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R >>"),
        (6, "<< /Producer (p) /ModDate (D:20200101000000Z) >>"),
    ]);
    list.push((
        5,
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /PieceInfo << /App << /LastModified (D:20220101000000Z) >> >>",
            "",
        ),
    ));
    let bytes = build("1.7", &list, "/Info 6 0 R", &[]);
    let mut doc = open(&bytes);
    let edited = doc
        .edit_pages(|edit| edit.touch_contents(&[], &[id(5)], &EditOptions::default()))
        .unwrap();
    assert_eq!(
        last_modified(&doc, 5, "LastModified").as_deref(),
        Some("D:20220101000001Z")
    );
    // The catalog: the /ModDate of the /Info dictionary — the same number, the greatest of the
    // dates + 1 s.
    assert_eq!(
        last_modified(&doc, 6, "ModDate").as_deref(),
        Some("D:20240101000001Z")
    );
    assert_eq!(
        dict_of(&doc, 6).get(b"Producer"),
        Some(&Object::Str(b"p".to_vec()))
    );
    assert_eq!(edited.warnings.len(), 2);
    assert_eq!(changed(&doc), set(&[5, 6]));
    // Without /Info — a new /Info dictionary.
    let bytes = build("1.7", &list, "", &[]);
    let mut doc = open(&bytes);
    doc.edit_pages(|edit| edit.touch_contents(&[], &[id(5)], &EditOptions::default()))
        .unwrap();
    let info = doc.info().unwrap();
    assert_eq!(
        info.get(b"ModDate"),
        Some(&Object::Str(b"D:20240101000001Z".to_vec()))
    );
    // A direct trailer /Info is not opened by the model (`Malformed` at `open`): there is no such
    // case. Nothing was edited — nothing is touched.
    let mut doc = open(&bytes);
    doc.edit_pages(|edit| edit.touch_contents(&[], &[], &EditOptions::default()))
        .unwrap();
    assert!(changed(&doc).is_empty());
}

/// The raw edits of the same transaction through `batch()`: a new stream and a reference to it.
#[test]
fn raw_edits_through_the_handle() {
    let mut doc = open(&shared());
    let part = doc
        .edit_pages(|edit| {
            let part = edit.batch().add(Put::Stream {
                dict: Dict::default(),
                data: StreamData::Plain(Bytes::from(b"q Q".to_vec())),
            })?;
            let mut parts = edit.contents(1)?;
            parts.push(part);
            edit.set_contents(1, &parts)?;
            Ok(part)
        })
        .unwrap();
    assert_eq!(changed(&doc), set(&[3, part.num]));
    let count = doc
        .page(1)
        .unwrap()
        .unwrap()
        .contents()
        .unwrap()
        .value
        .len();
    assert_eq!(count, 3);
}
