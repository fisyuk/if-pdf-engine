//! Placement of samples on the device (§2.2–2.8, §5.2): the matrix M, `fixed`, the pose, the DDA of
//! the corners, the centre rule per branch, slant parallelograms, corrections for thin images.

use super::interp::Interpolation;
use crate::limits::{Error, check};
use crate::region::PixelRect;

mod met;
pub use met::Met;

/// The gs branch (§2.8) — the boundary rule along the image row: which of two samples takes a pixel
/// whose centre lies on the edge between them, where ISO 32000-2, 10.7.4, is silent. It depends on
/// the image and on the class of the device, and the caller chooses the variant by both:
///
/// | image | plates | composite |
/// |---|---|---|
/// | 1 component up to 8 bits, a mask | `Mono` | `Mono` |
/// | 2 or more components up to 8 bits, not DeviceN | `Color` | `Composite` |
/// | DeviceN of 2 or more inks, 8 bits | `Color` | `Color` |
/// | 16 bits | `Frac` | `Color` |
/// | any of them with a colour key | as above | as on the plates |
///
/// Across the rows it is [a, b) for every variant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Branch {
    /// 1 component up to 8 bits, `ImageMask`, the `/Mask` mask: [a, b).
    Mono,
    /// 2 or more components up to 8 bits: (a, b] in portrait and landscape.
    Color,
    /// 16 bits: (a, b] in portrait, [a, b) in landscape.
    Frac,
    /// 2 or more components up to 8 bits on a composite device: [a, b) in portrait, (a, b] in
    /// landscape; a slanted image tests the point 1/256 of a pixel to the right of each centre.
    Composite,
}

/// The image kind: the image matrix and the §2.7 adjustments.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// An image: ImageMatrix [w 0 0 −h 0 h] (§2.2).
    Image,
    /// An `ImageMask` of type 1: as an image, the grid fit is by [`Context`] (§2.7).
    Stencil,
    /// A `/Mask` stream mask of an image `width` × `height`: ImageMatrix §5.2, the 1-bit branch.
    Mask { width: u32, height: u32 },
}

/// Where the image is drawn: decides the grid fit (§2.7) and the interpolation on reduction. The
/// flags for R8–R10 are checked against gs there.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Context {
    /// A page: the fit only for an `ImageMask` of type 1.
    #[default]
    Page,
    /// A Type 3 glyph: no fit.
    Glyph,
    /// A pattern accumulator: fit of all orthogonal images except masks, on all sides; on
    /// reduction — interpolation (§2.7, 'Where else there is a fit').
    ///
    Pattern,
    /// The fit of gs under a soft mask: an image and a `/Mask` stream — on all sides of an orthogonal
    /// placement, an `ImageMask` — only sides of 1 sample, as on a page. The engine takes it in the
    /// gs mode and to tell where gs paints other pixels; by default it lays images under a mask by
    /// [`Context::Centres`].
    ///
    ///
    ///
    SoftMask,
    /// By the standard (ISO 32000-2, 10.7.4): the pixels whose centres lie in the region,
    /// half-open as for fills, and no others, so a side thinner than a pixel may paint none. No
    /// side is fitted or shifted, a reduction is not averaged by force. Between two samples, where
    /// the standard is silent, a centre on the edge goes to the sample gs gives it.
    Centres,
}

impl Context {
    /// Whether the kind `kind` is fitted to the grid (§2.7). Masks in a pattern — no; in a soft
    /// mask — all (the sides: `Placement::new`); by the centres — none.
    pub fn grid_fit(self, kind: Kind) -> bool {
        match (self, kind) {
            (Context::Page, Kind::Stencil) => true,
            (Context::Page | Context::Glyph | Context::Centres, _) => false,
            (Context::Pattern, Kind::Image) => true,
            (Context::Pattern, _) => false,
            (Context::SoftMask, _) => true,
        }
    }
}

/// The orientation by rounded extents (§2.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Orientation {
    Portrait,
    Landscape,
    Skew,
}

/// The gs rules with a fallback: by default — as gs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rules {
    /// The §2.8 branches; fallback — [a, b) for all.
    pub branches: bool,
    /// The orientation by extents (§2.3); fallback — by the elements of M.
    pub orientation_by_extents: bool,
    /// DDA from the start of each row (§2.4); fallback — common rounding by i and j.
    pub row_dda: bool,
    /// The image shift by 1 sample (§2.7); fallback — none.
    pub shift: bool,
    /// The grid fit (§2.7); fallback — none.
    pub grid_fit: bool,
    /// The `/Mask` mask without a fit (§5.2); fallback — with a fit, as `ImageMask`.
    pub mask_unfitted: bool,
    /// The `/Mask` ImageMatrix by the float32 chain (§5.2); fallback — the exact [wm 0 0 −hm 0 hm].
    pub mask_f32: bool,
    /// The width of the interpolation rectangle from the extent (§4.2); fallback — from the edges.
    pub interp_by_extent: bool,
    /// A zero output on an axis (Wout = 0 or Hout = 0, an extent of no more than ½ pixel) — a
    /// drawing without interpolation, by §2 ([measurement] M11: 3 cases of 180 and the family of
    /// 'thin' ones; not described in §4.1); fallback — by the letter of §4.2: an empty rectangle.
    pub interp_zero_samples: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            branches: true,
            orientation_by_extents: true,
            row_dda: true,
            shift: true,
            grid_fit: true,
            mask_unfitted: true,
            mask_f32: true,
            interp_by_extent: true,
            interp_zero_samples: true,
        }
    }
}

/// The boundary rule: [a, b) or (a, b].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Edge {
    /// [a, b): a centre at a belongs to the sample.
    Low,
    /// (a, b]: a centre at b belongs to the sample.
    High,
}

pub(crate) fn floor_div(a: i128, b: i128) -> i128 {
    // Operands within `i64` take the 64-bit division (the 128-bit one is a library call); the pair
    // (`i64::MIN`, −1) overflows it and stays on the 128-bit path. Same quotient for every input.
    if let (Ok(x), Ok(y)) = (i64::try_from(a), i64::try_from(b))
        && !(x == i64::MIN && y == -1)
    {
        let q = x / y;
        return i128::from(if (x % y != 0) && ((x < 0) != (y < 0)) {
            q - 1
        } else {
            q
        });
    }
    let q = a / b;
    if (a % b != 0) && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

pub(crate) fn ceil_div(a: i128, b: i128) -> i128 {
    -floor_div(-a, b)
}

fn clamp64(v: i128) -> i64 {
    v.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

/// ⌊n / den⌋ at n = `num` + k·`step`, k = 0, 1, …, and den > 0: the quotient and the remainder
/// advance by increments, the division happens only at creation. The remainder is always in [0,
/// den), so the carry per step is at most one, and the quotient is the same as [`floor_div`].
///
#[derive(Clone, Copy, Debug)]
pub(crate) struct FloorSteps {
    q: i128,
    r: i128,
    dq: i128,
    dr: i128,
    den: i128,
}

impl FloorSteps {
    pub(crate) fn new(num: i128, step: i128, den: i128) -> Self {
        let q = floor_div(num, den);
        let dq = floor_div(step, den);
        FloorSteps {
            q,
            r: num - q * den,
            dq,
            dr: step - dq * den,
            den,
        }
    }

    pub(crate) fn value(&self) -> i128 {
        self.q
    }

    pub(crate) fn advance(&mut self) {
        self.q += self.dq;
        self.r += self.dr;
        if self.r >= self.den {
            self.r -= self.den;
            self.q += 1;
        }
    }

    /// The quotient `k` steps past the current one, by division: the same as `k` calls of
    /// [`Self::advance`] (the remainder carries ⌊(r + k·dr)/den⌋ times).
    pub(crate) fn at(&self, k: i128) -> i128 {
        self.q + k * self.dq + floor_div(self.r + k * self.dr, self.den)
    }

    /// The steps `k` past the current one as a new start, by division: the same as `k` calls of
    /// [`Self::advance`].
    fn skip(&self, k: u32) -> FloorSteps {
        let k = i128::from(k);
        let num = self.r + k * self.dr;
        let carry = floor_div(num, self.den);
        FloorSteps {
            q: self.q + k * self.dq + carry,
            r: num - carry * self.den,
            ..*self
        }
    }

    /// The same steps from another numerator, by one division.
    fn restart(&self, num: i128) -> FloorSteps {
        let q = floor_div(num, self.den);
        FloorSteps {
            q,
            r: num - q * self.den,
            ..*self
        }
    }

    /// The numerator and the step of the current quotient, ⌊(n + k·step)/den⌋ at k steps on:
    /// `None` past `i128`.
    fn line(&self) -> Option<(i128, i128)> {
        Some((
            self.q.checked_mul(self.den)?.checked_add(self.r)?,
            self.dq.checked_mul(self.den)?.checked_add(self.dr)?,
        ))
    }
}

/// The corners P(0, j), P(1, j), … of one row `j` — the same as [`Placement::corner`], without a
/// division per cell.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RowCorners {
    base: (i128, i128),
    x: FloorSteps,
    y: FloorSteps,
}

impl RowCorners {
    pub(crate) fn corner(&self) -> (i64, i64) {
        (
            clamp64(self.base.0 + self.x.value()),
            clamp64(self.base.1 + self.y.value()),
        )
    }

    /// To the next i.
    pub(crate) fn advance(&mut self) {
        self.x.advance();
        self.y.advance();
    }

    /// The corner `k` steps past the current one, by division: the same as `k` calls of
    /// [`Self::advance`] and [`Self::corner`].
    pub(crate) fn at(&self, k: u32) -> (i64, i64) {
        let k = i128::from(k);
        (
            clamp64(self.base.0 + self.x.at(k)),
            clamp64(self.base.1 + self.y.at(k)),
        )
    }

    /// The corners `k` steps past the current one as a new start, by division: the same as `k`
    /// calls of [`Self::advance`].
    pub(crate) fn skip(&self, k: u32) -> RowCorners {
        RowCorners {
            base: self.base,
            x: self.x.skip(k),
            y: self.y.skip(k),
        }
    }

    /// The y (`y`) or the x of the corner `k` steps on, the other coordinate not computed.
    ///
    fn along_at(&self, k: u32, y: bool) -> i64 {
        let k = i128::from(k);
        if y {
            clamp64(self.base.1 + self.y.at(k))
        } else {
            clamp64(self.base.0 + self.x.at(k))
        }
    }

    /// The x of the corners as a line, as [`Self::y_line`].
    fn x_line(&self) -> Option<FloorLine> {
        let (n, step) = self.x.line()?;
        Some(FloorLine {
            base: self.base.0,
            n,
            step,
            den: self.x.den,
        })
    }

    /// The y of the corners as a line for the inverse ([`first_above`], [`first_at_most`]):
    /// y(k) = base + ⌊(n + k·step)/den⌋; `None` past `i128`.
    fn y_line(&self) -> Option<FloorLine> {
        let (n, step) = self.y.line()?;
        Some(FloorLine {
            base: self.base.1,
            n,
            step,
            den: self.y.den,
        })
    }
}

/// v(k) = base + ⌊(n + k·step)/den⌋, den > 0: the y of a row's corners.
#[derive(Clone, Copy, Debug)]
struct FloorLine {
    base: i128,
    n: i128,
    step: i128,
    den: i128,
}

/// "Never" of [`first_above`] and [`first_at_most`]: past every sample.
const NEVER: i128 = i128::MAX;

/// The least k ≥ 0 with v(k) > t, for a step ≥ 0 (v does not decrease): v(k) > t ⟺
/// n + k·step ≥ (t − base + 1)·den. [`NEVER`] when no k; `None` past `i128`.
fn first_above(v: &FloorLine, t: i128) -> Option<i128> {
    let goal = t
        .checked_sub(v.base)?
        .checked_add(1)?
        .checked_mul(v.den)?
        .checked_sub(v.n)?;
    if v.step == 0 {
        return Some(if goal <= 0 { 0 } else { NEVER });
    }
    Some(ceil_div(goal, v.step).max(0))
}

/// The least k ≥ 0 with v(k) ≤ t, for a step < 0 (v does not increase): v(k) ≤ t ⟺
/// n + k·step < (t − base + 1)·den ⟺ k > (n − (t − base + 1)·den)/(−step). `None` past `i128`.
fn first_at_most(v: &FloorLine, t: i128) -> Option<i128> {
    let over =
        v.n.checked_sub(t.checked_sub(v.base)?.checked_add(1)?.checked_mul(v.den)?)?;
    Some((floor_div(over, v.step.checked_neg()?) + 1).max(0))
}

/// The cells (pixels) with centre 256x + 128 in the interval from `lo` to `hi` (`fixed`) by the
/// rule `edge`: [x0, x1).
pub(crate) fn interval_cells(lo: i64, hi: i64, edge: Edge) -> (i64, i64) {
    let (lo, hi) = (i128::from(lo) - 128, i128::from(hi) - 128);
    match edge {
        Edge::Low => (clamp64(ceil_div(lo, 256)), clamp64(ceil_div(hi, 256))),
        Edge::High => (
            clamp64(floor_div(lo, 256) + 1),
            clamp64(floor_div(hi, 256) + 1),
        ),
    }
}

/// One-dimensional DDA (§2.4): p(k) = base + ⌊k·d/n⌋, k = 0…n. Step k occupies the interval between
/// p(k) and p(k + 1) — in increasing coordinate, for any sign of d.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Dda {
    pub base: i64,
    pub d: i64,
    pub n: i64,
}

impl Dda {
    pub fn at(&self, k: i64) -> i64 {
        clamp64(
            i128::from(self.base)
                + floor_div(i128::from(k) * i128::from(self.d), i128::from(self.n)),
        )
    }

    /// The cells of step k: [x0, x1), empty at x0 ≥ x1.
    pub fn cells(&self, k: i64, edge: Edge) -> (i64, i64) {
        let (a, b) = (self.at(k), self.at(k + 1));
        interval_cells(a.min(b), a.max(b), edge)
    }

    /// The cells of all steps: the intervals of the steps abut each other with no gaps.
    pub fn all(&self, edge: Edge) -> (i64, i64) {
        let (a, b) = (self.at(0), self.at(self.n));
        interval_cells(a.min(b), a.max(b), edge)
    }

    /// The step whose interval by the rule `edge` contains the centre of the cell `x`.
    pub fn step_at(&self, x: i64, edge: Edge) -> Option<i64> {
        let t = 256 * i128::from(x) + 128 - i128::from(self.base);
        let (n, d) = (i128::from(self.n), i128::from(self.d));
        let k = match (d > 0, edge) {
            _ if d == 0 => return None,
            // k is the largest with p(k) ≤ t; 0 ≤ t < d.
            (true, Edge::Low) if (0..d).contains(&t) => floor_div((t + 1) * n - 1, d),
            // k is the largest with p(k) < t; 0 < t ≤ d.
            (true, Edge::High) if t > 0 && t <= d => floor_div(t * n - 1, d),
            // p decreases, u = −t: the largest k with p(k) > t; 0 < u ≤ −d.
            (false, Edge::Low) if -t > 0 && -t <= -d => floor_div((-t - 1) * n, -d),
            // the largest k with p(k) ≥ t; 0 ≤ u < −d.
            (false, Edge::High) if -t >= 0 && -t < -d => floor_div(-t * n, -d),
            _ => return None,
        };
        (0..n).contains(&k).then_some(k as i64)
    }
}

/// One device axis of an upright placement: the samples along it (or the rows across it), the edge
/// rule and the overhang ([`Placement::over`]). Every reader of the painted pixels takes them from
/// here, so none misses the overhang.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Side {
    dda: Dda,
    edge: Edge,
    /// The pixel past the greater end belongs to the end step too.
    over: bool,
}

impl Side {
    /// A tile's lost pixel `joint` is the one at `end`, where the painted pixels end, and the edges
    /// of the side hold its centre at the tile's true place, near ≤ u < far.
    fn holds(&self, end: i64, joint: Option<Joint>) -> bool {
        joint.is_some_and(|joint| {
            let (a, b) = (self.dda.at(0), self.dda.at(self.dda.n));
            let u = joint.centre * 256.0;
            end == joint.pixel && a.min(b) as f64 <= u && u < a.max(b) as f64
        })
    }

    /// The step at the greater device coordinate.
    fn last(&self) -> i64 {
        if self.dda.d < 0 { 0 } else { self.dda.n - 1 }
    }

    /// The cells of step `k`: [x0, x1), empty at x0 ≥ x1.
    fn cells(&self, k: i64) -> (i64, i64) {
        let (a, b) = self.dda.cells(k, self.edge);
        // An end step without a centre of its own is empty at the end of the others.
        (a, b + i64::from(self.over && k == self.last()))
    }

    /// The cells of all steps.
    fn all(&self) -> (i64, i64) {
        let (a, b) = self.dda.all(self.edge);
        (a, b + i64::from(self.over))
    }

    /// The step that paints the cell `x`.
    fn step_at(&self, x: i64) -> Option<i64> {
        if self.over && x == self.dda.all(self.edge).1 {
            return Some(self.last());
        }
        self.dda.step_at(x, self.edge)
    }
}

/// The pixel that a tiling cell loses at its greater end along a device axis, because its tile is
/// drawn at whole pixels: the first whose centre is past the drawn cell, while the centre lies in
/// the cell at the tile's true place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    /// The pixel, in the device coordinates of the placement.
    pub pixel: i64,
    /// The true place of its centre in the cell as it is drawn, in the same coordinates.
    pub centre: f64,
}

/// The placement of one image (or mask) on the device.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    /// M = inv(ImageMatrix) × CTM after the grid fit (§2.2, §2.7), double.
    pub m: [f64; 6],
    /// The origin in `fixed` after the shift by 1 sample (§2.3, §2.7).
    pub origin: (i64, i64),
    /// The extent of row R and of column C (§2.3).
    pub row: (i64, i64),
    pub column: (i64, i64),
    pub orientation: Orientation,
    pub width: u32,
    pub height: u32,
    pub(crate) along: Edge,
    /// The overhang in x and in y ([`Placement::with_joints`]): one pixel more at the greater end,
    /// painted with the end sample.
    pub(crate) over: (bool, bool),
    /// A side or the origin is past `int32` in `fixed`, cut there or not: no size of the filter
    /// ([`Placement::interpolation`]).
    pub(crate) far: bool,
    pub(crate) rules: Rules,
    pub(crate) context: Context,
}

/// The device rows of a `Landscape` placement inside a visible rectangle and the sample each one
/// takes: the same rows and samples as the paints of [`Placement::row_spans`], which depend on y
/// only, so one plan serves every image row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RowPlan {
    /// The first device row.
    pub y0: i32,
    /// The sample of device row `y0 + k`; `None` — the row takes no sample.
    pub samples: Vec<Option<u32>>,
}

/// The plan of a `Portrait` placement inside a visible rectangle: the spans of one device row,
/// which [`Placement::row_spans`] paints in the same order on every device row of an image row
/// ([`Placement::portrait_rows`]), so one plan serves every image row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortraitPlan {
    /// The spans `[x0, x1)` of a device row inside the columns of the visible rectangle with the
    /// sample each takes, in x order.
    pub spans: Vec<(i32, i32, u32)>,
}

impl PortraitPlan {
    /// The work [`Placement::row_spans`] charges for an image row over the device rows `[y0, y1)`:
    /// one per span and device row.
    pub fn work(&self, (y0, y1): (i32, i32)) -> u64 {
        (self.spans.len() as u64).saturating_mul(u64::from(y1.saturating_sub(y0).max(0) as u32))
    }
}

/// The range `(a, b)` cut to `[lo, hi)`.
fn clip_range((a, b): (i64, i64), lo: i32, hi: i32) -> (i64, i64) {
    (a.max(i64::from(lo)), b.min(i64::from(hi)))
}

/// The image's ImageMatrix (a, d, f) = [a 0 0 d 0 f] in float32; for a `/Mask` without the chain
/// (`chain` = false, rollback) — the exact [w 0 0 −h 0 h] by its own size.
fn image_matrix(kind: Kind, w: u32, h: u32, chain: bool) -> (f32, f32, f32) {
    match kind {
        Kind::Image | Kind::Stencil => (w as f32, -(h as f32), h as f32),
        Kind::Mask { .. } if !chain => (w as f32, -(h as f32), h as f32),
        // §5.2: invert the image's ImageMatrix, scale by w/wm and h/hm and invert again, all in
        // float32.
        Kind::Mask { width, height } => {
            let (iw, ih) = (f64::from(width), f64::from(height));
            let inv_w = (1.0 / iw) as f32;
            let scaled_x = (f64::from(inv_w) * (iw / f64::from(w))) as f32;
            let a = (1.0 / f64::from(scaled_x)) as f32;
            let inv_h = (1.0 / -ih) as f32;
            let scaled_y = (f64::from(inv_h) * (ih / f64::from(h))) as f32;
            let d = (1.0 / f64::from(scaled_y)) as f32;
            let ty = (-f64::from(inv_h) * ih) as f32;
            let f = (-f64::from(d) * f64::from(ty)) as f32;
            (a, d, f)
        }
    }
}

/// M = inv(ImageMatrix) × CTM (§2.2).
fn matrix(ctm: &[f32; 6], im: (f32, f32, f32)) -> [f64; 6] {
    let [xx, xy, yx, yy, tx, ty] = *ctm;
    let (a, d, f) = im;
    if a == xx && xy == 0.0 && yx == 0.0 && d == yy {
        return [
            1.0,
            0.0,
            0.0,
            1.0,
            f64::from(tx),
            f64::from(ty) - f64::from(f),
        ];
    }
    let [xx, xy, yx, yy, tx, ty] = ctm.map(f64::from);
    let ixx = 1.0 / f64::from(a);
    let iyy = 1.0 / f64::from(d);
    let itx = -(ixx * 0.0);
    let ity = -(iyy * f64::from(f));
    let mxy = if xy != 0.0 { ixx * xy } else { 0.0 };
    let myx = if yx != 0.0 { iyy * yx } else { 0.0 };
    let mut mtx = itx * xx + tx;
    if yx != 0.0 {
        mtx += ity * yx;
    }
    let mut mty = ity * yy + ty;
    if xy != 0.0 {
        mty += itx * xy;
    }
    [ixx * xx, mxy, myx, iyy * yy, mtx, mty]
}

/// T(v) — v·256 with the fractional part dropped towards zero (§2.7).
fn trunc256(v: f64) -> i128 {
    let t = (v * 256.0).trunc();
    if t.is_nan() {
        0
    } else {
        t.clamp(-1e30, 1e30) as i128
    }
}

/// Fitting one side to 1 sample (§2.7): the start t and the step s (pixels per sample), n — the
/// number of samples along the side.
fn fit_side(t: &mut f64, s: &mut f64, n: u32) {
    let n = f64::from(n);
    let start = trunc256(*t);
    let end = trunc256(*t + *s * n);
    let (left, right) = if *s > 0.0 {
        (floor_div(start, 256), ceil_div(end, 256))
    } else if *s < 0.0 {
        (ceil_div(start, 256), floor_div(end, 256))
    } else {
        return;
    };
    *t = left as f64;
    *s = (right - left) as f64 / n;
}

/// rnd(v) = ⌊v + 0.5⌋ in double, stored to float32, then to an integer with saturation to `int32`
/// (§2.3), but where `far` ([`beyond`]) with none.
fn rnd(v: f64, far: bool) -> i64 {
    let v = (v + 0.5).floor();
    match far && past(v) {
        true => beyond(v),
        false => i64::from((v as f32) as i32),
    }
}

/// Floor of 256·v with saturation to `int32` (§2.3), but where `far` with none.
fn floor_fixed(v: f64, far: bool) -> i64 {
    let v = (v * 256.0).floor();
    match far && past(v) {
        true => beyond(v),
        false => i64::from(v as i32),
    }
}

/// The value in `fixed` does not fit `int32`: 8.4 million px.
fn past(v: f64) -> bool {
    !(-2_147_483_648.0..2_147_483_648.0).contains(&v) && !v.is_nan()
}

/// The value past `int32` of [`Context::Centres`]: ISO 32000-2 has no such bound. It is held at
/// 2⁴⁰, 4.3 · 10⁹ px: the products of three lengths of [`quad_cells`] then keep to 2¹²¹.
///
fn beyond(v: f64) -> i64 {
    const MOST: f64 = (1u64 << 40) as f64;
    v.clamp(-MOST, MOST) as i64
}

/// Shift to 1 sample (§2.7): the middle lies at the centre of the pixel it was in.
fn shift_origin(o: i64, a: i64, b: i64) -> i64 {
    let d = (a + b) >> 1;
    floor_div(i128::from(o + d), 256) as i64 * 256 + 128 - d
}

impl Placement {
    /// The placement of an image `width` × `height` with matrix `ctm`: branch `branch`, kind
    /// `kind`, place `context`. A width or height of 0 gives an empty placement (the caller does
    /// not draw it).
    pub fn new(
        ctm: &[f32; 6],
        width: u32,
        height: u32,
        branch: Branch,
        kind: Kind,
        context: Context,
        rules: &Rules,
    ) -> Placement {
        let (w, h) = (width.max(1), height.max(1));
        let mut m = matrix(ctm, image_matrix(kind, w, h, rules.mask_f32));
        let fit = match kind {
            Kind::Mask { .. } if !rules.mask_unfitted => true,
            _ => context.grid_fit(kind),
        } && rules.grid_fit;
        // In a soft mask the image and `/Mask` are fitted on all sides; in a pattern — the
        // image.
        let all = matches!(
            (context, kind),
            (Context::SoftMask, Kind::Image | Kind::Mask { .. }) | (Context::Pattern, Kind::Image)
        );
        if fit {
            if m[1] == 0.0 && m[2] == 0.0 {
                let [mxx, _, _, myy, mtx, mty] = &mut m;
                if w == 1 || all {
                    fit_side(mtx, mxx, w);
                }
                if h == 1 || all {
                    fit_side(mty, myy, h);
                }
            } else if m[0] == 0.0 && m[3] == 0.0 {
                let [_, mxy, myx, _, mtx, mty] = &mut m;
                if h == 1 || all {
                    fit_side(mtx, myx, h);
                }
                if w == 1 || all {
                    fit_side(mty, mxy, w);
                }
            }
        }
        let (wf, hf) = (f64::from(w), f64::from(h));
        let centres = context == Context::Centres;
        let far = [
            256.0 * wf * m[0],
            256.0 * wf * m[1],
            256.0 * hf * m[2],
            256.0 * hf * m[3],
            256.0 * m[4],
            256.0 * m[5],
        ]
        .into_iter()
        .any(past);
        let row = (
            rnd(256.0 * wf * m[0], centres),
            if m[1] == 0.0 {
                0
            } else {
                rnd(256.0 * wf * m[1], centres)
            },
        );
        let column = (
            if m[2] == 0.0 {
                0
            } else {
                rnd(256.0 * hf * m[2], centres)
            },
            rnd(256.0 * hf * m[3], centres),
        );
        let orientation = if rules.orientation_by_extents {
            if row.1 == 0 && column.0 == 0 {
                Orientation::Portrait
            } else if row.0 == 0 && column.1 == 0 {
                Orientation::Landscape
            } else {
                Orientation::Skew
            }
        } else if m[1] == 0.0 && m[2] == 0.0 {
            Orientation::Portrait
        } else if m[0] == 0.0 && m[3] == 0.0 {
            Orientation::Landscape
        } else {
            Orientation::Skew
        };
        let mut origin = (floor_fixed(m[4], centres), floor_fixed(m[5], centres));
        if rules.shift && !centres && orientation != Orientation::Skew {
            let portrait = orientation == Orientation::Portrait;
            let thin_x = if portrait { w == 1 } else { h == 1 };
            if thin_x && row.0.abs() + column.0.abs() < 256 {
                origin.0 = shift_origin(origin.0, row.0, column.0);
            }
            let thin_y = if portrait { h == 1 } else { w == 1 };
            if thin_y && row.1.abs() + column.1.abs() < 256 {
                origin.1 = shift_origin(origin.1, row.1, column.1);
            }
        }
        let branch = match kind {
            Kind::Mask { .. } => Branch::Mono,
            _ => branch,
        };
        // By the centres the region is [a, b): where an outer edge of the row lies on a pixel
        // centre, the lower one paints it and the upper one does not. Elsewhere both rules paint
        // the same pixels, and the branch says which of two samples takes a centre between them.
        let (from, extent) = match orientation {
            Orientation::Landscape => (origin.1, row.1),
            _ => (origin.0, row.0),
        };
        // A slanted image of the branch tests the point 1/256 to the right of a centre: the image
        // moves the other way. On an exact tie that is the half-open region of 10.7.4.
        if rules.branches && branch == Branch::Composite && orientation == Orientation::Skew {
            origin.0 -= 1;
        }
        let on_centre = |edge: i64| edge.rem_euclid(256) == 128;
        let outer = centres
            && orientation != Orientation::Skew
            && (on_centre(from) || on_centre(from + extent));
        let along = match (rules.branches && !outer, branch, orientation) {
            (false, _, _)
            | (_, Branch::Mono, _)
            | (_, Branch::Frac, Orientation::Landscape)
            | (_, Branch::Composite, Orientation::Portrait) => Edge::Low,
            _ => Edge::High,
        };
        Placement {
            m,
            origin,
            row,
            column,
            orientation,
            width: if width == 0 || height == 0 { 0 } else { w },
            height: if width == 0 || height == 0 { 0 } else { h },
            along,
            over: (false, false),
            far,
            rules: *rules,
            context,
        }
    }

    /// The same placement shifted by a whole number of pixels `(dx, dy)` (pair
    /// [`crate::Path::with_offset`]): the origin in `fixed` by 256·d, the shift of M by d; rows,
    /// columns and samples are the same as without a shift, moved by `(dx, dy)`.
    pub fn with_offset(mut self, dx: i32, dy: i32) -> Placement {
        self.m[4] += f64::from(dx);
        self.m[5] += f64::from(dy);
        self.origin.0 += 256 * i64::from(dx);
        self.origin.1 += 256 * i64::from(dy);
        self
    }

    /// The placement in one tile of a tiling cell whose lost pixels are `x` and `y`: an upright
    /// image by [`Context::Centres`] paints such a pixel with its end sample, if its own edges
    /// hold the centre at the tile's true place, near ≤ u < far, and it does not paint the pixel
    /// already. Any other placement stays as it is.
    pub fn with_joints(mut self, x: Option<Joint>, y: Option<Joint>) -> Placement {
        if self.context != Context::Centres || self.orientation == Orientation::Skew || self.empty()
        {
            return self;
        }
        let [across_x, across_y] = self.device_sides();
        self.over = (
            across_x.holds(across_x.all().1, x),
            across_y.holds(across_y.all().1, y),
        );
        self
    }

    /// Whether the image drawn by the filter `interp` ([`Self::interpolation`]) in one tile of a
    /// tiling cell, whose lost pixels are `x` and `y`, paints such a pixel in x and in y with the last
    /// column or row of the filter, by the device coordinate: the pixel is the one past the greater
    /// end of the filter's rectangle, and the image's own edges hold its centre at the tile's true
    /// place. The same in every [`Context`].
    pub fn filter_joints(
        &self,
        interp: &Interpolation,
        x: Option<Joint>,
        y: Option<Joint>,
    ) -> [bool; 2] {
        if interp.is_empty() || self.empty() {
            return [false; 2];
        }
        let [across_x, across_y] = self.device_sides();
        [
            across_x.holds(i64::from(interp.rect.x1), x),
            across_y.holds(i64::from(interp.rect.y1), y),
        ]
    }

    /// Whether some tile of a cell drawn at whole pixels could give this placement the overhang
    /// ([`Self::with_joints`]; drawn by the filter `interp`, [`Self::filter_joints`]) at the pixels
    /// `x` or `y`, the first ones whose centres are past the drawn cell: the true place of such a
    /// centre is up to a pixel below the drawn one.
    pub fn may_overhang(
        &self,
        interp: Option<&Interpolation>,
        x: Option<i64>,
        y: Option<i64>,
    ) -> bool {
        let none = match interp {
            Some(interp) => interp.is_empty(),
            None => self.context != Context::Centres,
        };
        if none || self.orientation == Orientation::Skew || self.empty() {
            return false;
        }
        let [across_x, across_y] = self.device_sides();
        let [end_x, end_y] = match interp {
            Some(interp) => [interp.rect.x1, interp.rect.y1].map(i64::from),
            None => [across_x.all().1, across_y.all().1],
        };
        let may = |side: &Side, end: i64, pixel: Option<i64>| {
            pixel.is_some_and(|pixel| {
                let (a, b) = (side.dda.at(0), side.dda.at(side.dda.n));
                let centre = i128::from(pixel) * 256 + 128;
                end == pixel
                    && a != b
                    && i128::from(a.min(b)) <= centre
                    && i128::from(a.max(b)) > centre - 256
            })
        };
        may(&across_x, end_x, x) || may(&across_y, end_y, y)
    }

    fn empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The axes ([`Self::axes`]) with their edge rules and the overhang: along the row, across the
    /// rows. The painted pixels of an upright placement come from here only.
    fn sides(&self) -> (Side, Side) {
        let (along, across) = self.axes();
        let (over_along, over_across) = match self.orientation {
            Orientation::Landscape => (self.over.1, self.over.0),
            _ => self.over,
        };
        (
            Side {
                dda: along,
                edge: self.along,
                over: over_along,
            },
            Side {
                dda: across,
                edge: Edge::Low,
                over: over_across,
            },
        )
    }

    /// [`Self::sides`] as the device axes x and y.
    fn device_sides(&self) -> [Side; 2] {
        let (along, across) = self.sides();
        match self.orientation {
            Orientation::Landscape => [across, along],
            _ => [along, across],
        }
    }

    /// The DDA of a row (samples i along the row) and of a column (rows j) is by the device
    /// coordinate that they set: for portrait x and y, for landscape y and x.
    pub(crate) fn axes(&self) -> (Dda, Dda) {
        let (w, h) = (i64::from(self.width), i64::from(self.height));
        match self.orientation {
            Orientation::Landscape => (
                Dda {
                    base: self.origin.1,
                    d: self.row.1,
                    n: w,
                },
                Dda {
                    base: self.origin.0,
                    d: self.column.0,
                    n: h,
                },
            ),
            _ => (
                Dda {
                    base: self.origin.0,
                    d: self.row.0,
                    n: w,
                },
                Dda {
                    base: self.origin.1,
                    d: self.column.1,
                    n: h,
                },
            ),
        }
    }

    /// The corner P(i, j) in `fixed` (§2.4).
    pub fn corner(&self, i: u32, j: u32) -> (i64, i64) {
        let (i, j) = (i128::from(i), i128::from(j));
        let (w, h) = (
            i128::from(self.width.max(1)),
            i128::from(self.height.max(1)),
        );
        let (rx, ry) = (i128::from(self.row.0), i128::from(self.row.1));
        let (cx, cy) = (i128::from(self.column.0), i128::from(self.column.1));
        let (ox, oy) = (i128::from(self.origin.0), i128::from(self.origin.1));
        if self.rules.row_dda {
            (
                clamp64(ox + floor_div(j * cx, h) + floor_div(i * rx, w)),
                clamp64(oy + floor_div(j * cy, h) + floor_div(i * ry, w)),
            )
        } else {
            (
                clamp64(ox + floor_div(j * cx * w + i * rx * h, w * h)),
                clamp64(oy + floor_div(j * cy * w + i * ry * h, w * h)),
            )
        }
    }

    /// The corners of row `j` for i = 0, 1, …: with the row DDA — ⌊j·c/h⌋ once per row and ⌊i·r/w⌋
    /// as an increment, otherwise ⌊(j·c·w + i·r·h)/(w·h)⌋ as an increment (the same as
    /// [`Placement::corner`]).
    pub(crate) fn row_corners(&self, j: u32) -> RowCorners {
        let j = i128::from(j);
        let (w, h) = (
            i128::from(self.width.max(1)),
            i128::from(self.height.max(1)),
        );
        let (rx, ry) = (i128::from(self.row.0), i128::from(self.row.1));
        let (cx, cy) = (i128::from(self.column.0), i128::from(self.column.1));
        let (ox, oy) = (i128::from(self.origin.0), i128::from(self.origin.1));
        if self.rules.row_dda {
            RowCorners {
                base: (ox + floor_div(j * cx, h), oy + floor_div(j * cy, h)),
                x: FloorSteps::new(0, rx, w),
                y: FloorSteps::new(0, ry, w),
            }
        } else {
            RowCorners {
                base: (ox, oy),
                x: FloorSteps::new(j * cx * w, rx * h, w * h),
                y: FloorSteps::new(j * cy * w, ry * h, w * h),
            }
        }
    }

    /// The axes of a `Landscape` placement with something to paint in `visible`: `None` for another
    /// orientation, an empty image or an empty `visible`.
    fn landscape(&self, visible: &PixelRect) -> Option<(Side, Side)> {
        (self.orientation == Orientation::Landscape && !self.empty() && !visible.is_empty())
            .then(|| self.sides())
    }

    /// The device rows of a `Landscape` placement cut to `visible` (`along` from [`Self::sides`]).
    fn landscape_rows(along: &Side, visible: &PixelRect) -> (i64, i64) {
        clip_range(along.all(), visible.y0, visible.y1)
    }

    /// The device columns of image row `j` of a `Landscape` placement cut to `visible` (`across`
    /// from [`Self::sides`]).
    fn landscape_columns(across: &Side, j: u32, visible: &PixelRect) -> (i64, i64) {
        clip_range(across.cells(i64::from(j)), visible.x0, visible.x1)
    }

    /// The spans `[x0, x1)` of one device row of a `Portrait` placement inside the columns of
    /// `visible` with the sample each takes, in x order (`along` from [`Self::sides`]): the spans
    /// [`Self::row_spans`] paints on every device row of an image row. `span` returns whether to go
    /// on.
    fn portrait_spans(
        along: &Side,
        visible: &PixelRect,
        mut span: impl FnMut(i32, i32, u32) -> bool,
    ) {
        let (xa, xb) = clip_range(along.all(), visible.x0, visible.x1);
        let mut x = xa;
        while x < xb {
            let Some(i) = along.step_at(x) else {
                break;
            };
            let end = along.cells(i).1.min(xb);
            if end <= x || !span(x as i32, end as i32, i as u32) {
                break;
            }
            x = end;
        }
    }

    /// The distinct samples that [`Self::row_spans`] paints on every image row that paints in
    /// `visible`, in the order of their first paint: the samples of one device row's spans for a
    /// `Portrait` placement (strictly monotone), the samples of the device rows of `visible` for a
    /// `Landscape` one (monotone in y). Found without walking device pixels. `None` for a `Skew`
    /// placement: its samples follow their parallelograms, row by row.
    pub fn row_samples(&self, visible: &PixelRect) -> Option<Vec<u32>> {
        let mut samples: Vec<u32> = Vec::new();
        if self.empty() || visible.is_empty() {
            return (self.orientation != Orientation::Skew).then_some(samples);
        }
        let (along, _) = self.sides();
        match self.orientation {
            Orientation::Portrait => Self::portrait_spans(&along, visible, |_, _, i| {
                samples.push(i);
                true
            }),
            Orientation::Landscape => {
                let (ya, yb) = Self::landscape_rows(&along, visible);
                for y in ya..yb {
                    if let Some(i) = along.step_at(y).map(|i| i as u32)
                        && samples.last() != Some(&i)
                    {
                        samples.push(i);
                    }
                }
            }
            Orientation::Skew => return None,
        }
        Some(samples)
    }

    /// Whether [`Self::row_spans`] of image row `j` in `visible` calls its `paint` at least
    /// once, without walking device pixels for a `Portrait` or `Landscape` placement.
    ///
    pub fn row_paints(&self, j: u32, visible: &PixelRect) -> bool {
        if self.empty() || j >= self.height || visible.is_empty() {
            return false;
        }
        let (along, across) = self.sides();
        match self.orientation {
            Orientation::Portrait => {
                let (y0, y1) = clip_range(across.cells(i64::from(j)), visible.y0, visible.y1);
                let mut any = false;
                if y0 < y1 {
                    Self::portrait_spans(&along, visible, |_, _, _| {
                        any = true;
                        false
                    });
                }
                any
            }
            Orientation::Landscape => {
                let (x0, x1) = Self::landscape_columns(&across, j, visible);
                let (ya, yb) = Self::landscape_rows(&along, visible);
                x0 < x1 && (ya..yb).any(|y| along.step_at(y).is_some())
            }
            Orientation::Skew => {
                let mut any = false;
                let _ = self.row_spans(j, visible, u64::MAX, |_, _, _, _| any = true);
                any
            }
        }
    }

    /// The image rows `[j0, j1)` outside which [`Self::row_spans`] paints nothing in `visible`: for
    /// a `Portrait` or `Landscape` placement from the first to the last row whose device cells meet
    /// those of `visible`, found by halving, since the rows' cells abut in one direction; for a
    /// `Skew` one the rows whose band box meets `visible`. Empty for an empty `visible`.
    ///
    pub fn rows_meeting(&self, visible: &PixelRect) -> (u32, u32) {
        if self.empty() {
            return (0, 0);
        }
        let (lo, hi) = match self.orientation {
            Orientation::Skew => return self.skew_rows_meeting(visible),
            Orientation::Portrait => (visible.y0, visible.y1),
            Orientation::Landscape => (visible.x0, visible.x1),
        };
        if visible.is_empty() {
            return (0, 0);
        }
        let (_, across) = self.sides();
        let (lo, hi) = (i64::from(lo), i64::from(hi));
        // The number of leading rows for which `holds` does: those before `visible`, then those
        // not past it.
        let leading = |holds: &dyn Fn((i64, i64)) -> bool| {
            let (mut from, mut to) = (0, self.height);
            while from < to {
                let j = from + (to - from) / 2;
                match holds(across.cells(i64::from(j))) {
                    true => from = j + 1,
                    false => to = j,
                }
            }
            from
        };
        let (j0, j1) = if across.dda.d < 0 {
            (leading(&|(a, _)| a >= hi), leading(&|(_, b)| b > lo))
        } else {
            (leading(&|(_, b)| b <= lo), leading(&|(a, _)| a < hi))
        };
        (j0, j1.max(j0))
    }

    /// The rows of a `Skew` placement whose band box (the cells of the box of the row's four end
    /// corners) meets `visible`, by halving. Each end corner coordinate is a floor of a linear
    /// function of j, so each end of the box moves one way in j, with the sign of the column
    /// vector's coordinate: "the box lies before `visible`" in a coordinate holds on a prefix of
    /// the rows and "after it" on a suffix, the other way round for a negative coordinate. A row
    /// outside paints nothing (every quad lies in the band box). `(0, height)` where a band is
    /// `None` (a corner at the `i64` clamp, a line past `i128`).
    ///
    fn skew_rows_meeting(&self, visible: &PixelRect) -> (u32, u32) {
        if visible.is_empty() {
            return (0, 0);
        }
        let all = (0, self.height);
        // The corner coordinates are monotone in j: with both end rows' bands none between is
        // at the clamp.
        if self.skew_band(0, visible).is_none()
            || self.skew_band(self.height - 1, visible).is_none()
        {
            return all;
        }
        let boxes = |j: u32| self.skew_band(j, visible).map(|b| (b.columns, b.rows));
        // The number of leading rows for which `holds` does; `None` where a band is.
        let leading = |holds: &dyn Fn((i64, i64)) -> bool, y: bool| -> Option<u32> {
            let (mut from, mut to) = (0, self.height);
            while from < to {
                let j = from + (to - from) / 2;
                let (columns, rows) = boxes(j)?;
                match holds(if y { rows } else { columns }) {
                    true => from = j + 1,
                    false => to = j,
                }
            }
            Some(from)
        };
        // The rows whose box meets `[lo, hi)` in one coordinate.
        let side = |d: i64, lo: i32, hi: i32, y: bool| -> Option<(u32, u32)> {
            let (lo, hi) = (i64::from(lo), i64::from(hi));
            Some(if d < 0 {
                (
                    leading(&|(a, _)| a >= hi, y)?,
                    leading(&|(_, b)| b > lo, y)?,
                )
            } else {
                (
                    leading(&|(_, b)| b <= lo, y)?,
                    leading(&|(a, _)| a < hi, y)?,
                )
            })
        };
        let (Some((xa, xb)), Some((ya, yb))) = (
            side(self.column.0, visible.x0, visible.x1, false),
            side(self.column.1, visible.y0, visible.y1, true),
        ) else {
            return all;
        };
        let j0 = xa.max(ya);
        (j0, xb.min(yb).max(j0))
    }

    /// The plan of a `Landscape` placement in `visible`: for each device row y of the image cut to
    /// the rows of `visible`, the sample that [`Self::row_spans`] paints on it. `None` unless the
    /// placement is `Landscape`, the image is not empty and `visible` is not empty.
    pub fn row_plan(&self, visible: &PixelRect) -> Option<RowPlan> {
        let (along, _) = self.landscape(visible)?;
        let (ya, yb) = Self::landscape_rows(&along, visible);
        if ya >= yb {
            return Some(RowPlan {
                y0: visible.y0,
                samples: Vec::new(),
            });
        }
        let samples = (ya..yb)
            .map(|y| along.step_at(y).map(|i| i as u32))
            .collect();
        Some(RowPlan {
            y0: ya as i32,
            samples,
        })
    }

    /// The device columns `[x0, x1)` that image row `j` of a `Landscape` placement paints in
    /// `visible`, the same as in [`Self::row_spans`]. `None` when they are empty, when `j` is not a
    /// row of the image, or when [`Self::row_plan`] is `None`.
    pub fn row_extent(&self, j: u32, visible: &PixelRect) -> Option<(i32, i32)> {
        let (_, across) = self.landscape(visible)?;
        if j >= self.height {
            return None;
        }
        let (x0, x1) = Self::landscape_columns(&across, j, visible);
        (x0 < x1).then_some((x0 as i32, x1 as i32))
    }

    /// The plan of a `Portrait` placement in `visible`: `None` unless the placement is `Portrait`,
    /// the image is not empty and `visible` is not empty.
    pub fn portrait_plan(&self, visible: &PixelRect) -> Option<PortraitPlan> {
        if self.orientation != Orientation::Portrait || self.empty() || visible.is_empty() {
            return None;
        }
        let (along, _) = self.sides();
        let mut spans = Vec::new();
        Self::portrait_spans(&along, visible, |x0, x1, i| {
            spans.push((x0, x1, i));
            true
        });
        Some(PortraitPlan { spans })
    }

    /// The device rows `[y0, y1)` of image row `j` of a `Portrait` placement in `visible`: the
    /// rows on which [`Self::row_spans`] paints the spans of [`Self::portrait_plan`]. `None` when
    /// they are empty, when `j` is not a row of the image or when the plan is `None`.
    pub fn portrait_rows(&self, j: u32, visible: &PixelRect) -> Option<(i32, i32)> {
        if self.orientation != Orientation::Portrait
            || self.empty()
            || visible.is_empty()
            || j >= self.height
        {
            return None;
        }
        let (_, across) = self.sides();
        let (y0, y1) = clip_range(across.cells(i64::from(j)), visible.y0, visible.y1);
        (y0 < y1).then_some((y0 as i32, y1 as i32))
    }

    /// Whether `other`, the same image placed by another rule, paints the same pixels of `visible`
    /// with the same samples. Placements of equal numbers do; else the axes are compared one by
    /// one, each by its own edge rule and overhang: O(w + h) of the painted box.
    pub fn paints_as(&self, other: &Placement, visible: &PixelRect) -> bool {
        let numbers = |p: &Placement| (p.origin, p.row, p.column, p.along, p.over);
        if self.m == other.m
            && numbers(self) == numbers(other)
            && (self.width, self.height, self.orientation)
                == (other.width, other.height, other.orientation)
        {
            return true;
        }
        let cut = self.bounds().intersect(visible);
        let theirs = other.bounds().intersect(visible);
        if cut.is_empty() || theirs.is_empty() {
            return cut.is_empty() == theirs.is_empty();
        }
        if cut != theirs || self.orientation != other.orientation {
            return false;
        }
        let (x, y) = ((cut.x0, cut.x1), (cut.y0, cut.y1));
        let (along, across) = match self.orientation {
            Orientation::Portrait => (x, y),
            Orientation::Landscape => (y, x),
            // No rule fits it, so only the corners can tell.
            Orientation::Skew => {
                return (self.origin, self.row, self.column)
                    == (other.origin, other.row, other.column);
            }
        };
        let same = |a: &Side, b: &Side, (lo, hi): (i32, i32)| {
            a == b || (i64::from(lo)..i64::from(hi)).all(|c| a.step_at(c) == b.step_at(c))
        };
        let (ours, others) = (self.sides(), other.sides());
        same(&ours.0, &others.0, along) && same(&ours.1, &others.1, across)
    }

    /// The pixels that the image may paint (before cropping).
    pub fn bounds(&self) -> PixelRect {
        if self.empty() {
            return PixelRect {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            };
        }
        let rect = |x: (i64, i64), y: (i64, i64)| PixelRect {
            x0: x.0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            y0: y.0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            x1: x.1.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            y1: y.1.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        };
        let (along, across) = self.sides();
        match self.orientation {
            Orientation::Portrait => rect(along.all(), across.all()),
            Orientation::Landscape => rect(across.all(), along.all()),
            Orientation::Skew => {
                let corners = [
                    self.corner(0, 0),
                    self.corner(self.width, 0),
                    self.corner(self.width, self.height),
                    self.corner(0, self.height),
                ];
                let (x0, x1) = corners
                    .iter()
                    .fold((i64::MAX, i64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
                let (y0, y1) = corners
                    .iter()
                    .fold((i64::MAX, i64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
                rect(
                    interval_cells(x0, x1, Edge::Low),
                    interval_cells(y0, y1, Edge::Low),
                )
            }
        }
    }

    /// The spans of image row `j` inside `visible`: `paint(y, x0, x1, i)` — the pixels [x0, x1) of
    /// device row y take sample i (§2.5, §2.6). The order is by y and x for portrait and landscape,
    /// by samples for a skew. The result is the work: the spans, and for a skew a sixteenth of the
    /// samples and of the rows of their parallelograms that paint nothing ([`Looked`]).
    ///
    /// `left` is the remainder of the page work limit. A skew iterates over all `width` samples of
    /// a row, even invisible ones, so a sixteenth of `width` greater than the remainder gives
    /// `Limit work` before the walk; work beyond the remainder during the walk is also `Limit
    /// work`, at that place.
    pub fn row_spans(
        &self,
        j: u32,
        visible: &PixelRect,
        left: u64,
        mut paint: impl FnMut(i32, i32, i32, u32),
    ) -> Result<u64, Error> {
        if self.empty() || j >= self.height || visible.is_empty() {
            return Ok(0);
        }
        let charge = |work: &mut u64, n: u64| -> Result<(), Error> {
            *work = work.saturating_add(n);
            check("work", *work, left)
        };
        let clip =
            |(a, b): (i64, i64), lo: i32, hi: i32| (a.max(i64::from(lo)), b.min(i64::from(hi)));
        let (along, across) = self.sides();
        let mut work = 0u64;
        match self.orientation {
            Orientation::Portrait => {
                let (y0, y1) = clip(across.cells(i64::from(j)), visible.y0, visible.y1);
                if y0 >= y1 {
                    return Ok(0);
                }
                // The spans of a device row depend only on x: computed for the first row, painted
                // in the same order on every row, each paint charged as before.
                let mut spans = Vec::new();
                Self::portrait_spans(&along, visible, |x0, x1, i| {
                    spans.push((x0, x1, i));
                    true
                });
                for y in y0..y1 {
                    for &(x0, x1, i) in &spans {
                        charge(&mut work, 1)?;
                        paint(y as i32, x0, x1, i);
                    }
                }
            }
            Orientation::Landscape => {
                // The ranges of `row_plan` and `row_extent`: the same helpers.
                let (x0, x1) = Self::landscape_columns(&across, j, visible);
                if x0 >= x1 {
                    return Ok(0);
                }
                let (ya, yb) = Self::landscape_rows(&along, visible);
                for y in ya..yb {
                    if let Some(i) = along.step_at(y) {
                        charge(&mut work, 1)?;
                        paint(y as i32, x0 as i32, x1 as i32, i as u32);
                    }
                }
            }
            // The same paints and result by every walk.
            Orientation::Skew => return self.skew_row(j, visible, left, paint).0,
        }
        Ok(work)
    }

    /// The skew row `j` of [`Self::row_spans`] and the way it went: a band whose box misses
    /// `visible` gives the lattice walk's work before A3 with no paint, before A6's choice (D6
    /// (b)), its Clamp and OverLeft routes falling to the sample walk as there; the lattice walk
    /// where it pays; else the sample walk over the samples whose rows meet `visible`'s
    /// ([`Self::skew_cut_walk`], D6 (c)); the whole sample walk without a band.
    ///
    pub(crate) fn skew_row(
        &self,
        j: u32,
        visible: &PixelRect,
        left: u64,
        paint: impl FnMut(i32, i32, i32, u32),
    ) -> (Result<u64, Error>, SpanRoute) {
        if self.empty() || j >= self.height || visible.is_empty() {
            return (Ok(0), SpanRoute::Nothing);
        }
        match self.skew_band(j, visible) {
            // No quad meets `visible`: the work, no paint.
            Some(band) if band.misses() => (
                self.lattice_walk(&band, visible, left, |_, _, _, _| {}).0,
                SpanRoute::Missed,
            ),
            Some(band) if band.pays(self, LATTICE_K) => (
                self.lattice_walk(&band, visible, left, paint).0,
                SpanRoute::Lattice,
            ),
            Some(band) => (
                self.skew_cut_walk(&band, visible, left, paint),
                SpanRoute::Cut,
            ),
            None => (self.skew_walk(j, visible, left, paint), SpanRoute::Walk),
        }
    }

    /// The sample walk of a band that meets `visible`: the paints, the work and the error of
    /// [`Self::skew_walk`], walking only the samples from the first to the last whose
    /// parallelogram's rows meet `visible`'s, found by halving over i (each corner's y moves one
    /// way along the row, with the sign of `row.1`). The corners at the first come by
    /// [`RowCorners::skip`] (exact integers, the same as stepping); each sample outside is charged
    /// as the sample walk charges it: 1, no row, no paint.
    fn skew_cut_walk(
        &self,
        band: &Band,
        visible: &PixelRect,
        left: u64,
        mut paint: impl FnMut(i32, i32, i32, u32),
    ) -> Result<u64, Error> {
        check("work", Looked::samples(self.width).work(), left)?;
        let (top, bottom) = (&band.top, &band.bottom);
        // The rows of sample i's parallelogram before the cut (those of `parallelogram`).
        let rows = |i: u32| {
            let ys = [
                top.along_at(i, true),
                top.along_at(i + 1, true),
                bottom.along_at(i + 1, true),
                bottom.along_at(i, true),
            ];
            let lo = ys.iter().copied().min().unwrap_or(0);
            let hi = ys.iter().copied().max().unwrap_or(0);
            interval_cells(lo, hi, Edge::Low)
        };
        let (y0, y1) = (i64::from(visible.y0), i64::from(visible.y1));
        let before = |i: u32| rows(i).1 <= y0;
        let after = |i: u32| rows(i).0 >= y1;
        // The number of leading samples from `from` on for which `holds` does.
        let leading = |holds: &dyn Fn(u32) -> bool, from: u32| {
            let (mut a, mut b) = (from, self.width);
            while a < b {
                let m = a + (b - a) / 2;
                match holds(m) {
                    true => a = m + 1,
                    false => b = m,
                }
            }
            a
        };
        let (first, last) = if self.row.1 >= 0 {
            let first = leading(&before, 0);
            (first, leading(&|i| !after(i), first))
        } else {
            let first = leading(&after, 0);
            (first, leading(&|i| !before(i), first))
        };
        // The samples before: within the width checked above.
        let mut looked = Looked::samples(first);
        let (mut t, mut b) = (top.skip(first), bottom.skip(first));
        let (mut a, mut d) = (t.corner(), b.corner());
        for i in first..last {
            looked.examined += 1;
            check("work", looked.work(), left)?;
            t.advance();
            b.advance();
            let (e, c) = (t.corner(), b.corner());
            let quad = [a, e, c, d];
            looked.quad(&quad, visible, |y, x0, x1| paint(y, x0, x1, i));
            check("work", looked.work(), left)?;
            (a, d) = (e, c);
        }
        // The samples after, a sixteenth each: over `left` the sample walk errs at `left` + 1.
        looked.examined += u64::from(self.width - last);
        check("work", looked.work().min(left.saturating_add(1)), left)?;
        Ok(looked.work())
    }

    /// The skew row `j` sample by sample: every sample's parallelogram, its rows tested — the
    /// paints, the work and the error of [`Self::row_spans`] (the fallback and the oracle of
    /// [`Self::skew_lattice`]).
    pub(crate) fn skew_walk(
        &self,
        j: u32,
        visible: &PixelRect,
        left: u64,
        mut paint: impl FnMut(i32, i32, i32, u32),
    ) -> Result<u64, Error> {
        if self.empty() || j >= self.height || visible.is_empty() {
            return Ok(0);
        }
        let mut looked = Looked::default();
        check("work", Looked::samples(self.width).work(), left)?;
        // the corners of rows j and j + 1 by increment over i, not by division
        //
        let (mut top, mut bottom) = (self.row_corners(j), self.row_corners(j + 1));
        let (mut a, mut d) = (top.corner(), bottom.corner());
        for i in 0..self.width {
            looked.examined += 1;
            check("work", looked.work(), left)?;
            top.advance();
            bottom.advance();
            let (b, c) = (top.corner(), bottom.corner());
            let quad = [a, b, c, d];
            looked.quad(&quad, visible, |y, x0, x1| paint(y, x0, x1, i));
            check("work", looked.work(), left)?;
            (a, d) = (b, c);
        }
        Ok(looked.work())
    }

    /// The skew row `j` by the pixel lattice: the same paints and result as [`Self::skew_walk`],
    /// whatever the choice of A6 (T1 calls it directly). The trace says which way it went.
    /// `row_spans` takes the same band and walk after the choice.
    #[cfg(test)]
    pub(crate) fn skew_lattice(
        &self,
        j: u32,
        visible: &PixelRect,
        left: u64,
        paint: impl FnMut(i32, i32, i32, u32),
    ) -> (Result<u64, Error>, SkewTrace) {
        if self.empty() || j >= self.height || visible.is_empty() {
            return (Ok(0), SkewTrace::new(SkewRoute::Outside));
        }
        match self.skew_band(j, visible) {
            Some(band) => self.lattice_walk(&band, visible, left, paint),
            None => (
                self.skew_walk(j, visible, left, paint),
                SkewTrace::new(SkewRoute::Clamp),
            ),
        }
    }

    /// The band of skew row `j`: the corners of rows j and j + 1, their lines and the box of the
    /// end corners. `None` when an end corner is at the `i64` clamp (then no corner is between
    /// them, each coordinate being monotone in i) or a line is past `i128`.
    fn skew_band(&self, j: u32, visible: &PixelRect) -> Option<Band> {
        let (top, bottom) = (self.row_corners(j), self.row_corners(j + 1));
        // With the row DDA both rows step alike: B(i) = T(i) + the difference of their bases.
        let offset = if self.rules.row_dda {
            Some((
                i64::try_from(bottom.base.0 - top.base.0).ok()?,
                i64::try_from(bottom.base.1 - top.base.1).ok()?,
            ))
        } else {
            None
        };
        let tw = top.at(self.width);
        let bw = match offset {
            Some((dx, dy)) => (tw.0.checked_add(dx)?, tw.1.checked_add(dy)?),
            None => bottom.at(self.width),
        };
        let ends = [top.corner(), tw, bottom.corner(), bw];
        let clamped = |v: i64| v == i64::MIN || v == i64::MAX;
        if ends.iter().any(|p| clamped(p.0) || clamped(p.1)) {
            return None;
        }
        let cells = |pick: fn(&(i64, i64)) -> i64| {
            let lo = ends.iter().map(pick).min().unwrap_or(0);
            let hi = ends.iter().map(pick).max().unwrap_or(0);
            interval_cells(lo, hi, Edge::Low)
        };
        let (columns, rows) = (cells(|p| p.0), cells(|p| p.1));
        Some(Band {
            j,
            tx: top.x_line()?,
            ty: top.y_line()?,
            bx: bottom.x_line()?,
            by: bottom.y_line()?,
            top,
            bottom,
            ends,
            offset,
            columns,
            rows,
            cut_columns: clip_range(columns, visible.x0, visible.x1),
            cut_rows: clip_range(rows, visible.y0, visible.y1),
        })
    }

    /// The lattice walk of one band: the samples and rows looked at first, then the claims of the
    /// pixels of `visible`, which tell the rows that paint and so the work, then the paints in
    /// ascending order of the samples.
    fn lattice_walk(
        &self,
        band: &Band,
        visible: &PixelRect,
        left: u64,
        mut paint: impl FnMut(i32, i32, i32, u32),
    ) -> (Result<u64, Error>, SkewTrace) {
        let mut trace = SkewTrace::new(SkewRoute::Outside);
        let mut looked = Looked::samples(self.width);
        if let Err(e) = check("work", looked.work(), left) {
            trace.route = SkewRoute::OverLeft;
            return (Err(e), trace);
        }
        // A2: the samples and rows are the sample walk's; rows outside `visible` add nothing.
        if band.cut_rows.0 < band.cut_rows.1 {
            let Some(rows) = self.band_rows(band, visible, &mut trace.wide, &mut trace.telescope)
            else {
                trace.route = SkewRoute::Clamp;
                return (self.skew_walk(band.j, visible, left, paint), trace);
            };
            looked.examined = looked.examined.saturating_add(rows);
        }
        // Over `left` even if no row painted: the sample walk errs at its own place.
        if looked.work() > left {
            trace.route = SkewRoute::OverLeft;
            return (self.skew_walk(band.j, visible, left, paint), trace);
        }
        // A3: a box missing `visible` paints nothing.
        if band.misses() {
            return (Ok(looked.work()), trace);
        }
        trace.route = if band.rows_minor() {
            SkewRoute::Rows
        } else {
            SkewRoute::Columns
        };
        // A4: the claims (sample, x, y), the first 64 on the stack (step 2), the rest in a `Vec`.
        let mut head = [(0u32, 0i64, 0i64); 64];
        let (mut held, mut more) = (0usize, Vec::new());
        let found = band.claims(self.width, |i, x, y| {
            if let Some(slot) = head.get_mut(held) {
                *slot = (i, x, y);
                held += 1;
            } else {
                if more.is_empty() {
                    more.reserve(8 * head.len());
                }
                more.push((i, x, y));
            }
        });
        if found.is_none() {
            trace.route = SkewRoute::Clamp;
            return (self.skew_walk(band.j, visible, left, paint), trace);
        }
        let claims: &mut [(u32, i64, i64)] = if more.is_empty() {
            head.get_mut(..held).unwrap_or_default()
        } else {
            more.extend_from_slice(&head);
            &mut more
        };
        // The rows that paint, one paint each: the distinct pairs of a sample and a row.
        claims.sort_unstable_by_key(|&(i, _, y)| (i, y));
        looked.paints(claims.chunk_by(|a, b| (a.0, a.2) == (b.0, b.2)).count() as u64);
        if looked.work() > left {
            trace.route = SkewRoute::OverLeft;
            return (self.skew_walk(band.j, visible, left, paint), trace);
        }
        // A5: in ascending order of the samples, each once.
        trace.single = self.single_cell();
        if trace.single {
            // A sample holds one centre at most: its own paint, the one of its parallelogram.
            for &(i, x, y) in claims.iter() {
                paint(y as i32, x as i32, x as i32 + 1, i);
            }
        } else {
            let (top, bottom) = (&band.top, &band.bottom);
            let mut last = None;
            for &(i, _, _) in claims.iter() {
                if last == Some(i) {
                    continue;
                }
                last = Some(i);
                let quad = [top.at(i), top.at(i + 1), bottom.at(i + 1), bottom.at(i)];
                parallelogram(&quad, visible, |y, x0, x1| paint(y, x0, x1, i));
            }
        }
        (Ok(looked.work()), trace)
    }

    /// The rows the parallelograms of a band examine in `visible`, summed over its samples: rows_i =
    /// g(ymax_i) − g(ymin_i), g(v) = ⌈(v − 128)/256⌉ clamped to the rows of `visible`. B − T has
    /// the sign of `column.1`, so L, the lower of the two corner lines, and U, the upper, are the
    /// same at every i; both move as `row.1`: for a step ≥ 0 ymin_i = L(i) and ymax_i = U(i + 1),
    /// else L(i + 1) and U(i). `None` past `i128`. `telescope` is marked for T1 with the row DDA
    /// and a whole-pixel y step ([`SkewTrace::telescope`]).
    fn band_rows(
        &self,
        band: &Band,
        visible: &PixelRect,
        wide: &mut bool,
        telescope: &mut Option<bool>,
    ) -> Option<u64> {
        let (lower, upper) = if self.column.1 >= 0 {
            (&band.ty, &band.by)
        } else {
            (&band.by, &band.ty)
        };
        let (at_lower, at_upper) = if band.ty.step >= 0 { (0, 1) } else { (1, 0) };
        let bounds = (i128::from(visible.y0), i128::from(visible.y1));
        let width = i128::from(self.width);
        // Step 2: with the row DDA and B − T a whole number q of pixels in y, the band's rows inside
        // `visible`, U = L + 256·q and the sums telescope: q·width + |g(L(w)) − g(L(0))|.
        if let Some((_, dy)) = band.offset
            && dy % 256 == 0
            && band.rows == band.cut_rows
        {
            let g = |v: i64| ceil_div(i128::from(v) - 128, 256);
            let [t0, tw, b0, bw] = band.ends;
            let (l0, lw) = if self.column.1 >= 0 {
                (t0.1, tw.1)
            } else {
                (b0.1, bw.1)
            };
            let q = i128::from(dy.unsigned_abs() / 256);
            *telescope = Some(true);
            return u64::try_from(q * width + (g(lw) - g(l0)).abs()).ok();
        }
        // The rows cut by `visible`: the clamped sums.
        *telescope = band
            .offset
            .is_some_and(|(_, dy)| dy % 256 == 0)
            .then_some(false);
        let upper = clamped_sum(upper, at_upper, width, bounds, wide)?;
        let lower = clamped_sum(lower, at_lower, width, bounds, wide)?;
        u64::try_from(upper.checked_sub(lower)?).ok()
    }

    /// Whether a sample holds one pixel centre at most: its x- and y-extent are at most a pixel by
    /// the possible steps, (|⌊row / width⌋| + 1) + (|⌊column / height⌋| + 1) ≤ 256 in x and in y.
    ///
    fn single_cell(&self) -> bool {
        let (w, h) = (
            i128::from(self.width.max(1)),
            i128::from(self.height.max(1)),
        );
        let extent = |r: i64, c: i64| {
            floor_div(i128::from(r), w).abs() + 1 + floor_div(i128::from(c), h).abs() + 1
        };
        extent(self.row.0, self.column.0) <= 256 && extent(self.row.1, self.column.1) <= 256
    }
}

/// What the walk of one skew row looked at. A row that is examined costs about a tenth of one that
/// is painted, so the work of an image row is `painted + ⌈examined / 16⌉`, one number whatever the
/// walk.
#[derive(Clone, Copy, Debug, Default)]
struct Looked {
    /// The calls of `paint`: a run of pixels of one device row for one sample.
    painted: u64,
    /// Every sample, and every row of a parallelogram inside `visible` that paints nothing.
    examined: u64,
}

impl Looked {
    /// `n` samples that paint nothing.
    fn samples(n: u32) -> Looked {
        Looked {
            painted: 0,
            examined: u64::from(n),
        }
    }

    fn work(&self) -> u64 {
        self.painted.saturating_add(self.examined.div_ceil(16))
    }

    /// `n` of the rows held as examined paint.
    fn paints(&mut self, n: u64) {
        self.painted = self.painted.saturating_add(n);
        self.examined = self.examined.saturating_sub(n);
    }

    /// The rows of one parallelogram, painted by `paint`.
    fn quad(
        &mut self,
        quad: &[(i64, i64); 4],
        visible: &PixelRect,
        mut paint: impl FnMut(i32, i32, i32),
    ) {
        let mut painted = 0u64;
        let rows = parallelogram(quad, visible, |y, x0, x1| {
            painted += 1;
            paint(y, x0, x1);
        });
        self.examined = self.examined.saturating_add(rows);
        self.paints(painted);
    }
}

/// The `k` of the lattice walk's choice.
const LATTICE_K: i128 = 4;

/// The farthest a pair's first candidate is reached by increments rather than by division.
///
const SEEK: u32 = 8;

/// One row band of a skew placement for the lattice walk: the corners of rows j and j + 1,
/// their x and y lines, and the cells of the box of the end corners, whole and cut to
/// `visible`.
struct Band {
    j: u32,
    top: RowCorners,
    bottom: RowCorners,
    tx: FloorLine,
    ty: FloorLine,
    bx: FloorLine,
    by: FloorLine,
    /// T(0), T(w), B(0), B(w).
    ends: [(i64, i64); 4],
    /// B − T with the row DDA (a constant), else `None`.
    offset: Option<(i64, i64)>,
    columns: (i64, i64),
    rows: (i64, i64),
    cut_columns: (i64, i64),
    cut_rows: (i64, i64),
}

/// The lines of [x0, x1), none at x0 ≥ x1.
fn span((a, b): (i64, i64)) -> i128 {
    (i128::from(b) - i128::from(a)).max(0)
}

impl Band {
    /// Whether the minor family is the rows: the columns when they are no more than the rows of
    /// the box cut to `visible`.
    fn rows_minor(&self) -> bool {
        span(self.cut_columns) > span(self.cut_rows)
    }

    /// Whether the box misses `visible`.
    fn misses(&self) -> bool {
        self.cut_columns.0 >= self.cut_columns.1 || self.cut_rows.0 >= self.cut_rows.1
    }

    /// k·(m + p) < width, m the minor lines of the box cut to `visible`, p the band's area in
    /// pixels (|row × column| / height / 65 536 + 1) times the share of its major lines inside
    /// `visible`.
    fn pays(&self, p: &Placement, k: i128) -> bool {
        let h = i128::from(p.height.max(1));
        let (rx, ry) = (i128::from(p.row.0), i128::from(p.row.1));
        let (cx, cy) = (i128::from(p.column.0), i128::from(p.column.1));
        let area = (rx * cy).saturating_sub(ry * cx).saturating_abs() / h / 65536 + 1;
        let (minor, major, whole) = if self.rows_minor() {
            (
                span(self.cut_rows),
                span(self.cut_columns),
                span(self.columns),
            )
        } else {
            (span(self.cut_columns), span(self.cut_rows), span(self.rows))
        };
        let pixels = area.saturating_mul(major) / whole.max(1);
        k.saturating_mul(minor.saturating_add(pixels)) < i128::from(p.width)
    }

    /// The corners T(k) and B(k) as a cursor, by division.
    fn cursor(&self, k: u32) -> Cursor {
        Cursor {
            at: k,
            top: self.top.skip(k),
            bottom: if self.offset.is_some() {
                self.bottom
            } else {
                self.bottom.skip(k)
            },
            offset: self.offset,
        }
    }

    /// The claims of the lattice walk: `claim(i, x, y)` for each sample i that holds the pixel (x,
    /// y) of the box cut to `visible`, each (line, line) pair visited once. For each line of the
    /// minor family, the run of samples whose extent across it holds its centre ([`sample_range`]);
    /// the lines of the other family between the run's end corners; on each, the samples of the run
    /// whose extent holds that centre too (the ranges by increments of the inverse, in the order
    /// that moves them up the samples), tested by [`quad_holds`] with corners by increments. `None`
    /// past `i128`.
    fn claims(&self, width: u32, mut claim: impl FnMut(u32, i64, i64)) -> Option<()> {
        let rows_minor = self.rows_minor();
        let (outer, inner) = if rows_minor {
            ((&self.ty, &self.by), (&self.tx, &self.bx))
        } else {
            ((&self.tx, &self.bx), (&self.ty, &self.by))
        };
        let (outer_cut, inner_cut) = if rows_minor {
            (self.cut_rows, self.cut_columns)
        } else {
            (self.cut_columns, self.cut_rows)
        };
        let up = inner.0.step >= 0;
        let w = i128::from(width);
        let mut near: Option<Cursor> = None;
        // the inverses of the inner lines, stepped one way (their step's quotient once)
        let dc = if up { 256 } else { -256 };
        let top_inverse = InverseLine::new(inner.0, dc)?;
        let bottom_inverse = InverseLine::new(inner.1, dc)?;
        for o in outer_cut.0..outer_cut.1 {
            let (a1, b1) = sample_range(outer.0, outer.1, 256 * i128::from(o) + 128, width)?;
            if a1 >= b1 {
                continue;
            }
            // the coordinate along the minor lines of T and B at a1 and b1
            let (ta, tb) = (
                self.top.along_at(a1, !rows_minor),
                self.top.along_at(b1, !rows_minor),
            );
            let (ba, bb) = match self.offset {
                Some((dx, dy)) => {
                    let d = if rows_minor { dx } else { dy };
                    (ta + d, tb + d)
                }
                None => (
                    self.bottom.along_at(a1, !rows_minor),
                    self.bottom.along_at(b1, !rows_minor),
                ),
            };
            let ends = [ta, ba, tb, bb];
            let lo = ends.iter().copied().min().unwrap_or(0);
            let hi = ends.iter().copied().max().unwrap_or(0);
            let (ia, ib) = interval_cells(lo, hi, Edge::Low);
            let (ia, ib) = (ia.max(inner_cut.0), ib.min(inner_cut.1));
            if ia >= ib {
                continue;
            }
            let first = if up { ia } else { ib - 1 };
            let c = 256 * i128::from(first) + 128;
            let (mut ft, mut fb) = (top_inverse.at(c)?, bottom_inverse.at(c)?);
            for n in 0..ib - ia {
                let line = if up { ia + n } else { ib - 1 - n };
                let (f, g) = (ft.value(), fb.value());
                ft.advance();
                fb.advance();
                let a = (f.min(g).saturating_sub(1)).clamp(0, w) as u32;
                let b = f.max(g).clamp(0, w) as u32;
                let (a, b) = (a.max(a1), b.min(b1));
                if a >= b {
                    continue;
                }
                // The pair's first candidate by division, or by increments from the last pair's
                // end when it is near.
                let mut walk = match near {
                    Some(c) if c.at <= a && a - c.at <= SEEK => c,
                    _ => self.cursor(a),
                };
                while walk.at < a {
                    walk.advance();
                }
                let (x, y) = if rows_minor { (line, o) } else { (o, line) };
                let mut last = walk.corners();
                for i in a..b {
                    walk.advance();
                    let next = walk.corners();
                    if quad_holds(&[last.0, next.0, next.1, last.1], x, y) {
                        claim(i, x, y);
                    }
                    last = next;
                }
                near = Some(walk);
            }
        }
        Some(())
    }
}

/// The corners T(i) and B(i) of a band at sample `at`, moved by increments.
#[derive(Clone, Copy)]
struct Cursor {
    at: u32,
    top: RowCorners,
    bottom: RowCorners,
    offset: Option<(i64, i64)>,
}

impl Cursor {
    fn corners(&self) -> ((i64, i64), (i64, i64)) {
        let t = self.top.corner();
        let b = match self.offset {
            Some((dx, dy)) => (t.0 + dx, t.1 + dy),
            None => self.bottom.corner(),
        };
        (t, b)
    }

    fn advance(&mut self) {
        self.at += 1;
        self.top.advance();
        if self.offset.is_none() {
            self.bottom.advance();
        }
    }
}

/// [`first_above`] (a step ≥ 0) or [`first_at_most`] (a step < 0) of a line at c, c + dc, … by
/// increments: the goal (c − base + 1)·den − n moves by dc·den, and ⌈goal/step⌉ (or
/// ⌊−goal/−step⌋ + 1) with it.
#[derive(Clone, Copy)]
enum Inverse {
    Steps { f: FloorSteps, plus: i128 },
    Flat { goal: i128, dgoal: i128 },
}

/// The part of [`Inverse`] fixed for one line and one direction: the step's quotient, divided
/// once.
#[derive(Clone, Copy)]
struct InverseLine {
    line: FloorLine,
    dgoal: i128,
    steps: FloorSteps,
}

impl InverseLine {
    fn new(v: &FloorLine, dc: i128) -> Option<InverseLine> {
        let dgoal = dc.checked_mul(v.den)?;
        let steps = if v.step > 0 {
            FloorSteps::new(0, dgoal, v.step)
        } else if v.step == 0 {
            FloorSteps::new(0, 0, 1)
        } else {
            FloorSteps::new(0, dgoal.checked_neg()?, v.step.checked_neg()?)
        };
        Some(InverseLine {
            line: *v,
            dgoal,
            steps,
        })
    }

    /// The inverse at c, moving by dc.
    fn at(&self, c: i128) -> Option<Inverse> {
        let v = &self.line;
        let goal = c
            .checked_sub(v.base)?
            .checked_add(1)?
            .checked_mul(v.den)?
            .checked_sub(v.n)?;
        Some(if v.step > 0 {
            Inverse::Steps {
                f: self.steps.restart(goal.checked_add(v.step - 1)?),
                plus: 0,
            }
        } else if v.step == 0 {
            Inverse::Flat {
                goal,
                dgoal: self.dgoal,
            }
        } else {
            Inverse::Steps {
                f: self.steps.restart(goal.checked_neg()?),
                plus: 1,
            }
        })
    }
}

impl Inverse {
    fn value(&self) -> i128 {
        match self {
            Inverse::Steps { f, plus } => (f.value() + plus).max(0),
            Inverse::Flat { goal, .. } => {
                if *goal <= 0 {
                    0
                } else {
                    NEVER
                }
            }
        }
    }

    fn advance(&mut self) {
        match self {
            Inverse::Steps { f, .. } => f.advance(),
            Inverse::Flat { goal, dgoal } => *goal = goal.saturating_add(*dgoal),
        }
    }
}

/// Σ of g(v(k)) clamped to [lo, hi] over k in [from, from + count), g(v) = ⌈(v − 128)/256⌉:
/// g(v(k)) = ⌊(n + (base + 127)·den + k·step)/(256·den)⌋ is monotone, so the parts below lo and
/// above hi are constant and the middle is a floor sum. `None` past `i128`.
fn clamped_sum(
    v: &FloorLine,
    from: i128,
    count: i128,
    (lo, hi): (i128, i128),
    wide: &mut bool,
) -> Option<i128> {
    let g = FloorLine {
        base: 0,
        n: v.base
            .checked_add(127)?
            .checked_mul(v.den)?
            .checked_add(v.n)?,
        step: v.step,
        den: v.den.checked_mul(256)?,
    };
    // g is in [lo, hi] at [k1, k2), past `before` below k1 and past `after` from k2.
    let (k1, k2, before, after) = if g.step >= 0 {
        (first_above(&g, lo - 1)?, first_above(&g, hi)?, lo, hi)
    } else {
        (first_at_most(&g, hi)?, first_at_most(&g, lo - 1)?, hi, lo)
    };
    let end = from + count;
    let k1 = k1.clamp(from, end);
    let k2 = k2.clamp(k1, end);
    let mut sum = before
        .checked_mul(k1 - from)?
        .checked_add(after.checked_mul(end - k2)?)?;
    if k2 > k1 {
        let b = g.n.checked_add(g.step.checked_mul(k1)?)?;
        sum = sum.checked_add(floor_sum(k2 - k1, g.den, g.step, b, wide)?)?;
    }
    Some(sum)
}

/// F(n, m, a, b) = Σ_{k<n} ⌊(a·k + b)/m⌋, m > 0: in `i64`, on an overflow again in `i128`
/// (`wide` set). `None` past `i128`.
fn floor_sum(n: i128, m: i128, a: i128, b: i128, wide: &mut bool) -> Option<i128> {
    let narrow = || {
        let t = |v: i128| i64::try_from(v).ok();
        floor_sum_i64(t(n)?, t(m)?, t(a)?, t(b)?)
    };
    if let Some(sum) = narrow() {
        return Some(i128::from(sum));
    }
    *wide = true;
    floor_sum_i128(n, m, a, b)
}

/// The floor sum F(n, m, a, b) in one integer type, every operation checked (`None` on an
/// overflow): a and b brought into [0, m) with their whole parts summed, then, while a·n + b ≥ m,
/// n and m exchanged with the top value: F(n, m, a, b) = F(⌊(a·n + b)/m⌋, a, m, (a·n + b) mod m).
macro_rules! floor_sum_in {
    ($name:ident, $t:ty) => {
        fn $name(mut n: $t, mut m: $t, mut a: $t, mut b: $t) -> Option<$t> {
            let mut sum: $t = 0;
            while n > 0 {
                let (qa, qb) = (a.checked_div_euclid(m)?, b.checked_div_euclid(m)?);
                (a, b) = (a.checked_rem_euclid(m)?, b.checked_rem_euclid(m)?);
                let pairs = n.checked_mul(n - 1)? / 2;
                sum = sum
                    .checked_add(qa.checked_mul(pairs)?)?
                    .checked_add(qb.checked_mul(n)?)?;
                let top = a.checked_mul(n)?.checked_add(b)?;
                if top < m {
                    break;
                }
                (n, b) = (top / m, top % m);
                std::mem::swap(&mut m, &mut a);
            }
            Some(sum)
        }
    };
}

floor_sum_in!(floor_sum_i64, i64);
floor_sum_in!(floor_sum_i128, i128);

/// How [`Placement::skew_row`] went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SpanRoute {
    /// An empty image or `visible`, or a row past the image: nothing.
    Nothing,
    /// The band's box misses `visible` (D6 (b)).
    Missed,
    /// The lattice walk.
    Lattice,
    /// The sample walk cut to the samples whose rows meet `visible`'s (D6 (c)).
    Cut,
    /// No band: the whole sample walk.
    Walk,
}

/// How [`Placement::skew_lattice`] went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SkewRoute {
    /// The claims by the columns, the minor family.
    Columns,
    /// The claims by the rows.
    Rows,
    /// The box misses `visible`: the work, no paint.
    Outside,
    /// A corner at the `i64` clamp or a value past `i128`: the sample walk.
    Clamp,
    /// The work over `left`: the sample walk, which errs at its own place.
    OverLeft,
}

/// The route of [`Placement::skew_lattice`] and its marks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SkewTrace {
    pub(crate) route: SkewRoute,
    /// The claims painted as single cells (A5), else by [`parallelogram`].
    pub(crate) single: bool,
    /// A floor sum of the work finished in `i128` (A2).
    pub(crate) wide: bool,
    /// With the row DDA and a whole-pixel y step per row (step 2): `Some(true)` the work by the
    /// telescoped sum (the band's rows inside `visible`), `Some(false)` by the floor sums (its
    /// rows cut by `visible`); `None` otherwise.
    pub(crate) telescope: Option<bool>,
}

impl SkewTrace {
    fn new(route: SkewRoute) -> SkewTrace {
        SkewTrace {
            route,
            single: false,
            wide: false,
            telescope: None,
        }
    }
}

/// The samples `[a, b)` of a skew row whose rows hold the centre row `c`: sample i has the rows
/// ymin ≤ c < ymax of its corners T(i), T(i + 1), B(i), B(i + 1) ([`parallelogram`],
/// [`interval_cells`]). Both corner lines move in y the same way, so with a step ≥ 0 c < ymax ⟺ i +
/// 1 ≥ min(fT, fB) and ymin ≤ c ⟺ i < max(fT, fB), f the least k with y(k) > c; with a step < 0
/// the same with f the least k with y(k) ≤ c. `None` past `i128`.
fn sample_range(top: &FloorLine, bottom: &FloorLine, c: i128, width: u32) -> Option<(u32, u32)> {
    let first = if top.step >= 0 {
        first_above
    } else {
        first_at_most
    };
    let (ft, fb) = (first(top, c)?, first(bottom, c)?);
    let width = i128::from(width);
    let a = (ft.min(fb).saturating_sub(1)).clamp(0, width);
    let b = ft.max(fb).clamp(0, width);
    Some((a as u32, b as u32))
}

/// The pixels of the parallelogram `quad` (corners in walk order) by the centre rule for trapezoids
/// (§2.6): a row if y_min ≤ yc < y_max; in it — X_l(yc) ≤ xc < X_r(yc), the intersections exact
/// (rational). The result is the number of rows.
pub(crate) fn parallelogram(
    quad: &[(i64, i64); 4],
    visible: &PixelRect,
    mut paint: impl FnMut(i32, i32, i32),
) -> u64 {
    let ymin = quad.iter().map(|p| p.1).min().unwrap_or(0);
    let ymax = quad.iter().map(|p| p.1).max().unwrap_or(0);
    let (ya, yb) = interval_cells(ymin, ymax, Edge::Low);
    let (ya, yb) = (ya.max(i64::from(visible.y0)), yb.min(i64::from(visible.y1)));
    let mut rows = 0;
    for y in ya..yb {
        rows += 1;
        let Some((x0, x1)) = quad_cells(quad, y) else {
            continue;
        };
        let x0 = x0.max(i128::from(visible.x0));
        let x1 = x1.min(i128::from(visible.x1));
        if x0 < x1 {
            paint(y as i32, x0 as i32, x1 as i32);
        }
    }
    rows
}

/// The cells [x0, x1) of device row `y` that `quad` holds by the centre rule (§2.6), not cut to a
/// visible rectangle: X_l(yc) ≤ xc < X_r(yc), the intersections with the sides exact (rational).
/// `None` when no side crosses the row centre. Used by [`parallelogram`]; [`quad_holds`] decides
/// one cell the same way without a division.
pub(crate) fn quad_cells(quad: &[(i64, i64); 4], y: i64) -> Option<(i128, i128)> {
    let yc = 256 * i128::from(y) + 128;
    // Intersections with the sides: x = num/den, den > 0.
    let mut left: Option<(i128, i128)> = None;
    let mut right: Option<(i128, i128)> = None;
    for (k, &p) in quad.iter().enumerate() {
        let q = quad.get((k + 1) % 4).copied().unwrap_or(p);
        let (px, py, qx, qy) = (
            i128::from(p.0),
            i128::from(p.1),
            i128::from(q.0),
            i128::from(q.1),
        );
        if py == qy || yc < py.min(qy) || yc > py.max(qy) {
            continue;
        }
        let (mut num, mut den) = (px * (qy - py) + (yc - py) * (qx - px), qy - py);
        if den < 0 {
            num = -num;
            den = -den;
        }
        let less = |a: (i128, i128), b: (i128, i128)| a.0 * b.1 < b.0 * a.1;
        if left.is_none_or(|l| less((num, den), l)) {
            left = Some((num, den));
        }
        if right.is_none_or(|r| less(r, (num, den))) {
            right = Some((num, den));
        }
    }
    let (Some((ln, ld)), Some((rn, rd))) = (left, right) else {
        return None;
    };
    Some((
        ceil_div(ln - 128 * ld, 256 * ld),
        ceil_div(rn - 128 * rd, 256 * rd),
    ))
}

/// Whether `quad` holds the pixel (x, y) by the rule of [`quad_cells`], without a division: X_l ≤
/// xc < X_r ⟺ some side crossing the row centre meets it at I ≤ xc and some at I > xc (a
/// horizontal side skipped, both ends of a side's y-range included). I − xc has the sign of (px −
/// xc)·(qy − py) + (yc − py)·(qx − px) times that of qy − py.
pub(crate) fn quad_holds(quad: &[(i64, i64); 4], x: i64, y: i64) -> bool {
    let (xc, yc) = (256 * i128::from(x) + 128, 256 * i128::from(y) + 128);
    let (mut at_most, mut past) = (false, false);
    for (k, &p) in quad.iter().enumerate() {
        let q = quad.get((k + 1) % 4).copied().unwrap_or(p);
        let (px, py, qx, qy) = (
            i128::from(p.0),
            i128::from(p.1),
            i128::from(q.0),
            i128::from(q.1),
        );
        if py == qy || yc < py.min(qy) || py.max(qy) < yc {
            continue;
        }
        let side = (px - xc) * (qy - py) + (yc - py) * (qx - px);
        let side = if qy > py { side } else { -side };
        if side <= 0 {
            at_most = true;
        } else {
            past = true;
        }
    }
    at_most && past
}
