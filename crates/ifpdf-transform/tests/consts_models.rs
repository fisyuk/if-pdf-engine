//
//
//
//
//
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::Intent;
use ifpdf_color::quant::unit;
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, Object};
use ifpdf_transform::{ColorTarget, Limits, Model, Plan, Sources, run};

const TOLERANCE: u16 = 2;
const DE_TOLERANCE: f64 = 0.1;

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const WIDE: &str = "ifpdf-color/src/group/WideGamutCompat-v4.icc";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";
const G18: &str = "ifpdf-transform/tests/data/s172_gray_g18.icc";
const WP: &str = "/WhitePoint [0.9642 1 0.8249]";

type Row = (Vec<f64>, Vec<u16>);

/// Mode → rows 'input, 16-bit values'.
fn constants() -> BTreeMap<String, Vec<Row>> {
    let mut map: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for line in include_str!("data/s172_consts.txt").lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let numbers = |s: &str| -> Vec<f64> {
            s.split(' ')
                .map(|t| t.parse::<f64>().expect("number"))
                .collect()
        };
        let out = numbers(fields[2]).iter().map(|v| *v as u16).collect();
        map.entry(fields[0].to_string())
            .or_default()
            .push((numbers(fields[1]), out));
    }
    map
}

fn model_of(mode: &str) -> Model {
    if mode.starts_with("g_") {
        Model::Gray
    } else {
        Model::Rgb
    }
}

fn p(model: Model) -> Arc<[u8]> {
    profile(if model == Model::Gray { SGREY } else { SRGB })
}

fn plan(mode: &str, f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let model = model_of(mode);
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(ISO));
    let mut target = ColorTarget::new(p(model), sources);
    target.model = model;
    let intent = mode
        .split('_')
        .find_map(|part| part.strip_prefix('i').and_then(|d| d.parse::<u8>().ok()));
    target.intent = intent.map(|i| match i {
        0 => Intent::Perceptual,
        1 => Intent::RelativeColorimetric,
        2 => Intent::Saturation,
        _ => Intent::AbsoluteColorimetric,
    });
    target.bpc = mode.ends_with("_bpc");
    f(&mut target);
    let mut plan = Plan::default();
    plan.colors = Some(target);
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
    let bytes = profile(rel);
    [
        format!("<< /Length {} /N {n} >>\nstream\n", bytes.len()).as_bytes(),
        &bytes[..],
        b"\nendstream",
    ]
    .concat()
}

/// A page with `/CS0` = `space` (objects 5… — `rest`) and fills of all the inputs.
fn page(space: &str, set: &str, inputs: &[Vec<f64>], rest: Vec<Vec<u8>>) -> Document {
    let mut content = String::new();
    for input in inputs {
        let numbers: Vec<String> = input.iter().map(|v| v.to_string()).collect();
        let numbers = numbers.join(" ");
        let op = match set {
            "sc" => format!("/CS0 cs {numbers} sc"),
            other => format!("{numbers} {other}"),
        };
        content.push_str(&format!("{op} 0 0 1 1 re f "));
    }
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
             /Resources << /ColorSpace << /CS0 {space} >> >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// The written values: the operands of the model's colour operators (`g`, `rg`, `sc` with n
/// numbers); for each fill — the last such operator before it.
fn written(doc: &Document, n: usize) -> Vec<Vec<u16>> {
    let page = doc.page(1).expect("page").expect("page");
    let mut out = Vec::new();
    let mut last: Option<Vec<u16>> = None;
    for r in operators(doc, OpTarget::Page(&page)).expect("operators") {
        match &r.name[..] {
            b"g" | b"rg" | b"sc" if r.operands.len() == n => {
                last = Some(
                    r.operands
                        .iter()
                        .map(|o| match o {
                            Object::Int(i) => unit(*i as f32),
                            Object::Real(v) => unit(v.value() as f32),
                            other => panic!("operand {other:?}"),
                        })
                        .collect(),
                );
            }
            b"f" => out.push(last.clone().expect("value before the fill")),
            _ => {}
        }
    }
    out
}

/// Conversion of all the inputs of the mode `mode` and comparison with lcms.
fn check(mode: &str, space: &str, set: &str, rest: Vec<Vec<u8>>, plan: &Plan) {
    let table = constants();
    let rows = table.get(mode).unwrap_or_else(|| panic!("no mode {mode}"));
    compare(mode, rows, space, set, rest, plan);
}

/// DeviceCMYK (`sources.cmyk` = ISOcoated) → P with `bpc: true`. At Perceptual and
/// Saturation `bpc: true` is the ISO 18619 mode (ISO 32000-2 §8.6.5.9): where the ISO
/// 18619 matrix of the pair differs from the one of the lcms2 flag, the expectation is the
/// facade link ISOcoated → P in that mode on the same inputs, not the lcms2 count of
/// `s172_consts.txt`; elsewhere the two links are one.
fn check_cmyk_bpc(mode: &str, plan: &Plan) {
    let table = constants();
    let mut rows = table
        .get(mode)
        .unwrap_or_else(|| panic!("no mode {mode}"))
        .clone();
    let intent = match plan.colors.as_ref().and_then(|t| t.intent) {
        Some(Intent::Perceptual) => Some(ifpdf_icc::Intent::Perceptual),
        Some(Intent::Saturation) => Some(ifpdf_icc::Intent::Saturation),
        _ => None,
    };
    if let Some(intent) = intent {
        let limits = ifpdf_icc::Limits::default();
        let source = ifpdf_icc::Profile::from_bytes(&profile(ISO), &limits).expect("ISOcoated");
        let model = model_of(mode);
        let p = ifpdf_icc::Profile::from_bytes(&p(model), &limits).expect("P");
        let to = if model == Model::Gray {
            ifpdf_icc::Model::Gray
        } else {
            ifpdf_icc::Model::Rgb
        };
        let options = ifpdf_icc::Options {
            intent,
            black_point_compensation: true,
            precalc: ifpdf_icc::Precalc::High,
        };
        let link = ifpdf_icc::Transform::with_bpc(
            &source,
            ifpdf_icc::Model::Cmyk,
            &p,
            to,
            &options,
            ifpdf_icc::BpcMode::Iso18619,
            &limits,
        )
        .expect("ISO 18619");
        if link.differs_from_lcms() {
            for (input, want) in &mut rows {
                let input: Vec<u16> = input.iter().map(|v| unit(*v as f32)).collect();
                link.apply(&input, want).expect("apply");
            }
        }
    }
    compare(mode, &rows, "/DeviceCMYK", "k", vec![], plan);
}

/// Converts the inputs of `rows` in mode `mode` and compares them with their values.
fn compare(mode: &str, rows: &[Row], space: &str, set: &str, rest: Vec<Vec<u8>>, plan: &Plan) {
    let inputs: Vec<Vec<f64>> = rows.iter().map(|r| r.0.clone()).collect();
    let mut doc = page(space, set, &inputs, rest);
    run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{mode}: {e:?}"));
    let model = model_of(mode);
    let n = if model == Model::Gray { 1 } else { 3 };
    let got = written(&doc, n);
    assert_eq!(got.len(), rows.len(), "{mode}");
    let mut far = Vec::new();
    for ((input, want), values) in rows.iter().zip(got) {
        let close = want
            .iter()
            .zip(&values)
            .all(|(w, g)| w.abs_diff(*g) <= TOLERANCE);
        let de = de00(lab(model, &values), lab(model, want));
        if !close && de > DE_TOLERANCE {
            far.push(format!(
                "{input:?}: engine {values:?}, lcms {want:?}, ΔE00 {de:.3}"
            ));
        }
    }
    assert!(far.is_empty(), "{mode}: {far:#?}");
}

/// Lab D50 of the model value through P (Relative, no BPC): the distance measure of 'Principle'
/// (b).
fn lab(model: Model, values: &[u16]) -> [f64; 3] {
    let limits = ifpdf_icc::Limits::default();
    let p = ifpdf_icc::Profile::from_bytes(&p(model), &limits).expect("P");
    let options = ifpdf_icc::Options {
        black_point_compensation: false,
        ..ifpdf_icc::Options::default()
    };
    let from = if model == Model::Gray {
        ifpdf_icc::Model::Gray
    } else {
        ifpdf_icc::Model::Rgb
    };
    let to_lab = ifpdf_icc::Transform::new(
        &p,
        from,
        &ifpdf_icc::Profile::lab_d50(),
        ifpdf_icc::Model::Lab,
        &options,
        &limits,
    )
    .expect("→ Lab");
    let mut out = [0u16; 3];
    to_lab.apply(values, &mut out).expect("apply");
    let [l, a, b] = out.map(f64::from);
    [
        l * 100.0 / 65535.0,
        a * 255.0 / 65535.0 - 128.0,
        b * 255.0 / 65535.0 - 128.0,
    ]
}

/// CIEDE2000 (CIE 142-2001; formulas — Sharma, Wu, Dalal 2005), kL = kC = kH = 1.
fn de00(x: [f64; 3], y: [f64; 3]) -> f64 {
    let [l1, a1, b1] = x;
    let [l2, a2, b2] = y;
    let c_bar = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let g = 0.5 * (1.0 - (c_bar.powi(7) / (c_bar.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = (a1 * (1.0 + g), a2 * (1.0 + g));
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hue = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            b.atan2(a).to_degrees().rem_euclid(360.0)
        }
    };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh = if c1p * c2p == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let d_h = 2.0 * (c1p * c2p).sqrt() * (dh.to_radians() / 2.0).sin();
    let l_bar = (l1 + l2) / 2.0;
    let c_bar_p = (c1p + c2p) / 2.0;
    let h_bar = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (h_bar - 30.0).to_radians().cos()
        + 0.24 * (2.0 * h_bar).to_radians().cos()
        + 0.32 * (3.0 * h_bar + 6.0).to_radians().cos()
        - 0.20 * (4.0 * h_bar - 63.0).to_radians().cos();
    let d_theta = 30.0 * (-((h_bar - 275.0) / 25.0).powi(2)).exp();
    let r_c = 2.0 * (c_bar_p.powi(7) / (c_bar_p.powi(7) + 25f64.powi(7))).sqrt();
    let s_l = 1.0 + 0.015 * (l_bar - 50.0).powi(2) / (20.0 + (l_bar - 50.0).powi(2)).sqrt();
    let s_c = 1.0 + 0.045 * c_bar_p;
    let s_h = 1.0 + 0.015 * c_bar_p * t;
    let r_t = -(2.0 * d_theta).to_radians().sin() * r_c;
    ((dl / s_l).powi(2) + (dc / s_c).powi(2) + (d_h / s_h).powi(2) + r_t * (dc / s_c) * (d_h / s_h))
        .sqrt()
}

/// DeviceRGB → gray: intents 0–3 and BPC.
#[test]
fn device_rgb_to_gray() {
    for intent in 0..4 {
        let mode = format!("g_srgb_i{intent}");
        check(&mode, "/DeviceRGB", "rg", vec![], &plan(&mode, |_| {}));
    }
    for intent in 0..3 {
        let mode = format!("g_srgb_i{intent}_bpc");
        check(&mode, "/DeviceRGB", "rg", vec![], &plan(&mode, |_| {}));
    }
}

/// DeviceCMYK → gray and → RGB through ICC (`sources.cmyk` → P, output O), not by the formula of
/// §10.4.2.3 (0.419 for `0.1 0.2 0.3 0.4`); CalCMYK — as DeviceCMYK (§8.6.5.1).
#[test]
fn device_cmyk_to_gray_and_rgb() {
    for t in ["g", "r"] {
        for intent in 0..4 {
            let mode = format!("{t}_iso_i{intent}");
            check(&mode, "/DeviceCMYK", "k", vec![], &plan(&mode, |_| {}));
        }
        for intent in 0..3 {
            let mode = format!("{t}_iso_i{intent}_bpc");
            check_cmyk_bpc(&mode, &plan(&mode, |_| {}));
        }
        let mode = format!("{t}_iso_i1");
        let calcmyk = format!("[/CalCMYK << {WP} >>]");
        check(&mode, &calcmyk, "sc", vec![], &plan(&mode, |_| {}));
    }
}

/// ICCBased 1/3/4 ≠ P, `/Default*` (the same path — the state's space), Lab and Cal.
#[test]
fn icc_lab_cal() {
    let calrgb = format!(
        "[/CalRGB << {WP} /Gamma [2.2 2.2 2.2] /Matrix [0.4360 0.2225 0.0139 0.3851 0.7169 \
         0.0971 0.1431 0.0606 0.7141] >>]"
    );
    let calgray = format!("[/CalGray << {WP} /Gamma 2.2 >>]");
    let lab = format!("[/Lab << {WP} >>]");
    for t in ["g", "r"] {
        let mode = format!("{t}_pso_i1");
        check(
            &mode,
            "[/ICCBased 5 0 R]",
            "sc",
            vec![icc(PSO, 4)],
            &plan(&mode, |_| {}),
        );
        let mode = format!("{t}_wide_i1");
        check(
            &mode,
            "[/ICCBased 5 0 R]",
            "sc",
            vec![icc(WIDE, 3)],
            &plan(&mode, |_| {}),
        );
        let mode = format!("{t}_g18_i1");
        check(
            &mode,
            "[/ICCBased 5 0 R]",
            "sc",
            vec![icc(G18, 1)],
            &plan(&mode, |_| {}),
        );
        let mode = format!("{t}_lab_d50_i1");
        check(&mode, &lab, "sc", vec![], &plan(&mode, |_| {}));
        let mode = format!("{t}_calrgb_d50_i1");
        check(&mode, &calrgb, "sc", vec![], &plan(&mode, |_| {}));
        let mode = format!("{t}_calgray_d50_i1");
        check(&mode, &calgray, "sc", vec![], &plan(&mode, |_| {}));
    }
    check(
        "r_sgrey_i1",
        "[/ICCBased 5 0 R]",
        "sc",
        vec![icc(SGREY, 1)],
        &plan("r_sgrey_i1", |_| {}),
    );
    // `/DefaultGray` at `Rgb` and `/DefaultRGB` at `Gray`: a Device colour goes by the entry's
    // profile.
    let default = |name: &str| format!("[/ICCBased 5 0 R] /{name} [/ICCBased 5 0 R]");
    let mode = "r_g18_i1";
    check(
        mode,
        &default("DefaultGray"),
        "g",
        vec![icc(G18, 1)],
        &plan(mode, |_| {}),
    );
    let mode = "g_wide_i1";
    check(
        mode,
        &default("DefaultRGB"),
        "rg",
        vec![icc(WIDE, 3)],
        &plan(mode, |_| {}),
    );
}

/// `override_embedded` with the model's `sources` ≠ P: the ICCBased N of the target model takes the
/// `sources` of the model (its own link), not the slot P.
#[test]
fn override_embedded_source_of_model() {
    check(
        "g_g18_i1",
        "[/ICCBased 5 0 R]",
        "sc",
        vec![icc(SGREY, 1)],
        &plan("g_g18_i1", |t| {
            t.override_embedded = true;
            t.sources.gray = profile(G18);
        }),
    );
    check(
        "r_wide_i1",
        "[/ICCBased 5 0 R]",
        "sc",
        vec![icc(SRGB, 3)],
        &plan("r_wide_i1", |t| {
            t.override_embedded = true;
            t.sources.rgb = profile(WIDE);
        }),
    );
}
