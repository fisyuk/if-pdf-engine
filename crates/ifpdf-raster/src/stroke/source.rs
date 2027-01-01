//! The stroke path in `fixed` (§2 items 3–6): the subpaths of the device path, curve flattening for
//! the stroke (§9), the dash (§10), the segment count before generation and our own rule beyond the
//! gs working range.

use super::dash::{Dasher, Pattern};
use std::cell::{Cell, RefCell};

use super::geom::{Matrix, P, miter_bound, trunc};
use super::grid::{Bands, Grid, Line, Placer, Places, Points};
use super::walk::{Ctx, Marks, Search, Step, Steps, Stream, Walker};
use super::{Gradient, Join, Kind, STROKE_WIDTH, Stroke, StrokeKinds, StrokeWork};
use crate::fill::Variant;
use crate::fixed::{FIXED_LIMIT, to_fixed};
use crate::flatten;
use crate::limits::{Error, Limits, Need};
use crate::path::{DPoint, Item, Path};
use crate::region::Runs;

/// A subpath element in `fixed`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum FItem {
    Line(P),
    Curve(P, P, P),
}

/// A path subpath in the working range: points in `fixed`.
pub(crate) struct View<'p> {
    pub(crate) start: P,
    pub(crate) closed: bool,
    items: &'p [Item],
    /// The places of its lines.
    places: Places<'p>,
}

fn fix(p: DPoint) -> P {
    (i64::from(to_fixed(p.0)), i64::from(to_fixed(p.1)))
}

impl View<'_> {
    pub(crate) fn items(&self) -> impl Iterator<Item = FItem> + '_ {
        self.items.iter().map(|item| match *item {
            Item::Line(q) => FItem::Line(fix(q)),
            Item::Curve(a, b, c) => FItem::Curve(fix(a), fix(b), fix(c)),
        })
    }
}

/// Flattening for the stroke (§9.1): the tolerance `F` and the band extension `Ex`, `Ey`.
pub(crate) struct Flat {
    f: i64,
    ex: i64,
    ey: i64,
}

impl Flat {
    fn new(m: &Matrix, hw: f32, tolerance: i64) -> Flat {
        // The sum, products and truncation — in `double` from the f32 elements of the matrix and
        // `hw`: the measurement Z5, gs refuted the model's reading (a sum in f32).
        //
        let band = |a: f32, b: f32| {
            trunc((f64::from(a.abs()) + f64::from(b.abs())) * f64::from(hw) * 256.0) * 2
        };
        Flat {
            f: tolerance,
            ex: band(m.xx, m.yx),
            ey: band(m.xy, m.yy),
        }
    }

    /// k of a stroke curve (§9.1).
    fn samples(&self, p: &[P; 4]) -> u32 {
        let span = |axis: fn(&P) -> i64| {
            let (lo, hi) = p
                .iter()
                .map(axis)
                .fold((i64::MAX, i64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            hi - lo
        };
        let (ex, ey) = (span(|q| q.0), span(|q| q.1));
        if ex == 0 && ey == 0 {
            return 0;
        }
        let part = |e: i64, band: i64| {
            (i128::from(self.f) * i128::from(e) / (i128::from(e) + i128::from(band))) as i64
        };
        let f = if ex == 0 {
            part(ey, self.ey)
        } else if ey == 0 {
            part(ex, self.ex)
        } else {
            part(ex, self.ex).min(part(ey, self.ey))
        };
        flatten::split_depth(p, f)
    }

    /// The segments of a flattened subpath with the closing — before generation (R14), at the limit
    /// remainder `left`. More than the remainder — a lower bound greater than `left` without a full
    /// count (see [`curve_pieces`]).
    pub(crate) fn count(&self, view: &View<'_>, left: u64) -> u64 {
        let mut total: u64 = u64::from(view.closed);
        let mut at = view.start;
        for item in view.items() {
            let n = match item {
                FItem::Line(q) => {
                    at = q;
                    1
                }
                FItem::Curve(a, b, c) => {
                    let p = [at, a, b, c];
                    at = c;
                    match curve_pieces(&p, self.samples(&p), left) {
                        Ok(n) => n,
                        Err(lower) => return total.saturating_add(lower),
                    }
                }
            };
            total = total.saturating_add(n);
            // The sum is already greater than the remainder — do not count further.
            //
            if total > left {
                return total;
            }
        }
        total
    }

    /// The subpath segments in order: the end, 'not first', the closing one (§9.2: for a curve
    /// 'first' is only the first segment of the whole curve).
    pub(crate) fn walk(&self, view: &View<'_>, out: &mut Steps<'_>) -> Result<(), Error> {
        let mut places = view.places.clone();
        let mut at = view.start;
        for item in view.items() {
            match item {
                FItem::Line(q) => {
                    out(Step {
                        e: q,
                        nf: false,
                        close: false,
                        line: places.next(at, q),
                    })?;
                    at = q;
                }
                FItem::Curve(a, b, c) => {
                    self.curve(&[at, a, b, c], out)?;
                    at = c;
                }
            }
        }
        if view.closed {
            out(Step {
                e: view.start,
                nf: false,
                close: true,
                line: places.next(at, view.start),
            })?;
        }
        Ok(())
    }

    /// The segments of a flattened curve: 'first' is only the first (§9.2).
    fn curve(&self, p: &[P; 4], out: &mut Steps<'_>) -> Result<(), Error> {
        let mut first = true;
        let mut failed = Ok(());
        flatten::exact(p, self.samples(p) as i32, &mut |q| {
            if failed.is_ok() {
                failed = out(Step {
                    e: q,
                    nf: !first,
                    close: false,
                    line: None,
                });
            }
            first = false;
        });
        failed
    }
}

/// The half-width of a stroke of the width `width` (§1).
pub(super) fn half(width: f32) -> f32 {
    (f64::from(width.abs()) / 2.0) as f32
}

/// A path stroke: parameters, the limit R, subpaths.
/// `window` — the rows of the painting fills and, with its columns, the pieces and thin segments
/// the stroke builds, `cut` — what it left out, accumulated. `marks` — the marks entry
/// ([`super::stroke_marks`]): no clip test, no fill; each piece and thin segment goes to its
/// callback.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    path: &Path,
    s: &Stroke<'_>,
    gradient: &mut Gradient,
    spent: &mut StrokeWork,
    (window, cut): (crate::fill::Held, &mut crate::fill::RowCut),
    search: Option<Search<'_>>,
    marks: Option<Marks<'_>>,
    out: &mut dyn FnMut(&Runs) -> Result<(), Error>,
) -> Result<(), Error> {
    spent.thin_frame = None;
    // The need is the stroke's own: its comparisons start here.
    spent.need = Need::default();
    let m = path.matrix();
    // R13, Z6: a CTM with ∞ or NaN — the stroke is not drawn.
    if m.iter().any(|v| !v.is_finite()) {
        if !path.is_empty() {
            spent.beyond_gs = true;
        }
        return Ok(());
    }
    let matrix = Matrix::new(&m);
    let hw = half(s.width);
    let side = super::thin_side(s.width, s.adjust, s.gs, s.output_pixel);
    // R13 item 2: R — the half-width along the larger axis × max(√2, 2 at `4 j`).
    let factor = if s.join == Join::Triangle {
        2.0
    } else {
        std::f64::consts::SQRT_2
    };
    let reach = f64::from(hw) * matrix.stretch() * factor;
    if reach.is_nan() || reach > STROKE_WIDTH {
        return Err(Error::Limit {
            what: "stroke_width",
            need: reach.min(u64::MAX as f64) as u64,
            limit: STROKE_WIDTH as u64,
        });
    }
    if path.is_empty() {
        return Ok(());
    }
    let tolerance = flatten::tolerance(s.flatness);
    // A non-zero width that is thin for gs (§4.1) goes by the thin path of §4.2, as in gs: with
    // adjustment (ISO 32000-1 §10.6.5: 'less than half a pixel … single-pixel line'), in a Type 3
    // glyph (§10.6.4, last paragraph: glyph rasterization is not defined) and in gs mode. Without
    // them it paints every touched pixel (§10.6.4), even when thinner than a pixel.
    //
    let thin_as_gs = s.adjust || s.glyph || s.gs;
    let mut ctx = Ctx {
        s,
        matrix,
        hw,
        thin: hw == 0.0 || (thin_as_gs && matrix.thin_everywhere(hw, side)),
        side,
        thin_as_gs,
        check: miter_bound(s.miter),
        differs: Cell::new(StrokeKinds::default()),
        bounds: s.clip.outer(),
        tolerance,
        combined: RefCell::new((s.variant == Variant::Transparent).then(|| (Vec::new(), 0))),
        window,
        whole: Cell::new(crate::fill::Whole::default()),
        cut: Cell::new(crate::fill::RowCut::default()),
        search,
        placer: None,
        bands: Cell::new(Bands::default()),
    };
    let flat = Flat::new(&matrix, hw, tolerance);
    let beyond = path.subpaths.iter().any(|sub| {
        !inside(sub.start)
            || sub.items.iter().any(|item| match *item {
                Item::Line(q) => !inside(q),
                Item::Curve(a, b, c) => !(inside(a) && inside(b) && inside(c)),
            })
    });
    if beyond {
        spent.beyond_gs = true;
    }
    // A stroke whose box does not reach the clip box is not drawn at all in gs: no pixels, no
    // recording and no erasing of the recognizer memory (§5.4). The marks entry has no clip:
    // every stroke is generated.
    let pen = (s.cap, s.join, s.miter);
    let grid = if side > 1 {
        s.grid
    } else {
        // Where the raster is the picture, a stroke of a pixel and wider that adjusts.
        let outer = s.clip.outer();
        (s.adjust && !s.gs && !ctx.thin).then(|| {
            s.grid.unwrap_or(Grid {
                picture: outer,
                clip: outer,
                whole: false,
            })
        })
    };
    let margin = f64::from(side) / 2.0 + grid.map_or(0.0, |_| f64::from(side));
    if marks.is_none() && !reaches_clip(path, pen, &m, (hw, margin), s.clip.outer()) {
        return Ok(());
    }
    // The dash array is walked entirely on every stroke (the initial state §10.1, the largest
    // element §10.2): its length goes to `stroke_segments` before parsing, so a repeated `S` with a
    // long array runs into the page limit.
    if let Some(dash) = &s.dash {
        super::charge(
            "stroke_segments",
            &mut spent.segments,
            dash.array.len() as u64,
            s.limits.segments,
        )?;
    }
    // §2 item 6: the dash — if set. Finer than half a pixel (§10.2) gs draws solid; by ISO 32000-1
    // §8.4.3.6 the dashes go at any length — the standard overrides gs: dashes and a divergence
    // count; in gs mode — solid.
    let pattern = s.dash.as_ref().and_then(Pattern::new);
    let small = pattern.as_ref().is_some_and(|p| p.small(&matrix, hw));
    let pattern = if small && s.gs { None } else { pattern };
    ctx.placer =
        grid.map(|grid| Placer::new(&grid, &matrix, (hw, side), ctx.thin, pattern.is_some()));
    // A stroke that is not placed ends the touching lines, as its segments erase the memory of §5.4.
    if grid.is_some() {
        ctx.bands.set(gradient.bands);
    }
    if small && !s.gs {
        ctx.differs.set(ctx.differs.get().with(Kind::Dash));
    }
    // A non-zero width that is thin in gs (§4.1), without `thin_as_gs`: gs draws it by the thin
    // path of §4.2, by the standard — in pieces, as a thick one; here only the count.
    if hw > 0.0 && matrix.thin_everywhere(hw, 1) && !thin_as_gs {
        ctx.differs.set(ctx.differs.get().with(Kind::Thin));
    }
    let work_start = spent.fill.total();
    let result = strokes(
        path,
        s,
        &ctx,
        &flat,
        beyond,
        reach,
        tolerance,
        pattern.as_ref(),
        gradient,
        spent,
        marks,
        out,
    );
    gradient.bands = ctx.bands.get();
    spent.gradient_after += std::mem::take(&mut gradient.bands.after);
    cut.add(ctx.cut.get());
    let kinds = ctx.differs.get();
    if !kinds.is_empty() {
        spent.gs_differs += 1;
        spent.kinds = spent.kinds.union(kinds);
    }
    result?;
    // Under transparency the pieces and polygons of thin segments are one path, one fill at the
    // end (non-zero rule, row by row); for an 'all thin' stroke — at the pixel centre (expansion
    // 0). The path lives while the fill goes on: its memory is in the fill memory, the fill gets
    // the remainder of the limit.
    let Some((all, bytes)) = ctx.combined.borrow_mut().take() else {
        return Ok(());
    };
    if all.is_empty() {
        return Ok(());
    }
    let used = spent.fill.total().saturating_sub(work_start);
    let limits = Limits {
        work: s.fill_limits.work.saturating_sub(used),
        memory: s.fill_limits.memory.saturating_sub(bytes),
        ..*s.fill_limits
    };
    let rows = window.map(|(rows, _)| rows);
    let union = Path::device(all);
    let fill = crate::fill::Fill {
        rule: crate::fill::Rule::NonZero,
        coverage: if ctx.thin {
            crate::fill::Coverage::Center
        } else {
            crate::fill::Coverage::AnyPart
        },
        variant: Variant::Transparent,
        flatness: s.flatness,
        clip: s.clip,
        frame: s.frame,
        limits: &limits,
    };
    if let Some(search) = search {
        if !search.found.get() {
            let work = search.fill(&union, &fill, rows)?;
            // Unread today (no shortcut replays a search); kept so it never reads as 0.
            spent.need = spent
                .need
                .max(Need::within(s.fill_limits, &limits, work.need));
            let total = &mut spent.fill;
            total.edges = total.edges.saturating_add(work.edges);
            total.records = total.records.saturating_add(work.records);
            total.memory = total.memory.max(work.memory.saturating_add(bytes));
        }
        return Ok(());
    }
    let whole = ctx.whole.get();
    let cols = window.filter(|_| ctx.cut.get().cut).map(|(_, cols)| cols);
    let (runs, work, union_cut) = crate::fill::fill_common(&union, &fill, rows, whole, cols)?;
    spent.need = spent
        .need
        .max(Need::within(s.fill_limits, &limits, work.need));
    cut.add(union_cut);
    let total = &mut spent.fill;
    total.edges = total.edges.saturating_add(work.edges);
    total.records = total.records.saturating_add(work.records);
    total.memory = total.memory.max(work.memory.saturating_add(bytes));
    total.double = total.double.saturating_add(work.double);
    if runs.is_empty() {
        return Ok(());
    }
    out(&runs)
}

/// The stroke subpaths — to the stroker, through the dash if it is set.
#[allow(clippy::too_many_arguments)]
fn strokes(
    path: &Path,
    s: &Stroke<'_>,
    ctx: &Ctx<'_>,
    flat: &Flat,
    beyond: bool,
    reach: f64,
    tolerance: i64,
    pattern: Option<&Pattern<'_>>,
    gradient: &mut Gradient,
    spent: &mut StrokeWork,
    marks: Option<Marks<'_>>,
    out: &mut dyn FnMut(&Runs) -> Result<(), Error>,
) -> Result<(), Error> {
    let matrix = ctx.matrix;
    // The callback's lifetime shortened to the walker's (`&mut dyn` is invariant in it).
    let marks = marks.map(|(window, give)| -> Marks<'_> { (window, give) });
    let mut walker = Walker::new(ctx, gradient, spent, out, marks);
    let mut dasher;
    let stream: &mut dyn Stream = match pattern {
        Some(p) => {
            dasher = Dasher::new(p, matrix, s.cap, s.limits.segments, &mut walker);
            &mut dasher
        }
        None => &mut walker,
    };
    for sub in &path.subpaths {
        let places = |fix: fn(DPoint) -> P| {
            let Some(placer) = &ctx.placer else {
                return Places::Raw;
            };
            let points = Points {
                start: fix(sub.start),
                closed: sub.closed,
                items: &sub.items,
                fix,
            };
            let mut bands = ctx.bands.get();
            let places = placer.places(points, &mut bands);
            ctx.bands.set(bands);
            places
        };
        if !beyond {
            let view = View {
                start: fix(sub.start),
                closed: sub.closed,
                items: &sub.items,
                places: places(fix),
            };
            subpath(&view, flat, s.limits.segments, stream)?;
            continue;
        }
        let cut = Cut::new(s, reach, tolerance);
        // The count — before generation, without walking the points: each element, including the
        // points of distant curves outside the box; then two passes as a stream, without a copy.
        //
        let left = stream.left(s.limits.segments);
        stream.charge(cut.count(sub, flat, left), s.limits.segments)?;
        let scan = cut.scan(sub)?;
        // The dash of a cut path begins at the cut: such a subpath is not placed whole.
        let places = match pattern {
            Some(_) => (ctx.placer.as_ref()).map_or(Places::Raw, Placer::apart),
            None => places(|p| wide_fixed(sanitize(p))),
        };
        cut.emit(sub, &scan, flat, &places, stream)?;
    }
    walker.finish();
    Ok(())
}

/// The exact segment count of a curve (§9.1, `flatten::exact_count`) at the limit remainder `left`.
/// The exact count halves the curve at k > 10 — 2^(k−10) calls, in the branch `f == 0` of
/// `split_depth` inside ±2³¹ `fixed` k up to 25, beyond the gs limit (the R13 box) — up to ~45. It
/// is no less than 2^k: at each subdivision level the sum of the leaves is no less than 2^k.
/// Therefore at `k ≥ 63` or `2^k > left` the curve is certainly larger than the remainder: `Err`
/// with the lower bound 2^k, without counting.
///
/// The work of the subpath count: the sum is cut off as soon as it exceeds `left`, so the counted
/// curves together give no more than `left` plus one last (with 2^k ≤ `left`), and a curve has no
/// more calls than twice its leaves. Inside the gs working range a leaf is k = 10, 2^10 segments:
/// about 2^(k−9) calls per curve, in total no more than ~4·`left`/2^10 plus a constant per curve
/// (the `big` branch — a coefficient ≥ BIG ≈ 2^28.4 — for points within ±2³¹ `fixed` is removed by
/// division in a few levels). Beyond the gs limit (the R13 box) `big` holds longer and the leaves
/// are smaller: no more than ~2·`left` plus a constant per curve.
fn curve_pieces(p: &[P; 4], k: u32, left: u64) -> Result<u64, u64> {
    if k >= 63 {
        return Err(u64::MAX);
    }
    if (1u64 << k) > left {
        return Err(1u64 << k);
    }
    Ok(flatten::exact_count(p, k as i32))
}

/// One subpath: the segment count, then the pass; the dash carry — by a repeated walk.
fn subpath(view: &View<'_>, flat: &Flat, limit: u64, stream: &mut dyn Stream) -> Result<(), Error> {
    let left = stream.left(limit);
    stream.charge(flat.count(view, left), limit)?;
    stream.open(view.start, view.closed);
    flat.walk(view, &mut |step| stream.push(step))?;
    stream.close(&mut |out| flat.walk(view, out))
}

/// A point in the gs working range ±2²³ px and finite.
fn inside(p: DPoint) -> bool {
    let ok = |v: f64| (-FIXED_LIMIT..FIXED_LIMIT).contains(&v);
    ok(p.0) && ok(p.1)
}

/// Our own rule R13 item 1: a path with a point beyond ±2²³ px is cut in `f64` by the page box
/// extended by 2R; the place of the cut is a subpath break.
struct Cut {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    tolerance: i64,
}

/// ±∞ — ±2¹⁰⁰, NaN — 0.
fn sanitize(p: DPoint) -> DPoint {
    let fix = |v: f64| {
        if v.is_nan() {
            0.0
        } else if v.is_infinite() {
            v.signum() * 1_267_650_600_228_229_401_496_703_205_376.0
        } else {
            v
        }
    };
    (fix(p.0), fix(p.1))
}

/// Whether the stroke reaches the clip box (measurement Z7). The box of the path points (with the
/// control points of curves) in device pixels, extended by `hw · k` and by another 0.5 px
/// (`margin`: half of the pixels across a thin segment, [`super::thin_side`], and all of them again
/// for a stroke placed on the finished picture's pixels, [`Stroke::grid`]), strictly intersects the
/// outer clip box. `k` is the larger of the end (√2 for a square one, otherwise 1) and the join
/// (`M` for a miter, 2 for a triangular one, otherwise 1); the join does not extend a path of one
/// segment and a path where all subpaths are closed and all segments are axial. The extension along
/// an axis is the image of a circle of radius `hw · k`: `√(xx² + yx²)` along x, `√(xy² + yy²)`
/// along y; for a rotation and a non-uniform matrix not measured.
///
///
/// The measurement (72 ppi, `4 w`): a round point with the edge at −0.45 px erases the memory, at
/// −0.5 — not; a square end with the edge at −0.6 px erases, a flat one — not; a right angle at
/// `2.4 M` erases, at `1.5 M` — not; a path of one segment, a closed axial rectangle, `L` and `m l
/// h` at `10 M` — as without a join; two segments in a line, two subpaths of one segment, an open
/// rectangle, a closed triangle and rhombus, one curve — with `M`.
fn reaches_clip(
    path: &Path,
    (cap, join, miter): (super::Cap, Join, f32),
    m: &[f32; 6],
    (hw, margin): (f32, f64),
    clip: crate::PixelRect,
) -> bool {
    if clip.is_empty() {
        return false;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let mut add = |p: DPoint| {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    };
    let mut rectilinear = true;
    for sub in &path.subpaths {
        add(sub.start);
        rectilinear &= sub.closed;
        let mut last = sub.start;
        for item in &sub.items {
            match *item {
                Item::Line(q) => {
                    add(q);
                    rectilinear &= q.0 == last.0 || q.1 == last.1;
                    last = q;
                }
                Item::Curve(a, b, c) => {
                    add(a);
                    add(b);
                    add(c);
                    rectilinear = false;
                    last = c;
                }
            }
        }
    }
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        // Non-finite points — our own rule R13 further on.
        return true;
    }
    let single = matches!(path.subpaths.as_slice(), [sub] if matches!(sub.items.as_slice(), [Item::Line(_)]) && !sub.closed);
    let cap = if cap == super::Cap::Square {
        std::f64::consts::SQRT_2
    } else {
        1.0
    };
    let join = match join {
        _ if single || rectilinear => 1.0,
        Join::Miter => f64::from(miter.max(1.0)),
        Join::Triangle => 2.0,
        _ => 1.0,
    };
    let k = f64::from(hw) * cap.max(join);
    let axis = |a: f32, b: f32| (f64::from(a) * f64::from(a) + f64::from(b) * f64::from(b)).sqrt();
    let ex = k * axis(m[0], m[2]) + margin;
    let ey = k * axis(m[1], m[3]) + margin;
    // `0 w` with `M` beyond f32 — 0·∞ = NaN (principle 7: an error, not a quiet loss): the box is
    // not known — the stroke goes on.
    if !(ex.is_finite() && ey.is_finite()) {
        return true;
    }
    x1 + ex > f64::from(clip.x0)
        && x0 - ex < f64::from(clip.x1)
        && y1 + ey > f64::from(clip.y0)
        && y0 - ey < f64::from(clip.y1)
}

/// Whether a stroke of `path` with the width, cap, join and miter limit `pen` reaches a clip whose
/// outer box lies in `clip` by the test of [`run`] (`reaches_clip`). Where it does not, the stroke
/// under that clip is not drawn at all (§5.4, measurement Z7), whatever the area. `margin`: half
/// the pixels across a thin segment of the stroke ([`super::thin_side`]), and all of them again
/// where [`Stroke::grid`] is set. A matrix with ∞ or NaN answers true (the stroke ends before the
/// test).
pub fn stroke_reaches(
    path: &Path,
    pen: (f32, super::Cap, Join, f32),
    margin: f64,
    clip: crate::PixelRect,
) -> bool {
    let (width, cap, join, miter) = pen;
    let m = path.matrix();
    if m.iter().any(|v| !v.is_finite()) {
        return true;
    }
    reaches_clip(path, (cap, join, miter), &m, (half(width), margin), clip)
}

/// A point in `fixed` without a clamp: ⌊256·v + 0.5⌋.
fn wide_fixed(p: DPoint) -> P {
    (
        (p.0 * 256.0 + 0.5).floor() as i64,
        (p.1 * 256.0 + 0.5).floor() as i64,
    )
}

impl Cut {
    fn new(s: &Stroke<'_>, reach: f64, tolerance: i64) -> Cut {
        let ext = 2.0 * reach;
        Cut {
            x0: s.frame.x0 - ext,
            y0: s.frame.y0 - ext,
            x1: s.frame.x1 + ext,
            y1: s.frame.y1 + ext,
            tolerance,
        }
    }

    fn contains(&self, p: DPoint) -> bool {
        p.0 >= self.x0 && p.0 <= self.x1 && p.1 >= self.y0 && p.1 <= self.y1
    }

    /// The fractions [t0, t1] of the segment `p → q` inside the box (Liang–Barsky).
    fn clip(&self, p: DPoint, q: DPoint) -> Option<(f64, f64)> {
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for (pk, qk) in [
            (-dx, p.0 - self.x0),
            (dx, self.x1 - p.0),
            (-dy, p.1 - self.y0),
            (dy, self.y1 - p.1),
        ] {
            if pk == 0.0 {
                if qk < 0.0 {
                    return None;
                }
            } else {
                let r = qk / pk;
                if pk < 0.0 {
                    t0 = t0.max(r);
                } else {
                    t1 = t1.min(r);
                }
            }
        }
        (t0 <= t1).then_some((t0, t1))
    }

    /// The subpath elements in `f64` in order, with the closing one: a curve in the box — as a
    /// curve, with a control point beyond the box — as a polyline. `out` returned `false` — the
    /// walk stops.
    fn elements(
        &self,
        sub: &crate::path::Subpath,
        places: &Places<'_>,
        out: &mut dyn FnMut(DPoint, Elem) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        let mut places = places.clone();
        let mut line = |from, to| places.next(wide_fixed(from), wide_fixed(to));
        let start = sanitize(sub.start);
        let mut at = start;
        for item in &sub.items {
            match *item {
                Item::Line(q) => {
                    let q = sanitize(q);
                    let el = Elem {
                        line: line(at, q),
                        ..Elem::line(q)
                    };
                    if !out(at, el)? {
                        return Ok(());
                    }
                    at = q;
                }
                Item::Curve(a, b, c) => {
                    let (a, b, c) = (sanitize(a), sanitize(b), sanitize(c));
                    if [at, a, b, c].iter().all(|p| self.contains(*p)) {
                        let curve = Elem {
                            q: c,
                            controls: Some((a, b)),
                            close: false,
                            line: None,
                        };
                        if !out(at, curve)? {
                            return Ok(());
                        }
                    } else {
                        let far = [at, a, b, c];
                        let k = flatten::far_samples(&far, self.tolerance);
                        let n = 1u32 << k;
                        let mut from = at;
                        for i in 1..=n {
                            let point = if i == n {
                                c
                            } else {
                                flatten::far_point(&far, f64::from(i) / f64::from(n))
                            };
                            if !out(from, Elem::line(point))? {
                                return Ok(());
                            }
                            from = point;
                        }
                    }
                    at = c;
                }
            }
        }
        if sub.closed {
            let close = Elem {
                q: start,
                controls: None,
                close: true,
                line: line(at, start),
            };
            out(at, close)?;
        }
        Ok(())
    }

    /// What the box does with an element from `at` when the current piece is open or absent.
    fn act(&self, at: DPoint, el: &Elem, open: bool) -> Act {
        if el.controls.is_some() {
            return Act {
                begin: (!open).then_some(at),
                end: Some(el.q),
                open: true,
            };
        }
        let Some((t0, t1)) = self.clip(at, el.q) else {
            return Act {
                begin: None,
                end: None,
                open: false,
            };
        };
        let point = |t: f64| (at.0 + (el.q.0 - at.0) * t, at.1 + (el.q.1 - at.1) * t);
        Act {
            begin: (!open || t0 > 0.0).then(|| point(t0)),
            end: Some(if t1 < 1.0 { point(t1) } else { el.q }),
            open: t1 >= 1.0,
        }
    }

    /// The limit remainder is `left`: more than it — a lower bound without a full count
    /// ([`curve_pieces`]).
    ///
    fn count(&self, sub: &crate::path::Subpath, flat: &Flat, left: u64) -> u64 {
        let mut total = u64::from(sub.closed);
        let mut at = sanitize(sub.start);
        for item in &sub.items {
            let n = match *item {
                Item::Line(q) => {
                    at = sanitize(q);
                    1
                }
                Item::Curve(a, b, c) => {
                    let (a, b, c) = (sanitize(a), sanitize(b), sanitize(c));
                    let n = if [at, a, b, c].iter().all(|p| self.contains(*p)) {
                        let p = [wide_fixed(at), wide_fixed(a), wide_fixed(b), wide_fixed(c)];
                        match curve_pieces(&p, flat.samples(&p), left) {
                            Ok(n) => n,
                            Err(lower) => return total.saturating_add(lower),
                        }
                    } else {
                        1u64 << flatten::far_samples(&[at, a, b, c], self.tolerance)
                    };
                    at = c;
                    n
                }
            };
            total = total.saturating_add(n);
            // The sum is already greater than the remainder — do not count further.
            if total > left {
                return total;
            }
        }
        total
    }

    /// The first pass: whether the subpath is cut, where the piece from the start ends, whether the
    /// end is open — without writing.
    fn scan(&self, sub: &crate::path::Subpath) -> Result<Scan, Error> {
        let start = sanitize(sub.start);
        let mut open = self.contains(start);
        let mut scan = Scan {
            cut: !open,
            head: None,
            open: false,
        };
        let mut index = 0usize;
        self.elements(sub, &Places::Raw, &mut |at, el| {
            let act = self.act(at, &el, open);
            if act.begin.is_some() || !act.open {
                scan.cut = true;
            }
            if !act.open && scan.head.is_none() {
                scan.head = Some(index);
            }
            open = act.open;
            index += 1;
            Ok(true)
        })?;
        scan.open = open;
        Ok(scan)
    }

    /// The second pass: the pieces to the stroker as a stream. A closed subpath cut away from the
    /// start — the tail, then the head (from the start to the first exit) as one subpath.
    fn emit(
        &self,
        sub: &crate::path::Subpath,
        scan: &Scan,
        flat: &Flat,
        places: &Places<'_>,
        stream: &mut dyn Stream,
    ) -> Result<(), Error> {
        let start = sanitize(sub.start);
        let begins = self.contains(start);
        if !scan.cut {
            stream.open(wide_fixed(start), sub.closed);
            self.elements(sub, places, &mut |at, el| {
                feed(&mut |step| stream.push(step), flat, at, &el, el.q, el.close)?;
                Ok(true)
            })?;
            return stream.close(&mut |out| {
                self.elements(sub, places, &mut |at, el| {
                    feed(out, flat, at, &el, el.q, el.close)?;
                    Ok(true)
                })
            });
        }
        let merge = sub.closed && begins && scan.open;
        let mut open = begins;
        // The piece from the start is deferred to the end when merging.
        let mut deferred = merge;
        let mut active = begins && !merge;
        if active {
            stream.open(wide_fixed(start), false);
        }
        self.elements(sub, places, &mut |at, el| {
            let act = self.act(at, &el, open);
            if let Some(point) = act.begin {
                deferred = false;
                active = true;
                stream.open(wide_fixed(point), false);
            }
            if let Some(end) = act.end
                && !deferred
            {
                let from = act.begin.unwrap_or(at);
                feed(&mut |step| stream.push(step), flat, from, &el, end, false)?;
            }
            if !act.open {
                if active && !deferred {
                    stream.close(&mut |_| Ok(()))?;
                    active = false;
                }
                deferred = false;
            }
            open = act.open;
            Ok(true)
        })?;
        if !active {
            return Ok(());
        }
        if merge {
            // The head: from the start to the first exit.
            let last = scan.head.unwrap_or(0);
            let mut index = 0usize;
            let mut open = true;
            self.elements(sub, places, &mut |at, el| {
                let act = self.act(at, &el, open);
                if let Some(end) = act.end {
                    feed(&mut |step| stream.push(step), flat, at, &el, end, false)?;
                }
                open = act.open;
                index += 1;
                Ok(index <= last && act.open)
            })?;
        }
        // A cut subpath is open: no dash carry.
        stream.close(&mut |_| Ok(()))
    }
}

/// A walk element beyond the limit: the end, the control points of a curve in the box, the closing
/// one.
#[derive(Clone, Copy, Debug)]
struct Elem {
    q: DPoint,
    controls: Option<(DPoint, DPoint)>,
    close: bool,
    line: Option<Line>,
}

impl Elem {
    fn line(q: DPoint) -> Elem {
        Elem {
            q,
            controls: None,
            close: false,
            line: None,
        }
    }
}

/// The box's action on an element: the start of a new piece, the end of the part inside, whether
/// the piece is open after the element.
struct Act {
    begin: Option<DPoint>,
    end: Option<DPoint>,
    open: bool,
}

/// The result of the first pass.
struct Scan {
    cut: bool,
    /// The number of the element at which the piece from the start ends.
    head: Option<usize>,
    /// The end of the subpath inside the box.
    open: bool,
}

/// A part of an element to the sink: a segment to `end` or a whole curve (its `end` is the end);
/// `close` — the closing segment of a subpath not cut by the box.
fn feed(
    out: &mut Steps<'_>,
    flat: &Flat,
    from: DPoint,
    el: &Elem,
    end: DPoint,
    close: bool,
) -> Result<(), Error> {
    match el.controls {
        Some((a, b)) => {
            let p = [
                wide_fixed(from),
                wide_fixed(a),
                wide_fixed(b),
                wide_fixed(end),
            ];
            flat.curve(&p, out)
        }
        None => out(Step {
            e: wide_fixed(end),
            nf: false,
            close,
            line: el.line,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Our own rule R13: a segment through the box is cut, the parts outside the box are dropped; a
    /// closed subpath cut away from the start — the tail and the head as one piece.
    #[test]
    fn cut_scan_merges_tail_and_head() {
        let cut = Cut {
            x0: -10.0,
            y0: -10.0,
            x1: 110.0,
            y1: 110.0,
            tolerance: 256,
        };
        let sub = crate::path::Subpath {
            start: (50.0, 50.0),
            items: vec![
                Item::Line((1e12, 50.0)),
                Item::Line((1e12, 60.0)),
                Item::Line((50.0, 60.0)),
            ],
            closed: true,
        };
        let m = Matrix::new(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let flat = Flat::new(&m, 0.5, 256);
        let scan = cut.scan(&sub).unwrap();
        assert!(scan.cut && scan.open);
        assert_eq!(scan.head, Some(0));
        // The count — all elements with the closing one, outside the box too.
        assert_eq!(cut.count(&sub, &flat, u64::MAX), 4);
    }
}
