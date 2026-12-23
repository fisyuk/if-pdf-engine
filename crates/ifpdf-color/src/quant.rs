//! Quantisation down to the plate (§5) and the DeviceGray → K curve (§4.4).
//!
//! **Path K** (§5.2): the component c is `f32` after clamping to [0, 1] (§5.1); u = ⌊c·65535⌋ (the
//! multiplication in `f64`); u′ is u for the identity link (DeviceCMYK, §4.1) or the gray curve
//! output; frac = (u′ >> 1) − (u′ >> 13); cv = 2·frac + (frac >> 11). The plate value: 16 bits is
//! cv, 8 bits is cv >> 8 (§5.5), not rounding. The 8-bit sample of the composite CMYK device
//! (gs `tiff32nc`) is the nearest level, [`device_eight`].
//!
//! **DeviceGray → K** (§4.4): C = M = Y = 0, K = path K from v(u): a one-dimensional table of 49
//! nodes with integer interpolation; there are two tables, by intent.

/// The rendering intent (`ri`, `/RI`). The gray curve: Relative and Absolute share one table,
/// Perceptual and Saturation the other (§4.4). An unknown name has already been brought to Relative
/// by the interpreter.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum Intent {
    Perceptual,
    #[default]
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

/// The nodes of the gray curve y₀…y₄₈, Relative and Absolute (§4.4, the table 'Nodes').
///
/// This is not profile data. Nodes 8 and 40 are not distinguishable by the measurement (54612 or
/// 54613, 10920 or 10921) and give the same output on all inputs; here — the smaller ones, as in
/// §4.4.
///
///
const RELATIVE: [u16; 49] = [
    65535, 64170, 62804, 61439, 60074, 58708, 57343, 55978, 54612, 53247, 51882, 50517, 49151,
    47785, 46420, 45054, 43689, 42324, 40958, 39593, 38228, 36862, 35497, 34132, 32767, 31402,
    30037, 28672, 27305, 25940, 24575, 23209, 21844, 20479, 19113, 17748, 16383, 15016, 13651,
    12286, 10920, 9555, 8190, 6825, 5459, 4094, 2729, 1363, 0,
];

/// The nodes of the gray curve y₀…y₄₈, Perceptual and Saturation (§4.4; the origin — as for
/// [`RELATIVE`]).
const PERCEPTUAL: [u16; 49] = [
    65307, 63947, 62586, 61225, 59865, 58504, 57144, 55783, 54422, 53062, 51701, 50341, 48980,
    47619, 46259, 44898, 43538, 42177, 40816, 39456, 38095, 36734, 35374, 34013, 32653, 31293,
    29932, 28572, 27210, 25850, 24489, 23128, 21768, 20407, 19046, 17686, 16326, 14964, 13604,
    12244, 10882, 9522, 8162, 6802, 5440, 4080, 2720, 1358, 0,
];

fn nodes(intent: Intent) -> &'static [u16; 49] {
    match intent {
        Intent::RelativeColorimetric | Intent::AbsoluteColorimetric => &RELATIVE,
        Intent::Perceptual | Intent::Saturation => &PERCEPTUAL,
    }
}

/// u = ⌊c·65535⌋ after clamping c to [0, 1] (§5.1, §5.2 item 1; §4.4 item 1). NaN is 0.
pub fn unit(c: f32) -> u16 {
    let c = if c.is_nan() { 0.0 } else { c.clamp(0.0, 1.0) };
    (f64::from(c) * 65535.0).floor() as u16
}

/// Path K: u′ → cv (§5.2 items 3–4). Non-decreasing; 0 and 1 → 0, 65535 → 65535.
pub fn path_k(u: u16) -> u16 {
    let frac = (u >> 1) - (u >> 13);
    2 * frac + (frac >> 11)
}

/// The value of an 8-bit plate: cv >> 8 (§5.5).
pub fn eight(cv: u16) -> u8 {
    (cv >> 8) as u8
}

/// The value of an 8-bit buffer of an RGB or gray device (measurement M4) and of the composite
/// CMYK device (the plates keep [`eight`]): the rounding ⌊(cv·65281 + 2²³) / 2²⁴⌋, not `cv >> 8`.
///
pub fn device_eight(cv: u16) -> u8 {
    crate::group::narrow(cv)
}

/// The output of the gray curve v(u) by the nodes of the intent (§4.4 item 2): u = 65535 → y₄₈;
/// otherwise a = 48·u, f = a + ⌊(a + 32767)/65535⌋, i = f >> 16, r = f mod 65536, v = yᵢ + ⌊((yᵢ₊₁
/// − yᵢ)·r + 32768)/65536⌋, the division rounds down.
pub fn gray_v(u: u16, intent: Intent) -> u16 {
    let y = nodes(intent);
    if u == u16::MAX {
        return y[48];
    }
    let a = 48 * i64::from(u);
    let f = a + (a + 32767) / 65535;
    let (i, r) = ((f >> 16) as usize, f & 0xFFFF);
    match (y.get(i), y.get(i + 1)) {
        (Some(&lo), Some(&hi)) => {
            let step = (i64::from(hi) - i64::from(lo)) * r + 32768;
            (i64::from(lo) + step.div_euclid(65536)).clamp(0, 65535) as u16
        }
        _ => y[48],
    }
}

/// The plate K from DeviceGray g: path K from v(u) (§4.4 items 1–3), 16 bits.
pub fn gray_k(g: f32, intent: Intent) -> u16 {
    path_k(gray_v(unit(g), intent))
}

/// A DeviceCMYK component: the link is the identity (§4.1), path K, 16 bits. It does not depend on
/// the intent (§4.4).
pub fn cmyk(c: f32) -> u16 {
    path_k(unit(c))
}

/// The largest frac value is 100 % of the colourant (§0, 'Notation').
pub const FRAC_MAX: u16 = 32760;

/// frac → cv: cv = 2·frac + (frac >> 11) (§5.2 item 4).
pub fn cv(frac: u16) -> u16 {
    let frac = frac.min(FRAC_MAX);
    2 * frac + (frac >> 11)
}

/// The input `w` of the default screen that recovers the frac of a 16-bit value `v`: frac is the
/// largest f ≤ [`FRAC_MAX`] with [`cv`]`(f)` ≤ v, `w` the least value with ⌊w/2⌋ − ⌊w/8192⌋ =
/// frac. On the values of [`cv`] the screen gets the colour's frac exactly; `v` itself misses it
/// on 21 of them.
pub fn screen_w(v: u16) -> u16 {
    let v = u32::from(v);
    let cv32 = |f: u32| 2 * f + (f >> 11);
    let mut frac = (v * 2048 / 4097).min(u32::from(FRAC_MAX));
    while frac < u32::from(FRAC_MAX) && cv32(frac + 1) <= v {
        frac += 1;
    }
    while frac > 0 && cv32(frac) > v {
        frac -= 1;
    }
    let n = |w: u32| w / 2 - w / 8192;
    let mut w = (frac * 8192 / 4095).min(65_535);
    while w < 65_535 && n(w) < frac {
        w += 1;
    }
    while w > 0 && n(w - 1) >= frac {
        w -= 1;
    }
    w as u16
}

/// The frac of path C (§5.3 item 3): ⌊u′·32760/65535 + ½⌋, in integers (65520·u′ + 65535) div
/// 131070.
pub fn frac_c(u: u16) -> u16 {
    ((65520 * u32::from(u) + 65535) / 131_070) as u16
}

/// Path C: u′ → cv (§5.3), the Indexed base and the alternate space. Non-decreasing; 65535 → 65535.
pub fn path_c(u: u16) -> u16 {
    cv(frac_c(u))
}

/// The frac of path T (§5.4 item 2): t ≤ 0 (and −0, and NaN) → 0, t ≥ 1 → 32760, otherwise
/// ⌊t·32760 + ½⌋ exactly. The f32 product by 32760 and the addition of ½ in f64 are exact for all
/// t from (0, 1) (a test checks it against the exact fraction).
pub fn frac_t(t: f32) -> u16 {
    if t.is_nan() || t <= 0.0 {
        return 0;
    }
    if t >= 1.0 {
        return FRAC_MAX;
    }
    (f64::from(t) * 32760.0 + 0.5).floor() as u16
}

/// Path T: the colourant tone directly → cv (§5.4), Separation and DeviceN directly, `All`.
pub fn path_t(t: f32) -> u16 {
    cv(frac_t(t))
}

/// The plate K from gray g by path C (§4.4 item 3): Indexed with a DeviceGray base and the
/// DeviceGray alternate; the nodes are by intent, 16 bits.
pub fn gray_c(g: f32, intent: Intent) -> u16 {
    path_c(gray_v(unit(g), intent))
}

#[cfg(test)]
mod tests;
