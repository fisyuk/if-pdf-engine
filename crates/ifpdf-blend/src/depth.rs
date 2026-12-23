//! Buffer depth: the sample and the number kernels of the compositor.
//!
//! The compositor is generic over [`Depth`]: [`D8`] is the 8-bit path of `tiffsep`, [`D16`] is the
//! 16-bit path of `psdcmyk16` (§19). There is no per-pixel branching on depth: every kernel is
//! `#[inline(always)]`, the code is monomorphised.
//!
//!
//! Values in the kernels are `i32` (sample 0…`MAX` and complemented values); for `D16` the products
//! are computed in `i64` (x·e(a), the Overlay constant and 65536·aₛ do not fit in `i32`).

use std::fmt::Debug;
use std::hash::Hash;
use std::ops::BitXor;

use crate::mode::Mode;
use crate::num::{clamp8, d, d128, lerp, mul, ratio, union};
use crate::rules::Rules;

mod sealed {
    pub trait Sealed {}
    impl Sealed for u8 {}
    impl Sealed for u16 {}
    impl Sealed for super::D8 {}
    impl Sealed for super::D16 {}
}

/// A buffer sample: `u8` or `u16`.
pub trait Sample:
    sealed::Sealed
    + Copy
    + Default
    + Eq
    + Ord
    + Hash
    + Debug
    + Send
    + Sync
    + BitXor<Output = Self>
    + 'static
{
    /// The largest value (255 or 65535).
    const MAX: Self;
    /// The value as `i32`.
    fn get(self) -> i32;
    /// The value `v` clamped to 0…`MAX`.
    fn of(v: i32) -> Self;
}

impl Sample for u8 {
    const MAX: u8 = 255;

    #[inline(always)]
    fn get(self) -> i32 {
        i32::from(self)
    }

    #[inline(always)]
    fn of(v: i32) -> u8 {
        clamp8(v)
    }
}

impl Sample for u16 {
    const MAX: u16 = 65535;

    #[inline(always)]
    fn get(self) -> i32 {
        i32::from(self)
    }

    #[inline(always)]
    fn of(v: i32) -> u16 {
        v.clamp(0, 65535) as u16
    }
}

/// The compositor bit depth. A sealed trait: implemented by [`D8`] and [`D16`].
pub trait Depth:
    sealed::Sealed + Copy + Debug + Default + PartialEq + Eq + Hash + Send + Sync + 'static
{
    /// A sample.
    type S: Sample;
    /// The mask `/TR` table: 256 values of 8 bits or 257 of 16 (§8.4, §19.9).
    type Transfer: Clone + Debug + PartialEq + Eq + Send + Sync;
    /// Bits per sample.
    const BITS: u32;
    /// The largest sample value.
    const MAX: i32;
    /// The source share `r` at which `L(b, m, r) = m` (the whole share).
    const WHOLE: i32;
    /// The 16-bit path: the rules and errors of §19, which 8 bits do not have, apply.
    const SIXTEEN: bool;

    // The kernels below (`#[doc(hidden)]`) are internal to the crate: `pixel`, `stack` and `span`
    // use them, they need not be called from outside.

    #[doc(hidden)]
    /// `U(a_b, aₛ)` — the union of alphas on marking and composing (§3.1, §19.3).
    fn union(a_b: i32, a_s: i32, rules: &Rules) -> i32;
    #[doc(hidden)]
    /// Updating the alpha plane of the group and of the shape on marking (§4 item 4, §19.5 item 4).
    fn union_plane(a_g: i32, a_s: i32, rules: &Rules) -> i32;
    #[doc(hidden)]
    /// `U′` (§19.3): the union without stretching — the fast path under a mask (§19.7) and
    /// non-Normal knockout (§19.8). For 8 bits it is `U`.
    fn union_prime(a_b: i32, a_s: i32, rules: &Rules) -> i32;
    #[doc(hidden)]
    /// `R(aₛ, aᵣ)` — the source share; `aᵣ > 0`.
    fn ratio(a_s: i32, a_r: i32) -> i32;
    #[doc(hidden)]
    /// `L(x, y, r)` — the step from x to y.
    fn lerp(x: i32, y: i32, r: i32, rules: &Rules) -> i32;
    #[doc(hidden)]
    /// The blending step m by the backdrop alpha: m = ŝ + the share a_b of (β − ŝ).
    fn mstep(s: i32, beta: i32, a_b: i32, rules: &Rules) -> i32;
    #[doc(hidden)]
    /// m and L with a rounding rule (the fast path of a segment, without branching on rules).
    fn mark_round(b: i32, s: i32, beta: i32, a_b: i32, r: i32) -> i32;
    #[doc(hidden)]
    /// `M(x, a)` — multiplication by alpha (alpha × mask, group alpha × π).
    fn mul(x: i32, a: i32, rules: &Rules) -> i32;
    #[doc(hidden)]
    /// A separable mode (§5.1, §16.4) on complemented values.
    fn separable(mode: Mode, b: i32, s: i32, rules: &Rules) -> i32;
    #[doc(hidden)]
    /// Non-separable mode on three complemented channels, as sample values. With
    /// `Rules::luminosity_int`: the gs integer rule (§5.3, §16.4). Without it: ISO 32000-2
    /// §11.3.5.3 (`mode::non_separable_iso`), the value already clamped to 0…max.
    fn non_separable(mode: Mode, b: [i32; 3], s: [i32; 3], rules: &Rules) -> [i32; 3];
    #[doc(hidden)]
    /// k of decomposition (§6.3 item 3); `x > 0`. With 16 bits k can exceed `i32`.
    fn decompose_k(alpha_p: i32, x: i32) -> i64;
    #[doc(hidden)]
    /// Channel decomposition: ĝ + the share k of (ĝ − p̂), clamped.
    fn decompose(g: i32, p: i32, k: i64, rules: &Rules) -> i32;
    #[doc(hidden)]
    /// The alpha of the knockout's own Normal formula (§6.5, §16.5).
    fn knockout_alpha(a_bd: i32, a_s: i32, rules: &Rules) -> i32;
    #[doc(hidden)]
    /// A channel of the knockout's own Normal formula; `a_r > 0`.
    fn knockout_px(b: i32, s: i32, a_bd: i32, a_s: i32, a_r: i32) -> i32;
    #[doc(hidden)]
    /// The overprint multiplier, step 4 (§9.2, §16.7): `a_b ≠ a_r`, `a_r > 0`.
    fn overprint_k(a_b: i32, a_r: i32) -> i32;
    #[doc(hidden)]
    /// A non-drawn overprint channel (in colourant terms) by the multiplier.
    fn overprint_scale(k: i32, ink: i32) -> i32;
    #[doc(hidden)]
    /// Output of the CMYK and spot colourants onto white (§11, §19.14).
    fn plate(c: i32, a: i32) -> i32;
    #[doc(hidden)]
    /// Output of a process channel of an RGB and Gray buffer (the value as it is).
    fn plate_additive(c: i32, a: i32) -> i32;
    #[doc(hidden)]
    /// The end of a Luminosity mask — gray onto black by alpha, `0 < a < MAX` (§8.4, §19.9).
    fn luminosity(g: i32, a: i32) -> i32;
    /// The object alpha (§3.2, §19.4).
    fn object_alpha(opacity: f32, shape: f32) -> Self::S;
    /// The group alpha (§3.2, §19.4); with `group_alpha` off — as for an object.
    fn group_alpha(opacity: f32, shape: f32, rules: &Rules) -> Self::S;
    /// The mask `/BC` (§8.2, §19.9): the initial gray inside the box (`None` — no initial value,
    /// zeros) and the background bg outside the box, both before `/TR`.
    fn mask_backdrop(gb: f32, rules: &Rules) -> (Option<Self::S>, Self::S);
    #[doc(hidden)]
    /// The mask value μ after `/TR`.
    fn transfer(t: &Self::Transfer, m: Self::S, rules: &Rules) -> Self::S;
    /// The identity `/TR` table.
    fn identity() -> Self::Transfer;
    /// The `/TR` table of the function `f` (§8.4: 256 nodes i/255; §19.9: 257 nodes i/256).
    fn transfer_table(f: &dyn Fn(f32) -> f32) -> Self::Transfer;
}

/// 8 bits: `tiffsep`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct D8;

impl Depth for D8 {
    type S = u8;
    type Transfer = [u8; 256];
    const BITS: u32 = 8;
    const MAX: i32 = 255;
    const WHOLE: i32 = 65536;
    const SIXTEEN: bool = false;

    #[inline(always)]
    fn union(a_b: i32, a_s: i32, rules: &Rules) -> i32 {
        i32::from(union(a_b as u8, a_s as u8, rules))
    }

    #[inline(always)]
    fn union_plane(a_g: i32, a_s: i32, rules: &Rules) -> i32 {
        i32::from(union(a_g as u8, a_s as u8, rules))
    }

    #[inline(always)]
    fn union_prime(a_b: i32, a_s: i32, rules: &Rules) -> i32 {
        i32::from(union(a_b as u8, a_s as u8, rules))
    }

    #[inline(always)]
    fn ratio(a_s: i32, a_r: i32) -> i32 {
        ratio(a_s as u8, a_r as u8)
    }

    #[inline(always)]
    fn lerp(x: i32, y: i32, r: i32, rules: &Rules) -> i32 {
        lerp(x, y, r, rules)
    }

    #[inline(always)]
    fn mstep(s: i32, beta: i32, a_b: i32, rules: &Rules) -> i32 {
        s + d128(a_b * (beta - s), rules)
    }

    #[inline(always)]
    fn mark_round(b: i32, s: i32, beta: i32, a_b: i32, r: i32) -> i32 {
        let m = s + d(a_b * (beta - s) + 128);
        (65536 * b + r * (m - b) + 32768) >> 16
    }

    #[inline(always)]
    fn mul(x: i32, a: i32, rules: &Rules) -> i32 {
        mul(x, a, rules)
    }

    #[inline(always)]
    fn separable(mode: Mode, b: i32, s: i32, rules: &Rules) -> i32 {
        i32::from(crate::mode::separable(mode, b as u8, s as u8, rules))
    }

    #[inline]
    fn non_separable(mode: Mode, b: [i32; 3], s: [i32; 3], rules: &Rules) -> [i32; 3] {
        crate::mode::non_separable8(mode, b, s, rules)
    }

    #[inline(always)]
    fn decompose_k(alpha_p: i32, x: i32) -> i64 {
        i64::from((510 * alpha_p + x) / (2 * x) - alpha_p)
    }

    #[inline(always)]
    fn decompose(g: i32, p: i32, k: i64, rules: &Rules) -> i32 {
        // At 8 bits k ≤ 510·255/2: fits in i32 without loss, the arithmetic is as before.
        let k = k as i32;
        (g + d128((g - p) * k, rules)).clamp(0, 255)
    }

    #[inline(always)]
    fn knockout_alpha(a_bd: i32, a_s: i32, rules: &Rules) -> i32 {
        a_bd + d128((255 - a_bd) * a_s, rules)
    }

    #[inline(always)]
    fn knockout_px(b: i32, s: i32, a_bd: i32, a_s: i32, a_r: i32) -> i32 {
        let v = (b * a_bd * (255 - a_s) + s * 255 * a_s + 128 * a_r) / (255 * a_r);
        v.min(255)
    }

    #[inline(always)]
    fn overprint_k(a_b: i32, a_r: i32) -> i32 {
        (256 * a_b) / a_r.max(1)
    }

    #[inline(always)]
    fn overprint_scale(k: i32, ink: i32) -> i32 {
        ((k * ink + 128) / 256).min(255)
    }

    #[inline(always)]
    fn plate(c: i32, a: i32) -> i32 {
        if a == 255 {
            c
        } else if a == 0 {
            0
        } else {
            c + d(128 - c * (255 - a))
        }
    }

    #[inline(always)]
    fn plate_additive(c: i32, a: i32) -> i32 {
        if a == 0 {
            255
        } else {
            c + d((255 - c) * (255 - a) + 128)
        }
    }

    #[inline(always)]
    fn luminosity(g: i32, a: i32) -> i32 {
        g + d(128 - g * (255 - a))
    }

    #[inline]
    fn object_alpha(opacity: f32, shape: f32) -> u8 {
        crate::num::object_alpha(opacity, shape)
    }

    #[inline]
    fn group_alpha(opacity: f32, shape: f32, rules: &Rules) -> u8 {
        if rules.group_alpha {
            crate::num::group_alpha(opacity, shape)
        } else {
            crate::num::object_alpha(opacity, shape)
        }
    }

    fn mask_backdrop(gb: f32, rules: &Rules) -> (Option<u8>, u8) {
        let gb = gb.min(1.0);
        let inside = clamp8(f64::from(255.0f32 * gb).floor() as i32);
        let outside = if rules.bc_quant {
            let v = 65535.0f32 * gb;
            (((f64::from(v) + 0.5).floor() as i64).clamp(0, 65535) / 256) as u8
        } else {
            inside
        };
        ((inside != 0).then_some(inside), outside)
    }

    #[inline(always)]
    fn transfer(t: &[u8; 256], m: u8, _rules: &Rules) -> u8 {
        t.get(usize::from(m)).copied().unwrap_or(m)
    }

    fn identity() -> [u8; 256] {
        std::array::from_fn(|i| i as u8)
    }

    fn transfer_table(f: &dyn Fn(f32) -> f32) -> [u8; 256] {
        std::array::from_fn(|i| {
            let y = f(i as f32 / 255.0);
            (f64::from(255.0f32 * y) + 0.5).floor().clamp(0.0, 255.0) as u8
        })
    }
}

/// 16 bits: `psdcmyk16`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct D16;
