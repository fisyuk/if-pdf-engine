//! The gray of a soft mask against the measurement of gs 10.08.0 (Z1 of brief S1-20): `z1.tsv`
//! (`method/m_z1.py`, 15 042 tiles), `z1b.tsv` (`method/m_z1b.py`, 2 560 random images) and
//! `z1c.tsv` (`method/m_z1c.py`, 28 gray points near the thresholds of path K). The mask value is K
//! of an object K 100 % under the mask (`research/27` §8.3). gs is not run in the tests.
//!
//! The nodes of the mask CMYK profile — the PostScript formula without corrections (brief S1-70,
//! R8): the rows going through this profile match gs ±1, the others — exactly. Rollbacks — the rule
//! of step 3 is turned off, and more rows of the measurement break than with the profiles by the
//! rules.

use std::collections::BTreeMap;

use super::*;
use crate::quant::unit;
use crate::testing::{self, gs_f32};

const Z1: &str = include_str!("z1.tsv");
const Z1B: &str = include_str!("z1b.tsv");
const Z1C: &str = include_str!("z1c.tsv");
/// Separation and DeviceN tones where the paths C and K diverge at 8 bits (S1-70, coordinator's
/// decision 3): without them the AlternateC rollback is indistinguishable on the measurement.
const Z1D: &str = include_str!("z1d.tsv");

fn intent(name: &str) -> Intent {
    match name {
        "Perceptual" => Intent::Perceptual,
        "Saturation" => Intent::Saturation,
        "AbsoluteColorimetric" => Intent::AbsoluteColorimetric,
        _ => Intent::RelativeColorimetric,
    }
}

/// `/Range` of a and b of the Lab space of the generator (`method/m_z1.py`); the link input —
/// [`crate::icc::lab_input`] (`research/23` §4.3).
const LAB_RANGE: (f32, f32) = (-100.0, 100.0);

/// What is turned off (rollbacks); `Gs` — everything by the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Off {
    Gs,
    /// The link output — v ≫ 8 instead of path K.
    PathK,
    /// The intent is always Relative, not from the state of the mask group.
    Intent,
    /// A link without BPC.
    Bpc,
    /// The alternate space — path K instead of C.
    AlternateC,
    /// ICCBased — by its own profile, not by the Device profile of the mask.
    IccByCount,
    /// An image — path K instead of reduction to 8 bits.
    ImageNarrow,
}

struct Ctx {
    p: MaskProfiles,
    own: BTreeMap<&'static str, Space>,
    lab: Space,
}

impl Ctx {
    fn new(p: MaskProfiles) -> Ctx {
        let own = BTreeMap::from([
            ("iccW", testing::wide()),
            ("iccS", testing::recipe(testing::SRGB)),
            ("iccP", testing::recipe(testing::PSO)),
            ("iccI", testing::recipe(testing::ISO)),
            ("iccG", testing::recipe(testing::SGREY)),
        ]);
        Ctx {
            p,
            own,
            lab: Space::lab(),
        }
    }

    fn gs() -> Ctx {
        Ctx::new(MaskProfiles::build(gray_bytes(), rgb_bytes(Y_ROW), cmyk_bytes(true)).unwrap())
    }

    /// The 8-bit mask value for a measurement row.
    fn value(&self, off: Off, kind: &str, ri: Intent, comps: &[&str], links: &mut Links) -> u8 {
        let ri = if off == Off::Intent {
            Intent::RelativeColorimetric
        } else {
            ri
        };
        if let Some(name) = kind.strip_prefix("img") {
            let samples: Vec<u8> = comps.iter().map(|c| c.parse().unwrap()).collect();
            let (model, px): (Model, Vec<u8>) = match name {
                "C" | "M" | "Y" | "K" => {
                    let mut px = vec![0u8; 4];
                    px["CMYK".find(name).unwrap()] = samples[0];
                    (Model::Cmyk, px)
                }
                "R" | "G" | "B" => {
                    let mut px = vec![0u8; 3];
                    px["RGB".find(name).unwrap()] = samples[0];
                    (Model::Rgb, px)
                }
                "RGB" => (Model::Rgb, vec![samples[0]; 3]),
                "RGBx" => (Model::Rgb, samples),
                "CMYKx" => (Model::Cmyk, samples),
                _ => (Model::Gray, samples),
            };
            let link = links.device(self, model, ri, off);
            if off == Off::ImageNarrow {
                let u: Vec<u16> = px.iter().map(|&b| u16::from(b) * 257).collect();
                return (value(link, &u, Path::K).unwrap() >> 8) as u8;
            }
            return image_value(link, &px).unwrap();
        }
        let f: Vec<f32> = comps.iter().map(|c| gs_f32(c)).collect();
        let units = |v: &[f32]| v.iter().map(|&c| unit(c)).collect::<Vec<u16>>();
        let alt = if off == Off::AlternateC {
            Path::K
        } else {
            Path::C
        };
        let (model, u, path) = match kind {
            "cmyk" => (Model::Cmyk, units(&f), Path::K),
            "rgb" => (Model::Rgb, units(&f), Path::K),
            "gray" => (Model::Gray, units(&f), Path::K),
            "sepC" => (Model::Cmyk, units(&[f[0], 0.0, 0.0, 0.0]), alt),
            "sepK" => (Model::Cmyk, units(&[0.0, 0.0, 0.0, f[0]]), alt),
            "sepR" => (Model::Rgb, units(&[f[0], 0.0, 0.0]), alt),
            "sepG" => (Model::Gray, units(&f), alt),
            "devn" => (Model::Cmyk, units(&[f[0], f[1], 0.0, 0.0]), alt),
            "lab" => {
                let (u, _) = crate::icc::lab_input([f[0], f[1], f[2]], LAB_RANGE, LAB_RANGE);
                (Model::Lab, u.to_vec(), Path::K)
            }
            icc if icc.starts_with("icc") => {
                if off == Off::IccByCount {
                    let space = &self.own[icc];
                    let link = links.own(self, icc, space, ri, off);
                    return out8(link, &units(&f), Path::K, off);
                }
                let model = match f.len() {
                    1 => Model::Gray,
                    3 => Model::Rgb,
                    _ => Model::Cmyk,
                };
                (model, units(&f), Path::K)
            }
            other => panic!("kind {other}"),
        };
        out8(links.device(self, model, ri, off), &u, path, off)
    }
}

fn out8(link: &Link, u: &[u16], path: Path, off: Off) -> u8 {
    if off == Off::PathK && path == Path::K {
        let mut v = [0u16];
        link.apply(u, &mut v).unwrap();
        return (v[0] >> 8) as u8;
    }
    (value(link, u, path).unwrap() >> 8) as u8
}

/// Links without BPC (a rollback) and links of stream profiles — by key.
#[derive(Default)]
struct Links {
    built: BTreeMap<(String, String), Link>,
}

impl Links {
    fn device<'a>(&'a mut self, ctx: &'a Ctx, model: Model, ri: Intent, off: Off) -> &'a Link {
        if off != Off::Bpc || model == Model::Gray {
            return ctx.p.device(model, ri).unwrap();
        }
        let src = match model {
            Model::Rgb => ctx.p.rgb(),
            Model::Lab => &ctx.lab,
            _ => ctx.p.cmyk(),
        };
        self.built
            .entry((format!("{model:?}"), format!("{ri:?}")))
            .or_insert_with(|| Link::with_bpc(src, ctx.p.gray(), ri, false).unwrap())
    }

    fn own<'a>(&'a mut self, ctx: &Ctx, key: &str, src: &Space, ri: Intent, off: Off) -> &'a Link {
        self.built
            .entry((key.to_string(), format!("{ri:?}")))
            .or_insert_with(|| Link::with_bpc(src, ctx.p.gray(), ri, off != Off::Bpc).unwrap())
    }
}

/// Measurement rows: (kind, intent, components, K).
fn measured() -> Vec<(String, Intent, Vec<String>, u8)> {
    let mut rows = testing::rows(Z1);
    rows.extend(testing::rows(Z1B));
    rows.extend(testing::rows(Z1C));
    rows.extend(testing::rows(Z1D));
    rows.into_iter()
        .map(|r| {
            (
                r[0].to_string(),
                intent(r[1]),
                r[2].split(' ').map(str::to_string).collect(),
                r[3].parse().unwrap(),
            )
        })
        .collect()
}

type Stats = BTreeMap<String, (usize, usize, Vec<String>)>;

/// Which kinds or containers to check.
type Only = dyn Fn(&str) -> bool;

/// Matches by kinds: kind and intent → (matched, total, first divergences).
fn check(ctx: &Ctx, off: Off, only: &Only) -> Stats {
    let mut links = Links::default();
    let mut stats = Stats::new();
    for (kind, ri, comps, k) in measured() {
        if !only(&kind) {
            continue;
        }
        let comps: Vec<&str> = comps.iter().map(String::as_str).collect();
        let got = ctx.value(off, &kind, ri, &comps, &mut links);
        let e = stats.entry(format!("{kind} {ri:?}")).or_default();
        e.1 += 1;
        if got == k {
            e.0 += 1;
        } else if e.2.len() < 3 {
            e.2.push(format!("{comps:?}: gs {k}, model {got}"));
        }
    }
    stats
}

fn broken(stats: &Stats) -> usize {
    stats.values().map(|(ok, n, _)| n - ok).sum()
}

/// A measurement row goes through the CMYK profile of the mask: CMYK, Separation and DeviceN with
/// an alternate CMYK, ICCBased with four components (the Device profile by the number of
/// components), CMYK images.
fn through_cmyk(kind: &str, comps: usize) -> bool {
    matches!(
        kind,
        "cmyk" | "sepC" | "sepK" | "devn" | "imgC" | "imgM" | "imgY" | "imgK" | "imgCMYKx"
    ) || (kind.starts_with("icc") && comps == 4)
}

/// All kinds of fills and images matched gs: CMYK (nodes, random, kink, four intents), RGB, gray,
/// Separation and DeviceN through the alternate, ICCBased, Lab, images (ramps and random). The rows
/// through the CMYK profile of the mask — ±1 (nodes without corrections, brief S1-70, R8), the
/// others — exactly; the number of inexact ones equals the measurement.
#[test]
fn mask_gray_matches_gs() {
    let ctx = Ctx::gs();
    let mut links = Links::default();
    let (mut total, mut inexact) = (0usize, 0usize);
    for (kind, ri, comps, k) in measured() {
        let comps: Vec<&str> = comps.iter().map(String::as_str).collect();
        let got = ctx.value(Off::Gs, &kind, ri, &comps, &mut links);
        total += 1;
        if got == k {
            continue;
        }
        assert!(
            through_cmyk(&kind, comps.len()) && got.abs_diff(k) == 1,
            "{kind} {ri:?} {comps:?}: gs {k}, model {got}"
        );
        inexact += 1;
    }
    // The number of inexact rows — the measurement of S1-70 (`docs/tasks/S1-70/measurements.md`).
    assert_eq!(inexact, 20, "inexact rows (±1, via CMYK)");
    assert_eq!(total, 15_042 + 2_560 + 28 + 85);
}

/// The process profiles — the same as the test builds.
#[test]
fn process_profiles_are_the_built_ones() {
    let p = profiles().unwrap();
    assert_eq!(p.cmyk().bytes(), Some(&cmyk_bytes(true)[..]));
    assert_eq!(p.rgb().bytes(), Some(&rgb_bytes(Y_ROW)[..]));
    assert_eq!(p.gray().bytes(), Some(&gray_bytes()[..]));
    assert!(
        p.device(Model::Gray, Intent::Perceptual)
            .unwrap()
            .is_identity()
    );
    assert!(
        !p.device(Model::Lab, Intent::Perceptual)
            .unwrap()
            .is_identity()
    );
}

fn cmyk_only(kind: &str) -> bool {
    kind == "cmyk"
}

/// Rollback: without B2A0 (lcms then finds another black point for BPC).
#[test]
fn rollback_black_point() {
    let base = broken(&check(&Ctx::gs(), Off::Gs, &cmyk_only));
    let ctx =
        Ctx::new(MaskProfiles::build(gray_bytes(), rgb_bytes(Y_ROW), cmyk_bytes(false)).unwrap());
    let n = broken(&check(&ctx, Off::Gs, &cmyk_only));
    println!("without B2A0: {n} CMYK rows, by the rules {base}");
    assert!(n > base);
}

/// The inverse table of the internal CMYK profile and the X, Z of the RGB primaries (`research/38`
/// §1, §3, §6; S1-280 P2): RGB objects into the internal CMYK by the 16-bit link at relative
/// intent, stored as `device_eight(path_k(v))` (§2 step 2), give research 38's bytes exactly; the
/// 8-bit buffer link of the C1b fill (230, 40, 10) gives gs's (33, 214, 238, 0) within one per
/// channel (gs's 8-bit link against the engine's ×257, 16-bit link and rounding, §4).
#[test]
fn inverse_cmyk_table_matches_research_38() {
    let p = profiles().unwrap();
    let link = p
        .link(Model::Rgb, Model::Cmyk, Intent::RelativeColorimetric)
        .unwrap();
    let objects: [([u16; 3], [u8; 4]); 3] = [
        ([0, 0, 0], [254, 254, 254, 0]),
        ([0, 0, 65535], [234, 235, 16, 0]),
        ([65535, 65535, 0], [21, 19, 238, 0]),
    ];
    for (rgb, gs) in objects {
        let mut v = [0u16; 4];
        link.apply(&rgb, &mut v).unwrap();
        let got = v.map(|v| crate::quant::device_eight(path_k(v)));
        assert_eq!(got, gs, "RGB {rgb:?}: v {v:?}");
    }
    let buffer = crate::targets::BufferConvert {
        link: link.transform(),
        gray_k: false,
        from: 3,
        to: 4,
    };
    let mut out = [0u8; 4];
    buffer
        .convert(&[230, 40, 10], &mut out, &mut Vec::new(), &mut Vec::new())
        .unwrap();
    println!("buffer RGB (230, 40, 10) -> CMYK {out:?}");
    for (got, gs) in out.iter().zip([33u8, 214, 238, 0]) {
        assert!(got.abs_diff(gs) <= 1, "buffer RGB (230, 40, 10): {out:?}");
    }
}

/// The forward table of the internal CMYK profile is chromatic (`research/39` §2, §3; S1-280 P2):
/// CMYK objects into the internal RGB by the 16-bit link at relative intent, stored as
/// `device_eight(path_k(v))` (`research/38` §2 step 2), give research 39's bytes of the §3 table
/// (gs's channel rows `rgb*R`, `rgb*G`, `rgb*B` of sheet `e1`); a neutral table (X and Z from Y)
/// gives a gray of the same luminosity there, (38, 38, 38) for the first.
#[test]
fn cmyk_forward_table_is_chromatic() {
    let p = profiles().unwrap();
    let link = p
        .link(Model::Cmyk, Model::Rgb, Intent::RelativeColorimetric)
        .unwrap();
    let objects: [([f32; 4], [u8; 3]); 3] = [
        ([0.121, 0.812, 0.735, 0.395], [123, 0, 4]),
        ([0.325, 0.87, 0.861, 0.372], [77, 0, 0]),
        ([0.309, 0.798, 0.091, 0.312], [96, 0, 152]),
    ];
    for (cmyk, gs) in objects {
        let u = cmyk.map(unit);
        let mut v = [0u16; 3];
        link.apply(&u, &mut v).unwrap();
        let got = v.map(|v| crate::quant::device_eight(path_k(v)));
        assert_eq!(got, gs, "CMYK {cmyk:?}: v {v:?}");
    }
}

/// Rollback: the Y row of RGB — 0.299 / 0.587 / 0.114.
#[test]
fn rollback_rgb_row() {
    let base = broken(&check(&Ctx::gs(), Off::Gs, &|k| k == "rgb"));
    let ctx = Ctx::new(
        MaskProfiles::build(
            gray_bytes(),
            rgb_bytes([0.299, 0.587, 0.114]),
            cmyk_bytes(true),
        )
        .unwrap(),
    );
    let n = broken(&check(&ctx, Off::Gs, &|k| k == "rgb"));
    println!("Y-row 0.299/0.587/0.114: {n} RGB rows, by the rules {base}");
    assert!(n > base);
}

/// R9 (brief S1-70): [`Y_ROW`] — the measurement. With it all RGB rows of Z1 are exact, and each
/// neighbour ±1/65536 of any of the three components breaks at least one.
#[test]
fn y_row_neighbours_break_rgb() {
    let rgb_broken = |y: [f64; 3]| {
        let ctx =
            Ctx::new(MaskProfiles::build(gray_bytes(), rgb_bytes(y), cmyk_bytes(true)).unwrap());
        broken(&check(&ctx, Off::Gs, &|k| k == "rgb"))
    };
    assert_eq!(rgb_broken(Y_ROW), 0);
    for i in 0..3 {
        for step in [-1.0, 1.0] {
            let mut y = Y_ROW;
            y[i] += step / 65536.0;
            let n = rgb_broken(y);
            println!("Y_ROW[{i}] {step:+}/65536: {n} RGB rows");
            assert!(n > 0, "Y_ROW[{i}] {step:+}/65536");
        }
    }
}

/// Rollbacks of the path and link rules: each breaks more rows of its kinds than the rules do.
#[test]
fn rollback_paths_and_links() {
    let ctx = Ctx::gs();
    let cases: [(Off, &Only); 6] = [
        (Off::PathK, &|k| k == "cmyk" || k == "gray"),
        (Off::Intent, &cmyk_only),
        (Off::Bpc, &cmyk_only),
        (Off::AlternateC, &|k| k.starts_with("sep") || k == "devn"),
        (Off::IccByCount, &|k| k.starts_with("icc")),
        (Off::ImageNarrow, &|k| k.starts_with("img")),
    ];
    for (off, only) in cases {
        let base = broken(&check(&ctx, Off::Gs, only));
        let n = broken(&check(&ctx, off, only));
        println!("{off:?}: {n} rows, by the rules {base}");
        assert!(n > base, "{off:?}");
    }
}

/// The 16-bit compositor (brief S1-30, R3; measurement M2g): the mask value from a 16-bit colour
/// sample — the same link as for 8-bit, without reduction. On the samples s = b·257 the reduced
/// output [`image_value16`] equals [`image_value`] of b — two paths to one answer; for RGB and CMYK
/// over all intents, the samples — edges and random.
#[test]
fn image_value16_widens_image_value() {
    let p = profiles().unwrap();
    let mut state = 0x5130_1630u64;
    let mut byte = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        match (state >> 33) % 8 {
            0 => 0u8,
            1 => 255,
            v => ((state >> 40) as u8).wrapping_add(v as u8),
        }
    };
    for model in [Model::Gray, Model::Rgb, Model::Cmyk] {
        for ri in [
            Intent::Perceptual,
            Intent::RelativeColorimetric,
            Intent::Saturation,
            Intent::AbsoluteColorimetric,
        ] {
            let link = p.device(model, ri).unwrap();
            let n = link.channels().0;
            for _ in 0..256 {
                let b: Vec<u8> = (0..n).map(|_| byte()).collect();
                let s: Vec<u16> = b.iter().map(|&v| u16::from(v) * 257).collect();
                let wide = image_value16(link, &s).unwrap();
                assert_eq!(
                    crate::group::narrow(wide),
                    image_value(link, &b).unwrap(),
                    "{model:?} {ri:?} {b:?}"
                );
            }
        }
    }
}
