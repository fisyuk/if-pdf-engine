//! The annotation step of `run` (`Plan::annotations`) — its place among the steps, one
//! `/LastModified`, atomicity, the report.
#[path = "../../ifpdf-content/tests/edit_annots_inputs/mod.rs"]
mod inputs;

use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_content::edit::annots::{self, Annotations, GsKeys, Purpose, Types};
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{
    Bytes, Document, EditOptions, Limits as OpenLimits, Name, ObjId, Object, SaveOptions,
};
use ifpdf_transform::{BlackPaint, ColorTarget, Limits, Plan, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

fn p() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
}

fn srgb() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/sRGB.icc")
}

fn sources() -> Sources {
    Sources::new(profile("ifpdf-color/profiles/sGrey-v4.icc"), srgb(), p())
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn changed(doc: &Document) -> BTreeSet<ObjId> {
    doc.store().changed().collect()
}

/// The gs mode: `-dPreserveAnnots`, `-dPrinted`.
fn gs(preserve: bool, printed: bool) -> Annotations {
    Annotations::gs(&GsKeys {
        preserve,
        printed,
        ..GsKeys::default()
    })
}

fn plan(colors: Option<ColorTarget>, annotations: Option<Annotations>) -> Plan {
    let mut plan = Plan::default();
    plan.colors = colors;
    plan.annotations = annotations;
    plan
}

fn colors() -> ColorTarget {
    ColorTarget::new(p(), sources())
}

/// A page with `/CS0` (ICCBased RGB, object 5) and the content `content`; in `/Annots` — `Polygon`
/// (object 6, outside D) with flags `flags` and an appearance (object 7) `view` in `/CS0` and
/// `Square` as a direct dictionary with `/C`, `/IC` and an appearance (object 8) — the gs mode
/// leaves it.
fn polygon_doc(page_extra: &str, content: &str, flags: u32, view: &str) -> Vec<u8> {
    let cs = "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>";
    inputs::pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << {cs} >> \
                 /Contents 4 0 R /Annots [6 0 R << /Type /Annot /Subtype /Square \
                 /Rect [10 120 50 160] /F 4 /C [1 0 0] /IC [0 0 1] /AP << /N 8 0 R >> >>] {page_extra} >>"
            )
            .into_bytes(),
            inputs::stream("", content.as_bytes()),
            inputs::stream("/N 3", &srgb()),
            format!(
                "<< /Type /Annot /Subtype /Polygon /Rect [100 100 160 160] \
                 /Vertices [100 100 160 100 130 160] /F {flags} /AP << /N 7 0 R >> >>"
            )
            .into_bytes(),
            inputs::stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 60 60] /Resources << {cs} >>"),
                view.as_bytes(),
            ),
            inputs::stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << >>",
                b"0 0 1 rg 0 0 40 40 re f",
            ),
        ],
        "1.7",
    )
}

/// Input Pr1: conversion of the page colour and the appearance, `Polygon` is stamped, `Square`
/// stays.
fn pr1() -> Vec<u8> {
    polygon_doc(
        "",
        "/CS0 cs 1 0 0 sc 0 0 100 100 re f",
        4,
        "/CS0 cs 0 1 0 sc 0 0 60 60 re f",
    )
}

/// An input with the page's `/PieceInfo`: a convertible colour operator and a stampable annotation.
fn piece() -> Vec<u8> {
    polygon_doc(
        "/PieceInfo << /App << /LastModified (D:20200101000000Z) >> >> \
         /LastModified (D:20200101000000Z)",
        "1 0 0 rg 0 0 100 100 re f",
        4,
        "0 0 1 rg 0 0 60 60 re f",
    )
}

/// The plates of page 1 on P with the `sources` profiles.
fn plates(doc: &Document, bits: ifpdf_render::Bits) -> Vec<Vec<u16>> {
    let mut options = ifpdf_render::Options::new(72);
    options.bits = bits;
    options.profiles = ifpdf_render::Profiles::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        srgb(),
        p(),
        p(),
    );
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.iter().map(|v| u16::from(*v)).collect(),
            ifpdf_render::Samples::U16(s) => s.clone(),
        })
        .collect()
}

/// A page with `content`, a spot space `/CS1` and `/G` (`/ca 0.5`) in its resources and, in
/// `/Annots`, a `Link` with a border and a `Square`, both of colour `color` and without `/AP`;
/// `page` and `catalog` are extra keys, `more` further items of `/Annots` and their objects,
/// from number 7.
fn own_doc(
    color: &str,
    content: &str,
    page: &str,
    catalog: &str,
    more: (&str, &[Vec<u8>]),
) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << /ExtGState << /G << /ca 0.5 >> >> \
             /ColorSpace << /CS1 [/Separation /Spot /DeviceCMYK << /FunctionType 2 \
             /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> >> \
             /Annots [5 0 R 6 0 R {}] {page} >>",
            more.0
        )
        .into_bytes(),
        inputs::stream("", content.as_bytes()),
        format!(
            "<< /Type /Annot /Subtype /Link /Rect [20 20 80 60] /F 4 /Border [0 0 4] /C {color} >>"
        )
        .into_bytes(),
        format!(
            "<< /Type /Annot /Subtype /Square /Rect [100 100 160 160] /F 4 /BS << /W 4 >> \
             /C {color} >>"
        )
        .into_bytes(),
    ];
    objects.extend_from_slice(more.1);
    inputs::pdf(&objects, "1.7")
}

fn black() -> BlackPaint {
    BlackPaint {
        text: false,
        vector: true,
        threshold_l: 90.0,
        threshold_c: 3.0,
        sources: Arc::new(ifpdf_color::Profiles::new(
            profile("ifpdf-color/profiles/sGrey-v4.icc"),
            srgb(),
            p(),
            p(),
        )),
    }
}

fn flatten() -> ifpdf_flatten::Flatten {
    ifpdf_flatten::Flatten {
        ppi: 72,
        color: ifpdf_flatten::Color {
            gray: profile("ifpdf-color/profiles/sGrey-v4.icc"),
            rgb: srgb(),
            cmyk: p(),
            target: ifpdf_flatten::Target::Cmyk,
            bpc: false,
            management: Default::default(),
        },
        annotations: ifpdf_flatten::Annotations::Keep,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 32,
    }
}

/// The document as written without what is unreachable, opened again: what it says of colour and
/// transparency is what the output says.
fn written(doc: &Document) -> Document {
    let options = SaveOptions {
        strip_unreachable: true,
        ..SaveOptions::default()
    };
    open(&doc.save(&options).expect("save").bytes)
}

/// The dictionaries of the objects of `doc`, streams included, and the operator names of page 1
/// and of its form streams.
fn seen(doc: &Document) -> (Vec<ifpdf_model::Dict>, BTreeSet<String>) {
    let page = doc.page(1).expect("page").expect("page");
    let mut dicts = Vec::new();
    let mut runs = vec![operators(doc, OpTarget::Page(&page)).expect("page operators")];
    for num in 1..doc.store().next_id().num {
        let id = ObjId { num, r#gen: 0 };
        let Some(parsed) = doc.get(id).expect("get") else {
            continue;
        };
        match &parsed.body {
            ifpdf_model::Body::Object(Object::Dict(dict)) => dicts.push(dict.clone()),
            ifpdf_model::Body::Stream(stream) => {
                if stream.dict.get(b"Subtype").and_then(Object::as_name) == Some(&b"Form"[..]) {
                    runs.push(operators(doc, OpTarget::Stream(id)).expect("form operators"));
                }
                dicts.push(stream.dict.clone());
            }
            _ => {}
        }
    }
    let names = runs
        .iter()
        .flatten()
        .map(|record| String::from_utf8_lossy(&record.name).into_owned())
        .collect();
    (dicts, names)
}

/// Pr1. 'Together = in sequence': `run(colors + annotations)` gives the same bytes as
/// `run(colors)` and then `annots::apply`; the render equals 'annotations, then colour'. The
/// drawings of the engine's own are page content for every later step: the bytes are those of
/// `annots::apply` and then the step.
#[test]
fn together_equals_colors_then_annotations() {
    let input = pr1();
    let annotations = gs(true, true);

    let mut together = open(&input);
    let report = run(
        &mut together,
        &plan(Some(colors()), Some(annotations.clone())),
        &Limits::default(),
    )
    .expect("together");

    let mut sequence = open(&input);
    let first = run(
        &mut sequence,
        &plan(Some(colors()), None),
        &Limits::default(),
    )
    .expect("colors");
    assert_eq!(first.annotations, None, "plan without annotations");
    let second =
        annots::apply(&mut sequence, &annotations, &EditOptions::default()).expect("annots");
    assert_eq!(saved(&together), saved(&sequence));
    assert_eq!(report.annotations.as_ref(), Some(&second));
    assert!(report.operators > 0, "{report}");

    let mut reverse = open(&input);
    annots::apply(&mut reverse, &annotations, &EditOptions::default()).expect("annots first");
    run(
        &mut reverse,
        &plan(Some(colors()), None),
        &Limits::default(),
    )
    .expect("then colors");
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        let a = plates(&together, bits);
        let b = plates(&reverse, bits);
        assert_eq!(a.len(), b.len());
        for (plane, (x, y)) in a.iter().zip(&b).enumerate() {
            assert_eq!(x.len(), y.len());
            for (i, (u, v)) in x.iter().zip(y).enumerate() {
                assert!(
                    u.abs_diff(*v) <= 1,
                    "{bits:?} plane {plane} sample {i}: {u} vs {v}"
                );
            }
        }
    }

    // A row per term of the condition of D5 but `inks`: that step changes only Separation and
    // DeviceN, and no drawing holds them, so both orders give the same bytes.
    let spot = "/CS1 cs 1 scn 0 100 50 50 re f";
    let through = "/G gs 1 0 0 rg 60 40 60 80 re f";
    let mut rows = Vec::new();
    for name in ["colors", "black", "flatten"] {
        let mut steps = Plan::default();
        match name {
            "colors" => steps.colors = Some(colors()),
            "black" => steps.black = Some(black()),
            _ => steps.flatten = Some(flatten()),
        }
        rows.push((name, if name == "flatten" { through } else { spot }, steps));
    }
    for (name, content, steps) in rows {
        let input = own_doc("[1 0 0]", content, "", "", ("", &[]));
        let mut all = steps.clone();
        all.annotations = Some(gs(false, true));
        let mut together = open(&input);
        let report = run(&mut together, &all, &Limits::default())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let mut sequence = open(&input);
        annots::apply(&mut sequence, &gs(false, true), &EditOptions::default()).expect("annots");
        run(&mut sequence, &steps, &Limits::default())
            .unwrap_or_else(|error| panic!("{name} after: {error}"));
        assert!(saved(&together) == saved(&sequence), "{name}");
        let (dicts, names) = seen(&written(&together));
        match name {
            // The step puts its black before each painting and keeps the operators: the page says it.
            "black" => {
                let planes = plates(&together, ifpdf_render::Bits::Eight);
                // The process planes; the step leaves the spot of the page its own.
                for (at, plane) in planes.iter().take(4).enumerate() {
                    let ink = plane.iter().any(|value| *value != 0);
                    assert_eq!(ink, at == 3, "{name}: plane {at}");
                }
            }
            "colors" => {
                assert!(names.contains("K"), "{name}: {names:?}");
                assert!(
                    !names.contains("RG") && !names.contains("rg"),
                    "{name}: {names:?}"
                );
            }
            "flatten" => {
                let pages = report.flatten.as_ref().expect("flatten").pages.len();
                assert_eq!(pages, 1, "{report}");
                for dict in &dicts {
                    for key in [&b"BM"[..], b"ca", b"CA", b"Group"] {
                        assert!(!dict.contains_key(key), "{name}: {dict:?}");
                    }
                }
            }
            _ => unreachable!("{name}"),
        }
    }

    // The colour step finds nothing to change after the annotations: their report, the removal of
    // what they left and the date stay.
    let input = own_doc(
        "[0 0 0 1]",
        "0 0 0 1 k 0 100 50 50 re f",
        "/PieceInfo << /App << /LastModified (D:20200101000000Z) >> >> \
         /LastModified (D:20200101000000Z)",
        "",
        ("", &[]),
    );
    let mut doc = open(&input);
    let before = last_modified(&doc);
    let mut all = Plan::default();
    all.colors = Some(colors());
    all.annotations = Some(gs(false, true));
    let report = run(&mut doc, &all, &Limits::default()).expect("nothing to convert");
    assert_eq!(report.operators, 0, "{report}");
    let annotations = report.annotations.as_ref().expect("annotations");
    assert_eq!(annotations.pages, [1], "{report}");
    assert!(report.strip_unreachable(), "{report}");
    assert_ne!(last_modified(&doc), before);
}

fn last_modified(doc: &Document) -> Option<Object> {
    let page = doc.page(1).expect("page").expect("page");
    page.dict().get(b"LastModified").cloned()
}

/// Pr2. `/LastModified` of a page that both steps edit — once: the date is the same as
/// after one step (old + 1 s), not + 2 s.
#[test]
fn one_last_modified_for_both_steps() {
    let input = piece();
    let before = last_modified(&open(&input));

    let mut both = open(&input);
    let report = run(
        &mut both,
        &plan(Some(colors()), Some(gs(true, true))),
        &Limits::default(),
    )
    .expect("both");
    let stamped = report.annotations.as_ref().expect("annotations");
    assert_eq!(stamped.pages, [1]);

    let mut colors_only = open(&input);
    run(
        &mut colors_only,
        &plan(Some(colors()), None),
        &Limits::default(),
    )
    .expect("colors");
    let mut annots_only = open(&input);
    annots::apply(&mut annots_only, &gs(true, true), &EditOptions::default()).expect("annots");

    let date = last_modified(&both);
    assert_ne!(date, before);
    assert_eq!(date, last_modified(&colors_only));
    assert_eq!(date, last_modified(&annots_only));
}

/// Pr3. Atomicity: an annotation refusal with `colors` and a colour refusal with `annotations` —
/// the document is the old one; a refusal with an object has a place (R2). The annotation refusal:
/// an appearance without `/BBox`. A colour refusal after the annotations are written takes them
/// back.
#[test]
fn refusal_of_either_step_leaves_document() {
    let input = own_doc(
        "[1 0 0]",
        "0 g",
        "",
        "",
        (
            "7 0 R",
            &[
                b"<< /Type /Annot /Subtype /Stamp /Rect [0 0 20 20] /F 4 /AP << /N 8 0 R >> >>"
                    .to_vec(),
                inputs::stream("/Type /XObject /Subtype /Form", b"0 0 9 9 re f"),
            ],
        ),
    );
    let mut doc = open(&input);
    let before = saved(&doc);
    let error = run(
        &mut doc,
        &plan(Some(colors()), Some(gs(false, true))),
        &Limits::default(),
    )
    .expect_err("no /BBox");
    assert_eq!(error.code, "annots.unsupported", "{error}");
    assert!(!error.message.starts_with("annots."), "{error}");
    assert!(changed(&doc).is_empty());
    assert_eq!(saved(&doc), before);

    // A refusal with an object: the place `obj N G` (R2) — an annotation without `/Subtype`, object
    // 4.
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [4 0 R] >>".to_vec(),
        b"<< /Type /Annot /Rect [0 0 20 20] /F 4 >>".to_vec(),
    ];
    let annot = objects.len();
    let mut doc = open(&inputs::pdf(&objects, "1.7"));
    let before = saved(&doc);
    let error = run(
        &mut doc,
        &plan(Some(colors()), Some(gs(false, true))),
        &Limits::default(),
    )
    .expect_err("subtype");
    assert_eq!(error.code, "annots.subtype", "{error}");
    assert_eq!(error.places, [format!("obj {annot} 0")], "{error}");
    assert!(changed(&doc).is_empty());
    assert_eq!(saved(&doc), before);

    let types = inputs::types();
    let mut doc = open(&types.bytes);
    let before = saved(&doc);
    let error = run(
        &mut doc,
        &plan(
            Some(ColorTarget::new(srgb(), sources())),
            Some(gs(false, true)),
        ),
        &Limits::default(),
    )
    .expect_err("destination");
    assert_eq!(error.code, code::DESTINATION, "{error}");
    assert!(changed(&doc).is_empty());
    assert_eq!(saved(&doc), before);

    // The same refusal with a drawing of the engine's own: the annotations are written by then, the
    // `/AcroForm` of the widget dropped.
    let input = own_doc(
        "[1 0 0]",
        "1 0 0 rg 0 0 9 9 re f",
        "",
        "/AcroForm << /Fields [7 0 R] >>",
        (
            "7 0 R",
            &[
                b"<< /Type /Annot /Subtype /Widget /FT /Btn /T (a) /Rect [0 0 20 20] /F 4 \
                  /AP << /N 8 0 R >> >>"
                    .to_vec(),
                inputs::stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
                    b"0 0 9 9 re f",
                ),
            ],
        ),
    );
    let mut doc = open(&input);
    let before = saved(&doc);
    let next = doc.store().next_id();
    let error = run(
        &mut doc,
        &plan(
            Some(ColorTarget::new(srgb(), sources())),
            Some(gs(false, true)),
        ),
        &Limits::default(),
    )
    .expect_err("destination after the annotations");
    assert_eq!(error.code, code::DESTINATION, "{error}");
    assert!(changed(&doc).is_empty());
    assert_eq!(doc.store().next_id(), next);
    assert!(doc.catalog().contains_key(b"AcroForm"));
    assert_eq!(saved(&doc), before);
}

/// Pr4. Screen and colour: a non-printing `Polygon` with an `rg` appearance at `purpose: View` is
/// stamped, its appearance is converted lexically (`uncalled.non_printing`).
#[test]
fn view_purpose_stamps_converted_appearance() {
    let input = polygon_doc("", "0 g 0 0 10 10 re f", 0, "1 0 0 rg 0 0 60 60 re f");
    let annotations = gs(false, false);
    assert_eq!(annotations.purpose, Purpose::View);
    let mut doc = open(&input);
    let report = run(
        &mut doc,
        &plan(Some(colors()), Some(annotations)),
        &Limits::default(),
    )
    .expect("run");
    let a = report.annotations.as_ref().expect("annotations");
    assert_eq!(a.stamped.get(&Name::new("Polygon")), Some(&1), "{report}");
    assert_eq!(report.uncalled.non_printing, 1, "{report}");
    let names: Vec<String> = operators(&doc, OpTarget::Stream(ObjId { num: 7, r#gen: 0 }))
        .expect("operators")
        .iter()
        .map(|r| String::from_utf8_lossy(&r.name).into_owned())
        .collect();
    assert!(names.iter().any(|n| n == "k"), "{names:?}");
    assert!(!names.iter().any(|n| n == "rg"), "{names:?}");
    let page = doc.page(1).expect("page").expect("page");
    let calls: Vec<String> = operators(&doc, OpTarget::Page(&page))
        .expect("page operators")
        .iter()
        .map(|r| String::from_utf8_lossy(&r.name).into_owned())
        .collect();
    assert!(calls.iter().any(|n| n == "Do"), "{calls:?}");
}

/// Pr5. The report: counts by subtype and the line `Display`, `strip_unreachable()`, the warning
/// lines; without the field — `annotations: None`.
#[test]
fn report_of_annotation_step() {
    let mut doc = open(&pr1());
    let report = run(
        &mut doc,
        &plan(None, Some(gs(true, true))),
        &Limits::default(),
    )
    .expect("run");
    assert_eq!(report.removed_refs, 0);
    assert!(report.strip_unreachable());
    let text = report.to_string();
    assert!(
        text.contains(
            "annotations kept=Square=1 stamped=Polygon=1 stamped_empty= dropped= \
             acroform_removed=false pages=1\n"
        ),
        "{text}"
    );

    let mut doc = open(&pr1());
    let report = run(&mut doc, &Plan::default(), &Limits::default()).expect("empty");
    assert_eq!(report.annotations, None);
    assert!(!report.strip_unreachable());
    assert!(!report.to_string().contains("annotations"));

    let needapp = inputs::needapp();
    let mut doc = open(&needapp.bytes);
    let report = run(
        &mut doc,
        &plan(None, Some(gs(false, true))),
        &Limits::default(),
    )
    .expect("needapp");
    let a = report.annotations.as_ref().expect("annotations");
    assert!(
        a.warnings
            .iter()
            .any(|w| w.code == "annots.need_appearances"),
        "{report}"
    );
    let text = report.to_string();
    for w in &a.warnings {
        let line = match w.object {
            Some(id) => format!(
                "Warning: {}: {} [obj {} {}]\n",
                w.code, w.text, id.num, id.r#gen
            ),
            None => format!("Warning: {}: {}\n", w.code, w.text),
        };
        assert!(text.contains(&line), "{line:?} not in {text}");
    }
}

/// Pr6. Annotations only: `run` = `annots::apply` — bytes, `Store::changed`, the report (with
/// `/PieceInfo` warnings); an empty operation does not touch the document.
#[test]
fn annotations_alone_equal_apply() {
    let cases = [
        ("types", inputs::types().bytes, gs(false, true)),
        ("piece", piece(), gs(true, true)),
        (
            "keep all",
            inputs::types().bytes,
            Annotations {
                keep: Types::All,
                stamp: Types::All,
                purpose: Purpose::Print,
            },
        ),
    ];
    for (name, input, annotations) in cases {
        let mut by_run = open(&input);
        let report = run(
            &mut by_run,
            &plan(None, Some(annotations.clone())),
            &Limits::default(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut by_apply = open(&input);
        let expected = annots::apply(&mut by_apply, &annotations, &EditOptions::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(report.annotations.as_ref(), Some(&expected), "{name}");
        assert_eq!(changed(&by_run), changed(&by_apply), "{name}");
        assert_eq!(saved(&by_run), saved(&by_apply), "{name}");
        if name == "piece" {
            assert!(
                expected
                    .warnings
                    .iter()
                    .any(|w| w.code == "edit.piece_info"),
                "{name}: {expected:?}"
            );
        }
        if name == "keep all" {
            assert!(changed(&by_run).is_empty(), "{name}");
        } else {
            assert!(!changed(&by_run).is_empty(), "{name}");
        }
    }
}

/// The conversion leaves the colour entries of annotations, fields and the form untouched, and
/// refuses `/NeedAppearances true` where a widget's rebuilt appearance would give a colour outside
/// the model.
///
mod entries {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use ifpdf_color::Profiles;
    use ifpdf_content::edit::annots::{Annotations, GsKeys};
    use ifpdf_model::{Body, Dict, Document, ObjId, Object};
    use ifpdf_transform::{
        BlackPaint, ColorTarget, Error, Limits, Model, Plan, Report, Sources, code, run,
    };

    use super::{open, profile};

    const MODELS: [Model; 3] = [Model::Cmyk, Model::Gray, Model::Rgb];

    const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
    const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
    const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";

    fn target(model: Model) -> ColorTarget {
        let sources = Sources::new(profile(SGREY), profile(SRGB), profile(ISO));
        let p = match model {
            Model::Gray => profile(SGREY),
            Model::Rgb => profile(SRGB),
            Model::Cmyk => profile(ISO),
        };
        let mut target = ColorTarget::new(p, sources);
        target.model = model;
        target
    }

    fn plan(model: Model) -> Plan {
        let mut plan = Plan::default();
        plan.colors = Some(target(model));
        plan
    }

    fn stream(dict: &str, data: &[u8]) -> String {
        format!(
            "<< /Length {} {dict} >>\nstream\n{}\nendstream",
            data.len(),
            String::from_utf8_lossy(data)
        )
    }

    /// 1 — catalog (`catalog` — extra keys), 2 — pages, 3 — page (`page` — extra
    /// keys), 4 — content, then `rest` from number 5.
    fn pdf(catalog: &str, page: &str, content: &str, rest: &[String]) -> Vec<u8> {
        let mut objects = vec![
            format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R {page} >>")
                .into_bytes(),
            stream("", content.as_bytes()).into_bytes(),
        ];
        objects.extend(rest.iter().map(|o| o.clone().into_bytes()));
        ifpdf_cos::testing::document(&objects)
    }

    fn go(bytes: &[u8], plan: &Plan) -> (Document, Result<Report, Error>) {
        let mut doc = open(bytes);
        let result = run(&mut doc, plan, &Limits::default());
        (doc, result)
    }

    fn changed(doc: &Document) -> BTreeSet<u32> {
        doc.store().changed().map(|id| id.num).collect()
    }

    fn square(extra: &str) -> String {
        format!("<< /Type /Annot /Subtype /Square /Rect [0 0 5 5] {extra} >>")
    }

    fn widget(extra: &str) -> String {
        format!("<< /Type /Annot /Subtype /Widget /Rect [0 0 5 5] {extra} >>")
    }

    /// A form with widget 5 on the page: `form` — extra keys of `/AcroForm`, `extra` — of the
    /// widget.
    fn form_doc(form: &str, extra: &str, rest: &[String]) -> Vec<u8> {
        let mut objects = vec![widget(&format!("/FT /Tx /T (a) {extra}"))];
        objects.extend(rest.iter().cloned());
        pdf(
            &format!("/AcroForm << /Fields [5 0 R] {form} >>"),
            "/Annots [5 0 R]",
            "0 g",
            &objects,
        )
    }

    /// `Square` in the current `/Annots` of page 1.
    fn squares(doc: &Document) -> Vec<Dict> {
        let page = doc.page(1).expect("page").expect("page");
        let annots = page.dict().get(b"Annots").cloned().expect("Annots");
        let items = match annots {
            Object::Ref(n) => match &doc.get(n).expect("get").expect("obj").body {
                Body::Object(Object::Array(items)) => items.clone(),
                other => panic!("{other:?}"),
            },
            Object::Array(items) => items,
            other => panic!("{other:?}"),
        };
        items
            .iter()
            .filter_map(|item| match item {
                Object::Dict(d) => Some(d.clone()),
                Object::Ref(n) => match &doc.get(*n).ok()??.body {
                    Body::Object(Object::Dict(d)) => Some(d.clone()),
                    _ => None,
                },
                _ => None,
            })
            .filter(|d| d.get(b"Subtype").and_then(Object::as_name) == Some(&b"Square"[..]))
            .collect()
    }

    fn c_len(dict: &Dict) -> usize {
        match dict.get(b"C") {
            Some(Object::Array(items)) => items.len(),
            other => panic!("{other:?}"),
        }
    }

    /// T6. `/NeedAppearances true`: a refusal only for widgets whose appearance would give a
    /// colour outside the model.
    #[test]
    fn t6_need_appearances() {
        let na = "/NeedAppearances true";
        let rg = "/DA (/Helv 0 Tf 0.2 0.4 0.6 rg)";
        let refuse = |input: Vec<u8>, plan: &Plan| {
            let (doc, report) = go(&input, plan);
            let error = report.expect_err("refusal");
            assert_eq!(error.code, code::NOT_READY, "{error:?}");
            assert!(error.message.contains("/NeedAppearances"), "{error:?}");
            assert!(
                error.places.iter().any(|p| p.contains("AcroForm")),
                "{error:?}"
            );
            assert!(changed(&doc).is_empty());
        };
        refuse(form_doc(na, rg, &[]), &plan(Model::Gray));
        let (_, report) = go(
            &form_doc(na, "/DA (/Helv 0 Tf 0 g) /MK << /BC [0.5] >>", &[]),
            &plan(Model::Gray),
        );
        report.expect("gray only");
        // Inheritance: `/AcroForm /DA` and an ancestor's `/DA`.
        refuse(form_doc(&format!("{na} {rg}"), "", &[]), &plan(Model::Gray));
        // Widget 5 under field 6 (`fields` — `/Fields` of the form) with entries `extra` and
        // objects `rest` from number 7.
        let parent = |fields: &str, extra: &str, rest: &[String]| {
            let mut objects = vec![
                widget("/Parent 6 0 R"),
                format!("<< /FT /Tx /T (p) {rg} {extra} /Kids [5 0 R] >>"),
            ];
            objects.extend(rest.iter().cloned());
            pdf(
                &format!("/AcroForm << /Fields {fields} {na} >>"),
                "/Annots [5 0 R]",
                "0 g",
                &objects,
            )
        };
        refuse(parent("[6 0 R]", "", &[]), &plan(Model::Gray));
        // `/MK /BG` without `/DA` and `0 g` under `/DR /DefaultGray`.
        refuse(
            form_doc(na, "/MK << /BG [0.2 0.4 0.6] >>", &[]),
            &plan(Model::Gray),
        );
        refuse(
            form_doc(
                &format!("{na} /DR << /ColorSpace << /DefaultGray /DeviceGray >> >>"),
                "/DA (/Helv 0 Tf 0 g)",
                &[],
            ),
            &plan(Model::Gray),
        );
        // `Widget` ∉ keep: `/AcroForm` is removed — no refusal.
        let mut plan = plan(Model::Gray);
        plan.annotations = Some(Annotations::gs(&GsKeys::default()));
        let (_, report) = go(&form_doc(na, rg, &[]), &plan);
        report.expect("acroform dropped");
    }

    /// T7. Non-interference: the entries stay byte for byte at every model.
    #[test]
    fn t7_untouched() {
        let input = pdf(
            "/AcroForm << /Fields [6 0 R] /DA (/Helv 0 Tf 0.2 0.4 0.6 rg) >>",
            "/Annots [5 0 R 6 0 R 7 0 R]",
            "0 g",
            &[
                square("/C [0.2 0.4 0.6] /IC [0.1 0.2 0.3 0.4]"),
                widget(
                    "/FT /Tx /T (a) /DA (/Helv 0 Tf 0.1 0.2 0.3 0.4 k) /MK << /BG [0.2 0.4 0.6] >>",
                ),
                "<< /Type /Annot /Subtype /Redact /Rect [0 0 5 5] /IC [0.2 0.4 0.6] /DS (x) >>"
                    .to_string(),
            ],
        );
        for model in MODELS {
            let (doc, report) = go(&input, &plan(model));
            report.expect("run");
            assert!(changed(&doc).is_empty(), "{model:?}");
        }
    }

    /// T10. `Square` 6 stamped into the raster is removed from the page; the hidden (`/F 2`)
    /// `Square` 8 is not drawn and stays with its `/C` as it was.
    ///
    #[test]
    fn t10_with_flatten() {
        let input = pdf(
            "",
            "/Resources << /ExtGState << /G 5 0 R >> >> /Annots [6 0 R 8 0 R]",
            "0.2 0.4 0 0 k 0 0 10 10 re f /G gs 1 0 0 rg 2 2 5 5 re f",
            &[
                "<< /Type /ExtGState /ca 0.5 /CA 0.5 >>".to_string(),
                square("/F 4 /C [1 0 0] /AP << /N 7 0 R >>"),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 5 5] /Resources << >>",
                    b"0 0 1 0 k 0 0 5 5 re f",
                ),
                square("/F 2 /C [0 1 0] /AP << /N 7 0 R >>"),
            ],
        );
        let mut target = target(Model::Cmyk);
        // The flatten raster is built with BPC.
        target.bpc = true;
        let mut plan = Plan::default();
        plan.colors = Some(target);
        plan.flatten = Some(ifpdf_flatten::Flatten {
            ppi: 72,
            color: ifpdf_flatten::Color {
                gray: profile(SGREY),
                rgb: profile(SRGB),
                cmyk: profile(ISO),
                target: ifpdf_flatten::Target::Cmyk,
                bpc: false,
                management: Default::default(),
            },
            annotations: ifpdf_flatten::Annotations::Render,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 32,
        });
        let (left, report) = go(&input, &plan);
        let report = report.expect("flatten");
        let flattened = report.flatten.as_ref().expect("flatten");
        assert_eq!(flattened.pages.len(), 1, "{report}");
        let rendered: Vec<Option<ObjId>> = flattened.pages[0]
            .rendered_annotations
            .iter()
            .map(|at| at.id)
            .collect();
        assert_eq!(rendered, [Some(ObjId { num: 6, r#gen: 0 })], "{report}");
        let found = squares(&left);
        assert_eq!(found.len(), 1);
        assert_eq!(c_len(&found[0]), 3);
    }

    /// An `/Annots` entry without `/Subtype` (Table 166), which the page run leaves out, refuses
    /// the conversion and the black paint alone with the error of the annotation list, not a
    /// silent skip that leaves the `/D` stream of the `Square` beside it unconverted; the document
    /// unchanged (T14).
    #[test]
    fn entry_without_subtype_refuses_the_walk_of_uncalled_streams() {
        let input = pdf(
            "",
            "/Annots [5 0 R 6 0 R]",
            "0 g",
            &[
                String::from("<< /Type /Annot /Rect [0 0 5 5] >>"),
                square("/F 4 /AP << /N 7 0 R /D 8 0 R >>"),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 5 5] /Resources << >>",
                    b"0 0 1 rg 0 0 5 5 re f",
                ),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 5 5] /Resources << >>",
                    b"0 0 0 rg 0 0 5 5 re f",
                ),
            ],
        );
        let mut black = Plan::default();
        black.black = Some(BlackPaint {
            text: false,
            vector: true,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources: Arc::new(Profiles::new(
                profile(SGREY),
                profile(SRGB),
                profile(ISO),
                profile(ISO),
            )),
        });
        for (what, plan) in [("conversion", plan(Model::Cmyk)), ("black paint", black)] {
            let (doc, report) = go(&input, &plan);
            let error = report.expect_err(what);
            assert_eq!(error.code, "pdf.malformed", "{what}: {error:?}");
            assert!(error.message.contains("/Subtype"), "{what}: {error:?}");
            assert!(changed(&doc).is_empty(), "{what}");
        }
    }
}

/// On each of two pages two annotations, one of them hidden, lead to one dictionary of three states
/// and show different ones. The state that the hidden one shows is without a call for the other, so
/// two are unselected and none is counted as not printed; the second page adds only the stream that
/// the first does not have. A shown state of no area is not painted: for the hidden annotation it
/// is one more stream without a call.
#[test]
fn states_shared_by_annotations() {
    for (height, non_printing) in [(9, 0), (0, 1)] {
        states_shared(height, non_printing);
    }
}

fn states_shared(height: u8, non_printing: usize) {
    let form = |color: &str, height: u8| {
        let own = format!("/Type /XObject /Subtype /Form /BBox [0 0 9 {height}] /Resources << >>");
        inputs::stream(&own, format!("{color} rg 0 0 9 9 re f").as_bytes())
    };
    let annot = |ap: u32, state: &str, flags: u32| {
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Btn /T (b) /Rect [0 0 9 9] /F {flags} /AS /{state} \
             /AP {ap} 0 R >>"
        )
    };
    let page = |ap: u32| {
        let annots = annot(ap, "A", 4) + &annot(ap, "B", 2);
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 5 0 R /Annots [{annots}] >>"
        )
        .into_bytes()
    };
    let bytes = inputs::pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
            page(6),
            page(7),
            inputs::stream("", b"0 0 1 rg 0 0 1 1 re f"),
            b"<< /N << /A 8 0 R /B 9 0 R /C 10 0 R >> >>".to_vec(),
            b"<< /N << /A 8 0 R /B 9 0 R /C 10 0 R >> /D << /X 11 0 R >> >>".to_vec(),
            form("1 0 0", height),
            form("0 1 0", 9),
            form("0 0 1", 9),
            form("1 1 0", 9),
        ],
        "1.7",
    );
    let mut doc = open(&bytes);
    let report = run(&mut doc, &plan(Some(colors()), None), &Limits::default()).expect("run");
    let u = &report.uncalled;
    assert_eq!(
        (u.unselected, u.down, u.non_printing),
        (2, 1, non_printing),
        "height {height}: {report}"
    );
}
