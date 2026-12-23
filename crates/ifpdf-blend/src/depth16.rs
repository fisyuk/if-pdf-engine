//! 16 bits (`psdcmyk16`): the numbers and the blend modes.
//!
//! Products are in `i64`; the division '⌊·⌋' rounds down, for negative values too (`i64` shift).
//! The `rounding` rollback — without the `+32768` and `+16384` additions.

use crate::depth::{D16, Depth};
use crate::mode::Mode;
use crate::rules::Rules;

/// `e(x) = x + ⌊x/32768⌋` — stretches 0…65535 to 0…65536 (§19.3).
#[inline(always)]
pub(crate) fn e(x: i64) -> i64 {
    x + (x >> 15)
}

/// Rounding addition `+32768` (the `rounding` rollback — 0).
#[inline(always)]
pub(crate) fn half16(rules: &Rules) -> i64 {
    if rules.rounding { 32768 } else { 0 }
}

/// Rounding addition `+16384` (the `rounding` rollback — 0).
#[inline(always)]
fn half15(rules: &Rules) -> i64 {
    if rules.rounding { 16384 } else { 0 }
}

#[inline(always)]
fn narrow(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Clamp to [0, 1]; NaN — 0.
fn unit(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

/// `⌊f32(65535·α) + ½⌋` (§19.4).
fn alpha16(alpha: f32) -> u16 {
    let v = 65535.0f32 * alpha;
    ((f64::from(v) + 0.5).floor() as i64).clamp(0, 65535) as u16
}

impl Depth for D16 {
    type S = u16;
    type Transfer = [u16; 257];
    const BITS: u32 = 16;
    const MAX: i32 = 65535;
    const WHOLE: i32 = 32768;
    const SIXTEEN: bool = true;

    #[inline(always)]
    fn union(a_b: i32, a_s: i32, rules: &Rules) -> i32 {
        let t = (65536 - e(i64::from(a_b))) * (65535 - i64::from(a_s)) + half16(rules);
        narrow(65535 - (t >> 16))
    }

    #[inline(always)]
    fn union_plane(a_g: i32, a_s: i32, rules: &Rules) -> i32 {
        let t = (65535 - i64::from(a_g)) * e(65535 - i64::from(a_s)) + half16(rules);
        narrow(65535 - (t >> 16))
    }

    #[inline(always)]
    fn union_prime(a_b: i32, a_s: i32, rules: &Rules) -> i32 {
        let t = (65535 - i64::from(a_b)) * (65535 - i64::from(a_s)) + half16(rules);
        narrow(65535 - ((t + (t >> 16)) >> 16))
    }

    #[inline(always)]
    fn ratio(a_s: i32, a_r: i32) -> i32 {
        let ar = i64::from(a_r).max(1);
        narrow(((65536 * i64::from(a_s) + ar / 2) / ar) / 2)
    }

    #[inline(always)]
    fn lerp(x: i32, y: i32, r: i32, rules: &Rules) -> i32 {
        let t = i64::from(r) * i64::from(y - x) + half15(rules);
        narrow(i64::from(x) + (t >> 15))
    }

    #[inline(always)]
    fn mstep(s: i32, beta: i32, a_b: i32, rules: &Rules) -> i32 {
        let h = if rules.mstep_stretch {
            e(i64::from(a_b)) >> 1
        } else {
            i64::from(a_b) >> 1
        };
        narrow(i64::from(s) + ((h * i64::from(beta - s) + half15(rules)) >> 15))
    }

    #[inline(always)]
    fn mark_round(b: i32, s: i32, beta: i32, a_b: i32, r: i32) -> i32 {
        let h = e(i64::from(a_b)) >> 1;
        let m = i64::from(s) + ((h * i64::from(beta - s) + 16384) >> 15);
        narrow(i64::from(b) + ((i64::from(r) * (m - i64::from(b)) + 16384) >> 15))
    }

    #[inline(always)]
    fn mul(x: i32, a: i32, rules: &Rules) -> i32 {
        narrow((i64::from(x) * e(i64::from(a)) + half16(rules)) >> 16)
    }

    #[inline(always)]
    fn separable(mode: Mode, b: i32, s: i32, rules: &Rules) -> i32 {
        separable16(mode, i64::from(b), i64::from(s), rules)
    }

    fn non_separable(mode: Mode, b: [i32; 3], s: [i32; 3], rules: &Rules) -> [i32; 3] {
        if !rules.luminosity_int {
            return crate::mode::non_separable_iso(mode, b, s, 65535);
        }
        let b = b.map(i64::from);
        let s = s.map(i64::from);
        let r = match mode {
            Mode::Luminosity => set_lum(b, s),
            Mode::Color => set_lum(s, b),
            Mode::Saturation => set_sat(b, s),
            _ => set_sat(set_lum(s, b), b),
        };
        r.map(|v| v.rem_euclid(65536) as i32)
    }

    #[inline(always)]
    fn decompose_k(alpha_p: i32, x: i32) -> i64 {
        // At x = 1 and α_P > 32769 k exceeds i32 (up to 4.29·10⁹): computed in i64.
        let (ap, x) = (i64::from(alpha_p), i64::from(x).max(1));
        (65535 * ap + x / 2) / x - ap
    }

    #[inline(always)]
    fn decompose(g: i32, p: i32, k: i64, rules: &Rules) -> i32 {
        let v = i64::from(g) + ((i64::from(g - p) * k + half16(rules)) >> 16);
        v.clamp(0, 65535) as i32
    }

    #[inline(always)]
    fn knockout_alpha(a_bd: i32, a_s: i32, rules: &Rules) -> i32 {
        let t = (65535 - i64::from(a_bd)) * i64::from(a_s) + half16(rules);
        ((i64::from(a_bd) + ((t + (t >> 16)) >> 16)) & 0xffff) as i32
    }

    #[inline(always)]
    fn knockout_px(b: i32, s: i32, a_bd: i32, a_s: i32, a_r: i32) -> i32 {
        let ar = i64::from(a_r).max(1);
        let bb = (i64::from(b) * e(i64::from(a_bd))) >> 16;
        let v = (bb * (65535 - i64::from(a_s)) + i64::from(s) * i64::from(a_s) + ar / 2) / ar;
        v.min(65535) as i32
    }

    #[inline(always)]
    fn overprint_k(a_b: i32, a_r: i32) -> i32 {
        narrow((65536 * i64::from(a_b)) / i64::from(a_r).max(1))
    }

    #[inline(always)]
    fn overprint_scale(k: i32, ink: i32) -> i32 {
        narrow(((i64::from(k) * i64::from(ink) + 32768) >> 16).min(65535))
    }

    #[inline(always)]
    fn plate(c: i32, a: i32) -> i32 {
        if a == 65535 {
            c
        } else if a == 0 {
            0
        } else {
            let ap = e(65535 - i64::from(a)) >> 1;
            narrow(i64::from(c) + ((16384 - i64::from(c) * ap) >> 15))
        }
    }

    #[inline(always)]
    fn plate_additive(c: i32, a: i32) -> i32 {
        if a == 0 {
            65535
        } else {
            let ap = e(65535 - i64::from(a)) >> 1;
            narrow(i64::from(c) + (((65535 - i64::from(c)) * ap + 16384) >> 15))
        }
    }

    #[inline(always)]
    fn luminosity(g: i32, a: i32) -> i32 {
        let g = i64::from(g);
        ((g + ((32768 - g * e(65535 - i64::from(a))) >> 16)) & 0xffff) as i32
    }

    fn object_alpha(opacity: f32, shape: f32) -> u16 {
        alpha16(unit(opacity) * unit(shape))
    }

    fn group_alpha(opacity: f32, shape: f32, _rules: &Rules) -> u16 {
        // §19.4: the object alpha and the group alpha have one formula (`group_alpha` has no
        // effect).
        alpha16(unit(opacity) * unit(shape))
    }

    fn mask_backdrop(gb: f32, rules: &Rules) -> (Option<u16>, u16) {
        let gb = gb.min(1.0);
        let inside = (65535.0 * f64::from(gb)).floor().clamp(0.0, 65535.0) as u16;
        let outside = if rules.bc_quant { alpha16(gb) } else { inside };
        (Some(inside), outside)
    }

    #[inline(always)]
    fn transfer(t: &[u16; 257], m: u16, rules: &Rules) -> u16 {
        let j = usize::from(m >> 8);
        let lo = i64::from(t.get(j).copied().unwrap_or(0));
        if !rules.tr_interp {
            return lo as u16;
        }
        let hi = i64::from(t.get(j + 1).copied().unwrap_or(0));
        ((lo + ((128 + (hi - lo) * i64::from(m & 255)) >> 8)) & 0xffff) as u16
    }

    fn identity() -> [u16; 257] {
        transfer_table16(|x| x)
    }

    fn transfer_table(f: &dyn Fn(f32) -> f32) -> [u16; 257] {
        transfer_table16(f)
    }
}

/// The `/TR` table on 257 nodes (§19.9): `T[i] = ⌊f32(65535·f32(f(f32(i/256)))) + ½⌋`, `T[256]` is
/// from f(1).
fn transfer_table16(f: impl Fn(f32) -> f32) -> [u16; 257] {
    std::array::from_fn(|i| {
        let x = if i == 256 { 1.0 } else { i as f32 / 256.0 };
        let y = f(x);
        let v = 65535.0f32 * if y.is_nan() { 0.0 } else { y };
        ((f64::from(v) + 0.5).floor() as i64).clamp(0, 65535) as u16
    })
}

/// Separable mode, 16 bits (§16.4), on complemented values.
#[inline(always)]
fn separable16(mode: Mode, b: i64, s: i64, rules: &Rules) -> i32 {
    let h = half16(rules);
    let v = match mode {
        Mode::Normal | Mode::CompatibleOverprint => s,
        Mode::Multiply => (e(b) * s + h) >> 16,
        Mode::Screen => 65535 - (((65536 - e(b)) * (65535 - s) + h) >> 16),
        Mode::Overlay => hard16(e(b) < 32768, b, s, h),
        Mode::HardLight => hard16(s < 32768, b, s, h),
        Mode::SoftLight => crate::softlight::soft_light16(b, s, rules),
        Mode::ColorDodge => {
            let s1 = 65535 - s;
            if b == 0 {
                0
            } else if b >= s1 {
                65535
            } else {
                (65535 * b + s1 / 2) / s1
            }
        }
        Mode::ColorBurn => {
            let b1 = 65535 - b;
            if b1 == 0 {
                65535
            } else if b1 >= s {
                0
            } else {
                65535 - (65535 * b1 + s / 2) / s
            }
        }
        Mode::Darken => b.min(s),
        Mode::Lighten => b.max(s),
        Mode::Difference => (b - s).abs(),
        Mode::Exclusion => ((65536 - e(b)) * s + e(b) * (65535 - s) + h) >> 16,
        Mode::Hue | Mode::Saturation | Mode::Color | Mode::Luminosity => s,
    };
    v.clamp(0, 65535) as i32
}

/// Overlay and HardLight (§16.4): `low` is the multiply branch.
#[inline(always)]
fn hard16(low: bool, b: i64, s: i64, h: i64) -> i64 {
    if low {
        (2 * e(b) * s + h) >> 16
    } else {
        (4_294_901_760 - 2 * (65536 - e(b)) * (65535 - s) + h) >> 16
    }
}

/// Luminosity `⌊(77r + 151g + 28b + 128)/256⌋` (§16.4).
fn lum(c: [i64; 3]) -> i64 {
    (77 * c[0] + 151 * c[1] + 28 * c[2] + 128) >> 8
}

/// SetLum(C, from), 16 bits (§16.4).
fn set_lum(c: [i64; 3], from: [i64; 3]) -> [i64; 3] {
    let delta = (77 * (from[0] - c[0]) + 151 * (from[1] - c[1]) + 28 * (from[2] - c[2]) + 128) >> 8;
    let mut r = [c[0] + delta, c[1] + delta, c[2] + delta];
    if r.iter().any(|&x| !(0..=65535).contains(&x)) {
        let y = lum(from);
        let k = if delta > 0 {
            let max = r[0].max(r[1]).max(r[2]);
            ((65535 - y) * 65536).div_euclid((max - y).max(1))
        } else {
            let min = r[0].min(r[1]).min(r[2]);
            (y * 65536).div_euclid((y - min).max(1))
        };
        for x in &mut r {
            *x = y + (((*x - y) * k + 32768) >> 16);
        }
    }
    r
}

/// SetSat(Cb, Cs), 16 bits (§16.4).
fn set_sat(cb: [i64; 3], cs: [i64; 3]) -> [i64; 3] {
    if cb[0] == cb[1] && cb[1] == cb[2] {
        return cb;
    }
    let lum_cb = lum(cb);
    let sat = cs[0].max(cs[1]).max(cs[2]) - cs[0].min(cs[1]).min(cs[2]);
    let min_b = cb[0].min(cb[1]).min(cb[2]);
    let max_b = cb[0].max(cb[1]).max(cb[2]);
    let k = (sat * 65536).div_euclid((max_b - min_b).max(1));
    let mut r = cb.map(|x| ((x - min_b) * k + 32768) >> 16);
    let lum_c = lum(r);
    let delta = lum_cb - lum_c;
    if delta < 0 || delta + sat > 65535 {
        let k = if delta < 0 {
            (lum_cb * 65536).div_euclid(lum_c.max(1))
        } else {
            ((65535 - lum_cb) * 65536).div_euclid((sat - lum_c).max(1))
        };
        for x in &mut r {
            *x = lum_cb + (((*x - lum_c) * k + 32768) >> 16);
        }
    } else {
        for x in &mut r {
            *x += delta;
        }
    }
    r
}
