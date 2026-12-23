//! Model edits for the interpreter: `Value::key`, `Value::item`, `Value::holder`,
//! `Resources::category`.
mod common;

use common::{MARK, build, objects, open, stream};
use ifpdf_model::{Category, Document, ObjId, Object, Value};

/// Page 3 with a direct `/Resources`: `/ColorSpace` by reference 5 with a direct function in an
/// array, `/Font` direct, `/ExtGState` by reference 7.
fn file() -> Vec<u8> {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R \
             /Resources << /ColorSpace 5 0 R /Font << /F1 6 0 R /F2 << /Type /Font >> >> \
             /ExtGState 7 0 R >> >>",
        ),
        (
            5,
            "<< /CSA [/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] /CSB 8 0 R >>",
        ),
        (6, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        (7, "<< /G1 << /CA 0.5 >> /G1 << /CA 1 >> >>"),
        (8, "[/Separation /SpotB /DeviceCMYK 9 0 R]"),
        (
            9,
            "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>",
        ),
    ]);
    list.push((4, stream("", MARK)));
    build("1.7", &list, "", &[])
}

fn lookup(doc: &Document, category: Category, name: &[u8]) -> Value {
    let page = doc.page(1).unwrap().unwrap();
    page.resources()
        .lookup(category, name)
        .unwrap()
        .value
        .unwrap()
}

/// `key` and `item` give the child value without dereferencing: a reference stays a reference, the
/// holder is the object where the value lies; the dereferencing `Document::value` gives the same as
/// `lookup`.
#[test]
fn key_and_item_do_not_dereference() {
    let bytes = file();
    let doc = open(&bytes).unwrap();
    let csa = lookup(&doc, Category::ColorSpace, b"CSA");
    assert_eq!(csa.holder(), ObjId::new(5, 0));
    assert_eq!(csa.id(), None);
    let tint = csa.item(3).unwrap();
    assert_eq!(tint.holder(), ObjId::new(5, 0));
    assert_eq!(tint.id(), None);
    let function = tint.dict().unwrap();
    assert_eq!(function.get(b"FunctionType"), Some(&Object::Int(2)));
    let c1 = tint.key(b"C1").unwrap();
    assert_eq!(c1.item(1).unwrap().object(), Some(&Object::Int(1)));
    assert!(csa.item(4).is_none());
    assert!(tint.key(b"Missing").is_none());
    assert!(tint.item(0).is_none());
    assert!(csa.key(b"Type").is_none());

    let csb = lookup(&doc, Category::ColorSpace, b"CSB");
    let reference = csb.item(3).unwrap();
    assert_eq!(reference.object(), Some(&Object::Ref(ObjId::new(9, 0))));
    let target = doc.value(ObjId::new(9, 0)).unwrap().unwrap();
    assert_eq!(target.holder(), ObjId::new(9, 0));
    assert_eq!(target.id(), Some(ObjId::new(9, 0)));
}

/// `category` + `lookup` and `entries` equal `Resources::lookup` and `entries`, including direct
/// resources and resources by reference, the subdictionary warnings are in the result of
/// `category`.
#[test]
fn category_matches_resources_lookup() {
    let bytes = file();
    let doc = open(&bytes).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let resources = page.resources();
    for category in [
        Category::ColorSpace,
        Category::Font,
        Category::ExtGState,
        Category::Shading,
    ] {
        let held = resources.category(category).unwrap();
        let entries = resources.entries(category).unwrap();
        let Some(sub) = held.value else {
            assert!(entries.value.is_empty());
            continue;
        };
        let mut warnings = held.warnings.clone();
        let mine = sub.entries().unwrap();
        warnings.extend(mine.warnings);
        assert_eq!(warnings, entries.warnings, "{category:?}");
        assert_eq!(mine.value.len(), entries.value.len());
        for ((name, value), (other, expected)) in mine.value.iter().zip(&entries.value) {
            assert_eq!(name, other);
            assert!(name.shares(other));
            assert_eq!(value.holder(), expected.holder());
            assert_eq!(value.object(), expected.object());
            let alone = sub.lookup(name.as_bytes()).unwrap().value.unwrap();
            assert_eq!(alone.object(), expected.object());
            let direct = resources
                .lookup(category, name.as_bytes())
                .unwrap()
                .value
                .unwrap();
            assert_eq!(alone.holder(), direct.holder());
        }
        assert!(sub.lookup(b"Missing").unwrap().value.is_none());
    }
    let ext = resources.category(Category::ExtGState).unwrap();
    assert_eq!(
        ext.warnings.iter().map(|w| w.code).collect::<Vec<_>>(),
        ["pdf.duplicate_key"]
    );
}

/// The category results are those of `lookup`: the same refusal of a non-dictionary category,
/// the same `pdf.missing_object` of a category or a resource that refers to a missing object, read
/// as absent.
#[test]
fn category_errors_match_lookup() {
    let mut list = objects(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R \
             /Resources << /ColorSpace 50 0 R /Font 5 /XObject << /X 51 0 R >> >> >>",
        ),
    ]);
    list.push((4, stream("", MARK)));
    let bytes = build("1.7", &list, "", &[]);
    let doc = open(&bytes).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let resources = page.resources();
    let one = resources.category(Category::Font).unwrap_err();
    let other = resources.lookup(Category::Font, b"A").unwrap_err();
    assert_eq!(one, other);
    let one = resources.category(Category::ColorSpace).unwrap();
    let other = resources.lookup(Category::ColorSpace, b"A").unwrap();
    assert!(one.value.is_none() && other.value.is_none());
    assert_eq!(one.warnings, other.warnings);
    let sub = resources
        .category(Category::XObject)
        .unwrap()
        .value
        .unwrap();
    let one = sub.lookup(b"X").unwrap();
    let other = resources.lookup(Category::XObject, b"X").unwrap();
    assert!(one.value.is_none() && other.value.is_none());
    assert_eq!(one.warnings, other.warnings);
}
