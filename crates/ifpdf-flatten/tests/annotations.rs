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

/// An appearance that stays on a flattened page draws the names it takes from the page (ISO
/// 32000-2, 7.8.3, 9.6.4): each is in the resources of the output page and names the same object.
/// Catches a category read by one reference, an own `/Resources` that is null, undefined or a loop
/// taken for one, and the names of the appearance stream alone; in the last two cases names that
/// nothing looks up there, and transparency that comes with a name.
#[test]
fn kept_appearance_finds_the_names_of_the_page() {
    const X: &str = "/XObject << /X 8 0 R >>";
    let render = Flatten {
        annotations: Annotations::Render,
        ..params()
    };
    let bare = |own: &str, content: &str| {
        let keys = format!("/Type /XObject /Subtype /Form /BBox [0 0 40 40] {own}");
        ifpdf_cos::testing::stream_object(content.as_bytes(), &keys)
    };
    let font = || {
        vec![
            obj(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] \
                 /FirstChar 97 /LastChar 97 /Widths [1] /Encoding << /Differences [97 /a] >> \
                 /CharProcs << /a 10 0 R >> >>",
            ),
            ifpdf_cos::testing::stream_object(b"1 0 d0 /X Do", ""),
        ]
    };
    let nested = "/Resources << /XObject << /F 9 0 R >> >>";
    type Case<'c> = (
        &'c str,
        &'c str,
        &'c str,
        &'c str,
        Vec<Vec<u8>>,
        &'c [(&'c str, u32)],
    );
    let cases: [Case<'_>; 11] = [
        ("direct", X, "", "/X Do", vec![], &[("X", 8)]),
        (
            "two references",
            "/XObject 9 0 R",
            "",
            "/X Do",
            vec![obj("10 0 R"), obj("<< /X 8 0 R >>")],
            &[("X", 8)],
        ),
        ("null", X, "/Resources null", "/X Do", vec![], &[("X", 8)]),
        (
            "undefined",
            X,
            "/Resources 99 0 R",
            "/X Do",
            vec![],
            &[("X", 8)],
        ),
        (
            "a loop",
            X,
            "/Resources 9 0 R",
            "/X Do",
            vec![obj("10 0 R"), obj("9 0 R")],
            &[("X", 8)],
        ),
        (
            "a form",
            X,
            nested,
            "/F Do",
            vec![bare("", "/X Do")],
            &[("X", 8)],
        ),
        (
            "a form that calls itself",
            "/XObject << /X 8 0 R /S 9 0 R >>",
            nested,
            "/F Do",
            vec![bare("", "/X Do /S Do")],
            &[("X", 8), ("S", 9)],
        ),
        (
            "a glyph",
            X,
            "/Resources << /Font << /T 9 0 R >> >>",
            "BT /T 10 Tf (a) Tj ET",
            font(),
            &[("X", 8)],
        ),
        (
            "a glyph, the font set by gs",
            X,
            "/Resources << /ExtGState << /E << /Font [9 0 R 10] >> >> >>",
            "/E gs BT (a) Tj ET",
            font(),
            &[("X", 8)],
        ),
        (
            "own resources at every depth",
            X,
            nested,
            "/F Do",
            vec![bare("/Resources << /XObject << /X 8 0 R >> >>", "/X Do")],
            &[],
        ),
        (
            "a transparent form of the page",
            "/XObject << /X 10 0 R >>",
            nested,
            "/F Do",
            vec![
                bare("", "/X Do"),
                form("<< /ExtGState << /G 11 0 R >> >>", "/G gs 0 0 9 9 re f"),
                alpha(),
            ],
            &[("X", 10)],
        ),
    ];
    for (case, page, own, content, more, expected) in cases {
        let mut rest = vec![
            alpha(),
            obj("<< /Type /Annot /Subtype /Square /Rect [40 40 80 80] /F 0 /AP << /N 7 0 R >> >>"),
            bare(own, content),
            opaque_form(),
        ];
        rest.extend(more);
        let objects = single(
            "",
            &format!("/Resources << /ExtGState << /G 5 0 R >> {page} >> /Annots [6 0 R]"),
            "/G gs 0.4 0 0 0 k 10 10 20 20 re f",
            rest,
        );
        let mut document = open(&objects);
        let report = flatten(&mut document, &render, &limits()).expect("the page is flattened");
        let output = common::saved(&document);
        assert_eq!(annots(&output), refs(&[6]), "{case}: the annotation stays");
        let page = output.page(1).expect("page").expect("the page is readable");
        let resources = page.resources().dict().clone();
        let Some(Object::Dict(forms)) = resources.get(b"XObject") else {
            panic!("{case}: {resources:?}");
        };
        let mut found: Vec<(&[u8], &Object)> =
            forms.iter().map(|(n, o)| (n.as_bytes(), o)).collect();
        found.retain(|(_, object)| **object != Object::Ref(report.images[0]));
        let named = |(name, num): &(&'static str, u32)| (name.as_bytes(), Object::Ref(id(*num)));
        let expected: Vec<(&[u8], Object)> = expected.iter().map(named).collect();
        let found: Vec<(&[u8], Object)> = found.into_iter().map(|(n, o)| (n, o.clone())).collect();
        assert_eq!(found, expected, "{case}");
        assert_eq!(resources.len(), 1, "{case}: {resources:?}");
        assert_eq!(common::residual(&output), Vec::<String>::new(), "{case}");
    }
}

/// A document of transparent pages with the resources `pages`, each with the same kept annotations,
/// one for each of `streams`, the bodies of their appearances.
fn kept_on_pages(pages: &[&str], streams: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let first = 6 + u32::try_from(pages.len()).expect("few pages");
    let many = u32::try_from(streams.len()).expect("few streams");
    let list = |from: u32, to: u32| {
        let refs: Vec<String> = (from..to).map(|n| format!("{n} 0 R")).collect();
        refs.join(" ")
    };
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj(&format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            pages.len(),
            list(6, first)
        )),
        ifpdf_cos::testing::stream_object(b"/G gs 0.4 0 0 0 k 10 10 20 20 re f", ""),
        alpha(),
        opaque_form(),
    ];
    for resources in pages {
        objects.push(obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 3 0 R \
             /Resources << /ExtGState << /G 4 0 R >> {resources} >> /Annots [{}] >>",
            list(first, first + many)
        )));
    }
    for stream in first + many..first + 2 * many {
        objects.push(obj(&format!(
            "<< /Type /Annot /Subtype /Square /Rect [40 40 80 80] /F 0 /AP << /N {stream} 0 R >> >>"
        )));
    }
    objects.extend(streams);
    objects
}

/// The names of `/XObject` of each output page, without that of the raster.
fn carried(output: &Document, report: &Report) -> Vec<Vec<String>> {
    (1..=output.page_count())
        .map(|number| {
            let page = output.page(number).expect("page").expect("readable");
            let resources = page.resources().dict().clone();
            let Some(Object::Dict(forms)) = resources.get(b"XObject") else {
                panic!("page {number}: {resources:?}");
            };
            forms
                .iter()
                .filter(|(_, object)| !report.images.iter().any(|id| **object == Object::Ref(*id)))
                .map(|(name, _)| String::from_utf8_lossy(name.as_bytes()).into_owned())
                .collect()
        })
        .collect()
}

/// The names of kept appearances are read within one count of decoded bytes per document, four
/// times `content.decoded`. Eight appearances of 64 KiB, a few hundred bytes in the file each, take
/// 512 KiB, on one page and on each of eight: at that limit the document is flattened, a step below
/// it is refused. Catches a count that begins anew for a stream or for a page, and a common
/// appearance that is read again for each page.
#[test]
fn appearances_are_decoded_within_one_limit_per_document() {
    const SIZE: usize = 64 << 10;
    const COUNT: usize = 8;
    let mut content = b"/X Do".to_vec();
    content.resize(SIZE, b' ');
    let packed = ifpdf_cos::testing::zlib(&content);
    assert!(packed.len() < 1 << 10, "{}", packed.len());
    let stream = ifpdf_cos::testing::stream_object(
        &packed,
        "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Filter /FlateDecode",
    );
    let render = Flatten {
        annotations: Annotations::Render,
        ..params()
    };
    for pages in [1, 8] {
        let objects = kept_on_pages(
            &vec!["/XObject << /X 5 0 R >>"; pages],
            vec![stream.clone(); COUNT],
        );
        let run = |decoded: usize| {
            let mut document = open(&objects);
            let mut limits = limits();
            limits.content.decoded = decoded;
            flatten(&mut document, &render, &limits).map(|report| (document, report))
        };
        let (document, report) = run(COUNT * SIZE / 4).expect("at the limit");
        assert_eq!(
            carried(&common::saved(&document), &report),
            vec![vec!["X"]; pages]
        );
        let Err(error) = run(COUNT * SIZE / 4 - 1) else {
            panic!("{pages}: flattened below the limit");
        };
        assert_eq!(
            error.code,
            ifpdf_flatten::error::LIMIT,
            "{pages}: {error:?}"
        );
    }
}

/// An appearance common to two pages has an inline image in a colour space of the page. With three
/// components `EI /Y Do` is image data, with one it is not: each page has the names of its own
/// reading. Catches names kept from the page before.
#[test]
fn common_appearance_is_read_by_the_colour_space_of_the_page() {
    let render = Flatten {
        annotations: Annotations::Render,
        ..params()
    };
    let stream = ifpdf_cos::testing::stream_object(
        b"BI /W 4 /H 1 /BPC 8 /CS /C ID abcd EI /Y Do EI /X Do",
        "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
    );
    let page = |space: &str| {
        format!(
            "/XObject << /X 5 0 R /Y 5 0 R >> /ColorSpace << /C [{space} << /WhitePoint [0.9 1 0.8] >>] >>"
        )
    };
    let mut document = open(&kept_on_pages(
        &[&page("/CalRGB"), &page("/CalGray")],
        vec![stream],
    ));
    let report = flatten(&mut document, &render, &limits()).expect("the pages are flattened");
    assert_eq!(
        carried(&common::saved(&document), &report),
        [vec!["X"], vec!["X", "Y"]]
    );
}

/// The same appearance on two pages whose resources come from two `/Pages` nodes, both written
/// directly in one `/Kids`: one object holds both colour spaces, at two places. Catches a space
/// known by its object alone, with which the second page loses `/Y`.
#[test]
fn common_appearance_is_read_by_the_place_of_the_colour_space() {
    let render = Flatten {
        annotations: Annotations::Render,
        ..params()
    };
    let stream = ifpdf_cos::testing::stream_object(
        b"BI /W 4 /H 1 /BPC 8 /CS /C ID abcd EI /Y Do EI /X Do",
        "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
    );
    let node = |space: &str, page: u32| {
        format!(
            "<< /Type /Pages /Parent 2 0 R /Count 1 /Kids [{page} 0 R] /Resources << /ExtGState \
             << /G 4 0 R >> /XObject << /X 5 0 R /Y 5 0 R >> /ColorSpace << /C [{space} \
             << /WhitePoint [0.9 1 0.8] >>] >> >> >>"
        )
    };
    let mut objects = kept_on_pages(&["", ""], vec![stream]);
    objects[1] = obj(&format!(
        "<< /Type /Pages /Count 2 /Kids [{} {}] >>",
        node("/CalRGB", 6),
        node("/CalGray", 7)
    ));
    for page in &mut objects[5..7] {
        *page = obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 3 0 R \
             /Annots [8 0 R] >>",
        );
    }
    let mut document = open(&objects);
    let report = flatten(&mut document, &render, &limits()).expect("the pages are flattened");
    assert_eq!(
        carried(&common::saved(&document), &report),
        [vec!["X"], vec!["X", "Y"]]
    );
}
