//! A walk over the subpath segments (§2 items 7–8): skipping zero ones and the marks (§11.1), the
//! width vectors (§3), adjustment (§5), the vertex type (§7.3), the start and end of a piece (§2),
//! painting a piece (§12) and thin segments (§4.2). The stream: a piece is built when the next
//! segment has arrived; for a closed subpath the first is kept.

mod placed;

use std::cell::{Cell, RefCell};

use super::adjust::{self, Target};
use super::geom::{Matrix, P, add, sub, trunc};
use super::grid::{Bands, Line, Placer};
use super::piece::{self, End, Outline, Seg, Shape, Start};
use super::record::Mark;
use super::thin;
use super::{Cap, Gradient, Join, Kind, Stroke, StrokeKinds, StrokeWork, charge};
use crate::fill::{Coverage, Fill, Reach, RowCut, Rows, Rule, Variant};
use crate::limits::{Error, Limits, Need, Work};
use crate::path::{Item, Path, Subpath};
use crate::region::{PixelRect, Runs};

/// The direction of a point and of a zero tangent — 1 px along device x at any `/Rotate` (§11.2,
/// §14).
const DOT: P = (256, 0);

/// The search of a stroke's first span ([`super::stroke_search`]).
#[derive(Clone, Copy)]
pub(crate) struct Search<'a> {
    /// A span was found.
    pub(crate) found: &'a Cell<bool>,
    /// The rows searched; `None`: every one.
    pub(crate) within: Rows,
    /// What takes the pixels that the search meets, for one that ends at no span
    /// ([`super::stroke_walk`]).
    pub(crate) seen: Option<&'a dyn Fn(&Runs) -> u64>,
}

impl Search<'_> {
    /// The search of one fill of the stroke, outside `rows`.
    pub(crate) fn fill(&self, path: &Path, fill: &Fill<'_>, rows: Rows) -> Result<Work, Error> {
        let Some(seen) = self.seen else {
            let (any, work) = crate::fill::fill_search(path, fill, rows, self.within)?;
            self.found.set(any);
            return Ok(work);
        };
        crate::fill::fill_walk(path, fill, self.within, &mut |runs| seen(runs))
    }
}

/// The constants of one stroke.
pub(crate) struct Ctx<'a> {
    pub(crate) s: &'a Stroke<'a>,
    pub(crate) matrix: Matrix,
    pub(crate) hw: f32,
    /// The whole stroke is thin (§4.1): zero width or non-zero thin for gs, under
    /// [`Ctx::thin_as_gs`].
    pub(crate) thin: bool,
    /// A non-zero width thin for gs goes by the thin path, as in gs: adjustment (ISO 32000-1
    /// §10.6.5: thinner than half a pixel — a single-pixel line), a Type 3 glyph (§10.6.4, last
    /// paragraph) or gs mode. Otherwise — in pieces (§10.6.4).
    pub(crate) thin_as_gs: bool,
    /// The pixels across a thin segment ([`super::thin_side`]).
    pub(crate) side: u8,
    pub(crate) check: f32,
    /// In the stroke the rule of the standard replaced the gs rule (a thin non-zero width without
    /// adjustment, the `a[0]` error, a fine dash, the gs adjustment with `/SA` unset):
    /// [`StrokeWork::gs_differs`]; the kinds of those rules ([`StrokeWork::kinds`]), empty if none.
    pub(crate) differs: Cell<StrokeKinds>,
    /// The clip box: the body of a thin segment is enumerated only in it.
    pub(crate) bounds: PixelRect,
    /// The flattening tolerance of the piece arcs.
    pub(crate) tolerance: i64,
    /// The common stroke path under transparency ([`crate::Variant::Transparent`]): the pieces
    /// and polygons of thin segments are not painted at once but accumulate by subpaths and are
    /// filled once at the end of the stroke; with it — its memory in bytes (the `memory` limit of
    /// the fill). `None` — without transparency.
    pub(crate) combined: RefCell<Option<(Vec<Subpath>, u64)>>,
    /// The window: its rows are every painting fill's; a piece or a thin segment that misses its
    /// rows or its columns is left out.
    pub(crate) window: crate::fill::Held,
    /// The facts of every piece, left out or not, for the fill of the common path.
    pub(crate) whole: Cell<crate::fill::Whole>,
    /// What the window left out of the stroke's fills, accumulated.
    pub(crate) cut: Cell<crate::fill::RowCut>,
    /// The piece fills search outside the rows of `window` ([`crate::fill_search`]) instead of
    /// building rows, and set the flag at a span.
    pub(crate) search: Option<Search<'a>>,
    /// The pixels of the finished picture its straight lines are placed on.
    pub(crate) placer: Option<Placer>,
    /// The last lines drawn, for those that touch them.
    pub(crate) bands: Cell<Bands>,
}

impl Ctx<'_> {
    /// The facts of one more fill, piece or thin segment.
    fn cuts(&self, one: RowCut) {
        let mut all = self.cut.get();
        all.add(one);
        self.cut.set(all);
    }
}

/// The marks entry ([`super::stroke_marks`]): the window in `fixed` (`[x0, y0, x1, y1]`, closed;
/// `None`: no window), the overhang that is left where the pieces are those of an outline
/// (`None`: the renderer's own) and the callback that takes each piece and thin segment instead
/// of a fill.
pub(crate) type Marks<'m> = (
    Option<[i64; 4]>,
    Option<&'m mut i64>,
    &'m mut dyn FnMut(Mark) -> Result<(), Error>,
);

/// Hand `mark` to the marks callback when its box `bounds` meets the window (with no window, every
/// mark); an empty box meets no window.
fn give(
    (window, _, out): &mut Marks<'_>,
    bounds: Option<[i64; 4]>,
    mark: impl FnOnce() -> Mark,
) -> Result<(), Error> {
    let meets = match (*window, bounds) {
        (None, _) => true,
        (Some(w), Some(b)) => b[0] <= w[2] && w[0] <= b[2] && b[1] <= w[3] && w[1] <= b[3],
        (Some(_), None) => false,
    };
    if meets { out(mark()) } else { Ok(()) }
}

/// A subpath segment after flattening and the dash: the end, the 'not first' mark and, for a 'dash
/// segment', the tangent (§10.3).
#[derive(Clone, Copy, Debug)]
struct Raw {
    o: P,
    e: P,
    nf: bool,
    tan: Option<P>,
    line: Option<Line>,
}

/// A segment left after skipping zero ones (§11.1).
#[derive(Clone, Copy, Debug)]
struct Eff {
    o: P,
    e: P,
    nf: bool,
    some: bool,
    tan: Option<P>,
    zero: bool,
    /// A point: the zero tangent replaced by the direction [`DOT`] (§10.5, §11.2).
    dot: bool,
    /// The place of its line; the points stay the path's own.
    line: Option<Line>,
}

/// A subpath segment on its way to the stroker: the end, 'not first', the closing one, and its
/// line's place where the subpath is placed ([`super::grid`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Step {
    pub(crate) e: P,
    pub(crate) nf: bool,
    pub(crate) close: bool,
    pub(crate) line: Option<Line>,
    /// How far an outline goes beyond the stroke where a dash begins or ends on the segment, of a
    /// solid line at the ends of its curve, in `fixed`; 0 for the renderer.
    pub(crate) over: i64,
}

/// What takes the segments of a subpath.
pub(crate) type Steps<'r> = dyn FnMut(Step) -> Result<(), Error> + 'r;

/// A repeated subpath walk.
pub(crate) type Replay<'r> = dyn FnMut(&mut Steps<'_>) -> Result<(), Error> + 'r;

/// The sink of subpath segments after flattening: the stroker or the dash before it.
pub(crate) trait Stream {
    /// A new subpath; whether it is closed is known at once.
    fn open(&mut self, start: P, closed: bool);
    fn push(&mut self, step: Step) -> Result<(), Error>;
    /// The end of the subpath; `replay` — a repeated walk (the dash carry, §10.3).
    fn close(&mut self, replay: &mut Replay<'_>) -> Result<(), Error>;
    /// The segment count per page before generation (R14): the `stroke_segments` limit.
    fn charge(&mut self, need: u64, limit: u64) -> Result<(), Error>;
    /// The remainder of the `stroke_segments` limit at the limit `limit`.
    fn left(&self, limit: u64) -> u64;
}

impl Stream for Walker<'_, '_> {
    fn open(&mut self, start: P, closed: bool) {
        self.begin(start, closed);
    }

    fn push(&mut self, step: Step) -> Result<(), Error> {
        self.tell(step.over);
        self.segment(step.e, step.nf, None, step.line)
    }

    fn close(&mut self, _replay: &mut Replay<'_>) -> Result<(), Error> {
        self.end()
    }

    fn charge(&mut self, need: u64, limit: u64) -> Result<(), Error> {
        charge("stroke_segments", &mut self.spent.segments, need, limit)
    }

    fn left(&self, limit: u64) -> u64 {
        limit.saturating_sub(self.spent.segments)
    }
}

/// The stroker of the subpaths of one stroke.
pub(crate) struct Walker<'w, 'a> {
    ctx: &'w Ctx<'a>,
    gradient: &'w mut Gradient,
    pub(crate) spent: &'w mut StrokeWork,
    out: &'w mut dyn FnMut(&Runs) -> Result<(), Error>,
    /// The marks entry ([`super::stroke_marks`]): pieces and thin segments go to its callback, no
    /// fill and no pixel runs.
    marks: Option<Marks<'w>>,
    pixels: Vec<thin::Span>,
    /// The work of the piece fills at the start of the stroke (`Work::total`): the remainder of the
    /// `work` limit is counted from it.
    work_start: u64,
    // Subpath.
    start: P,
    cur: P,
    closed: bool,
    raws: u64,
    all_zero: bool,
    pending: Option<Raw>,
    carry_first: bool,
    carry_some: bool,
    effective: u64,
    prev: Option<Seg>,
    first: Option<Seg>,
    /// The vertex type before `prev`.
    prev_end: Option<End>,
    /// The stroke contour box in `fixed` (the 'strokepath' contour — the pieces, the contours
    /// 'under the join' and the polygons of thin segments §17.4).
    contour: Option<[i64; 4]>,
    /// There was a thin segment without the flag (a thin line of §4.2): the contour box is in
    /// [`StrokeWork::thin_frame`].
    thin_plain: bool,
    /// A thin segment of an 'all thin' stroke, waiting for the next one or the end of the subpath:
    /// its end by `J` is known only then (zero segments after it are skipped, §11.1). The start,
    /// the end, the number, the start by `J`.
    thin_held: Option<(P, P, u64, bool)>,
    /// The place of the last segment, with a zero one.
    line: Option<Line>,
    /// The placed segment waiting for the next one, and the first of a closed subpath: its start
    /// is known only at the end.
    placed: Option<placed::Body>,
    placed_first: Option<placed::Body>,
}

impl<'w, 'a> Walker<'w, 'a> {
    /// The rule of the standard of `kind` replaced the gs rule ([`Ctx::differs`]).
    pub(crate) fn mark_differs(&self, kind: Kind) {
        self.ctx.differs.set(self.ctx.differs.get().with(kind));
    }

    /// gs mode ([`Stroke::gs`]).
    pub(crate) fn gs(&self) -> bool {
        self.ctx.s.gs
    }

    pub(crate) fn new(
        ctx: &'w Ctx<'a>,
        gradient: &'w mut Gradient,
        spent: &'w mut StrokeWork,
        out: &'w mut dyn FnMut(&Runs) -> Result<(), Error>,
        marks: Option<Marks<'w>>,
    ) -> Self {
        let work_start = spent.fill.total();
        Walker {
            ctx,
            gradient,
            spent,
            out,
            marks,
            pixels: Vec::new(),
            work_start,
            start: (0, 0),
            cur: (0, 0),
            closed: false,
            raws: 0,
            all_zero: true,
            pending: None,
            carry_first: false,
            carry_some: false,
            effective: 0,
            prev: None,
            first: None,
            prev_end: None,
            contour: None,
            thin_plain: false,
            thin_held: None,
            line: None,
            placed: None,
            placed_first: None,
        }
    }

    /// The end of the stroke: the contour box is in [`StrokeWork::thin_frame`] if the stroke had a
    /// thin line without the flag (in gs under a soft mask this is the box of the temporary
    /// group).
    pub(crate) fn finish(&mut self) {
        self.spent.thin_frame = if self.thin_plain { self.contour } else { None };
    }

    /// The pieces are those of an outline ([`Marks`]), not the renderer's own.
    fn outlined(&self) -> bool {
        matches!(self.marks, Some((_, Some(_), _)))
    }

    /// The outline goes `over` beyond the stroke: the largest is left to the caller ([`Marks`]).
    pub(crate) fn tell(&mut self, over: i64) {
        if let Some((_, Some(left), _)) = &mut self.marks {
            **left = over.max(**left);
        }
    }

    /// Extend the contour box by the box `f`.
    fn extend_contour(&mut self, f: [i64; 4]) {
        self.contour = Some(match self.contour {
            None => f,
            Some(c) => [
                c[0].min(f[0]),
                c[1].min(f[1]),
                c[2].max(f[2]),
                c[3].max(f[3]),
            ],
        });
    }

    /// A new subpath from the point `start`; whether it is closed is known at once.
    pub(crate) fn begin(&mut self, start: P, closed: bool) {
        self.start = start;
        self.cur = start;
        self.closed = closed;
        self.raws = 0;
        self.all_zero = true;
        self.pending = None;
        self.carry_first = false;
        self.carry_some = false;
        self.effective = 0;
        self.prev = None;
        self.first = None;
        self.prev_end = None;
        self.thin_held = None;
        self.line = None;
        self.placed = None;
        self.placed_first = None;
    }

    /// A segment to `e`; for a 'dash segment' — the tangent `tan`.
    pub(crate) fn segment(
        &mut self,
        e: P,
        nf: bool,
        tan: Option<P>,
        line: Option<Line>,
    ) -> Result<(), Error> {
        self.line = line;
        let raw = Raw {
            o: self.cur,
            e,
            nf,
            tan,
            line,
        };
        self.cur = e;
        self.raws += 1;
        if raw.o != raw.e {
            self.all_zero = false;
        }
        match self.pending.replace(raw) {
            Some(previous) => self.raw(previous, false),
            None => Ok(()),
        }
    }

    /// The end of the subpath: the last segment, a degenerate subpath (§11.2), the last piece.
    pub(crate) fn end(&mut self) -> Result<(), Error> {
        if let Some(last) = self.pending.take() {
            self.raw(last, true)?;
        }
        // The last segment of an 'all thin' stroke, followed only by zero ones (§11.1), — with the
        // end by `J`.
        if let Some((o, e, index, start)) = self.thin_held.take() {
            let closed = self.closed && !self.all_zero;
            self.thin(o, e, index >= 1, start, !closed, false)?;
        }
        if self.raws == 0 {
            return Ok(());
        }
        if self.effective == 0 {
            if self.ctx.s.cap != Cap::Round {
                return Ok(());
            }
            let pt = self.start;
            self.push(
                Eff {
                    o: pt,
                    e: pt,
                    nf: false,
                    some: false,
                    tan: Some(DOT),
                    zero: true,
                    dot: true,
                    line: self.line,
                },
                true,
            )?;
        }
        if let Some(last) = self.placed.take() {
            return self.place_last(last);
        }
        let Some(mut last) = self.prev.take() else {
            return Ok(());
        };
        let mut next = if self.closed && !self.all_zero {
            self.first
        } else {
            None
        };
        if let Some(next) = &mut next {
            placed::corner(&mut last, next);
        }
        let end = self.vertex(&last, next.as_ref());
        self.piece(&last, next.as_ref(), end, self.effective - 1, true)
    }

    /// Skipping zero segments with the marks carried over (§11.1); a zero-length 'dash segment'
    /// stays if it is the last in the subpath (§10.5).
    fn raw(&mut self, raw: Raw, last: bool) -> Result<(), Error> {
        if raw.o == raw.e {
            if let Some(tan) = raw.tan
                && last
            {
                let dot = tan == (0, 0);
                return self.push(
                    Eff {
                        o: raw.o,
                        e: raw.e,
                        nf: raw.nf,
                        some: raw.nf,
                        tan: Some(if dot { DOT } else { tan }),
                        zero: true,
                        dot,
                        line: raw.line,
                    },
                    last,
                );
            }
            if !raw.nf {
                self.carry_first = true;
            }
            if self.effective > 0 && raw.nf {
                self.carry_some = true;
            }
            return Ok(());
        }
        let mut nf = raw.nf;
        if self.carry_first {
            nf = false;
            self.carry_first = false;
        }
        let some = nf || self.carry_some;
        self.carry_some = false;
        self.push(
            Eff {
                o: raw.o,
                e: raw.e,
                nf,
                some,
                tan: raw.tan,
                zero: false,
                dot: false,
                line: raw.line,
            },
            last,
        )
    }

    /// A stroke segment: a thin stroke — at once (§4.2); otherwise the vectors, adjustment and the
    /// piece of the previous segment.
    fn push(&mut self, eff: Eff, last: bool) -> Result<(), Error> {
        let index = self.effective;
        self.effective += 1;
        if let Some(placer) = &self.ctx.placer {
            if eff.zero && last && index == 0 && self.dots() {
                return self.dot(eff.o, placer);
            }
            if let Some(line) = eff.line.filter(|line| !line.alone) {
                return self.place(eff, line, placer, index);
            }
        }
        if self.ctx.thin {
            let closed = self.closed && !self.all_zero;
            if let Some((o, e, i, start)) = self.thin_held.take() {
                self.thin(o, e, i >= 1, start, false, false)?;
            }
            let start = index == 0 && !closed;
            if last {
                let single = self.raws == 1 && (!self.closed || self.all_zero);
                return self.thin(eff.o, eff.e, index >= 1, start, !closed, single);
            }
            self.thin_held = Some((eff.o, eff.e, index, start));
            return Ok(());
        }
        let ctx = self.ctx;
        let u = eff.tan.unwrap_or(sub(eff.e, eff.o));
        let (c, mut p, thin_gs) = ctx.matrix.vectors(ctx.hw, u, ctx.s.reflected);
        // A width that rounds to nothing in `fixed` leaves a piece without area, and on a pixel
        // edge a vertical one painted no pixel; ISO 32000-2 §10.7.4: no shape disappears. The least
        // width that `fixed` holds instead. The bound: a matrix that flattens the width direction
        // never gives one.
        if p == (0, 0) && ctx.hw > 0.0 && u != (0, 0) && !ctx.thin_as_gs {
            let stretch = ctx.matrix.stretch();
            let mut hw = ctx.hw;
            while p == (0, 0) && f64::from(hw) * stretch < 1.0 && hw < f32::MAX / 2.0 {
                hw *= 2.0;
                p = ctx.matrix.vectors(hw, u, ctx.s.reflected).1;
            }
        }
        // An axial segment thin for gs with a non-uniform matrix (§3 item 6): with `thin_as_gs` —
        // by the thin path, as in gs; otherwise as a piece (ISO 32000-1 §10.6.4: the width is not
        // zero) and a divergence count.
        let mut thin = thin_gs && ctx.thin_as_gs;
        if thin_gs && !thin {
            self.mark_differs(Kind::Thin);
        }
        // With `/SA true` a segment under one pixel of the finished picture (ISO 32000-2 §10.7.5),
        // in any direction.
        thin |= ctx.side > 1 && ctx.matrix.thin_across(p, u, ctx.side);
        let mut e = eff.e;
        // §10.5: a zero 'dash segment' with a flat end — 1 px forward along the tangent.
        if eff.zero && !eff.dot && ctx.s.cap == Cap::Butt {
            let k = (256.0 / u.0.unsigned_abs().max(u.1.unsigned_abs()) as f64) as f32;
            e = add(
                eff.o,
                (
                    trunc(u.0 as f64 * f64::from(k)),
                    trunc(u.1 as f64 * f64::from(k)),
                ),
            );
        }
        let mut seg = Seg {
            o: eff.o,
            e,
            c,
            p,
            u,
            thin,
            nf: eff.nf,
            some: eff.some,
            across: None,
        };
        if index == 0 && eff.zero && !eff.dot && ctx.s.cap == Cap::Butt && self.outlined() {
            return self.zero_dash(&seg);
        }
        // §5.4: the start of the second and following segments of a subpath erases the memory.
        if index >= 1 {
            self.gradient.memory = None;
        }
        if let (Some(line), Some(placer)) = (eff.line, &ctx.placer) {
            // The recognizer of §5.4 is for lines that are not placed.
            self.gradient.memory = None;
            self.alone(line, &mut seg, placer);
        } else if !seg.thin {
            // The gs adjustment with `/SA` unset (below 150 ppi) — where it is applicable to the
            // segment (§5.1: the transverse vector is axial): a divergence count.
            if ctx.s.adjust != ctx.s.gs_adjust && (seg.p.0 == 0 || seg.p.1 == 0) {
                self.mark_differs(Kind::Adjust);
            }
            if ctx.s.adjust {
                let single = last && self.raws == 1 && (!self.closed || self.all_zero);
                let mut fired = false;
                let raw = (seg.o, seg.e, seg.p);
                self.gradient.memory = adjust::apply(
                    Target {
                        o: &mut seg.o,
                        e: &mut seg.e,
                        p: &mut seg.p,
                        u: seg.u,
                    },
                    ctx.s.cap == Cap::Butt,
                    self.gradient.memory,
                    single,
                    256,
                    &mut fired,
                );
                if ctx.placer.is_some() && ctx.side > 1 {
                    self.follow(raw, &mut seg);
                }
                if fired {
                    self.spent.gradient_after += 1;
                }
            } else {
                self.gradient.memory = None;
            }
        }
        match self.prev.take() {
            Some(mut prev) => {
                placed::corner(&mut prev, &mut seg);
                let end = self.vertex(&prev, Some(&seg));
                self.piece(&prev, Some(&seg), end, index - 1, false)?;
                self.prev_end = Some(end);
            }
            None => {
                if self.closed {
                    self.first = Some(seg);
                }
            }
        }
        self.prev = Some(seg);
        Ok(())
    }

    /// A dash of length 0 with butt ends in an outline: the line across the path, without area (ISO
    /// 32000-2, 8.5.3.2 and 8.4.3.3). The pixel along the path is the renderer's (10.7.4); its piece
    /// is counted as there, before the window, which holds a query to its budget.
    ///
    fn zero_dash(&mut self, s: &Seg) -> Result<(), Error> {
        let ctx = self.ctx;
        let shape = Shape {
            matrix: &ctx.matrix,
            cap: ctx.s.cap,
            check: ctx.check,
            r0: ctx.s.reflected,
        };
        let mut outline = Outline::default();
        piece::build(&mut outline, s, None, Start::Cap, End::Cap, &shape)?;
        charge(
            "stroke_edges",
            &mut self.spent.edges,
            outline.edges(ctx.tolerance),
            ctx.s.limits.edges,
        )?;
        self.spent.pieces += 1;
        let (a, b) = (add(s.o, s.p), sub(s.o, s.p));
        match self.marks.as_mut() {
            Some(marks) => {
                let reach = [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)];
                give(marks, Some(reach), || Mark::Thin(a, b))
            }
            None => Ok(()),
        }
    }

    /// The vertex type after `s` (§7.3).
    fn vertex(&self, s: &Seg, next: Option<&Seg>) -> End {
        let Some(next) = next else {
            return End::Cap;
        };
        let join = self.ctx.s.join;
        let jt = if next.nf && matches!(join, Join::Round | Join::None) {
            Join::Bevel
        } else {
            join
        };
        if jt == Join::None {
            return End::NoJoin;
        }
        if next.thin {
            return End::Butt;
        }
        if jt == Join::Round {
            return End::Join(Join::Round);
        }
        if s.nf && next.nf {
            return End::Arc;
        }
        End::Join(jt)
    }

    /// The piece of segment `s` number `index` (§2): start, end, the contour 'under the join',
    /// painting.
    fn piece(
        &mut self,
        s: &Seg,
        next: Option<&Seg>,
        end: End,
        index: u64,
        last: bool,
    ) -> Result<(), Error> {
        let closed = self.closed && !self.all_zero;
        let after_nojoin = self.prev_end == Some(End::NoJoin);
        let mut start = if index == 0 {
            if closed { Start::Butt } else { Start::Cap }
        } else if after_nojoin && !self.closed {
            Start::Cap
        } else {
            Start::Butt
        };
        if end == End::NoJoin {
            start = if closed && last {
                if index == 0 || after_nojoin {
                    Start::Cap
                } else {
                    Start::Butt
                }
            } else {
                Start::Cap
            };
        }
        if s.thin {
            let single = last && self.raws == 1 && (!self.closed || self.all_zero);
            let cap_last = matches!(end, End::Cap | End::NoJoin);
            let forget = self.effective >= 2;
            return self.thin(s.o, s.e, forget, start == Start::Cap, cap_last, single);
        }
        let ctx = self.ctx;
        let shape = Shape {
            matrix: &ctx.matrix,
            cap: ctx.s.cap,
            check: ctx.check,
            r0: ctx.s.reflected,
        };
        let mut outline = Outline::default();
        piece::build(&mut outline, s, next, start, end, &shape)?;
        let some = match next {
            Some(n) if !last => s.some || n.some,
            _ => s.some || self.carry_some,
        };
        if let Some(n) = next
            && some
            && !n.thin
            && !matches!(end, End::Cap | End::NoJoin)
        {
            piece::under(&mut outline, s, n, ctx.s.reflected)?;
        }
        if let Some(n) = next.filter(|n| n.nf)
            && matches!(end, End::Join(_) | End::Arc)
            && self.outlined()
        {
            piece::swept(&mut outline, s, n);
        }
        self.fill(outline)
    }

    //
    //
    fn fill(&mut self, outline: Outline) -> Result<(), Error> {
        let ctx = self.ctx;
        let edges = outline.edges(ctx.tolerance);
        charge(
            "stroke_edges",
            &mut self.spent.edges,
            edges,
            ctx.s.limits.edges,
        )?;
        if outline.beyond() {
            self.spent.beyond_gs = true;
        }
        super::record::push(&outline);
        self.spent.pieces += 1;
        if let Some(marks) = self.marks.as_mut() {
            return give(marks, outline.bounds(), || Mark::Piece(outline.snapshot()));
        }
        if let Some(f) = outline.bounds() {
            self.extend_contour(f);
            let mut whole = ctx.whole.get();
            whole.add(outline.subpaths_len(), (f[1], f[3]));
            ctx.whole.set(whole);
            if self.misses(&Reach::of(f)) {
                return Ok(());
            }
        }
        let subpaths = outline.subpaths();
        if let Some((all, bytes)) = ctx.combined.borrow_mut().as_mut() {
            // The memory of the common path: the subpath elements and the subpath record — twice,
            // for the growth of the subpath vector. The limit — before adding.
            //
            let more: u64 = subpaths
                .iter()
                .map(|sub| {
                    (sub.items.capacity() as u64)
                        .saturating_mul(size_of::<Item>() as u64)
                        .saturating_add(2 * size_of::<Subpath>() as u64)
                })
                .fold(0, u64::saturating_add);
            *bytes = bytes.saturating_add(more);
            let limit = ctx.s.fill_limits.memory;
            if *bytes > limit {
                return Err(Error::Limit {
                    what: "memory",
                    need: *bytes,
                    limit,
                });
            }
            // Compared with the room itself: its need is the bytes.
            self.spent.need.memory = self.spent.need.memory.max(*bytes);
            self.spent.fill.memory = self.spent.fill.memory.max(*bytes);
            all.extend(subpaths);
            return Ok(());
        }
        let path = Path::device(subpaths);
        // The remainder of the work limit given by the caller — less the work of the earlier pieces
        // of this stroke.
        let used = self.spent.fill.total().saturating_sub(self.work_start);
        let limits = Limits {
            work: ctx.s.fill_limits.work.saturating_sub(used),
            ..*ctx.s.fill_limits
        };
        let fill = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant: ctx.s.variant,
            flatness: ctx.s.flatness,
            clip: ctx.s.clip,
            frame: ctx.s.frame,
            limits: &limits,
        };
        let rows = ctx.window.map(|(rows, _)| rows);
        if let Some(search) = ctx.search {
            if !search.found.get() {
                let work = search.fill(&path, &fill, rows)?;
                // Unread today (no shortcut replays a search); kept so it never reads as 0.
                let need = Need::within(ctx.s.fill_limits, &limits, work.need);
                self.spent.need = self.spent.need.max(need);
                let total = &mut self.spent.fill;
                total.edges = total.edges.saturating_add(work.edges);
                total.records = total.records.saturating_add(work.records);
                total.memory = total.memory.max(work.memory);
            }
            return Ok(());
        }
        let (runs, work, cut) = crate::fill::fill_rows(&path, &fill, rows)?;
        // The piece ran under the room less the earlier pieces' work.
        let need = Need::within(ctx.s.fill_limits, &limits, work.need);
        self.spent.need = self.spent.need.max(need);
        ctx.cuts(cut);
        let total = &mut self.spent.fill;
        total.edges = total.edges.saturating_add(work.edges);
        total.records = total.records.saturating_add(work.records);
        total.memory = total.memory.max(work.memory);
        total.double = total.double.saturating_add(work.double);
        if runs.is_empty() {
            return Ok(());
        }
        (self.out)(&runs)
    }

    /// A piece or a thin segment with the box `reach` misses the window and is left out: a
    /// closed outline whose box misses a band gives its points winding number zero. A search
    /// asks for the uncut runs and leaves nothing out.
    fn misses(&self, reach: &Reach) -> bool {
        let out = self.ctx.search.is_none()
            && (self.ctx.window).is_some_and(|(rows, cols)| !reach.met(rows, cols));
        self.ctx.cuts(RowCut {
            cut: out,
            rows: None,
            reach: Some(*reach),
        });
        out
    }

    /// A thin segment `a → b`: the ends by `J` at the start (`cap_first`) and end (`cap_last`) of
    /// an open subpath, `single` — the only segment (adjustment along, §5.3), `forget` — a
    /// not-first segment: under transparency it erases the recognizer memory (§5.4). Under
    /// transparency — a polygon into the common stroke path ([`Walker::polygon`]); otherwise a thin
    /// line (§4.2) inside the clip, and the polygon box goes into the contour box
    /// ([`StrokeWork::thin_frame`]).
    fn thin(
        &mut self,
        a: P,
        b: P,
        forget: bool,
        cap_first: bool,
        cap_last: bool,
        single: bool,
    ) -> Result<(), Error> {
        let transparent = self.ctx.s.variant == Variant::Transparent;
        if a == b && self.dots() {
            return self.thin_dot(a, transparent);
        }
        let seg = self.polygon_seg(a, b, single, transparent, forget);
        if transparent {
            super::record::thin(a, b);
            return match seg {
                Some(seg) => self.polygon(&seg, cap_first, cap_last),
                None => Ok(()),
            };
        }
        if let Some(seg) = seg {
            self.frame(&seg, cap_first, cap_last);
        }
        super::record::thin(a, b);
        if let Some(marks) = self.marks.as_mut() {
            let reach = [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)];
            return give(marks, Some(reach), || Mark::Thin(a, b));
        }
        let mut bounds = self.ctx.bounds;
        if bounds.is_empty() {
            return Ok(());
        }
        let side = self.ctx.side;
        // The limit — before enumeration.
        charge(
            "stroke_thin_pixels",
            &mut self.spent.thin_pixels,
            thin::estimate(a, b, side, &bounds),
            self.ctx.s.limits.thin_pixels,
        )?;
        // The pixel of a row or a column is computed for it alone, so the list over the
        // window's rows is the whole list cut.
        let pad = if side > 1 { 128 * i64::from(side) } else { 0 };
        let (low, high) = ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)));
        let (low, high) = (sub(low, (pad, pad)), add(high, (pad, pad)));
        let reach = Reach::of([low.0, low.1, high.0, high.1]);
        if self.misses(&reach) {
            return Ok(());
        }
        let rows = match self.ctx.search {
            Some(search) => search.within,
            None => self.ctx.window.map(|(rows, _)| rows),
        };
        let (y0, y1) = (reach.rows.0.max(bounds.y0), reach.rows.1.min(bounds.y1));
        (self.ctx).cuts(RowCut::of(i64::from(y0), i64::from(y1), rows));
        if let Some((w0, w1)) = rows {
            bounds.y0 = bounds.y0.max(w0);
            bounds.y1 = bounds.y1.min(w1);
        }
        self.pixels.clear();
        thin::pixels(a, b, side, &bounds, &mut self.pixels);
        self.put_pixels()
    }

    /// What is left of [`Walker::pixels`] in the clip.
    fn put_pixels(&mut self) -> Result<(), Error> {
        if self.pixels.is_empty() {
            return Ok(());
        }
        let runs = self.ctx.s.clip.cut(&thin::runs(&mut self.pixels));
        if runs.is_empty() {
            return Ok(());
        }
        (self.out)(&runs)
    }

    /// The polygon of a thin segment: for a 'horizontal' one (|dx| > |dy|) the half-width is ½ px
    /// ([`Ctx::side`] times) in y and the extension the same in x, otherwise the reverse; adjustment —
    /// §5.2–§5.3 with F2 = 0. The polygon under transparency (`memory`) writes and erases the
    /// recognizer memory (§5.4) as a piece does; without it, it does not touch it. A zero-length
    /// segment with a non-round end — `None` (§11.2).
    fn polygon_seg(&mut self, o: P, e: P, single: bool, memory: bool, forget: bool) -> Option<Seg> {
        let ctx = self.ctx;
        if o == e && ctx.s.cap != Cap::Round {
            return None;
        }
        let (dx, dy) = sub(e, o);
        let wide = 128 * i64::from(ctx.side);
        let half = |v: i64| if v < 0 { -wide } else { wide };
        let c = if dx.abs() > dy.abs() {
            (half(dx), 0)
        } else {
            (0, half(dy))
        };
        let p = if ctx.s.reflected {
            (c.1, -c.0)
        } else {
            (-c.1, c.0)
        };
        let u = if o == e { c } else { (dx, dy) };
        let mut seg = Seg {
            o,
            e,
            c,
            p,
            u,
            thin: false,
            nf: false,
            some: false,
            across: None,
        };
        let flat = ctx.s.cap == Cap::Butt;
        // The gs adjustment with `/SA` unset (below 150 ppi) moves only a polygon with the flag
        // (without it a thin line is not adjusted, §17.6) and only an axial one: §17.4 item 2 —
        // across, if the transverse coordinate of the ends is one; along — also for an axial
        // one. There — a divergence count, as for a piece.
        if memory && ctx.s.adjust != ctx.s.gs_adjust && (o.0 == e.0 || o.1 == e.1) {
            self.mark_differs(Kind::Adjust);
        }
        if memory {
            if forget {
                self.gradient.memory = None;
            }
            if ctx.s.adjust {
                let mut fired = false;
                self.gradient.memory = adjust::apply(
                    Target {
                        o: &mut seg.o,
                        e: &mut seg.e,
                        p: &mut seg.p,
                        u,
                    },
                    flat,
                    self.gradient.memory,
                    single,
                    0,
                    &mut fired,
                );
                if fired {
                    self.spent.gradient_after += 1;
                }
            } else {
                self.gradient.memory = None;
            }
        } else if ctx.s.adjust {
            let mut fired = false;
            adjust::apply(
                Target {
                    o: &mut seg.o,
                    e: &mut seg.e,
                    p: &mut seg.p,
                    u,
                },
                flat,
                None,
                single,
                0,
                &mut fired,
            );
        }
        Some(seg)
    }

    /// The polygon of a thin segment: the ends by `J` only at the start and end of an open subpath,
    /// between segments — flat ends; into the common stroke path.
    fn polygon(&mut self, seg: &Seg, cap_first: bool, cap_last: bool) -> Result<(), Error> {
        let ctx = self.ctx;
        let shape = Shape {
            matrix: &ctx.matrix,
            cap: ctx.s.cap,
            check: ctx.check,
            r0: ctx.s.reflected,
        };
        let start = if cap_first { Start::Cap } else { Start::Butt };
        let end = if cap_last { End::Cap } else { End::Butt };
        let mut outline = Outline::default();
        piece::build(&mut outline, seg, None, start, end, &shape)?;
        self.fill(outline)
    }

    /// The box of the polygon of a thin segment — into the stroke contour box: the ends `o ± p`, `e
    /// ± p` and the extension `c` at line ends other than flat `J` (a half-circle of radius ½ px
    /// lies in the same box).
    fn frame(&mut self, seg: &Seg, cap_first: bool, cap_last: bool) {
        let ext = self.ctx.s.cap != Cap::Butt;
        let (o, e) = (
            if cap_first && ext {
                sub(seg.o, seg.c)
            } else {
                seg.o
            },
            if cap_last && ext {
                add(seg.e, seg.c)
            } else {
                seg.e
            },
        );
        for q in [add(o, seg.p), sub(o, seg.p), add(e, seg.p), sub(e, seg.p)] {
            self.extend_contour([q.0, q.1, q.0, q.1]);
        }
        self.thin_plain = true;
    }
}
