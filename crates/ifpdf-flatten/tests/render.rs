//! Landing P2 (brief S1-59, 'Checks'): `Annotations::Render`, `unavailable`, layers and structure.
//! (a) with `Render`, 'no double printing', (b) and untouched — `common::flattened`.
mod common;

use common::{
    changed, flattened, flattened_with, id, obj, open, params, raster_images, refused, saved,
};
use ifpdf_cos::testing::stream_object;
use ifpdf_flatten::{AnnotRef, Annotations, Flatten, Report, error};
use ifpdf_model::{Document, Name, Object};

const ALPHA: &str = "<< /Type /ExtGState /ca 0.5 /CA 0.5 >>";
/// Process and a transparent rectangle (`/G` — object 5).
const PAINT: &str = "0.2 0.4 0 0 k 0 0 100 100 re f /G gs 0 0 0.7 0.1 k 5 5 40 40 re f";
const OPAQUE: &str = "0.2 0.4 0 0 k 0 0 100 100 re f";

fn render() -> Flatten {
    let mut flatten = params();
    flatten.annotations = Annotations::Render;
    flatten
}

/// `Render` at a given resolution (brief, 'Checks': 72 and 150 ppi).
fn render_at(ppi: u32) -> Flatten {
    let mut flatten = render();
    flatten.ppi = ppi;
    flatten
}

/// One 100×100 page: catalog 1 (`catalog` — extra keys), tree 2, page 3 (`resources` — extra
/// `/Resources` keys next to `/ExtGState << /G 5 0 R >>`, `page` — extra keys), content 4, `ALPHA`
/// — 5, `rest` — from 6.
fn doc(
    catalog: &str,
    resources: &str,
    page: &str,
    content: &str,
    rest: Vec<Vec<u8>>,
) -> Vec<Vec<u8>> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        obj("<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /ExtGState << /G 5 0 R >> {resources} >> {page} >>"
        )
        .into_bytes(),
        stream_object(content.as_bytes(), ""),
        obj(ALPHA),
    ];
    objects.extend(rest);
    objects
}

/// An opaque 20×20 appearance.
fn view() -> Vec<u8> {
    stream_object(
        b"0 0 1 0 k 0 0 20 20 re f",
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
    )
}

/// A transparent 20×20 appearance.
fn view_alpha() -> Vec<u8> {
    stream_object(
        b"/H gs 0 0 1 0 k 0 0 20 20 re f",
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
         /Resources << /ExtGState << /H << /ca 0.5 >> >> >>",
    )
}

fn square(rect: &str, rest: &str) -> Vec<u8> {
    format!("<< /Type /Annot /Subtype /Square /Rect [{rect}] {rest} >>").into_bytes()
}

fn at(index: usize, num: Option<u32>) -> AnnotRef {
    AnnotRef {
        page: 0,
        index,
        id: num.map(id),
    }
}

fn annots(doc: &Document, page: usize) -> Option<Object> {
    let page = doc.page(page).expect("page").expect("is readable");
    page.dict().get(b"Annots").cloned()
}

fn refs(nums: &[u32]) -> Option<Object> {
    Some(Object::Array(
        nums.iter().map(|num| Object::Ref(id(*num))).collect(),
    ))
}

fn codes(report: &Report, code: &str) -> usize {
    report.warnings.iter().filter(|w| w.code == code).count()
}

#[test]
fn printed_annotation_is_rendered_and_dropped() {
    // `/F 4` — stamped in and removed; `/F 0`, `/F 6` and `Link` without an appearance with border
    // 0 — stay, the dictionaries are not touched (there is no neutralization: `flattened` checks
    // the changed objects).
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R 9 0 R 10 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 7 0 R >>"),
            view(),
            square("50 50 70 70", "/F 0 /AP << /N 7 0 R >>"),
            square("50 10 70 30", "/F 6 /AP << /N 7 0 R >>"),
            obj("<< /Type /Annot /Subtype /Link /Rect [60 60 90 90] /F 4 /Border [0 0 0] >>"),
        ],
    );
    for ppi in [72, 150] {
        let (report, output) = flattened(&objects, &render_at(ppi));
        let page = &report.pages[0];
        assert_eq!(page.rendered_annotations, vec![at(0, Some(6))], "{ppi}");
        assert!(page.rendered_popups.is_empty() && report.dropped_annotations.is_empty());
        assert!(report.neutralized.is_empty());
        assert_eq!(annots(&output, 1), refs(&[8, 9, 10]));
    }
}

#[test]
fn self_drawn_views_are_refused_by_render() {
    // R4: gs's own appearance ('R11+') — `flatten.render`, the document as before (the flatten
    // renders an annotation by itself, which keeps the refusal after S1-263 P5-7).
    let link = obj("<< /Type /Annot /Subtype /Link /Rect [60 60 90 90] /F 4 >>");
    let popup = obj("<< /Type /Annot /Subtype /Popup /Rect [60 60 90 90] /Open true /F 4 >>");
    for annotation in [link, popup] {
        let objects = doc("", "", "/Annots [6 0 R]", PAINT, vec![annotation]);
        assert_eq!(refused(&objects, &render()).code, error::RENDER);
    }
    // A 2.0 file: the `/CA` of a drawn annotation's dictionary is unused since S1-263 P5-7 (ISO
    // 32000-2 Table 166): the page flattens as without the entry.
    let pixels = |objects: &[Vec<u8>]| {
        let (report, output) = flattened(objects, &render());
        (raster_images(&output, &report).into_iter())
            .map(|(_, data)| data)
            .collect::<Vec<_>>()
    };
    let square_with = |rest: &str| {
        let annotation = square("10 10 30 30", rest);
        doc(
            "/Version /2.0",
            "",
            "/Annots [6 0 R]",
            PAINT,
            vec![annotation, view()],
        )
    };
    let unused = pixels(&square_with("/F 4 /CA 0.5 /AP << /N 7 0 R >>"));
    assert!(!unused.is_empty());
    assert!(unused == pixels(&square_with("/F 4 /AP << /N 7 0 R >>")));
}

#[test]
fn closed_popup_goes_with_its_markup() {
    // A markup `/F 4` and its closed popup — both removed; the unreachable goes away at writing (a
    // file without structure and `/IRT`).
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 7 0 R >> /Popup 8 0 R"),
            view(),
            obj("<< /Type /Annot /Subtype /Popup /Rect [40 40 90 90] /Parent 6 0 R /Open false >>"),
        ],
    );
    for ppi in [72, 150] {
        let (report, output) = flattened(&objects, &render_at(ppi));
        assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(6))]);
        assert_eq!(report.pages[0].rendered_popups, vec![at(1, Some(8))]);
        assert_eq!(annots(&output, 1), None, "empty /Annots is removed");
        for num in [6, 7, 8] {
            assert!(
                output.get(id(num)).expect("reading").is_none(),
                "object {num}, {ppi} ppi"
            );
        }
    }
}

#[test]
fn drawn_popup_of_dropped_markup_is_only_dropped() {
    // The parent is removed by P1a (not printed, the appearance is transparent), its drawn popup —
    // with it, only in `dropped_annotations` (R8).
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 0 /AP << /N 9 0 R >> /Popup 8 0 R"),
            view(),
            obj(
                "<< /Type /Annot /Subtype /Popup /Rect [40 40 60 60] /Parent 6 0 R /Open true \
                 /F 4 /AP << /N 7 0 R >> >>",
            ),
            view_alpha(),
        ],
    );
    let (report, output) = flattened(&objects, &render());
    assert_eq!(
        report.dropped_annotations,
        vec![at(0, Some(6)), at(1, Some(8))]
    );
    assert!(report.pages[0].rendered_annotations.is_empty());
    assert!(report.pages[0].rendered_popups.is_empty());
    assert_eq!(annots(&output, 1), None);
}

#[test]
fn drawn_popup_of_kept_markup_is_unlinked() {
    // P4, D5: the painted popup goes into the raster and leaves `/Annots`; its markup (`/F 0`,
    // opaque view) stays and loses `/Popup`; other keys of the parent stay.
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 0 /AP << /N 7 0 R >> /Popup 8 0 R"),
            view(),
            obj(
                "<< /Type /Annot /Subtype /Popup /Rect [40 40 60 60] /Parent 6 0 R /Open true \
                 /F 4 /AP << /N 7 0 R >> >>",
            ),
        ],
    );
    let source = open(&objects);
    let (report, output) = flattened_with(&objects, &render(), &[6]);
    assert_eq!(report.pages[0].rendered_annotations, vec![at(1, Some(8))]);
    assert_eq!(annots(&output, 1), refs(&[6]));
    let parent = |doc: &Document| match &doc.get(id(6)).expect("read").expect("6").body {
        ifpdf_model::Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("{other:?}"),
    };
    let mut expected = parent(&source);
    expected.remove(b"Popup");
    assert_eq!(parent(&output), expected);
    assert!(report.fields.is_empty());
}

#[test]
fn popup_of_rendered_markup_is_unlinked_from_other_markup() {
    // P4, D5, D7: two markups share popup 8 by `/Popup`. Markup 6 is painted, so its popup leaves
    // with it (`RenderedPopup`) and goes to `unlink`; markup 9 (`/F 0`, opaque view) stays and
    // loses `/Popup`, its other keys stay.
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R 8 0 R 9 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 7 0 R >> /Popup 8 0 R"),
            view(),
            obj("<< /Type /Annot /Subtype /Popup /Rect [40 40 90 90] /Parent 6 0 R /Open false >>"),
            square("50 50 70 70", "/F 0 /AP << /N 7 0 R >> /Popup 8 0 R"),
        ],
    );
    let source = open(&objects);
    let (report, output) = flattened_with(&objects, &render(), &[9]);
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(6))]);
    assert_eq!(report.pages[0].rendered_popups, vec![at(1, Some(8))]);
    assert_eq!(annots(&output, 1), refs(&[9]));
    let markup = |doc: &Document| match &doc.get(id(9)).expect("read").expect("9").body {
        ifpdf_model::Body::Object(Object::Dict(dict)) => dict.clone(),
        other => panic!("{other:?}"),
    };
    let mut expected = markup(&source);
    expected.remove(b"Popup");
    assert_eq!(markup(&output), expected);
    assert!(report.fields.is_empty());
}

#[test]
fn annotation_in_hidden_layer_stays() {
    let catalog = "/OCProperties << /OCGs [8 0 R] /D << /OFF [8 0 R] >> >>";
    let ocg = obj("<< /Type /OCG /Name (x) >>");
    let annotation = square("10 10 30 30", "/F 4 /OC 8 0 R /AP << /N 7 0 R >>");
    // The appearance is opaque: it stayed, not touched, without `flatten.layers`.
    let objects = doc(
        catalog,
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![annotation.clone(), view(), ocg.clone()],
    );
    let (report, output) = flattened(&objects, &render());
    assert!(report.pages[0].rendered_annotations.is_empty());
    assert!(report.neutralized.is_empty());
    assert_eq!(codes(&report, error::LAYERS), 0);
    assert_eq!(annots(&output, 1), refs(&[6]));
    // The appearance is transparent: it stayed, the appearance is neutralized, `flatten.layers`
    // (P1a).
    let objects = doc(
        catalog,
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![annotation, view_alpha(), ocg],
    );
    let (report, output) = flattened(&objects, &render());
    assert!(
        report
            .neutralized
            .iter()
            .any(|(holder, _)| *holder == id(7))
    );
    assert_eq!(codes(&report, error::LAYERS), 1);
    assert_eq!(annots(&output, 1), refs(&[6]));
}

#[test]
fn direct_annotation_is_dropped_without_number() {
    let objects = doc(
        "",
        "",
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 \
         /AP << /N 6 0 R >> >>]",
        PAINT,
        vec![view()],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, None)]);
}

/// Two pages with a common indirect `/Annots` 7: p. 1 (3) — content 4 `first`, p. 2 (6) — content 9
/// `OPAQUE`; in the array — an indirect 8 and a direct dictionary `direct`; the appearance — 10.
fn shared(first: &str, direct: &str) -> Vec<Vec<u8>> {
    vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /ExtGState << /G 5 0 R >> >> /Annots 7 0 R >>",
        ),
        stream_object(first.as_bytes(), ""),
        obj(ALPHA),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 9 0 R \
             /Annots 7 0 R >>",
        ),
        format!("[8 0 R << /Type /Annot /Subtype /Square /Rect [60 60 80 80] {direct} >>]")
            .into_bytes(),
        square("10 10 30 30", "/F 4 /AP << /N 10 0 R >>"),
        stream_object(OPAQUE.as_bytes(), ""),
        view(),
    ]
}

#[test]
fn shared_annots_array_of_other_page_is_untouched() {
    // A common indirect `/Annots` of a page to flatten and one not to flatten: the former gets its
    // own array, the array of the latter — byte for byte (`flattened`: object 7 is not changed).
    let objects = shared(PAINT, "/F 4 /AP << /N 10 0 R >>");
    let (report, output) = flattened(&objects, &render());
    assert_eq!(
        report.pages[0].rendered_annotations,
        vec![at(0, Some(8)), at(1, None)]
    );
    assert_eq!(annots(&output, 1), None);
    assert_eq!(annots(&output, 2), Some(Object::Ref(id(7))));
}

#[test]
fn shared_annots_array_kept_by_other_page_is_edited_in_place() {
    // R9: the `kept` branch in `move_to_pages` — a direct dictionary with `/CA` was removed from
    // the page to flatten and stayed on the other one: its edit is in the array 7 itself, which p.
    // 2 holds.
    let objects = shared(PAINT, "/F 4 /CA 0.5 /AP << /N 10 0 R >>");
    let mut doc = open(&objects);
    let report =
        ifpdf_flatten::flatten(&mut doc, &render(), &common::limits()).expect("flattening");
    assert!(report.neutralized.contains(&(id(7), Name::new("CA"))));
    assert!(changed(&doc).contains(&id(7)));
    let output = saved(&doc);
    assert_eq!(annots(&output, 2), Some(Object::Ref(id(7))));
    assert_eq!(common::residual(&output), Vec::<String>::new());
}

#[test]
fn shared_annots_array_with_direct_dict_has_own_text() {
    // R9: one `/Annots` array in two pages not to flatten with a direct dictionary — its own text.
    let objects = shared(OPAQUE, "/F 4 /CA 0.5 /AP << /N 10 0 R >>");
    let error = refused(&objects, &params());
    assert_eq!(error.code, error::NOT_READY);
    assert!(
        error.text.contains("one /Annots array on two pages"),
        "{error}"
    );
}

/// Widget `name` (`/F flags`, view 7 on one page, `view` on two) with extra keys `rest`.
fn widget(name: &str, flags: u32, view: u32, rest: &str) -> Vec<u8> {
    format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T ({name}) /Rect [10 10 30 30] /F {flags} \
         /AP << /N {view} 0 R >> {rest} >>"
    )
    .into_bytes()
}

/// Value of `key` of the catalog.
fn catalog_key(doc: &Document, key: &str) -> Option<Object> {
    doc.catalog().get(key.as_bytes()).cloned()
}

/// Value of `key` of dictionary object `num`.
fn key_of(doc: &Document, num: u32, key: &str) -> Option<Object> {
    match &doc.get(id(num)).expect("read").expect("object").body {
        ifpdf_model::Body::Object(Object::Dict(dict)) => dict.get(key.as_bytes()).cloned(),
        other => panic!("object {num}: {other:?}"),
    }
}

#[test]
fn drawn_widget_leaves_with_its_field() {
    // P4, D7: painted widgets go into the raster and leave `/Annots` and the field tree; `/Fields`
    // is emptied, so `/AcroForm` leaves the catalog (gs, `measurements.md` §3, case `widget`).
    let objects = doc(
        "/AcroForm << /Fields [6 0 R 8 0 R] >>",
        "",
        "/Annots [6 0 R 8 0 R]",
        PAINT,
        vec![widget("a", 4, 7, ""), view(), widget("b", 4, 7, "")],
    );
    let (report, output) = flattened_with(&objects, &render(), &[1]);
    assert_eq!(
        report.pages[0].rendered_annotations,
        vec![at(0, Some(6)), at(1, Some(8))]
    );
    assert_eq!(annots(&output, 1), None);
    assert_eq!(catalog_key(&output, "AcroForm"), None);
    assert_eq!(report.fields, vec![id(6), id(8)]);
    assert!(report.acroform_removed);
    assert_eq!(codes(&report, error::FORM), 1);
    assert_eq!(codes(&report, error::NEED_APPEARANCES), 0);
    // A widget not painted (`/F 0`) stays, and so does its field.
    let objects = doc(
        "/AcroForm << /Fields [6 0 R] >>",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![widget("a", 0, 7, ""), view()],
    );
    let (report, output) = flattened(&objects, &render());
    assert_eq!(annots(&output, 1), refs(&[6]));
    assert_eq!(
        catalog_key(&output, "AcroForm"),
        catalog_key(&open(&objects), "AcroForm")
    );
    assert!(report.fields.is_empty());
    assert_eq!(codes(&report, error::FORM), 0);
}

/// Two pages 100×100: catalog 1 (`catalog` — extra keys), tree 2; page 3 (`/Annots
/// first`, content 4 `PAINT`, `/G` 5 transparent: flattened); page 6 (`/Annots second`,
/// content 7 `OPAQUE`: not flattened unless `swap`); view 8; `rest` from 9.
fn two(catalog: &str, first: &str, second: &str, swap: bool, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let (one, other) = if swap {
        (OPAQUE, PAINT)
    } else {
        (PAINT, OPAQUE)
    };
    let page = |annots: &str, content: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {content} 0 R \
             /Resources << /ExtGState << /G 5 0 R >> >> /Annots {annots} >>"
        )
        .into_bytes()
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>"),
        page(first, 4),
        stream_object(one.as_bytes(), ""),
        obj(ALPHA),
        page(second, 7),
        stream_object(other.as_bytes(), ""),
        view(),
    ];
    objects.extend(rest);
    objects
}

#[test]
fn field_of_page_not_flattened_stays() {
    // Field `a` (9) on the flattened page leaves `/Fields`, field `b` (10) of page 2 stays
    // with `/AcroForm`.
    let objects = two(
        "/AcroForm << /Fields [9 0 R 10 0 R] /DA (/Helv 0 Tf 0 g) >>",
        "[9 0 R]",
        "[10 0 R]",
        false,
        vec![widget("a", 4, 8, ""), widget("b", 4, 8, "")],
    );
    let (report, output) = flattened_with(&objects, &render(), &[1]);
    assert_eq!(report.pages.len(), 1);
    assert_eq!(report.fields, vec![id(9)]);
    assert!(!report.acroform_removed);
    assert_eq!(annots(&output, 1), None);
    assert_eq!(annots(&output, 2), refs(&[10]));
    let form = catalog_key(&output, "AcroForm").expect("/AcroForm stays");
    let form = form.as_dict().expect("dict");
    assert_eq!(form.get(b"Fields"), refs(&[10]).as_ref());
    assert_eq!(
        form.get(b"DA"),
        Some(&Object::Str(b"/Helv 0 Tf 0 g".to_vec()))
    );
    assert_eq!(codes(&report, error::FORM), 1);
}

#[test]
fn terminal_field_keeps_its_widget_on_other_page() {
    // Field 9 `/Kids [10 11]`: widget 10 on the flattened page leaves, widget 11 of page 2
    // stays with the field.
    let objects = two(
        "/AcroForm << /Fields [9 0 R] >>",
        "[10 0 R]",
        "[11 0 R]",
        false,
        vec![
            obj("<< /FT /Tx /T (t) /Kids [10 0 R 11 0 R] >>"),
            widget("k1", 4, 8, "/Parent 9 0 R"),
            widget("k2", 4, 8, "/Parent 9 0 R"),
        ],
    );
    let (report, output) = flattened_with(&objects, &render(), &[9]);
    assert_eq!(report.fields, vec![id(10)]);
    assert!(!report.acroform_removed);
    assert_eq!(key_of(&output, 9, "Kids"), refs(&[11]));
    assert_eq!(annots(&output, 2), refs(&[11]));
    assert_eq!(
        catalog_key(&output, "AcroForm"),
        catalog_key(&open(&objects), "AcroForm")
    );
}

#[test]
fn need_appearances_with_painted_widget_is_reported() {
    let objects = doc(
        "/AcroForm << /Fields [6 0 R] /NeedAppearances true >>",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![widget("a", 4, 7, ""), view()],
    );
    let (report, _) = flattened_with(&objects, &render(), &[1]);
    assert_eq!(codes(&report, error::NEED_APPEARANCES), 1);
    let warning = report
        .warnings
        .iter()
        .find(|w| w.code == error::NEED_APPEARANCES)
        .expect("warning");
    assert_eq!(warning.page, None);
}

#[test]
fn widget_with_kids_is_not_ready() {
    // Widget 9 of page 2 (flattened) is also a parent (`/Kids [10]`): `annots.widget_kids`
    // of `unlink` — `flatten.not_ready` on page 2 (from 0: 1), object 9; document unchanged.
    let objects = two(
        "/AcroForm << /Fields [9 0 R] >>",
        "[]",
        "[9 0 R]",
        true,
        vec![
            widget("p", 4, 8, "/Kids [10 0 R]"),
            obj("<< /Type /Annot /Subtype /Widget /Parent 9 0 R /Rect [0 0 1 1] >>"),
        ],
    );
    let error = refused(&objects, &render());
    assert_eq!(error.code, error::NOT_READY, "{error}");
    assert_eq!(error.object, Some(id(9)));
    assert_eq!(error.pages.first().map(|(page, _)| *page), Some(1));
    assert!(error.text.starts_with("annots.widget_kids: "), "{error}");
}

#[test]
fn keep_leaves_painted_widget_and_field() {
    // `Keep`: an opaque painted widget of a flattened page stays, its field too.
    let objects = doc(
        "/AcroForm << /Fields [6 0 R] >>",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![widget("a", 4, 7, ""), view()],
    );
    let (report, output) = flattened(&objects, &params());
    assert_eq!(annots(&output, 1), refs(&[6]));
    assert_eq!(
        catalog_key(&output, "AcroForm"),
        catalog_key(&open(&objects), "AcroForm")
    );
    assert!(report.fields.is_empty());
    assert!(!report.acroform_removed);
    assert_eq!(codes(&report, error::FORM), 0);
}

#[test]
fn forced_page_drops_printed_annotation() {
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R]",
        OPAQUE,
        vec![square("10 10 30 30", "/F 4 /AP << /N 7 0 R >>"), view()],
    );
    let mut flatten = render();
    flatten.force = vec![0];
    let (report, _) = flattened(&objects, &flatten);
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(6))]);
}

/// Separation `name` with alternate DeviceCMYK.
fn separation(name: &str) -> String {
    format!(
        "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [0 0.6 1 0] /N 1 >>]"
    )
}

#[test]
fn spot_only_in_annotation_view_is_a_channel() {
    // The census — with annotations (R1): the appearance's spot colourant is a DeviceN channel; no
    // capacity — `flatten.spots` before the render.
    let spot_view = stream_object(
        b"/S cs 1 scn 0 0 20 20 re f",
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Resources << /ColorSpace << /S {} \
             >> >>",
            separation("Spot")
        ),
    );
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![square("10 10 30 30", "/F 4 /AP << /N 7 0 R >>"), spot_view],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(report.pages[0].spots, vec![Name::new("Spot")]);
    let mut flatten = render();
    flatten.max_channels = 4;
    assert_eq!(refused(&objects, &flatten).code, error::SPOTS);
    // The refusal is by the census before the render: the render would refuse with its own code on
    // a `Link` without an appearance (R4), the census without annotations would miss the spot
    // colourant.
    let mut objects = objects;
    objects[2] = String::from_utf8(objects[2].clone())
        .expect("utf-8")
        .replace("/Annots [6 0 R]", "/Annots [6 0 R 8 0 R]")
        .into_bytes();
    objects.push(obj(
        "<< /Type /Annot /Subtype /Link /Rect [60 60 90 90] /F 4 >>",
    ));
    assert_eq!(refused(&objects, &flatten).code, error::SPOTS);
}

#[test]
fn unavailable_spots_go_through_alternate() {
    // [S] with spot colourants S and T: channels CMYK and T, (a) — against the source with [S]; a
    // colourant of the list that is not on the page (U) does not get into the report; the page 2
    // not to flatten with S — byte for byte (`flattened`).
    let colors = format!(
        "/ColorSpace << /S {} /T {} >>",
        separation("S"),
        separation("T")
    );
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>"),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /ExtGState << /G 5 0 R >> {colors} >> >>"
        )
        .into_bytes(),
        stream_object(
            b"/S cs 1 scn 0 0 50 50 re f /G gs /T cs 1 scn 30 30 50 50 re f",
            "",
        ),
        obj(ALPHA),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 7 0 R \
             /Resources << {colors} >> >>"
        )
        .into_bytes(),
        stream_object(b"/S cs 1 scn 0 0 50 50 re f", ""),
    ];
    let mut flatten = params();
    flatten.unavailable = vec![Name::new("U"), Name::new("S"), Name::new("S")];
    let (report, _) = flattened(&objects, &flatten);
    assert_eq!(report.pages.len(), 1);
    assert_eq!(report.pages[0].spots, vec![Name::new("T")]);
    assert_eq!(report.pages[0].unavailable, vec![Name::new("S")]);
}

#[test]
fn unavailable_spots_are_not_counted() {
    // 5 spot colourants, 2 in the list, `max_channels` 7 — a DeviceN of 7 channels; without the
    // list — `flatten.spots`.
    let names = ["A", "B", "C", "D", "E"];
    let colors: String = names
        .iter()
        .map(|name| format!("/{name} {} ", separation(name)))
        .collect();
    let content: String = names
        .iter()
        .enumerate()
        .map(|(i, name)| format!("/{name} cs 1 scn {} 0 10 100 re f ", i * 10))
        .collect();
    let objects = doc(
        "",
        &format!("/ColorSpace << {colors} >>"),
        "",
        &format!("{content} /G gs 0 0 0 1 k 60 60 20 20 re f"),
        Vec::new(),
    );
    let mut flatten = params();
    flatten.max_channels = 7;
    assert_eq!(refused(&objects, &flatten).code, error::SPOTS);
    flatten.unavailable = vec![Name::new("B"), Name::new("D")];
    let (report, _) = flattened(&objects, &flatten);
    assert_eq!(
        report.pages[0].spots,
        vec![Name::new("A"), Name::new("C"), Name::new("E")]
    );
    assert_eq!(report.pages[0].unavailable.len(), 2);
}

/// A page with layers: `/a` is off, `/b` is on (OCG 6 and 7); `rest` — from 8.
fn layered(content: &str, page: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut objects = vec![
        obj("<< /Type /OCG /Name (a) >>"),
        obj("<< /Type /OCG /Name (b) >>"),
    ];
    objects.extend(rest);
    doc(
        "/OCProperties << /OCGs [6 0 R 7 0 R] /D << /OFF [6 0 R] /ON [7 0 R] >> >>",
        "/Properties << /a 6 0 R /b 7 0 R >>",
        page,
        content,
        objects,
    )
}

#[test]
fn layers_on_flattened_page_are_reported() {
    // R6: `/OFF` — `flatten.layers`, it is not in the raster (by (a)); only `/ON` — too; without
    // `/OC` — no. `/OCProperties` is not touched (`flattened`: the catalog is not changed).
    for (content, expected) in [
        (
            format!("{PAINT} /OC /a BDC 0 0 1 0 k 60 60 20 20 re f EMC"),
            1,
        ),
        (
            format!("{PAINT} /OC /b BDC 0 0 1 0 k 60 60 20 20 re f EMC"),
            1,
        ),
        (PAINT.to_string(), 0),
    ] {
        for ppi in [72, 150] {
            let (report, _) = flattened(&layered(&content, "", Vec::new()), &render_at(ppi));
            assert_eq!(
                codes(&report, error::LAYERS),
                expected,
                "{content}, {ppi} ppi"
            );
        }
    }
    // `Keep`: a layer in the content — `flatten.layers`; a layer only in an annotation appearance —
    // no (the appearance is not in the raster), with `Render` — yes.
    let content = format!("{PAINT} /OC /b BDC 0 0 1 0 k 60 60 20 20 re f EMC");
    let (report, _) = flattened(&layered(&content, "", Vec::new()), &params());
    assert_eq!(codes(&report, error::LAYERS), 1);
    let layered_view = stream_object(
        b"/OC /b BDC 0 0 1 0 k 0 0 20 20 re f EMC",
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
         /Resources << /Properties << /b 7 0 R >> >>",
    );
    let objects = layered(
        PAINT,
        "/Annots [8 0 R]",
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 9 0 R >>"),
            layered_view,
        ],
    );
    let (report, _) = flattened(&objects, &params());
    assert_eq!(codes(&report, error::LAYERS), 0, "Keep");
    let (report, _) = flattened(&objects, &render());
    assert_eq!(codes(&report, error::LAYERS), 1, "Render");
    // A drawn annotation with `/OC` of the dictionary on an enabled layer: with `Render` — yes
    // (diff review of P2, item 3).
    let objects = layered(
        PAINT,
        "/Annots [8 0 R]",
        vec![
            square("10 10 30 30", "/F 4 /OC 7 0 R /AP << /N 9 0 R >>"),
            view(),
        ],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(8))]);
    assert_eq!(codes(&report, error::LAYERS), 1, "/OC of the dictionary");
}

#[test]
fn hidden_transparency_in_kept_view_is_reported() {
    // Diff review of P2, item 1. `Keep`, a flattened page: in the appearance of a kept drawn `/F 4`
    // a transparent piece is hidden by a layer — the appearance is neutralized, one
    // `flatten.layers` (P1a). `Render`: the annotation is removed, no neutralization, one
    // `flatten.layers` (R6).
    let hidden_view = stream_object(
        b"/OC /a BDC /H gs 0 0 1 0 k 0 0 20 20 re f EMC",
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
         /Resources << /Properties << /a 6 0 R >> /ExtGState << /H << /ca 0.5 >> >> >>",
    );
    let objects = layered(
        PAINT,
        "/Annots [8 0 R]",
        vec![
            square("10 10 30 30", "/F 4 /AP << /N 9 0 R >>"),
            hidden_view,
        ],
    );
    let (report, output) = flattened(&objects, &params());
    assert!(
        report
            .neutralized
            .iter()
            .any(|(holder, _)| *holder == id(9))
    );
    assert_eq!(codes(&report, error::LAYERS), 1, "Keep");
    assert_eq!(annots(&output, 1), refs(&[8]));
    let (report, output) = flattened(&objects, &render());
    assert!(report.neutralized.is_empty());
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(8))]);
    assert_eq!(codes(&report, error::LAYERS), 1, "Render");
    assert_eq!(annots(&output, 1), None);
}

#[test]
fn structure_on_flattened_page_is_reported() {
    // R7: tagged — `flatten.structure`, the tree is not touched (`flattened`: objects 6, 7 and the
    // catalog are not changed), the page's `/StructParents` is in place.
    let objects = doc(
        "/StructTreeRoot 6 0 R /MarkInfo << /Marked true >>",
        "",
        "/StructParents 0",
        &format!("/P << /MCID 0 >> BDC {PAINT} EMC"),
        vec![
            obj("<< /Type /StructTreeRoot /K 7 0 R /ParentTree << /Nums [0 [7 0 R]] >> >>"),
            obj("<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K 0 >>"),
        ],
    );
    let (report, output) = flattened(&objects, &render());
    assert_eq!(codes(&report, error::STRUCTURE), 1);
    let page = output.page(1).expect("page").expect("is readable");
    assert_eq!(page.dict().get(b"StructParents"), Some(&Object::Int(0)));
    // An image with `/StructParent` on a page without `/StructParents`.
    let image = stream_object(
        &[0, 0, 0, 255],
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /StructParent 0",
    );
    let objects = doc(
        "",
        "/XObject << /Im 6 0 R >>",
        "",
        &format!("{PAINT} q 20 0 0 20 60 60 cm /Im Do Q"),
        vec![image],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(codes(&report, error::STRUCTURE), 1);
    // A drawn annotation with `/StructParent` on a page without `/StructParents`: with `Render`
    // removed — yes, with `Keep` stayed — no (diff review of P2, item 3).
    let objects = doc(
        "",
        "",
        "/Annots [6 0 R]",
        PAINT,
        vec![
            square("10 10 30 30", "/F 4 /StructParent 0 /AP << /N 7 0 R >>"),
            view(),
        ],
    );
    let (report, _) = flattened(&objects, &render());
    assert_eq!(report.pages[0].rendered_annotations, vec![at(0, Some(6))]);
    assert_eq!(codes(&report, error::STRUCTURE), 1, "Render");
    let (report, _) = flattened(&objects, &params());
    assert_eq!(codes(&report, error::STRUCTURE), 0, "Keep");
    // Untagged — no.
    let (report, _) = flattened(&doc("", "", "", PAINT, Vec::new()), &render());
    assert_eq!(codes(&report, error::STRUCTURE), 0);
}

#[test]
fn broken_annots_is_an_error() {
    // Principle 7: `/Annots` not an array on a page to flatten with `Render` — not a panic.
    let objects = doc("", "", "/Annots 6 0 R", PAINT, vec![obj("(not an array)")]);
    let mut doc = open(&objects);
    let result = ifpdf_flatten::flatten(&mut doc, &render(), &common::limits());
    let error = result.expect_err("a broken /Annots is an error");
    assert!(changed(&doc).is_empty(), "{error}");
}
