//! Reading numbers as gs, the profiles of the recipe, parsing the TSV measurements.
//!

use std::path::Path;
use std::sync::Arc;

use crate::link::Space;

//
//
pub(crate) fn gs_f32(token: &str) -> f32 {
    let (neg, body) = match token.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    let whole = int.bytes().fold(0i32, |n, d| {
        n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
    });
    let (mut n, mut d) = (0f32, 1f32);
    for digit in frac.bytes() {
        if n > (f32::MAX - 9.0) / 10.0 {
            break;
        }
        n = 10f32.mul_add(n, f32::from(digit - b'0'));
        d *= 10.0;
    }
    let v = whole as f32 + n / d;
    if neg { -v } else { v }
}

/// The recipe profile from the fixtures of `ifpdf-icc`.
///
pub(crate) fn recipe(name: &str) -> Space {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-icc/tests/fixtures/icc")
        .join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Space::from_bytes(Arc::from(bytes)).unwrap()
}

pub(crate) const SRGB: &str = "sRGB.icc";
pub(crate) const SGREY: &str = "sGrey-v4.icc";
pub(crate) const ISO: &str = "ISOcoated_v2_bas.ICC";
pub(crate) const PSO: &str = "PSO_Uncoated_ISO12647_bas.ICC";

/// `WideGamutCompat-v4.icc` — a fixture next to the `group` tests: the Debian archive
/// `icc-profiles-free_2.4.tar.xz` (SHA-256 334241ba…156da, the same as for the recipe profiles),
/// the file `Compact-ICC-Profiles/profiles/WideGamutCompat-v4.icc`, 464 bytes, SHA-256
/// e55573dbdc70e88e1b308f2b69700b198b61328c290dad94e55fa5a85030a1f0, without edits; licence CC0
/// (`Compact-ICC-Profiles/license`, SHA-256 469d87b5…04d9). The same file — at the describer.
///
pub(crate) fn wide() -> Space {
    Space::from_bytes(Arc::from(
        &include_bytes!("group/WideGamutCompat-v4.icc")[..],
    ))
    .unwrap()
}

/// The TSV rows without comments, by columns.
pub(crate) fn rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').collect())
        .collect()
}
