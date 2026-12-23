//! The annotation read mode: `Annotation::shown()` in print and on screen against the gs 10.08.0
//! `pdfwrite` measurement; the print path — `annotations()` = `annotations_for(Print)`.
//!
#[path = "../../ifpdf-content/tests/edit_annots_inputs/mod.rs"]
mod inputs;

use ifpdf_model::{Bytes, Document, ErrorKind, Limits, Purpose};

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).expect("the input opens")
}

/// `shown()` of the annotations of page 1 in `/Annots` order.
fn shown(doc: &Document, purpose: Purpose) -> Vec<bool> {
    let page = doc.page(1).expect("page").expect("readable");
    page.annotations_for(purpose)
        .expect("annotations")
        .value
        .iter()
        .map(|a| a.shown())
        .collect()
}

/// Visibility by the gs measurement for the input `/F` of `flags` (`/F 4`, `0`, `6`, `36`, none,
/// `5`, `260`): print — §1 item 3 (flattened `/F 4`, `36`, `5`, `260`), screen — §1 item 4 (`/F 0`,
/// none, `4`, `5`, `260`).
const GS_PRINT: [bool; 7] = [true, false, false, true, false, true, true];
const GS_VIEW: [bool; 7] = [true, true, false, false, true, true, true];

#[test]
fn flags_matrix_matches_gs() {
    let input = inputs::flags_with(false);
    let doc = open(&input.bytes);
    for (purpose, gs) in [(Purpose::Print, GS_PRINT), (Purpose::View, GS_VIEW)] {
        let got = shown(&doc, purpose);
        // `Square` 1–7, then `Widget` 8–14 — the same matrix.
        let expected: Vec<bool> = gs.iter().chain(gs.iter()).copied().collect();
        assert_eq!(got, expected, "{purpose:?}");
    }
    // `annotations()` is the print mode.
    let page = doc.page(1).unwrap().unwrap();
    let plain: Vec<bool> = page
        .annotations()
        .unwrap()
        .value
        .iter()
        .map(|a| a.shown())
        .collect();
    let expected: Vec<bool> = GS_PRINT.iter().chain(GS_PRINT.iter()).copied().collect();
    assert_eq!(plain, expected, "annotations()");
}

/// §3 item 1: popups without a parent — 1 without `/Open`, 2 `/Open false`, 3 `/Open true`, 4 `/F 0
/// /Open true`. Print — only 3; screen — 3 and 4.
#[test]
fn popups_match_gs() {
    let doc = open(&inputs::popup().bytes);
    assert_eq!(
        shown(&doc, Purpose::Print),
        [false, false, true, false],
        "print"
    );
    assert_eq!(
        shown(&doc, Purpose::View),
        [false, false, true, true],
        "screen"
    );
}

/// The print path: `annotations()` and `annotations_for(Print)` — the same fields and warnings;
/// `shown()` in print = `printed()`. The screen does not change `printed()`.
#[test]
fn print_path_is_annotations() {
    for input in [
        inputs::flags_with(false),
        inputs::popup(),
        inputs::types(),
        inputs::pairs(),
        inputs::widgets(),
    ] {
        let doc = open(&input.bytes);
        let page = doc.page(1).unwrap().unwrap();
        let plain = page.annotations().unwrap();
        let print = page.annotations_for(Purpose::Print).unwrap();
        let view = page.annotations_for(Purpose::View).unwrap();
        assert_eq!(plain.warnings, print.warnings);
        assert_eq!(plain.value.len(), print.value.len());
        for ((a, b), v) in plain.value.iter().zip(&print.value).zip(&view.value) {
            assert_eq!(format!("{a:?}"), format!("{b:?}"));
            assert_eq!(a.shown(), a.printed());
            assert_eq!(v.printed(), a.printed());
        }
    }
}

/// The widget check without `/FT` or `/T` is for the visible ones in their own mode: `/F 36`
/// (NoView + Print) — a refusal in print, on screen it is invisible and read; `/F 0` — the other
/// way round.
#[test]
fn widget_check_follows_purpose() {
    let widget = |flags: u32| {
        let mut d = inputs::Doc::new();
        let ap = d.ap(1, "");
        d.annot(
            format!(
                "<< /Type /Annot /Subtype /Widget /Rect [10 10 30 30] /F {flags} \
                 /AP << /N {ap} 0 R >> >>"
            ),
            "Widget",
            Some(1),
            true,
        );
        d.build("")
    };
    let doc = open(&widget(36).bytes);
    let page = doc.page(1).unwrap().unwrap();
    let error = page.annotations_for(Purpose::Print).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    let view = page.annotations_for(Purpose::View).unwrap();
    assert!(!view.value[0].shown());
    let doc = open(&widget(0).bytes);
    let page = doc.page(1).unwrap().unwrap();
    assert!(!page.annotations_for(Purpose::Print).unwrap().value[0].shown());
    let error = page.annotations_for(Purpose::View).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
}
