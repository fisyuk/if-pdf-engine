//! Blend modes on complemented values: 255 — no colourant (white), 0 — full colourant; for
//! additive spaces — values as is.

use crate::depth::{D8, Depth, Sample};
use crate::num::{clamp8, d128, mul};
use crate::rules::Rules;

/// A blend mode. The order of variants is as in ISO 32000-2:2020, 'Table 134 — Standard separable
/// blend modes' and 'Table 135 — Standard non-separable blend modes', then a mode outside the
/// standard. The output does not depend on the order of variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Mode {
    Normal,
    Multiply,
    Screen,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    /// ISO 32000-1 §11.3.5, Table 136 ([`crate::softlight`]).
    SoftLight,
    Overlay,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// The gs mode for overprint (§9): set by the device, in PDF — a gs name.
    CompatibleOverprint,
}

impl Mode {
    /// The mode by `/BM` name; `Compatible` is Normal (§5.2). Unknown names — `None`.
    pub fn from_name(name: &[u8]) -> Option<Mode> {
        Some(match name {
            b"Normal" | b"Compatible" => Mode::Normal,
            b"Multiply" => Mode::Multiply,
            b"Screen" => Mode::Screen,
            b"Overlay" => Mode::Overlay,
            b"HardLight" => Mode::HardLight,
            b"SoftLight" => Mode::SoftLight,
            b"ColorDodge" => Mode::ColorDodge,
            b"ColorBurn" => Mode::ColorBurn,
            b"Darken" => Mode::Darken,
            b"Lighten" => Mode::Lighten,
            b"Difference" => Mode::Difference,
            b"Exclusion" => Mode::Exclusion,
            b"Hue" => Mode::Hue,
            b"Saturation" => Mode::Saturation,
            b"Color" => Mode::Color,
            b"Luminosity" => Mode::Luminosity,
            b"CompatibleOverprint" => Mode::CompatibleOverprint,
            _ => return None,
        })
    }

    /// A non-separable mode (§5.3).
    pub fn non_separable(self) -> bool {
        matches!(
            self,
            Mode::Hue | Mode::Saturation | Mode::Color | Mode::Luminosity
        )
    }

    /// Modes in which a spot colourant blends as Normal (§5.4).
    pub(crate) fn spot_as_normal(self) -> bool {
        matches!(
            self,
            Mode::Difference
                | Mode::Exclusion
                | Mode::Hue
                | Mode::Saturation
                | Mode::Color
                | Mode::Luminosity
        )
    }

    /// An idempotent mode (§7.4): shading without `ca` in it needs no group.
    pub fn idempotent(self) -> bool {
        matches!(
            self,
            Mode::Normal
                | Mode::Darken
                | Mode::Lighten
                | Mode::Luminosity
                | Mode::Hue
                | Mode::Saturation
                | Mode::Color
        )
    }
}

/// Buffer channels: process ones (CMYK 4, RGB 3, Gray 1), then the page spot colourants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Layout {
    pub process: u8,
    pub spots: usize,
}

impl Layout {
    /// The number of colour channels.
    pub fn channels(&self) -> usize {
        usize::from(self.process) + self.spots
    }

    /// Process channels are additive (RGB, Gray): stored and blended as they are.
    pub fn additive(&self) -> bool {
        self.process != 4
    }
}

/// The mode value for all channels (§5): `b` — backdrop, `s` — source, `out` — result; all are
/// complemented values (for additive process channels — as they are). Non-separable modes take the
/// first three channels as R, G, B (in gray, one channel), the others (K and spot colourants) take
/// the source for Luminosity and the backdrop for Hue, Saturation, Color (§5.3). The set of blended
/// channels is not considered here.
pub fn blend(mode: Mode, b: &[u8], s: &[u8], out: &mut [u8], layout: &Layout) {
    blend_with::<D8>(mode, b, s, out, layout.process, &Rules::GS);
}

pub(crate) fn blend_with<D: Depth>(
    mode: Mode,
    b: &[D::S],
    s: &[D::S],
    out: &mut [D::S],
    process: u8,
    rules: &Rules,
) {
    if !mode.non_separable() {
        for ((o, &bv), &sv) in out.iter_mut().zip(b).zip(s) {
            *o = D::S::of(D::separable(mode, bv.get(), sv.get(), rules));
        }
        return;
    }
    let lead = if process >= 3 { 3 } else { 1 };
    let from_source = (mode == Mode::Luminosity) == rules.k_rule;
    for (i, ((o, &bv), &sv)) in out.iter_mut().zip(b).zip(s).enumerate() {
        if i >= lead {
            *o = if from_source { sv } else { bv };
        }
    }
    if lead == 1 {
        if let (Some(o), Some(&bv), Some(&sv)) = (out.first_mut(), b.first(), s.first()) {
            *o = if mode == Mode::Luminosity { sv } else { bv };
        }
        return;
    }
    let (Some(bt), Some(st)) = (triple(b), triple(s)) else {
        return;
    };
    for (o, v) in out.iter_mut().zip(D::non_separable(mode, bt, st, rules)) {
        *o = D::S::of(v);
    }
}

/// Non-separable mode, 8 bits, on three channels: the gs rule (§5.3) — the result before clamping;
/// without [`Rules::luminosity_int`] — ISO 32000-2 §11.3.5.3 ([`non_separable_iso`]).
pub(crate) fn non_separable8(mode: Mode, bt: [i32; 3], st: [i32; 3], rules: &Rules) -> [i32; 3] {
    if !rules.luminosity_int {
        return non_separable_iso(mode, bt, st, 255);
    }
    match mode {
        Mode::Luminosity => set_lum(bt, st),
        Mode::Color => set_lum(st, bt),
        Mode::Saturation => set_sat(bt, st),
        _ => set_sat(set_lum(st, bt), bt),
    }
}

/// Non-separable mode per ISO 32000-2 §11.3.5.3 and Table 135 at both depths: `b` is the backdrop
/// Cb, `s` the source Cs, complemented values 0…`max` (for CMYK C, M, Y are complemented like R, G,
/// B; K and spot colourants are in [`blend_with`]). Lum, SetLum, ClipColor, Sat, SetSat — in `f64`
/// on `v / max`; one rounding, at the end: `round(B·max)` (half away from zero), then clamping to
/// 0…`max`.
pub(crate) fn non_separable_iso(mode: Mode, b: [i32; 3], s: [i32; 3], max: i32) -> [i32; 3] {
    let m = f64::from(max);
    let cb = b.map(|v| f64::from(v) / m);
    let cs = s.map(|v| f64::from(v) / m);
    let r = match mode {
        Mode::Luminosity => iso::set_lum(cb, iso::lum(cs)),
        Mode::Color => iso::set_lum(cs, iso::lum(cb)),
        Mode::Saturation => iso::set_lum(iso::set_sat(cb, iso::sat(cs)), iso::lum(cb)),
        _ => iso::set_lum(iso::set_sat(cs, iso::sat(cb)), iso::lum(cb)),
    };
    r.map(|v| {
        debug_assert!(v.is_finite(), "{mode:?}: {b:?}, {s:?}");
        ((v * m).round() as i32).clamp(0, max)
    })
}

/// Helper functions of ISO 32000-2 §11.3.5.3 on values 0…1 (components — R, G, B).
mod iso {
    /// Lum(C) = 0,3 × R + 0,59 × G + 0,11 × B.
    pub(super) fn lum(c: [f64; 3]) -> f64 {
        0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
    }

    /// Sat(C) = max − min.
    pub(super) fn sat(c: [f64; 3]) -> f64 {
        c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
    }

    /// SetLum(C, l): shift by d = l − Lum(C), then ClipColor.
    pub(super) fn set_lum(c: [f64; 3], l: f64) -> [f64; 3] {
        let d = l - lum(c);
        clip_color(c.map(|v| v + d))
    }

    /// ClipColor(C): l = Lum(C), n and x are the min and max of the input; first n < 0, then x > 1.
    /// The conditions `l > n` and `x > l` only guard against division by 0 under `f64` noise: with
    /// n < 0 or x > 1 and unequal components they always hold, and equal components (grey) are not
    /// changed by the formula.
    fn clip_color(c: [f64; 3]) -> [f64; 3] {
        let l = lum(c);
        let n = c[0].min(c[1]).min(c[2]);
        let x = c[0].max(c[1]).max(c[2]);
        let mut c = c;
        if n < 0.0 && l > n {
            c = c.map(|v| l + ((v - l) * l) / (l - n));
        }
        if x > 1.0 && x > l {
            c = c.map(|v| l + ((v - l) * (1.0 - l)) / (x - l));
        }
        c
    }

    /// SetSat(C, s): if Cmax > Cmin — Cmid = (Cmid − Cmin) × s / (Cmax − Cmin), Cmax = s, otherwise
    /// Cmid = Cmax = 0; Cmin = 0. Min, mid, max — by the input values; with equal components the
    /// output does not depend on the choice (for equal min — 0, for equal max — s).
    pub(super) fn set_sat(c: [f64; 3], s: f64) -> [f64; 3] {
        let lo = c[0].min(c[1]).min(c[2]);
        let hi = c[0].max(c[1]).max(c[2]);
        if hi <= lo {
            return [0.0; 3];
        }
        c.map(|v| {
            if v == hi {
                s
            } else if v == lo {
                0.0
            } else {
                ((v - lo) * s) / (hi - lo)
            }
        })
    }
}

/// Count Ts8: for a blended pixel, β of the non-separable mode per ISO ([`non_separable_iso`],
/// `rules.luminosity_int == false`) and per the gs rule (§5.3, §16.4) differ in at least one of
/// the first three channels at the buffer depth. `b`, `s` are complemented values, `beta` is the
/// output of [`blend_with`]. The caller checks the backdrop alpha > 0 and a non-empty blend set.
/// An upper bound of pixels with a different result, like the O13 count.
///
pub(crate) fn nonsep_differs<D: Depth>(
    mode: Mode,
    [b, s, beta]: [&[D::S]; 3],
    process: u8,
    rules: &Rules,
) -> bool {
    if rules.luminosity_int || !mode.non_separable() || process < 3 {
        return false;
    }
    let (Some(bt), Some(st)) = (triple(b), triple(s)) else {
        return false;
    };
    let gs = Rules {
        luminosity_int: true,
        ..*rules
    };
    D::non_separable(mode, bt, st, &gs)
        .iter()
        .zip(beta)
        .any(|(&g, &v)| D::S::of(g) != v)
}

fn triple<S: Sample>(v: &[S]) -> Option<[i32; 3]> {
    match v {
        [a, b, c, ..] => Some([a.get(), b.get(), c.get()]),
        _ => None,
    }
}

/// Separable mode (§5.1).
#[inline(always)]
pub(crate) fn separable(mode: Mode, b: u8, s: u8, rules: &Rules) -> u8 {
    let (b, s) = (i32::from(b), i32::from(s));
    let v = match mode {
        Mode::Normal | Mode::CompatibleOverprint => s,
        Mode::Multiply => mul(b, s, rules),
        Mode::Screen => 255 - mul(255 - b, 255 - s, rules),
        Mode::Overlay => hard(s, b, rules),
        Mode::HardLight => hard(b, s, rules),
        Mode::SoftLight => crate::softlight::soft_light8(b, s, rules),
        Mode::ColorDodge => {
            let s1 = 255 - s;
            if b == 0 {
                0
            } else if b >= s1 {
                255
            } else {
                (510 * b + s1) / (2 * s1)
            }
        }
        Mode::ColorBurn => {
            let b1 = 255 - b;
            if b1 == 0 {
                255
            } else if b1 >= s {
                0
            } else {
                255 - (510 * b1 + s) / (2 * s)
            }
        }
        Mode::Darken => b.min(s),
        Mode::Lighten => b.max(s),
        Mode::Difference => (b - s).abs(),
        Mode::Exclusion => d128((255 - b) * s + b * (255 - s), rules),
        // Non-separable modes do not get here; just in case — Normal.
        Mode::Hue | Mode::Saturation | Mode::Color | Mode::Luminosity => s,
    };
    clamp8(v)
}

/// HardLight by backdrop `b` and source `s` (branch on `s`); Overlay — the same with swapped
/// arguments. `#[inline]`: the generic `D8` path is instantiated in the consumer crate, and without
/// it the call from the span loop is not inlined.
#[inline]
fn hard(b: i32, s: i32, rules: &Rules) -> i32 {
    if s < 128 {
        d128(2 * b * s, rules)
    } else {
        d128(65025 - 2 * (255 - b) * (255 - s), rules)
    }
}

/// Luminosity `⌊(77r + 151g + 28b + 128) / 256⌋` (§5.3).
fn lum(c: [i32; 3]) -> i32 {
    (77 * c[0] + 151 * c[1] + 28 * c[2] + 128).div_euclid(256)
}

/// SetLum(C, from) (§5.3).
fn set_lum(c: [i32; 3], from: [i32; 3]) -> [i32; 3] {
    let delta = (77 * (from[0] - c[0]) + 151 * (from[1] - c[1]) + 28 * (from[2] - c[2]) + 128)
        .div_euclid(256);
    let mut r = [c[0] + delta, c[1] + delta, c[2] + delta];
    if (r[0] | r[1] | r[2]) & 0x100 != 0 {
        let y = lum(from);
        let k = if delta > 0 {
            let max = r[0].max(r[1]).max(r[2]);
            ((255 - y) * 65536).div_euclid((max - y).max(1))
        } else {
            let min = r[0].min(r[1]).min(r[2]);
            (y * 65536).div_euclid((y - min).max(1))
        };
        for x in &mut r {
            *x = y + ((*x - y) * k + 32768).div_euclid(65536);
        }
    }
    r
}

/// SetSat(Cb, Cs) (§5.3): backdrop Cb with the saturation of Cs and the luminosity of Cb.
fn set_sat(cb: [i32; 3], cs: [i32; 3]) -> [i32; 3] {
    if cb[0] == cb[1] && cb[1] == cb[2] {
        return cb;
    }
    let lum_cb = lum(cb);
    let sat = cs[0].max(cs[1]).max(cs[2]) - cs[0].min(cs[1]).min(cs[2]);
    let min_b = cb[0].min(cb[1]).min(cb[2]);
    let max_b = cb[0].max(cb[1]).max(cb[2]);
    let k = (sat * 256).div_euclid((max_b - min_b).max(1));
    let mut r = cb.map(|x| ((x - min_b) * k + 128).div_euclid(256));
    let lum_c = lum(r);
    let delta = lum_cb - lum_c;
    if delta < 0 || delta + sat > 255 {
        let k = if delta < 0 {
            (lum_cb * 256).div_euclid(lum_c.max(1))
        } else {
            ((255 - lum_cb) * 256).div_euclid((sat - lum_c).max(1))
        };
        for x in &mut r {
            *x = lum_cb + ((*x - lum_c) * k + 128).div_euclid(256);
        }
    } else {
        for x in &mut r {
            *x += delta;
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmyk(c: [u8; 4]) -> [u8; 4] {
        c.map(|v| 255 - v)
    }

    #[test]
    fn hue_s73() {
        // S73: f(C); f(M, Hue) → C0 M131 Y0 K0 (for opaque ones β is the result).
        let b = cmyk([255, 0, 0, 0]);
        let s = cmyk([0, 255, 0, 0]);
        let mut out = [0u8; 4];
        blend(
            Mode::Hue,
            &b,
            &s,
            &mut out,
            &Layout {
                process: 4,
                spots: 0,
            },
        );
        assert_eq!(cmyk(out), [0, 131, 0, 0]);
    }

    /// Standard: operation without the gs integer-luminosity rule.
    const ISO: Rules = Rules {
        luminosity_int: false,
        ..Rules::ENGINE
    };

    const NONSEP: [Mode; 4] = [Mode::Hue, Mode::Saturation, Mode::Color, Mode::Luminosity];

    /// T3 (Ts8a): grey — one process colourant. Hue, Saturation, Color give the backdrop,
    /// Luminosity — the source, under ISO and under gs; on all 256 × 256 pairs this matches the RGB
    /// path under ISO on (g, g, g) (§11.3.5.3: grey through RGB and back).
    #[test]
    fn gray_is_rgb_iso() {
        for mode in NONSEP {
            for b in 0..=255u8 {
                for s in 0..=255u8 {
                    let want = if mode == Mode::Luminosity { s } else { b };
                    for rules in [ISO, Rules::GS] {
                        let mut out = [0u8];
                        blend_with::<D8>(mode, &[b], &[s], &mut out, 1, &rules);
                        assert_eq!(out[0], want, "{mode:?} {b} {s} {rules:?}");
                    }
                    let (bt, st) = ([i32::from(b); 3], [i32::from(s); 3]);
                    let rgb = non_separable_iso(mode, bt, st, 255);
                    assert_eq!(rgb, [i32::from(want); 3], "{mode:?} RGB {b} {s}");
                }
            }
        }
    }

    /// T4 (Ts8a): CMYK under ISO — the rows of T2 (`tests/nonsep_iso.rs`) in the complement: C, M,
    /// Y = 255 − R, G, B, backdrop K 40, source K 200. C, M, Y of the result — 255 − ISO from T2; K
    /// — the source's for Luminosity, the backdrop's for Hue, Saturation, Color.
    #[test]
    fn cmyk_iso() {
        let rows = [
            (Mode::Hue, [0, 0, 153], [51, 0, 0], [56, 0, 0]),
            (Mode::Luminosity, [0, 0, 102], [255, 0, 0], [65, 65, 167]),
            (
                Mode::Luminosity,
                [255, 51, 153],
                [51, 153, 255],
                [255, 67, 161],
            ),
            (Mode::Color, [204, 255, 51], [0, 204, 204], [129, 255, 255]),
            (Mode::Hue, [0, 204, 153], [204, 0, 0], [255, 87, 87]),
            (
                Mode::Saturation,
                [102, 204, 153],
                [204, 0, 255],
                [9, 255, 132],
            ),
        ];
        for (mode, cb, cs, rgb) in rows {
            let ink = |c: [u8; 3], k: u8| [255 - c[0], 255 - c[1], 255 - c[2], k];
            let b = cmyk(ink(cb, 40));
            let s = cmyk(ink(cs, 200));
            let mut out = [0u8; 4];
            blend_with::<D8>(mode, &b, &s, &mut out, 4, &ISO);
            let k = if mode == Mode::Luminosity { 200 } else { 40 };
            assert_eq!(cmyk(out), ink(rgb, k), "{mode:?} {cb:?} {cs:?}");
        }
    }

    #[test]
    fn dodge_s47() {
        // S47: X, then Z ColorDodge → C0 M0 Y127 K0.
        let b = cmyk([51, 102, 153, 25]);
        let s = cmyk([179, 76, 204, 63]);
        let mut out = [0u8; 4];
        blend(
            Mode::ColorDodge,
            &b,
            &s,
            &mut out,
            &Layout {
                process: 4,
                spots: 0,
            },
        );
        assert_eq!(cmyk(out), [0, 0, 127, 0]);
    }
}
