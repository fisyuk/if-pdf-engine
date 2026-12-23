//! Compositor numbers: integer steps with exact rounding rules, object alpha and group alpha.
//!

use crate::rules::Rules;

/// `D(t) = ⌊(t + ⌊t/256⌋) / 256⌋` — division by 255 for an integer of any sign (§3.1).
#[inline]
pub(crate) fn d(t: i32) -> i32 {
    // ⌊t/256⌋ for an integer of any sign — an arithmetic shift.
    (t + (t >> 8)) >> 8
}

/// `D(t + 128)` — 'division by 255 with rounding' (on [0, 255²] this is exactly `round(t/255)`);
/// when the rule is rolled back — exact division dropping the fraction.
#[inline]
pub(crate) fn d128(t: i32, rules: &Rules) -> i32 {
    if rules.rounding {
        d(t + 128)
    } else {
        t.div_euclid(255)
    }
}

/// `M(a, b) = D(a·b + 128)` (§3.1).
#[inline]
pub(crate) fn mul(a: i32, b: i32, rules: &Rules) -> i32 {
    d128(a * b, rules)
}

/// `U(a, b) = 255 − M(255 − a, 255 − b)` — union of alphas (§3.1).
#[inline]
pub(crate) fn union(a: u8, b: u8, rules: &Rules) -> u8 {
    clamp8(255 - mul(255 - i32::from(a), 255 - i32::from(b), rules))
}

/// `R(aₛ, aᵣ) = ⌊(65536·aₛ + ⌊aᵣ/2⌋) / aᵣ⌋` — the source share, 16.16; `aᵣ > 0`.
#[inline]
pub(crate) fn ratio(a_s: u8, a_r: u8) -> i32 {
    let ar = i32::from(a_r).max(1);
    (65536 * i32::from(a_s) + ar / 2) / ar
}

/// `L(x, y, r) = ⌊(65536·x + r·(y − x) + 32768) / 65536⌋` (§3.1); when rolled back — `f64` dropping
/// the fraction.
#[inline]
pub(crate) fn lerp(x: i32, y: i32, r: i32, rules: &Rules) -> i32 {
    if rules.rounding {
        (65536 * x + r * (y - x) + 32768) >> 16
    } else {
        (f64::from(x) + f64::from(r) * f64::from(y - x) / 65536.0).trunc() as i32
    }
}

/// Clamp to 0…255.
#[inline]
pub(crate) fn clamp8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// The object alpha (§3.2): `⌊f32(255·α) + ½⌋`, α = `f32(opacity · shape)`; values are clamped to
/// [0, 1] (as `/ca` and `/CA` in gs).
pub fn object_alpha(opacity: f32, shape: f32) -> u8 {
    let alpha = unit(opacity) * unit(shape);
    let v = 255.0f32 * alpha;
    clamp8((f64::from(v) + 0.5).floor() as i32)
}

/// The group alpha (§3.2): `⌊f32(65535·α) + ½⌋ ≫ 8`. The group of a form, an object under a soft
/// mask (§7.2) and shading (§7.4) are quantised the same way.
pub fn group_alpha(opacity: f32, shape: f32) -> u8 {
    let alpha = unit(opacity) * unit(shape);
    let v = 65535.0f32 * alpha;
    let a16 = ((f64::from(v) + 0.5).floor() as i64).clamp(0, 65535);
    (a16 >> 8) as u8
}

/// Clamp to [0, 1]; NaN — 0.
fn unit(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_examples() {
        // §3.2: examples of object and group alpha.
        for (ca, obj, grp) in [
            (0.0, 0, 0),
            (1.0 / 255.0, 1, 1),
            (0.001, 0, 0),
            (0.002, 1, 0),
            (0.1, 26, 25),
            (0.3, 77, 76),
            (0.5, 128, 128),
            (0.7, 179, 179),
            (0.998, 254, 255),
            (0.999, 255, 255),
        ] {
            assert_eq!(object_alpha(ca, 1.0), obj, "object {ca}");
            assert_eq!(group_alpha(ca, 1.0), grp, "group {ca}");
        }
    }

    #[test]
    fn d_floor_negative() {
        assert_eq!(d(-32257), -127);
        assert_eq!(d(128), 0);
        assert_eq!(d(16257), 63);
    }
}
