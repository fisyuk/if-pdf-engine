//! Fill (§4): the row range from the clip (§4.2), row records (§4.3), a zero-height path (§4.4),
//! sorting and the fill rule (§4.5), painting row by row or in chains with trapezoids (§4.6). The
//! coverage rule is 'any part of the pixel' by §4 or 'centre'.
//!
//! Everything that grows with the data is counted before allocation: edges — at flattening
//! ([`crate::outline`]), row records — here, before they are built.

use crate::flatten::{self, FPoint};
use crate::guard::Frame;
use crate::limits::{Error, Limits, Need, Work, check, check_need, reserve};
#[cfg(test)]
use crate::outline::outline;
use crate::outline::{FBox, Method, Outline, Plan, Stored, plan, wide, write};
use crate::path::{Item, Path};
use crate::region::{Area, Builder, PixelRect, Runs};

/// The fill rule (§4.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rule {
    /// Non-zero: `f`, `W`.
    NonZero,
    /// Even-odd: `f*`, `W*`.
    EvenOdd,
}

/// The coverage rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Coverage {
    /// 'Any part of the pixel' — the gs fill in PDF by §4.
    AnyPart,
    /// ISO 32000-2 10.7.4 with its NOTE 1: every pixel that the path meets, "no matter how small
    /// the intersection is". It is [`Coverage::AnyPart`] but for a subpath without an area on a
    /// whole coordinate, which that leaves without a pixel: here it paints the pixels right of and
    /// below it, the half-open ones that hold it. So a rectangle without a width or a height is a
    /// line one pixel wide wherever it lies.
    Touched,
    /// The pixel centre — the gs fill with adjustment 0: an outline glyph outside the cache and the
    /// text clip. Edge points are at row centres (§20.5); per row a pixel is painted when L < x_c ≤
    /// R (§20.6), by trapezoids when X_L ≤ x_c < X_R (§20.7).
    Center,
}

/// A variant of painting an object: gs paints an object in a transparent state differently from
/// an opaque one. The caller knows the state and chooses; without transparency —
/// [`Variant::Opaque`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Variant {
    /// As without transparency: the area by §4.1 (trapezoids, except a path with curves at flatness
    /// < 1), a thin line drawn as thin.
    #[default]
    Opaque,
    /// Under transparency: the area per row (§4.6) for any path; a thin line without extra pixels
    /// at the ends, the body — pixel ⌈X⌉ − 1 (without the 1/256 shift).
    Transparent,
}

/// A path fill: rule, coverage, tolerance, clip, guard box, limits.
#[derive(Clone, Copy, Debug)]
pub struct Fill<'a> {
    pub rule: Rule,
    pub coverage: Coverage,
    /// The painting variant ([`Variant`]).
    pub variant: Variant,
    /// The flatness of the graphics state before the common clamp (§3.1).
    pub flatness: f64,
    /// The clip at the moment of painting together with the default clip (§1.6, §5.4).
    pub clip: &'a Area,
    pub frame: &'a Frame,
    pub limits: &'a Limits,
}

/// The pixels of a path fill inside the clip (§4, §5.4) and the work.
///
/// Path curves with up to 50 subpaths are flattened by exact sampling, with more than 50 by
/// bisection (§3.3). The painting variant is per row if the path has curves and the flatness after
/// the clamp is less than 1, or the object is under transparency ([`Variant::Transparent`]),
/// otherwise chains with trapezoids (§4.1).
pub fn fill(path: &Path, fill: &Fill<'_>) -> Result<(Runs, Work), Error> {
    fill_keep(path, fill, None, None, None).map(|(runs, work, _)| (runs, work))
}

/// A row window: the device rows [a, z) whose pixels a fill builds; `None`: every row.
///
pub type Rows = Option<(i32, i32)>;

/// The window of a stroke: the device rows [y0, y1) and columns [x0, x1) it holds; `None`: the
/// whole stroke. A fill takes its rows alone ([`Rows`]).
pub type Held = Option<((i32, i32), (i32, i32))>;

/// What a row window left out of a fill or a stroke's fills ([`fill_rows`]), and what a window
/// must reach to leave the same out of a stroke.
///
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RowCut {
    /// A fill range held a row outside the window: only the rows it needs were built; or a piece
    /// or a thin segment of a stroke was left out, or a thin segment's list cut.
    pub cut: bool,
    /// The union of the uncut fill ranges [b, end) and of the rows of a stroke's thin segments,
    /// device rows; `None`: there was none.
    pub rows: Option<(i32, i32)>,
    /// The reach of a stroke's pieces and thin segments; `None`: there was none.
    pub reach: Option<Reach>,
}

/// The box of a stroke's piece or thin segment in device pixels, outside which it paints nothing,
/// or what stands for several boxes: the greatest first side and the least end on each axis, so a
/// window meets every one of them exactly where it meets this one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reach {
    /// The first row and the end.
    pub rows: (i32, i32),
    /// The first column and the end.
    pub cols: (i32, i32),
}

impl Reach {
    /// The box of the `fixed` box `[x0, y0, x1, y1]`, widened as [`reach_rows`] and [`reach_cols`]
    /// widen a path's.
    pub(crate) fn of(f: [i64; 4]) -> Reach {
        let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let pad = i64::from(WIDEN);
        let side = |a: i64, z: i64| (clamp((a >> 8) - pad), clamp((z >> 8) + pad + 1));
        let [x0, y0, x1, y1] = f;
        Reach {
            rows: side(y0, y1),
            cols: side(x0, x1),
        }
    }

    /// A window of the rows `rows` and the columns `cols` meets the box, or every one of those it
    /// stands for.
    pub fn met(&self, rows: (i32, i32), cols: (i32, i32)) -> bool {
        let meets = |a: (i32, i32), w: (i32, i32)| a.0 < w.1 && a.1 > w.0;
        meets(self.rows, rows) && meets(self.cols, cols)
    }

    /// What stands for the boxes of both.
    fn and(self, other: Reach) -> Reach {
        let both = |a: (i32, i32), b: (i32, i32)| (a.0.max(b.0), a.1.min(b.1));
        Reach {
            rows: both(self.rows, other.rows),
            cols: both(self.cols, other.cols),
        }
    }
}

/// What the choices of a fill read of a whole stroke where its common path holds the pieces that
/// meet the window alone: each choice moves pixels of the pieces left.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Whole {
    /// The subpaths of every piece.
    pub(crate) subpaths: usize,
    /// The rows of their points in `fixed`, `None` without a point.
    pub(crate) rows: Option<(i64, i64)>,
}

impl Whole {
    /// With a piece of `subpaths` subpaths over the rows `rows`.
    pub(crate) fn add(&mut self, subpaths: usize, (y0, y1): (i64, i64)) {
        self.subpaths = self.subpaths.saturating_add(subpaths);
        self.rows = Some(self.rows.map_or((y0, y1), |(a, z)| (a.min(y0), z.max(y1))));
    }

    /// Every point lies on one row.
    fn flat(&self) -> bool {
        self.rows.is_none_or(|(a, z)| a == z)
    }
}

impl RowCut {
    /// The facts of one more fill.
    pub fn add(&mut self, other: RowCut) {
        self.cut |= other.cut;
        self.rows = match (self.rows, other.rows) {
            (Some((a, z)), Some((b, e))) => Some((a.min(b), z.max(e))),
            (a, b) => a.or(b),
        };
        self.reach = match (self.reach, other.reach) {
            (Some(a), Some(b)) => Some(a.and(b)),
            (a, b) => a.or(b),
        };
    }

    /// The uncut runs' nonemptiness from the runs `runs` a row call built and its facts:
    /// `Some(true)` where they hold a span, `Some(false)` where no range was cut (they are the
    /// uncut runs), `None` where only a search tells ([`fill_search`]).
    pub fn nonempty(&self, runs: &Runs) -> Option<bool> {
        if !runs.is_empty() {
            Some(true)
        } else if self.cut {
            None
        } else {
            Some(false)
        }
    }

    /// The uncut range [b, end) against the window `rows`.
    pub(crate) fn of(b: i64, end: i64, rows: Rows) -> RowCut {
        if end <= b {
            return RowCut::default();
        }
        let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        RowCut {
            cut: rows.is_some_and(|(a, z)| b < i64::from(a) || end > i64::from(z)),
            rows: Some((clamp(b), clamp(end))),
            reach: None,
        }
    }
}

/// [`fill`] building only the rows of the window `rows`: each built row equals the uncut fill's
/// row (principle 5), rows outside it are empty; the range, the walker's rounding at its edges and
/// the chains' trapezoids keep their uncut inputs. Records, memory and the limits follow the built
/// rows.
pub fn fill_rows(path: &Path, fill: &Fill<'_>, rows: Rows) -> Result<(Runs, Work, RowCut), Error> {
    fill_keep(path, fill, None, rows, None)
}

/// [`fill_rows`] of the common path of a stroke under transparency: `path` holds the pieces that
/// meet the window, `whole` the facts of all of them. `cols`: the window's columns where a piece was
/// left out: past them a pixel under it may be touched by two segments of the pieces left, so
/// [`Work::double`] counts the pixels in them alone.
pub(crate) fn fill_common(
    path: &Path,
    fill: &Fill<'_>,
    rows: Rows,
    whole: Whole,
    cols: Option<(i32, i32)>,
) -> Result<(Runs, Work, RowCut), Error> {
    let mut twice = Vec::new();
    let keep = cols.is_some().then_some(&mut twice);
    let (runs, mut work, cut) = fill_keep(path, fill, keep, rows, Some(whole))?;
    if let Some((x0, x1)) = cols {
        twice.dedup();
        work.double = twice.iter().filter(|p| (x0..x1).contains(&p.1)).count() as u64;
    }
    Ok((runs, work, cut))
}

/// The pixels a drawing may touch beyond its points on each side: rounding, snapping and stroke
/// adjustment ([`reach_rows`], [`Reach`]).
const WIDEN: i32 = 2;

/// The device rows `[y0, y1)` outside which a drawing of `path` paints nothing (the prepared page's
/// box of a drawing): the rows of its points (a curve lies in the hull of its control points) or of
/// its lone point, widened on each side by `reach` pixels (a stroke's) and by [`WIDEN`] more for
/// rounding, snapping and stroke adjustment. `None` for a path with no point or beyond the fixed
/// range, or a `reach` not finite: such a drawing has no box.
pub fn reach_rows(path: &Path, reach: f64) -> Option<(i32, i32)> {
    reach_axis(path, reach, |p| p.1)
}

/// The device columns `[x0, x1)` outside which a drawing of `path` paints nothing:
/// [`reach_rows`] on the column side (the columns of its points or of its lone point, widened on
/// each side by `reach` and 2 pixels); `None` where [`reach_rows`] is.
pub fn reach_cols(path: &Path, reach: f64) -> Option<(i32, i32)> {
    reach_axis(path, reach, |p| p.0)
}

/// [`reach_rows`] and [`reach_cols`] on the axis `axis` of a point.
fn reach_axis(path: &Path, reach: f64, axis: fn((f64, f64)) -> f64) -> Option<(i32, i32)> {
    if path.beyond_fixed() || !reach.is_finite() || reach < 0.0 {
        return None;
    }
    let mut vs = path
        .subpaths
        .iter()
        .flat_map(|sub| {
            std::iter::once(axis(sub.start)).chain(sub.items.iter().flat_map(|item| match *item {
                Item::Line(p) => [axis(p), axis(p), axis(p)],
                Item::Curve(a, b, c) => [axis(a), axis(b), axis(c)],
            }))
        })
        .chain(path.lone_point().map(axis));
    let first = vs.next()?;
    let (lo, hi) = vs.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let pad = reach + f64::from(WIDEN);
    let (v0, v1) = ((lo - pad).floor(), (hi + pad).floor() + 1.0);
    (v0.is_finite() && v1.is_finite()).then_some((v0 as i32, v1 as i32))
}

/// Whether the uncut [`fill`] of `path` holds a span, for a fill whose row call with the window
/// `rows` ([`fill_rows`]) built none. The range rows outside the window are searched from the
/// range's top row down in rounds of 64 rows, doubled up to a work block ([`next_rows`]); each
/// round is built as a window of its rows (each row equals the uncut fill's row, through the clip),
/// and the search stops at the first round with a span. Its start does not depend on the window, so
/// a window that misses the range gives the same rounds and work. The work: the edges of the
/// outline once as `edges` and again in `records` for each later round, which reads them all,
/// beside the rounds' records; memory as a maximum. `within`: only these rows are searched (a clip
/// built a block of rows at a time).
pub fn fill_search(
    path: &Path,
    fill: &Fill<'_>,
    rows: Rows,
    within: Rows,
) -> Result<(bool, Work), Error> {
    search(path, fill, (rows, within), &mut |runs| {
        runs.is_empty().then_some(0)
    })
}

/// An estimate of the bytes of `path`.
pub fn path_memory(path: &Path) -> u64 {
    let items = (path.items as u64).saturating_mul(size_of::<crate::path::Item>() as u64);
    let own = size_of::<crate::path::Subpath>() as u64;
    items.saturating_add((path.subpaths.len() as u64).saturating_mul(own))
}

/// The pixels of the uncut [`fill`] of `path` in the rows `within` (`None`: in all of them) given
/// to `seen` a round at a time, built and counted as those of [`fill_search`]. `seen` answers
/// with the work of its own on them, which counts as records: the walk ends with an error once
/// its rounds and what `seen` made of them take more than the limit of work.
pub fn fill_walk(
    path: &Path,
    fill: &Fill<'_>,
    within: Rows,
    seen: &mut dyn FnMut(&Runs) -> u64,
) -> Result<Work, Error> {
    let (_, work) = search(path, fill, (None, within), &mut |runs| Some(seen(runs)))?;
    Ok(work)
}

/// The rounds of [`fill_search`] outside the first rows and inside the second ones, each given to
/// `seen`; the first one it answers `None` ends the search, and the answer is `true`. Otherwise it
/// answers with its own work.
fn search(
    path: &Path,
    fill: &Fill<'_>,
    rows: (Rows, Rows),
    seen: &mut dyn FnMut(&Runs) -> Option<u64>,
) -> Result<(bool, Work), Error> {
    let method = if path.subpaths_len() <= 50 {
        Method::Exact
    } else {
        Method::Bisect
    };
    let plan = plan(path, method, fill.flatness, fill.frame, fill.limits);
    if !plan
        .source
        .is_some_and(|source| reaches(&source, fill.clip))
    {
        return Ok((false, Work::default()));
    }
    let need = plan_need(path, &plan, fill)?;
    let outline = written(path, &plan, method, fill)?;
    let rect = if fill.variant == Variant::Transparent {
        rectangle(&outline)
    } else {
        None
    };
    let paint = if fill.variant == Variant::Transparent
        || (path.is_curved() && flatten::clamped(fill.flatness) < 1.0)
    {
        Paint::Rows
    } else {
        Paint::Chains
    };
    let (found, mut work) = search_outline(&outline, rect.as_ref(), fill, paint, rows, seen)?;
    // A search's need is unread today (no shortcut replays a search); kept so it never reads as
    // 0, below the least room.
    work.need = work.need.max(need);
    Ok((found, work))
}

/// The points of `path` under the coverage of `fill`.
fn written(path: &Path, plan: &Plan, method: Method, fill: &Fill<'_>) -> Result<Outline, Error> {
    let mut outline = write(path, plan, method, fill.flatness, fill.frame)?;
    if fill.coverage == Coverage::Touched {
        outline.touch();
    }
    Ok(outline)
}

/// The plan's comparisons with the limits of `fill` (the edges of [`Plan::check`], the points as
/// work, the plan's memory) and their need.
fn plan_need(path: &Path, plan: &Plan, fill: &Fill<'_>) -> Result<Need, Error> {
    let mut need = Need::default();
    plan.check()?;
    check_need("work", plan.points, fill.limits.work, &mut need.work)?;
    check_need(
        "memory",
        plan.memory(path.subpaths_len()),
        fill.limits.memory,
        &mut need.memory,
    )?;
    Ok(need)
}

/// [`fill_search`] of the outline `o` (`rect`: its rectangle under transparency) painted by
/// `paint`, outside the first rows and inside the second ones.
pub(crate) fn search_outline(
    o: &Outline,
    rect: Option<&FBox>,
    fill: &Fill<'_>,
    paint: Paint,
    (rows, within): (Rows, Rows),
    seen: &mut dyn FnMut(&Runs) -> Option<u64>,
) -> Result<(bool, Work), Error> {
    // One for all rounds: a chain that several of them cut is walked to its ends once.
    let mut closing = Closing::default();
    let mut round = |window: (i32, i32)| match rect {
        Some(r) => rect_pixels(o, r, fill, Some(window)),
        None => pixels_keep(o, fill, paint, None, (Some(window), &mut closing), true),
    };
    // An empty window builds no row and gives the range; its work is not counted, its
    // comparisons' need is.
    let (_, probe_work, probe) = round((i32::MIN, i32::MIN))?;
    let mut total = Work {
        touched: probe_work.touched,
        need: probe_work.need,
        ..Work::default()
    };
    let Some((b, end)) = probe.rows else {
        return Ok((false, total));
    };
    let (b, end) = within.map_or((b, end), |(a, z)| (b.max(a), end.min(z)));
    if within.is_some() && b >= end {
        // The outline was made for these rows all the same.
        total.edges = probe_work.edges;
    }
    let (b, end) = (i64::from(b), i64::from(end));
    let (s0, s1) = rows.map_or((b, b), |(a, z)| {
        (i64::from(a).max(b), i64::from(z).min(end))
    });
    let (mut lo, mut m) = (b, 64i64);
    while lo < end {
        if s0 < s1 && (s0..s1).contains(&lo) {
            lo = s1;
            continue;
        }
        let stop = if s0 < s1 && lo < s0 { s0 } else { end };
        let hi = lo.saturating_add(m).min(stop);
        let (runs, work, _) = round((lo as i32, hi as i32))?;
        // Each round reads all edges: those of the later ones are records.
        if total.edges == 0 {
            total.edges = work.edges;
        } else {
            total.records = total.records.saturating_add(work.edges as u64);
        }
        total.records = total.records.saturating_add(work.records);
        total.memory = total.memory.max(work.memory);
        total.need = total.need.max(work.need);
        let Some(own) = seen(&runs) else {
            return Ok((true, total));
        };
        total.records = total.records.saturating_add(own);
        // The rounds of a tall path and `seen` on each: every one alone is within the limit.
        let spent = total.total();
        check_need("work", spent, fill.limits.work, &mut total.need.work)?;
        let bytes = work.memory.saturating_sub(o.memory());
        m = next_rows(m, bytes, hi - lo, BLOCK_BYTES);
        lo = hi;
    }
    Ok((false, total))
}

/// The pixels of double painting ([`fill_twice`]): `(row, column)`.
pub type Twice = Vec<(i32, i32)>;

/// [`fill`] and the pixels that the per-row variant paints more than once: `(row, column)` once for
/// each extra hit of a row segment (a triple one — two entries), in ascending order, only inside
/// the clip. Outside the per-row variant the list is empty. The pixels and the work are as in
/// [`fill`]; the list memory is no more than the number of row segments.
///
pub fn fill_twice(path: &Path, fill: &Fill<'_>) -> Result<(Runs, Work, Twice), Error> {
    fill_twice_rows(path, fill, None).map(|(runs, work, twice, _)| (runs, work, twice))
}

/// [`fill_twice`] building only the rows of the window `rows` ([`fill_rows`]): the list holds
/// the pixels of the built rows.
pub fn fill_twice_rows(
    path: &Path,
    fill: &Fill<'_>,
    rows: Rows,
) -> Result<(Runs, Work, Twice, RowCut), Error> {
    let mut twice = Vec::new();
    let (runs, work, cut) = fill_keep(path, fill, Some(&mut twice), rows, None)?;
    Ok((runs, work, twice, cut))
}

/// [`fill`]; `keep` — where to hand the pixels of the double painting ([`fill_twice`]); `rows` —
/// the window ([`fill_rows`]); `whole` — the facts the choices read in place of the path's own
/// ([`fill_common`]).
fn fill_keep(
    path: &Path,
    fill: &Fill<'_>,
    keep: Option<&mut Vec<(i32, i32)>>,
    rows: Rows,
    whole: Option<Whole>,
) -> Result<(Runs, Work, RowCut), Error> {
    let subpaths = whole.map_or(path.subpaths_len(), |whole| whole.subpaths);
    let method = if subpaths <= 50 {
        Method::Exact
    } else {
        Method::Bisect
    };
    let plan = plan(path, method, fill.flatness, fill.frame, fill.limits);
    // §4.2 item 2 — before the edge limit, point recording and flattening: a path that does not
    // touch the clip is not worth the work and gives no refusal.
    if !plan
        .source
        .is_some_and(|source| reaches(&source, fill.clip))
    {
        return Ok((Runs::default(), Work::default(), RowCut::default()));
    }
    let need = plan_need(path, &plan, fill)?;
    let outline = written(path, &plan, method, fill)?;
    let with_plan = |(runs, mut work, cut): (Runs, Work, RowCut)| {
        work.need = work.need.max(need);
        (runs, work, cut)
    };
    if fill.variant == Variant::Transparent
        && whole.is_none_or(|whole| whole.subpaths == 1)
        && let Some(rect) = rectangle(&outline)
    {
        return rect_pixels(&outline, &rect, fill, rows).map(with_plan);
    }
    let paint = if fill.variant == Variant::Transparent
        || (path.is_curved() && flatten::clamped(fill.flatness) < 1.0)
    {
        Paint::Rows
    } else {
        Paint::Chains
    };
    let flat = whole.is_none_or(|whole| whole.flat());
    let closing = &mut Closing::default();
    pixels_keep(&outline, fill, paint, keep, (rows, closing), flat).map(with_plan)
}

/// A path under transparency is a rectangle: one subpath of four points with sides along the axes
/// and a non-zero area (repeated points are skipped); its bounding box in `fixed`.
///
fn rectangle(o: &Outline) -> Option<FBox> {
    if o.ends.len() != 1 {
        return None;
    }
    let mut pts: Vec<FPoint> = Vec::with_capacity(5);
    for &p in &o.points {
        let p = wide(p);
        if pts.last() != Some(&p) {
            if pts.len() == 5 {
                return None;
            }
            pts.push(p);
        }
    }
    if pts.len() == 5 && pts.first() == pts.last() {
        pts.pop();
    }
    let [a, b, c, d] = pts[..] else {
        return None;
    };
    // The sides alternate vertical and horizontal (or the reverse), with no zero ones.
    let side = |a: FPoint, b: FPoint| match (a.0 == b.0, a.1 == b.1) {
        (true, false) => Some(0),
        (false, true) => Some(1),
        _ => None,
    };
    let first = side(a, b)?;
    for (i, (p, q)) in [(b, c), (c, d), (d, a)].into_iter().enumerate() {
        if side(p, q)? != (first + i + 1) % 2 {
            return None;
        }
    }
    let (xs, ys) = (pts.iter().map(|p| p.0), pts.iter().map(|p| p.1));
    Some(FBox {
        x0: xs.clone().min()?,
        y0: ys.clone().min()?,
        x1: xs.max()?,
        y1: ys.max()?,
    })
}

/// Pixels of a rectangle under transparency: 'any part' — [⌊x₀⌋, ⌈x₁⌉) × [⌊y₀⌋, ⌈y₁⌉); by centre —
/// the centre in [x₀, x₁) × [y₀, y₁). Rows are built only inside the outer clip box and the window
/// `rows`, memory — under the `memory` limit before allocation.
///
fn rect_pixels(
    o: &Outline,
    r: &FBox,
    fill: &Fill<'_>,
    rows: Rows,
) -> Result<(Runs, Work, RowCut), Error> {
    let (x0, y0, x1, y1) = match fill.coverage {
        Coverage::AnyPart | Coverage::Touched => (
            r.x0.div_euclid(256),
            r.y0.div_euclid(256),
            ceil256(r.x1),
            ceil256(r.y1),
        ),
        Coverage::Center => (
            ceil256(r.x0 - 128),
            ceil256(r.y0 - 128),
            ceil256(r.x1 - 128),
            ceil256(r.y1 - 128),
        ),
    };
    let outer = fill.clip.outer();
    let rect = PixelRect {
        x0: x0.max(i64::from(outer.x0)).min(i64::from(outer.x1)) as i32,
        y0: y0.max(i64::from(outer.y0)).min(i64::from(outer.y1)) as i32,
        x1: x1.min(i64::from(outer.x1)).max(i64::from(outer.x0)) as i32,
        y1: y1.min(i64::from(outer.y1)).max(i64::from(outer.y0)) as i32,
    };
    let mut work = Work {
        edges: o.edges(),
        records: 0,
        memory: o.memory(),
        double: 0,
        touched: o.touched,
        need: Need::default(),
    };
    if rect.is_empty() {
        return Ok((Runs::default(), work, RowCut::default()));
    }
    let cut = RowCut::of(i64::from(rect.y0), i64::from(rect.y1), rows);
    let rect = match rows {
        Some((a, z)) => PixelRect {
            y0: rect.y0.max(a),
            y1: rect.y1.min(z),
            ..rect
        },
        None => rect,
    };
    if rect.is_empty() {
        return Ok((Runs::default(), work, cut));
    }
    // A set row is a start (4 bytes) and a span (8 bytes).
    let rows = u64::from(rect.y1.abs_diff(rect.y0));
    let need = work
        .memory
        .saturating_add(rows.saturating_add(1).saturating_mul(12));
    check_need("memory", need, fill.limits.memory, &mut work.need.memory)?;
    if !matches!(fill.clip, Area::Rect(_)) {
        // The clip is searched in each row, also where it has no pixel.
        work.records = rows;
        let used = work.total();
        check_need("work", used, fill.limits.work, &mut work.need.work)?;
    }
    let built = Runs::from_rect(&rect);
    let (runs, price) = fill.clip.cut_paid(&built);
    work.records = work.records.saturating_add(price);
    work.memory = work
        .memory
        .saturating_add(built.memory())
        .saturating_add(runs.memory());
    Ok((runs, work, cut))
}

/// The painting variant (§4.1, §4.6).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Paint {
    /// Each row — with its own spans.
    Rows,
    /// Chains of rows, inner rows — as trapezoids.
    Chains,
}

/// Pixels of the flattened path inside the clip `fill.clip`.
#[cfg(test)]
pub(crate) fn pixels(o: &Outline, fill: &Fill<'_>, paint: Paint) -> Result<(Runs, Work), Error> {
    let window = (None, &mut Closing::default());
    pixels_keep(o, fill, paint, None, window, true).map(|(runs, work, _)| (runs, work))
}

/// The bytes of records, spans and rows that a round of rows walked past the window may take:
/// what is held there does not grow with the resolution.
const BLOCK_BYTES: u64 = 1 << 20;
/// The rows a round may take whatever their bytes.
const BLOCK_ROWS: i64 = 256;

/// How the chains that a window cuts are walked to their ends ([`rounds`]), and the last of them:
/// one value for the calls over other rows of the same fill.
#[derive(Clone, Debug)]
pub(crate) struct Closing {
    /// The bytes of a round, [`BLOCK_BYTES`].
    block: u64,
    /// The last chain painted: the rows of it that a later call asks for are painted from its ends,
    /// without a walk.
    chain: Option<Chain<Span>>,
    /// The same of the centre rule, whose groups are its chains.
    group: Option<Chain<CenterSpan>>,
}

impl Default for Closing {
    fn default() -> Closing {
        Closing {
            block: BLOCK_BYTES,
            chain: None,
            group: None,
        }
    }
}

/// A whole chain (§4.6; a group of §20.7) by what its painting reads: its first and last row, the
/// spans of the first two and the last two rows, the same number in each.
#[derive(Clone, Debug)]
struct Chain<S> {
    top: i64,
    bottom: i64,
    ends: [Vec<S>; 4],
}

impl<S: Copy> Chain<S> {
    /// The chain of the rows `top` to `bottom` with a copy of its end rows.
    fn copy((top, bottom): (i64, i64), rows: [&[S]; 4]) -> Result<Chain<S>, Error> {
        let mut ends = [const { Vec::new() }; 4];
        for (own, row) in ends.iter_mut().zip(rows) {
            reserve(own, row.len())?;
            own.extend_from_slice(row);
        }
        Ok(Chain { top, bottom, ends })
    }

    fn memory(&self) -> u64 {
        let spans: usize = self.ends.iter().map(Vec::len).sum();
        (spans * size_of::<S>()) as u64
    }

    fn holds(&self, row: i64) -> bool {
        (self.top..=self.bottom).contains(&row)
    }
}

/// The rows of a window beside a chain known whole ([`Closing`]).
struct Rest {
    /// The rows to build.
    rows: (i64, i64),
    /// The chain lies above them, below them: no chain of theirs goes on there.
    above: bool,
    below: bool,
}

impl Rest {
    fn of<S: Copy>(chain: Option<&Chain<S>>, (w0, w1): (i64, i64)) -> Rest {
        let above = chain.is_some_and(|chain| chain.holds(w0));
        let below = !above && chain.is_some_and(|chain| chain.holds(w1 - 1));
        let rows = match chain {
            Some(chain) if above => ((chain.bottom + 1).min(w1), w1),
            Some(chain) if below => (w0, chain.top),
            _ => (w0, w1),
        };
        Rest { rows, above, below }
    }
}

/// The rows of the round after one of `m` rows, `rows` of them built in `bytes`: twice as many, up
/// to the greater of [`BLOCK_ROWS`] and the rows of that density that `block` bytes hold.
fn next_rows(m: i64, bytes: u64, rows: i64, block: u64) -> i64 {
    let per_row = (bytes / rows.max(1) as u64).max(1);
    let most = i64::try_from(block / per_row).unwrap_or(i64::MAX);
    m.saturating_mul(2).min(most.max(BLOCK_ROWS))
}

/// The rows of the block of a clip or a region after one of `rows` rows that took `bytes`: those of
/// that density that [`BLOCK_BYTES`] hold, at least [`BLOCK_ROWS`].
///
pub fn block_rows(bytes: u64, rows: i32) -> i32 {
    let per_row = (bytes / u64::from(rows.max(1).unsigned_abs())).max(1);
    i32::try_from(BLOCK_BYTES / per_row)
        .unwrap_or(i32::MAX)
        .max(FIRST_BLOCK)
}

/// The rows of the first block of a clip or a region, and the least of the later ones.
pub const FIRST_BLOCK: i32 = BLOCK_ROWS as i32;

/// Walks the rows from `edge` away from the window to `stop` in rounds of 64 rows, doubled up to a
/// work block of `block` bytes ([`next_rows`]). `round` builds the rows it is given, keeps what it
/// needs of them and tells whether the chain runs through them all; the first one it does not run
/// through is the last round. One round lives at a time, so `work.memory` grows by the largest.
/// `jump` is asked before each round of `m` rows where the rows that the chain surely runs through
/// end, seen from the edge ([`straight`]).
fn rounds(
    (mut edge, stop): (i64, i64),
    block: u64,
    work: &mut Work,
    mut jump: impl FnMut(i64, i64, &mut Work) -> Result<i64, Error>,
    mut round: impl FnMut((i64, i64), &mut Work) -> Result<bool, Error>,
) -> Result<(), Error> {
    let base = work.memory;
    let (mut peak, mut m) = (base, 64i64);
    while edge != stop {
        work.memory = base;
        edge = jump(edge, m, work)?;
        peak = peak.max(work.memory);
        if edge == stop {
            break;
        }
        let next = if stop < edge {
            edge.saturating_sub(m).max(stop)
        } else {
            edge.saturating_add(m).min(stop)
        };
        let (lo, hi) = (edge.min(next), edge.max(next));
        work.memory = base;
        let through = round((lo, hi), work)?;
        peak = peak.max(work.memory);
        if !through {
            break;
        }
        m = next_rows(m, work.memory.saturating_sub(base), hi - lo, block);
        edge = next;
    }
    work.memory = peak;
    Ok(())
}

/// [`pixels`]; `keep` — pixels of the double painting ([`fill_twice`]); `rows` — the window
/// ([`fill_rows`]), `closing` — how its chains are closed; `flat` — a path of zero height is drawn
/// as one ([`Whole`]).
pub(crate) fn pixels_keep(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    keep: Option<&mut Vec<(i32, i32)>>,
    (rows, closing): (Rows, &mut Closing),
    flat: bool,
) -> Result<(Runs, Work, RowCut), Error> {
    let mut work = Work {
        edges: o.edges(),
        records: 0,
        memory: o.memory(),
        double: 0,
        touched: o.touched,
        need: Need::default(),
    };
    // An edge number is 32 bits; the limit lets through no more than 2³² − 1 edges.
    check("edges", o.edges() as u64, u64::from(u32::MAX))?;
    let mut cut = RowCut::default();
    let window = (rows, &mut cut, closing);
    let runs = match fill.coverage {
        Coverage::AnyPart | Coverage::Touched => {
            any_part(o, fill, paint, &mut work, keep, window, flat)?
        }
        Coverage::Center => center(o, fill, paint, &mut work, window)?,
    };
    let (runs, price) = fill.clip.cut_paid(&runs);
    work.records = work.records.saturating_add(price);
    work.memory = work.memory.saturating_add(runs.memory());
    Ok((runs, work, cut))
}

/// The outer clip box in `fixed`.
fn fixed_box(rect: &PixelRect) -> FBox {
    FBox {
        x0: i64::from(rect.x0) * 256,
        y0: i64::from(rect.y0) * 256,
        x1: i64::from(rect.x1) * 256,
        y1: i64::from(rect.y1) * 256,
    }
}

/// §4.2 item 2: the box of the source path `source` intersects the outer clip box by at least
/// 'minus one pixel' (a half-pixel margin on each side); otherwise nothing is drawn. A box inside
/// the inner clip box always intersects it.
pub(crate) fn reaches(source: &FBox, clip: &Area) -> bool {
    let clip = fixed_box(&clip.outer());
    let (x0, x1) = (source.x0.max(clip.x0), source.x1.min(clip.x1));
    let (y0, y1) = (source.y0.max(clip.y0), source.y1.min(clip.y1));
    x0 - 128 < x1 + 128 && y0 - 128 < y1 + 128
}

/// ⌈v/256⌉.
fn ceil256(v: i64) -> i64 {
    -(-v).div_euclid(256)
}

/// A row span [L, R] in `fixed` paints the columns ⌊L/256⌋ … ⌈R/256⌉ − 1 (§4.6).
fn columns(l: i32, r: i32) -> (i64, i64) {
    (i64::from(l).div_euclid(256), ceil256(i64::from(r)))
}

/// The rows of the fill range [b, end) (§4.2).
#[derive(Clone, Copy, Debug)]
struct Range {
    b: i64,
    end: i64,
}

impl Range {
    fn contains(&self, row: i32) -> bool {
        (self.b..self.end).contains(&i64::from(row))
    }
}

/// A row record (§4.3): L ≤ R in `fixed`, the direction (+1 down, −1 up, 0 none), the numbers of
/// the edges that gave L and R.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Rec {
    row: i32,
    l: i32,
    r: i32,
    nl: u32,
    nr: u32,
    dir: i8,
}

/// A row span after the fill rule and merging (§4.5).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Span {
    row: i32,
    l: i32,
    r: i32,
    nl: u32,
    nr: u32,
}

fn any_part(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    work: &mut Work,
    keep: Option<&mut Vec<(i32, i32)>>,
    (rows, cut, closing): (Rows, &mut RowCut, &mut Closing),
    flat: bool,
) -> Result<Runs, Error> {
    let (Some(bounds), Some(source)) = (o.bounds(), o.source) else {
        return Ok(Runs::default());
    };
    let clip = fixed_box(&fill.clip.outer());
    if flat && bounds.y0 == bounds.y1 {
        return zero_height(o, &bounds, &clip, work, (rows, cut));
    }
    // §4.2 item 2: the box of the source path inside the inner clip box — the clip does not affect
    // the range; otherwise the intersection with the outer box.
    let inner = fill.clip.inner().map(|rect| fixed_box(&rect));
    let inside = inner.is_some_and(|r| {
        source.x0 >= r.x0 && source.x1 <= r.x1 && source.y0 >= r.y0 && source.y1 <= r.y1
    });
    let (top, bottom) = if inside {
        (bounds.y0, bounds.y1)
    } else {
        if !reaches(&source, fill.clip) {
            return Ok(Runs::default());
        }
        (bounds.y0.max(clip.y0), bounds.y1.min(clip.y1))
    };
    // §4.2 item 3.
    let b = top.div_euclid(256);
    let n = bottom.div_euclid(256) + 1 - b;
    if n <= 0 {
        return Ok(Runs::default());
    }
    let range = Range { b, end: b + n };
    // The window W filters rows; the range stays uncut.
    *cut = RowCut::of(range.b, range.end, rows);
    let (w0, w1) = held(&range, rows);
    if w0 >= w1 {
        return Ok(Runs::default());
    }
    let known = closing.chain.take().filter(|_| paint == Paint::Chains);
    if let Some(known) = &known {
        work.memory = work.memory.saturating_add(known.memory());
    }
    let window = (w0, w1);
    let Rest {
        rows: (w0, w1),
        above,
        below,
    } = Rest::of(known.as_ref(), window);
    if let Some(known) = known.as_ref().filter(|_| above || below) {
        let rows = (window.1 - window.0) - (w1 - w0);
        painted_rows(known, rows, (4, 2 * (PER_RECORD + 8)), fill, work)?;
    }
    let mut spans = Vec::new();
    if w0 < w1 {
        spans = row_spans(o, fill, &range, (w0, w1), work)?;
    }
    if paint == Paint::Chains && w0 < w1 {
        // The chains that W cuts are closed by rows above and below it ('The raster rule', item 3):
        // of those rows only the two at each end of a chain are read, and kept. One side's rows
        // live at a time.
        let base = work.memory;
        let up = (w0, if above { w0 } else { range.b });
        let up = chain_end(o, fill, &range, row_of(&spans, w0), up, closing.block, work)?;
        let peak = std::mem::replace(&mut work.memory, base);
        let down = (w1, if below { w1 } else { range.end });
        let head = row_of(&spans, w1 - 1);
        let down = chain_end(o, fill, &range, head, down, closing.block, work)?;
        work.memory = work.memory.max(peak);
        let ends = up.len() + down.len();
        if ends > 0 {
            reserve(&mut spans, ends)?;
            work.memory = work
                .memory
                .saturating_add((ends * size_of::<Span>()) as u64);
            spans.splice(0..0, up);
            spans.extend(down);
        }
    }
    let mut out = Builder::new(window.0 as i32);
    match paint {
        Paint::Rows => {
            // The row spans after merging (§4.5) do not overlap: neighbours share at most one
            // column, so `twice` is no longer than the number of spans.
            let mut twice = Vec::new();
            paint_rows(&spans, &mut out, &mut twice);
            let cut = fill.clip.cut(&Runs::from_pixels(&mut twice));
            work.double = cut.count();
            // gs mode: `twice` is already ascending (`from_pixels`), with repeats; the pixels
            // inside the clip remain. The spans of the row `cut` are ascending too: a merge pass,
            // linear.
            if let Some(keep) = keep {
                let (mut row, mut spans, mut j) = (None, &[][..], 0);
                for &(r, c) in &twice {
                    let (Ok(r), Ok(c)) = (i32::try_from(r), i32::try_from(c)) else {
                        continue;
                    };
                    if row != Some(r) {
                        (row, spans, j) = (Some(r), cut.row(r), 0);
                    }
                    while spans.get(j).is_some_and(|&[_, b]| b <= c) {
                        j += 1;
                    }
                    if spans.get(j).is_some_and(|&[a, _]| a <= c) {
                        keep.push((r, c));
                    }
                }
            }
        }
        Paint::Chains => {
            let mut buf = Vec::new();
            if let Some(known) = known.as_ref().filter(|_| above) {
                paint_chain(&Ends::of(known), &mut buf, &mut out, window);
            }
            let last = paint_chains(&spans, &mut out, (w0, w1))?;
            if let Some(known) = known.as_ref().filter(|_| below) {
                paint_chain(&Ends::of(known), &mut buf, &mut out, window);
            }
            closing.chain = last.or(known);
        }
    }
    Ok(out.finish())
}

/// The bytes that a record of [`row_spans`] takes with its span and its row.
const PER_RECORD: u64 = (size_of::<Rec>() + size_of::<Span>() + size_of::<&[Span]>()) as u64;

/// Charges `rows` rows painted from the chain `known` as walked ones, two records a span, `row`
/// bytes each and `span` more a span: the caller sizes its next rows, which are walked, by it.
fn painted_rows<S: Copy>(
    known: &Chain<S>,
    rows: i64,
    (row, span): (u64, u64),
    fill: &Fill<'_>,
    work: &mut Work,
) -> Result<(), Error> {
    let spans = known.ends.first().map_or(0, Vec::len) as u64;
    let rows = rows.unsigned_abs();
    let records = rows.saturating_mul(2).saturating_mul(spans);
    work.records = work.records.saturating_add(records);
    let most = fill.limits.records.min(u64::from(u32::MAX));
    check("records", work.records, most)?;
    check_need("work", work.total(), fill.limits.work, &mut work.need.work)?;
    let bytes = row.saturating_add(spans.saturating_mul(span));
    let bytes = bytes.saturating_mul(rows);
    let memory = work.memory.saturating_add(bytes);
    check_need("memory", memory, fill.limits.memory, &mut work.need.memory)?;
    work.memory = memory;
    Ok(())
}

/// The rows of the range that the window `rows` holds, [w0, w1); the whole range without one.
fn held(range: &Range, rows: Rows) -> (i64, i64) {
    match rows {
        Some((a, z)) => (
            i64::from(a).max(range.b),
            i64::from(z).min(range.end).max(range.b),
        ),
        None => (range.b, range.end),
    }
}

/// The spans of the rows [lo, hi) of the range (§4.3–§4.5): the walk of every edge writes records
/// only in these rows; records and memory are charged to `work` before allocation (R11).
fn row_spans(
    o: &Outline,
    fill: &Fill<'_>,
    range: &Range,
    (lo, hi): (i64, i64),
    work: &mut Work,
) -> Result<Vec<Span>, Error> {
    let (records, mut spans) = row_records(o, fill, range, (lo, hi), work)?;
    apply_rule(&records, fill.rule, &mut spans);
    Ok(spans)
}

/// Records of rows with their spans, or the room for them.
type RowRecords = (Vec<Rec>, Vec<Span>);
/// What [`straight`] finds.
type Straight = (i64, [Vec<Span>; 2]);

/// The records of [`row_spans`] in their order, and the empty room for the spans.
fn row_records(
    o: &Outline,
    fill: &Fill<'_>,
    range: &Range,
    (lo, hi): (i64, i64),
    work: &mut Work,
) -> Result<RowRecords, Error> {
    // R11: records — before building; a record is a 32-bit index.
    let need = count_records(o, range, (lo, hi));
    let total = work.records.saturating_add(need);
    work.records = total;
    check(
        "records",
        total,
        fill.limits.records.min(u64::from(u32::MAX)),
    )?;
    check_need("work", work.total(), fill.limits.work, &mut work.need.work)?;
    // Records, spans, chain rows and the result: the result has no more spans than records.
    let per_record = PER_RECORD;
    let output = need
        .saturating_mul(8)
        .saturating_add(((hi - lo) as u64).saturating_mul(4));
    check_need(
        "memory",
        work.memory
            .saturating_add(need.saturating_mul(per_record))
            .saturating_add(output),
        fill.limits.memory,
        &mut work.need.memory,
    )?;
    let mut records = Vec::new();
    reserve(&mut records, need as usize)?;
    let mut spans = Vec::new();
    reserve(&mut spans, need as usize)?;
    work.memory = work.memory.saturating_add(need.saturating_mul(per_record));
    walk(o, range, (lo, hi), &mut records);
    order(&mut records, &mut spans, (lo, hi))?;
    Ok((records, spans))
}

/// The gap in `fixed` between two edges in a row past which rounding does not make them meet in a
/// row between two such rows ([`straight`]).
const APART: i64 = 8;

/// The rows from `edge` up (`up`) or down that hold no vertex of the path, up to `stop`: the last
/// of them, exclusive.
///
/// In such rows every edge that meets one crosses them all, with one record a row, whose L and R
/// are linear in the row but for a rounding by less than one unit.
fn free_rows(o: &Outline, (edge, stop): (i64, i64), up: bool) -> i64 {
    let mut free = stop;
    for sub in o.subpaths() {
        for &p in sub {
            let y = wide(p).1;
            // A vertex on the edge of two rows counts to both.
            let (above, below) = ((y - 1).div_euclid(256), y.div_euclid(256));
            if up && above < edge {
                free = free.max(below.min(edge - 1) + 1);
            } else if !up && below >= edge {
                free = free.min(above.max(edge));
            }
        }
    }
    free
}

/// The end of the rows from `edge` on that the chain of the row `head` surely runs through, and
/// the spans of the last of them and of the one before it; `None` where fewer than `least` rows
/// are sure. It is so for rows without a vertex ([`free_rows`]) where the edges come in one order
/// in the first row and in the last, apart from one another in both: the gap of two edges is
/// linear, so they stay in that order and apart in every row between, and the fill rule reads
/// nothing else.
fn straight(
    o: &Outline,
    fill: &Fill<'_>,
    range: &Range,
    head: &[Span],
    ((edge, stop), least): ((i64, i64), i64),
    work: &mut Work,
) -> Result<Option<Straight>, Error> {
    let up = stop < edge;
    let free = free_rows(o, (edge, stop), up);
    if (free - edge).abs() < least.max(3) {
        return Ok(None);
    }
    // The row `at` and its spans, where its records are apart.
    let mut row = |at: i64| -> Result<Option<RowRecords>, Error> {
        let (records, mut spans) = row_records(o, fill, range, (at, at + 1), work)?;
        let apart = (records.windows(2))
            .all(|pair| matches!(pair, [a, b] if i64::from(b.l) - i64::from(a.r) >= APART));
        apply_rule(&records, fill.rule, &mut spans);
        Ok((apart && same_chain(head, &spans)).then_some((records, spans)))
    };
    let (first, last, before) = match up {
        true => (edge - 1, free, free + 1),
        false => (edge, free - 1, free - 2),
    };
    let (Some((near, _)), Some((far, last)), Some((_, before))) =
        (row(first)?, row(last)?, row(before)?)
    else {
        return Ok(None);
    };
    let edges = |rec: &Rec| (rec.nl, rec.dir);
    let same = near.iter().map(edges).eq(far.iter().map(edges));
    Ok(same.then_some((free, [last, before])))
}

/// Puts the records in the order the fill rule reads them (§4.5): by row, then L, R, the number of
/// the edge of L with the direction, the number of the edge of R. The walk writes no record
/// without a direction, so records equal in the whole key are equal in every field, and any way
/// to the order gives one sequence.
fn order(records: &mut [Rec], spans: &mut Vec<Span>, rows: (i64, i64)) -> Result<(), Error> {
    if !by_rows(records, spans, rows)? {
        records.sort_unstable_by_key(|r| {
            (
                r.row,
                r.l,
                r.r,
                2 * u64::from(r.nl) + u64::from(r.dir < 0),
                r.nr,
            )
        });
    }
    Ok(())
}

/// [`by_rows`] takes a list of at least so many records: a shorter one is sorted in the time the
/// table of rows costs (the four thresholds are measured).
const BY_ROWS_RECORDS: usize = 48;
/// [`by_rows`] takes a list of at least so many rows: over two rows the distribution gains nothing.
const BY_ROWS_ROWS: usize = 3;
/// [`by_rows`] takes a list with at most so many rows a record: the table is read whole.
const BY_ROWS_SPARSE: usize = 2;
/// [`by_rows`] takes a list whose fullest row holds at most this part of the records: past it the
/// comparing in that row is nearly all there was.
const BY_ROWS_SHARE: usize = 2;

/// [`order`] by distribution: the records are counted by row in [lo, hi) and moved to the places
/// of their rows, so only the records of one row are compared. `false` — the list is untouched: by
/// its shape it gains nothing.
///
/// Nothing is charged for it (R11). The table takes 4 bytes a row: they are in the `output` of
/// [`row_spans`], and the result is not built yet. The records move through the room of `spans`,
/// reserved for `need` spans, no fewer than the records, and empty until the fill rule.
fn by_rows(
    records: &mut [Rec],
    spans: &mut Vec<Span>,
    (lo, hi): (i64, i64),
) -> Result<bool, Error> {
    let n = records.len();
    let rows = usize::try_from(hi - lo).unwrap_or(0);
    if n < BY_ROWS_RECORDS || rows < BY_ROWS_ROWS || rows > n.saturating_mul(BY_ROWS_SPARSE) {
        return Ok(false);
    }
    let at = |row: i32| (i64::from(row) - lo) as usize;
    // First the count of each row, then the place of its next record: at most `n`, which the
    // `records` limit keeps in 32 bits. Neighbours of one row are counted together, so that one
    // row with nearly all the records costs little here before the whole sort.
    let mut places: Vec<u32> = Vec::new();
    reserve(&mut places, rows)?;
    places.resize(rows, 0);
    for run in records.chunk_by(|a, b| a.row == b.row) {
        let Some(count) = run.first().and_then(|rec| places.get_mut(at(rec.row))) else {
            return Ok(false);
        };
        *count += run.len() as u32;
    }
    let most = places.iter().max().map_or(0, |&m| m as usize);
    if most > n / BY_ROWS_SHARE {
        return Ok(false);
    }
    let mut start = 0;
    for place in &mut places {
        let count = *place;
        *place = start;
        start += count;
    }
    // The place tells the row, so `row` carries the direction.
    let empty = Span {
        row: 0,
        l: 0,
        r: 0,
        nl: 0,
        nr: 0,
    };
    spans.resize(n, empty);
    for rec in records.iter() {
        if let Some(place) = places.get_mut(at(rec.row)) {
            if let Some(to) = spans.get_mut(*place as usize) {
                *to = Span {
                    row: i32::from(rec.dir),
                    l: rec.l,
                    r: rec.r,
                    nl: rec.nl,
                    nr: rec.nr,
                };
            }
            *place += 1;
        }
    }
    // Every place is now the end of its row's records.
    let mut from = 0;
    for (row, &end) in (lo..).zip(&places) {
        let end = end as usize;
        if let (Some(of_row), Some(moved)) = (records.get_mut(from..end), spans.get(from..end)) {
            for (rec, s) in of_row.iter_mut().zip(moved) {
                *rec = Rec {
                    row: row as i32,
                    l: s.l,
                    r: s.r,
                    nl: s.nl,
                    nr: s.nr,
                    dir: s.row as i8,
                };
            }
            of_row.sort_unstable_by_key(|r| {
                (r.l, r.r, 2 * u64::from(r.nl) + u64::from(r.dir < 0), r.nr)
            });
        }
        from = end;
    }
    spans.clear();
    Ok(true)
}

/// The spans of the row `row` in `spans` (sorted by rows).
fn row_of(spans: &[Span], row: i64) -> &[Span] {
    let a = spans.partition_point(|s| i64::from(s.row) < row);
    let z = spans.partition_point(|s| i64::from(s.row) <= row);
    spans.get(a..z).unwrap_or_default()
}

/// The spans of the last two rows of the chain (§4.6) of the row `head` in the rows `side` walks
/// away from the window ([`rounds`]; none where both are one), in the order of rows: fewer where the chain has fewer
/// rows past the window.
fn chain_end(
    o: &Outline,
    fill: &Fill<'_>,
    range: &Range,
    head: &[Span],
    side: (i64, i64),
    block: u64,
    work: &mut Work,
) -> Result<Vec<Span>, Error> {
    if head.is_empty() {
        return Ok(Vec::new());
    }
    let up = side.1 < side.0;
    let copy = |row: &[Span]| -> Result<Vec<Span>, Error> {
        let mut own = Vec::new();
        reserve(&mut own, row.len())?;
        own.extend_from_slice(row);
        Ok(own)
    };
    // The chain's last row so far and the one before it.
    let ends = std::cell::RefCell::new((Vec::new(), Vec::new()));
    let jump = |edge: i64, m: i64, work: &mut Work| {
        let found = straight(o, fill, range, head, ((edge, side.1), m), work)?;
        Ok(found.map_or(edge, |(edge, [last, before])| {
            ends.replace((last, before));
            edge
        }))
    };
    rounds(side, block, work, jump, |(lo, hi), work| {
        let (far, beside) = &mut *ends.borrow_mut();
        let part = row_spans(o, fill, range, (lo, hi), work)?;
        let mut rows = part.chunk_by(|a, b| a.row == b.row);
        let (mut last, mut before) = (None, None);
        let mut through = true;
        for k in 0..hi - lo {
            let (row, next) = if up {
                (hi - 1 - k, rows.next_back())
            } else {
                (lo + k, rows.next())
            };
            let next = next.filter(|next| {
                next.first().is_some_and(|s| i64::from(s.row) == row) && same_chain(head, next)
            });
            if next.is_none() {
                through = false;
                break;
            }
            (before, last) = (last, next);
        }
        if let Some(last) = last {
            *beside = match before {
                Some(before) => copy(before)?,
                None => std::mem::take(far),
            };
            *far = copy(last)?;
        }
        Ok(through)
    })?;
    let (far, beside) = ends.into_inner();
    let (mut first, second) = if up { (far, beside) } else { (beside, far) };
    reserve(&mut first, second.len())?;
    first.extend(second);
    Ok(first)
}

/// §4.4: the whole flattened path on one y — each subpath paints in the row ⌊y/256⌋ the span
/// [x_min, x_max] of its points, even if y is on a row boundary; nothing outside the window `rows`.
fn zero_height(
    o: &Outline,
    bounds: &FBox,
    clip: &FBox,
    work: &mut Work,
    (rows, cut): (Rows, &mut RowCut),
) -> Result<Runs, Error> {
    let y = bounds.y0;
    if y < clip.y0 || y > clip.y1 || bounds.x1 < clip.x0 || bounds.x0 > clip.x1 {
        return Ok(Runs::default());
    }
    let row = y.div_euclid(256);
    *cut = RowCut::of(row, row + 1, rows);
    if cut.cut {
        return Ok(Runs::default());
    }
    let row = row as i32;
    let mut spans = Vec::new();
    reserve(&mut spans, o.ends.len())?;
    work.records = o.ends.len() as u64;
    for sub in o.subpaths() {
        let lo = sub.iter().map(|p| i64::from(p.0)).min();
        let hi = sub.iter().map(|p| i64::from(p.0)).max();
        if let (Some(lo), Some(hi)) = (lo, hi) {
            spans.push((lo.div_euclid(256), ceil256(hi)));
        }
    }
    let mut out = Builder::new(row);
    out.row(row, &mut spans);
    Ok(out.finish())
}

/// The edges of a subpath: segments between neighbouring points and the implicit closing.
fn edges(sub: &[Stored]) -> impl Iterator<Item = (FPoint, FPoint)> + '_ {
    let close = match (sub.last(), sub.first()) {
        (Some(&last), Some(&first)) => Some((last, first)),
        _ => None,
    };
    sub.windows(2)
        .filter_map(|w| match *w {
            [a, b] => Some((a, b)),
            _ => None,
        })
        .chain(close)
        .map(|(a, b)| (wide(a), wide(b)))
}

/// There are no more records than edge pieces (one piece per row the edge touches in the range, and
/// per horizontal) plus two per subpath (§4.3, the end of the subpath); the pieces are counted in
/// the rows [lo, hi) the walk writes. In a part of the range a piece of another row writes nothing
/// and is not counted, so that the rounds of a chain count no more than one walk over their rows.
fn count_records(o: &Outline, range: &Range, (lo, hi): (i64, i64)) -> u64 {
    let part = lo > range.b || hi < range.end;
    let last = if hi < range.end { hi - 1 } else { hi };
    let mut total = 0u64;
    for sub in o.subpaths() {
        total = total.saturating_add(2);
        for (s, e) in edges(sub) {
            let rows = if s.1 == e.1 {
                let row = s.1.div_euclid(256);
                u64::from(!part || (lo..=last).contains(&row))
            } else {
                let from = s.1.min(e.1).div_euclid(256).max(lo);
                let to = s.1.max(e.1).div_euclid(256).min(last);
                (to - from + 1).max(0) as u64
            };
            total = total.saturating_add(rows);
        }
    }
    total
}

/// Row records of all subpaths (§4.3). The edge number runs from 1 through the path order; a
/// subpath of m points has m edges: m − 1 segments and the implicit closing. Only the records of
/// the rows `need` are written; the walk itself reads the range alone.
fn walk(o: &Outline, range: &Range, need: (i64, i64), out: &mut Vec<Rec>) {
    let mut number: u32 = 0;
    for sub in o.subpaths() {
        let Some(&first) = sub.first() else {
            continue;
        };
        let mut w = Walker::new(*range, need, out, wide(first), number.wrapping_add(1));
        for (s, e) in edges(sub) {
            number = number.wrapping_add(1);
            w.edge(s, e, number);
        }
        w.finish();
    }
}

/// Walking a subpath: one open record, holding the first (§4.3).
struct Walker<'a> {
    range: Range,
    /// The rows [lo, hi) whose records are written.
    need: (i64, i64),
    out: &'a mut Vec<Rec>,
    cur: Option<Rec>,
    held: Option<Rec>,
    hold_next: bool,
    /// The subpath closed at least one record with a direction.
    closed_any: bool,
}

/// The record {x} in the row of the point; on a row boundary — empty.
fn point_record(p: FPoint, number: u32) -> Option<Rec> {
    (p.1.rem_euclid(256) != 0).then_some(Rec {
        row: p.1.div_euclid(256) as i32,
        l: p.0 as i32,
        r: p.0 as i32,
        nl: number,
        nr: number,
        dir: 0,
    })
}

impl<'a> Walker<'a> {
    fn new(
        range: Range,
        need: (i64, i64),
        out: &'a mut Vec<Rec>,
        first: FPoint,
        number: u32,
    ) -> Walker<'a> {
        Walker {
            range,
            need,
            out,
            cur: point_record(first, number),
            held: None,
            hold_next: true,
            closed_any: false,
        }
    }

    /// A row record outside the range or the needed rows is not written.
    fn emit(&mut self, rec: Rec) {
        let row = i64::from(rec.row);
        if self.range.contains(rec.row) && self.need.0 <= row && row < self.need.1 {
            self.out.push(rec);
        }
    }

    /// Close the open record: without a direction it is not emitted; the first emitted one is
    /// deferred (outside the range — it is lost, the holding ends anyway).
    fn close(&mut self) {
        let Some(rec) = self.cur.take() else {
            return;
        };
        if rec.dir == 0 {
            return;
        }
        self.closed_any = true;
        if self.hold_next {
            self.hold_next = false;
            if self.range.contains(rec.row) {
                self.held = Some(rec);
            }
        } else {
            self.emit(rec);
        }
    }

    /// A piece of the edge in the row `row` from the entry `entry` to the exit `exit`.
    fn piece(&mut self, row: i64, entry: i64, exit: i64, dir: i8, number: u32) {
        let row = row as i32;
        let (lo, hi) = (entry.min(exit) as i32, entry.max(exit) as i32);
        if let Some(rec) = &mut self.cur
            && rec.row == row
            && (dir == 0 || rec.dir == 0 || rec.dir == dir)
        {
            if lo < rec.l {
                rec.l = lo;
                rec.nl = number;
            }
            if hi > rec.r {
                rec.r = hi;
                rec.nr = number;
            }
            if dir != 0 {
                rec.dir = dir;
            }
            return;
        }
        // Another row or a change of direction: a new record from the entry point.
        self.close();
        self.cur = Some(Rec {
            row,
            l: lo,
            r: hi,
            nl: number,
            nr: number,
            dir,
        });
    }

    /// Edge S → E: clipping by the range, then the pieces (§4.3).
    fn edge(&mut self, s: FPoint, e: FPoint, number: u32) {
        let ((sx, sy), (ex, ey)) = (s, e);
        if sy == ey {
            // Horizontal: on a row boundary — skipped, otherwise a piece without a direction.
            if sx != ex && sy.rem_euclid(256) != 0 {
                self.piece(sy.div_euclid(256), sx, ex, 0, number);
            }
            return;
        }
        let down = ey > sy;
        let (rs, re) = (sy.div_euclid(256), ey.div_euclid(256));
        let Range { b, end } = self.range;
        let outside = if down {
            re < b || rs >= end
        } else {
            rs < b || re >= end
        };
        if outside {
            // The walk moves to E; the holding of the first record is cancelled.
            self.cur = point_record(e, number);
            self.hold_next = false;
            return;
        }
        // The new x at the range edge: t = trunc₀(((ex − sx)·d + trunc₀(h/2)) / h), h = ey − sy of
        // the segment a → z. If both ends are clipped, first the one on the upper edge (down — the
        // start, up — the end), from the original S and E; the second — from the already clipped
        // first.
        let cut = |a: FPoint, z: FPoint, d: i64| -> i64 {
            let h = i128::from(z.1 - a.1);
            ((i128::from(z.0 - a.0) * i128::from(d) + h / 2) / h) as i64
        };
        let start_cut = (down && rs < b) || (!down && rs >= end);
        let end_cut = (down && re > end) || (!down && re < b);
        let cut_start = |z: FPoint| {
            let yk = if down { 256 * b } else { 256 * end };
            (sx + cut(s, z, yk - sy), yk)
        };
        let cut_end = |a: FPoint| {
            let yk = if down { 256 * end } else { 256 * b };
            (ex - cut(a, e, ey - yk), yk)
        };
        let (mut start, mut stop) = (s, e);
        if down {
            if start_cut {
                start = cut_start(e);
            }
            if end_cut {
                stop = cut_end(start);
            }
        } else {
            if end_cut {
                stop = cut_end(s);
            }
            if start_cut {
                start = cut_start(stop);
            }
        }
        if start_cut {
            self.cur = None;
        }
        self.pieces(start, stop, number);
        if end_cut {
            self.cur = point_record(e, number);
        }
    }

    /// The pieces of the edge by rows with the x of the boundary crossings by §4.3.
    fn pieces(&mut self, s: FPoint, e: FPoint, number: u32) {
        let ((sx, sy), (ex, ey)) = (s, e);
        if sy == ey {
            if ey.rem_euclid(256) == 0 {
                self.close();
            }
            return;
        }
        let down = ey > sy;
        let dir: i8 = if down { 1 } else { -1 };
        let sigma = (ex - sx).signum();
        let mut dx = (ex - sx).abs();
        let mut dy = (ey - sy).abs();
        let p1 = if down {
            (-sy).rem_euclid(256)
        } else {
            sy.rem_euclid(256)
        };
        let p3 = if down {
            ey.rem_euclid(256)
        } else {
            (-ey).rem_euclid(256)
        };
        // The row of a piece leaving the boundary y along the edge.
        let row_after = |y: i64| {
            if down {
                y.div_euclid(256)
            } else {
                y.div_euclid(256) - 1
            }
        };
        if p1 > dy {
            // No boundary at all: the piece is in the row of S.
            self.piece(sy.div_euclid(256), sx, ex, dir, number);
            return;
        }
        let first = if down { sy + p1 } else { sy - p1 };
        let mut x0 = sx;
        if p1 > 0 {
            let a1 = (dx * p1 + dy / 2) / dy;
            x0 = sx + sigma * a1;
            self.piece(sy.div_euclid(256), sx, x0, dir, number);
            dx -= a1;
            dy -= p1;
            if dy == 0 {
                self.close();
                return;
            }
        }
        let a3 = (dx * p3 + dy / 2) / dy;
        dx -= a3;
        let n = (dy - p3) / 256;
        let (q, rho, e0) = if n > 0 {
            (dx / n, dx % n, n / 2)
        } else {
            (0, 0, 0)
        };
        // The x where the edge leaves its row `j`, counted from 1 at the first boundary.
        let x_at = |j: i64| {
            let carry = if j * rho > e0 {
                (j * rho - e0 + n - 1) / n
            } else {
                0
            };
            x0 + sigma * (q * j + carry)
        };
        let row_at = |j: i64| row_after(first) + if down { j - 1 } else { 1 - j };
        // The first two rows close the record before the edge and a first one, which may be held;
        // past them a row outside the needed ones writes nothing and leaves nothing to the next,
        // so those are stepped over (a chain is walked in many parts).
        let (lo, hi) = self.need;
        let (from, to) = if down {
            (lo - row_at(1) + 1, hi - row_at(1))
        } else {
            (row_at(1) - hi + 2, row_at(1) - lo + 1)
        };
        for j in (1..=n.min(2)).chain(from.max(3)..=to.min(n)) {
            self.piece(row_at(j), x_at(j - 1), x_at(j), dir, number);
        }
        if p3 > 0 {
            self.piece(row_at(n + 1), x_at(n), ex, dir, number);
        } else {
            // The edge ended on a boundary: the record is closed and empty.
            self.close();
        }
    }

    /// The end of a subpath: the deferred record, the last open one, a subpath with no output
    /// (§4.3).
    fn finish(mut self) {
        let cur = self.cur.take();
        if !self.closed_any {
            if let Some(c) = cur {
                self.emit(Rec { dir: 1, ..c });
                self.emit(Rec {
                    l: c.r,
                    nl: c.nr,
                    dir: -1,
                    ..c
                });
            }
            return;
        }
        match (self.held.take(), cur) {
            (Some(h), Some(c))
                if c.row == h.row && c.dir != 0 && (h.dir == c.dir || h.dir == 0) =>
            {
                let (l, nl) = if h.l < c.l { (h.l, h.nl) } else { (c.l, c.nl) };
                let (r, nr) = if h.r > c.r { (h.r, h.nr) } else { (c.r, c.nr) };
                self.emit(Rec { l, r, nl, nr, ..c });
            }
            (held, cur) => {
                let last = cur.map_or(0, |c| c.dir);
                if let Some(c) = cur
                    && c.dir != 0
                {
                    self.emit(c);
                }
                if let Some(h) = held {
                    let dir = if h.dir == 0 { last } else { h.dir };
                    if dir != 0 {
                        self.emit(Rec { dir, ..h });
                    }
                }
            }
        }
    }
}

/// The fill rule and merging by rows (§4.5); the records are sorted.
fn apply_rule(records: &[Rec], rule: Rule, out: &mut Vec<Span>) {
    for row in records.chunk_by(|a, b| a.row == b.row) {
        let mut i = 0;
        while let Some(first) = row.get(i) {
            let mut span = Span {
                row: first.row,
                l: first.l,
                r: first.r,
                nl: first.nl,
                nr: first.nr,
            };
            i += 1;
            let mut take = |rec: &Rec| {
                if rec.r > span.r {
                    span.r = rec.r;
                    span.nr = rec.nr;
                }
            };
            match rule {
                Rule::NonZero => {
                    let mut w = i32::from(first.dir);
                    while w != 0 {
                        let Some(rec) = row.get(i) else {
                            break;
                        };
                        take(rec);
                        w += i32::from(rec.dir);
                        i += 1;
                    }
                }
                Rule::EvenOdd => {
                    if let Some(rec) = row.get(i) {
                        take(rec);
                        i += 1;
                    }
                }
            }
            match out.last_mut() {
                Some(prev) if prev.row == span.row => {
                    if span.r < prev.r {
                        continue;
                    }
                    if span.l <= prev.r {
                        prev.r = span.r;
                        prev.nr = span.nr;
                        continue;
                    }
                    out.push(span);
                }
                _ => out.push(span),
            }
        }
    }
}

/// The row-by-row variant: each row with its own spans (§4.6). The spans of a row are painted one
/// by one — a pixel touched by two spans (a notch narrower than a pixel) is painted twice: it is in
/// `twice` as `(row, column)` (gs composes it twice).
fn paint_rows(spans: &[Span], out: &mut Builder, twice: &mut Vec<(i64, i64)>) {
    let mut buf = Vec::new();
    for row in spans.chunk_by(|a, b| a.row == b.row) {
        let mut end = i64::MIN;
        for s in row {
            let (a, z) = columns(s.l, s.r);
            if a < z {
                for c in a..z.min(end) {
                    twice.push((i64::from(s.row), c));
                }
                end = end.max(z);
            }
        }
        paint_row(row, &mut buf, out);
    }
}

fn paint_row(row: &[Span], buf: &mut Vec<(i64, i64)>, out: &mut Builder) {
    let Some(first) = row.first() else {
        return;
    };
    buf.extend(row.iter().map(|s| columns(s.l, s.r)));
    out.row(first.row, buf);
}

/// The rows of one chain: the same number of spans and the same pairs (#L, #R) at the same places.
fn same_chain(a: &[Span], b: &[Span]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.nl == y.nl && x.nr == y.nr)
}

/// The trapezoid variant (§4.6): the first and last rows of the chain — as row spans, the inner
/// ones — a trapezoid at each place by the centre rule. Only the rows [w0, w1) of `held` are
/// written; `spans` holds beside them the two rows at each end of a chain that they cut
/// ([`chain_end`]). Returns the last chain where it goes past them and all its end rows are known.
fn paint_chains(
    spans: &[Span],
    out: &mut Builder,
    (w0, w1): (i64, i64),
) -> Result<Option<Chain<Span>>, Error> {
    let mut rows: Vec<&[Span]> = Vec::new();
    reserve(&mut rows, spans.len())?;
    rows.extend(spans.chunk_by(|a, b| a.row == b.row));
    let mut buf = Vec::new();
    let mut g = 0;
    let mut ends = None;
    while let Some(&first) = rows.get(g) {
        let mut h = g + 1;
        while let (Some(&prev), Some(&next)) = (rows.get(h - 1), rows.get(h)) {
            let adjacent = matches!((prev.first(), next.first()), (Some(a), Some(b))
                if joined(i64::from(a.row), i64::from(b.row), (w0, w1)));
            if !adjacent || !same_chain(first, next) {
                break;
            }
            h += 1;
        }
        ends = Ends::in_rows(rows.get(g..h).unwrap_or_default());
        if let Some(ends) = &ends {
            paint_chain(ends, &mut buf, out, (w0, w1));
        }
        g = h;
    }
    match ends {
        // The second row is not at hand where the window ends at the first.
        Some(Ends { rows, spans }) if rows.1 >= w1 && rows.0 < w1 - 1 => {
            Chain::copy(rows, spans).map(Some)
        }
        _ => Ok(None),
    }
}

/// The rows `a` < `b` follow one another in a list of the window's rows [w0, w1) and of the end
/// rows of the chains it cuts: rows past the window are there only as the ends of such a chain.
fn joined(a: i64, b: i64, (w0, w1): (i64, i64)) -> bool {
    b == a + 1 || (a < w0 && b == w0) || (a == w1 - 1 && b >= w1)
}

/// What the painting of a chain reads of it ([`Chain`]).
struct Ends<'a> {
    rows: (i64, i64),
    spans: [&'a [Span]; 4],
}

impl<'a> Ends<'a> {
    fn of(chain: &'a Chain<Span>) -> Ends<'a> {
        let [first, second, before, last] = &chain.ends;
        Ends {
            rows: (chain.top, chain.bottom),
            spans: [first, second, before, last],
        }
    }

    /// Those of the chain `chain`: its rows inside the window and the two at each end.
    fn in_rows(chain: &[&'a [Span]]) -> Option<Ends<'a>> {
        let (&first, &last) = (chain.first()?, chain.last()?);
        let row = |spans: &[Span]| spans.first().map(|s| i64::from(s.row));
        Some(Ends {
            rows: (row(first)?, row(last)?),
            spans: [
                first,
                chain.get(1).copied().unwrap_or(first),
                (chain.len().checked_sub(2))
                    .map_or(last, |at| chain.get(at).copied().unwrap_or(last)),
                last,
            ],
        })
    }
}

/// The rows of one chain inside the window [w0, w1).
fn paint_chain(
    &Ends {
        rows: (top, bottom),
        spans: [first, second, before, last],
    }: &Ends<'_>,
    buf: &mut Vec<(i64, i64)>,
    out: &mut Builder,
    (w0, w1): (i64, i64),
) {
    let inside = |row: i64| (w0..w1).contains(&row);
    if inside(top) {
        paint_row(first, buf, out);
    }
    let (i, j) = (top, bottom + 1);
    for row in w0.max(top + 1)..w1.min(bottom) {
        let y = 256 * row + 128;
        let sides = first.iter().zip(second).zip(before.iter().zip(last));
        buf.extend(sides.map(|((a, b), (c, d))| {
            let (l0, l1) = left_side(a, b, c, d, i, j);
            let (r0, r1) = right_side(a, b, c, d, i, j);
            (column_at(l0, l1, y), column_at(r0, r1, y))
        }));
        out.row(row as i32, buf);
    }
    if top < bottom && inside(bottom) {
        paint_row(last, buf, out);
    }
}

/// The left side of a trapezoid (§4.6): rows i, i+1, j−2, j−1 — spans a, b, c, d.
fn left_side(a: &Span, b: &Span, c: &Span, d: &Span, i: i64, j: i64) -> (FPoint, FPoint) {
    let x = |s: &Span| i64::from(s.l) - 127;
    if a.l <= d.l {
        ((x(b), 256 * (i + 1) + 128), (x(d), 256 * (j - 1) + 128))
    } else {
        ((x(a), 256 * (i + 1) - 127), (x(c), 256 * (j - 1) - 127))
    }
}

/// The right side of a trapezoid (§4.6).
fn right_side(a: &Span, b: &Span, c: &Span, d: &Span, i: i64, j: i64) -> (FPoint, FPoint) {
    let x = |s: &Span| i64::from(s.r) + 128;
    if a.r <= d.r {
        ((x(a), 256 * (i + 1) - 127), (x(c), 256 * (j - 1) - 127))
    } else {
        ((x(b), 256 * (i + 1) + 128), (x(d), 256 * (j - 1) + 128))
    }
}

/// The first column c whose centre 256c + 128 is not left of the exact x of the line p→q at height
/// y: ⌈(X − 128)/256⌉. The left side gives the first painted column (X_L ≤ centre), the right side
/// — the first unpainted one (centre < X_R).
fn column_at(p: FPoint, q: FPoint, y: i64) -> i64 {
    let den = i128::from(q.1 - p.1);
    let (num, den) = {
        let num = i128::from(p.0) * den + i128::from(q.0 - p.0) * i128::from(y - p.1);
        if den < 0 { (-num, -den) } else { (num, den) }
    };
    if den == 0 {
        return p.0.div_euclid(256);
    }
    ceil_div(num - 128 * den, 256 * den) as i64
}

/// ⌈a/b⌉ for b > 0.
fn ceil_div(a: i128, b: i128) -> i128 {
    -(-a).div_euclid(b)
}

/// Edge points at the row centres: the first row, X per row (Bresenham), the direction. `None` —
/// the edge touches no row centre of the range [b, e).
fn center_edge(s: FPoint, e: FPoint, b: i64, end: i64) -> Option<(i64, i64, i64, i64, i8)> {
    let (dir, (x0, y0), (x1, y1)) = if s.1 > e.1 { (1i8, e, s) } else { (-1i8, s, e) };
    if y0 == y1 {
        return None;
    }
    let mut ya = 256 * (y0 + 127).div_euclid(256) + 128;
    let mut yb = 256 * (y1 - 129).div_euclid(256) + 128;
    if ya > yb {
        return None;
    }
    ya = ya.max(256 * b + 128);
    yb = yb.min(256 * (end - 1) + 128);
    if y1 <= ya || y0 > yb || ya > yb {
        return None;
    }
    // trunc₀((a + ⌊d/2⌋)/d), d > 0: the correction ⌊d/2⌋ — for any sign of a (§20.5 item 5).
    let step = |a: i128, d: i128| -> i64 { ((a + d / 2) / d) as i64 };
    let (dx, dy) = (i128::from(x1 - x0), i128::from(y1 - y0));
    let xa = if ya > y0 {
        x0 + step(dx * i128::from(ya - y0), dy)
    } else {
        x0
    };
    let xb = if yb < y1 {
        let (dx, dy) = (i128::from(x1 - xa), i128::from(y1 - ya));
        x1 - step(dx * i128::from(y1 - yb), dy)
    } else {
        x1
    };
    Some(((ya - 128).div_euclid(256), (yb - ya) / 256, xa, xb, dir))
}

/// The X of row j of the edge by Bresenham (§20.5 item 6): X_a + σ·⌈(j·D − ⌊N/2⌋)/N⌉.
fn bresenham(xa: i64, xb: i64, n: i64, j: i64) -> i64 {
    if n == 0 {
        return xa;
    }
    let d = i128::from((xb - xa).abs());
    let sigma = if xb >= xa { 1 } else { -1 };
    let n = i128::from(n);
    xa + sigma * ceil_div(i128::from(j) * d - n / 2, n) as i64
}

/// The 'centre' rule — a gs fill with expansion 0: the row range §20.4, edge points §20.5, the
/// row-by-row variant §20.6 or trapezoids §20.7. Splitting into parts by a table larger than 1 MiB
/// (§20.8 item 1) is not repeated: not measured in gs, no such paths in the synthetic A5.
///
fn center(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    work: &mut Work,
    (rows, cut, closing): (Rows, &mut RowCut, &mut Closing),
) -> Result<Runs, Error> {
    let clip = fixed_box(&fill.clip.outer());
    let (mut y_min, mut y_max) = (i64::MAX, i64::MIN);
    for sub in o.subpaths() {
        for &p in sub {
            let y = wide(p).1;
            y_min = y_min.min(y);
            y_max = y_max.max(y);
        }
    }
    if y_min > y_max {
        return Ok(Runs::default());
    }
    // §20.4 item 2: outside the inner clip rectangle — by the outer one; inside, the clamp changes
    // nothing.
    let (y_min, y_max) = (y_min.max(clip.y0), y_max.min(clip.y1));
    let (b, end) = ((y_min + 127).div_euclid(256), (y_max + 128).div_euclid(256));
    if end <= b {
        return Ok(Runs::default());
    }
    // The window filters the rows of the hits; the range [b, end) stays uncut.
    *cut = RowCut::of(b, end, rows);
    let range = Range { b, end };
    let (w0, w1) = held(&range, rows);
    if w0 >= w1 {
        return Ok(Runs::default());
    }
    let known = closing.group.take().filter(|_| paint == Paint::Chains);
    if let Some(known) = &known {
        work.memory = work.memory.saturating_add(known.memory());
    }
    let window = (w0, w1);
    let Rest {
        rows: (w0, w1),
        above,
        below,
    } = Rest::of(known.as_ref(), window);
    if let Some(known) = known.as_ref().filter(|_| above || below) {
        let rows = (window.1 - window.0) - (w1 - w0);
        let row = (
            2 * CENTER_ROW + 4,
            2 * (CENTER_HIT + 8) + size_of::<CenterSpan>() as u64,
        );
        painted_rows(known, rows, row, fill, work)?;
    }
    let mut lines = Vec::new();
    if w0 < w1 {
        lines = center_rows(o, fill, paint, &range, (w0, w1), work)?;
    }
    if paint == Paint::Chains && w0 < w1 {
        // §20.7: spans with R = L are dropped; a group is consecutive rows with the same list of
        // edge pairs. The groups that W cuts are closed as the chains of `any_part`; of the rows
        // past W the first and the last row of a group are read.
        for (_, list) in &mut lines {
            list.retain(|s| s.1 != s.0);
        }
        let end_of =
            |head: Option<&CenterRow>, w: i64, side: (i64, i64), work: &mut Work| match head {
                Some((row, head)) if i64::from(*row) == w => {
                    group_end(o, fill, &range, head, side, closing.block, work)
                }
                _ => Ok(None),
            };
        let base = work.memory;
        let up = (w0, if above { w0 } else { b });
        let up = end_of(lines.first(), w0, up, work)?;
        let peak = std::mem::replace(&mut work.memory, base);
        let down = (w1, if below { w1 } else { end });
        let down = end_of(lines.last(), w1 - 1, down, work)?;
        work.memory = work.memory.max(peak);
        let ends = usize::from(up.is_some()) + usize::from(down.is_some());
        reserve(&mut lines, ends)?;
        lines.splice(0..0, up);
        lines.extend(down);
    }
    // Row by row: L < x_c ≤ R — the columns ⌊(L − 128)/256⌋ + 1 … ⌊(R − 128)/256⌋.
    let row_cols = |l: i64, r: i64| ((l - 128).div_euclid(256) + 1, (r - 128).div_euclid(256) + 1);
    let mut out = Builder::new(window.0 as i32);
    let mut buf = Vec::new();
    match paint {
        Paint::Rows => {
            for (r, list) in &lines {
                buf.extend(list.iter().map(|&(l, rr, ..)| row_cols(l, rr)));
                out.row(*r, &mut buf);
            }
        }
        Paint::Chains => {
            // §20.7: one row — row by row, more — trapezoids through the first and last row, the
            // sides up to Y_j + 1, X_L ≤ x_c < X_R. The edge pairs are compared without allocation.
            let mut groups: Vec<Vec<CenterRow>> = Vec::new();
            for (r, list) in lines {
                let joins = groups
                    .last()
                    .and_then(|g| g.first().zip(g.last()))
                    .is_some_and(|((_, head), (last, _))| {
                        joined(i64::from(*last), i64::from(r), (w0, w1)) && same_pairs(head, &list)
                    });
                match groups.last_mut() {
                    Some(group) if joins => group.push((r, list)),
                    _ => groups.push(vec![(r, list)]),
                }
            }
            let mut paint = |(ri, first): (i64, &[CenterSpan]),
                             (rj, last): (i64, &[CenterSpan])| {
                let den = 256 * i128::from(rj - ri) + 1;
                let col = |a: i64, z: i64, k: i128| -> i64 {
                    let num = i128::from(a) * den + i128::from(z - a) * 256 * k;
                    ceil_div(num - 128 * den, 256 * den) as i64
                };
                for r in ri.max(window.0)..=rj.min(window.1 - 1) {
                    if ri == rj {
                        buf.extend(first.iter().map(|&(l, r, ..)| row_cols(l, r)));
                    } else {
                        let k = i128::from(r - ri);
                        let sides = first.iter().zip(last);
                        buf.extend(sides.map(|(s, t)| (col(s.0, t.0, k), col(s.1, t.1, k))));
                    }
                    out.row(r as i32, &mut buf);
                }
            };
            if let Some(known) = known.as_ref().filter(|_| above) {
                let [first, .., last] = &known.ends;
                paint((known.top, first), (known.bottom, last));
            }
            let mut end_rows = None;
            for group in &groups {
                if let (Some((ri, first)), Some((rj, last))) = (group.first(), group.last()) {
                    let rows = (i64::from(*ri), i64::from(*rj));
                    paint((rows.0, first), (rows.1, last));
                    end_rows = Some((rows, [&first[..], &[], &[], &last[..]]));
                }
            }
            if let Some(known) = known.as_ref().filter(|_| below) {
                let [first, .., last] = &known.ends;
                paint((known.top, first), (known.bottom, last));
            }
            closing.group = match end_rows {
                Some((rows, spans)) if rows.1 >= w1 => Some(Chain::copy(rows, spans)?),
                _ => known,
            };
        }
    }
    Ok(out.finish())
}

/// A row span of the centre rule: (L, R, edge L, edge R).
type CenterSpan = (i64, i64, u32, u32);
/// A row of the centre rule with its own spans.
type CenterRow = (i32, Vec<CenterSpan>);
/// A hit of an edge with a row: the row, X, the number of the edge, the direction.
type Hit = (i32, i64, u32, i8);
/// The bytes of a hit.
const CENTER_HIT: u64 = size_of::<Hit>() as u64;
/// The bytes of a row of the centre rule with its group, by the upper estimate of [`center_rows`].
const CENTER_ROW: u64 = (4 * size_of::<CenterRow>() + size_of::<Vec<CenterRow>>()) as u64;

/// The same list of edge pairs (§20.7).
fn same_pairs(a: &[CenterSpan], z: &[CenterSpan]) -> bool {
    a.iter()
        .map(|s| (s.2, s.3))
        .eq(z.iter().map(|s| (s.2, s.3)))
}

/// The last row of the group (§20.7) of the row `head` in the rows `side` walks away from the window
/// ([`rounds`]); `None` where the group ends at the window's edge.
fn group_end(
    o: &Outline,
    fill: &Fill<'_>,
    range: &Range,
    head: &[CenterSpan],
    side: (i64, i64),
    block: u64,
    work: &mut Work,
) -> Result<Option<CenterRow>, Error> {
    let up = side.1 < side.0;
    let mut far = None;
    let jump = |edge, _, _: &mut Work| Ok(edge);
    rounds(side, block, work, jump, |(lo, hi), work| {
        let mut part = center_rows(o, fill, Paint::Chains, range, (lo, hi), work)?;
        for (_, list) in &mut part {
            list.retain(|s| s.1 != s.0);
        }
        let mut part = part.into_iter();
        for k in 0..hi - lo {
            let (row, next) = if up {
                (hi - 1 - k, part.next_back())
            } else {
                (lo + k, part.next())
            };
            match next {
                Some(next) if i64::from(next.0) == row && same_pairs(head, &next.1) => {
                    far = Some(next);
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    })?;
    Ok(far)
}

/// The rows [lo, hi) of the centre rule (§20.5, §20.6): the hits of every edge computed from the
/// uncut range (`center_edge`), only those in these rows; records and memory charged to `work`
/// before allocation.
fn center_rows(
    o: &Outline,
    fill: &Fill<'_>,
    paint: Paint,
    range: &Range,
    (lo, hi): (i64, i64),
    work: &mut Work,
) -> Result<Vec<CenterRow>, Error> {
    let (b, end) = (range.b, range.end);
    // The hits of the edge with the row `first` and `n` + 1 rows inside [lo, hi): j in [j0, j1].
    let within = |first: i64, n: i64| ((lo - first).max(0), (hi - 1 - first).min(n));
    let (mut need, mut crossing) = (0u64, 0u64);
    for sub in o.subpaths() {
        for (s, e) in edges(sub) {
            if let Some((first, n, ..)) = center_edge(s, e, b, end) {
                let (j0, j1) = within(first, n);
                need = need.saturating_add((j1 - j0 + 1).max(0) as u64);
                crossing += 1;
            }
        }
    }
    let total = work.records.saturating_add(need);
    work.records = total;
    check(
        "records",
        total,
        fill.limits.records.min(u64::from(u32::MAX)),
    )?;
    check_need("work", work.total(), fill.limits.work, &mut work.need.work)?;
    let output = need
        .saturating_mul(8)
        .saturating_add(((hi - lo) as u64).saturating_mul(4));
    // Rows, trapezoid groups and the row buffer — by an upper estimate before allocation: no more
    // rows than the height and points; no more spans in a row than half its points (the room for
    // them is exact); the row and group lists have a growth reserve ×2 and a smallest size of 4;
    // the row buffer has no more spans than edges.
    let rows_max = need.min((hi - lo) as u64);
    let lists = rows_max.saturating_mul(2).saturating_add(4);
    let mut layout = lists
        .saturating_mul(size_of::<CenterRow>() as u64)
        .saturating_add((need / 2).saturating_mul(size_of::<CenterSpan>() as u64))
        .saturating_add(
            crossing
                .saturating_add(4)
                .saturating_mul(size_of::<(i64, i64)>() as u64),
        );
    if matches!(paint, Paint::Chains) {
        layout = layout.saturating_add(
            lists.saturating_mul((size_of::<Vec<CenterRow>>() + 3 * size_of::<CenterRow>()) as u64),
        );
    }
    let structures = need
        .saturating_mul(size_of::<Hit>() as u64)
        .saturating_add(layout);
    check_need(
        "memory",
        work.memory
            .saturating_add(structures)
            .saturating_add(output),
        fill.limits.memory,
        &mut work.need.memory,
    )?;
    let mut hits: Vec<Hit> = Vec::new();
    reserve(&mut hits, need as usize)?;
    work.memory = work.memory.saturating_add(structures);
    let mut id = 0u32;
    for sub in o.subpaths() {
        for (s, e) in edges(sub) {
            if s.1 == e.1 {
                continue;
            }
            id = id.wrapping_add(1);
            let Some((first, n, xa, xb, dir)) = center_edge(s, e, b, end) else {
                continue;
            };
            let (j0, j1) = within(first, n);
            for j in j0..=j1 {
                hits.push(((first + j) as i32, bresenham(xa, xb, n, j), id, dir));
            }
        }
    }
    hits.sort_unstable();
    let inside = |w: i32| match fill.rule {
        Rule::NonZero => w != 0,
        Rule::EvenOdd => w % 2 != 0,
    };
    // The row spans by the rule: (L, R, edge L, edge R).
    let spans = |row: &[Hit]| -> Vec<CenterSpan> {
        let mut out = Vec::with_capacity(row.len() / 2);
        let (mut w, mut from) = (0i32, (0i64, 0u32));
        for &(_, x, id, d) in row {
            let before = inside(w);
            w += i32::from(d);
            match (before, inside(w)) {
                (false, true) => from = (x, id),
                (true, false) => out.push((from.0, x, from.1, id)),
                _ => {}
            }
        }
        out
    };
    Ok(hits
        .chunk_by(|a, b| a.0 == b.0)
        .filter_map(|row| row.first().map(|h| (h.0, spans(row))))
        .collect())
}

#[cfg(test)]
mod tests;
