//! The tiling pattern lattice on the device.
//!
//!
//!
//!
//! The file numbers and the elements of the pattern matrix on the device — in `f32`, the point
//! conversion — in `f64`; 'half up' rounding. Along an axis: s = f32(step·xx), b = f32(|xx|·the
//! width of `BBox`), lo — the smallest edge of `BBox` on the device.
//!
//! - **Constant spacing mode** (TT 1/3; |b − |s|| < 0.5 on both axes): the period p = max(1,
//!   round(b)), the content — with the scale σ = (p − 1/256)/|s|; the raster origin G = round(lo)
//!   (for a negative axis also + round(|s|) − p), the cell origin t₀ = G + σ·(X(0) − lo) to 1/256
//!   px; the tile k — the shift k·p, the clip [G, G + p).
//! - **Otherwise** (TT 2; TT 1/3 outside the mode): no scale; G = round(lo), t₀ = G + X(0) − lo to
//!   1/256 px; the tile k — the shift ⌊f32(k·s)⌋. The clip: TT 2 — [G, ⌈G + b⌉), for a cell with
//!   transparency at b ≤ |s| — also up to the start of the neighbouring tile; TT 1/3 — [G, G +
//!   max(1, round(b))). The engine by the standard keeps for TT 1/3 the constant step p = max(1,
//!   round(|s|)) (Table 75; the record `tiling_tt1_spacing`), the origin and clip — the same.

/// Beyond this many columns (or rows) of the lattice per region — the tile limit without
/// enumeration: every non-empty column has at least one tile, and 2²⁶ > 2²⁴ (the default
/// `Limits::tiles`).
pub(crate) const MAX_LINES: i64 = 1 << 26;

/// Beyond 2³¹ px from the device origin (the `BBox` edge, the cell width, the step) the numbers and
/// origins of tiles in `i64` cannot be computed without overflow — a limit without enumeration (a
/// `/Matrix` translation of 9.3·10¹⁸ — a hang).
pub(crate) const FAR: f64 = 2_147_483_648.0;

/// 'Half up' rounding: ⌊v + 0.5⌋.
fn round_up(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}

/// To 1/256 px: ⌊256·v + 0.5⌋/256 (`ifpdf_raster::to_fixed`).
fn to_256(v: f64) -> f64 {
    (v * 256.0 + 0.5).floor() / 256.0
}

fn f32_of(v: f64) -> f64 {
    f64::from(v as f32)
}

/// The tile step along an axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    /// The constant period, px.
    Period(i64),
    /// The tile k — the shift ⌊f32(k·s)⌋ px.
    Floor(f64),
}

/// A lattice axis on the device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Axis {
    /// The raster origin of tile 0, px.
    pub(crate) start: i64,
    /// The cell origin (pattern point 0) in the tile frame: t₀ − start, a multiple of 1/256 px.
    pub(crate) origin: f64,
    /// The cell matrix element in the tile frame: σ·xx (outside the mode — xx).
    pub(crate) scale: f64,
    pub(crate) step: Step,
    /// The length of the tile clip from its origin, px.
    pub(crate) clip: i64,
    /// Clipping by the lattice cell: up to the start of the tile neighbouring along the axis.
    pub(crate) cell: bool,
    /// The constant spacing mode (shared by the axes).
    pub(crate) constant: bool,
    /// The step on the device s is not whole: gs ⌊k·s⌋ and the constant step diverge.
    pub(crate) fractional: bool,
    /// The width of `BBox` b and the length of the step |s| on the device, before any rounding.
    pub(crate) width: f64,
    pub(crate) pitch: f64,
}

/// The axis input: the elements of the pattern matrix on the device, the step and the `BBox` edges
/// in pattern space.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AxisIn {
    pub(crate) xx: f32,
    pub(crate) tx: f32,
    pub(crate) step: f64,
    pub(crate) b0: f64,
    pub(crate) b1: f64,
}

impl AxisIn {
    /// s and b of the axis (`f32`).
    fn s_b(&self) -> (f64, f64) {
        let xx = f64::from(self.xx);
        (
            f32_of(self.step * xx),
            f32_of(xx.abs() * (self.b1 - self.b0).abs()),
        )
    }
}

/// How the lattice is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mode {
    /// `/TilingType`.
    pub(crate) tiling_type: u8,
    /// The pattern resources contain transparency (class B of step 0, item 4).
    pub(crate) transparent: bool,
    /// TT 1/3 outside the constant spacing mode — the constant step by the standard (otherwise
    /// ⌊k·s⌋ of gs).
    pub(crate) by_standard: bool,
    /// A pattern in a pattern cell: the content of the constant spacing mode — without the 1/256 px
    /// compression (the scale p/|s|; measurement A3 `nested`, `tests/tiling.rs`).
    pub(crate) nested: bool,
}

/// The constant spacing mode for TT 1/3: |b − |s|| < 0.5 on both axes (shared by the axes; exactly
/// 0.5 — already not).
pub(crate) fn constant(tiling_type: u8, x: &AxisIn, y: &AxisIn) -> bool {
    let near = |a: &AxisIn| {
        let xx = f64::from(a.xx).abs();
        let b = xx * (a.b1 - a.b0).abs();
        let s = (f64::from(a.xx) * a.step).abs();
        (b - s).abs() < 0.5
    };
    tiling_type != 2 && near(x) && near(y)
}

/// An axis without a lattice — a `BBox` of zero width, a zero or non-numeric step: the cell draws
/// nothing (measurement `bb_zero`, `bb_flat`); for such an axis [`axis`] is `None`.
pub(crate) fn empty(a: &AxisIn) -> bool {
    let (s, b) = a.s_b();
    b == 0.0 || s == 0.0 || !s.is_finite() || !b.is_finite()
}

/// An axis beyond [`FAR`]: the lower edge of `BBox` on the device, its width or the step (for an
/// axis for which [`empty`] is no). Checked before [`axis`]: its integer origins beyond `FAR`
/// overflow `i64`.
pub(crate) fn far(a: &AxisIn) -> bool {
    let xx = f64::from(a.xx);
    let tx = f64::from(a.tx);
    let (s, b) = a.s_b();
    let lo = (a.b0 * xx + tx).min(a.b1 * xx + tx);
    !(lo.abs() <= FAR && s.abs() <= FAR && b <= FAR)
}

/// A lattice axis; `None` — a `BBox` of zero width: the cell draws nothing (measurement `bb_zero`,
/// `bb_flat`).
pub(crate) fn axis(a: &AxisIn, mode: Mode, constant: bool) -> Option<Axis> {
    let xx = f64::from(a.xx);
    let tx = f64::from(a.tx);
    let (s, b) = a.s_b();
    if empty(a) {
        return None;
    }
    let point = |u: f64| u * xx + tx;
    let lo = point(a.b0).min(point(a.b1));
    if mode.tiling_type != 2 && constant {
        let p = round_up(b).max(1);
        let shrink = if mode.nested { 0.0 } else { 1.0 / 256.0 };
        let sigma = (p as f64 - shrink) / s.abs();
        let start = round_up(lo) + if xx < 0.0 { round_up(s.abs()) - p } else { 0 };
        let t0 = to_256(start as f64 + sigma * (point(0.0) - lo));
        return Some(Axis {
            start,
            origin: t0 - start as f64,
            scale: sigma * xx,
            step: Step::Period(p),
            clip: p,
            cell: false,
            constant: true,
            fractional: s.fract() != 0.0,
            width: b,
            pitch: s.abs(),
        });
    }
    let start = round_up(lo);
    let t0 = to_256(start as f64 + (point(0.0) - lo));
    let (step, clip, cell) = if mode.tiling_type == 2 {
        (
            Step::Floor(s),
            b.ceil() as i64,
            mode.transparent && b <= s.abs(),
        )
    } else if mode.by_standard {
        (
            Step::Period(round_up(s.abs()).max(1)),
            round_up(b).max(1),
            false,
        )
    } else {
        (Step::Floor(s), round_up(b).max(1), false)
    };
    Some(Axis {
        start,
        origin: t0 - start as f64,
        scale: xx,
        step,
        clip,
        cell,
        constant: false,
        fractional: s.fract() != 0.0,
        width: b,
        pitch: s.abs(),
    })
}

impl Axis {
    /// The shift of tile k from tile 0, px.
    pub(crate) fn offset(&self, k: i64) -> i64 {
        match self.step {
            Step::Period(p) => k.saturating_mul(p),
            Step::Floor(s) => f32_of(k as f64 * s).floor() as i64,
        }
    }

    /// The pixels of tile k along the axis: [start, end) of the clip.
    pub(crate) fn span(&self, k: i64) -> (i64, i64) {
        let from = self.start.saturating_add(self.offset(k));
        let mut to = from.saturating_add(self.clip);
        if self.cell {
            let sign = match self.step {
                Step::Floor(s) if s < 0.0 => -1,
                _ => 1,
            };
            to = to.min(self.start.saturating_add(self.offset(k + sign)));
        }
        (from, to)
    }

    /// The first pixel of the tile frame whose centre is past the drawn cell [0, b).
    fn past(&self) -> i64 {
        (self.width - 0.5).ceil() as i64
    }

    /// The pixel that tile k loses because it is drawn at whole pixels (ISO 32000-2, 10.7.4), in
    /// the tile frame, and the true place of its centre in the cell [0, b): the first one past the
    /// drawn cell, if its centre lies in the cell all the same and the next tile starts after it.
    /// At most one, always at the greater coordinate: a tile of [`Step::Floor`] was moved down by
    /// k·s − ⌊k·s⌋, and with [`Step::Period`] the step itself was rounded, so the centre is taken
    /// back by |s|/p. In the constant spacing mode the content is scaled to the period and nothing
    /// is lost.
    pub(crate) fn joint(&self, k: i64) -> Option<(i64, f64)> {
        if self.constant {
            return None;
        }
        let pixel = self.past();
        let centre = pixel as f64 + 0.5;
        let (centre, length) = match self.step {
            Step::Floor(s) => {
                let place = f32_of(k as f64 * s);
                let next = if s < 0.0 { k - 1 } else { k + 1 };
                let length = self.offset(next).saturating_sub(self.offset(k));
                (centre - (place - place.floor()), length)
            }
            Step::Period(p) => (centre * self.pitch / p as f64, p),
        };
        (centre < self.width && pixel < length).then_some((pixel, centre))
    }

    /// The pixel of the tile frame that some tile may lose ([`Self::joint`]).
    pub(crate) fn may_lose(&self) -> Option<i64> {
        match self.step {
            Step::Floor(_) if self.constant || !self.fractional => None,
            Step::Floor(_) => Some(self.past()),
            Step::Period(_) => self.joint(0).map(|(pixel, _)| pixel),
        }
    }

    /// The numbers of tiles whose clip touches the pixels [lo, hi), in increasing shift; empty —
    /// `None`.
    pub(crate) fn tiles(&self, lo: i64, hi: i64) -> Option<(i64, i64)> {
        if hi <= lo {
            return None;
        }
        let per = match self.step {
            Step::Period(p) => p as f64,
            Step::Floor(s) => s,
        };
        // Roughly by the step (in `f64`: without overflow), then one tile wider and an exact
        // selection by the edges; the enumeration is no longer than [`MAX_LINES`] + 3 — that many
        // lines over the frame the caller checks before (otherwise the limit), here — only a guard.
        let a = (lo as f64 - self.start as f64 - self.clip as f64) / per;
        let b = (hi as f64 - self.start as f64) / per;
        let k0 = (a.min(b).floor() as i64).saturating_sub(1);
        let k1 = (a.max(b).ceil() as i64).saturating_add(1);
        if k1.saturating_sub(k0) > MAX_LINES + 3 {
            return None;
        }
        let hit = |k: i64| {
            let (from, to) = self.span(k);
            from < hi && to > lo && from < to
        };
        let first = (k0..=k1).find(|&k| hit(k))?;
        let last = (k0..=k1).rev().find(|&k| hit(k))?;
        Some((first.min(last), first.max(last)))
    }
}

/// The distinct tile origins of an axis in increasing order (acceleration, rule 7): the pixel `at`
/// is taken by the tiles with the origin in (at − clip, at] — the sample offsets at − origin,
/// without repeats, without enumerating tiles per pixel. Built once per fill (phase A), the memory
/// — in the estimate.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Starts(Vec<i64>);

impl Starts {
    /// The tile origins `first..=last` of an axis (the enumeration — `last − first + 1`, charged by
    /// the caller before the build); `None` — the memory was not allocated.
    pub(crate) fn new(axis: &Axis, first: i64, last: i64) -> Option<Starts> {
        let mut starts: Vec<i64> = Vec::new();
        for k in first..=last {
            let from = axis.span(k).0;
            // The origins are monotonic in k (the shift ⌊f32(k·s)⌋ or k·p): a repeat — only
            // consecutive.
            if starts.last() != Some(&from) {
                starts.try_reserve(1).ok()?;
                starts.push(from);
            }
        }
        starts.sort_unstable();
        starts.dedup();
        Some(Starts(starts))
    }

    /// The origins of the tiles touching the pixel `at`, in increasing order.
    pub(crate) fn window(&self, at: i64, clip: i64) -> &[i64] {
        let lo = self.0.partition_point(|&t| t <= at.saturating_sub(clip));
        let hi = self.0.partition_point(|&t| t <= at);
        self.0.get(lo..hi).unwrap_or(&[])
    }

    /// The largest number of origins per pixel (the sample offsets along an axis).
    pub(crate) fn widest(&self, clip: i64) -> u64 {
        let mut j = 0;
        let mut most = 0;
        for (i, &t) in self.0.iter().enumerate() {
            while self.0.get(j).is_some_and(|&u| u < t.saturating_add(clip)) {
                j += 1;
            }
            most = most.max(j - i);
        }
        most as u64
    }

    /// Bytes in memory.
    pub(crate) fn bytes(&self) -> u64 {
        (self.0.len() as u64).saturating_mul(std::mem::size_of::<i64>() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page x axis at `ppi`: xx = f32(ppi/72), without the `/Matrix` shift; the file numbers —
    /// in `f32`, as gs reads them.
    fn x_axis(ppi: f64, step: f32, width: f32) -> AxisIn {
        AxisIn {
            xx: (ppi / 72.0) as f32,
            tx: 0.0,
            step: f64::from(step),
            b0: 0.0,
            b1: f64::from(width),
        }
    }

    fn starts(axis: &Axis, n: i64) -> Vec<i64> {
        (0..n).map(|k| axis.span(k).0).collect()
    }

    const GS: Mode = Mode {
        tiling_type: 1,
        transparent: false,
        by_standard: false,
        nested: false,
    };

    /// The tile origins of gs.
    ///
    #[test]
    fn starts_follow_gs() {
        let a = x_axis(300.0, 10.3, 10.3);
        let tt1 = axis(&a, GS, constant(1, &a, &a)).unwrap();
        assert_eq!(tt1.step, Step::Period(43));
        assert_eq!(starts(&tt1, 3), vec![0, 43, 86]);
        let tt2 = Mode {
            tiling_type: 2,
            ..GS
        };
        let tt2 = axis(&a, tt2, false).unwrap();
        assert_eq!(
            starts(&tt2, 11),
            vec![0, 42, 85, 128, 171, 214, 257, 300, 343, 386, 429]
        );
        let narrow = x_axis(72.0, 10.3, 5.3);
        assert!(!constant(1, &narrow, &narrow));
        let floor = axis(&narrow, GS, false).unwrap();
        assert_eq!(starts(&floor, 8), vec![0, 10, 20, 30, 41, 51, 61, 72]);
        // By the standard (Table 75): the constant step round(|s|) — the record
        // `tiling_tt1_spacing`.
        let standard = Mode {
            by_standard: true,
            ..GS
        };
        let standard = axis(&narrow, standard, false).unwrap();
        assert_eq!(starts(&standard, 8), vec![0, 10, 20, 30, 40, 50, 60, 70]);
    }

    /// The period of the mode — round(b), not round(|s|): 300 ppi, `BBox` 10.2 pt (b = 42.5 px in
    /// `f32` slightly less) — 42, 10.4 pt — 43; 72 ppi, step 10.3, `BBox` 10.5 — 11; `BBox` 10.81
    /// — already not the mode.
    #[test]
    fn period_is_round_of_bbox() {
        for (ppi, width, want) in [
            (300.0, 10.2, Step::Period(42)),
            (300.0, 10.4, Step::Period(43)),
            (72.0, 10.5, Step::Period(11)),
            (72.0, 9.81, Step::Period(10)),
        ] {
            let a = x_axis(ppi, 10.3, width);
            assert!(constant(1, &a, &a), "{ppi} {width}");
            assert_eq!(axis(&a, GS, true).unwrap().step, want, "{ppi} {width}");
        }
        let a = x_axis(72.0, 10.3, 10.81);
        assert!(!constant(1, &a, &a));
    }

    /// The mode is shared by the axes: the y axis outside it takes the x axis out too (§8.1, `BBox`
    /// 5.3 × 10.3).
    #[test]
    fn mode_is_common_to_axes() {
        let x = x_axis(72.0, 10.3, 10.3);
        let y = x_axis(72.0, 10.3, 5.3);
        assert!(!constant(1, &x, &y));
        assert!(constant(1, &x, &x));
        assert!(!constant(2, &x, &x));
    }

    /// The clip: the cell for TT 2 with transparency — up to the start of the neighbouring tile;
    /// overlapping tiles (`BBox` larger than the step) are not clipped by the cell.
    #[test]
    fn cell_clip_only_for_transparent_tt2() {
        let a = x_axis(72.0, 10.3, 10.3);
        let opaque = Mode {
            tiling_type: 2,
            ..GS
        };
        let clear = Mode {
            transparent: true,
            ..opaque
        };
        let o = axis(&a, opaque, false).unwrap();
        let t = axis(&a, clear, false).unwrap();
        for k in 0..8 {
            assert_eq!(t.span(k).1, t.span(k + 1).0, "cell {k}");
            assert_eq!(
                o.span(k).1 - o.span(k).0,
                11,
                "BBox 10.3 px touches 11 pixels"
            );
        }
        let wide = x_axis(72.0, 10.3, 10.5);
        let w = axis(&wide, clear, false).unwrap();
        assert!(w.span(0).1 > w.span(1).0, "b > |s|: overlap");
    }

    /// The numbers of tiles that touch the pixels — those and only those whose clip touches them.
    #[test]
    fn tiles_cover_exactly() {
        for (ppi, step, width, tt) in [
            (72.0, 10.3, 10.3, 2u8),
            (300.0, 10.3, 10.3, 1),
            (72.0, -10.3, 10.3, 2),
            (600.0, 0.01, 0.01, 2),
        ] {
            let a = x_axis(ppi, step, width);
            let mode = Mode {
                tiling_type: tt,
                ..GS
            };
            let axis = axis(&a, mode, constant(tt, &a, &a)).unwrap();
            let (lo, hi) = (-37, 211);
            let (k0, k1) = axis.tiles(lo, hi).unwrap();
            let hit = |k: i64| {
                let (from, to) = axis.span(k);
                from < hi && to > lo && from < to
            };
            assert!((k0..=k1).all(hit), "{ppi} {step}");
            assert!(!hit(k0 - 1) && !hit(k1 + 1), "{ppi} {step}");
        }
    }

    /// The origin window of a pixel = the distinct origins of the tiles whose clip touches it
    /// (enumeration of the tiles `Axis::tiles`); the largest window — the largest of the pixel
    /// windows.
    #[test]
    fn starts_window_is_tiles_of_pixel() {
        for (ppi, step, width, tt) in [
            (72.0, 10.3, 10.3, 2u8),
            (300.0, 10.3, 30.0, 1),
            (72.0, -10.3, 25.0, 2),
            (600.0, 0.01, 0.01, 2),
            (600.0, 0.06, 2.0, 2),
            (600.0, 0.06, 2.0, 1),
        ] {
            let a = x_axis(ppi, step, width);
            let mode = Mode {
                tiling_type: tt,
                by_standard: true,
                ..GS
            };
            let axis = axis(&a, mode, constant(tt, &a, &a)).unwrap();
            let (lo, hi) = (-37, 211);
            let (k0, k1) = axis.tiles(lo, hi).unwrap();
            let starts = Starts::new(&axis, k0, k1).unwrap();
            let mut widest = 0;
            for at in lo..hi {
                let (a0, a1) = axis.tiles(at, at + 1).unwrap();
                let mut own: Vec<i64> = (a0..=a1)
                    .map(|k| axis.span(k))
                    .filter(|&(from, to)| from <= at && at < to)
                    .map(|(from, _)| from)
                    .collect();
                own.sort_unstable();
                own.dedup();
                assert_eq!(starts.window(at, axis.clip), own, "{ppi} {step} {at}");
                widest = widest.max(own.len() as u64);
            }
            assert!(starts.widest(axis.clip) >= widest, "{ppi} {step}");
            assert!(starts.widest(axis.clip) <= axis.clip as u64, "{ppi} {step}");
        }
    }

    #[test]
    fn zero_bbox_draws_nothing() {
        assert_eq!(axis(&x_axis(72.0, 20.0, 0.0), GS, false), None);
    }
}
