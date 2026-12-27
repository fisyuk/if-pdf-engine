//! Annotations on a page not to flatten (T2, T10, T15): appearance streams that the renderer
//! does not draw are judged by the presence of keys; a not-drawn transparent one is removed,
//! except Widget, Popup and one hidden by a layer; the kept ones are neutralized.
//!
mod common;

use common::{form, id, limits, neutralized, obj, open, params, plates, refused, single};
use ifpdf_flatten::{AnnotRef, Annotations, Flatten, Report, detect, error, flatten};
use ifpdf_model::{Body, Document, Object};

fn transparent_form() -> Vec<u8> {
    form(
        "<< /ExtGState << /G 8 0 R >> >>",
        "/G gs 0 0 0 1 k 0 0 40 40 re f",
    )
}

fn opaque_form() -> Vec<u8> {
    form("<< >>", "0 0 0 1 k 0 0 40 40 re f")
}

fn alpha() -> Vec<u8> {
    obj("<< /Type /ExtGState /ca 0.5 >>")
}

fn codes(report: &Report) -> Vec<&'static str> {
    report.warnings.iter().map(|w| w.code).collect()
}

/// `/Annots` of the first output page.
fn annots(doc: &Document) -> Option<Vec<Object>> {
    let page = doc.page(1).expect("page").expect("the page is readable");
    match page.dict().get(b"Annots")? {
        Object::Array(items) => Some(items.clone()),
        Object::Ref(target) => match &doc.get(*target).expect("reading")?.body {
            Body::Object(Object::Array(items)) => Some(items.clone()),
            _ => None,
        },
        _ => None,
    }
}

fn refs(ids: &[u32]) -> Option<Vec<Object>> {
    Some(ids.iter().map(|num| Object::Ref(id(*num))).collect())
}

fn keys(report: &Report) -> Vec<(u32, String)> {
    report
        .neutralized
        .iter()
        .map(|(holder, key)| {
            (
                holder.num,
                String::from_utf8_lossy(key.as_bytes()).into_owned(),
            )
        })
        .collect()
}

#[test]
fn transparent_down_view_is_neutralized_with_warning() {
    // Q.2: all appearance streams; the renderer does not draw `/D` — by presence (T10),
    // neutralized.
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 \
                 /AP << /N 6 0 R /D 7 0 R >> >>"),
            opaque_form(),
            transparent_form(),
            alpha(),
        ],
    );
    let detection = detect(&open(&objects), 0, &limits()).expect("detection");
    assert!(!detection.transparent());
    let annotation = &detection.annotations[0];
    assert!(annotation.drawn && !annotation.drawn_transparent);
    assert_eq!(annotation.other_transparent, vec![id(7)]);
    let (report, output) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(8, "ca".to_string())]);
    assert_eq!(codes(&report), vec![error::ANNOTATION_VIEW]);
    assert_eq!(annots(&output), refs(&[5]));
}

#[test]
fn unprinted_transparent_annotation_is_dropped_with_its_popup() {
    // T10: a not-drawn one with a transparent appearance is removed; a popup — together with it
    // (`remove_annotation`); the others stay.
    let objects = single(
        "",
        "/Annots [5 0 R 9 0 R 10 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /Popup 10 0 R \
                 /AP << /N 6 0 R >> >>",
            ),
            transparent_form(),
            opaque_form(),
            alpha(),
            obj("<< /Type /Annot /Subtype /Square /Rect [60 60 90 90] /F 4 /AP << /N 7 0 R >> >>"),
            obj("<< /Type /Annot /Subtype /Popup /Rect [60 10 90 40] /Parent 5 0 R >>"),
        ],
    );
    let (report, output) = neutralized(&objects);
    assert_eq!(
        report.dropped_annotations,
        vec![
            AnnotRef {
                page: 0,
                index: 0,
                id: Some(id(5))
            },
            AnnotRef {
                page: 0,
                index: 2,
                id: Some(id(10))
            },
        ]
    );
    assert_eq!(
        codes(&report),
        vec![error::ANNOTATION_DROPPED, error::ANNOTATION_DROPPED]
    );
    // A popup has its own text (its appearance is not transparent).
    let texts: Vec<&str> = report.warnings.iter().map(|w| w.text.as_str()).collect();
    assert!(texts[0].contains("appearance is transparent"), "{texts:?}");
    assert!(
        texts[1].contains("popup annotation 2")
            && texts[1].contains("markup 0")
            && !texts[1].contains("appearance is transparent"),
        "{texts:?}"
    );
    assert!(report.neutralized.is_empty(), "{:?}", report.neutralized);
    assert_eq!(annots(&output), refs(&[9]));
}

#[test]
fn unprinted_direct_annotation_is_dropped() {
    let objects = single(
        "",
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 \
         /AP << /N 5 0 R >> >> 7 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            form(
                "<< /ExtGState << /G 6 0 R >> >>",
                "/G gs 0 0 0 1 k 0 0 40 40 re f",
            ),
            alpha(),
            obj("<< /Type /Annot /Subtype /Square /Rect [60 60 90 90] /F 4 /AP << /N 8 0 R >> >>"),
            opaque_form(),
        ],
    );
    let (report, output) = neutralized(&objects);
    assert_eq!(
        report.dropped_annotations,
        vec![AnnotRef {
            page: 0,
            index: 0,
            id: None
        }]
    );
    assert_eq!(codes(&report), vec![error::ANNOTATION_DROPPED]);
    assert_eq!(annots(&output), refs(&[7]));
}

#[test]
fn unprinted_widget_and_popup_stay_neutralized() {
    // T10: Widget (an `/AcroForm` field) and Popup (`/Popup` of the parent) are not removed, their
    // appearance is neutralized; `/AcroForm /DR` — too.
    let objects = single(
        "/AcroForm << /Fields [5 0 R] /DR << /ExtGState << /D 9 0 R >> >> >>",
        "/Annots [5 0 R 7 0 R 10 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "<< /Type /Annot /Subtype /Widget /FT /Btn /T (f) /Rect [10 10 50 50] /F 0 \
                 /P 3 0 R /AP << /N 6 0 R >> >>",
            ),
            transparent_form(),
            obj(
                "<< /Type /Annot /Subtype /Text /Rect [60 60 80 80] /F 4 /Popup 10 0 R \
                 /AP << /N 11 0 R >> >>",
            ),
            alpha(),
            obj("<< /Type /ExtGState /CA 0.5 >>"),
            obj(
                "<< /Type /Annot /Subtype /Popup /Rect [60 10 90 40] /F 0 /Parent 7 0 R \
                 /AP << /N 6 0 R >> >>",
            ),
            opaque_form(),
        ],
    );
    let (report, output) = neutralized(&objects);
    assert!(report.dropped_annotations.is_empty());
    assert_eq!(
        keys(&report),
        vec![(8, "ca".to_string()), (9, "CA".to_string())]
    );
    assert_eq!(
        codes(&report),
        vec![error::ANNOTATION_VIEW, error::ANNOTATION_VIEW]
    );
    assert_eq!(annots(&output), refs(&[5, 7, 10]));
}

#[test]
fn annotation_hidden_by_layer_stays_neutralized() {
    // T15: a printed one, hidden by a switched-off layer `/OC`, stays; the appearance is
    // neutralized.
    let objects = single(
        "/OCProperties << /OCGs [9 0 R] /D << /OFF [9 0 R] >> >>",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /OC 9 0 R \
                 /AP << /N 6 0 R >> >>",
            ),
            transparent_form(),
            obj("<< >>"),
            alpha(),
            obj("<< /Type /OCG /Name (L) >>"),
        ],
    );
    let detection = detect(&open(&objects), 0, &limits()).expect("detection");
    let annotation = &detection.annotations[0];
    assert!(!annotation.drawn && annotation.layer_hidden);
    assert_eq!(annotation.other_transparent, vec![id(6)]);
    let (report, output) = neutralized(&objects);
    assert!(report.dropped_annotations.is_empty());
    assert_eq!(keys(&report), vec![(8, "ca".to_string())]);
    assert_eq!(codes(&report), vec![error::LAYERS]);
    assert_eq!(annots(&output), refs(&[5]));
}

#[test]
fn unused_state_in_kept_view_is_neutralized() {
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /AP << /N 6 0 R >> >>"),
            form(
                "<< /ExtGState << /G 7 0 R >> >>",
                "0 0 0 1 k 0 0 40 40 re f",
            ),
            alpha(),
        ],
    );
    let (report, _) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(7, "ca".to_string())]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn annotation_without_view_keys_warn() {
    // T2: keys of an annotation dictionary without an appearance — neutralized with
    // `flatten.annotation_view`. Not printed: an appearance without `/AP` is not yet built by the
    // renderer (R11+), (a′) cannot be checked otherwise.
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![obj(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 0 /CA 0.5 /BM /Multiply >>",
        )],
    );
    let (report, _) = neutralized(&objects);
    assert_eq!(
        keys(&report),
        vec![(5, "BM".to_string()), (5, "CA".to_string())]
    );
    assert_eq!(codes(&report), vec![error::ANNOTATION_VIEW]);
}

#[test]
fn direct_annotation_is_neutralized_in_its_holder() {
    // A direct dictionary in `/Annots` is edited in the holder — the page dictionary.
    let objects = single(
        "",
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA 0.5 \
         /AP << /N 5 0 R >> >>]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![opaque_form()],
    );
    let (report, output) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(3, "CA".to_string())]);
    let Some(items) = annots(&output) else {
        panic!("/Annots");
    };
    let Some(Object::Dict(dict)) = items.first() else {
        panic!("direct dictionary");
    };
    assert_eq!(dict.get(b"CA"), Some(&Object::Int(1)));
}

#[test]
fn direct_annotation_in_rewritten_indirect_annots_is_held_by_page() {
    // Removal rewrites an indirect `/Annots` into a direct array in the page dictionary (as
    // `remove_annotation`) — the edit of a direct annotation dictionary lands there, the holder
    // in `neutralized` is the page, not the cut-off array.
    let objects = single(
        "",
        "/Annots 5 0 R",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "[<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA 0.5 \
                 /AP << /N 6 0 R >> >> 7 0 R]",
            ),
            opaque_form(),
            obj("<< /Type /Annot /Subtype /Square /Rect [60 60 90 90] /F 0 /AP << /N 8 0 R >> >>"),
            form(
                "<< /ExtGState << /G 9 0 R >> >>",
                "/G gs 0 0 0 1 k 0 0 40 40 re f",
            ),
            alpha(),
        ],
    );
    let (report, output) = neutralized(&objects);
    assert_eq!(keys(&report), vec![(3, "CA".to_string())]);
    assert_eq!(
        report.dropped_annotations,
        vec![AnnotRef {
            page: 0,
            index: 1,
            id: Some(id(7))
        }]
    );
    let page = output.page(1).expect("page").expect("the page is readable");
    let Some(Object::Array(items)) = page.dict().get(b"Annots") else {
        panic!("direct /Annots");
    };
    let [Object::Dict(dict)] = items.as_slice() else {
        panic!("one direct annotation: {items:?}");
    };
    assert_eq!(dict.get(b"CA"), Some(&Object::Int(1)));
    assert!(
        output.get(id(5)).expect("reading").is_none(),
        "the array is cut"
    );
}

/// At `Render` a view the engine draws is painted into the raster and its annotation leaves, as
/// with an appearance stream. A transparent page with a `Link` border: the output has no `/Annots`
/// entry and its render is that of the input. So is the same page with a text field whose value is
/// on its parent alone. With a `/Pattern` space in the `/DA`, which the render cannot show, the
/// page stays refused. Catches the drawing painted and left in `/Annots`, so that a viewer draws it
/// twice, a drawing lost with its annotation, and a field gone without a word.
///
#[test]
fn drawn_view_without_appearance_goes_to_the_raster() {
    let render = Flatten {
        annotations: Annotations::Render,
        ..params()
    };
    let page = |annotation: &str, more: Vec<Vec<u8>>| {
        let mut rest = vec![alpha(), obj(annotation)];
        rest.extend(more);
        single(
            "",
            "/Resources << /ExtGState << /G 5 0 R >> >> /Annots [6 0 R]",
            "/G gs 0.4 0 0 0 k 10 10 20 20 re f",
            rest,
        )
    };
    let link = "<< /Type /Annot /Subtype /Link /Rect [40 40 80 80] /F 4 /C [1 0 0] \
                /Border [0 0 4] >>";
    let field = "<< /Type /Annot /Subtype /Widget /Rect [40 40 80 80] /F 4 /Parent 7 0 R >>";
    let parent = |keys: &str| {
        obj(&format!(
            "<< /FT /Tx /T (f) /V (Abc) /Kids [6 0 R] {keys} >>"
        ))
    };
    let hidden = link.replace("/F 4", "/F 2");
    let bare = plates(&open(&page(&hidden, Vec::new())));
    for (annotation, more) in [(link, Vec::new()), (field, vec![parent("")])] {
        let mut document = open(&page(annotation, more));
        let before = plates(&document);
        assert_ne!(before, bare, "{annotation}: the render shows it");
        let report = flatten(&mut document, &render, &limits()).expect("the page is flattened");
        assert_eq!(report.pages[0].rendered_annotations.len(), 1);
        let output = common::saved(&document);
        assert_eq!(annots(&output).unwrap_or_default(), Vec::new());
        common::same_plates(&before, &plates(&output));
    }

    let pattern = parent("/DA (/Pattern cs /Helv 10 Tf)");
    assert_eq!(
        refused(&page(field, vec![pattern]), &render).code,
        error::RENDER
    );
}

/// The `/BM` of an annotation is transparency of the page, on a stream that has none (PDF 1.7) and
/// on a drawing of a direct annotation without `/AP`: the picture goes to the raster, and no mode
/// is left. Catches the detector reading the paints alone, whose mode is Normal inside the group.
#[test]
fn blend_mode_of_an_annotation_goes_to_the_raster() {
    let render = Flatten {
        annotations: Annotations::Render,
        ..params()
    };
    let square = "/Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4";
    for (keys, more) in [
        ("/AP << /N 5 0 R >>", vec![opaque_form()]),
        ("/C [1 0 0] /BS << /W 8 >>", Vec::new()),
    ] {
        let page = |mode: &str| {
            single(
                "",
                &format!("/Annots [<< {square} {keys} {mode} >>]"),
                "0.4 0 0 0 k 10 10 60 60 re f",
                more.clone(),
            )
        };
        let mut document = open(&page("/BM /Multiply"));
        let before = plates(&document);
        assert_ne!(before, plates(&open(&page(""))), "{keys}: the mode shows");
        let report = flatten(&mut document, &render, &limits()).expect("the page is flattened");
        assert_eq!(report.pages[0].rendered_annotations.len(), 1, "{keys}");
        let output = common::saved(&document);
        assert_eq!(annots(&output).unwrap_or_default(), Vec::new(), "{keys}");
        common::same_plates(&before, &plates(&output));
    }
}
