//! Keep black and grey in the document transform: `ColorTarget::keep_black`. Plates of
//! `render(transform(doc, X), OFF)` = plates of `render(doc, X)` ±1 on 8 bits; outputs of a mode
//! against the output at `OFF`; `gray: KOnly` in `keep_gray.rs` (part Ch3b). Profiles: `gray`
//! sGrey, `rgb` sRGB, P = ISO Coated v2; `<CGATS>`, `<PSO>` are CMYK ≠ P; `<G>` is the grey γ 1.0
//! profile of CalGray.
use std::sync::Arc;

use ifpdf_color::Intent;
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, SaveOptions};
use ifpdf_transform::{
    Blend, ColorTarget, ImageEncode, InksConvert, KeepBlack, KeepCmyk, KeepGray, KeepRgb, Limits,
    Model, Plan, Sources, code, run,
};

//
#[allow(dead_code)]
#[path = "common/delta_e.rs"]
mod delta_e;

const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const CGATS: &str = "ifpdf-color/tests/fixtures/CGATS001Compat-v2-micro.icc";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";
const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
/// Spots of the synthetics: rendered as composite through the alternate (the transform
/// converts alternates, the spot plate stays).
const SPOTS: [&[u8]; 3] = [b"Spot", b"Spot2", b"Spot3"];

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

/// `<G>`: grey γ 1.0, D50 white, black [0 0 0].
fn g_profile() -> Vec<u8> {
    ifpdf_color::transform_api::cal_profile_bytes([0.9642, 1.0, 0.8249], [0.0; 3], &[1.0], None)
}

fn keep(cmyk: KeepCmyk, gray: KeepGray, rgb: KeepRgb) -> KeepBlack {
    KeepBlack { cmyk, gray, rgb }
}

/// The six modes of the transform (all but `gray: KOnly`).
fn modes() -> [KeepBlack; 6] {
    let off = (KeepCmyk::Off, KeepGray::Off, KeepRgb::Off);
    [
        keep(KeepCmyk::Pure, off.1, off.2),
        keep(KeepCmyk::KOnly, off.1, off.2),
        keep(KeepCmyk::LcmsKOnly, off.1, off.2),
        keep(KeepCmyk::LcmsKPlane, off.1, off.2),
        keep(off.0, KeepGray::Pure, off.2),
        keep(off.0, off.1, KeepRgb::Pure),
    ]
}

fn plan(model: Model, keep_black: KeepBlack, f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(ISO));
    let p = match model {
        Model::Gray => profile(SGREY),
        Model::Rgb => profile(SRGB),
        Model::Cmyk => profile(ISO),
    };
    let mut target = ColorTarget::new(p, sources);
    target.model = model;
    target.keep_black = keep_black;
    f(&mut target);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn cmyk(keep_black: KeepBlack) -> Plan {
    plan(Model::Cmyk, keep_black, |_| {})
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

fn icc(bytes: &[u8], n: u8) -> Vec<u8> {
    stream(&format!("/N {n}"), bytes)
}

/// Page `0 0 width 10` with resources `res`, content and objects from 5.
fn doc(width: u32, res: &str, content: &str, rest: &[Vec<u8>]) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} 10] /Contents 4 0 R \
             /Resources << {res} >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend(rest.iter().cloned());
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

/// A synthetic page: name, width, resources, content, objects from 5.
struct Page {
    name: &'static str,
    /// Under `/OPM 1` over cyan ([`Page::overprinted`]).
    over: bool,
    width: u32,
    res: String,
    content: String,
    rest: Vec<Vec<u8>>,
}

impl Page {
    fn doc(&self) -> Document {
        doc(self.width, &self.res, &self.content, &self.rest)
    }

    /// The same objects under `/op true /OP true /OPM 1` over a cyan background.
    fn overprinted(&self) -> Page {
        Page {
            name: self.name,
            over: true,
            width: self.width,
            res: format!(
                "{} /ExtGState << /GO << /op true /OP true /OPM 1 >> >>",
                self.res
            ),
            content: format!(
                "1 0 0 0 k 0 0 {} 10 re f /GO gs {}",
                self.width, self.content
            ),
            rest: self.rest.clone(),
        }
    }
}

/// Vector and text in ICC `<CGATS>`; `rg`; ICC grey `<G>`; DeviceCMYK under `/DefaultCMYK`
/// `<CGATS>`; Indexed over `<CGATS>`, spots with alternates, a `PaintType 2` cell.
///
fn synthetics() -> Vec<Page> {
    let cgats = icc(&profile(CGATS), 4);
    let g = icc(&g_profile(), 1);
    vec![
        Page {
            name: "icc cmyk vector and text",
            over: false,
            width: 70,
            res: format!("/ColorSpace << /C [/ICCBased 5 0 R] >> {FONT}"),
            content: "/C cs 0 0 0 1 sc 0 0 10 10 re f 0 0 0 0.5 sc 10 0 10 10 re f \
                      0.01 0 0 1 scn 20 0 10 10 re f /C CS 0 0 0 1 SC 4 w 32 2 6 6 re S \
                      BT /F1 14 Tf 40 0 Td (H) Tj 0 0 0 0.5 sc 10 0 Td (H) Tj \
                      0 0 0 1 sc 10 0 Td (H) Tj ET"
                .into(),
            rest: vec![cgats.clone()],
        },
        Page {
            name: "rgb and icc grey",
            over: false,
            width: 60,
            res: "/ColorSpace << /G [/ICCBased 5 0 R] >>".into(),
            content: "0 0 0 rg 0 0 10 10 re f 0.001 0 0 rg 10 0 10 10 re f \
                      /G cs 0 sc 20 0 10 10 re f 0.5 sc 30 0 10 10 re f \
                      0 0 0 RG 4 w 42 2 6 6 re S /G CS 0 SC 52 2 6 6 re S"
                .into(),
            rest: vec![g.clone()],
        },
        Page {
            name: "DefaultCMYK",
            over: false,
            width: 40,
            res: "/ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >>".into(),
            content: "0 0 0 1 k 0 0 10 10 re f 0 0 0 0.5 k 10 0 10 10 re f \
                      0.01 0 0 1 k 20 0 10 10 re f 0 0 0 1 K 4 w 32 2 6 6 re S"
                .into(),
            rest: vec![cgats.clone()],
        },
        Page {
            name: "Indexed, spots, PaintType 2",
            over: false,
            width: 70,
            res: "/ColorSpace << /I [/Indexed [/ICCBased 5 0 R] 1 <000000FF0000007F>] \
                  /S [/Separation /Spot [/ICCBased 5 0 R] << /FunctionType 2 /Domain [0 1] \
                  /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] \
                  /S2 [/Separation /Spot2 /DeviceRGB << /FunctionType 2 /Domain [0 1] \
                  /C0 [1 1 1] /C1 [0 0 0] /N 1 >>] \
                  /S3 [/Separation /Spot3 [/ICCBased 7 0 R] << /FunctionType 2 /Domain [0 1] \
                  /C0 [1] /C1 [0] /N 1 >>] \
                  /PC [/Pattern [/ICCBased 5 0 R]] /PR [/Pattern /DeviceRGB] >> \
                  /Pattern << /P 6 0 R >>"
                .into(),
            content: "/I cs 0 sc 0 0 10 10 re f 1 sc 10 0 10 10 re f \
                      /S cs 1 sc 20 0 10 10 re f /S2 cs 1 sc 30 0 10 10 re f \
                      /S3 cs 1 sc 40 0 10 10 re f \
                      /PC cs 0 0 0 1 /P scn 50 0 10 10 re f /PR cs 0 0 0 /P scn 60 0 10 10 re f"
                .into(),
            rest: vec![
                cgats,
                stream(
                    "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 \
                     /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
                    b"0 0 10 10 re f",
                ),
                g,
            ],
        },
    ]
}

/// Plates of page 1 on 8 bits: the render on P with the profiles of `sources`, BPC of the
/// target, `keep_black` given; spots composite through their alternates.
fn plates(doc: &Document, plan: &Plan, keep_black: KeepBlack) -> Vec<Vec<u8>> {
    let target = plan.colors.as_ref().expect("colors");
    let mut options = ifpdf_render::Options::new(72);
    options.bits = ifpdf_render::Bits::Eight;
    options.bpc = target.bpc;
    options.keep_black = keep_black;
    options.unavailable = SPOTS.iter().map(|s| s.to_vec()).collect();
    options.profiles = ifpdf_render::Profiles::new(
        target.sources.gray.clone(),
        target.sources.rgb.clone(),
        target.destination.clone(),
        target.destination.clone(),
    );
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.clone(),
            ifpdf_render::Samples::U16(s) => s.iter().map(|v| (v >> 8) as u8).collect(),
        })
        .collect()
}

/// Plates within ±1.
fn close(a: &[Vec<u8>], b: &[Vec<u8>]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.len() == y.len() && x.iter().zip(y).all(|(u, v)| u.abs_diff(*v) <= 1))
}

/// Method (a) on one page: `Err` — plates of `render(transform(doc, X), OFF)` differ from
/// `render(doc, X)` beyond ±1; `Ok` — whether the mode changes the render of the source
/// (`render(doc, X)` ≠ `render(doc, OFF)`).
fn method_a(page: &Page, keep_black: KeepBlack) -> Result<bool, String> {
    let plan = cmyk(keep_black);
    let source = page.doc();
    let mut converted = page.doc();
    run(&mut converted, &plan, &Limits::default())
        .unwrap_or_else(|e| panic!("{} {keep_black:?}: {e}", page.name));
    let expected = plates(&source, &plan, keep_black);
    if !close(&expected, &plates(&converted, &plan, KeepBlack::OFF)) {
        return Err(format!(
            "{} (overprint: {}) {keep_black:?}",
            page.name, page.over
        ));
    }
    Ok(!close(&expected, &plates(&source, &plan, KeepBlack::OFF)))
}

#[test]
fn plates_equal_render_in_the_mode() {
    let pages: Vec<Page> = synthetics()
        .into_iter()
        .flat_map(|page| {
            let over = page.overprinted();
            [page, over]
        })
        .collect();
    let mut failed = Vec::new();
    for keep_black in modes() {
        let mut changed = false;
        for page in &pages {
            match method_a(page, keep_black) {
                Ok(page_changed) => changed |= page_changed,
                Err(place) => failed.push(place),
            }
        }
        // The check is not empty: the mode changes some page of the synthetics.
        if !changed {
            failed.push(format!("{keep_black:?}: no page changes in the mode"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// An isolated group `/CS <PSO>` under `blend: Some(Keep)`: the refusal `group_space` of
/// `OFF`, in every mode.
#[test]
fn cie_group_refusal_as_off() {
    let make = || {
        doc(
            10,
            "/XObject << /F 5 0 R >>",
            "/F Do",
            &[
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                     /Group << /S /Transparency /I true /CS [/ICCBased 6 0 R] >> \
                     /Resources << /ColorSpace << /C [/ICCBased 7 0 R] >> >>",
                    b"/C cs 0 0 0 1 sc 0 0 10 10 re f 0 0 0 rg 0 0 5 5 re f",
                ),
                icc(&profile(PSO), 4),
                icc(&profile(CGATS), 4),
            ],
        )
    };
    let outcome = |keep_black: KeepBlack| {
        let plan = plan(Model::Cmyk, keep_black, |t| t.blend = Some(Blend::Keep));
        let mut doc = make();
        let before = saved(&doc);
        let error = run(&mut doc, &plan, &Limits::default()).expect_err("refused");
        assert_eq!(saved(&doc), before, "{keep_black:?}: document changed");
        error
    };
    let off = outcome(KeepBlack::OFF);
    assert_eq!(off.code, code::GROUP_SPACE, "{off}");
    for keep_black in modes() {
        let error = outcome(keep_black);
        assert_eq!(
            (&error.code, &error.message, &error.places),
            (&off.code, &off.message, &off.places),
            "{keep_black:?}"
        );
    }
}

/// `Pure` and `KOnly`: Indexed and spot alternates are written as at `OFF`, byte for byte
/// (a page with no other paint colour, so the whole output); also under `override_embedded`,
/// where the ICC grey alternate of `/S3` goes past the converter (`override_gray`).
#[test]
fn indexed_and_alternates_as_off() {
    let make = || {
        let page = synthetics()
            .into_iter()
            .find(|p| p.name.starts_with("Indexed"))
            .expect("page");
        let content = "/I cs 0 sc 0 0 10 10 re f 1 sc 10 0 10 10 re f \
                       /S cs 1 sc 20 0 10 10 re f /S2 cs 1 sc 30 0 10 10 re f \
                       /S3 cs 1 sc 40 0 10 10 re f";
        doc(page.width, &page.res, content, &page.rest)
    };
    for override_embedded in [false, true] {
        let output = |keep_black: KeepBlack| {
            let plan = plan(Model::Cmyk, keep_black, |t| {
                t.override_embedded = override_embedded;
            });
            let mut doc = make();
            run(&mut doc, &plan, &Limits::default())
                .unwrap_or_else(|e| panic!("{keep_black:?}: {e}"));
            saved(&doc)
        };
        let off = output(KeepBlack::OFF);
        assert_ne!(off, saved(&make()), "the transform changes the page");
        for keep_black in modes()
            .into_iter()
            .filter(|k| !matches!(k.cmyk, KeepCmyk::LcmsKOnly | KeepCmyk::LcmsKPlane))
        {
            assert!(
                output(keep_black) == off,
                "{keep_black:?}, override_embedded: {override_embedded}"
            );
        }
    }
}

/// `override_embedded` with `gray: Pure`: ICC grey `0` gives the plates of DeviceCMYK
/// `0 0 0 1`; at Absolute the output equals the output at `OFF`.
#[test]
fn override_embedded_gray_pure() {
    let res = "/ColorSpace << /G [/ICCBased 5 0 R] >>";
    let content = "/G cs 0 sc 0 0 10 10 re f /G CS 0 SC 4 w 2 2 6 6 re S";
    let make = || doc(10, res, content, &[icc(&g_profile(), 1)]);
    let twin = doc(
        10,
        "",
        "0 0 0 1 k 0 0 10 10 re f 0 0 0 1 K 4 w 2 2 6 6 re S",
        &[],
    );
    let pure = keep(KeepCmyk::Off, KeepGray::Pure, KeepRgb::Off);
    let transformed = |keep_black: KeepBlack, intent: Option<Intent>| {
        let plan = plan(Model::Cmyk, keep_black, |t| {
            t.override_embedded = true;
            t.intent = intent;
        });
        let mut doc = make();
        run(&mut doc, &plan, &Limits::default())
            .unwrap_or_else(|e| panic!("{keep_black:?} {intent:?}: {e}"));
        (doc, plan)
    };
    let (out, plan) = transformed(pure, None);
    let expected = plates(&twin, &plan, KeepBlack::OFF);
    assert!(
        close(&plates(&out, &plan, KeepBlack::OFF), &expected),
        "gray: Pure"
    );
    let (off, plan) = transformed(KeepBlack::OFF, None);
    assert!(
        !close(&plates(&off, &plan, KeepBlack::OFF), &expected),
        "OFF gives the twin: the check is empty"
    );
    let absolute = Some(Intent::AbsoluteColorimetric);
    assert!(
        saved(&transformed(pure, absolute).0) == saved(&transformed(KeepBlack::OFF, absolute).0),
        "Absolute"
    );
}

/// Gray and RGB targets: the destination is not CMYK, the modes do nothing — the output
/// equals the output at `OFF` byte for byte, or both refuse alike (kinds not ready for these
/// models).
#[test]
fn gray_and_rgb_targets_as_off() {
    for model in [Model::Gray, Model::Rgb] {
        let mut converted = 0;
        for page in synthetics() {
            let output = |keep_black: KeepBlack| {
                let mut doc = page.doc();
                run(
                    &mut doc,
                    &plan(model, keep_black, |_| {}),
                    &Limits::default(),
                )
                .map(|_| saved(&doc))
                .map_err(|e| (e.code, e.message, e.places))
            };
            let off = output(KeepBlack::OFF);
            converted += usize::from(off.is_ok());
            for keep_black in modes() {
                assert!(
                    output(keep_black) == off,
                    "{model:?} {} {keep_black:?}",
                    page.name
                );
            }
        }
        // The check is not empty: pages the model converts.
        assert!(converted >= 3, "{model:?}: {converted} pages converted");
    }
}

/// Plates of [`plates`] as pixels of the four process plates, 16 bits, for `delta_e::t13`.
fn pixels_of(plates: &[Vec<u8>]) -> Vec<[u16; 4]> {
    (0..plates[0].len())
        .map(|i| [0, 1, 2, 3].map(|p| u16::from(plates[p][i]) * 257))
        .collect()
}

/// The own modes act on paint colours only, not on images and shadings, which go as at `OFF`:
/// the output equals the output at `OFF` byte for byte. The ICC CMYK fixtures are K-only (C =
/// M = Y = 0), what the own modes would correct and what the lcms modes render otherwise than
/// `OFF`.
///
///
///
///
///
#[test]
fn image_and_shading_mode_or_refusal() {
    let image = |space: &str, samples: &[u8]| {
        doc(
            10,
            "/XObject << /Im 5 0 R >>",
            "q 10 0 0 10 0 0 cm /Im Do Q",
            &[
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} \
                         /BitsPerComponent 8"
                    ),
                    samples,
                ),
                icc(&profile(CGATS), 4),
            ],
        )
    };
    let shading = |space: &str, c0: &str, c1: &str| {
        doc(
            10,
            &format!(
                "/Shading << /Sh << /ShadingType 2 /ColorSpace {space} /Coords [0 0 10 0] \
                 /Function << /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >> >> >>"
            ),
            "/Sh sh",
            &[],
        )
    };
    const ICC: &str = "[/ICCBased 6 0 R]";
    let rgb_image = || image("/DeviceRGB", &[0, 0, 0, 255, 255, 255]);
    let cmyk_image = || image(ICC, &[0, 0, 0, 255, 0, 0, 0, 128]);
    let rgb_shading = || shading("/DeviceRGB", "0 0 0", "1 1 1");
    // A type 2 shading over `<CGATS>` (`0 0 0 1` → `0.5 0 0 1`) is not rendered by the
    // source side (`ifpdf-render`: `NotReady`, `GsRepair`), so the ICC CMYK image is the
    // fixture the mode changes.
    //
    let fixtures: [(&str, &dyn Fn() -> Document, bool); 3] = [
        ("RGB image", &rgb_image, false),
        ("ICC CMYK image", &cmyk_image, false),
        ("RGB shading", &rgb_shading, true),
    ];
    let lcms = |k: KeepBlack| matches!(k.cmyk, KeepCmyk::LcmsKOnly | KeepCmyk::LcmsKPlane);
    for (name, make, is_shading) in fixtures {
        let target = |keep_black| {
            plan(Model::Cmyk, keep_black, |t| {
                t.image_encode = Some(ImageEncode::Flate);
            })
        };
        let converted = |keep_black| {
            let mut doc = make();
            run(&mut doc, &target(keep_black), &Limits::default())
                .unwrap_or_else(|e| panic!("{name} {keep_black:?}: {e}"));
            doc
        };
        let off = saved(&converted(KeepBlack::OFF));
        for keep_black in modes() {
            let plan = target(keep_black);
            let out = converted(keep_black);
            if !lcms(keep_black) {
                assert!(
                    saved(&out) == off,
                    "{name} {keep_black:?}: output not as at OFF"
                );
                continue;
            }
            let expected = plates(&make(), &plan, keep_black);
            let got = plates(&out, &plan, KeepBlack::OFF);
            if is_shading {
                delta_e::t13(&pixels_of(&got), &pixels_of(&expected))
                    .unwrap_or_else(|e| panic!("{name} {keep_black:?}: {e}"));
            } else {
                assert!(
                    close(&got, &expected),
                    "{name} {keep_black:?}: not in the mode"
                );
            }
            // The ICC CMYK fixtures tell a mode honoured from a mode ignored.
            if name.starts_with("ICC") {
                assert!(
                    !close(&expected, &plates(&make(), &plan, KeepBlack::OFF)),
                    "{name} {keep_black:?}: the mode does not change the source"
                );
            }
        }
    }
}

/// Flattened pages are rasterized at `OFF`: with a page to flatten every mode is refused
/// with `transform.not_ready`, the document untouched; `OFF` flattens the same page.
///
#[test]
fn flatten_with_a_mode_refused() {
    let make = || {
        doc(
            20,
            "/ExtGState << /G << /Type /ExtGState /ca 0.5 >> >> \
             /ColorSpace << /C [/ICCBased 5 0 R] >>",
            "/G gs 0 0 0 rg 0 0 10 10 re f /C cs 0 0 0 1 sc 10 0 10 10 re f",
            &[icc(&profile(CGATS), 4)],
        )
    };
    let flat = |keep_black: KeepBlack| {
        // The raster of flattening is built with BPC.
        let mut plan = plan(Model::Cmyk, keep_black, |t| t.bpc = true);
        plan.flatten = Some(ifpdf_flatten::Flatten {
            ppi: 72,
            color: ifpdf_flatten::Color {
                gray: profile(SGREY),
                rgb: profile(SRGB),
                output: profile(ISO),
            },
            annotations: ifpdf_flatten::Annotations::Render,
            unavailable: Vec::new(),
            force: Vec::new(),
            max_channels: 32,
        });
        plan
    };
    let report = run(&mut make(), &flat(KeepBlack::OFF), &Limits::default()).expect("OFF");
    let flattened = report.flatten.as_ref().expect("flatten");
    assert_eq!(flattened.pages.len(), 1, "OFF flattens the page");
    for keep_black in modes() {
        let mut doc = make();
        let before = saved(&doc);
        let error = run(&mut doc, &flat(keep_black), &Limits::default())
            .expect_err("a mode with a flattened page");
        assert_eq!(error.code, code::NOT_READY, "{keep_black:?}: {error}");
        assert_eq!(saved(&doc), before, "{keep_black:?}: document changed");
    }
}

/// Largest plate difference on 8 bits.
fn max_diff(a: &[Vec<u8>], b: &[Vec<u8>]) -> u8 {
    assert_eq!(a.len(), b.len(), "plates");
    a.iter()
        .zip(b)
        .flat_map(|(x, y)| {
            assert_eq!(x.len(), y.len(), "samples");
            x.iter().zip(y).map(|(u, v)| u.abs_diff(*v))
        })
        .max()
        .unwrap_or(0)
}

const GROUP_RGB: &str = "/Group << /S /Transparency /I true /CS /DeviceRGB >>";
const GROUP_CMYK: &str = "/Group << /S /Transparency /I true /CS /DeviceCMYK >>";
/// Paint colours the modes correct: ICC `<CGATS>` `0 0 0 1`, `0 0 0 rg`, a `PaintType 2` cell
/// over `<CGATS>` at `0 0 0 1`, a `0 0 0 RG` stroke.
const BLACKS: &str = "/C cs 0 0 0 1 sc 0 0 10 10 re f 0 0 0 rg 10 0 10 10 re f \
                      /PC cs 0 0 0 1 /P scn 20 0 10 10 re f 0 0 0 RG 4 w 32 2 6 6 re S";
/// The RGB part of [`BLACKS`].
const BLACKS_RGB: &str = "0 0 0 rg 10 0 10 10 re f 0 0 0 RG 4 w 32 2 6 6 re S";
/// [`BLACKS`] written K-only in DeviceCMYK.
const BLACKS_K: &str = "0 0 0 1 k 0 0 10 10 re f 10 0 10 10 re f \
                        /PK cs 0 0 0 1 /P scn 20 0 10 10 re f 0 0 0 1 K 4 w 32 2 6 6 re S";

/// The form of [`grouped`]: dictionary entries `group`, content `content`; `<CGATS>` is `/C`
/// (object 6), cell patterns `/PC` over it and `/PK` over DeviceCMYK with the cell `/P`
/// (object 7), the nested form `/N` is object 9.
fn group_form(group: &str, content: &str) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 40 10] {group} \
             /Resources << /ColorSpace << /C [/ICCBased 6 0 R] /PC [/Pattern [/ICCBased 6 0 R]] \
             /PK [/Pattern /DeviceCMYK] >> /Pattern << /P 7 0 R >> /XObject << /N 9 0 R >> >>"
        ),
        content.as_bytes(),
    )
}

/// Page `0 0 40 10` with the content `page` and the form `/F` ([`group_form`] of `group` and
/// `content`); `<PSO>` is object 8, the form `/N` — [`group_form`] of `nested`.
fn grouped_with(page: &str, group: &str, content: &str, nested: (&str, &str)) -> Document {
    doc(
        40,
        "/XObject << /F 5 0 R >>",
        page,
        &[
            group_form(group, content),
            icc(&profile(CGATS), 4),
            stream(
                "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 \
                 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
                b"0 0 10 10 re f",
            ),
            icc(&profile(PSO), 4),
            group_form(nested.0, nested.1),
        ],
    )
}

/// Page drawing the form with the group entries `group` and the content `content`.
fn grouped(group: &str, content: &str) -> Document {
    grouped_with("/F Do", group, content, ("", ""))
}

fn blend(keep_black: KeepBlack, blend: Blend) -> Plan {
    plan(Model::Cmyk, keep_black, |t| t.blend = Some(blend))
}

/// The transform of `doc` under `blend` and `keep_black`.
fn blended(mut doc: Document, keep_black: KeepBlack, mode: Blend) -> Document {
    run(&mut doc, &blend(keep_black, mode), &Limits::default())
        .unwrap_or_else(|e| panic!("{mode:?} {keep_black:?}: {e}"));
    doc
}

/// Inside a group kept by `Blend::Keep` whose space is not CMYK the render in a mode converts
/// paint colours by the ordinary link, so the transform writes the operands as at `OFF`. Own
/// modes: the output equals the output at `OFF` byte for byte and the source renders in the mode
/// as at `OFF`, so method (a) in the mode is method (a) at `OFF` (what `Keep` itself costs in such
/// a group, not ±1). lcms modes: a CMYK operand is refused by name, an RGB one goes as at `OFF`.
/// The nearest effective group decides: in a DeviceCMYK group nested in the kept one the modes act
/// on both sides (method (a) ±1). A colour set outside and painted on both sides has two results:
/// `transform.context`.
#[test]
fn kept_non_cmyk_group_as_off() {
    let off = blend(KeepBlack::OFF, Blend::Keep);
    let source = grouped(GROUP_RGB, BLACKS);
    let source_off = plates(&source, &off, KeepBlack::OFF);
    let out_off = blended(grouped(GROUP_RGB, BLACKS), KeepBlack::OFF, Blend::Keep);
    let keep_off = max_diff(&plates(&out_off, &off, KeepBlack::OFF), &source_off);
    let plain_off = blended(grouped("", BLACKS), KeepBlack::OFF, Blend::Keep);
    for keep_black in [
        keep(KeepCmyk::Pure, KeepGray::Off, KeepRgb::Off),
        keep(KeepCmyk::KOnly, KeepGray::Off, KeepRgb::Off),
        keep(KeepCmyk::Off, KeepGray::Off, KeepRgb::Pure),
    ] {
        // Not empty: without the group the mode changes these operands.
        let plain = blended(grouped("", BLACKS), keep_black, Blend::Keep);
        assert!(
            saved(&plain) != saved(&plain_off),
            "{keep_black:?}: no group"
        );
        let out = blended(grouped(GROUP_RGB, BLACKS), keep_black, Blend::Keep);
        assert!(saved(&out) == saved(&out_off), "{keep_black:?}: output");
        let source_mode = plates(&source, &off, keep_black);
        assert_eq!(
            source_mode, source_off,
            "{keep_black:?}: source in the mode"
        );
        let method_a = max_diff(&plates(&out, &off, KeepBlack::OFF), &source_mode);
        assert!(
            method_a <= keep_off,
            "{keep_black:?}: {method_a} > {keep_off}"
        );
    }
    let rgb_source = grouped(GROUP_RGB, BLACKS_RGB);
    let rgb_off = blended(grouped(GROUP_RGB, BLACKS_RGB), KeepBlack::OFF, Blend::Keep);
    for keep_black in [
        keep(KeepCmyk::LcmsKOnly, KeepGray::Off, KeepRgb::Off),
        keep(KeepCmyk::LcmsKPlane, KeepGray::Off, KeepRgb::Off),
    ] {
        let mut doc = grouped(GROUP_RGB, BLACKS);
        let before = saved(&doc);
        let error = run(
            &mut doc,
            &blend(keep_black, Blend::Keep),
            &Limits::default(),
        )
        .expect_err("a CMYK operand in a kept RGB group under an lcms mode");
        assert_eq!(error.code, code::NOT_READY, "{keep_black:?}: {error}");
        assert!(
            error
                .message
                .contains("keep_black inside a kept non-CMYK group"),
            "{keep_black:?}: {error}"
        );
        assert!(saved(&doc) == before, "{keep_black:?}: document changed");
        let rgb = blended(grouped(GROUP_RGB, BLACKS_RGB), keep_black, Blend::Keep);
        assert!(
            saved(&rgb) == saved(&rgb_off),
            "{keep_black:?}: RGB operands"
        );
        assert_eq!(
            plates(&rgb_source, &off, keep_black),
            plates(&rgb_source, &off, KeepBlack::OFF),
            "{keep_black:?}: RGB source in the mode"
        );
    }
    // A DeviceCMYK group nested in the kept RGB group: the modes act.
    let nested = || grouped_with("/F Do", GROUP_RGB, "/N Do", (GROUP_CMYK, BLACKS));
    for keep_black in [
        keep(KeepCmyk::Pure, KeepGray::Off, KeepRgb::Pure),
        keep(KeepCmyk::LcmsKOnly, KeepGray::Off, KeepRgb::Off),
    ] {
        let out = blended(nested(), keep_black, Blend::Keep);
        let expected = plates(&nested(), &off, keep_black);
        assert!(
            close(&expected, &plates(&out, &off, KeepBlack::OFF)),
            "{keep_black:?}: nested DeviceCMYK group"
        );
        assert!(
            !close(&expected, &plates(&nested(), &off, KeepBlack::OFF)),
            "{keep_black:?}: the mode does not act in the nested group"
        );
    }
    // One operator, painted on the page (corrected) and inside the kept group (as `OFF`).
    let both = || {
        grouped_with(
            "0 0 0 rg 30 0 10 10 re f /F Do",
            GROUP_RGB,
            "0 0 10 10 re f",
            ("", ""),
        )
    };
    blended(both(), KeepBlack::OFF, Blend::Keep);
    let mut doc = both();
    let before = saved(&doc);
    let pure = keep(KeepCmyk::Off, KeepGray::Off, KeepRgb::Pure);
    let error = run(&mut doc, &blend(pure, Blend::Keep), &Limits::default())
        .expect_err("one place, two results");
    assert_eq!(error.code, code::CONTEXT, "{error}");
    assert!(saved(&doc) == before, "document changed");
}

/// Ruling on D2, item 2: `Blend::Replace` makes the RGB group DeviceCMYK, and the operands in
/// it come out as the mode means — the plates of the output at `OFF` are those of the K-only
/// twin in a DeviceCMYK group. A recorded difference from method (a): the render of the
/// source in the mode converts into the RGB group, where the modes do not act.
#[test]
fn replaced_group_k_only() {
    let keep_black = keep(KeepCmyk::Pure, KeepGray::Off, KeepRgb::Pure);
    let off = blend(KeepBlack::OFF, Blend::Replace);
    let source = grouped(GROUP_RGB, BLACKS);
    let out = blended(grouped(GROUP_RGB, BLACKS), keep_black, Blend::Replace);
    let out_plates = plates(&out, &off, KeepBlack::OFF);
    let twin = plates(&grouped(GROUP_CMYK, BLACKS_K), &off, KeepBlack::OFF);
    assert!(
        close(&out_plates, &twin),
        "{}",
        max_diff(&out_plates, &twin)
    );
    let source_mode = plates(&source, &off, keep_black);
    assert_eq!(source_mode, plates(&source, &off, KeepBlack::OFF), "source");
    assert!(!close(&source_mode, &out_plates), "the recorded difference");
}

/// Page `0 0 20 10` with the page group `/CS /DeviceRGB` and two blacks the modes correct
/// (ICC `<CGATS>` `0 0 0 1`, `0 0 0 rg`); `res` — more resources, `before` — content before
/// the paints.
fn page_grouped(res: &str, before: &str) -> Document {
    page_grouped_with("", res, before, &[])
}

/// [`page_grouped`] with more page entries (`page`) and objects from 6 (`rest`).
fn page_grouped_with(page: &str, res: &str, before: &str, rest: &[Vec<u8>]) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 10] /Contents 4 0 R \
             /Group << /S /Transparency /CS /DeviceRGB >> {page} \
             /Resources << /ColorSpace << /C [/ICCBased 5 0 R] >> {res} >> >>"
        )
        .into_bytes(),
        stream(
            "",
            format!("{before} /C cs 0 0 0 1 sc 0 0 10 10 re f 0 0 0 rg 10 0 10 10 re f").as_bytes(),
        ),
        icc(&profile(CGATS), 4),
    ];
    objects.extend(rest.iter().cloned());
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// [`page_grouped`] with no sign the resource walk finds and an annotation whose `/AP /N`
/// is a dictionary of states; the drawn state `/On` sets `/BM /Multiply` (a name) from its
/// own resources and paints a red the modes leave alone.
fn page_grouped_state() -> Document {
    let annotation = b"<< /Type /Annot /Subtype /Square /Rect [0 0 4 4] /F 4 /AS /On \
        /AP << /N << /On 7 0 R >> >> >>"
        .to_vec();
    let state = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 4 4] \
         /Resources << /ExtGState << /G << /BM /Multiply >> >> >>",
        b"/G gs 1 0 0 rg 0 0 2 2 re f",
    );
    page_grouped_with("/Annots [6 0 R]", "", "", &[annotation, state])
}

/// The sign walk and the content census of `run.rs` `composed` are not pinned here: C9
/// composes every page of this fixture, and a page group C9 leaves alone (CalRGB) is refused
/// by the render (`GroupSpace`). On every page: the source renders in the mode as at `OFF`,
/// the output of the own modes equals the output at `OFF`, the lcms modes are refused by name
/// (a CMYK operand in a kept non-CMYK group).
///
///
///
///
///
///
#[test]
fn kept_page_group_takes_the_correction_away() {
    const ARRAY: &str = "/ExtGState << /B << /BM [/Multiply /Normal] >> >>";
    let off = blend(KeepBlack::OFF, Blend::Keep);
    let lcms = |k: KeepBlack| matches!(k.cmyk, KeepCmyk::LcmsKOnly | KeepCmyk::LcmsKPlane);
    let modes = [
        keep(KeepCmyk::Pure, KeepGray::Off, KeepRgb::Off),
        keep(KeepCmyk::KOnly, KeepGray::Off, KeepRgb::Off),
        keep(KeepCmyk::Off, KeepGray::Off, KeepRgb::Pure),
        keep(KeepCmyk::LcmsKOnly, KeepGray::Off, KeepRgb::Off),
        keep(KeepCmyk::LcmsKPlane, KeepGray::Off, KeepRgb::Off),
    ];
    let composed: [(&str, &dyn Fn() -> Document); 3] = [
        ("no sign", &|| page_grouped("", "")),
        ("/BM array set", &|| page_grouped(ARRAY, "/B gs")),
        ("/BM in an appearance state", &page_grouped_state),
    ];
    for (name, page) in composed {
        let source = page();
        let source_off = plates(&source, &off, KeepBlack::OFF);
        let out_off = blended(page(), KeepBlack::OFF, Blend::Keep);
        for keep_black in modes {
            assert_eq!(
                plates(&source, &off, keep_black),
                source_off,
                "{name} {keep_black:?}: source in the mode"
            );
            let mut doc = page();
            let before_bytes = saved(&doc);
            let outcome = run(
                &mut doc,
                &blend(keep_black, Blend::Keep),
                &Limits::default(),
            );
            if lcms(keep_black) {
                let error = outcome.expect_err("a CMYK operand in a kept RGB page group");
                assert_eq!(
                    error.code,
                    code::NOT_READY,
                    "{name} {keep_black:?}: {error}"
                );
                assert!(
                    error
                        .message
                        .contains("keep_black inside a kept non-CMYK group"),
                    "{name} {keep_black:?}: {error}"
                );
                assert!(
                    saved(&doc) == before_bytes,
                    "{name} {keep_black:?}: changed"
                );
            } else {
                outcome.unwrap_or_else(|e| panic!("{name} {keep_black:?}: {e}"));
                assert!(
                    saved(&doc) == saved(&out_off),
                    "{name} {keep_black:?}: output"
                );
            }
        }
    }
}

/// A transparency value by a reference makes the page a composed one here as in the render: the
/// group of an annotation appearance then takes the correction away, as beside the direct value.
/// Catches a sign read as a direct object only: the group was not honoured and its black went to K
/// alone. The witness is the page with no sign, where the correction stays. The chain of three is
/// composed by the standard (gs composes none).
#[test]
fn a_sign_by_a_reference_composes_the_page() {
    let page = |state: &str| {
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20 10] /Contents 4 0 R \
                 /Annots [5 0 R] /Resources << /ExtGState << /G << {state} >> >> >> >>"
            )
            .into_bytes(),
            stream("", b"/G gs"),
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 20 10] /F 4 /AP << /N 6 0 R >> >>"
                .to_vec(),
            stream(
                &format!("/Type /XObject /Subtype /Form /BBox [0 0 20 10] {GROUP_RGB}"),
                b"0 0 0 rg 0 0 10 10 re f",
            ),
            b"8 0 R".to_vec(),
            b"9 0 R".to_vec(),
            b"0.5".to_vec(),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    let pure = keep(KeepCmyk::Off, KeepGray::Off, KeepRgb::Pure);
    let corrected = |state: &str| {
        let out = |mode| saved(&blended(page(state), mode, Blend::Keep));
        out(pure) != out(KeepBlack::OFF)
    };
    assert!(corrected(""), "no sign");
    for state in ["/ca 0.5", "/ca 9 0 R", "/ca 8 0 R", "/ca 7 0 R"] {
        assert!(!corrected(state), "{state}");
    }
}

/// Under an lcms mode the table of an Indexed space over a CMYK base, and the tint function of a
/// spot over a CMYK alternate, are built through the black-preserving link, while the render in the
/// mode converts into a kept non-CMYK group by the ordinary one. Painted inside such a group they
/// are refused by the same name; set and not painted there, or painted in a form with no group,
/// they pass.
#[test]
fn lcms_indexed_and_spot_in_kept_group_refused() {
    let form = |group: &str, content: &str| {
        doc(
            20,
            "/XObject << /F 5 0 R >>",
            "/F Do",
            &[
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 20 10] {group} /Resources << \
                         /ColorSpace << /I [/Indexed [/ICCBased 6 0 R] 1 <000000FF0000007F>] \
                         /S [/Separation /Spot [/ICCBased 6 0 R] << /FunctionType 2 \
                         /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >> >>"
                    ),
                    content.as_bytes(),
                ),
                icc(&profile(CGATS), 4),
            ],
        )
    };
    const INDEXED: &str = "/I cs 0 sc 0 0 10 10 re f";
    const SPOT: &str = "/S cs 1 sc 10 0 10 10 re f";
    const UNPAINTED: &str = "/I cs 0 sc /S cs 1 sc 0 g 0 0 10 10 re f";
    for keep_black in [
        keep(KeepCmyk::LcmsKOnly, KeepGray::Off, KeepRgb::Off),
        keep(KeepCmyk::LcmsKPlane, KeepGray::Off, KeepRgb::Off),
    ] {
        let plan = blend(keep_black, Blend::Keep);
        for content in [INDEXED, SPOT] {
            let mut doc = form(GROUP_RGB, content);
            let before = saved(&doc);
            let error = run(&mut doc, &plan, &Limits::default())
                .expect_err("a CMYK base or alternate in a kept RGB group under an lcms mode");
            assert_eq!(
                error.code,
                code::NOT_READY,
                "{content} {keep_black:?}: {error}"
            );
            assert!(
                error
                    .message
                    .contains("keep_black inside a kept non-CMYK group"),
                "{content} {keep_black:?}: {error}"
            );
            assert!(saved(&doc) == before, "{content} {keep_black:?}: changed");
            blended(form("", content), keep_black, Blend::Keep);
        }
        blended(form(GROUP_RGB, UNPAINTED), keep_black, Blend::Keep);
    }
    // The own modes do not touch the table or the function: no refusal.
    let pure = keep(KeepCmyk::Pure, KeepGray::Off, KeepRgb::Off);
    for content in [INDEXED, SPOT] {
        blended(form(GROUP_RGB, content), pure, Blend::Keep);
    }
}

/// Under an lcms mode an image or a shading in a translated ICC CMYK space inside a kept
/// non-CMYK group is refused by the D2-B name before any edit; with no group, and under an
/// own mode (decision 21: images and shadings as at `OFF`), it is converted; in a soft mask
/// it is not converted at all.
///
#[test]
fn lcms_image_and_shading_in_kept_group_refused() {
    // Object 5: a form with `group` drawing `content`; 6: `<CGATS>`; 7: a K-only image over it.
    let page = |res: &str, content: &str, group: &str, drawn: &str| {
        doc(
            20,
            res,
            content,
            &[
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 20 10] {group} \
                         /Resources << /XObject << /Im 7 0 R >> /Shading << /Sh << \
                         /ShadingType 2 /ColorSpace [/ICCBased 6 0 R] /Coords [0 0 10 0] \
                         /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 1] \
                         /C1 [0.5 0 0 1] /N 1 >> >> >> >>"
                    ),
                    drawn.as_bytes(),
                ),
                icc(&profile(CGATS), 4),
                stream(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 1 \
                     /ColorSpace [/ICCBased 6 0 R] /BitsPerComponent 8",
                    &[0, 0, 0, 255, 0, 0, 0, 128],
                ),
            ],
        )
    };
    const IMAGE: &str = "q 10 0 0 10 0 0 cm /Im Do Q";
    const SHADING: &str = "/Sh sh";
    let form = |group: &str, drawn: &str| page("/XObject << /F 5 0 R >>", "/F Do", group, drawn);
    let mask = |drawn: &str| {
        page(
            "/ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R >> >> >>",
            "/M gs 0 0 0 1 k 0 0 20 10 re f",
            GROUP_RGB,
            drawn,
        )
    };
    let target = |keep_black| {
        plan(Model::Cmyk, keep_black, |t| {
            t.blend = Some(Blend::Keep);
            t.image_encode = Some(ImageEncode::Flate);
        })
    };
    let converted = |mut doc: Document, keep_black: KeepBlack, name: &str| {
        let before = saved(&doc);
        run(&mut doc, &target(keep_black), &Limits::default())
            .unwrap_or_else(|e| panic!("{name} {keep_black:?}: {e}"));
        assert!(
            saved(&doc) != before,
            "{name} {keep_black:?}: not converted"
        );
    };
    for keep_black in [
        keep(KeepCmyk::LcmsKOnly, KeepGray::Off, KeepRgb::Off),
        keep(KeepCmyk::LcmsKPlane, KeepGray::Off, KeepRgb::Off),
    ] {
        for (name, drawn) in [("image", IMAGE), ("shading", SHADING)] {
            // In a soft mask images and shadings are not converted (the mask's objects
            // stay as they are), so no black-preserving link is taken there: the run
            // passes and the document is unchanged.
            let mut doc = mask(drawn);
            let before = saved(&doc);
            run(&mut doc, &target(keep_black), &Limits::default())
                .unwrap_or_else(|e| panic!("mask {name} {keep_black:?}: {e}"));
            assert!(saved(&doc) == before, "mask {name} {keep_black:?}: changed");
            {
                let (frame, mut doc) = ("plain", form(GROUP_RGB, drawn));
                let before = saved(&doc);
                let error = run(&mut doc, &target(keep_black), &Limits::default())
                    .expect_err("a CMYK image or shading in a kept RGB group under an lcms mode");
                assert_eq!(
                    error.code,
                    code::NOT_READY,
                    "{frame} {name} {keep_black:?}: {error}"
                );
                assert!(
                    error
                        .message
                        .contains("keep_black inside a kept non-CMYK group"),
                    "{frame} {name} {keep_black:?}: {error}"
                );
                assert!(
                    saved(&doc) == before,
                    "{frame} {name} {keep_black:?}: changed"
                );
            }
            converted(form("", drawn), keep_black, name);
        }
    }
    let pure = keep(KeepCmyk::Pure, KeepGray::Off, KeepRgb::Off);
    for drawn in [IMAGE, SHADING] {
        converted(form(GROUP_RGB, drawn), pure, drawn);
    }
}

/// D2-B covers the inks step's composition. Under an lcms mode, `Blend::Keep` and a CMYK target, a
/// replaced ink whose CMYK alternate is composed inside a kept non-CMYK group is refused before
/// any edit, in a plain frame and in a soft mask; in a soft mask whose group is CMYK too, since
/// the render applies no mode inside soft masks; in a form with no group, and under an own mode,
/// it is composed.
///
#[test]
fn lcms_composed_ink_in_kept_group_refused() {
    const SPOT: &str = "/S [/Separation /Spot [/ICCBased 6 0 R] << /FunctionType 2 \
                        /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>]";
    // Object 5: a form with `group` painting the spot at tint 1; object 6: `<CGATS>`.
    let page = |res: &str, content: &str, group: &str| {
        doc(
            20,
            res,
            content,
            &[
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 20 10] {group} \
                         /Resources << /ColorSpace << {SPOT} >> >>"
                    ),
                    b"/S cs 1 sc 0 0 10 10 re f",
                ),
                icc(&profile(CGATS), 4),
            ],
        )
    };
    let form = |group: &str| page("/XObject << /F 5 0 R >>", "/F Do", group);
    let plain = || form(GROUP_RGB);
    let mask_in = |group: &str| {
        page(
            "/ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R >> >> >>",
            "/M gs 0 0 0 1 k 0 0 20 10 re f",
            group,
        )
    };
    let mask = || mask_in(GROUP_RGB);
    let cmyk_mask = || mask_in(GROUP_CMYK);
    let inks = |keep_black| {
        let mut plan = blend(keep_black, Blend::Keep);
        plan.inks = Some(InksConvert {
            inks: vec!["*".to_string()],
            ..Default::default()
        });
        plan
    };
    let frames: [(&str, &dyn Fn() -> Document); 3] = [
        ("plain", &plain),
        ("mask", &mask),
        ("CMYK mask", &cmyk_mask),
    ];
    for keep_black in [
        keep(KeepCmyk::LcmsKOnly, KeepGray::Off, KeepRgb::Off),
        keep(KeepCmyk::LcmsKPlane, KeepGray::Off, KeepRgb::Off),
    ] {
        let plan = inks(keep_black);
        for (name, make) in frames {
            let mut doc = make();
            let before = saved(&doc);
            match run(&mut doc, &plan, &Limits::default()) {
                Ok(_) => {
                    let got = plates(&doc, &plan, KeepBlack::OFF);
                    panic!(
                        "{name} {keep_black:?}: composed; largest difference to the source in \
                         the mode {}, at OFF {}",
                        max_diff(&got, &plates(&make(), &plan, keep_black)),
                        max_diff(&got, &plates(&make(), &plan, KeepBlack::OFF)),
                    );
                }
                Err(error) => {
                    assert_eq!(
                        error.code,
                        code::NOT_READY,
                        "{name} {keep_black:?}: {error}"
                    );
                    assert!(
                        error
                            .message
                            .contains("keep_black inside a kept non-CMYK group"),
                        "{name} {keep_black:?}: {error}"
                    );
                    assert!(saved(&doc) == before, "{name} {keep_black:?}: changed");
                }
            }
        }
        // No group: composed.
        let mut doc = form("");
        run(&mut doc, &plan, &Limits::default())
            .unwrap_or_else(|e| panic!("no group {keep_black:?}: {e}"));
    }
    // An own mode: composed in the kept group as at `OFF`.
    let pure = inks(keep(KeepCmyk::Pure, KeepGray::Off, KeepRgb::Off));
    let mut doc = plain();
    run(&mut doc, &pure, &Limits::default()).unwrap_or_else(|e| panic!("Pure: {e}"));
}
