//! Spot colourants to process by the `run` step (`Plan::inks`) — without colour as `ifpdf_inks`
//! with `touch_contents`, with colour — one transaction, the rule 'ICC in the file = P', refusals
//! by kind, combinations, atomicity, determinism.
use std::sync::Arc;

use ifpdf_content::edit::resolve;
use ifpdf_model::{Bytes, Document, EditOptions, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{ColorTarget, Limits, Model, Plan, Sources, code, run};

#[path = "common/delta_e.rs"]
mod delta_e;

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";

fn target(destination: &str, cmyk: &str) -> ColorTarget {
    let sources = Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        profile(cmyk),
    );
    ColorTarget::new(profile(destination), sources)
}

fn all() -> ifpdf_inks::Convert {
    ifpdf_inks::Convert {
        inks: vec!["*".to_string()],
        ..Default::default()
    }
}

fn plan(colors: Option<ColorTarget>) -> Plan {
    let mut plan = Plan::default();
    plan.colors = colors;
    plan.inks = Some(all());
    plan
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

fn icc(rel: &str, n: u8) -> Vec<u8> {
    stream(&format!("/N {n}"), &profile(rel))
}

/// Objects 1…: 1 — catalog, 2 — pages, 3 — page (`page` — extra keys),
/// 4 — content, then `rest` from number 5.
fn doc(page: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 4 0 R {page} >>")
            .into_bytes(),
        stream("", content),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn object(doc: &Document, num: u32) -> Object {
    resolve(doc, &Object::Ref(ObjId { num, r#gen: 0 }))
        .expect("resolve")
        .expect("object")
}

/// The decompressed page content (the `/Contents` stream after the edit).
fn content(doc: &Document) -> String {
    let page = object(doc, 3);
    let id = page
        .as_dict()
        .and_then(|d| d.get(b"Contents"))
        .and_then(Object::as_ref_id)
        .expect("contents");
    stream_text(doc, id)
}

/// The `/ColorSpace` entry `name` in the document from the bytes `bytes`: the resources of the
/// object `num` — its `/Resources` (direct or by reference), without them — the object itself;
/// `/ColorSpace` — direct or by reference; no entry — `None`.
fn space_entry(bytes: &[u8], num: u32, name: &str) -> Option<Object> {
    let doc = Document::open(Bytes::from(bytes.to_vec()), &OpenLimits::default()).expect("open");
    let deref = |o: &Object| resolve(&doc, o).expect("resolve").expect("object");
    let holder = object(&doc, num);
    let resources = match holder.as_dict().and_then(|d| d.get(b"Resources")) {
        Some(r) => deref(r),
        None => holder,
    };
    let spaces = deref(resources.as_dict()?.get(b"ColorSpace")?);
    spaces.as_dict()?.get(name.as_bytes()).cloned()
}

fn cmyk() -> Option<Object> {
    Some(Object::Name(ifpdf_model::Name::new("DeviceCMYK")))
}

/// The decompressed stream `id`.
fn stream_text(doc: &Document, id: ObjId) -> String {
    let parsed = doc.get(id).expect("get").expect("object");
    let ifpdf_model::Body::Stream(s) = &parsed.body else {
        panic!("not a stream");
    };
    let mut bytes = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 20);
    doc.decode(s, 1 << 20, &mut work, |chunk| {
        bytes.extend_from_slice(chunk)
    })
    .expect("decode");
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A Separation `/SpotA` with the alternate `alternate` (`C1` — by the component count of the
/// alternate).
fn sep(alternate: &str, c1: &str) -> String {
    let n = c1.split_whitespace().count();
    let c0 = vec!["0"; n].join(" ");
    format!(
        "[/Separation /SpotA {alternate} << /FunctionType 2 /Domain [0 1] /C0 [{c0}] \
         /C1 {c1} /N 1 >>]"
    )
}

const SPOT: &[u8] = b"/CS1 cs 0.5 scn 0 0 4 4 re f";

/// The `run` answer and the document bytes after it.
fn ran(
    mut d: Document,
    plan: &Plan,
) -> (
    Result<ifpdf_transform::Report, ifpdf_transform::Error>,
    Vec<u8>,
) {
    let result = run(&mut d, plan, &Limits::default());
    (result, saved(&d))
}

#[test]
fn inks_alone_is_apply_untouched_with_one_touch() {
    let make = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {} >> >> /PieceInfo << /A << /LastModified \
                 (D:20200101000000Z) >> >>",
                sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
            ),
            b"0 1 0 rg 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
            vec![],
        )
    };
    let mut reference = make();
    let ticket = ifpdf_inks::Ticket {
        convert: Some(all()),
    };
    let inks_plan =
        ifpdf_inks::plan_with(&reference, &ticket, &ifpdf_inks::Limits::default()).expect("plan");
    let applied = ifpdf_inks::apply_untouched(&mut reference, &inks_plan, &EditOptions::default())
        .expect("apply");
    let touched = reference
        .edit_pages(|edit| {
            edit.touch_contents(
                &applied.touched.pages,
                &applied.touched.forms,
                &EditOptions::default(),
            )
        })
        .expect("touch");
    let mut d = make();
    let report = run(&mut d, &plan(None), &Limits::default()).expect("run");
    assert_eq!(saved(&d), saved(&reference));
    let mut expected: Vec<(String, String)> = applied
        .warnings
        .iter()
        .map(|w| (w.code.to_string(), w.text.clone()))
        .chain(
            touched
                .warnings
                .iter()
                .map(|w| (w.code.to_string(), w.text.clone())),
        )
        .collect();
    let inks = report.inks.as_ref().expect("inks report");
    let mut got: Vec<(String, String)> = inks
        .warnings
        .iter()
        .chain(&report.warnings)
        .map(|w| (w.code.clone(), w.message.clone()))
        .collect();
    expected.sort();
    got.sort();
    assert_eq!(got, expected);
    // Stream edits: the initial colour after `cs` and `scn`.
    assert_eq!((inks.definitions, inks.streams), (1, 2));
    // RGB without colour is not touched, the spot colourant — f(0.5) in DeviceCMYK.
    let text = content(&d);
    assert!(text.contains("0 1 0 rg"), "{text}");
}

#[test]
fn inks_with_colors_one_transaction() {
    let d = doc(
        &format!(
            "/Resources << /ColorSpace << /CS1 {} >> >>",
            sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
        ),
        b"0 1 0 rg 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
        vec![],
    );
    let (result, bytes) = ran(d, &plan(Some(target(P, P))));
    let report = result.expect("run");
    let d = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let text = content(&d);
    assert!(!text.contains(" rg"), "RGB is converted: {text}");
    // The spot colourant — f(t) in DeviceCMYK (the entry `/CS1` → `/DeviceCMYK`), one stream per
    // stream.
    assert!(text.contains("0.05 0.4 0 0.025 scn"), "{text}");
    let page = object(&d, 3);
    let cs1 = page
        .as_dict()
        .and_then(|p| p.get(b"Resources"))
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"ColorSpace"))
        .and_then(Object::as_dict)
        .and_then(|c| c.get(b"CS1"))
        .cloned();
    assert_eq!(
        cs1,
        Some(Object::Name(ifpdf_model::Name::new("DeviceCMYK")))
    );
    assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
    assert_eq!(report.operators, 1);
}

#[test]
fn rgb_and_spot_in_one_colorspace_dict() {
    for indirect in [false, true] {
        let spaces = format!(
            "<< /CS0 [/ICCBased 5 0 R] /CS1 {} >>",
            sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
        );
        let (page, rest) = match indirect {
            false => (
                format!("/Resources << /ColorSpace {spaces} >>"),
                vec![icc("ifpdf-color/profiles/sRGB.icc", 3)],
            ),
            true => (
                "/Resources << /ColorSpace 6 0 R >>".to_string(),
                vec![icc("ifpdf-color/profiles/sRGB.icc", 3), spaces.into_bytes()],
            ),
        };
        let d = doc(
            &page,
            b"/CS0 cs 0 1 0 scn 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
            rest,
        );
        let (result, bytes) = ran(d, &plan(Some(target(P, P))));
        let report = result.unwrap_or_else(|e| panic!("indirect {indirect}: {e}"));
        assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
        assert_eq!(report.resources, 1, "indirect {indirect}");
        // Both entries are made (colour — `/CS0`, spot colourants — `/CS1`), the stream is
        // converted by both.
        for name in ["CS0", "CS1"] {
            assert_eq!(
                space_entry(&bytes, 3, name),
                cmyk(),
                "{name}, indirect {indirect}"
            );
        }
        let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
        let text = content(&out);
        assert!(text.contains("0.05 0.4 0 0.025 scn"), "{text}");
        assert!(!text.contains("0 1 0 scn"), "{text}");
    }
}

/// Decision 5 by two runs: colors alone (the alternate becomes DeviceCMYK with g), then
/// inks alone on that output. One `run` with both must write the same page content.
fn two_step(d: Document, colors: &ColorTarget) -> (Document, String) {
    let (result, bytes) = ran(d, &plan(Some(colors.clone())).without_inks());
    result.expect("colors alone");
    let d = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let (result, bytes) = ran(d, &plan(None));
    result.expect("inks alone");
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let text = content(&out);
    (out, text)
}

trait WithoutInks {
    fn without_inks(self) -> Self;
}

impl WithoutInks for Plan {
    fn without_inks(mut self) -> Plan {
        self.inks = None;
        self
    }
}

#[test]
fn icc_in_file_compared_with_destination() {
    let spot = |rel: &str| {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {} >> >>",
                sep("[/ICCBased 5 0 R]", "[0.1 0.8 0 0.05]")
            ),
            SPOT,
            vec![icc(rel, 4)],
        )
    };
    // P = PSO: ICC in the file = PSO — DeviceCMYK; = the render's profile — 'not on destination'.
    let (result, bytes) = ran(spot(PSO), &plan(Some(target(PSO, P))));
    let report = result.expect("ICC = P");
    assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
    assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
    // ICC = render profile ≠ P: the alternate map (decision 5) — DeviceCMYK, the numbers of
    // colors then inks.
    let (result, bytes) = ran(spot(P), &plan(Some(target(PSO, P))));
    result.expect("ICC = render profile ≠ P");
    assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    assert_eq!(content(&out), two_step(spot(P), &target(PSO, P)).1);
    // `override_embedded`: `sources.cmyk` decides, the ICC stream is not read.
    let mut over = target(PSO, PSO);
    over.override_embedded = true;
    let (result, bytes) = ran(spot(P), &plan(Some(over.clone())));
    assert!(result.is_ok());
    assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
    let mut other = target(PSO, P);
    other.override_embedded = true;
    let (result, bytes) = ran(spot(PSO), &plan(Some(other)));
    result.expect("sources.cmyk ≠ P: composed");
    assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
    let broken = doc(
        &format!(
            "/Resources << /ColorSpace << /CS1 {} >> >>",
            sep("[/ICCBased 5 0 R]", "[0.1 0.8 0 0.05]")
        ),
        SPOT,
        vec![stream("/N 4 /Filter /FlateDecode", b"not flate")],
    );
    assert!(ran(broken, &plan(Some(over))).0.is_ok());
}

#[test]
fn alternates_off_destination_composed() {
    // Decision 5: an alternate off P is converted in the place's context and composed with
    // the tint function; the spot becomes DeviceCMYK with the numbers of colors then inks.
    for (alternate, c1) in [
        ("[/Lab << /WhitePoint [0.9505 1 1.089] >>]", "[55 60 20]"),
        ("/DeviceRGB", "[0.9 0.2 0.3]"),
        ("[/ICCBased 5 0 R]", "[0.9 0.2 0.3]"),
    ] {
        let make = || {
            doc(
                &format!(
                    "/Resources << /ColorSpace << /CS1 {} >> >>",
                    sep(alternate, c1)
                ),
                SPOT,
                vec![icc("ifpdf-color/profiles/sRGB.icc", 3)],
            )
        };
        let (result, bytes) = ran(make(), &plan(Some(target(P, P))));
        let report = result.expect(alternate);
        assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
        assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk(), "{alternate}");
        let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
        let text = content(&out);
        assert_eq!(text, two_step(make(), &target(P, P)).1, "{alternate}");
        assert!(!text.contains("0.5 scn"), "{alternate}: {text}");
    }
    // DeviceGray — on P: conversion.
    let d = doc(
        &format!(
            "/Resources << /ColorSpace << /CS1 {} >> >>",
            sep("/DeviceGray", "[0.6]")
        ),
        SPOT,
        vec![],
    );
    let (result, bytes) = ran(d, &plan(Some(target(P, P))));
    assert!(result.is_ok());
    assert_eq!(
        space_entry(&bytes, 3, "CS1"),
        Some(Object::Name(ifpdf_model::Name::new("DeviceGray")))
    );
}

#[test]
fn combinations_with_black() {
    let make = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {} >> >>",
                sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
            ),
            b"/CS1 cs 0.5 scn 0 0 4 4 re f 0.1 0.1 0.1 rg 5 5 2 2 re f",
            vec![],
        )
    };
    for colors in [None, Some(target(P, P))] {
        let mut black = plan(colors.clone());
        black.black = Some(ifpdf_transform::BlackPaint {
            text: true,
            vector: true,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources: Arc::new(ifpdf_color::Profiles::new(
                profile("ifpdf-color/profiles/sGrey-v4.icc"),
                profile("ifpdf-color/profiles/sRGB.icc"),
                profile(P),
                profile(P),
            )),
        });
        // Decision 5 (T1): black paint with inks — both steps, the spot in DeviceCMYK.
        let (result, bytes) = ran(make(), &black);
        let report = result.expect("black and inks");
        assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
        assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
        // The black step ran too. The near-black RGB fill beside the spot is its one
        // vector paint, with the black mark in the content.
        let with_colors = colors.is_some();
        assert_eq!(report.black.vector, (1, 0), "colors: {with_colors}");
        let after = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
        let text = content(&after);
        assert!(text.contains("0 g"), "colors: {with_colors}: {text}");
    }
}

/// At gray and RGB a replaced NChannel converts whole, through its alternate and tint function. The
/// mix of `/Colorants` adds CMYK, which has no meaning at another target. The painted numbers are
/// those of the tint function's value converted alone; no `inks.convert_nchannel`, which names a
/// fallback. Two roads into `ifpdf-inks`: with an alternate the pass composes (the map holds it)
/// and with the target's own (the map is empty).
#[test]
fn nchannel_converts_whole_off_cmyk() {
    // The tint function gives one colour at every point, far from the mix of the `/Colorants`.
    for (what, alternate, body, direct) in [
        (
            "composed",
            "/DeviceCMYK",
            "pop pop 0.6 0.1 0.3 0.2",
            "0.6 0.1 0.3 0.2 k",
        ),
        ("own", "/DeviceRGB", "pop pop 0.3 0.7 0.5", "0.3 0.7 0.5 rg"),
    ] {
        let range = "0 1 ".repeat(alternate.len() - 7);
        let d = doc(
            &format!(
                "/Resources << /ColorSpace << /CS2 [/DeviceN [/Cyan /SpotA] {alternate} 5 0 R << \
                 /Subtype /NChannel /Process << /ColorSpace /DeviceCMYK /Components [/Cyan \
                 /Magenta /Yellow /Black] >> /Colorants << /SpotA {} >> >>] >> >>",
                sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
            ),
            b"/CS2 cs 0.4 0.5 scn 0 0 4 4 re f",
            vec![stream(
                &format!("/FunctionType 4 /Domain [0 1 0 1] /Range [{range}]"),
                format!("{{ {body} }}").as_bytes(),
            )],
        );
        let painted = |bytes: Vec<u8>| {
            let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
            paint_color(&content(&out))
        };
        let (result, bytes) = ran(d, &plan(Some(model_target(Model::Rgb))));
        let report = result.unwrap_or_else(|e| panic!("{what}: {e}"));
        let inks = report.inks.expect("inks");
        assert_eq!(inks.definitions, 1, "{what}");
        assert!(
            !inks
                .warnings
                .iter()
                .any(|w| w.code == "inks.convert_nchannel"),
            "{what}: {:?}",
            inks.warnings
        );
        assert_eq!(
            space_entry(&bytes, 3, "CS2"),
            Some(Object::Name(ifpdf_model::Name::new("DeviceRGB"))),
            "{what}"
        );
        let plain = doc("", format!("{direct} 0 0 4 4 re f").as_bytes(), vec![]);
        let colors = plan(Some(model_target(Model::Rgb))).without_inks();
        let (result, plain) = ran(plain, &colors);
        result.expect("colors alone");
        let (got, want) = (painted(bytes), painted(plain));
        assert_eq!(got.len(), want.len(), "{what}: {got:?} and {want:?}");
        for (a, b) in got.iter().zip(&want) {
            assert!((a - b).abs() <= 0.002, "{what}: {got:?} and {want:?}");
        }
    }
}

/// A gray or RGB target with P of the model.
fn model_target(model: Model) -> ColorTarget {
    let mut target = target(P, P);
    target.model = model;
    target.destination = profile(match model {
        Model::Gray => "ifpdf-color/profiles/sGrey-v4.icc",
        _ => "ifpdf-color/profiles/sRGB.icc",
    });
    target
}

/// Numbers of the last colour operator of `text`: the colour the rectangle is painted with
/// (`ifpdf-inks` writes the initial colour of the new space after `cs` first).
fn paint_color(text: &str) -> Vec<f64> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let at = tokens
        .iter()
        .rposition(|t| matches!(*t, "g" | "rg" | "k" | "sc" | "scn"))
        .expect("a colour operator");
    let mut numbers: Vec<f64> = tokens[..at]
        .iter()
        .rev()
        .map_while(|t| t.parse().ok())
        .collect();
    numbers.reverse();
    numbers
}

/// Step 4.3 (decision 5): at gray and RGB every replaced definition leaves in the model's
/// Device space, no DeviceN. The numbers are those of the colors step alone on the tint
/// function's value painted directly in the alternate (a second road to the same answer:
/// the vector conversion), within the sampling of g (1024 nodes, 16 bits).
///
#[test]
fn gray_and_rgb_targets_compose() {
    let lab = "[/Lab << /WhitePoint [0.9505 1 1.089] >>]";
    for model in [Model::Gray, Model::Rgb] {
        let device = match model {
            Model::Gray => "DeviceGray",
            _ => "DeviceRGB",
        };
        for (alternate, c1, direct) in [
            ("/DeviceCMYK", "[0.1 0.8 0 0.05]", "0.05 0.4 0 0.025 k"),
            (lab, "[55 60 20]", "/CS1 cs 27.5 30 10 sc"),
            ("/DeviceRGB", "[0.9 0.2 0.3]", "0.45 0.1 0.15 rg"),
            ("/DeviceGray", "[0.6]", "0.3 g"),
        ] {
            let what = format!("{device}, {alternate}");
            let spot = doc(
                &format!(
                    "/Resources << /ColorSpace << /CS1 {} >> >>",
                    sep(alternate, c1)
                ),
                SPOT,
                vec![],
            );
            let (result, bytes) = ran(spot, &plan(Some(model_target(model))));
            let report = result.expect(&what);
            assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
            assert!(!bytes.windows(7).any(|w| w == b"DeviceN"), "{what}");
            // DeviceGray is left as it is at every model.
            let left = match alternate {
                "/DeviceGray" => "DeviceGray",
                _ => device,
            };
            assert_eq!(
                space_entry(&bytes, 3, "CS1"),
                Some(Object::Name(ifpdf_model::Name::new(left))),
                "{what}"
            );
            let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
            let got = paint_color(&content(&out));

            let plain = doc(
                &format!("/Resources << /ColorSpace << /CS1 {lab} >> >>"),
                format!("{direct} 0 0 4 4 re f").as_bytes(),
                vec![],
            );
            let (result, bytes) = ran(plain, &plan(Some(model_target(model))).without_inks());
            result.expect("colors alone");
            let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
            let want = paint_color(&content(&out));
            assert_eq!(got.len(), want.len(), "{what}: {got:?} and {want:?}");
            for (a, b) in got.iter().zip(&want) {
                assert!((a - b).abs() <= 0.002, "{what}: {got:?} and {want:?}");
            }
        }
    }
}

/// A replaced definition the pass does not reach, with its alternate off the target, is
/// converted in the context of uncalled streams (the default intent), not refused. Here:
/// an unused resource entry (`/CS2`) and the entry of a form nobody calls (`/CS3`), both
/// over Lab, beside a spot painted under `/Perceptual`. At every model the run succeeds
/// and both entries leave in the model's Device space. The form's content is a second road
/// to one answer: it equals the page content of a document that paints the same definition
/// with the default intent (at CMYK that page painted under `/Perceptual` has other
/// numbers, so the painted spot's intent is not carried over).
///
#[test]
fn unreached_definition_composed_with_default_intent() {
    let lab = "[/Lab << /WhitePoint [0.9505 1 1.089] >>]";
    let third = sep(lab, "[70 -20 30]").replace("SpotA", "SpotC");
    let paint = "/CS3 cs 0.5 scn 0 0 4 4 re f";
    let unreached = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {} /CS2 {} >> /XObject << /F 5 0 R >> >>",
                sep(lab, "[55 60 20]"),
                sep(lab, "[40 10 10]").replace("SpotA", "SpotB"),
            ),
            b"/Perceptual ri /CS1 cs 0.5 scn 0 0 4 4 re f",
            vec![stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 8 8] \
                     /Resources << /ColorSpace << /CS3 {third} >> >>"
                ),
                paint.as_bytes(),
            )],
        )
    };
    let painted = |prefix: &str, colors: &ColorTarget| {
        let d = doc(
            &format!("/Resources << /ColorSpace << /CS3 {third} >> >>"),
            format!("{prefix}{paint}").as_bytes(),
            vec![],
        );
        let (result, bytes) = ran(d, &plan(Some(colors.clone())));
        result.expect("painted");
        let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
        content(&out)
    };
    let form = ObjId { num: 5, r#gen: 0 };
    for (colors, device) in [
        (target(P, P), "DeviceCMYK"),
        (model_target(Model::Gray), "DeviceGray"),
        (model_target(Model::Rgb), "DeviceRGB"),
    ] {
        let (result, bytes) = ran(unreached(), &plan(Some(colors.clone())));
        result.unwrap_or_else(|e| panic!("{device}: {} {}", e.code, e.message));
        let device_name = Some(Object::Name(ifpdf_model::Name::new(device)));
        assert_eq!(space_entry(&bytes, 3, "CS2"), device_name, "{device}");
        let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
        let parsed = out.get(form).expect("get").expect("form");
        let ifpdf_model::Body::Stream(s) = &parsed.body else {
            panic!("not a stream");
        };
        let entry = s
            .dict
            .get(b"Resources")
            .and_then(Object::as_dict)
            .and_then(|r| r.get(b"ColorSpace"))
            .and_then(Object::as_dict)
            .and_then(|c| c.get(b"CS3"))
            .cloned();
        assert_eq!(entry, device_name, "{device}");
        let text = stream_text(&out, form);
        assert!(!text.contains("0.5 scn"), "{device}: {text}");
        let default = painted("", &colors);
        assert_eq!(text, default, "{device}");
        // The road tells the intents apart where the profiles do (P has both tables).
        if device == "DeviceCMYK" {
            assert_ne!(
                paint_color(&default),
                paint_color(&painted("/Perceptual ri ", &colors))
            );
        }
    }
}

#[test]
fn atomic_when_colors_refuse() {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
         /ColorSpace /DeviceRGB",
        &[255, 0, 0],
    );
    let d = doc(
        &format!(
            "/Resources << /ColorSpace << /CS1 {} >> /XObject << /Im1 5 0 R >> >>",
            sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
        ),
        b"/CS1 cs 0.5 scn 0 0 4 4 re f q 8 0 0 8 0 0 cm /Im1 Do Q",
        vec![image],
    );
    let before = saved(&d);
    let (result, after) = ran(d, &plan(Some(target(P, P))));
    assert!(result.is_err());
    assert_eq!(after, before);
}

#[test]
fn deterministic() {
    let make = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {} >> >>",
                sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
            ),
            b"0 1 0 rg 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
            vec![],
        )
    };
    let a = ran(make(), &plan(Some(target(P, P))));
    let b = ran(make(), &plan(Some(target(P, P))));
    assert!(a.0.is_ok());
    assert_eq!(a.1, b.1);
}

#[test]
fn default_gray_by_area() {
    let spot = sep("/DeviceGray", "[0.6]");
    let gray = icc("ifpdf-color/profiles/sGrey-v4.icc", 1);
    // One area: `/DefaultGray` and a spot with a DeviceGray alternate — the alternate is
    // converted through `/DefaultGray` and composed (decision 5): colors then inks.
    let make = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {spot} /DefaultGray [/ICCBased 5 0 R] >> >>"
            ),
            b"0.5 g 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
            vec![gray.clone()],
        )
    };
    let (result, bytes) = ran(make(), &plan(Some(target(P, P))));
    result.expect("same area");
    assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    assert_eq!(content(&out), two_step(make(), &target(P, P)).1);
    // `/DefaultGray` on p. 1, the spot colourant on p. 2 — conversion without a refusal.
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 4 0 R \
           /Resources << /ColorSpace << /DefaultGray [/ICCBased 5 0 R] >> >> >>"
            .to_vec(),
        stream("", b"0.5 g 0 0 8 8 re f"),
        gray,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 7 0 R \
             /Resources << /ColorSpace << /CS1 {spot} >> >> >>"
        )
        .into_bytes(),
        stream("", SPOT),
    ];
    let bytes = ifpdf_cos::testing::document(&objects);
    let d = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let report = ran(d, &plan(Some(target(P, P)))).0.expect("two pages");
    assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
}

/// The plates of page 1 (72 ppi, 8 bits) on the repository's P: the name and the samples;
/// `unavailable` — colourants without their own plates (the composite through the alternate, as
/// the stand).
fn plates(doc: &Document, unavailable: &[&str]) -> Vec<(String, Vec<u8>)> {
    plates_bpc(doc, unavailable, true)
}

/// [`plates`] with black point compensation `bpc` (the renderer's default is on, the
/// plan's off: a source colour the renderer converts through ICC needs the plan's).
fn plates_bpc(doc: &Document, unavailable: &[&str], bpc: bool) -> Vec<(String, Vec<u8>)> {
    let mut options = ifpdf_render::Options::new(72);
    options.bits = ifpdf_render::Bits::Eight;
    options.bpc = bpc;
    options.unavailable = unavailable.iter().map(|n| n.as_bytes().to_vec()).collect();
    options.profiles = ifpdf_render::Profiles::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        profile(P),
        profile(P),
    );
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| {
            let samples = match &plane.samples {
                ifpdf_render::Samples::U8(s) => s.clone(),
                ifpdf_render::Samples::U16(s) => s.iter().map(|v| (v >> 8) as u8).collect(),
            };
            (
                String::from_utf8_lossy(plane.name.as_bytes()).into_owned(),
                samples,
            )
        })
        .collect()
}

/// The output plates — the same colourants as in the composite of the source with the spot
/// colourants `spots` without their own plates, and in the samples outside the lower right 8×8
/// quadrant (RGB there) — ±1.
fn plates_close(source: &Document, out: &Document, spots: &[&str]) {
    let a = plates(source, spots);
    let b = plates(out, &[]);
    let names = |p: &[(String, Vec<u8>)]| p.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&a), names(&b));
    for ((name, x), (_, y)) in a.iter().zip(&b) {
        assert_eq!(x.len(), 64, "{name}");
        for (i, (u, v)) in x.iter().zip(y).enumerate() {
            if i / 8 >= 4 && i % 8 >= 4 {
                continue;
            }
            assert!(u.abs_diff(*v) <= 1, "{name} [{i}]: {u} and {v}");
        }
    }
}

/// The DeviceN function `[/SpotA /SpotB]` → DeviceCMYK: (a, b) → (a, b/2, 0, 0.1).
fn dn_function() -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.5 mul 0 0.1 }",
    )
}

#[test]
fn separation_and_devicen_plates_close_to_composite() {
    let make = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {} /CS2 [/DeviceN [/SpotA /SpotB] \
                 /DeviceCMYK 5 0 R] >> >>",
                sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
            ),
            b"0 1 0 rg 4 0 4 4 re f /CS1 cs 0.5 scn 0 0 4 4 re f \
              /CS2 cs 0.3 0.6 scn 0 4 8 4 re f",
            vec![dn_function()],
        )
    };
    let (result, bytes) = ran(make(), &plan(Some(target(P, P))));
    let report = result.expect("run");
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let text = content(&out);
    assert!(!text.contains(" rg"), "RGB is converted: {text}");
    assert!(text.contains("0.05 0.4 0 0.025 scn"), "{text}");
    assert!(text.contains("0.3 0.3 0 0.1 scn"), "{text}");
    assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(2));
    plates_close(&make(), &out, &["SpotA", "SpotB"]);
}

#[test]
fn image_and_shading_of_spot_translated() {
    let spot = sep("/DeviceCMYK", "[0.1 0.8 0 0.05]");
    let make = |spot: &str, extra: &str| {
        doc(
            &format!(
                "/Resources << /XObject << /Im1 5 0 R >> /Shading << /Sh1 6 0 R >> {extra} >>"
            ),
            b"0 1 0 rg 4 0 4 4 re f q 4 0 0 4 0 0 cm /Im1 Do Q q 0 4 8 4 re W n /Sh1 sh Q",
            vec![
                stream(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                     /ColorSpace 7 0 R",
                    &[64, 200],
                ),
                b"<< /ShadingType 2 /ColorSpace 7 0 R /Coords [0 0 8 0] /Function \
                  << /FunctionType 2 /Domain [0 1] /C0 [0.2] /C1 [0.9] /N 1 >> \
                  /Extend [true true] >>"
                    .to_vec(),
                spot.as_bytes().to_vec(),
                icc("ifpdf-color/profiles/sGrey-v4.icc", 1),
            ],
        )
    };
    let (result, bytes) = ran(make(&spot, ""), &plan(Some(target(P, P))));
    let report = result.expect("run");
    let inks = report.inks.as_ref().expect("inks");
    assert_eq!((inks.images, inks.shadings), (1, 1));
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    plates_close(&make(&spot, ""), &out, &["SpotA"]);
    // A DeviceGray alternate under `/DefaultGray` of the same area (decision 5): the image
    // and the shading of the spot equal colors then inks on the plates.
    let gray = sep("/DeviceGray", "[0.6]");
    let extra = "/ColorSpace << /DefaultGray [/ICCBased 8 0 R] >>";
    let (result, bytes) = ran(make(&gray, extra), &plan(Some(target(P, P))));
    let report = result.expect("under /DefaultGray");
    let inks = report.inks.as_ref().expect("inks");
    assert_eq!((inks.images, inks.shadings), (1, 1));
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let (two, _) = two_step(make(&gray, extra), &target(P, P));
    assert_eq!(plates(&out, &[]), plates(&two, &[]));
}

#[test]
fn devicen_with_colorants_has_no_color_entry() {
    let d = doc(
        "/Resources << /ColorSpace << /CS2 [/DeviceN [/SpotA /SpotB] /DeviceCMYK 5 0 R \
         << /Colorants << /SpotA [/Separation /SpotA /DeviceRGB << /FunctionType 2 \
         /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>] >> >>] >> >>",
        b"/CS2 cs 0.3 0.6 scn 0 0 8 8 re f",
        vec![dn_function()],
    );
    let (result, bytes) = ran(d, &plan(Some(target(P, P))));
    let report = result.expect("run");
    assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let cs2 = object(&out, 3)
        .as_dict()
        .and_then(|p| p.get(b"Resources"))
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"ColorSpace"))
        .and_then(Object::as_dict)
        .and_then(|c| c.get(b"CS2"))
        .cloned();
    assert_eq!(
        cs2,
        Some(Object::Name(ifpdf_model::Name::new("DeviceCMYK")))
    );
}

/// The warnings `inks.convert_overprint_zero` in the `run` result.
fn overprint_zero(report: &ifpdf_transform::Report) -> usize {
    report.inks.as_ref().map_or(0, |inks| {
        inks.warnings
            .iter()
            .filter(|w| w.code == "inks.convert_overprint_zero")
            .count()
    })
}

#[test]
fn overprint_zero_not_wrapped() {
    let make = |alternate: &str| {
        doc(
            &format!(
                "/Resources << /ExtGState << /GS1 << /OP true /op true /OPM 1 >> >> \
                 /ColorSpace << /CS1 {} >> >>",
                sep(alternate, "[0 0.8 0 0]")
            ),
            b"/GS1 gs /CS1 cs 0 scn 0 0 4 4 re f",
            vec![icc(PSO, 4)],
        )
    };
    // The warnings — as for `apply_untouched`; there are no DeviceN wrappers.
    let mut reference = make("/DeviceCMYK");
    let ticket = ifpdf_inks::Ticket {
        convert: Some(all()),
    };
    let inks_plan =
        ifpdf_inks::plan_with(&reference, &ticket, &ifpdf_inks::Limits::default()).expect("plan");
    let applied = ifpdf_inks::apply_untouched(&mut reference, &inks_plan, &EditOptions::default())
        .expect("apply");
    let expected = applied
        .warnings
        .iter()
        .filter(|w| w.code == "inks.convert_overprint_zero")
        .count();
    assert!(expected > 0);
    let (result, bytes) = ran(make("/DeviceCMYK"), &plan(Some(target(P, P))));
    let report = result.expect("run");
    assert_eq!(overprint_zero(&report), expected);
    assert_eq!(report.devicen + report.devicen_settings, 0, "{report:?}");
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    assert!(!content(&out).contains("DeviceN"));
    //
    //
    //
    //
    let composed = || {
        doc(
            "/Resources << /ExtGState << /GS1 << /OP true /op true /OPM 1 >> >> \
             /ColorSpace << /CS1 [/Separation /SpotA /DeviceRGB << /FunctionType 2 \
             /Domain [0 1] /C0 [1 1 1] /C1 [0.9 0.2 0.3] /N 1 >>] >> >>",
            b"/GS1 gs /CS1 cs 0 scn 0 0 4 4 re f",
            vec![],
        )
    };
    let (result, bytes) = ran(composed(), &plan(Some(target(P, P))));
    let report = result.expect("composed");
    assert!(overprint_zero(&report) > 0, "{report:?}");
    assert_eq!(report.devicen + report.devicen_settings, 0, "{report:?}");
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let text = content(&out);
    assert_eq!(text, two_step(composed(), &target(P, P)).1);
    assert!(!text.contains("DeviceN"));
    // ICC in the file = P = PSO: the count and the stream output — as for DeviceCMYK at the same
    // target.
    //
    let pso = target(PSO, PSO);
    let (device, device_bytes) = ran(make("/DeviceCMYK"), &plan(Some(pso.clone())));
    let device = device.expect("DeviceCMYK");
    let (icc_p, icc_bytes) = ran(make("[/ICCBased 5 0 R]"), &plan(Some(pso)));
    let icc_p = icc_p.expect("ICC = P");
    let page = |bytes: Vec<u8>| {
        content(&Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open"))
    };
    assert_eq!(page(icc_bytes), page(device_bytes));
    assert_eq!(overprint_zero(&icc_p), overprint_zero(&device));
    // The same colourant as a second definition with a DeviceCMYK alternate, `erase` (a zero erases
    // the whole trace): the colourant trace is the union of the traces of the definitions (the
    // `ifpdf-inks` survey); with ICC = P — the same as with DeviceCMYK.
    let two = |alternate: &str| {
        doc(
            &format!(
                "/Resources << /ExtGState << /GS1 << /OP true /op true /OPM 1 >> >> \
                 /ColorSpace << /CS1 {} /CS2 {} >> >>",
                sep(alternate, "[0 0.8 0 0]"),
                sep("/DeviceCMYK", "[0.5 0 0 0]")
            ),
            b"/GS1 gs /CS1 cs 1 scn 0 0 4 4 re f /CS2 cs 0 scn 4 4 4 4 re f",
            vec![icc(PSO, 4)],
        )
    };
    let mut erase = plan(Some(target(PSO, PSO)));
    erase.inks = Some(ifpdf_inks::Convert {
        overprint_zero: ifpdf_inks::OverprintZero::Erase,
        ..all()
    });
    let (device, device_bytes) = ran(two("/DeviceCMYK"), &erase);
    let (icc_p, icc_bytes) = ran(two("[/ICCBased 5 0 R]"), &erase);
    let (device, icc_p) = (device.expect("DeviceCMYK"), icc_p.expect("ICC = P"));
    assert_eq!(page(icc_bytes), page(device_bytes));
    assert_eq!(overprint_zero(&icc_p), overprint_zero(&device));
    assert!(overprint_zero(&device) > 0);
    assert_eq!(icc_p.devicen + icc_p.devicen_settings, 0);
}

#[test]
fn flatten_and_annotations_with_inks() {
    use ifpdf_content::edit::annots::{Annotations, GsKeys};
    let make = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {} >> >> /Annots [5 0 R]",
                sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
            ),
            SPOT,
            vec![
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 4 4] /F 4 /AP << /N 6 0 R >> >>"
                    .to_vec(),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 4 4] /Resources << >>",
                    b"0 0 1 rg 0 0 4 4 re f",
                ),
            ],
        )
    };
    for colors in [None, Some(target(P, P))] {
        let mut flatten = plan(colors.clone());
        flatten.flatten = Some(ifpdf_flatten::Flatten {
            ppi: 72,
            color: ifpdf_flatten::Color {
                gray: profile("ifpdf-color/profiles/sGrey-v4.icc"),
                rgb: profile("ifpdf-color/profiles/sRGB.icc"),
                cmyk: profile(P),
                target: ifpdf_flatten::Target::Cmyk,
                bpc: false,
                management: Default::default(),
            },
            annotations: ifpdf_flatten::Annotations::Render,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 32,
        });
        // Decision 5: flatten without rasters (no transparency) with inks — both steps.
        let (result, bytes) = ran(make(), &flatten);
        let report = result.expect("flatten without rasters");
        assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
        assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
        // With a raster: drawn after the inks, so no spot is left in it; a scope that leaves
        // the spot keeps its channel.
        for (separation, space, spots) in [(true, "DeviceCMYK", 0), (false, "DeviceN", 1)] {
            let d = doc(
                &format!(
                    "/Resources << /ColorSpace << /CS1 {} >> /ExtGState << /G1 << /ca 0.5 >> >> >>",
                    sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
                ),
                b"/G1 gs /CS1 cs 0.5 scn 0 0 4 4 re f",
                vec![],
            );
            let mut plan = flatten.clone();
            plan.inks_scope.separation = separation;
            let (result, bytes) = ran(d, &plan);
            let report = result
                .expect("flatten with a raster")
                .flatten
                .expect("flatten");
            assert_eq!(report.pages.len(), 1);
            assert_eq!(report.pages[0].spots.len(), spots);
            let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
            let image = out.get(report.images[0]).expect("get").expect("image");
            let ifpdf_model::Body::Stream(image) = &image.body else {
                panic!("the raster is a stream");
            };
            let found = image.dict.get(b"ColorSpace").expect("/ColorSpace");
            let found = match resolve(&out, found).expect("resolve").expect("space") {
                Object::Array(items) => items[0].clone(),
                name => name,
            };
            assert_eq!(found.as_name(), Some(space.as_bytes()));
        }
        let mut annotations = plan(colors);
        // Without `-dPreserveAnnots`: the annotation is removed — the step is non-empty; with spot
        // colourants — both steps.
        annotations.annotations = Some(Annotations::gs(&GsKeys {
            preserve: false,
            ..GsKeys::default()
        }));
        let (result, bytes) = ran(make(), &annotations);
        let report = result.expect("annotations");
        assert!(report.annotations.is_some());
        assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
    }
}

#[test]
fn atomic_when_inks_fail() {
    // A template with a broken name entry — `ticket.invalid`.
    let d = doc(
        &format!(
            "/Resources << /ColorSpace << /CS1 {} >> >>",
            sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
        ),
        b"0 1 0 rg 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
        vec![],
    );
    let before = saved(&d);
    let mut bad = plan(Some(target(P, P)));
    bad.inks = Some(ifpdf_inks::Convert {
        inks: vec!["Spot#zz".to_string()],
        ..Default::default()
    });
    let (result, after) = ran(d, &bad);
    assert_eq!(result.expect_err("ticket").code, "ticket.invalid");
    assert_eq!(after, before);
    // A stream shared by two pages is converted differently — `inks.convert_context`.
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 4 0 R \
             /Resources << /ColorSpace << /CS1 {} >> >> >>",
            sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
        )
        .into_bytes(),
        stream("", b"0 1 0 rg 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f"),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 4 0 R \
           /Resources << /ColorSpace << /CS1 /DeviceGray >> >> >>"
            .to_vec(),
    ];
    let bytes = ifpdf_cos::testing::document(&objects);
    let d = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let before = saved(&d);
    let (result, after) = ran(d, &plan(Some(target(P, P))));
    assert_eq!(result.expect_err("context").code, "inks.convert_context");
    assert_eq!(after, before);
}

#[test]
fn small_inks_limits_refused() {
    let d = doc(
        &format!(
            "/Resources << /ColorSpace << /CS1 {} >> >>",
            sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
        ),
        b"0 1 0 rg 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
        vec![],
    );
    let before = saved(&d);
    let small = ifpdf_inks::Limits {
        edit_memory: 1,
        ..Default::default()
    };
    let mut limits = Limits::default();
    limits.inks = Some(small);
    let mut d = d;
    let error = run(&mut d, &plan(Some(target(P, P))), &limits).expect_err("limit");
    assert_eq!(error.code, "pdf.limit");
    assert_eq!(saved(&d), before);
}

#[test]
fn non_printing_annotation_under_default() {
    // A non-printing annotation (a walk without calls): a spot colourant with a DeviceGray output
    // under its own `/DefaultGray` is left by the conversion and named: the inks step alone writes
    // it, as without `/DefaultGray`, where the conversion has nothing to do.
    let make = |defaults: &str| {
        doc(
            "/Annots [5 0 R]",
            b"0 1 0 rg 0 0 8 8 re f",
            vec![
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 4 4] /F 0 /AP << /N 6 0 R >> >>"
                    .to_vec(),
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 4 4] /Resources \
                         << /ColorSpace << /CS1 {} {defaults} >> >>",
                        sep("/DeviceGray", "[0.6]")
                    ),
                    SPOT,
                ),
                icc("ifpdf-color/profiles/sGrey-v4.icc", 1),
            ],
        )
    };
    let content = |d: &Document| {
        let form = d.value(ObjId { num: 6, r#gen: 0 }).expect("value");
        form.expect("form").stream().expect("stream").data.to_vec()
    };
    let mut plain = make("");
    let report = run(&mut plain, &plan(Some(target(P, P))), &Limits::default());
    let report = report.expect("no defaults");
    assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
    assert!(report.warnings.iter().all(|w| w.places != ["obj 6 0"]));
    let mut d = make("/DefaultGray [/ICCBased 7 0 R]");
    let report = run(&mut d, &plan(Some(target(P, P))), &Limits::default()).expect("held");
    assert_eq!(content(&d), content(&plain));
    let named = |w: &ifpdf_transform::Warning| {
        w.message.starts_with("not converted in full") && w.places == ["obj 6 0"]
    };
    assert!(report.warnings.iter().any(named), "{report}");
}

fn inks_outcome() -> String {
    let d = doc(
        &format!(
            "/Resources << /ColorSpace << /CS1 {} /CS2 [/DeviceN [/SpotA /SpotB] /DeviceCMYK \
             5 0 R] >> >>",
            sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
        ),
        b"0 1 0 rg 4 0 4 4 re f /CS1 cs 0.5 scn 0 0 4 4 re f /CS2 cs 0.3 0.6 scn 0 4 8 4 re f",
        vec![dn_function()],
    );
    let (result, bytes) = ran(d, &plan(Some(target(P, P))));
    let report = result.expect("run");
    let fnv = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{report:?}\nbytes {} {fnv:016x}", bytes.len())
}

#[test]
fn inks_deterministic_child() {
    if std::env::var_os("S152_P1G_CHILD").is_some() {
        println!("ИТОГ<<{}>>ИТОГ", inks_outcome());
    }
}

/// `inks` and `colors`: the same input and plan — the same bytes and `Report` in two
/// processes (principle 5).
#[test]
fn inks_deterministic_in_two_processes() {
    let exe = std::env::current_exe().expect("test");
    let out = std::process::Command::new(exe)
        .args([
            "inks_deterministic_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("S152_P1G_CHILD", "1")
        .output()
        .expect("the second process");
    let text = String::from_utf8_lossy(&out.stdout);
    let theirs = text
        .split("ИТОГ<<")
        .nth(1)
        .and_then(|t| t.split(">>ИТОГ").next())
        .expect("the result of the second process");
    assert_eq!(theirs, inks_outcome());
}

#[test]
fn spot_in_soft_mask() {
    // A spot colourant in a soft mask (the mask frame) with convertible `/Colorants`: conversion
    // with no false colour refusal, it has no colour entry.
    let d = doc(
        "/Resources << /ExtGState << /GS1 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
        b"/GS1 gs 0 0 0 1 k 0 0 8 8 re f",
        vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Group << /S /Transparency \
                 /CS /DeviceGray >> /Resources << /ColorSpace << /CS2 [/DeviceN [/SpotA /SpotB] \
                 /DeviceCMYK 6 0 R << /Colorants << /SpotA [/Separation /SpotA /DeviceRGB \
                 << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>] >> >>] >> >>",
                b"/CS2 cs 0.3 0.6 scn 0 0 8 8 re f",
            ),
            dn_function(),
        ],
    );
    let report = ran(d, &plan(Some(target(P, P)))).0.expect("mask");
    assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
    assert_eq!(report.operators, 0);
}

/// NChannel `[/Cyan /SpotA]`: the process components are interpreted in `/Process /ColorSpace`
/// (ISO 32000-2, Table 71). Not on P (ICC PSO) — the refusal 'not on destination' with a place,
/// bytes are the old ones; `/DeviceCMYK` — DeviceCMYK.
#[test]
fn nchannel_process_space_on_destination() {
    let make = |process: &str| {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS2 [/DeviceN [/Cyan /SpotA] /DeviceCMYK 6 0 R \
                 << /Subtype /NChannel /Process << /ColorSpace {process} /Components [/Cyan \
                 /Magenta /Yellow /Black] >> /Colorants << /SpotA {} >> >>] >> >>",
                sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
            ),
            b"/CS2 cs 0.4 0.5 scn 0 0 4 4 re f",
            vec![icc(PSO, 4), dn_function()],
        )
    };
    let d = make("[/ICCBased 5 0 R]");
    let before = saved(&d);
    let (result, after) = ran(d, &plan(Some(target(P, P))));
    let error = result.expect_err("process space PSO ≠ P");
    assert_eq!(
        (error.code.as_str(), error.message.as_str()),
        (code::NOT_READY, "inks alternate not on destination")
    );
    assert_eq!(error.places, ["obj 3 0 /Resources/ColorSpace/CS2"]);
    assert_eq!(after, before);
    let (result, bytes) = ran(make("/DeviceCMYK"), &plan(Some(target(P, P))));
    result.expect("process space DeviceCMYK");
    assert_eq!(space_entry(&bytes, 3, "CS2"), cmyk());
}

/// A soft mask with `/DefaultGray` in its own resources and a spot colourant with a DeviceGray
/// alternate: the colour leaves the mask's `/DefaultGray` byte for byte, the region does not change
/// — conversion with no refusal (ISO 32000-2 §8.6.5.6).
#[test]
fn mask_default_gray_kept() {
    let d = doc(
        "/Resources << /ExtGState << /GS1 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
        b"/GS1 gs 0 0 0 1 k 0 0 8 8 re f",
        vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Group << /S /Transparency \
                 /CS /DeviceGray >> /Resources 7 0 R",
                b"/CS1 cs 0.5 scn 0 0 8 8 re f",
            ),
            icc("ifpdf-color/profiles/sGrey-v4.icc", 1),
            format!(
                "<< /ColorSpace << /DefaultGray [/ICCBased 6 0 R] /CS1 {} >> >>",
                sep("/DeviceGray", "[0.6]")
            )
            .into_bytes(),
        ],
    );
    let before = space_entry(&saved(&d), 7, "DefaultGray");
    assert!(before.is_some());
    let (result, bytes) = ran(d, &plan(Some(target(P, P))));
    result.expect("mask");
    assert_eq!(space_entry(&bytes, 7, "DefaultGray"), before);
    assert_eq!(
        space_entry(&bytes, 7, "CS1"),
        Some(Object::Name(ifpdf_model::Name::new("DeviceGray")))
    );
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let text = stream_text(&out, ObjId { num: 5, r#gen: 0 });
    assert!(text.contains("0.3 scn"), "{text}");
}

/// A default space in the resources of a mask form, with plain colours and with a replaced ink over
/// the Device space, the ink also in an image, a shading, a pattern and set in a form the mask
/// calls. The plain colours stay, those a nested mask inherits too. An ink that stays in the Device
/// space has the numbers of its tint function, for the same default space to read; one that leaves
/// it is converted from the default space, as one that names the profile as its alternate.
///
#[test]
fn defaults_of_a_mask_form_with_inks() {
    const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
    const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
    let gray = ("DeviceGray", "g", "DefaultGray", "0.6", "0.3 scn");
    let rgb = (
        "DeviceRGB",
        "rg",
        "DefaultRGB",
        "0.4 0.3 0.7",
        "0.2 0.15 0.35 scn",
    );
    let cmyk = (
        "DeviceCMYK",
        "k",
        "DefaultCMYK",
        "0.2 0.4 0.1 0.3",
        "0.1 0.2 0.05 0.15 scn",
    );
    for ((family, op, key, tone, half), rel, model, group, stays) in [
        (gray, SGREY, Model::Cmyk, "DeviceGray", true),
        (rgb, SRGB, Model::Rgb, "DeviceRGB", true),
        (cmyk, P, Model::Cmyk, "DeviceGray", true),
        (rgb, SRGB, Model::Gray, "DeviceGray", false),
        (cmyk, PSO, Model::Gray, "DeviceGray", false),
    ] {
        let what = format!("/{key} {rel} to {model:?}");
        let plain = format!("{tone} {op}");
        let written = |alternate: &str| {
            let ink = sep(alternate, &format!("[{tone}]"));
            let form = "/Type /XObject /Subtype /Form /BBox [0 0 8 8]";
            let mask = format!("{form} /Group << /S /Transparency /CS /{group} >>");
            let shading = format!(
                "<< /ShadingType 2 /ColorSpace {ink} /Coords [0 0 8 0] /Function \
                 << /FunctionType 2 /Domain [0 1] /C0 [0.2] /C1 [0.9] /N 1 >> >>"
            );
            let d = doc(
                "/Resources << /ExtGState << /GS1 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
                b"/GS1 gs 0 0 0 1 k 0 0 8 8 re f",
                vec![
                    stream(
                        &format!("{mask} /Resources 7 0 R"),
                        format!(
                            "{plain} 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f /F1 Do /Im1 Do \
                             /Sh1 sh /Pattern cs /P1 scn 0 0 2 2 re f {plain} /GS2 gs 0 0 1 1 re f"
                        )
                        .as_bytes(),
                    ),
                    icc(rel, tone.split(' ').count() as u8),
                    format!(
                        "<< /ColorSpace << /{key} [/ICCBased 6 0 R] /CS1 {ink} >> /ExtGState \
                         << /GS2 << /SMask << /S /Luminosity /G 9 0 R >> >> >> /XObject << /F1 8 0 \
                         R /Im1 10 0 R >> /Shading << /Sh1 11 0 R >> /Pattern << /P1 \
                         << /PatternType 2 /Shading 11 0 R >> >> >>"
                    )
                    .into_bytes(),
                    stream(form, b"0.5 scn 4 4 4 4 re f"),
                    stream(&mask, b"0 0 8 8 re f"),
                    stream(
                        &format!(
                            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                             /ColorSpace {ink}"
                        ),
                        &[60, 180],
                    ),
                    shading.into_bytes(),
                ],
            );
            let before = space_entry(&saved(&d), 7, key);
            let colors = match model {
                Model::Cmyk => target(P, P),
                _ => model_target(model),
            };
            let (result, bytes) = ran(d, &plan(Some(colors)));
            result.unwrap_or_else(|e| panic!("{what}, {alternate}: {e:?}"));
            assert_eq!(space_entry(&bytes, 7, key), before, "{what}");
            let space = space_entry(&bytes, 7, "CS1");
            let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
            let [mask, form, nested] =
                [5, 8, 9].map(|num| stream_text(&out, ObjId { num, r#gen: 0 }));
            assert_eq!(mask.matches(&plain).count(), 2, "{what}: {mask}");
            assert_eq!(nested.trim(), "0 0 8 8 re f", "{what}");
            (space, mask, form)
        };
        let (space, mask, form) = written(&format!("/{family}"));
        if stays {
            let name = Object::Name(ifpdf_model::Name::new(family));
            assert_eq!(space, Some(name), "{what}");
            assert!(
                mask.contains(half) && form.contains(half),
                "{what}: {mask}, {form}"
            );
        } else {
            let named = written("[/ICCBased 6 0 R]");
            assert_eq!((space, mask, form), named, "{what}");
        }
    }
}

/// An ICC alternate = P under a PSO `/DefaultCMYK` in the same region: a refusal — by the alternate
/// after substitution, not by the region: conversion with no refusal, `/DefaultCMYK` is removed by
/// the colour step, the spot colourant — f(t) in DeviceCMYK.
///
#[test]
fn icc_p_alternate_under_default_cmyk() {
    let d = doc(
        &format!(
            "/Resources << /ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] /CS1 {} >> >>",
            sep("[/ICCBased 6 0 R]", "[0.1 0.8 0 0.05]")
        ),
        b"0 0 0 1 k 0 0 8 8 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
        vec![icc(PSO, 4), icc(P, 4)],
    );
    let (result, bytes) = ran(d, &plan(Some(target(P, P))));
    result.expect("ICC = P under /DefaultCMYK");
    assert_eq!(space_entry(&bytes, 3, "DefaultCMYK"), None);
    assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let text = content(&out);
    assert!(text.contains("0.05 0.4 0 0.025 scn"), "{text}");
}

#[test]
fn inks_scope_filters_definitions() {
    // Decision 6: a definition the scope rejects is left to colors: the spot stays, its
    // alternate converted; an admitted one goes to process.
    let make = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {} /CS2 {} >> >>",
                sep("[/Lab << /WhitePoint [0.9505 1 1.089] >>]", "[55 60 20]"),
                sep("/DeviceCMYK", "[0.1 0.8 0 0.05]").replace("SpotA", "SpotB")
            ),
            b"/CS1 cs 0.5 scn 0 0 4 4 re f /CS2 cs 0.5 scn 4 0 4 4 re f",
            vec![],
        )
    };
    let separation = |bytes: &[u8], name: &str| match space_entry(bytes, 3, name) {
        Some(Object::Array(items)) => {
            items.first().and_then(Object::as_name).map(<[u8]>::to_vec)
                == Some(b"Separation".to_vec())
                && items.get(2) == cmyk().as_ref()
        }
        _ => false,
    };
    let mut only = plan(Some(target(P, P)));
    only.inks_scope.cmyk_alternate_only = true;
    let (result, bytes) = ran(make(), &only);
    result.expect("cmyk alternate only");
    assert!(
        separation(&bytes, "CS1"),
        "Lab spot stays a spot, alternate DeviceCMYK"
    );
    assert_eq!(space_entry(&bytes, 3, "CS2"), cmyk());
    // Without the filter both go to process.
    let (result, bytes) = ran(make(), &plan(Some(target(P, P))));
    result.expect("default scope");
    assert_eq!(space_entry(&bytes, 3, "CS1"), cmyk());
    assert_eq!(space_entry(&bytes, 3, "CS2"), cmyk());
    // DeviceN only: both Separations stay spots.
    let mut device_n = plan(Some(target(P, P)));
    device_n.inks_scope.separation = false;
    let (result, bytes) = ran(make(), &device_n);
    result.expect("DeviceN only");
    assert!(separation(&bytes, "CS1") && separation(&bytes, "CS2"));
}

#[test]
fn composition_in_two_intents_refused() {
    // Decision 5: one written result per definition. A Lab alternate painted under two
    // intents gives two compositions: `transform.context`, document bytes unchanged. One
    // intent alone composes.
    let make = |content: &[u8]| {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS1 {} >> >>",
                sep("[/Lab << /WhitePoint [0.9505 1 1.089] >>]", "[55 60 20]")
            ),
            content,
            vec![],
        )
    };
    let two = b"/Perceptual ri /CS1 cs 0.5 scn 0 0 4 4 re f \
                /RelativeColorimetric ri /CS1 cs 0.5 scn 4 0 4 4 re f";
    let d = make(two);
    let before = saved(&d);
    let (result, after) = ran(d, &plan(Some(target(P, P))));
    let error = result.expect_err("two intents");
    assert_eq!(
        (error.code.as_str(), error.message.as_str()),
        (code::CONTEXT, "inks alternate in different contexts")
    );
    assert_eq!(after, before);
    let one = b"/Perceptual ri /CS1 cs 0.5 scn 0 0 4 4 re f /CS1 cs 0.5 scn 4 0 4 4 re f";
    assert!(ran(make(&one[..]), &plan(Some(target(P, P)))).0.is_ok());
}

/// Decision 5: one written result per definition. A definition with a DeviceGray alternate
/// shared by a page with `/DefaultGray` (the alternate is converted and composed) and a
/// page without it (the alternate stays as it is) has two results: `transform.context`,
/// document bytes unchanged; without the second page's paint it composes.
#[test]
fn composed_and_as_is_contexts_refused() {
    let make = |second: &[u8]| {
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 2 /Kids [3 0 R 6 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 4 0 R /Resources \
               << /ColorSpace << /CS1 8 0 R /DefaultGray [/ICCBased 5 0 R] >> >> >>"
                .to_vec(),
            stream("", SPOT),
            icc("ifpdf-color/profiles/sGrey-v4.icc", 1),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 7 0 R \
               /Resources << /ColorSpace << /CS1 8 0 R >> >> >>"
                .to_vec(),
            stream("", second),
            sep("/DeviceGray", "[0.6]").into_bytes(),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    let d = make(SPOT);
    let before = saved(&d);
    let (result, after) = ran(d, &plan(Some(target(P, P))));
    let error = result.expect_err("two contexts");
    assert_eq!(
        (error.code.as_str(), error.message.as_str()),
        (code::CONTEXT, "inks alternate in different contexts")
    );
    assert_eq!(after, before);
    let (result, _) = ran(make(b"0 0 4 4 re f"), &plan(Some(target(P, P))));
    // Both resource entries of the one definition are replaced.
    assert_eq!(
        result.expect("one context").inks.map(|i| i.definitions),
        Some(2)
    );
}

/// The pass looks a colour space up among the replaced inks spaces met so far, so many
/// definitions times many operators must count against `Limits::work`. Two pages of the
/// same operators: one definition used 1 000 times passes a work limit that 200 definitions
/// used 5 times each exceed — `pdf.limit`, the document bytes unchanged.
///
#[test]
fn replaced_spaces_scan_is_charged() {
    let page = |definitions: usize| {
        let spaces: String = (0..definitions)
            .map(|i| format!("/C{i} [/Separation /Spot{i} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.1 0.8 0 0.05] /N 1 >>] "))
            .collect();
        let content: String = (0..1000)
            .map(|i| format!("/C{} cs 0.5 scn 0 0 4 4 re f ", i % definitions))
            .collect();
        doc(
            &format!("/Resources << /ColorSpace << {spaces}>> >>"),
            content.as_bytes(),
            vec![],
        )
    };
    let mut limits = Limits::default();
    limits.work = 60_000;
    let mut one = page(1);
    run(&mut one, &plan(Some(target(P, P))), &limits).expect("one definition");
    let mut many = page(200);
    let before = saved(&many);
    let error = run(&mut many, &plan(Some(target(P, P))), &limits).expect_err("200 definitions");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert_eq!(saved(&many), before);
    // The 200 definitions are not the cost by themselves: with the default limit they pass.
    run(&mut many, &plan(Some(target(P, P))), &Limits::default()).expect("default limits");
}

/// The alternate map is keyed by the definition: two definitions with equal direct tint
/// dictionaries and different alternates (DeviceCMYK, kept as it is; ICC off P, composed),
/// painted from two holders (the page and a form it calls), convert each by its own
/// alternate. Each paints the numbers it has in a document without the other definition,
/// and the two differ.
#[test]
fn equal_tint_records_of_two_holders_do_not_share_a_composition() {
    let c1 = "[0.34 1 0 0]";
    let first = sep("/DeviceCMYK", c1);
    let form = || {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8] \
                 /Resources << /ColorSpace << /CS2 {} >> >>",
                sep("[/ICCBased 5 0 R]", c1).replace("SpotA", "SpotB")
            ),
            b"/CS2 cs 0.5 scn 4 4 4 4 re f",
        )
    };
    let both = doc(
        &format!("/Resources << /ColorSpace << /CS1 {first} >> /XObject << /F 6 0 R >> >>"),
        b"/CS1 cs 0.5 scn 0 0 4 4 re f /F Do",
        vec![icc(PSO, 4), form()],
    );
    let page_alone = doc(
        &format!("/Resources << /ColorSpace << /CS1 {first} >> >>"),
        b"/CS1 cs 0.5 scn 0 0 4 4 re f",
        vec![icc(PSO, 4)],
    );
    let form_alone = doc(
        "/Resources << /XObject << /F 6 0 R >> >>",
        b"/F Do",
        vec![icc(PSO, 4), form()],
    );
    let converted = |source: Document, what: &str| {
        let (result, bytes) = ran(source, &plan(Some(target(P, P))));
        result.expect(what);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    let form_id = ObjId { num: 6, r#gen: 0 };
    let want_page = paint_color(&content(&converted(page_alone, "the page alone")));
    let want_form = paint_color(&stream_text(
        &converted(form_alone, "the form alone"),
        form_id,
    ));
    assert_ne!(want_page, want_form, "the two alternates give one colour");
    let out = converted(both, "both definitions");
    let text = content(&out);
    let page = text.split("/F Do").next().expect("page part");
    assert_eq!(paint_color(page), want_page, "{text}");
    assert_eq!(paint_color(&stream_text(&out, form_id)), want_form);
}

const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] >>]";

/// The largest difference of two renders over all plates and samples; the plates are the
/// same inks.
fn plates_apart(a: &[(String, Vec<u8>)], b: &[(String, Vec<u8>)]) -> u8 {
    let names = |p: &[(String, Vec<u8>)]| p.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(a), names(b));
    a.iter()
        .zip(b)
        .flat_map(|((_, x), (_, y))| x.iter().zip(y).map(|(u, v)| u.abs_diff(*v)))
        .max()
        .unwrap_or(0)
}

/// `/CS1` painted at tints 1/8 … 1 in eight columns over rows 1…7, under the Perceptual
/// intent: the composition is the one of the place, not the default one.
fn strips() -> String {
    let mut text = String::from("/Perceptual ri /CS1 cs");
    for i in 0..8 {
        text.push_str(&format!(" {} scn {i} 1 1 7 re f", f64::from(i + 1) / 8.0));
    }
    text
}

/// The refusal of «Ruling 5, replaced after the measurement».
const KEPT_FRAME: &str = "not supported yet: replaced ink with an alternate off the target inside a kept \
                          non-target frame";

/// A transparency-group form with the attributes `group` and the content `body`, its
/// resources object 6.
fn group_form(group: &str, body: &str) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Group << /S /Transparency {group} \
             >> /Resources 6 0 R"
        ),
        body.as_bytes(),
    )
}

/// A document whose object 5 is a transparency-group form with the attributes `group`
/// and the content `body`, its resources object 6 with `/CS1` = `spot` and `extra`.
fn framed(
    page: &str,
    content: &[u8],
    group: &str,
    body: &str,
    spot: &str,
    extra: &str,
) -> Document {
    framed_with(page, content, group, body, spot, extra, vec![])
}

/// [`framed`] with the objects `more` from number 8.
fn framed_with(
    page: &str,
    content: &[u8],
    group: &str,
    body: &str,
    spot: &str,
    extra: &str,
    more: Vec<Vec<u8>>,
) -> Document {
    let mut rest = vec![
        group_form(group, body),
        format!("<< /ColorSpace << /CS1 {spot} >> {extra} >>").into_bytes(),
        group_form("/I true /CS /DeviceCMYK", &strips()),
    ];
    rest.extend(more);
    doc(page, content, rest)
}

const MASK_PAGE: &str =
    "/Resources << /ExtGState << /GS1 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>";
const MASK_CONTENT: &[u8] = b"/GS1 gs 0 0 0 1 k 0 0 8 8 re f";
/// The frame's own colour operator: the colours step leaves it byte for byte.
const OWN: &str = "1 0 0 rg 0 0 8 1 re f ";

/// «Ruling 5, replaced after the measurement», (i): a replaced definition whose
/// alternate is off the target (Lab), painted inside a luminosity mask over a gray or an
/// RGB group, is refused by name before any edit: composed there, its numbers would be
/// converted once more by the reader and the colour would move (up to 88 levels in a
/// mask). The refusal wins when the page paints the same definition too.
///
///
/// S1: the same for an ink colour the caller set and the frame paints by inheritance
/// (the place is the frame's operator). M1: the roads other than `cs` in the frame's own
/// stream (`sh`, an isolated group of another space inside a mask over a DeviceCMYK
/// group). M2: at a gray target a DeviceCMYK group is not the target's own space.
///
#[test]
fn composed_ink_in_kept_frame_of_another_space_refused() {
    let spot = sep(LAB, "[55 60 20]");
    let body = format!("{OWN}{}", strips());
    let mask = |group: &str| framed(MASK_PAGE, MASK_CONTENT, group, &body, &spot, "");
    let both = || {
        framed(
            &format!(
                "/Resources << /ColorSpace << /CS1 {spot} >> /ExtGState << /GS1 << /SMask << \
                 /S /Luminosity /G 5 0 R >> >> >> >>"
            ),
            format!("{} /GS1 gs 0 0 0 1 k 0 0 8 8 re f", strips()).as_bytes(),
            "/CS /DeviceGray",
            &body,
            &spot,
            "",
        )
    };
    let colors = || plan(Some(target(P, P)));
    // The caller sets the ink, the frame paints with `body`.
    let inherited_mask = |body: &str| {
        framed(
            &format!(
                "/Resources << /ColorSpace << /CS1 {spot} >> /ExtGState << /GS1 << /SMask << \
                 /S /Luminosity /G 5 0 R >> >> >> >>"
            ),
            b"/CS1 cs 0.5 scn /GS1 gs 0 0 8 8 re f",
            "/CS /DeviceGray",
            body,
            &spot,
            "",
        )
    };
    // Objects 8 and 9: a holder of the ink space (object 9) painted by the frame.
    let held =
        |page: &str, content: &[u8], group: &str, body: &str, extra: &str, holder: Vec<u8>| {
            framed_with(
                page,
                content,
                group,
                body,
                &spot,
                extra,
                vec![holder, spot.clone().into_bytes()],
            )
        };
    let shading = b"<< /ShadingType 2 /ColorSpace 9 0 R /Coords [0 0 8 0] /Function << \
                    /FunctionType 2 /Domain [0 1] /C0 [0.2] /C1 [0.9] /N 1 >> /Extend [true true] >>"
        .to_vec();
    let gray = || plan(Some(model_target(Model::Gray)));
    let cases = [
        ("mask, gray group", mask("/CS /DeviceGray"), colors(), 1),
        ("mask, RGB group", mask("/CS /DeviceRGB"), colors(), 1),
        ("mask, no group space", mask(""), colors(), 1),
        ("mask and the page", both(), colors(), 1),
        (
            "inherited paint, gray mask",
            inherited_mask("0 0 8 8 re f"),
            colors(),
            1,
        ),
        (
            "sh, gray mask",
            held(
                MASK_PAGE,
                MASK_CONTENT,
                "/CS /DeviceGray",
                "/Sh1 sh",
                "/Shading << /Sh1 8 0 R >>",
                shading,
            ),
            colors(),
            1,
        ),
        (
            "isolated RGB group in a mask over DeviceCMYK",
            framed_with(
                MASK_PAGE,
                MASK_CONTENT,
                "/CS /DeviceCMYK",
                "/G Do",
                &spot,
                "/XObject << /G 8 0 R >>",
                vec![group_form("/I true /CS /DeviceRGB", &strips())],
            ),
            colors(),
            1,
        ),
        (
            "gray target, mask over DeviceCMYK",
            mask("/CS /DeviceCMYK"),
            gray(),
            1,
        ),
    ];
    // Every row is judged; the rows that fail are named together.
    let mut failed: Vec<String> = Vec::new();
    for (what, d, plan, places) in cases {
        let before = saved(&d);
        let (result, after) = ran(d, &plan);
        let Err(error) = result else {
            failed.push(format!("{what}: no refusal"));
            continue;
        };
        if (error.code.as_str(), error.message.as_str()) != (code::NOT_READY, KEPT_FRAME) {
            failed.push(format!("{what}: {} «{}»", error.code, error.message));
        }
        // Every place is an operator of the frame's stream, the innermost group's in the
        // nested row.
        let frame = if what.starts_with("isolated") {
            "obj 8 0 "
        } else {
            "obj 5 0 "
        };
        if error.places.len() != places || !error.places.iter().all(|p| p.starts_with(frame)) {
            failed.push(format!("{what}: places {:?}", error.places));
        }
        if after != before {
            failed.push(format!("{what}: bytes changed"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    // An alternate on the target is not composed: rewritten inside the frame with
    // the numbers of the tint function, no refusal.
    let on_target = sep("/DeviceCMYK", "[0.1 0.8 0 0.05]");
    let d = framed(
        MASK_PAGE,
        MASK_CONTENT,
        "/CS /DeviceGray",
        &body,
        &on_target,
        "",
    );
    let (result, bytes) = ran(d, &colors());
    result.expect("an alternate on the target");
    assert_eq!(space_entry(&bytes, 6, "CS1"), cmyk());
}

/// «Ruling 5, replaced after the measurement», (ii): where the nearest effective group of
/// the paint is the target's own space the definition is composed as on the page. The
/// frame's own colour operator stays byte for byte, the ink's part of the stream is
/// exactly what the page case writes (the paints carry the Perceptual intent: the
/// composition is the one of the place). The render of the page case against the source
/// composite is within ±1; a mask over a DeviceCMYK group is checked by its bytes only.
#[test]
fn composed_ink_in_kept_frame_of_the_target_space() {
    let spot = sep(LAB, "[55 60 20]");
    let apart = |source: &Document, out: &Document| {
        plates_apart(
            &plates_bpc(source, &["SpotA"], false),
            &plates_bpc(out, &[], false),
        )
    };
    let page = || {
        doc(
            &format!("/Resources << /ColorSpace << /CS1 {spot} >> >>"),
            strips().as_bytes(),
            vec![],
        )
    };
    let (result, bytes) = ran(page(), &plan(Some(target(P, P))));
    result.expect("the page case");
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let on_page = content(&out);
    assert!(!on_page.contains("0.5 scn"), "{on_page}");
    assert!(apart(&page(), &out) <= 1, "the page case");

    // A luminosity mask over a DeviceCMYK group: composed, the same relation of bytes. Its
    // render is not compared: ISO 32000-2 §11.5.3 converts the group's colour «to
    // luminosity … depending on the group's colour space», and `ifpdf-render` takes the
    // luminosity of the source's Lab paint without the group's DeviceCMYK (measured 57
    // levels).
    let body = format!("{OWN}{}", strips());
    let mask = || framed(MASK_PAGE, MASK_CONTENT, "/CS /DeviceCMYK", &body, &spot, "");
    let (result, bytes) = ran(mask(), &plan(Some(target(P, P))));
    let report = result.expect("mask");
    assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
    assert_eq!(space_entry(&bytes, 6, "CS1"), cmyk());
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    assert_eq!(
        stream_text(&out, ObjId { num: 5, r#gen: 0 }),
        format!("{OWN}{on_page}")
    );

    // «the target's own space» is the model's, not DeviceCMYK. At a gray target a mask
    // over a DeviceGray group is composed: the ink's part of the mask's stream is what the
    // page case writes at that target.
    let gray = || plan(Some(model_target(Model::Gray)));
    let (result, bytes) = ran(page(), &gray());
    result.expect("the page case at gray");
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    let on_gray_page = content(&out);
    assert!(!on_gray_page.contains("0.5 scn"), "{on_gray_page}");
    let gray_mask = framed(MASK_PAGE, MASK_CONTENT, "/CS /DeviceGray", &body, &spot, "");
    let (result, bytes) = ran(gray_mask, &gray());
    let report = result.expect("gray target, mask over DeviceGray");
    assert_eq!(report.inks.as_ref().map(|i| i.definitions), Some(1));
    assert_eq!(
        space_entry(&bytes, 6, "CS1"),
        Some(Object::Name(ifpdf_model::Name::new("DeviceGray")))
    );
    let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    assert_eq!(
        stream_text(&out, ObjId { num: 5, r#gen: 0 }),
        format!("{OWN}{on_gray_page}")
    );
}

/// Whether the raster sample at (row from the top, column) is inside a box.
type Inside = fn(usize, usize) -> bool;

/// An image and a type 2 shading of a composed spot over Lab against the source
/// composite (the ink without a plate), by T13 in the box of each object, as written
/// for sampled data.
#[test]
fn image_and_shading_of_composed_lab_spot() {
    for c1 in ["[55 60 20]", "[70 -40 50]", "[30 20 -60]", "[90 0 0]"] {
        let make = || {
            doc(
                "/Resources << /XObject << /Im1 5 0 R >> /Shading << /Sh1 6 0 R >> >>",
                b"q 4 0 0 4 0 0 cm /Im1 Do Q q 0 4 8 4 re W n /Sh1 sh Q",
                vec![
                    stream(
                        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                         /ColorSpace 7 0 R",
                        &[64, 200],
                    ),
                    b"<< /ShadingType 2 /ColorSpace 7 0 R /Coords [0 0 8 0] /Function \
                      << /FunctionType 2 /Domain [0 1] /C0 [0.2] /C1 [0.9] /N 1 >> \
                      /Extend [true true] >>"
                        .to_vec(),
                    sep(LAB, c1).into_bytes(),
                ],
            )
        };
        let plan = plan(Some(target(P, P)));
        let (result, bytes) = ran(make(), &plan);
        let report = result.expect(c1);
        let inks = report.inks.as_ref().expect("inks");
        assert_eq!((inks.images, inks.shadings), (1, 1), "{c1}");
        assert_eq!(space_entry(&bytes, 3, "CS1"), None);
        let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
        let source = delta_e::composite(&make(), &plan, &["SpotA"]);
        let converted = delta_e::pixels(&out, &plan);
        assert_eq!(source.len(), 64);
        // Raster rows from the top: the shading is rows 0…3, the image rows 4…7 of columns
        // 0…3.
        let boxed = |pixels: &[[u16; 4]], inside: Inside| {
            let picked: Vec<[u16; 4]> = pixels
                .iter()
                .enumerate()
                .filter(|(i, _)| inside(i / 8, i % 8))
                .map(|(_, pixel)| *pixel)
                .collect();
            picked
        };
        let boxes: [(&str, Inside); 2] = [
            ("shading", |row, _| row < 4),
            ("image", |row, column| row >= 4 && column < 4),
        ];
        for (what, inside) in boxes {
            let (a, b) = (boxed(&source, inside), boxed(&converted, inside));
            assert!(a.iter().any(|p| *p != [0; 4]), "{c1} {what}: no paint");
            if let Err(e) = delta_e::t13(&a, &b) {
                panic!("{c1} {what}: {e}");
            }
        }
    }
}

/// A form sets a tint in the caller's ink space (`scn` without `cs`); the definition has a
/// DeviceGray alternate under the page's `/DefaultGray`, so the inherited space carries the
/// substituted alternate and the map holds the definition by the file's one. The definition
/// cannot be told: the named refusal, not a guess; the document bytes stay.
///
#[test]
fn inherited_ink_color_of_unknown_definition_refused() {
    let d = doc(
        &format!(
            "/Resources << /ColorSpace << /DefaultGray [/ICCBased 6 0 R] /CS1 {} >> /XObject \
             << /F 5 0 R >> >>",
            sep("/DeviceGray", "[0.6]")
        ),
        b"/CS1 cs /F Do",
        vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8]",
                b"0.5 scn 0 0 4 4 re f",
            ),
            icc("ifpdf-color/profiles/sGrey-v4.icc", 1),
        ],
    );
    let before = saved(&d);
    let (result, after) = ran(d, &plan(Some(target(P, P))));
    let error = result.expect_err("the definition of the inherited colour is not known");
    assert_eq!(
        (error.code.as_str(), error.message.as_str()),
        (
            "inks.convert_context",
            "inherited ink color: the alternate of its definition is not known"
        )
    );
    assert_eq!(after, before);
}

/// A form that a soft mask shares is copied for the page, while the inks step would write its
/// replaced definition into the source: refused, the document is unchanged.
#[test]
fn definition_in_a_form_shared_with_a_mask_refused() {
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 10 10]";
    let mut d = doc(
        "/Resources << /XObject << /F 6 0 R >> /ExtGState << /GS1 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
        b"q /GS1 gs 0 g 0 0 4 4 re f Q /F Do",
        vec![
            stream(
                &format!(
                    "{form} /Group << /S /Transparency /CS /DeviceCMYK >> /Resources << /XObject << /F 6 0 R >> >>"
                ),
                b"/F Do",
            ),
            stream(
                &format!(
                    "{form} /Resources << /ColorSpace << /CS1 {} >> >>",
                    sep("/DeviceCMYK", "[0.1 0.8 0 0.05]")
                ),
                b"0 1 0 rg 4 0 4 4 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
            ),
        ],
    );
    let before = saved(&d);
    let error = run(&mut d, &plan(Some(target(P, P))), &Limits::default()).expect_err("shared");
    assert_eq!(error.code, code::NOT_READY, "{error:?}");
    assert_eq!(error.message, "inks edit an object copied for the region");
    assert_eq!(saved(&d), before, "the document is changed");
}

/// An image with `/CS` alone is converted as its twin with `/ColorSpace`, with a target too. An
/// image over Lab that is never painted: only the scan of the places written by the ink step finds
/// its definition. A painted one over DeviceGray under `/DefaultGray`: the pass gives the
/// composition by the definition of the image, and without it the gray of the source stays.
#[test]
fn image_with_an_abbreviated_color_space() {
    let lab = sep("[/Lab << /WhitePoint [0.9642 1 0.8249] >>]", "[60 40 -30]");
    for (alternate, draw, spaces) in [
        (lab, "0 0 0 1 k 0 0 4 4 re f", ""),
        (
            sep("/DeviceGray", "[0.6]"),
            "q 8 0 0 8 0 0 cm /Im1 Do Q",
            "/ColorSpace << /DefaultGray [/ICCBased 6 0 R] >>",
        ),
    ] {
        let converted = |key: &str| {
            let image = stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                     {key} {alternate}"
                ),
                &[64, 200],
            );
            let gray = icc("ifpdf-color/profiles/sGrey-v4.icc", 1);
            let d = doc(
                &format!("/Resources << /XObject << /Im1 5 0 R >> {spaces} >>"),
                draw.as_bytes(),
                vec![image, gray],
            );
            let (result, bytes) = ran(d, &plan(Some(target(P, P))));
            result.unwrap_or_else(|e| panic!("{key} {alternate}: {} {}", e.code, e.message));
            let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
            let parsed = out.get(ObjId { num: 5, r#gen: 0 }).expect("get");
            let ifpdf_model::Body::Stream(s) = &parsed.expect("object").body else {
                panic!("not a stream");
            };
            assert!(s.dict.get(b"CS").is_none(), "{key} {alternate}");
            resolve(&out, s.dict.get(b"ColorSpace").expect("a space"))
                .expect("resolve")
                .expect("a space")
        };
        assert_eq!(converted("/CS"), converted("/ColorSpace"), "{alternate}");
    }
}

/// With a colour target the ink of an NChannel does not go by its own `/Colorants` entry, as the
/// whole DeviceN is composed: the output is that of the twin without the entry. One component with
/// an entry over DeviceRGB; Cyan beside an ink with an entry over the output profile, no
/// `/Process`.
#[test]
fn nchannel_own_entry_is_not_taken_with_a_target() {
    for (names, tint, scn, entry) in [
        (
            "/SpotA",
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 .3 .9 0] /N 1 >>",
            ".6",
            sep("/DeviceRGB", "[.9 .3 .1]"),
        ),
        (
            "/Cyan /SpotA",
            "5 0 R",
            ".3 .6",
            sep("[/ICCBased 6 0 R]", "[.5 0 1 0]"),
        ),
    ] {
        let converted = |colorants: &str| {
            let function = stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ dup .3 mul exch .9 mul 0 }",
            );
            let d = doc(
                &format!(
                    "/Resources << /ColorSpace << /S [/DeviceN [{names}] /DeviceCMYK {tint} \
                     << /Subtype /NChannel {colorants} >>] >> >>"
                ),
                format!("/S cs {scn} scn 0 0 8 8 re f").as_bytes(),
                vec![function, icc(P, 4)],
            );
            let (result, bytes) = ran(d, &plan(Some(target(P, P))));
            result.unwrap_or_else(|e| panic!("{names} {colorants}: {} {}", e.code, e.message));
            let out = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
            plates(&out, &[])
        };
        let with = converted(&format!("/Colorants << /SpotA {entry} >>"));
        assert_eq!(with, converted(""), "{names}");
    }
}

/// A pattern that no page shows and that stays as written draws the form too: the inks step keeps
/// its place, and the form is not copied. A second one, with an image in a replaced space, is left
/// to that step.
#[test]
fn definition_in_a_form_shared_with_an_unshown_pattern() {
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 10 10]";
    let tile = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9";
    let spot = sep("/DeviceCMYK", "[0.1 0.8 0 0.05]");
    let of_image = sep("/DeviceRGB", "[0.1 0.8 0]");
    let mut d = doc(
        "/Resources << /XObject << /F 5 0 R >> /Pattern << /P 6 0 R /Q 7 0 R >> >>",
        b"/F Do",
        vec![
            stream(
                &format!("{form} /Resources << /ColorSpace << /CS1 {spot} >> >>"),
                b"0 1 0 rg 4 0 4 4 re f /CS1 cs 0.5 scn 0 0 4 4 re f",
            ),
            stream(
                &format!("{tile} /Resources << /XObject << /F 5 0 R >> >>"),
                b"/F Do /X Do",
            ),
            stream(
                &format!("{tile} /Resources << /XObject << /I 8 0 R >> >>"),
                b"/I Do",
            ),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {of_image}"
                ),
                b"\x80",
            ),
        ],
    );
    let report = run(&mut d, &plan(Some(target(P, P))), &Limits::default()).expect("run");
    let text = stream_text(&d, ObjId { num: 5, r#gen: 0 });
    // Half of the definition's tint.
    assert!(
        !text.contains("rg") && text.contains("0.05 0.4 0 0.025 scn"),
        "{text}"
    );
    let kept: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.message.starts_with("not converted in full"))
        .flat_map(|w| w.places.clone())
        .collect();
    assert_eq!(kept, ["obj 6 0"], "{report}");
    // The conversion writes no space of its own for the image.
    assert_eq!(report.separation_spaces, 0, "{report}");
}
