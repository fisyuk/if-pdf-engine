//! The facade's black point compensation modes. Profiles "-v4": the fixture with version 4.3
//! in header bytes 8–11.
//!
//!
//!
//!

use std::collections::BTreeMap;

use super::fixture;
use crate::{BpcMode, Intent, Limits, Model, Options, Precalc, Profile, Transform};

const TABLE: &str = include_str!("bpc.tsv");

fn named(name: &str) -> (Profile, Model) {
    let file = |file: &str, v4: bool| {
        let mut bytes = fixture(file);
        if v4 {
            bytes[8..12].copy_from_slice(&[4, 0x30, 0, 0]);
        }
        Profile::from_bytes(&bytes, &Limits::default()).unwrap()
    };
    match name {
        "sRGB" => (file("sRGB.icc", false), Model::Rgb),
        "sRGB-v4" => (file("sRGB.icc", true), Model::Rgb),
        "sGrey-v4" => (file("sGrey-v4.icc", false), Model::Gray),
        "Lab-v4" => (Profile::lab_d50(), Model::Lab),
        "ISOcoated" => (file("ISOcoated_v2_bas.ICC", false), Model::Cmyk),
        "ISOcoated-v4" => (file("ISOcoated_v2_bas.ICC", true), Model::Cmyk),
        "PSO" => (file("PSO_Uncoated_ISO12647_bas.ICC", false), Model::Cmyk),
        "PSO-v4" => (file("PSO_Uncoated_ISO12647_bas.ICC", true), Model::Cmyk),
        _ => panic!("profile {name}"),
    }
}

fn intent(code: &str) -> Intent {
    match code {
        "P" => Intent::Perceptual,
        "R" => Intent::RelativeColorimetric,
        "S" => Intent::Saturation,
        _ => panic!("intent {code}"),
    }
}

fn words(text: &str) -> Vec<u16> {
    text.split(',').map(|w| w.parse().unwrap()).collect()
}

/// Rows grouped by (src, dst, intent, mode): the differs mark, inputs and outputs.
type Group = (Option<bool>, Vec<u16>, Vec<u16>);

fn table() -> BTreeMap<(String, String, String, String), Group> {
    let mut groups: BTreeMap<_, Group> = BTreeMap::new();
    for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        assert_eq!(f.len(), 7, "{line}");
        let key = (f[0].into(), f[1].into(), f[2].into(), f[3].into());
        let g = groups.entry(key).or_default();
        g.0 = (!f[4].is_empty()).then(|| f[4] == "1");
        g.1.extend(words(f[5]));
        g.2.extend(words(f[6]));
    }
    groups
}

fn link(src: &str, dst: &str, it: Intent, mode: BpcMode, precalc: Precalc) -> Transform {
    let ((sp, sm), (dp, dm)) = (named(src), named(dst));
    let options = Options {
        intent: it,
        black_point_compensation: false,
        precalc,
    };
    Transform::with_bpc(&sp, sm, &dp, dm, &options, mode, &Limits::default()).unwrap()
}

fn run(t: &Transform, src: &str, dst: &str, input: &[u16]) -> Vec<u16> {
    let (sm, dm) = (named(src).1, named(dst).1);
    let mut out = vec![0u16; input.len() / sm.channels() * dm.channels()];
    t.apply(input, &mut out).unwrap();
    out
}

fn grid(model: Model) -> Vec<u16> {
    let lv = |n: u32| (0..n).map(move |i| (i * 65535 / (n - 1)) as u16);
    match model {
        Model::Gray => lv(256).collect(),
        Model::Rgb => lv(9)
            .flat_map(|r| lv(9).flat_map(move |g| lv(9).flat_map(move |b| [r, g, b])))
            .collect(),
        Model::Cmyk => lv(5)
            .flat_map(|c| {
                lv(5).flat_map(move |m| {
                    lv(5).flat_map(move |y| lv(5).flat_map(move |k| [c, m, y, k]))
                })
            })
            .collect(),
        Model::Lab => (0..=10)
            .flat_map(|l| {
                (0..5).flat_map(move |a| {
                    (0..5)
                        .map(move |b| (l, a, b))
                        .flat_map(|(l, a, b)| [l * 6553, (64 + a * 32) * 257, (64 + b * 32) * 257])
                })
            })
            .collect(),
    }
}

fn to8(v: u16) -> u16 {
    ((u32::from(v) * 65281 + 8_388_608) >> 24) as u16
}

/// Scene 17 (a), (b): every mode against the step 6.0 constants, 16 bit with
/// `HIGHRESPRECALC`, byte for byte (the same lcms version and algorithm as the script; the
/// step 6.0 (c) tolerance is not needed); the differs mark of the ISO 18619 rows as the
/// script decided.
#[test]
fn scene17_modes_match_the_step0_constants() {
    for ((src, dst, it, mode), (differs, input, expect)) in table() {
        let m = match mode.as_str() {
            "none" | "fix" => BpcMode::None,
            "lcms" => BpcMode::Lcms,
            "iso" => BpcMode::Iso18619,
            _ => panic!("mode {mode}"),
        };
        let t = link(&src, &dst, intent(&it), m, Precalc::High);
        assert_eq!(
            run(&t, &src, &dst, &input),
            expect,
            "{src} -> {dst} {it} {mode}"
        );
        assert_eq!(
            t.differs_from_lcms(),
            differs.unwrap_or(false),
            "{src} -> {dst} {it} {mode}: differs mark"
        );
    }
}

/// Scene 17 (b): on the "equal" pairs the ISO 18619 link is the lcms flag link, byte for byte,
/// with and without `HIGHRESPRECALC`; R is the lcms flag everywhere.
#[test]
fn iso_equal_pairs_are_the_lcms_link() {
    let mut equal = 0;
    for ((src, dst, it, mode), (differs, ..)) in table() {
        if mode != "iso" || differs != Some(false) {
            continue;
        }
        equal += usize::from(it != "R");
        let input = grid(named(&src).1);
        for precalc in [Precalc::High, Precalc::Default] {
            let iso = link(&src, &dst, intent(&it), BpcMode::Iso18619, precalc);
            let lcms = link(&src, &dst, intent(&it), BpcMode::Lcms, precalc);
            assert!(!iso.differs_from_lcms());
            assert_eq!(
                run(&iso, &src, &dst, &input),
                run(&lcms, &src, &dst, &input),
                "{src} -> {dst} {it} {precalc:?}"
            );
        }
    }
    assert_eq!(equal, 28, "the 28 equal pair-intents of step 6.0 (b)");
}

/// Scene 17 (a): without BPC a synthetic version 4 destination gives the link of its own
/// version 2 bytes (no forced BPC) at Perceptual and Saturation, except the §6.3.4.3 pairs
/// at Perceptual: a destination on tables with a source of version 2 (its rows are `fix`), and
/// a source of version 4 on tables, whose pair with the version 2 bytes is corrected.
#[test]
fn bypass_equals_the_version_2_destination() {
    let mut pairs = 0;
    for ((src, dst, it, mode), _) in table() {
        let Some(v2) = dst
            .strip_suffix("-v4")
            .filter(|_| dst != "sGrey-v4" && dst != "Lab-v4")
        else {
            continue;
        };
        if mode != "none" || it == "R" || (it == "P" && src == "ISOcoated-v4") {
            continue;
        }
        pairs += 1;
        let input = grid(named(&src).1);
        let none4 = link(&src, &dst, intent(&it), BpcMode::None, Precalc::High);
        let none2 = link(&src, v2, intent(&it), BpcMode::None, Precalc::High);
        assert_eq!(
            run(&none4, &src, &dst, &input),
            run(&none2, &src, v2, &input),
            "{src} -> {dst} {it}"
        );
    }
    assert!(pairs > 0);
}

//
//
//
#[test]
fn pso_to_srgb_v4_matches_research_31() {
    let input = [
        0, 0, 0, 65535, 39321, 32768, 32768, 58982, 65535, 65535, 65535, 65535,
    ];
    let rows: [(Intent, BpcMode, [u16; 9], u16); 6] = [
        (
            Intent::Perceptual,
            BpcMode::None,
            [30, 25, 21, 22, 20, 18, 14, 0, 0],
            0,
        ),
        (
            Intent::Saturation,
            BpcMode::None,
            [32, 25, 21, 22, 21, 19, 12, 0, 0],
            0,
        ),
        (
            Intent::Perceptual,
            BpcMode::Iso18619,
            [30, 24, 20, 21, 19, 17, 12, 0, 0],
            0,
        ),
        (
            Intent::Saturation,
            BpcMode::Iso18619,
            [31, 24, 20, 21, 20, 18, 10, 0, 0],
            0,
        ),
        (
            Intent::Perceptual,
            BpcMode::Lcms,
            [24, 26, 24, 12, 22, 22, 0, 0, 0],
            1,
        ),
        (
            Intent::Saturation,
            BpcMode::Lcms,
            [27, 27, 24, 15, 23, 22, 0, 0, 0],
            1,
        ),
    ];
    for (it, mode, expect, tol) in rows {
        let t = link("PSO", "sRGB-v4", it, mode, Precalc::High);
        let got: Vec<u16> = run(&t, "PSO", "sRGB-v4", &input)
            .into_iter()
            .map(to8)
            .collect();
        for (g, e) in got.iter().zip(expect) {
            assert!(
                g.abs_diff(e) <= tol,
                "{it:?} {mode:?}: {got:?} against {expect:?}"
            );
        }
        assert_eq!(t.differs_from_lcms(), mode != BpcMode::None);
    }
}

/// Two profiles are the two-profile link of [`Transform::new`] (the same words and the same
/// "differs from lcms" mark; PSO → sRGB-v4, a pair whose ISO 18619 matrix differs from the lcms
/// one at Perceptual); four profiles keep the lcms flag and carry the mark exactly at
/// Perceptual and Saturation with compensation on.
///
#[test]
fn chain_mode_per_pair() {
    let (pso, cmyk) = named("PSO");
    let (srgb4, rgb) = named("sRGB-v4");
    let input = grid(cmyk);
    let limits = Limits::default();
    for it in [
        Intent::Perceptual,
        Intent::RelativeColorimetric,
        Intent::Saturation,
    ] {
        for bpc in [false, true] {
            let options = Options {
                intent: it,
                black_point_compensation: bpc,
                precalc: Precalc::High,
            };
            let what = format!("{it:?}, bpc {bpc}");
            let pair = Transform::new(&pso, cmyk, &srgb4, rgb, &options, &limits).unwrap();
            let two = Transform::chain(&[&pso, &srgb4], cmyk, rgb, &options, &limits).unwrap();
            assert_eq!(
                run(&two, "PSO", "sRGB-v4", &input),
                run(&pair, "PSO", "sRGB-v4", &input),
                "{what}"
            );
            assert_eq!(two.differs_from_lcms(), pair.differs_from_lcms(), "{what}");
            let ps = it != Intent::RelativeColorimetric;
            assert_eq!(pair.differs_from_lcms(), ps && bpc, "{what}");
            let four = Transform::chain(&[&pso, &pso, &pso, &srgb4], cmyk, rgb, &options, &limits)
                .unwrap();
            assert_eq!(four.differs_from_lcms(), ps && bpc, "{what}");
        }
    }
}
