//! ΔE00 of T13 shared by the image and shading tests: page pixels on the plan's profiles,
//! Lab D50 through P, CIEDE2000 and the T13 thresholds.

use ifpdf_model::Document;
use ifpdf_transform::Plan;

const P_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"
);

/// Pixels of page 1 rendered on the plan's profiles at 8 bits, as 16-bit CMYK.
pub fn pixels(doc: &Document, plan: &Plan) -> Vec<[u16; 4]> {
    composite(doc, plan, &[])
}

/// [`pixels`] with the inks `unavailable` painted through their alternates: the composite
/// of a source whose inks the plan converts.
pub fn composite(doc: &Document, plan: &Plan, unavailable: &[&str]) -> Vec<[u16; 4]> {
    let target = plan.colors.as_ref().expect("colors");
    let mut options = ifpdf_render::Options::new(72);
    options.bits = ifpdf_render::Bits::Eight;
    options.bpc = target.bpc;
    options.unavailable = unavailable.iter().map(|n| n.as_bytes().to_vec()).collect();
    options.profiles = ifpdf_render::Profiles::new(
        target.sources.gray.clone(),
        target.sources.rgb.clone(),
        target.destination.clone(),
        target.destination.clone(),
    );
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    let planes: Vec<Vec<u16>> = rendered
        .plates
        .planes
        .iter()
        .take(4)
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.iter().map(|v| u16::from(*v) * 257).collect(),
            ifpdf_render::Samples::U16(s) => s.clone(),
        })
        .collect();
    (0..planes[0].len())
        .map(|i| [planes[0][i], planes[1][i], planes[2][i], planes[3][i]])
        .collect()
}

/// Lab D50 of plates through P (Relative, no BPC).
pub fn lab(plates: [u16; 4]) -> [f64; 3] {
    thread_local! {
        static TO_LAB: ifpdf_icc::Transform = {
            let limits = ifpdf_icc::Limits::default();
            let p = ifpdf_icc::Profile::from_bytes(&std::fs::read(P_PATH).expect("P"), &limits).expect("P");
            let options = ifpdf_icc::Options {
                black_point_compensation: false,
                ..ifpdf_icc::Options::default()
            };
            ifpdf_icc::Transform::new(
                &p,
                ifpdf_icc::Model::Cmyk,
                &ifpdf_icc::Profile::lab_d50(),
                ifpdf_icc::Model::Lab,
                &options,
                &limits,
            )
            .expect("CMYK → Lab")
        };
    }
    let mut out = [0u16; 3];
    TO_LAB.with(|to_lab| to_lab.apply(&plates, &mut out).expect("apply"));
    // Lab 16 bits ICC v4 (ICC.1:2022 §6.3.4.2, table 12).
    let [l, a, b] = out.map(f64::from);
    [
        l * 100.0 / 65535.0,
        a * 255.0 / 65535.0 - 128.0,
        b * 255.0 / 65535.0 - 128.0,
    ]
}

/// CIEDE2000 (CIE 142-2001; formulas: Sharma, Wu, Dalal 2005), kL = kC = kH = 1.
pub fn de00(x: [f64; 3], y: [f64; 3]) -> f64 {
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

/// ΔE00 over paired pixels: mean, p99 and the share over 5.
pub fn stats(a: &[[u16; 4]], b: &[[u16; 4]]) -> (f64, f64, f64) {
    assert_eq!(a.len(), b.len(), "pixel counts");
    let mut des: Vec<f64> = a
        .iter()
        .zip(b)
        .map(|(x, y)| de00(lab(*x), lab(*y)))
        .collect();
    des.sort_by(f64::total_cmp);
    let mean = des.iter().sum::<f64>() / des.len() as f64;
    let p99 = des[(des.len() * 99 / 100).min(des.len() - 1)];
    let over = des.iter().filter(|d| **d > 5.0).count() as f64 / des.len() as f64;
    (mean, p99, over)
}

/// T13 over paired pixels: ΔE00 mean ≤ 0.5, p99 ≤ 2.0, share over 5 ≤ 0.1 %; `Err` names
/// the numbers.
pub fn t13(a: &[[u16; 4]], b: &[[u16; 4]]) -> Result<(), String> {
    let (mean, p99, over) = stats(a, b);
    if mean <= 0.5 && p99 <= 2.0 && over <= 0.001 {
        Ok(())
    } else {
        Err(format!(
            "ΔE00 mean {mean:.3}, p99 {p99:.3}, over 5 {:.3} %",
            over * 100.0
        ))
    }
}
