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
//!
//! A turned or skewed lattice ([`Slant`]): one raster of the cell with the lowest corner of `BBox`
//! at round(lo), the cell origin in it to 1/256 px, half up. TT 2 — the tile (i, j) shifted by
//! ⌊f32(i·u + j·v)⌋ on each axis, `u` and `v` the steps on the device. TT 1/3 — by the standard
//! (ISO 32000-2, 8.7.3.1, Table 74) whole steps round(u), round(v), which the matrix of the cell
//! follows where that moves nothing in it by more than a pixel; by gs the rule of TT 2 with the
//! cell cut to round(b).
//!

use crate::Error;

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

    /// The origins of the tiles touching the pixels [a, b), in increasing order.
    pub(crate) fn between(&self, a: i64, b: i64, clip: i64) -> &[i64] {
        let lo = self.0.partition_point(|&t| t <= a.saturating_sub(clip));
        let hi = self.0.partition_point(|&t| t < b);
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

/// The numbers along one axis in drawing order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    pub(crate) first: i64,
    pub(crate) last: i64,
    pub(crate) ascending: bool,
}

impl Line {
    pub(crate) fn len(&self) -> i64 {
        self.last - self.first + 1
    }

    pub(crate) fn at(&self, n: i64) -> i64 {
        if self.ascending {
            self.first + n
        } else {
            self.last - n
        }
    }
}

/// How the tiles of a turned or skewed lattice are laid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lay {
    /// TT 2: the steps of gs, the raster holds every pixel the cell touches.
    Floor,
    /// TT 1 and 3 by the standard: whole steps.
    Whole,
    /// TT 1 and 3 of gs: its steps, the raster cut to round(b).
    Cut,
}

/// The steps between the tiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Steps {
    /// The tile (i, j): the shift ⌊f32(i·u + j·v)⌋ px per axis.
    Floor,
    /// Whole vectors, px.
    Whole { u: (i64, i64), v: (i64, i64) },
}

/// A lattice not parallel to the device axes: one raster of the cell, laid down at whole pixels.
/// Everything is in the frame the pattern is drawn in, y down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Slant {
    /// The place of the raster of tile (0, 0): the lowest corner of `BBox`, rounded half up.
    pub(crate) start: (i64, i64),
    /// The matrix of the cell in its raster; its origin is a multiple of 1/256 px.
    pub(crate) matrix: [f64; 6],
    /// The sides of the raster, px.
    pub(crate) clip: (i64, i64),
    /// The images of `XStep` and `YStep`, each component in `f32`.
    pub(crate) u: (f64, f64),
    pub(crate) v: (f64, f64),
    pub(crate) steps: Steps,
    /// The cut of gs for TT 1 and 3 would lose pixels that the cell touches.
    cut: bool,
    /// The outer loop of the drawing order is over i (`XStep`), otherwise over j.
    pub(crate) by_i: bool,
}

/// A lattice past [`FAR`] or [`MAX_LINES`]: a limit without enumeration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Over;

/// The least and the largest of the four corners of a box under the linear part [a b c d].
fn corners([a, b, c, d]: [f64; 4], [x0, y0, x1, y1]: [f64; 4]) -> [(f64, f64); 2] {
    let of = |p: f64, q: f64| {
        let at = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| p * x + q * y);
        (
            at.iter().copied().fold(f64::MAX, f64::min),
            at.iter().copied().fold(f64::MIN, f64::max),
        )
    };
    [of(a, c), of(b, d)]
}

impl Slant {
    /// The lattice of the pattern matrix on the device `matrix`, of `BBox` [x0 y0 x1 y1] and of the
    /// steps; `None`: the cell draws nothing.
    pub(crate) fn new(
        matrix: [f32; 6],
        bbox: [f64; 4],
        (xstep, ystep): (f64, f64),
        lay: Lay,
    ) -> Option<Result<Slant, Over>> {
        let [a, b, c, d, e, f] = matrix.map(f64::from);
        let [x, y] = corners([a, b, c, d], bbox);
        let lo = (x.0 + e, y.0 + f);
        if !(x.1 > x.0 && y.1 > y.0) || !(lo.0.is_finite() && lo.1.is_finite()) {
            return None;
        }
        let u = (f32_of(a * xstep), f32_of(b * xstep));
        let v = (f32_of(c * ystep), f32_of(d * ystep));
        let det = u.0 * v.1 - u.1 * v.0;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let extent = |(from, to): (f64, f64)| f32_of(to - from);
        let mut size = (extent(x), extent(y));
        let near = |v: f64| v.abs() <= FAR;
        if ![lo.0, lo.1, u.0, u.1, v.0, v.1, size.0, size.1]
            .into_iter()
            .all(near)
        {
            return Some(Err(Over));
        }
        let start = (round_up(lo.0), round_up(lo.1));
        let mut inner = [a, b, c, d, to_256(e - lo.0), to_256(f - lo.1)];
        let mut steps = Steps::Floor;
        let cut = [size.0, size.1].map(|b| (round_up(b) as f64) < b.ceil());
        if lay == Lay::Whole {
            let whole = |v: f64| round_up(v.abs()) * if v < 0.0 { -1 } else { 1 };
            let (wu, wv) = ((whole(u.0), whole(u.1)), (whole(v.0), whole(v.1)));
            let area = i128::from(wu.0) * i128::from(wv.1) - i128::from(wu.1) * i128::from(wv.0);
            // Vectors that span nothing or turn over: the tiles are laid as those of TT 2.
            if area != 0 && (area > 0) == (det > 0.0) {
                steps = Steps::Whole { u: wu, v: wv };
                let sides = ((bbox[2] - bbox[0]).abs(), (bbox[3] - bbox[1]).abs());
                let (nu, nv) = ((wu.0 as f64, wu.1 as f64), (wv.0 as f64, wv.1 as f64));
                let moved = |nu: f64, u: f64, nv: f64, v: f64| {
                    (nu - u).abs() * sides.0 / xstep.abs() + (nv - v).abs() * sides.1 / ystep.abs()
                };
                // The cell follows its steps where that moves nothing inside it by over a pixel.
                if moved(nu.0, u.0, nv.0, v.0) <= 1.0 && moved(nu.1, u.1, nv.1, v.1) <= 1.0 {
                    let linear = [nu.0 / xstep, nu.1 / xstep, nv.0 / ystep, nv.1 / ystep];
                    let [x, y] = corners(linear, bbox);
                    size = (extent(x), extent(y));
                    let [a, b, c, d] = linear;
                    inner = [a, b, c, d, to_256(-x.0), to_256(-y.0)];
                }
            }
        }
        let side = |b: f64| match lay {
            Lay::Cut => round_up(b).max(1),
            Lay::Floor | Lay::Whole => (b.ceil() as i64).max(1),
        };
        Some(Ok(Slant {
            start,
            matrix: inner,
            clip: (side(size.0), side(size.1)),
            u,
            v,
            steps,
            cut: cut.contains(&true),
            by_i: a != 0.0 && d != 0.0,
        }))
    }

    /// The shift of the tile (i, j) from the tile (0, 0), px.
    pub(crate) fn offset(&self, i: i64, j: i64) -> (i64, i64) {
        match self.steps {
            Steps::Floor => {
                let at = |u: f64, v: f64| f32_of(i as f64 * u + j as f64 * v).floor() as i64;
                (at(self.u.0, self.v.0), at(self.u.1, self.v.1))
            }
            Steps::Whole { u, v } => {
                let at = |u: i64, v: i64| i.saturating_mul(u).saturating_add(j.saturating_mul(v));
                (at(u.0, v.0), at(u.1, v.1))
            }
        }
    }

    /// The place of the raster of the tile of the numbers (outer, inner) of [`Walk`].
    pub(crate) fn place(&self, (outer, inner): (i64, i64)) -> (i64, i64) {
        let (i, j) = match self.by_i {
            true => (outer, inner),
            false => (inner, outer),
        };
        let (x, y) = self.offset(i, j);
        (
            self.start.0.saturating_add(x),
            self.start.1.saturating_add(y),
        )
    }

    /// The steps are whole, and gs would lay the tiles or cut them otherwise (the record
    /// `tiling_tt1_spacing`).
    pub(crate) fn adjusted(&self) -> bool {
        matches!(self.steps, Steps::Whole { .. })
            && (self.cut
                || [self.u.0, self.u.1, self.v.0, self.v.1]
                    .into_iter()
                    .any(|v| v.fract() != 0.0))
    }

    /// The pixels of the raster.
    pub(crate) fn pixels(&self) -> u64 {
        let side = |v: i64| u64::try_from(v).unwrap_or(0);
        side(self.clip.0).saturating_mul(side(self.clip.1))
    }
}

/// A column of a turned lattice: the outer number and the inner ones in drawing order.
#[derive(Clone, Copy, Debug)]
struct Column {
    outer: i64,
    inner: Line,
    /// The number of the first tile of the column.
    start: usize,
}

/// The columns of a turned lattice, one at a time, without storing (the column list grew to 2²⁶ ×
/// 40 bytes outside `Limits::memory`): a tile by number — by a cursor from the current column
/// forward (tiles are executed in order), a number below the start of the column — from the first
/// column.
///
/// The outer loop is over i, if xx ≠ 0 and yy ≠ 0 in the matrix, otherwise over j; the outer one —
/// in the direction of growth of the x of the tile on the device, the inner one — of the growth of
/// y, both by the exact vectors: a component that rounds to 0 would turn the order over.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Walk {
    /// The outer numbers [lo, hi]; the column n is lo + n or hi − n (`outer_rising`).
    lo: i64,
    hi: i64,
    outer_rising: bool,
    inner_rising: bool,
    /// The step of the outer and inner number on the device, the open rectangle of the shifts.
    o: (f64, f64),
    w: (f64, f64),
    q: (f64, f64, f64, f64),
    /// The current column and the number n of the next after it.
    current: Option<Column>,
    next: i64,
}

impl Walk {
    /// The tiles whose raster meets the pixels [x0, x1) × [y0, y1), with a pixel to spare on each
    /// side for the last bit of `f32`; `None`: the vectors span nothing.
    pub(crate) fn new(slant: &Slant, [x0, y0, x1, y1]: [i64; 4]) -> Option<Result<Walk, Over>> {
        let far = |v: i64, start: i64| v as f64 - start as f64;
        let q = (
            far(x0, slant.start.0) - slant.clip.0 as f64 - 1.0,
            far(x1, slant.start.0) + 1.0,
            far(y0, slant.start.1) - slant.clip.1 as f64 - 1.0,
            far(y1, slant.start.1) + 1.0,
        );
        let turn = |u, v| if slant.by_i { (u, v) } else { (v, u) };
        let (eo, ew) = turn(slant.u, slant.v);
        let (o, w) = match slant.steps {
            Steps::Floor => (eo, ew),
            Steps::Whole { u, v } => turn((u.0 as f64, u.1 as f64), (v.0 as f64, v.1 as f64)),
        };
        let det = o.0 * w.1 - o.1 * w.0;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let outs = [(q.0, q.2), (q.1, q.2), (q.1, q.3), (q.0, q.3)]
            .map(|(x, y)| (w.1 * x - w.0 * y) / det);
        let lo = outs.iter().copied().fold(f64::MAX, f64::min).floor();
        let hi = outs.iter().copied().fold(f64::MIN, f64::max).ceil();
        if !below(hi - lo, MAX_LINES as f64) {
            return Some(Err(Over));
        }
        Some(Ok(Walk {
            lo: lo as i64,
            hi: hi as i64,
            outer_rising: eo.0 > 0.0 || (eo.0 == 0.0 && eo.1 >= 0.0),
            inner_rising: ew.1 > 0.0 || (ew.1 == 0.0 && ew.0 >= 0.0),
            o,
            w,
            q,
            current: None,
            next: 0,
        }))
    }

    /// How many columns there are, those without a tile too.
    pub(crate) fn columns(&self) -> i64 {
        self.hi.saturating_sub(self.lo).saturating_add(1)
    }

    /// The column n: the outer number and the inner ones; empty — `Ok(None)`.
    pub(crate) fn column(&self, n: i64) -> Result<Option<(i64, Line)>, Over> {
        let outer = if self.outer_rising {
            self.lo + n
        } else {
            self.hi - n
        };
        Ok(
            inner_range(outer as f64, self.o, self.w, self.q)?.map(|(first, last)| {
                (
                    outer,
                    Line {
                        first,
                        last,
                        ascending: self.inner_rising,
                    },
                )
            }),
        )
    }

    /// The tile `index`: the numbers (outer, inner).
    pub(crate) fn at(&mut self, index: usize) -> Option<(i64, i64)> {
        if self.current.is_some_and(|c| index < c.start) {
            self.current = None;
            self.next = 0;
        }
        loop {
            let start = match self.current {
                Some(c) => {
                    let len = usize::try_from(c.inner.len()).ok()?;
                    if index < c.start.checked_add(len)? {
                        let n = i64::try_from(index - c.start).ok()?;
                        return Some((c.outer, c.inner.at(n)));
                    }
                    c.start.checked_add(len)?
                }
                None => 0,
            };
            let found = loop {
                if self.next > self.hi - self.lo {
                    return None;
                }
                let n = self.next;
                self.next += 1;
                if let Some(found) = self.column(n).ok()? {
                    break found;
                }
            };
            self.current = Some(Column {
                outer: found.0,
                inner: found.1,
                start,
            });
        }
    }
}

/// The lattice of a fill, for a walk over its tiles in drawing order.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Lattice {
    /// Parallel to the device axes: the columns, the tiles in a column.
    Axial {
        x: Axis,
        y: Axis,
        columns: Line,
        rows: Line,
    },
    Slanted(Slant),
}

/// The units of the rows of a cell as running sums: those of the rows [a, b) are the difference of
/// two.
pub(crate) struct RowSums(Vec<u64>);

impl RowSums {
    /// Of `rows` rows, `walk` units each, and the units that `each` tells of the rows it names; a
    /// row outside the raster counts at its nearest edge.
    pub(crate) fn new(
        rows: i64,
        walk: u64,
        each: impl FnOnce(&mut dyn FnMut(i32, u64)),
    ) -> RowSums {
        let rows = usize::try_from(rows).unwrap_or(0);
        let mut sums = vec![walk; rows + 1];
        if let Some(none) = sums.first_mut() {
            *none = 0;
        }
        each(&mut |row, units| {
            let at = usize::try_from(row)
                .unwrap_or(0)
                .saturating_add(1)
                .min(rows);
            if let Some(sum) = sums.get_mut(at) {
                *sum = sum.saturating_add(units);
            }
        });
        let mut all = 0u64;
        for sum in &mut sums {
            all = all.saturating_add(*sum);
            *sum = all;
        }
        RowSums(sums)
    }

    /// The bytes of the sums of `rows` rows.
    pub(crate) fn bytes(rows: i64) -> u64 {
        (u64::try_from(rows).unwrap_or(0).saturating_add(1)).saturating_mul(size_of::<u64>() as u64)
    }

    /// The units of the rows [a, b).
    fn of(&self, a: i64, b: i64) -> u64 {
        let until = |row: i64| {
            let at = usize::try_from(row).unwrap_or(0);
            (self.0.get(at).or(self.0.last()).copied()).unwrap_or(0)
        };
        until(b).saturating_sub(until(a))
    }
}

impl Lattice {
    /// The columns and the lines of an upright lattice, `columns` and `rows` in all, whose tiles
    /// meet the pixels `bounds`.
    fn within(
        (x, columns): (&Axis, &Line),
        (y, rows): (&Axis, &Line),
        [x0, y0, x1, y1]: [i64; 4],
    ) -> Option<(Line, Line)> {
        let within = |axis: &Axis, line: &Line, lo: i64, hi: i64| {
            let (first, last) = axis.tiles(lo, hi)?;
            let (first, last) = (first.max(line.first), last.min(line.last));
            (first <= last).then_some(Line {
                first,
                last,
                ascending: line.ascending,
            })
        };
        Some((within(x, columns, x0, x1)?, within(y, rows, y0, y1)?))
    }

    /// How many columns and lines a walk over the pixels `bounds` passes; of a turned lattice the
    /// columns, those without a tile too.
    pub(crate) fn lines(&self, bounds: [i64; 4]) -> u64 {
        let lines = match self {
            Lattice::Slanted(slant) => match Walk::new(slant, bounds) {
                Some(Ok(walk)) => walk.columns(),
                _ => 0,
            },
            Lattice::Axial {
                x,
                y,
                columns,
                rows,
            } => Lattice::within((x, columns), (y, rows), bounds).map_or(0, |(columns, rows)| {
                columns.len().saturating_add(rows.len())
            }),
        };
        u64::try_from(lines).unwrap_or(0)
    }

    /// The units `sums` gives the rows of the tiles that lie in the pixels `bounds`; once they are
    /// past `most`, some number past it. The rows of a tile of an upright lattice do not depend on its
    /// column, so its lines are counted, not its tiles; of a turned one each tile visited is a unit
    /// more. The cancel flag is polled as in [`over`].
    pub(crate) fn units(
        &self,
        bounds: [i64; 4],
        sums: &RowSums,
        most: u64,
        cancel: &ifpdf_host::Cancel,
    ) -> Result<u64, Error> {
        let [x0, y0, x1, y1] = bounds;
        // Of the tile rows [from, to): those in the bounds.
        let rows = |from: i64, to: i64| sums.of(y0.max(from) - from, y1.min(to).max(from) - from);
        let mut units = 0u64;
        match self {
            Lattice::Axial {
                x,
                y,
                columns,
                rows: lines,
            } => {
                let Some((columns, lines)) = Lattice::within((x, columns), (y, lines), bounds)
                else {
                    return Ok(0);
                };
                let columns = u64::try_from(columns.len()).unwrap_or(0);
                for n in 0..lines.len() {
                    if n % 4096 == 0 && cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let (from, to) = y.span(lines.at(n));
                    units = units.saturating_add(rows(from, to).saturating_mul(columns));
                    if units > most {
                        break;
                    }
                }
            }
            Lattice::Slanted(slant) => {
                let (width, height) = slant.clip;
                let walked = over(slant, bounds, cancel, |(x, y)| {
                    units = units.saturating_add(1);
                    // The walk finds tiles a pixel off the bounds too.
                    if x < x1 && x.saturating_add(width) > x0 {
                        units = units.saturating_add(rows(y, y.saturating_add(height)));
                    }
                    // An end of the walk, told from a cancel by the units.
                    match units > most {
                        true => Err(Error::Cancelled),
                        false => Ok(()),
                    }
                });
                if units <= most {
                    walked?;
                }
            }
        }
        Ok(units)
    }

    /// The tiles that meet the pixels `bounds` [x0, y0, x1, y1): the place of the raster of each
    /// and the rectangle that cuts it. The cancel flag is polled as in [`over`].
    pub(crate) fn over(
        &self,
        bounds: [i64; 4],
        cancel: &ifpdf_host::Cancel,
        mut tile: impl FnMut((i64, i64), [i64; 4]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let (x, y, columns, rows) = match self {
            Lattice::Slanted(slant) => {
                return over(slant, bounds, cancel, |(x, y)| {
                    let (w, h) = slant.clip;
                    tile((x, y), [x, y, x.saturating_add(w), y.saturating_add(h)])
                });
            }
            Lattice::Axial {
                x,
                y,
                columns,
                rows,
            } => (x, y, columns, rows),
        };
        let Some((columns, rows)) = Lattice::within((x, columns), (y, rows), bounds) else {
            return Ok(());
        };
        let mut tiles: u64 = 0;
        for n in 0..columns.len() {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let (a, b) = x.span(columns.at(n));
            for m in 0..rows.len() {
                tiles += 1;
                if tiles.is_multiple_of(4096) && cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let (c, d) = y.span(rows.at(m));
                tile((a, c), [a, c, b, d])?;
            }
        }
        Ok(())
    }
}

/// The places of the tiles of a turned lattice that meet the pixels `bounds`, in drawing order. The
/// cancel flag is read once a column and every 4,096 tiles: the fill is one command, which the
/// pipeline's poll between commands does not split.
pub(crate) fn over(
    slant: &Slant,
    bounds: [i64; 4],
    cancel: &ifpdf_host::Cancel,
    mut tile: impl FnMut((i64, i64)) -> Result<(), Error>,
) -> Result<(), Error> {
    // The lattice over the whole region was within the limits, so that over a part of it is.
    let Some(Ok(walk)) = Walk::new(slant, bounds) else {
        return Ok(());
    };
    let mut tiles: u64 = 0;
    for n in 0..walk.columns() {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let Ok(Some((outer, inner))) = walk.column(n) else {
            continue;
        };
        for at in 0..inner.len() {
            tiles += 1;
            if tiles.is_multiple_of(4096) && cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            tile(slant.place((outer, inner.at(at))))?;
        }
    }
    Ok(())
}

/// The inner numbers w of the column `outer`: outer·o + w·w' — in the open rectangle q.
fn inner_range(
    outer: f64,
    o: (f64, f64),
    w: (f64, f64),
    q: (f64, f64, f64, f64),
) -> Result<Option<(i64, i64)>, Over> {
    let mut lo = f64::MIN;
    let mut hi = f64::MAX;
    for (base, step, from, to) in [(outer * o.0, w.0, q.0, q.1), (outer * o.1, w.1, q.2, q.3)] {
        if step == 0.0 {
            if !(base > from && base < to) {
                return Ok(None);
            }
            continue;
        }
        let (p, r) = ((from - base) / step, (to - base) / step);
        lo = lo.max(p.min(r));
        hi = hi.min(p.max(r));
    }
    let first = lo.floor() + 1.0;
    let last = hi.ceil() - 1.0;
    if !matches!(
        first.partial_cmp(&last),
        Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
    ) {
        return Ok(None);
    }
    if !below(last - first, MAX_LINES as f64) {
        return Err(Over);
    }
    Ok(Some((first as i64, last as i64)))
}

/// `value < limit`; `NaN` — no (a lattice without finite numbers — a limit or empty).
pub(crate) fn below(value: f64, limit: f64) -> bool {
    value.partial_cmp(&limit) == Some(std::cmp::Ordering::Less)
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

    const STEP: (f64, f64) = (20.0, 20.0);

    fn slant(matrix: [f32; 6], bbox: [f64; 4], steps: (f64, f64), lay: Lay) -> Slant {
        Slant::new(matrix, bbox, steps, lay).unwrap().unwrap()
    }

    /// The last two: 300 ppi, where the last bit of `f32` decides.
    ///
    ///
    #[test]
    fn turned_tiles_lie_as_in_gs() {
        const EQ: [f64; 4] = [0.0, 0.0, 20.0, 20.0];
        type Places = &'static [((i64, i64), (i64, i64))];
        let scenes: [([f32; 6], [f64; 4], Places); 6] = [
            (
                [0.866025, -0.5, -0.5, -0.866025, 50.37, 96.29],
                EQ,
                &[
                    ((0, 0), (40, 69)),
                    ((1, 0), (57, 59)),
                    ((2, -3), (104, 100)),
                    ((-3, 2), (-32, 64)),
                ],
            ),
            (
                [0.83, -0.21, -0.37, -0.77, 12.61, 91.71],
                [-1.3, -0.7, 16.5, 17.2],
                &[
                    ((0, 0), (5, 75)),
                    ((0, 1), (-3, 59)),
                    ((2, -3), (60, 112)),
                    ((-3, 2), (-60, 56)),
                ],
            ),
            (
                [0.77, 0.45, 0.31, -0.91, 33.83, 47.36],
                EQ,
                &[
                    ((0, 0), (34, 29)),
                    ((0, 1), (40, 10)),
                    ((2, -3), (46, 101)),
                    ((-3, 2), (0, -35)),
                ],
            ),
            (
                [0.0737, -0.0737, -0.0737, -0.0737, 12.61, 91.71],
                EQ,
                &[
                    ((0, 0), (11, 89)),
                    ((1, 0), (12, 87)),
                    ((2, -3), (18, 90)),
                    ((-3, 2), (3, 90)),
                ],
            ),
            (
                [-2.5, -2.1666667, 1.8333334, -2.9583333, 251.125, 368.875],
                EQ,
                &[((-6, -3), (391, 703))],
            ),
            (
                [0.875, -0.6375, -0.6125, -0.85833335, 52.541668, 382.125],
                EQ,
                &[((2, 3), (38, 275))],
            ),
        ];
        for (matrix, bbox, places) in scenes {
            let s = slant(matrix, bbox, STEP, Lay::Floor);
            for &(tile, at) in places {
                assert_eq!(s.place(tile), at, "{matrix:?} {tile:?}");
            }
            assert!(!s.adjusted(), "{matrix:?}");
        }
    }

    /// The matrix of steps `u`, `v` px for a step of 20.
    fn of_steps(u: (f32, f32), v: (f32, f32)) -> [f32; 6] {
        [u.0 / 20.0, u.1 / 20.0, v.0 / 20.0, v.1 / 20.0, 7.3, 3.7]
    }

    /// Whole steps (ISO 32000-2, Table 74): the absolute value half up, so a square lattice stays
    /// square; the cell follows them while that moves nothing inside `BBox` by over a pixel.
    #[test]
    fn whole_steps_by_the_standard() {
        let cell = [0.0, 0.0, 20.0, 20.0];
        let s = slant(of_steps((1.5, -1.5), (1.5, 1.5)), cell, STEP, Lay::Whole);
        assert_eq!(s.offset(1, 0), (2, -2));
        assert_eq!(s.offset(0, 1), (2, 2));
        assert_eq!(s.offset(-3, 5), (4, 16));

        let m = of_steps((34.59, 12.04), (-12.04, 34.59));
        for bbox in [cell, [1000.0, 1000.0, 1020.0, 1020.0]] {
            let s = slant(m, bbox, STEP, Lay::Whole);
            let [a, b, c, d, e, f] = s.matrix;
            assert!(s.adjusted());
            for (v, want) in [a, b, c, d].into_iter().zip([35.0, 12.0, -12.0, 35.0]) {
                assert!((v * 20.0 - want).abs() < 1e-9, "{bbox:?} {v}");
            }
            // The lowest corner of the tile (0, 0): that of the exact matrix, on a whole pixel.
            let [a, b, c, d, ..] = m.map(f64::from);
            let [x, y] = corners([a, b, c, d], bbox);
            assert_eq!(
                s.start,
                (round_up(x.0 + 7.3), round_up(y.0 + 3.7)),
                "{bbox:?}"
            );
            let [x, y] = corners([s.matrix[0], s.matrix[1], s.matrix[2], s.matrix[3]], bbox);
            assert!(
                (x.0 + e).abs() <= 1.0 / 512.0 && (y.0 + f).abs() <= 1.0 / 512.0,
                "{bbox:?}"
            );
            assert_eq!(s.clip, (47, 47), "{bbox:?}");
        }
        // Three times the step: the cell would move by 1.35 px.
        let wide = slant(m, [0.0, 0.0, 60.0, 60.0], STEP, Lay::Whole);
        assert_eq!(wide.offset(1, 1), (23, 47));
        assert_eq!(&wide.matrix[..4], &m.map(f64::from)[..4]);

        // Vectors that span nothing or turn over: the steps of TT 2, the raster not cut.
        for (u, v) in [((0.4, 0.3), (-0.3, 0.4)), ((1.4, 1.6), (1.6, 1.9))] {
            let m = of_steps(u, v);
            let s = slant(m, cell, STEP, Lay::Whole);
            assert_eq!(s, slant(m, cell, STEP, Lay::Floor), "{u:?} {v:?}");
            assert!(!s.adjusted(), "{u:?} {v:?}");
        }
        // gs cuts the raster of TT 1 and 3 to round(b): b = 46.63 and 24.4 px.
        let cut = |m, lay| slant(m, cell, STEP, lay).clip;
        assert_eq!(cut(m, Lay::Cut), (47, 47));
        let m = of_steps((20.3, 4.1), (-4.1, 20.3));
        assert_eq!(cut(m, Lay::Cut), (24, 24));
        assert_eq!(cut(m, Lay::Floor), (25, 25));
    }

    /// The drawing order is that of the exact vectors: a component that rounds to 0 does not turn
    /// it over (a step of 10 px at 88° and 92°).
    #[test]
    fn order_is_of_the_exact_steps() {
        for (deg, outer, inner) in [(88f64, true, true), (92.0, false, false)] {
            let (sin, cos) = deg.to_radians().sin_cos();
            let (sin, cos) = ((10.0 * sin) as f32, (10.0 * cos) as f32);
            let s = slant(
                of_steps((cos, sin), (-sin, cos)),
                [0.0, 0.0, 20.0, 20.0],
                STEP,
                Lay::Whole,
            );
            assert_eq!(s.offset(1, 0), (0, 10));
            let walk = Walk::new(&s, [0, 0, 100, 100]).unwrap().unwrap();
            let columns: Vec<(i64, Line)> = (0..walk.columns())
                .filter_map(|n| walk.column(n).unwrap())
                .collect();
            let (first, line) = columns[0];
            assert_eq!(first < columns[columns.len() - 1].0, outer, "{deg}");
            assert_eq!(line.ascending, inner, "{deg}");
        }
    }
}
