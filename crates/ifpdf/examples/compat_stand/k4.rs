//! K4 lines of the stand: the `inkcov`, `ink_cov` numbers of the sides against the `tiff32nc`
//! composite of the same side, and the tolerance of the difference by pair classes. Shared by the
//! example `compat_stand` and the test `compat_stand` (`#[path]`); needs the sibling module
//! `check`.
#![allow(dead_code)]

use gsref::classes::{Thresholds, compare};
use gsref::{Bits, Plane, Rendered, Samples};

/// A page larger than this number of pixels goes without classes.
pub const BIG: u64 = 50_000_000;

/// Plates of the composite in channel order.
pub const PLATES: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// The coverage device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dev {
    /// `inkcov`: the share of pixels with a non-zero channel.
    Share,
    /// `ink_cov`: the mean tone of the channel × 100.
    Tone,
}

impl Dev {
    pub const ALL: [Dev; 2] = [Dev::Share, Dev::Tone];

    pub fn name(self) -> &'static str {
        match self {
            Dev::Share => "inkcov",
            Dev::Tone => "ink_cov",
        }
    }
}

/// The number of non-zero pixels and the sum of 8-bit values per channel C, M, Y, K of the
/// composite (pixels of four bytes).
pub fn stats(cmyk: &[u8]) -> ([u64; 4], [u64; 4]) {
    let (mut nonzero, mut sum) = ([0u64; 4], [0u64; 4]);
    for px in cmyk.as_chunks::<4>().0 {
        for c in 0..4 {
            nonzero[c] += u64::from(px[c] != 0);
            sum[c] += u64::from(px[c]);
        }
    }
    (nonzero, sum)
}

/// `z` per channel: pixels where one side has 0 and the other 1.
pub fn zero_one(a: &[u8], b: &[u8]) -> [u64; 4] {
    let mut z = [0u64; 4];
    for (pa, pb) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        for c in 0..4 {
            z[c] += u64::from(matches!((pa[c], pb[c]), (0, 1) | (1, 0)));
        }
    }
    z
}

/// The device number from the composite in units of 10⁻⁵: the same f64 and the same `{:8.5}` as
/// `coverage` (`src/gs/raster.rs`); `None`: `n` = 0.
pub fn formula(dev: Dev, nonzero: u64, sum: u64, n: u64) -> Option<i64> {
    if n == 0 {
        return None;
    }
    let n = n as f64;
    let v = match dev {
        Dev::Share => nonzero as f64 / n,
        Dev::Tone => sum as f64 * 100.0 / (n * 255.0),
    };
    crate::check::fixed5(format!("{v:8.5}").trim())
}

/// K4 tolerance in integers: `delta` is ours minus gs in 10⁻⁵, `shift` (k) and `z` are per
/// channel, `n` = W × H. `slack`: with the `z` term for `inkcov` and 1/255 for `ink_cov`.
/// `inkcov`: |Δ| ≤ (shift + z) / N + 10⁻⁵ ⇔ |Δ| · N ≤ (shift + z) · 10⁵ + N. `ink_cov`: |Δ| ≤ 100
/// · (shift / N + 1/255) + 10⁻⁵ ⇔
///
/// |Δ| · 255 · N ≤ 255 · 10⁷ · shift + 10⁷ · N + 255 · N.
pub fn bound(dev: Dev, delta: i64, shift: u64, z: u64, n: u64, slack: bool) -> bool {
    let d = u128::from(delta.unsigned_abs());
    let (n, shift, z) = (u128::from(n), u128::from(shift), u128::from(z));
    let on = u128::from(slack);
    match dev {
        Dev::Share => d * n <= (shift + on * z) * 100_000 + n,
        Dev::Tone => d * 255 * n <= 255 * 10_000_000 * shift + on * 10_000_000 * n + 255 * n,
    }
}

/// The page side in the pair record: W × H and, if the page was read and is not large, the number
/// of non-zero pixels and the sum per channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Side {
    pub w: u32,
    pub h: u32,
    pub stats: Option<([u64; 4], [u64; 4])>,
}

/// Classes of the pair per channel: `rounding`, `shift`, `real`.
pub type Classes = [[u64; 3]; 4];

/// Verdict of a K4 page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Page {
    /// Within tolerance; `slack` only thanks to `z` (`inkcov`) or 1/255 (`ink_cov`).
    Within { slack: bool },
    /// Outside tolerance.
    Outside,
    /// W × H differs.
    Size,
    /// More than [`BIG`] pixels.
    Big,
    /// The gs number ≠ the formula on its composite.
    GsFormula,
    /// Our number ≠ the formula on our composite (gate 1 P3).
    OurFormula,
    /// The page side was not read.
    NoPair,
}

impl Page {
    pub fn label(self) -> &'static str {
        match self {
            Page::Within { .. } => "в допуске",
            Page::Outside => "вне допуска",
            Page::Size => "размер",
            Page::Big => "велика",
            Page::GsFormula => "gs ≠ композит",
            Page::OurFormula => "наше ≠ композит",
            Page::NoPair => "нет пары",
        }
    }
}

/// Verdict of the page per channel: `gs_cov`, `our_cov` are the device numbers of the sides (10⁻⁵).
/// Order: size, large, not read, our check, gs check, tolerance.
pub fn page(
    dev: Dev,
    gs: &Side,
    ours: &Side,
    gs_cov: [i64; 4],
    our_cov: [i64; 4],
    cls: Option<&Classes>,
    z: Option<&[u64; 4]>,
) -> Page {
    if (gs.w, gs.h) != (ours.w, ours.h) {
        return Page::Size;
    }
    let n = u64::from(gs.w) * u64::from(gs.h);
    if n > BIG {
        return Page::Big;
    }
    let (Some(gst), Some(ost), Some(cls), Some(z)) = (&gs.stats, &ours.stats, cls, z) else {
        return Page::NoPair;
    };
    let off = |st: &([u64; 4], [u64; 4]), cov: [i64; 4]| {
        (0..4).any(|c| formula(dev, st.0[c], st.1[c], n).is_none_or(|f| (cov[c] - f).abs() > 1))
    };
    if off(ost, our_cov) {
        return Page::OurFormula;
    }
    if off(gst, gs_cov) {
        return Page::GsFormula;
    }
    let mut slack = false;
    for c in 0..4 {
        let delta = our_cov[c] - gs_cov[c];
        if !bound(dev, delta, cls[c][1], z[c], n, true) {
            return Page::Outside;
        }
        slack |= !bound(dev, delta, cls[c][1], z[c], n, false);
    }
    Page::Within { slack }
}

/// The 'pages' file: a side has not as many device lines as frames of the composite, or the
/// sides have a different number of pages.
pub fn pages_differ(
    gs_frames: usize,
    our_frames: usize,
    gs_lines: usize,
    our_lines: usize,
) -> bool {
    gs_frames != gs_lines || our_frames != our_lines || gs_frames != our_frames
}

/// Composite raster for `gsref::classes::compare`: plates [`PLATES`], 8 bit.
fn rendered(w: u32, h: u32, cmyk: &[u8]) -> Rendered {
    let plates = PLATES
        .iter()
        .enumerate()
        .map(|(c, name)| Plane {
            name: name.as_bytes().to_vec(),
            ink: Samples::U8(cmyk.iter().skip(c).step_by(4).copied().collect()),
        })
        .collect();
    Rendered {
        width: w,
        height: h,
        bits: Bits::Eight,
        plates,
        rgb: None,
        composite: None,
    }
}

/// Classes of the pair (our side against gs) with `Thresholds::default()` per plates [`PLATES`].
pub fn classes(w: u32, h: u32, ours: &[u8], gs: &[u8]) -> Classes {
    let r = compare(
        &rendered(w, h, ours),
        &rendered(w, h, gs),
        &Thresholds::default(),
    );
    let mut out = [[0u64; 3]; 4];
    for (c, name) in PLATES.iter().enumerate() {
        if let Some(u) = r.units.iter().find(|u| u.name == name.as_bytes()) {
            out[c] = [u.rounding, u.shift, u.real];
        }
    }
    out
}
