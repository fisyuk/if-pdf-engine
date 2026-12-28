//! Detection per Annex Q of ISO 32000-2 (T1, T15) and the outcome of flattening: a transparent
//! page — a raster with checks (a) and (b), with a drawn transparent annotation and `Keep` —
//! `flatten.annotation`; an opaque one — neutralization with checks (a′) and (b).
//!
mod common;

use common::{id, limits, neutralized, obj, open, params, refused, single};
use ifpdf_cos::testing::stream_object;
use ifpdf_flatten::{Detection, Reason, detect, error};
use ifpdf_model::Name;

fn detected(objects: &[Vec<u8>]) -> Detection {
    detect(&open(objects), 0, &limits()).expect("detection")
}

/// A transparent page: detection and flattening of page 0 — a raster with (a) and (b); with a drawn
/// transparent annotation (`Keep`) — the refusal `flatten.annotation` with page 0.
fn transparent(objects: &[Vec<u8>]) -> Detection {
    let detection = detected(objects);
    assert!(detection.transparent(), "{detection:?}");
    if detection.annotations.iter().any(|a| a.drawn_transparent) {
        let error = refused(objects, &params());
        assert_eq!(error.code, error::ANNOTATION);
        assert_eq!(pages_of(&error), vec![0]);
    } else {
        assert_eq!(flattened_pages(objects), vec![0]);
    }
    detection
}

fn pages_of(error: &ifpdf_flatten::Error) -> Vec<u32> {
    error.pages.iter().map(|(page, _)| *page).collect()
}

/// Flattened pages (the output checks — `common::flattened`).
fn flattened_pages(objects: &[Vec<u8>]) -> Vec<u32> {
    let (report, _) = common::flattened(objects, &params());
    report.pages.iter().map(|page| page.page).collect()
}

/// An opaque page: detection and neutralized keys.
fn opaque(objects: &[Vec<u8>]) -> (Detection, Vec<(u32, String)>) {
    let detection = detected(objects);
    assert!(!detection.transparent(), "{detection:?}");
    let (report, _) = neutralized(objects);
    let keys = report
        .neutralized
        .iter()
        .map(|(holder, key)| {
            (
                holder.num,
                String::from_utf8_lossy(key.as_bytes()).into_owned(),
            )
        })
        .collect();
    (detection, keys)
}

fn state(entries: &str) -> Vec<Vec<u8>> {
    vec![obj(&format!("<< /Type /ExtGState {entries} >>"))]
}

const STATE: &str = "/Resources << /ExtGState << /G 5 0 R >> >>";

#[test]
fn group_only_is_opaque() {
    // §2 `group_only`: the page group is not a flag (Q does not name it); we do not touch it (T2).
    let objects = single(
        "",
        "/Group << /S /Transparency /CS /DeviceRGB /I true >>",
        "0 0 0 1 k 10 10 50 50 re f",
        Vec::new(),
    );
    let (_, keys) = opaque(&objects);
    assert!(keys.is_empty());
}

#[test]
fn null_state_is_opaque() {
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/ca 1 /CA 1.0 /BM /Normal /SMask /None"),
    );
    let (_, keys) = opaque(&objects);
    assert!(keys.is_empty(), "neutral values are not edited: {keys:?}");
}

#[test]
fn ca_zero_is_transparent() {
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/ca 0"),
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::Alpha {
            stream: Some(id(4))
        }]
    );
}

#[test]
fn unused_state_is_neutralized() {
    // §2 `unused`: the flag is on drawing (Q.2), an unused key is neutralized.
    let objects = single("", STATE, "0 0 0 1 k 10 10 50 50 re f", state("/ca 0.5"));
    let (detection, keys) = opaque(&objects);
    assert!(!detection.idle);
    assert_eq!(keys, vec![(5, "ca".to_string())]);
}

#[test]
fn state_without_painting_is_opaque() {
    // `gs` without drawing: `n` does not draw.
    let objects = single("", STATE, "/G gs 10 10 50 50 re n", state("/ca 0.5"));
    let (detection, keys) = opaque(&objects);
    assert!(detection.idle, "{detection:?}");
    assert_eq!(keys, vec![(5, "ca".to_string())]);
}

#[test]
fn fill_under_stroke_alpha_is_transparent() {
    // Q.2 literally: `CA` < 1 is a flag also for a fill without a stroke.
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/CA 0.5"),
    );
    transparent(&objects);
}

#[test]
fn compatible_blend_is_opaque() {
    // §11.3.5: Compatible — 'as Normal'; 15930-4 §6.16 allows it (T1).
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/BM /Compatible"),
    );
    let (_, keys) = opaque(&objects);
    assert!(keys.is_empty(), "{keys:?}");
}

#[test]
fn blend_array_takes_first_known_mode() {
    let objects = single(
        "",
        STATE,
        "/G gs 0 0 0 1 k 10 10 50 50 re f",
        state("/BM [/NoSuchMode /Multiply /Normal]"),
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::Blend {
            stream: Some(id(4))
        }]
    );
}

fn group_form() -> Vec<u8> {
    stream_object(
        b"0 0 0 1 k 0 0 40 40 re f",
        "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Group << /S /Transparency >> \
         /Resources << >>",
    )
}

#[test]
fn called_group_form_is_transparent() {
    // §2 `form_group`, Q.3: a transparency group is a flag even if the inside is opaque.
    let objects = single(
        "",
        "/Resources << /XObject << /F 5 0 R >> >>",
        "/F Do",
        vec![group_form()],
    );
    let detection = transparent(&objects);
    assert_eq!(detection.content, vec![Reason::Group { form: id(5) }]);
}

#[test]
fn group_form_not_called_is_neutralized() {
    let objects = single(
        "",
        "/Resources << /XObject << /F 5 0 R >> >>",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![group_form()],
    );
    let (_, keys) = opaque(&objects);
    assert_eq!(keys, vec![(5, "Group".to_string())]);
}

fn masked_image() -> Vec<Vec<u8>> {
    vec![
        stream_object(
            &[0x80],
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /SMask 6 0 R",
        ),
        stream_object(
            &[0x80],
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
        ),
    ]
}

#[test]
fn drawn_masked_image_is_transparent() {
    // §2 `smask_img`, Q.4.
    let objects = single(
        "",
        "/Resources << /XObject << /I 5 0 R >> >>",
        "q 50 0 0 50 10 10 cm /I Do Q",
        masked_image(),
    );
    let detection = transparent(&objects);
    assert_eq!(detection.content, vec![Reason::ImageMask { image: id(5) }]);
}

#[test]
fn unused_masked_image_is_neutralized() {
    let objects = single(
        "",
        "/Resources << /XObject << /I 5 0 R >> >>",
        "0 0 0 1 k 10 10 50 50 re f",
        masked_image(),
    );
    let (_, keys) = opaque(&objects);
    assert_eq!(keys, vec![(5, "SMask".to_string())]);
}

#[test]
fn tiling_pattern_with_alpha_is_transparent() {
    // Q.2: a pattern cell — like a form, judged by its own drawing.
    let objects = single(
        "",
        "/Resources << /Pattern << /P 5 0 R >> >>",
        "/Pattern cs /P scn 10 10 50 50 re f",
        vec![
            stream_object(
                b"/G gs 0 0 0 1 k 0 0 5 5 re f",
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] \
                 /XStep 10 /YStep 10 /Resources << /ExtGState << /G 6 0 R >> >>",
            ),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    transparent(&objects);
}

fn shading_pattern() -> Vec<u8> {
    obj(
        "<< /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
         /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [0 0 0 1] /N 1 >> >> /ExtGState << /ca 0.5 >> >>",
    )
}

#[test]
fn used_shading_pattern_state_is_transparent() {
    // T1: the `/ExtGState` of a used shading pattern is a flag.
    let objects = single(
        "",
        "/Resources << /Pattern << /P 5 0 R >> >>",
        "/Pattern cs /P scn 10 10 50 50 re f",
        vec![shading_pattern()],
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::PatternState {
            pattern: Some(id(5))
        }]
    );
}

/// Two shading patterns written in the page's resources without objects; the form that paints with
/// the inherited colour runs under each, not once for both.
#[test]
fn second_direct_pattern_of_a_repeated_form_is_transparent() {
    let pattern = |state: &str| {
        format!(
            "<< /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
             /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0 0 0 1] /N 1 >> >>{state} >>"
        )
    };
    let objects = single(
        "",
        &format!(
            "/Resources << /Pattern << /P {} /Q {} >> /XObject << /F 5 0 R >> >>",
            pattern(""),
            pattern(" /ExtGState << /ca 0.5 >>")
        ),
        "/Pattern cs /P scn /F Do /Q scn /F Do",
        vec![stream_object(
            b"10 10 50 50 re f",
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << >>",
        )],
    );
    assert_eq!(
        detected(&objects).content,
        vec![Reason::PatternState { pattern: None }]
    );
}

#[test]
fn unused_shading_pattern_state_is_neutralized() {
    let objects = single(
        "",
        "/Resources << /Pattern << /P 5 0 R >> >>",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![shading_pattern()],
    );
    let (_, keys) = opaque(&objects);
    assert_eq!(keys, vec![(5, "ca".to_string())]);
}

#[test]
fn type3_glyph_with_alpha_is_transparent() {
    // Q.5: a Type 3 glyph — like a form.
    let objects = single(
        "",
        "/Resources << /Font << /F 5 0 R >> >>",
        "BT /F 10 Tf 10 10 Td (a) Tj ET",
        vec![
            obj("<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] \
                 /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /a 6 0 R >> \
                 /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
                 /LastChar 97 /Widths [10] /Resources << /ExtGState << /G 7 0 R >> >> >>"),
            stream_object(b"10 0 d0 /G gs 0 0 0 1 k 0 0 10 10 re f", ""),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::Alpha {
            stream: Some(id(6))
        }]
    );
}

#[test]
fn hidden_layer_only_is_neutralized_with_warning() {
    // T15: the content of a hidden layer is not drawn — not a flag; its key is neutralized.
    let objects = single(
        "/OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>",
        "/Resources << /ExtGState << /G 5 0 R >> /Properties << /L 6 0 R >> >>",
        "/OC /L BDC /G gs 0 0 0 1 k 10 10 50 50 re f EMC",
        vec![
            obj("<< /Type /ExtGState /ca 0.5 >>"),
            obj("<< /Type /OCG /Name (L) >>"),
        ],
    );
    let (detection, keys) = opaque(&objects);
    assert_eq!(
        detection.hidden,
        vec![Reason::Alpha {
            stream: Some(id(4))
        }]
    );
    assert_eq!(keys, vec![(5, "ca".to_string())]);
    let mut doc = open(&objects);
    let report = ifpdf_flatten::flatten(&mut doc, &params(), &limits()).expect("flattening");
    let codes: Vec<_> = report.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, vec![error::LAYERS]);
}

#[test]
fn two_pages_only_transparent_is_named() {
    // §2 `two`: to flatten — only p. 0.
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources << /ExtGState << /G 7 0 R >> >> >>",
        ),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R >>"),
        stream_object(b"/G gs 0 0 0 1 k 10 10 50 50 re f", ""),
        stream_object(b"0 0 0 1 k 10 10 50 50 re f", ""),
        obj("<< /Type /ExtGState /ca 0.5 >>"),
    ];
    let doc = open(&objects);
    assert!(detect(&doc, 0, &limits()).expect("page 0").transparent());
    assert!(!detect(&doc, 1, &limits()).expect("page 1").transparent());
    assert_eq!(flattened_pages(&objects), vec![0]);
}

#[test]
fn annotation_view_alpha_is_transparent() {
    // §2 `annot`: a drawn appearance stream is judged on drawing.
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /AP << /N 6 0 R >> >>"),
            common::form(
                "<< /ExtGState << /G 7 0 R >> >>",
                "/G gs 0 0 0 1 k 0 0 40 40 re f",
            ),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    let detection = transparent(&objects);
    assert!(detection.content.is_empty());
    let annotation = &detection.annotations[0];
    assert!(annotation.drawn && annotation.drawn_transparent);
    assert_eq!(
        annotation.reason,
        Some(Reason::Alpha {
            stream: Some(id(6))
        })
    );
}

#[test]
fn annotation_dictionary_alpha_is_not_a_sign() {
    // §2 `annot_ca`: the `/CA` of a dictionary with an appearance is not applied (§12.5.2) — not a
    // flag (T1), neutralized.
    let objects = single(
        "",
        "/Annots [5 0 R]",
        "0 0 0 1 k 10 10 50 50 re f",
        vec![
            obj(
                "<< /Type /Annot /Subtype /Square /Rect [10 10 50 50] /F 4 /CA 0.5 \
                 /AP << /N 6 0 R >> >>",
            ),
            common::form("<< >>", "0 0 0 1 k 0 0 40 40 re f"),
        ],
    );
    let (_, keys) = opaque(&objects);
    assert_eq!(keys, vec![(5, "CA".to_string())]);
    let (_, output) = neutralized(&objects);
    let annotation = output.get(id(5)).expect("reading").expect("annotation");
    let ifpdf_model::Body::Object(ifpdf_model::Object::Dict(dict)) = &annotation.body else {
        panic!("annotation dictionary");
    };
    assert_eq!(dict.get(b"CA"), Some(&ifpdf_model::Object::Int(1)));
    assert_eq!(
        dict.get(b"Subtype").and_then(ifpdf_model::Object::as_name),
        Some(Name::new("Square").as_bytes())
    );
}

#[test]
fn shared_transparent_form_is_seen_on_every_page() {
    // One interpreter per document: a repeat of a form on another page does not lose events — both
    // pages are transparent.
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources 6 0 R >>",
        ),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources 6 0 R >>",
        ),
        stream_object(b"/F Do", ""),
        obj("<< /XObject << /F 7 0 R >> >>"),
        common::form(
            "<< /ExtGState << /G 8 0 R >> >>",
            "/G gs 0 0 0 1 k 0 0 40 40 re f",
        ),
        obj("<< /Type /ExtGState /ca 0.5 >>"),
    ];
    assert_eq!(flattened_pages(&objects), vec![0, 1]);
}

#[test]
fn repeated_form_under_alpha_is_transparent() {
    // A repeat of a form under a transparent state is skipped by the census (the scope key
    // without `alpha`) — the transparency is given by the record at `Do`.
    //
    let objects = single(
        "",
        "/Resources << /XObject << /F 5 0 R >> /ExtGState << /G 6 0 R >> >>",
        "/F Do /G gs /F Do",
        vec![
            common::form("<< >>", "0 0 0 1 k 0 0 40 40 re f"),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    let detection = transparent(&objects);
    assert_eq!(
        detection.content,
        vec![Reason::Alpha {
            stream: Some(id(4))
        }]
    );
}

#[test]
fn empty_form_under_alpha_is_opaque() {
    // The form was executed and drew nothing — there is no transparent element; the state is
    // neutralized.
    let objects = single(
        "",
        "/Resources << /XObject << /E 5 0 R >> /ExtGState << /G 6 0 R >> >>",
        "0 0 0 1 k 10 10 50 50 re f /G gs /E Do",
        vec![
            common::form("<< >>", ""),
            obj("<< /Type /ExtGState /ca 0.5 >>"),
        ],
    );
    let (detection, keys) = opaque(&objects);
    assert!(detection.idle, "{detection:?}");
    assert_eq!(keys, vec![(6, "ca".to_string())]);
}
