//! SoftLight: ISO 32000-1 §11.3.5, Table 136, on additive values — for CMYK and spot colourants
//! complemented (§11.3.4), like the other separable modes:
//!
//! B(b, s) = b − (1 − 2s)·b·(1 − b) at s ≤ ½, otherwise b + (2s − 1)·(D(b) − b);
//! D(x) = ((16x − 12)x + 4)x at x ≤ ¼, otherwise √x.
//!
//! 8 bits — gs integer arithmetic (the standard does not define rounding) with the tables Q and
//! T(b) = round(255·(D(b/255) − b/255)); both are computed here by formulas (T — by the ISO
//! formula). At 8 bits it departs from ISO by less than one.
//!
//!
//! 16 bits — per the standard in `f64` for all s, result ⌊65535·B + ½⌋. The gs rule (§16.4) departs
//! from ISO by more than one — gs error O13 ([`Rules::gs_softlight16`]): in gs mode — the §16.4
//! formula, in normal operation — ISO with a count of points where §16.4 would give another value.

use crate::depth16::{e, half16};
use crate::num::d128;
use crate::rules::Rules;

/// Q(b) = ⌊(b − b²/255)·65536/255 + ½⌋ (§5.1), b = 0…255, exact in integers: (b − b²/255)·65536/255
/// = 65536·b(255 − b)/65025, half — 65025/2. Exactly at a half the fraction never occurs (the
/// numerator is even, the denominator odd), so ⌊x + ½⌋ in `double` in gs and here is the same.
#[cfg(test)]
fn q_of(b: i64) -> i32 {
    ((2 * 65536 * b * (255 - b) + 65025) / 130_050) as i32
}

/// T(b) = round(255·(D(x) − x)), x = b/255, exact in integers. At x ≤ ¼ (b ≤ 63): 255·(D(x) − x) =
/// (16b³ − 3060b² + 195075b)/65025 ≥ 0; otherwise 255·(√x − x) = √(255b) − b, and round(√n) = k + 1
/// if n > k² + k (k = ⌊√n⌋), otherwise k. Exactly at a half neither branch occurs, so the rounding
/// direction does not matter.
#[cfg(test)]
fn t_of(b: i64) -> i32 {
    if b <= 63 {
        let n = 16 * b * b * b - 3060 * b * b + 195_075 * b;
        ((2 * n + 65025) / 130_050) as i32
    } else {
        let n = (255 * b).unsigned_abs();
        let k = n.isqrt();
        let round = if n > k * k + k { k + 1 } else { k };
        (round as i64 - b) as i32
    }
}

// Below — the same Q and T without tables and without division (`f32`), so that the span loop
// vectorises (speed); equality with [`q_of`], [`t_of`] on all 256 b — test
// `fast_equals_exact`.

/// Q(b), b = 0…255: round(x·65536/65025), x = b(255 − b) < 2²⁴.
#[inline(always)]
fn q_fast(b: i32) -> i32 {
    ((b * (255 - b)) as f32 * (65536.0 / 65025.0) + 0.5) as i32
}

/// T(b), b = 0…255: at b ≤ 63 — round(N/65025), N = 16b³ − 3060b² + 195075b < 2²⁴; otherwise
/// round(√(255b)) − b.
#[inline(always)]
fn t_fast(b: i32) -> i32 {
    let n = 16 * b * b * b - 3060 * b * b + 195_075 * b;
    let poly = (n as f32 / 65025.0 + 0.5) as i32;
    let root = ((255 * b) as f32).sqrt();
    let round = (root + 0.5) as i32 - b;
    if b <= 63 { poly } else { round }
}

/// SoftLight 8 bits (§5.1): b, s — complemented values 0…255, result before clamping.
#[inline(always)]
pub(crate) fn soft_light8(b: i32, s: i32, rules: &Rules) -> i32 {
    if s < 128 {
        let half = if rules.rounding { 32768 } else { 0 };
        b - (((255 - 2 * s) * q_fast(b) + half) >> 16)
    } else {
        b + d128((2 * s - 255) * t_fast(b), rules)
    }
}

/// SoftLight 16 bits: b, s — complemented values 0…65535. Per the standard ([`iso16`]); with
/// [`Rules::gs_softlight16`] — the gs formula ([`gs16`]).
#[inline(always)]
pub(crate) fn soft_light16(b: i64, s: i64, rules: &Rules) -> i64 {
    if rules.gs_softlight16 {
        gs16(b, s, rules)
    } else {
        iso16(b, s)
    }
}

/// 1/65535 and 1/65535².
const INV: f64 = 1.0 / 65535.0;
const INV2: f64 = 1.0 / (65535.0 * 65535.0);

/// ISO 32000-1 §11.3.5, Table 136 in `f64`: ⌊65535·B(b/65535, s/65535) + ½⌋. In 16-bit units: at 2s
/// ≤ 65535 — 65535·B = b − (65535 − 2s)·b·(65535 − b)/65535²; otherwise 65535·B = b + (2s −
/// 65535)·E/65535, E = 65535·D(b/65535) − b = √(65535·b) − b at b > 16383 and 16b³/65535² −
/// 12b²/65535 + 3b at b ≤ 16383 (x ≤ ¼). Products of integers below 2⁵³ are exact; divisions are by
/// multiplying by the reciprocal (without division the loop vectorises).
#[inline(always)]
pub(crate) fn iso16(b: i64, s: i64) -> i64 {
    let bf = b as f64;
    let v = if 2 * s <= 65535 {
        bf - (65535 - 2 * s) as f64 * bf * (65535 - b) as f64 * INV2
    } else {
        let e = if b <= 16383 {
            16.0 * bf * bf * bf * INV2 - 12.0 * bf * bf * INV + 3.0 * bf
        } else {
            (65535.0 * bf).sqrt() - bf
        };
        bf + (2 * s - 65535) as f64 * e * INV
    };
    (v + 0.5).floor() as i64
}

/// The gs formula: at s < 32768 — b − ⌊((65535 − 2s)·e(b − ⌊b·e(b)/65536⌋) + 32768)/65536⌋,
/// otherwise b + ⌊((2s − 65535)·257·T(⌊b/256⌋) + 32768)/65536⌋ with the 8-bit T. The products of
/// the s < 32768 branch are less than 2³⁴ — exact in `f64`, ⌊·/65536⌋ is a multiplication by 2⁻¹⁶
/// and `floor`; the s ≥ 32768 branch is in `i32` (|(2s − 65535)·257·T| < 2³¹).
///
#[inline(always)]
pub(crate) fn gs16(b: i64, s: i64, rules: &Rules) -> i64 {
    const SHIFT: f64 = 1.0 / 65536.0;
    let h = half16(rules);
    if s < 32768 {
        let q = ((b as f64 * e(b) as f64) * SHIFT).floor() as i64;
        let u = b - q;
        let r = (((65535 - 2 * s) as f64 * e(u) as f64 + h as f64) * SHIFT).floor() as i64;
        b - r
    } else {
        let (b32, s32) = (b as i32, s as i32);
        let t = t_fast(b32 >> 8);
        i64::from(b32 + (((2 * s32 - 65535) * 257 * t + h as i32) >> 16))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::{D8, D16, Depth};
    use crate::mode::Mode;

    /// B(b, s) of ISO 32000-1 §11.3.5, Table 136 on fractions 0…1 — the test's own expression.
    fn iso(b: f64, s: f64) -> f64 {
        let d = |x: f64| {
            if x <= 0.25 {
                16.0 * x * x * x - 12.0 * x * x + 4.0 * x
            } else {
                x.sqrt()
            }
        };
        if s <= 0.5 {
            b - (1.0 - 2.0 * s) * b * (1.0 - b)
        } else {
            b + (2.0 * s - 1.0) * (d(b) - b)
        }
    }

    /// 65535·B for integer b, s of 16 bits: the s ≤ ½ branch — an exact fraction of integers, the
    /// other one — [`iso`].
    fn iso_units16(b: i64, s: i64) -> f64 {
        if 2 * s <= 65535 {
            let n = (65535 - 2 * s) * b * (65535 - b);
            b as f64 - n as f64 / (65535.0 * 65535.0)
        } else {
            65535.0 * iso(b as f64 / 65535.0, s as f64 / 65535.0)
        }
    }

    /// Two paths to one T: in integers and the same ISO formula in `f64` with `sqrt`; Q — in
    /// integers and in `f64`.
    #[test]
    fn t_is_iso_formula() {
        for b in 0..256i64 {
            let x = b as f64 / 255.0;
            let d = if x <= 0.25 {
                ((16.0 * x - 12.0) * x + 4.0) * x
            } else {
                x.sqrt()
            };
            let want = (255.0 * (d - x)).round() as i32;
            assert_eq!(t_of(b), want, "b = {b}");
            let q = ((b as f64 - (b * b) as f64 / 255.0) * 65536.0 / 255.0 + 0.5).floor();
            assert_eq!(q_of(b), q as i32, "Q, b = {b}");
        }
    }

    /// Two paths to the same Q and T: without a table (`f32`, span loop) and exact in integers — on
    /// all 256 values of b.
    #[test]
    fn fast_equals_exact() {
        for b in 0..256 {
            assert_eq!(q_fast(b), q_of(i64::from(b)), "Q, b = {b}");
            assert_eq!(t_fast(b), t_of(i64::from(b)), "T, b = {b}");
        }
    }

    /// 8 bits: all 65,536 pairs — |own − 255·B_ISO| < 1, the same in normal operation and in
    /// gs mode.
    #[test]
    fn eight_bit_all_pairs_within_one() {
        let mut worst = (0.0f64, 0, 0);
        for b in 0..=255i32 {
            for s in 0..=255i32 {
                let own = D8::separable(Mode::SoftLight, b, s, &Rules::ENGINE);
                assert_eq!(own, D8::separable(Mode::SoftLight, b, s, &Rules::GS));
                let want = 255.0 * iso(f64::from(b) / 255.0, f64::from(s) / 255.0);
                let d = (f64::from(own) - want).abs();
                if d > worst.0 {
                    worst = (d, b, s);
                }
            }
        }
        assert!(worst.0 < 1.0, "largest |Δ| {worst:?}");
        eprintln!("8 bits: largest |Δ| {worst:?}");
    }

    fn check16(b: i64, s: i64, worst: &mut (f64, i64, i64)) {
        let own = D16::separable(Mode::SoftLight, b as i32, s as i32, &Rules::ENGINE);
        let d = (f64::from(own) - iso_units16(b, s)).abs();
        assert!(d <= 0.5 + 1e-9, "b = {b}, s = {s}: own {own}, |Δ| {d}");
        if d > worst.0 {
            *worst = (d, b, s);
        }
    }

    /// 16 bits in normal operation: the grid b step 7 × s step 61 and 10⁶ random pairs — |own −
    /// 65535·B_ISO| ≤ 0.5 + 10⁻⁹.
    #[test]
    fn sixteen_bit_iso_grid_and_random() {
        let mut worst = (0.0, 0, 0);
        for b in (0..=65535i64).step_by(7) {
            for s in (0..=65535i64).step_by(61) {
                check16(b, s, &mut worst);
            }
        }
        let mut x: u64 = 0x5149_0001;
        for _ in 0..1_000_000 {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let (b, s) = (((x >> 33) & 0xffff) as i64, ((x >> 17) & 0xffff) as i64);
            check16(b, s, &mut worst);
        }
        eprintln!("16 bits: largest |Δ| {worst:?}");
    }

    /// 16 bits: all 2³² pairs (release: `cargo test --release -p ifpdf-blend -- --ignored`).
    #[test]
    #[ignore]
    fn sixteen_bit_iso_all_pairs() {
        let mut worst = (0.0, 0, 0);
        for b in 0..=65535i64 {
            for s in 0..=65535i64 {
                check16(b, s, &mut worst);
            }
        }
        eprintln!("16 bits, all pairs: largest |Δ| {worst:?}");
    }

    /// Two paths to the gs §16.4 rule: [`gs16`] (`f64` and `i32`, without a table) and the same
    /// formula in `i64` with T in integers — on the grid b step 7 × s step 61 and the edges.
    #[test]
    fn gs16_equals_integer_formula() {
        let e = |x: i64| x + (x >> 15);
        let plain = |b: i64, s: i64| {
            if s < 32768 {
                b - (((65535 - 2 * s) * e(b - ((b * e(b)) >> 16)) + 32768) >> 16)
            } else {
                b + (((2 * s - 65535) * 257 * i64::from(t_of(b >> 8)) + 32768) >> 16)
            }
        };
        let edges = [0, 1, 255, 256, 16383, 16384, 32767, 32768, 65534, 65535];
        let grid = |step: usize| (0..=65535i64).step_by(step).chain(edges);
        for b in grid(7) {
            for s in grid(61) {
                assert_eq!(gs16(b, s, &Rules::GS), plain(b, s), "b = {b}, s = {s}");
            }
        }
    }

    /// Three pairs where gs (§16.4) and ISO differ by more than one: in normal operation —
    /// ISO, in gs mode — §16.4.
    #[test]
    fn three_pairs_engine_and_gs() {
        for (b, s, engine, gs) in [
            (849, 19, 11, 10),
            (40000, 50000, 45890, 45812),
            (1000, 60000, 3344, 2922),
        ] {
            let own = D16::separable(Mode::SoftLight, b, s, &Rules::ENGINE);
            let gs_mode = D16::separable(Mode::SoftLight, b, s, &Rules::GS);
            assert_eq!((own, gs_mode), (engine, gs), "b = {b}, s = {s}");
            let want = iso_units16(i64::from(b), i64::from(s));
            assert!((f64::from(own) - want).abs() <= 0.5, "{b} {s}: ISO {want}");
            assert!(
                (f64::from(gs_mode) - want).abs() > 1.0,
                "{b} {s}: ISO {want}"
            );
        }
    }
}
