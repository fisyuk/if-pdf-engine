//! Links of removed annotations: `annots::unlink` against the input structure. Each test removes
//! the pairs from `/Annots` as the caller does, commits the `Unlink` in the same transaction and
//! compares the output with the input: changed objects are exactly the expected holders, the rest
//! stays byte for byte.
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use ifpdf_content::edit::annots::{Unlinked, unlink};
use ifpdf_cos::testing::document;
use ifpdf_model::{Body, Bytes, Document, ErrorKind, Limits, Name, ObjId, Object, PageEdit};

/// Catalog 1 (extra keys `catalog`), page tree 2, pages 3 and 4 (`/Annots` of each, empty:
/// none), `rest` from object 5.
fn doc(catalog: &str, annots: [&str; 2], rest: &[&str]) -> Document {
    let page = |annots: &str| {
        let annots = if annots.is_empty() {
            String::new()
        } else {
            format!("/Annots {annots}")
        };
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] {annots} >>").into_bytes()
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".to_vec(),
        page(annots[0]),
        page(annots[1]),
    ];
    objects.extend(rest.iter().map(|body| body.as_bytes().to_vec()));
    open(objects)
}

fn open(objects: Vec<Vec<u8>>) -> Document {
    Document::open(Bytes::from(document(&objects)), &Limits::default()).expect("input opens")
}

/// Merged field and widget.
fn widget(name: &str) -> String {
    format!("<< /Type /Annot /Subtype /Widget /FT /Tx /T ({name}) /Rect [0 0 10 10] >>")
}

/// Widget kid of field `parent`.
fn kid(parent: u32) -> String {
    format!("<< /Type /Annot /Subtype /Widget /Parent {parent} 0 R /Rect [0 0 10 10] >>")
}

/// Non-terminal or terminal field with `/Kids kids`.
fn field(name: &str, kids: &str) -> String {
    format!("<< /FT /Tx /T ({name}) /Kids {kids} >>")
}

fn id(num: u32) -> ObjId {
    ObjId::new(num, 0)
}

fn ids(nums: &[u32]) -> Vec<ObjId> {
    nums.iter().map(|num| id(*num)).collect()
}

fn refs(nums: &[u32]) -> Object {
    Object::Array(nums.iter().map(|num| Object::Ref(id(*num))).collect())
}

fn value(doc: &Document, num: u32) -> Object {
    match &doc.get(id(num)).expect("read").expect("object").body {
        Body::Object(object) => object.clone(),
        Body::Stream(stream) => Object::Dict(stream.dict.clone()),
    }
}

/// Value of `key` of dictionary object `num`.
fn key(doc: &Document, num: u32, key: &str) -> Option<Object> {
    match value(doc, num) {
        Object::Dict(dict) => dict.get(key.as_bytes()).cloned(),
        other => panic!("object {num}: {other:?}"),
    }
}

/// Value of `key` of the direct `/AcroForm` of the catalog.
fn acro(doc: &Document, name: &str) -> Option<Object> {
    match key(doc, 1, "AcroForm") {
        Some(Object::Dict(dict)) => dict.get(name.as_bytes()).cloned(),
        other => panic!("/AcroForm: {other:?}"),
    }
}

fn changed(doc: &Document) -> BTreeSet<u32> {
    doc.store().changed().map(|id| id.num).collect()
}

/// `unlink` of `gone` (page from 1, object), then one transaction: `earlier`, removal of
/// the pairs from `/Annots` (the caller's part), `commit`. The decisions and the output.
fn run_with(
    mut doc: Document,
    gone: &[(usize, u32)],
    earlier: impl FnOnce(&mut PageEdit<'_>) -> Result<(), ifpdf_model::Error>,
) -> (Unlinked, bool, Document) {
    let pairs: Vec<(usize, ObjId)> = gone.iter().map(|(page, num)| (*page, id(*num))).collect();
    let planned = unlink(&doc, &pairs).expect("unlink");
    let report = planned.report().clone();
    let empty = planned.is_empty();
    doc.edit_pages(|edit| {
        earlier(edit)?;
        for page in 1..=2 {
            let leaving: BTreeSet<ObjId> = pairs
                .iter()
                .filter(|(at, _)| *at == page)
                .map(|(_, id)| *id)
                .collect();
            if leaving.is_empty() {
                continue;
            }
            let items = match edit.page_dict(page)?.get(b"Annots") {
                Some(Object::Array(items)) => items.clone(),
                other => panic!("/Annots: {other:?}"),
            };
            let kept = items
                .into_iter()
                .filter(|item| item.as_ref_id().is_none_or(|id| !leaving.contains(&id)))
                .collect();
            edit.set_annots(page, kept)?;
        }
        planned.commit(edit)
    })
    .expect("commit");
    (report, empty, doc)
}

fn run(doc: Document, gone: &[(usize, u32)]) -> (Unlinked, bool, Document) {
    run_with(doc, gone, |_| Ok(()))
}

#[test]
fn k1_1_merged_widget_alone_takes_acroform() {
    let input = doc(
        "/AcroForm << /Fields [5 0 R] /DA (/Helv 0 Tf 0 g) >>",
        ["[5 0 R]", ""],
        &[&widget("a")],
    );
    assert!(key(&input, 1, "AcroForm").is_some());
    let (report, empty, output) = run(input, &[(1, 5)]);
    assert!(!empty);
    assert_eq!(report.fields, ids(&[5]));
    assert!(report.acroform_removed);
    assert!(report.warnings.is_empty());
    assert_eq!(key(&output, 1, "AcroForm"), None);
    assert_eq!(key(&output, 1, "Pages"), Some(Object::Ref(id(2))));
    assert_eq!(changed(&output), BTreeSet::from([1, 3]));
}

#[test]
fn k1_2_one_of_two_fields_leaves() {
    let input = doc(
        "/AcroForm << /Fields [5 0 R 6 0 R] >>",
        ["[5 0 R 6 0 R]", ""],
        &[&widget("a"), &widget("b")],
    );
    let (report, _, output) = run(input, &[(1, 5)]);
    assert_eq!(report.fields, ids(&[5]));
    assert!(!report.acroform_removed);
    assert_eq!(acro(&output, "Fields"), Some(refs(&[6])));
    assert_eq!(changed(&output), BTreeSet::from([1, 3]));
}

#[test]
fn k1_3_terminal_field_with_two_widgets() {
    // Field 5 `/Kids [6 7]`, field 8 a merged widget that stays.
    let make = |annots: &str| {
        doc(
            "/AcroForm << /Fields [5 0 R 8 0 R] >>",
            [annots, ""],
            &[&field("t", "[6 0 R 7 0 R]"), &kid(5), &kid(5), &widget("s")],
        )
    };
    // W1 leaves: `/Kids [W2]`.
    let (report, _, output) = run(make("[6 0 R 7 0 R 8 0 R]"), &[(1, 6)]);
    assert_eq!(report.fields, ids(&[6]));
    assert_eq!(key(&output, 5, "Kids"), Some(refs(&[7])));
    assert_eq!(acro(&output, "Fields"), Some(refs(&[5, 8])));
    assert_eq!(changed(&output), BTreeSet::from([3, 5]));
    // Both leave: the field leaves `/Fields`, its `/Kids` is not edited.
    let (report, _, output) = run(make("[6 0 R 7 0 R 8 0 R]"), &[(1, 6), (1, 7)]);
    assert_eq!(report.fields, ids(&[5, 6, 7]));
    assert!(!report.acroform_removed);
    assert_eq!(acro(&output, "Fields"), Some(refs(&[8])));
    assert_eq!(key(&output, 5, "Kids"), Some(refs(&[6, 7])));
    assert_eq!(changed(&output), BTreeSet::from([1, 3]));
    // W1 leaves, W2 is in no `/Annots`: the field stays with `/Kids [W2]`.
    let (report, _, output) = run(make("[6 0 R 8 0 R]"), &[(1, 6)]);
    assert_eq!(report.fields, ids(&[6]));
    assert_eq!(key(&output, 5, "Kids"), Some(refs(&[7])));
    assert_eq!(acro(&output, "Fields"), Some(refs(&[5, 8])));
}

#[test]
fn k1_4_emptied_parents_leave_two_levels() {
    // `/Fields [5 9]`; 5 `/Kids [6]`; 6 `/Kids [7 8]`; 7, 8 merged widgets; 9 stays.
    let input = doc(
        "/AcroForm << /Fields [5 0 R 9 0 R] >>",
        ["[7 0 R 8 0 R 9 0 R]", ""],
        &[
            &field("p", "[6 0 R]"),
            &field("q", "[7 0 R 8 0 R]"),
            &widget("a"),
            &widget("b"),
            &widget("c"),
        ],
    );
    let (report, _, output) = run(input, &[(1, 7), (1, 8)]);
    assert_eq!(report.fields, ids(&[5, 6, 7, 8]));
    assert!(!report.acroform_removed);
    assert_eq!(acro(&output, "Fields"), Some(refs(&[9])));
    assert_eq!(changed(&output), BTreeSet::from([1, 3]));
}

#[test]
fn k1_5_widget_kept_by_other_page_stays() {
    let input = doc(
        "/AcroForm << /Fields [5 0 R] >>",
        ["[5 0 R]", "[5 0 R]"],
        &[&widget("a")],
    );
    let (report, empty, output) = run(input, &[(1, 5)]);
    assert!(empty);
    assert_eq!(report, Unlinked::default());
    assert!(key(&output, 1, "AcroForm").is_some());
    assert_eq!(changed(&output), BTreeSet::from([3]));
}

#[test]
fn k1_6_indirect_arrays_and_direct_acroform() {
    // `/Fields 9` → [5 8]; 5 `/Kids 10` → [6 7]; `/CO [5 8]` direct in the catalog.
    let make = || {
        doc(
            "/AcroForm << /Fields 9 0 R /CO [5 0 R 8 0 R] >>",
            ["[6 0 R 7 0 R 8 0 R]", ""],
            &[
                &field("t", "10 0 R"),
                &kid(5),
                &kid(5),
                &widget("s"),
                "[5 0 R 8 0 R]",
                "[6 0 R 7 0 R]",
            ],
        )
    };
    let (report, _, output) = run(make(), &[(1, 6)]);
    assert_eq!(report.fields, ids(&[6]));
    assert_eq!(value(&output, 10), refs(&[7]));
    assert_eq!(value(&output, 9), refs(&[5, 8]));
    assert_eq!(changed(&output), BTreeSet::from([3, 10]));
    let (report, _, output) = run(make(), &[(1, 6), (1, 7)]);
    assert_eq!(report.fields, ids(&[5, 6, 7]));
    assert_eq!(value(&output, 9), refs(&[8]));
    assert_eq!(value(&output, 10), refs(&[6, 7]));
    assert_eq!(acro(&output, "CO"), Some(refs(&[8])));
    assert_eq!(acro(&output, "Fields"), Some(Object::Ref(id(9))));
    assert_eq!(changed(&output), BTreeSet::from([1, 3, 9]));
}

#[test]
fn k1_7_co_loses_taken_out_fields() {
    // Indirect `/AcroForm` 7.
    let make = |co: &str| {
        doc(
            "/AcroForm 7 0 R",
            ["[5 0 R 6 0 R]", ""],
            &[
                &widget("a"),
                &widget("b"),
                &format!("<< /Fields [5 0 R 6 0 R] /CO {co} >>"),
            ],
        )
    };
    let (_, _, output) = run(make("[6 0 R 5 0 R]"), &[(1, 5)]);
    assert_eq!(key(&output, 7, "CO"), Some(refs(&[6])));
    assert_eq!(key(&output, 7, "Fields"), Some(refs(&[6])));
    assert_eq!(changed(&output), BTreeSet::from([3, 7]));
    let (_, _, output) = run(make("[5 0 R]"), &[(1, 5)]);
    assert_eq!(key(&output, 7, "CO"), None);
    assert_eq!(key(&output, 7, "Fields"), Some(refs(&[6])));
}

#[test]
fn k1_8_cycle_and_second_listing_end() {
    // 5 listed twice in `/Fields`; 5 `/Kids [6 7 6]`; 7 `/Kids [5]` (cycle); 8 merged
    // widget listed twice; 6 and 8 leave.
    let input = doc(
        "/AcroForm << /Fields [5 0 R 8 0 R 5 0 R 8 0 R 9 0 R] >>",
        ["[6 0 R 8 0 R 9 0 R]", ""],
        &[
            &field("p", "[6 0 R 7 0 R 6 0 R]"),
            &kid(5),
            &field("c", "[5 0 R]"),
            &widget("a"),
            &widget("b"),
        ],
    );
    let (report, _, output) = run(input, &[(1, 6), (1, 8)]);
    assert_eq!(report.fields, ids(&[6, 8]));
    assert_eq!(key(&output, 5, "Kids"), Some(refs(&[7])));
    assert_eq!(key(&output, 7, "Kids"), Some(refs(&[5])));
    assert_eq!(acro(&output, "Fields"), Some(refs(&[5, 5, 9])));
    assert_eq!(changed(&output), BTreeSet::from([1, 3, 5]));
}

#[test]
fn k1_9_leaving_widget_with_kids_is_refused() {
    let input = doc(
        "/AcroForm << /Fields [5 0 R] >>",
        ["[5 0 R]", ""],
        &[
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [0 0 10 10] /Kids [6 0 R] >>",
            &kid(5),
        ],
    );
    let error = unlink(&input, &[(1, id(5))]).expect_err("refused");
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(
        error.message.starts_with("annots.widget_kids: "),
        "{error:?}"
    );
    assert_eq!(error.object, Some(id(5)));
    assert!(changed(&input).is_empty());
}

/// A widget with `/Kids` that page 2 keeps: its only kid leaves page 1. Taking the emptied
/// widget out of `/Fields` would leave it on page 2 without a field, so `unlink` refuses.
#[test]
fn k1_9b_emptied_parent_kept_on_page_is_refused() {
    let input = doc(
        "/AcroForm << /Fields [5 0 R] >>",
        ["[6 0 R]", "[5 0 R]"],
        &[
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [0 0 10 10] /Kids [6 0 R] >>",
            &kid(5),
        ],
    );
    let error = unlink(&input, &[(1, id(6))]).expect_err("refused");
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(
        error.message.starts_with("annots.widget_kids: "),
        "{error:?}"
    );
    assert_eq!(error.object, Some(id(5)));
    assert!(changed(&input).is_empty());
}

#[test]
fn k1_10_popup_leaves_parent_popup_key() {
    let make = || {
        doc(
            "",
            ["[5 0 R 6 0 R]", ""],
            &[
                "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /Popup 6 0 R >>",
                "<< /Type /Annot /Subtype /Popup /Rect [0 0 10 10] /Parent 5 0 R >>",
            ],
        )
    };
    let (report, _, output) = run(make(), &[(1, 6)]);
    assert_eq!(report.popup_keys, ids(&[5]));
    assert_eq!(key(&output, 5, "Popup"), None);
    assert_eq!(
        key(&output, 5, "Subtype"),
        Some(Object::Name(Name::new("Square")))
    );
    assert_eq!(changed(&output), BTreeSet::from([3, 5]));
    // The parent leaves too: nothing to unlink.
    let (report, empty, output) = run(make(), &[(1, 5), (1, 6)]);
    assert!(empty);
    assert!(report.popup_keys.is_empty());
    assert_eq!(changed(&output), BTreeSet::from([3]));
}

/// The twins of `k1_1`, `k1_9b` and `k1_10` with every link behind a reference chain (ISO 32000-2,
/// 7.3.10): the result of the direct ones. `gone` names the reference that stands in `/Annots`, not
/// the end.
#[test]
fn links_behind_chains_are_those_of_the_ends() {
    // k1_1: `/Fields` 6 → 5, `/Annots` 7 → 5, `/AcroForm` 8 → 9.
    let input = doc(
        "/AcroForm 8 0 R",
        ["[7 0 R]", ""],
        &[
            &widget("a"),
            "5 0 R",
            "5 0 R",
            "9 0 R",
            "<< /Fields [6 0 R] /DA (/Helv 0 Tf 0 g) >>",
        ],
    );
    let (report, _, output) = run(input, &[(1, 7)]);
    assert_eq!(report.fields, ids(&[5]));
    assert!(report.acroform_removed);
    assert_eq!(key(&output, 1, "AcroForm"), None);
    // k1_9b: the parent 5 that page 2 keeps by 8 → 5 loses its last kid 9 → 6. The form would go
    // with it.
    let input = doc(
        "/AcroForm << /Fields [7 0 R] >>",
        ["[6 0 R]", "[8 0 R]"],
        &[
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [0 0 10 10] /Kids [9 0 R] >>",
            &kid(5),
            "5 0 R",
            "5 0 R",
            "6 0 R",
        ],
    );
    let error = unlink(&input, &[(1, id(6))]).expect_err("refused");
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(
        error.message.starts_with("annots.widget_kids: "),
        "{error:?}"
    );
    assert_eq!(error.object, Some(id(5)));
    // k1_10: `/Popup` 7 → 6, `/Annots` 8 → 6.
    let input = doc(
        "",
        ["[5 0 R 8 0 R]", ""],
        &[
            "<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /Popup 7 0 R >>",
            "<< /Type /Annot /Subtype /Popup /Rect [0 0 10 10] /Parent 5 0 R >>",
            "6 0 R",
            "6 0 R",
        ],
    );
    let (report, _, output) = run(input, &[(1, 8)]);
    assert_eq!(report.popup_keys, ids(&[5]));
    assert_eq!(key(&output, 5, "Popup"), None);
    assert_eq!(changed(&output), BTreeSet::from([3, 5]));
}

#[test]
fn k1_11_signature_and_xfa_warnings() {
    // Packets and one stream (ISO 32000-2, Table 224).
    for xfa in [
        "[(template) 7 0 R]",
        "<< /Length 6 >>\nstream\n<xdp/>\nendstream",
    ] {
        let input = doc(
            "/AcroForm << /Fields [5 0 R] /SigFlags 1 /XFA 6 0 R >>",
            ["[5 0 R]", ""],
            &[&widget("a"), xfa, "(x)"],
        );
        let (report, _, output) = run(input, &[(1, 5)]);
        assert!(report.acroform_removed);
        let codes: Vec<&str> = report.warnings.iter().map(|w| w.code).collect();
        assert_eq!(codes, ["annots.signature", "annots.xfa"], "{xfa}");
        assert_eq!(key(&output, 1, "AcroForm"), None);
    }
}

#[test]
fn k1_12_commit_by_difference_keeps_earlier_edits() {
    // Earlier in the same transaction: `/DA` of `/AcroForm` 8 changed, field 7 removed
    // from `/Fields`. `unlink` was planned on the input.
    let input = doc(
        "/AcroForm 8 0 R",
        ["[5 0 R 6 0 R 7 0 R]", ""],
        &[
            &widget("a"),
            &widget("b"),
            &widget("c"),
            "<< /Fields [5 0 R 6 0 R 7 0 R] /DA (/Helv 0 Tf 0 g) >>",
        ],
    );
    let earlier = |edit: &mut PageEdit<'_>| {
        edit.batch().edit(id(8), |put| {
            if let ifpdf_model::Put::Object(Object::Dict(dict)) = put {
                dict.insert(Name::new("DA"), Object::Str(b"x".to_vec()));
                dict.insert(Name::new("Fields"), refs(&[5, 6]));
            }
            Ok(())
        })
    };
    let (report, _, output) = run_with(input, &[(1, 5)], earlier);
    assert_eq!(report.fields, ids(&[5]));
    assert_eq!(key(&output, 8, "Fields"), Some(refs(&[6])));
    assert_eq!(key(&output, 8, "DA"), Some(Object::Str(b"x".to_vec())));
}

#[test]
fn k1_13_malformed_annots_hold_nothing() {
    for other in ["99 0 R", "null", "(x)", "6 0 R"] {
        let input = doc(
            "/AcroForm << /Fields [5 0 R] >>",
            ["[5 0 R]", other],
            &[&widget("a"), "<< /Not /AnArray >>"],
        );
        let (report, _, output) = run(input, &[(1, 5)]);
        assert_eq!(report.fields, ids(&[5]), "{other}");
        assert_eq!(key(&output, 1, "AcroForm"), None, "{other}");
    }
}

/// K4: a result or an error, no stack overflow, under 10 s, with a limit of twice the entries of the
/// chain.
fn bounded(objects: Vec<Vec<u8>>, gone: u32) -> Result<Unlinked, ifpdf_model::Error> {
    let limits = Limits {
        entries: 200_000,
        ..Limits::default()
    };
    let input = Document::open(Bytes::from(document(&objects)), &limits).expect("input opens");
    let start = Instant::now();
    let result = unlink(&input, &[(1, id(gone))]).map(|planned| planned.report().clone());
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
    result
}

#[test]
fn k4_kids_chain_of_100_000_levels() {
    const LEVELS: u32 = 100_000;
    // Fields 5…(5 + LEVELS − 1), each `/Kids` the next; the last kid is the widget.
    let widget_num = 5 + LEVELS;
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R] >> >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Annots [{widget_num} 0 R] >>")
            .into_bytes(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] >>".to_vec(),
    ];
    for num in 5..widget_num {
        objects.push(format!("<< /T (n) /Kids [{} 0 R] >>", num + 1).into_bytes());
    }
    objects.push(kid(widget_num - 1).into_bytes());
    let report = bounded(objects, widget_num).expect("a result");
    assert_eq!(report.fields.len(), LEVELS as usize + 1);
    assert!(report.acroform_removed);
}

#[test]
fn k4_kids_of_200_000_references() {
    let many = " 6 0 R".repeat(200_000);
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R 7 0 R] >> >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Annots [6 0 R 7 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] >>".to_vec(),
        format!("<< /T (p) /Kids [{many}] >>").into_bytes(),
        kid(5).into_bytes(),
        widget("s").into_bytes(),
    ];
    let report = bounded(objects, 6).expect("a result");
    assert_eq!(report.fields, ids(&[5, 6]));
    assert!(!report.acroform_removed);
}

/// Two pages share one array: an annotation leaves when it is paired with both of them and stays
/// when it is paired with one.
#[test]
fn a_shared_array_leaves_with_all_its_pages() {
    let make = || {
        doc(
            "/AcroForm << /Fields [5 0 R] >>",
            ["6 0 R", "6 0 R"],
            &[&widget("a"), "[5 0 R]"],
        )
    };
    let links = |gone: &[(usize, u32)]| {
        let gone: Vec<_> = gone
            .iter()
            .map(|(page, number)| (*page, id(*number)))
            .collect();
        unlink(&make(), &gone).expect("the links").report().clone()
    };
    assert_eq!(links(&[(1, 5)]), Unlinked::default());
    assert_eq!(links(&[(1, 5), (2, 5)]).fields, ids(&[5]));
}
