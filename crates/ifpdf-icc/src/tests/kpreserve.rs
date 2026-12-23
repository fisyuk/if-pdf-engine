//! Links with black preservation. The expectations — `kpreserve.tsv`: lcms2 2.19.1
//! Homebrew via ctypes, independent of the bundled one.
//!

use std::path::Path;

use super::{FOGRA39, SGREY, SRGB, fixture, profile};
use crate::{
    BlackPreservation, ErrorKind, Intent, Limits, Model, Options, Precalc, Profile, Transform, ffi,
};

const TABLE: &str = include_str!("kpreserve.tsv");

/// `<CGATS>` — a `scnr` profile with one `A2B0` (source only), the fixture of `ifpdf-color`.
fn cgats() -> Profile {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-color/tests/fixtures/CGATS001Compat-v2-micro.icc");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Profile::from_bytes(&bytes, &Limits::default()).unwrap()
}

/// `<PSO>` with the class `class` in header bytes 12–15 (§7).
fn pso_as(class: &[u8; 4]) -> Profile {
    let mut bytes = fixture("PSO_Uncoated_ISO12647_bas.ICC");
    bytes[12..16].copy_from_slice(class);
    Profile::from_bytes(&bytes, &Limits::default()).unwrap()
}

fn options(intent: Intent, bpc: bool) -> Options {
    Options {
        intent,
        black_point_compensation: bpc,
        precalc: Precalc::High,
    }
}

/// The lcms2 intent code 10–15 → an intent and a mode; the other codes — `None`.
fn intent_of(code: u32) -> Option<(Intent, BlackPreservation)> {
    let mode = match code {
        10..=12 => BlackPreservation::KOnly,
        13..=15 => BlackPreservation::KPlane,
        _ => return None,
    };
    let intents = [
        Intent::Perceptual,
        Intent::RelativeColorimetric,
        Intent::Saturation,
    ];
    Some((intents[((code - 10) % 3) as usize], mode))
}

fn apply(link: &Transform, input: &[u16]) -> Vec<u16> {
    let mut out = vec![0u16; 4];
    link.apply(input, &mut out).unwrap();
    out
}

/// Codes 10–15 × BPC on/off, `<CGATS>` → `<ISO>`: the output — the script constants (u16, ±0), the
/// link mode is `Some`.
#[test]
fn modes_match_lcms_table() {
    let (src, dst) = (cgats(), profile(FOGRA39));
    let mut rows = 0;
    // One link per code and BPC: the table rows go in a row by them.
    let mut built: Option<((u32, bool), Transform)> = None;
    for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
        let v: Vec<u32> = line.split('\t').map(|x| x.parse().unwrap()).collect();
        let Some((intent, mode)) = intent_of(v[0]) else {
            continue;
        };
        let bpc = v[1] == 1;
        let input: Vec<u16> = v[3..7].iter().map(|&x| x as u16).collect();
        let expected: Vec<u16> = v[7..11].iter().map(|&x| x as u16).collect();
        if built.as_ref().is_none_or(|(key, _)| *key != (v[0], bpc)) {
            let link = Transform::new_preserving_black(
                &src,
                Model::Cmyk,
                &dst,
                Model::Cmyk,
                &options(intent, bpc),
                mode,
                &Limits::default(),
            )
            .unwrap();
            assert_eq!(link.black_preservation(), Some(mode), "{line}");
            built = Some(((v[0], bpc), link));
        }
        let Some((_, link)) = &built else {
            unreachable!()
        };
        assert_eq!(
            apply(link, &input),
            expected,
            "code {} BPC {bpc}: {line}",
            v[0]
        );
        rows += 1;
    }
    assert_eq!(rows, 6 * 2 * 8);
}

/// The ordinary path — exactly `Transform::new`, the mode `None`.
#[test]
fn ordinary_path_equals_new() {
    let cases: [(&str, Profile, Model, Profile, Model, Intent); 7] = [
        (
            "Absolute",
            cgats(),
            Model::Cmyk,
            profile(FOGRA39),
            Model::Cmyk,
            Intent::AbsoluteColorimetric,
        ),
        (
            "sGrey",
            profile(SGREY),
            Model::Gray,
            profile(FOGRA39),
            Model::Cmyk,
            Intent::RelativeColorimetric,
        ),
        (
            "sRGB",
            profile(SRGB),
            Model::Rgb,
            profile(FOGRA39),
            Model::Cmyk,
            Intent::RelativeColorimetric,
        ),
        (
            "Lab",
            Profile::lab_d50(),
            Model::Lab,
            profile(FOGRA39),
            Model::Cmyk,
            Intent::RelativeColorimetric,
        ),
        (
            "→ sRGB",
            cgats(),
            Model::Cmyk,
            profile(SRGB),
            Model::Rgb,
            Intent::RelativeColorimetric,
        ),
        (
            "→ PSO spac",
            cgats(),
            Model::Cmyk,
            pso_as(b"spac"),
            Model::Cmyk,
            Intent::RelativeColorimetric,
        ),
        (
            "→ PSO scnr",
            cgats(),
            Model::Cmyk,
            pso_as(b"scnr"),
            Model::Cmyk,
            Intent::RelativeColorimetric,
        ),
    ];
    // Inputs: `0 0 0 1` and `0.5 0.3 0.2 0.1` (u = ⌊c·65535⌋), for shorter models — the beginning.
    let inputs: [[u16; 4]; 2] = [[0, 0, 0, 65535], [32767, 19660, 13107, 6553]];
    for (name, src, src_model, dst, dst_model, intent) in &cases {
        for bpc in [true, false] {
            let options = options(*intent, bpc);
            let plain = Transform::new(
                src,
                *src_model,
                dst,
                *dst_model,
                &options,
                &Limits::default(),
            )
            .unwrap();
            assert_eq!(plain.black_preservation(), None);
            for mode in [BlackPreservation::KOnly, BlackPreservation::KPlane] {
                let link = Transform::new_preserving_black(
                    src,
                    *src_model,
                    dst,
                    *dst_model,
                    &options,
                    mode,
                    &Limits::default(),
                )
                .unwrap();
                assert_eq!(link.black_preservation(), None, "{name} {mode:?}");
                for input in &inputs {
                    let input = &input[..src_model.channels()];
                    let (mut a, mut b) =
                        (vec![0; dst_model.channels()], vec![0; dst_model.channels()]);
                    plain.apply(input, &mut a).unwrap();
                    link.apply(input, &mut b).unwrap();
                    assert_eq!(a, b, "{name} {mode:?} BPC {bpc} {input:?}");
                }
            }
        }
    }
}

/// The smallest budget at which `build` is built (binary search; the context memory grows with the
/// build, the outcome is monotonic in the budget).
fn threshold(build: impl Fn(&Limits) -> Result<Transform, crate::Error>) -> usize {
    let (mut lo, mut hi) = (1usize, 32 << 20);
    assert!(
        build(&Limits {
            max_memory: hi,
            ..Limits::default()
        })
        .is_ok()
    );
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match build(&Limits {
            max_memory: mid,
            ..Limits::default()
        }) {
            Ok(_) => hi = mid,
            Err(e) => {
                assert_eq!(e.kind, ErrorKind::Limit, "{mid}: {e}");
                lo = mid + 1;
            }
        }
    }
    lo
}

/// A memory refusal of a link with a mode — `Limit`, with no fall back to the ordinary link: a
/// budget between the threshold of `Transform::new` and the threshold of the link with a mode
/// (codes 11, 14; `<CGATS>` → `<ISO>`).
#[test]
fn limit_is_error_not_fallback() {
    let (src, dst) = (cgats(), profile(FOGRA39));
    let options = Options::default();
    let plain = threshold(|l| Transform::new(&src, Model::Cmyk, &dst, Model::Cmyk, &options, l));
    for mode in [BlackPreservation::KOnly, BlackPreservation::KPlane] {
        let build = |l: &Limits| {
            Transform::new_preserving_black(&src, Model::Cmyk, &dst, Model::Cmyk, &options, mode, l)
        };
        let own = threshold(build);
        eprintln!("threshold: Transform::new {plain}, {mode:?} {own}");
        assert!(own > plain, "{mode:?}: no window ({own} ≤ {plain})");
        let limits = Limits {
            max_memory: plain,
            ..Limits::default()
        };
        assert!(Transform::new(&src, Model::Cmyk, &dst, Model::Cmyk, &options, &limits).is_ok());
        let error = build(&limits).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{mode:?}");
    }
}

fn side(p: &Profile) -> ffi::Side<'_> {
    ffi::Side {
        source: p.source(),
        model: Model::Cmyk.code(),
        channels: 4,
    }
}

/// The shim accepts codes 0–3 and 10–15; 4, 9, 16 — a wrong call.
#[test]
fn shim_rejects_other_codes() {
    let (src, dst) = (cgats(), profile(FOGRA39));
    for code in [0, 3, 10, 15] {
        assert!(ffi::Handle::new(&side(&src), &side(&dst), code, true, 1, 256 << 20).is_ok());
    }
    for code in [4, 9, 16] {
        let failure = ffi::Handle::new(&side(&src), &side(&dst), code, true, 1, 256 << 20);
        assert!(matches!(failure, Err(ffi::Failure::Usage)), "{code}");
    }
}
