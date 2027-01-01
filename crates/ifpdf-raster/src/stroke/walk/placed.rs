//! Drawing the lines placed on the finished picture's pixels ([`crate::stroke::grid`]): the body of
//! each is a block of whole samples, the same in every way of painting; the corner of two lines is
//! the crossing of their places.

use super::super::geom::P;
use super::super::grid::{Band, Line, Placer, on, point};
use super::super::piece::{self, End, Outline, Seg, Shape, Start};
use super::super::{Cap, Join, Kind, charge};
use super::{Eff, Walker};
use crate::fill::{Reach, RowCut};
use crate::fixed::FIXED_LIMIT;
use crate::limits::{Error, check_need};
use crate::region::{Builder, PixelRect};

/// A segment of a placed line.
#[derive(Clone, Copy)]
pub(super) struct Body {
    line: Line,
    /// The ends along the line, on the path.
    o: i64,
    e: i64,
    /// Towards greater coordinates.
    up: bool,
    /// A dash without a length.
    zero: bool,
    start: Vertex,
    end: Vertex,
}

/// What a segment meets at its end.
#[derive(Clone, Copy)]
enum Vertex {
    /// Nothing: an end of the path or of a dash.
    Free,
    /// The next segment of its own line.
    On,
    /// A way back over itself.
    Turn,
    /// A line across, and its direction.
    Corner(Line, bool),
}

fn vertex(line: &Line, up: bool, (next, next_up): (&Line, bool)) -> Vertex {
    if line.across != next.across {
        Vertex::Corner(*next, next_up)
    } else if up == next_up {
        Vertex::On
    } else {
        Vertex::Turn
    }
}

/// `v` moved outwards to the edge of a sample.
fn out(v: i64, high: bool) -> i64 {
    v.saturating_add(if high { 255 } else { 0 }) & !255
}

/// Two segments placed by themselves that meet at a right angle end at the crossing of their
/// centres, on which their join is built. The first segment of a closed subpath is drawn before its
/// corner with the last is known: it starts where its path does, which lies in the line across.
pub(super) fn corner(before: &mut Seg, after: &mut Seg) {
    if let (Some(a), Some(b)) = (before.across, after.across)
        && a != b
    {
        let at = point(a, on(before.e, a), on(after.o, b));
        (before.e, after.o) = (at, at);
    }
}

impl Walker<'_, '_> {
    /// Where the raster is the picture, a line on its place is a rule of the standard over that of
    /// gs.
    pub(super) fn mark_width(&self) {
        if self.ctx.side == 1 {
            self.mark_differs(Kind::Width);
        }
    }

    /// The segment `seg` on the place `line` of its own: across itself on whole pixels and widened
    /// to a line that it touches; along itself as it was.
    pub(super) fn alone(&mut self, mut line: Line, seg: &mut Seg, placer: &Placer) {
        self.mark_width();
        let (axis, along) = (line.across, 1 - line.across);
        if !line.thin {
            let (o, e) = (on(seg.o, along), on(seg.e, along));
            let (a, b) = (on(seg.o, axis), on(seg.e, axis));
            let band = placer.band(&line, (a.min(b), a.max(b)), (o.min(e), o.max(e)));
            let mut bands = self.ctx.bands.get();
            let (from, to) = bands.meet(axis, band).drawn;
            self.ctx.bands.set(bands);
            (line.at, line.half) = ((from + to) / 2, (to - from) / 2);
        }
        let sign = if on(seg.u, along) < 0 { -1 } else { 1 };
        (seg.o, seg.e) = (
            point(axis, line.at, on(seg.o, along)),
            point(axis, line.at, on(seg.e, along)),
        );
        seg.c = point(axis, 0, sign * on(seg.c, along).saturating_abs());
        seg.p = self.across(point(axis, 0, sign * line.half));
        (seg.thin, seg.across) = (false, Some(axis));
    }

    /// The transverse vector of a segment with the vector `c` along it.
    fn across(&self, c: P) -> P {
        if self.ctx.s.reflected {
            (c.1, -c.0)
        } else {
            (-c.1, c.0)
        }
    }

    /// Whether a segment without a length is a dot of its own: with a round cap, where the raster
    /// is the picture and the stroke adjusts; a width of 0 has gs' rule.
    pub(super) fn dots(&self) -> bool {
        let ctx = self.ctx;
        ctx.side == 1 && ctx.s.adjust && !ctx.s.gs && ctx.s.cap == Cap::Round && ctx.hw > 0.0
    }

    /// The dot at `at` of a stroke of a pixel and wider: as many whole pixels across as its lines
    /// are thick, on the place of a line on both axes.
    pub(super) fn dot(&mut self, at: P, placer: &Placer) -> Result<(), Error> {
        self.mark_width();
        // As the adjustment of a round cap leaves it (§5.4).
        self.gradient.memory = None;
        let centre = (placer.place(0, at.0), placer.place(1, at.1));
        let seg = Seg {
            o: centre,
            e: centre,
            c: (placer.half(0), 0),
            p: self.across((placer.half(1), 0)),
            u: (256, 0),
            thin: false,
            nf: false,
            some: false,
            across: None,
        };
        let shape = Shape {
            matrix: &self.ctx.matrix,
            cap: Cap::Round,
            check: self.ctx.check,
            r0: self.ctx.s.reflected,
        };
        let mut outline = Outline::default();
        piece::build(&mut outline, &seg, None, Start::Cap, End::Cap, &shape)?;
        self.fill(outline)
    }

    /// A dot at `at` thinner than a pixel: the pixel that holds it. The rule of §4.3 finds none
    /// where the point is on the middle of a row.
    pub(super) fn thin_dot(&mut self, at: P, transparent: bool) -> Result<(), Error> {
        let ctx = self.ctx;
        self.mark_width();
        let (x, y) = (at.0 & !255, at.1 & !255);
        let frame = [x, y, x.saturating_add(256), y.saturating_add(256)];
        super::super::record::thin(at, at);
        if transparent {
            // The polygon of a round cap erases the memory (§5.4).
            self.gradient.memory = None;
            return self.fill(Outline::block(frame, ctx.s.reflected));
        }
        self.extend_contour(frame);
        self.thin_plain = true;
        if let Some(marks) = self.marks.as_mut() {
            let reach = [at.0, at.1, at.0, at.1];
            return super::give(marks, Some(reach), || super::Mark::Thin(at, at));
        }
        let bounds = ctx.bounds;
        if bounds.is_empty() {
            return Ok(());
        }
        charge(
            "stroke_thin_pixels",
            &mut self.spent.thin_pixels,
            super::thin::estimate(at, at, 1, &bounds),
            ctx.s.limits.thin_pixels,
        )?;
        if self.misses(&Reach::of([at.0, at.1, at.0, at.1])) {
            return Ok(());
        }
        let (row, col) = (at.1 >> 8, at.0 >> 8);
        let window = match ctx.search {
            Some(search) => search.within,
            None => ctx.window.map(|(rows, _)| rows),
        };
        ctx.cuts(RowCut::of(row, row + 1, window));
        let (y0, y1) = window.map_or((bounds.y0, bounds.y1), |(from, to)| {
            (bounds.y0.max(from), bounds.y1.min(to))
        });
        let holds = |v: i64, from: i32, to: i32| i64::from(from) <= v && v < i64::from(to);
        self.pixels.clear();
        if holds(row, y0, y1) && holds(col, bounds.x0, bounds.x1) {
            self.pixels.push((row, col, col + 1));
        }
        self.put_pixels()
    }

    /// The segment `eff` of the line `line`, the `index`-th of its subpath or dash.
    pub(super) fn place(
        &mut self,
        eff: Eff,
        line: Line,
        placer: &Placer,
        index: u64,
    ) -> Result<(), Error> {
        self.mark_width();
        let along = 1 - line.across;
        let (o, mut e) = (on(eff.o, along), on(eff.e, along));
        let u = match eff.tan {
            Some(tan) if on(tan, along) != 0 => on(tan, along),
            _ => e.saturating_sub(o),
        };
        let up = u >= 0;
        if eff.zero && !eff.dot && !line.thin && self.ctx.s.cap == Cap::Butt {
            // §10.5, as for a raw one.
            e = e.saturating_add(if up { 256 } else { -256 });
        }
        if !line.thin {
            // The recognizer of §5.4 is for lines that are not placed.
            self.gradient.memory = None;
        }
        let mut body = Body {
            line,
            o,
            e,
            up,
            zero: eff.zero,
            start: Vertex::Free,
            end: Vertex::Free,
        };
        if let Some(mut before) = self.placed.take() {
            before.end = vertex(&before.line, before.up, (&line, up));
            // The start meets the same corner from the other side.
            body.start = vertex(&line, up, (&before.line, before.up));
            if index == 1 && self.closed && !self.all_zero {
                self.placed_first = Some(before);
            } else {
                self.draw(&before, placer)?;
            }
        }
        self.placed = Some(body);
        Ok(())
    }

    /// The last segment of a subpath, and with it the first of a closed one.
    pub(super) fn place_last(&mut self, mut last: Body) -> Result<(), Error> {
        let Some(placer) = &self.ctx.placer else {
            return Ok(());
        };
        let first = self.placed_first.take();
        if let Some(first) = &first {
            last.end = vertex(&last.line, last.up, (&first.line, first.up));
        }
        self.draw(&last, placer)?;
        if let Some(mut first) = first {
            first.start = vertex(&first.line, first.up, (&last.line, last.up));
            self.draw(&first, placer)?;
        }
        Ok(())
    }

    /// D11 for a segment along an axis that is not placed and was at `raw` (the ends and the
    /// transverse vector) before the adjustment: `seg` is widened to meet a placed line before it.
    pub(super) fn follow(&mut self, (o, e, p): (P, P, P), seg: &mut Seg) {
        let axis = usize::from(p.0 == 0);
        let (across, along) = (on(o, axis), (on(o, 1 - axis), on(e, 1 - axis)));
        if on(p, 1 - axis) != 0 || on(e, axis) != across {
            return;
        }
        let (at, half) = (on(seg.o, axis), on(seg.p, axis).abs());
        let raw = on(p, axis).abs();
        let drawn = (out(at - half, false), out(at + half, true));
        let band = Band {
            raw: (across - raw, across + raw),
            along: (along.0.min(along.1), along.0.max(along.1)),
            drawn,
            placed: false,
        };
        let mut bands = self.ctx.bands.get();
        let (from, to) = bands.meet(axis, band).drawn;
        self.ctx.bands.set(bands);
        if (from, to) == drawn {
            return;
        }
        // The far edge stays; a unit over, where the sum is odd, lies on the line before.
        let (half, middle) = if from < drawn.0 {
            let far = at + half;
            let half = (far - from + 1) / 2;
            (half, far - half)
        } else {
            let far = at - half;
            let half = (to - far + 1) / 2;
            (half, far + half)
        };
        (seg.o, seg.e) = (point(axis, middle, along.0), point(axis, middle, along.1));
        seg.p = point(axis, on(p, axis).signum() * half, 0);
        if let Some(memory) = &mut self.gradient.memory {
            memory.redrawn(seg.o, seg.e, seg.p);
        }
    }

    /// Where the body ends at the vertex `v` whose path point is `raw`, and the cap there. `high`:
    /// the end of the greater coordinate.
    fn stop(
        &self,
        (line, placer): (&Line, &Placer),
        v: Vertex,
        raw: i64,
        high: bool,
    ) -> (i64, Cap) {
        let s = self.ctx.s;
        let along = 1 - line.across;
        let cap = match v {
            Vertex::On => return (raw, Cap::Butt),
            Vertex::Corner(next, _) => {
                let cap = if s.join == Join::None && !line.thin && !next.thin {
                    s.cap
                } else {
                    Cap::Butt
                };
                return (next.at, cap);
            }
            _ if line.thin => Cap::Butt,
            Vertex::Turn if s.join == Join::Round => Cap::Round,
            Vertex::Turn => Cap::Butt,
            Vertex::Free => s.cap,
        };
        let at = match cap {
            _ if !line.long => raw,
            Cap::Butt => placer.end(along, raw, high),
            _ => placer.centre(along, raw),
        };
        (at, cap)
    }

    /// The segment with its caps and the corner at its end.
    fn draw(&mut self, body: &Body, placer: &Placer) -> Result<(), Error> {
        let ctx = self.ctx;
        let (line, along) = (&body.line, 1 - body.line.across);
        let half = placer.half(along);
        let (start, start_cap) = self.stop((line, placer), body.start, body.o, !body.up);
        let (end, end_cap) = self.stop((line, placer), body.end, body.e, body.up);
        let (mut lo, mut hi) = if body.up { (start, end) } else { (end, start) };
        let mut reach = |cap: Cap, high: bool| {
            if cap == Cap::Square {
                if high {
                    hi = hi.saturating_add(half);
                } else {
                    lo = lo.saturating_sub(half);
                }
            }
        };
        reach(start_cap, !body.up);
        reach(end_cap, body.up);
        if body.zero && line.thin {
            // A dash without a length: a pixel along the line too, as [`thin::pixels`] has a point.
            //
            // [`thin::pixels`]: super::thin::pixels
            let side = 256 * i64::from(ctx.side);
            lo = body.o.saturating_add((side - 256) / 2) & !255;
            lo = lo.saturating_add(256 - side);
            hi = lo.saturating_add(side);
        }
        let shape = |cap: Cap| Shape {
            matrix: &ctx.matrix,
            cap,
            check: ctx.check,
            r0: ctx.s.reflected,
        };
        // A segment without a length at `at`: what a cap and a join are built on.
        let seg = |line: &Line, at, up: bool, extent: i64| {
            let sign = if up { 1 } else { -1 };
            let c = point(line.across, 0, sign * extent);
            let p = if ctx.s.reflected {
                (c.1, -c.0)
            } else {
                (-c.1, c.0)
            };
            let half = |v: i64| v.signum() * line.half;
            Seg {
                o: at,
                e: at,
                c,
                p: (half(p.0), half(p.1)),
                u: point(line.across, 0, sign * 256),
                thin: false,
                nf: false,
                some: false,
                across: None,
            }
        };
        let mut join = None;
        if let Vertex::Corner(next, up) = body.end {
            let at = point(line.across, line.at, next.at);
            let (own, other) = (
                seg(line, at, body.up, next.half),
                seg(&next, at, up, line.half),
            );
            let full = line.thin
                || next.thin
                || ctx.s.join == Join::Miter && piece::mitred(&own, &other, &shape(Cap::Butt));
            if full {
                // The whole crossing, whatever is left of the body.
                lo = lo.min(next.at - next.half);
                hi = hi.max(next.at + next.half);
            } else if ctx.s.join != Join::None {
                join = Some((own, other));
            }
        }
        if lo < hi {
            self.block(line, (out(lo, false), out(hi, true)))?;
        }
        for (at, cap, first) in [(start, start_cap, true), (end, end_cap, false)] {
            if matches!(cap, Cap::Butt | Cap::Square) {
                continue;
            }
            let seg = seg(line, point(line.across, line.at, at), body.up, half);
            let ends = if first {
                (Start::Cap, End::Butt)
            } else {
                (Start::Butt, End::Cap)
            };
            let mut outline = Outline::default();
            piece::build(&mut outline, &seg, None, ends.0, ends.1, &shape(cap))?;
            self.fill(outline)?;
        }
        if let Some((own, other)) = join {
            let mut outline = Outline::default();
            let end = End::Join(ctx.s.join);
            let shape = shape(Cap::Butt);
            piece::build(&mut outline, &own, Some(&other), Start::Butt, end, &shape)?;
            self.fill(outline)?;
        }
        Ok(())
    }

    /// The whole samples from `from` to `to` along the line and across it: at once as spans, or as
    /// the same rectangle into the common path of a transparent stroke.
    fn block(&mut self, line: &Line, (from, to): (i64, i64)) -> Result<(), Error> {
        let ctx = self.ctx;
        let limit = (FIXED_LIMIT * 256.0) as i64;
        let hold = |v: i64| v.clamp(-limit, limit - 256);
        let (across, along) = (
            (hold(line.at - line.half), hold(line.at + line.half)),
            (hold(from), hold(to)),
        );
        let (cols, rows) = if line.across == 0 {
            (across, along)
        } else {
            (along, across)
        };
        if cols.0 >= cols.1 || rows.0 >= rows.1 {
            return Ok(());
        }
        let frame = [cols.0, rows.0, cols.1, rows.1];
        if self.marks.is_some() || ctx.combined.borrow().is_some() {
            return self.fill(Outline::block(frame, ctx.s.reflected));
        }
        self.spent.pieces += 1;
        self.extend_contour(frame);
        self.thin_plain |= line.thin;
        let sample = |v: i64| (v >> 8) as i32;
        let mut rect = PixelRect {
            x0: sample(cols.0),
            y0: sample(rows.0),
            x1: sample(cols.1),
            y1: sample(rows.1),
        }
        .intersect(&ctx.bounds);
        let steps = if line.across == 0 {
            i64::from(rect.y1) - i64::from(rect.y0)
        } else {
            i64::from(rect.x1) - i64::from(rect.x0)
        };
        charge(
            "stroke_thin_pixels",
            &mut self.spent.thin_pixels,
            steps.max(0) as u64 + 2,
            ctx.s.limits.thin_pixels,
        )?;
        let reach = Reach::of([frame[0], frame[1], frame[2] - 1, frame[3] - 1]);
        if self.misses(&reach) {
            return Ok(());
        }
        let window = match ctx.search {
            Some(search) => search.within,
            None => ctx.window.map(|(rows, _)| rows),
        };
        ctx.cuts(RowCut::of(rect.y0.into(), rect.y1.into(), window));
        if let Some((from, to)) = window {
            rect.y0 = rect.y0.max(from);
            rect.y1 = rect.y1.min(to);
        }
        if rect.is_empty() {
            return Ok(());
        }
        let height = rect.y1.abs_diff(rect.y0) as usize;
        if !line.thin {
            // A row costs a record, as in the fill that paints a line which is not placed.
            let total = &mut self.spent.fill;
            total.records = total.records.saturating_add(height as u64);
            let used = total.total().saturating_sub(self.work_start);
            let need = &mut self.spent.need.work;
            check_need("work", used, ctx.s.fill_limits.work, need)?;
        }
        let mut b = Builder::sized(rect.y0, (height, height));
        let mut buf: Vec<(i64, i64)> = Vec::with_capacity(1);
        for row in rect.y0..rect.y1 {
            buf.push((i64::from(rect.x0), i64::from(rect.x1)));
            b.row(row, &mut buf);
        }
        let (runs, price) = ctx.s.clip.cut_paid(&b.finish());
        if !line.thin {
            let total = &mut self.spent.fill;
            total.records = total.records.saturating_add(price);
        }
        if runs.is_empty() {
            return Ok(());
        }
        (self.out)(&runs)
    }
}

#[cfg(test)]
mod tests {
    use crate::path::{DPoint, Item, Path, Subpath};
    use crate::stroke::{Grid, stroke_area};
    use crate::{
        Area, Cap, Dash, Frame, Gradient, Join, Limits, PixelRect, Runs, Stroke, StrokeLimits,
        StrokeWork, Variant,
    };

    const SIDE: i32 = 400;
    const PAGE: PixelRect = PixelRect {
        x0: 0,
        y0: 0,
        x1: SIDE,
        y1: SIDE,
    };
    const GRID: Grid = Grid {
        picture: PAGE,
        clip: PAGE,
        whole: true,
    };
    const FRACTIONS: [f64; 4] = [0.0, 0.25, 0.5, 0.75];

    /// A subpath through the points, in pixels of the finished picture (4 samples).
    fn sub(points: &[DPoint], closed: bool) -> Subpath {
        let at = |p: &DPoint| (p.0 * 4.0, p.1 * 4.0);
        Subpath {
            start: at(&points[0]),
            items: points[1..].iter().map(|p| Item::Line(at(p))).collect(),
            closed,
        }
    }

    fn turned(points: &[DPoint], turn: bool) -> Vec<DPoint> {
        let axis = |p: &DPoint| if turn { (p.1, p.0) } else { *p };
        points.iter().map(axis).collect()
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<DPoint> {
        vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
    }

    /// The samples of strokes of `width` pixels with `/SA true`, one after another, k 4.
    fn paint(subs: &[Subpath], width: f32, clip: &Area, edit: &dyn Fn(&mut Stroke<'_>)) -> Runs {
        worked(subs, width, clip, edit).0
    }

    /// [`paint`] and its work.
    fn worked(
        subs: &[Subpath],
        width: f32,
        clip: &Area,
        edit: &dyn Fn(&mut Stroke<'_>),
    ) -> (Runs, StrokeWork) {
        let frame = Frame::new(400, 400).unwrap();
        let mut stroke = Stroke {
            width: 4.0 * width,
            cap: Cap::Butt,
            join: Join::Miter,
            miter: 10.0,
            dash: None,
            adjust: true,
            gs_adjust: true,
            gs: false,
            glyph: false,
            output_pixel: 4,
            grid: Some(GRID),
            flatness: 1.0,
            variant: Variant::Opaque,
            reflected: true,
            clip,
            frame: &frame,
            fill_limits: &Limits::default(),
            limits: &StrokeLimits::default(),
        };
        edit(&mut stroke);
        let (mut memory, mut work) = (Gradient::default(), StrokeWork::default());
        let mut all: Vec<Runs> = Vec::new();
        for sub in subs {
            let path = Path::device(vec![sub.clone()]);
            all.push(stroke_area(&path, &stroke, &mut memory, &mut work).unwrap());
        }
        let mut pixels: Vec<(i64, i64)> = Vec::new();
        for runs in &all {
            for (row, spans) in runs.rows() {
                for s in spans {
                    pixels.extend((s[0]..s[1]).map(|c| (i64::from(row), i64::from(c))));
                }
            }
        }
        (Runs::from_pixels(&mut pixels), work)
    }

    /// A placed line cut by a complex clip pays an eighth of a record for each segment it writes.
    ///
    #[test]
    fn a_placed_line_cut_by_a_complex_clip_is_paid() {
        let spans: Vec<[i32; 2]> = (0..200).map(|k| [2 * k, 2 * k + 1]).collect();
        let bars = Area::Runs(Runs::from_bands(&mut [((0, SIDE), &spans)]));
        let line = [sub(&[(0.0, 50.0), (100.0, 50.0)], false)];
        let (runs, work) = worked(&line, 25.0, &bars, &|_| ());
        assert_eq!(runs.spans(), 200 * 100);
        let (_, plain) = worked(&line, 25.0, &Area::Rect(bars.outer()), &|_| ());
        assert_eq!(work.fill.records, plain.fill.records + 200 * 100 / 8);
    }

    fn whole(subs: &[Subpath], width: f32, edit: &dyn Fn(&mut Stroke<'_>)) -> Runs {
        paint(subs, width, &Area::Rect(PAGE), edit)
    }

    /// The samples of pixel rectangles `[x0, y0, x1, y1)`.
    fn pixels(rects: &[[i32; 4]]) -> Runs {
        let mut all = Vec::new();
        for [x0, y0, x1, y1] in rects {
            for y in 4 * y0..4 * y1 {
                all.extend((4 * x0..4 * x1).map(|x| (i64::from(y), i64::from(x))));
            }
        }
        Runs::from_pixels(&mut all)
    }

    /// T2. Under a pixel: the pixels of the stroke at k 1, each a block of 4 × 4 samples, corners
    /// too; from a pixel on a whole number of pixels. An opaque and a transparent stroke paint the
    /// same samples.
    #[test]
    fn placed_line_is_whole_pixels() {
        let clear = |s: &mut Stroke<'_>| s.variant = Variant::Transparent;
        let blown = |runs: &Runs| {
            let mut all = Vec::new();
            for (row, spans) in runs.rows() {
                all.extend(spans.iter().map(|s| [s[0], row, s[1], row + 1]));
            }
            pixels(&all)
        };
        for f in FRACTIONS {
            for turn in [false, true] {
                let line = turned(&[(10.3, 20.0 + f), (40.8, 20.0 + f)], turn);
                for width in [0.0, 0.6] {
                    let got = whole(&[sub(&line, false)], width, &|_| {});
                    // The same page at k 1: a pixel is a sample.
                    let small: Vec<DPoint> = line.iter().map(|p| (p.0 / 4.0, p.1 / 4.0)).collect();
                    let one = whole(&[sub(&small, false)], width / 4.0, &|s| s.output_pixel = 1);
                    assert_eq!(got, blown(&one), "{width} at {f}, {turn}");
                    assert_eq!(got.count(), 31 * 16);
                }
                for (width, n) in [(1.0, 1), (1.5, 2)] {
                    let got = whole(&[sub(&line, false)], width, &|_| {});
                    let b = got.bounds().unwrap();
                    let across = if turn { b.x1 - b.x0 } else { b.y1 - b.y0 };
                    assert_eq!(across, 4 * n, "{width} at {f}, {turn}");
                }
                for width in [0.0, 0.6, 1.0, 1.5] {
                    let subs = [sub(&line, false)];
                    assert_eq!(
                        whole(&subs, width, &|_| {}),
                        whole(&subs, width, &clear),
                        "{width} at {f}, {turn}: transparent"
                    );
                }
            }
            let frame = [sub(&rect(10.0 + f, 10.0 + f, 20.0 + f, 20.0 + f), true)];
            for join in [Join::Round, Join::Bevel] {
                let got = whole(&frame, 0.0, &|s| s.join = join);
                assert_eq!(
                    got,
                    pixels(&[
                        [10, 10, 21, 11],
                        [10, 20, 21, 21],
                        [10, 10, 11, 21],
                        [20, 10, 21, 21]
                    ])
                );
                for width in [0.0, 1.0, 2.0] {
                    let edit = |s: &mut Stroke<'_>| s.join = join;
                    let both = |s: &mut Stroke<'_>| {
                        s.join = join;
                        clear(s);
                    };
                    assert_eq!(whole(&frame, width, &edit), whole(&frame, width, &both));
                }
            }
        }
    }

    /// T3. A cell of a table, 8 pixels and more: as a rectangle or four lines in either direction
    /// the same whole pixels; `2 w` with flat ends leaves the document's notch, one pixel a corner.
    #[test]
    fn cell_of_lines_has_whole_corners() {
        for f in FRACTIONS {
            let (x0, y0, x1, y1) = (10.0 + f, 10.0 + f, 18.0 + f, 30.0 + f);
            let ring = rect(x0, y0, x1, y1);
            let side = |i: usize, back: bool| {
                let (a, b) = (ring[i], ring[(i + 1) % 4]);
                sub(&if back { [b, a] } else { [a, b] }, false)
            };
            for (width, n, cap) in [
                (1.0, 1, Cap::Butt),
                (2.0, 2, Cap::Butt),
                (2.0, 2, Cap::Square),
            ] {
                // The first pixel of a line at 10 + f.
                let at = if n == 2 && f < 0.5 { 9 } else { 10 };
                let (r, b) = (at + 8 + n, at + 20 + n);
                let frame = [
                    [at, at, r, at + n],
                    [at, b - n, r, b],
                    [at, at, at + n, b],
                    [r - n, at, r, b],
                ];
                let edit = |s: &mut Stroke<'_>| s.cap = cap;
                assert_eq!(whole(&[sub(&ring, true)], width, &edit), pixels(&frame));
                let notched = [
                    [at + 1, at, r - 1, at + n],
                    [at + 1, b - n, r - 1, b],
                    [at, at + 1, at + n, b - 1],
                    [r - n, at + 1, r, b - 1],
                ];
                let want = if n == 2 && cap == Cap::Butt {
                    pixels(&notched)
                } else {
                    pixels(&frame)
                };
                for back in [false, true] {
                    let sides: Vec<Subpath> = (0..4).map(|i| side(i, back)).collect();
                    let got = whole(&sides, width, &edit);
                    assert_eq!(got, want, "{width} {cap:?} at {f}, back {back}");
                }
            }
        }
        let speck = [sub(&rect(10.4, 10.4, 10.5, 10.5), true)];
        assert_eq!(whole(&speck, 1.0, &|_| {}), pixels(&[[10, 10, 11, 11]]));
    }

    /// T5. The dash is that of the path: along the line the samples of `grid: None`, across it one
    /// pixel; a dash around a corner has a full corner; short lines are drawn as the same dashes.
    #[test]
    fn dashes_keep_their_places() {
        const THREE: Dash<'_> = Dash {
            array: &[12.0, 12.0],
            phase: 0.0,
        };
        let columns = |runs: &Runs| {
            let mut all: Vec<[i32; 2]> = runs.rows().flat_map(|(_, s)| s.to_vec()).collect();
            all.sort_unstable();
            all.dedup();
            all
        };
        let line = [sub(&[(10.0, 20.25), (40.0, 20.25)], false)];
        let placed = whole(&line, 1.0, &|s| s.dash = Some(THREE));
        let raw = whole(&line, 1.0, &|s| (s.dash, s.grid) = (Some(THREE), None));
        assert_eq!(columns(&placed), columns(&raw));
        assert_eq!(placed.bounds().map(|b| (b.y0, b.y1)), Some((80, 84)));

        // 10.6 to 20.6 pixels, the dash 9 to 12 pixels from the start goes around the corner.
        let frame = [sub(&rect(10.6, 10.6, 20.6, 20.6), true)];
        let got = whole(&frame, 1.0, &|s| {
            s.dash = Some(Dash {
                array: &[12.0, 24.0],
                phase: 0.0,
            });
        });
        let corner = got.clip_rect(&PixelRect {
            x0: 70,
            y0: 0,
            x1: 100,
            y1: 60,
        });
        let mut want = Vec::new();
        for y in 40..44 {
            want.extend((78..84).map(|x| (y, x)));
        }
        // The raw end, 12 pixels along: y = 12.6 pixels, 50.4 samples.
        for y in 44..51 {
            want.extend((80..84).map(|x| (y, x)));
        }
        assert_eq!(corner, Runs::from_pixels(&mut want));

        let pieces: Vec<Subpath> = (0..8)
            .map(|i| 10.25 + 3.25 * f64::from(i))
            .map(|x| sub(&[(x, 20.25), (x + 2.0, 20.25)], false))
            .collect();
        let line = [sub(&[(10.25, 20.25), (35.25, 20.25)], false)];
        const SAME: Dash<'_> = Dash {
            array: &[8.0, 5.0],
            phase: 0.0,
        };
        for width in [0.0, 1.0] {
            assert_eq!(
                whole(&pieces, width, &|_| {}),
                whole(&line, width, &|s| s.dash = Some(SAME)),
                "{width}"
            );
        }
    }

    /// The box of a clip in pixels, with the grid that knows it.
    fn clipped(x0: f64, y0: f64, x1: f64, y1: f64) -> PixelRect {
        let at = |v: f64| (4.0 * v) as i32;
        PixelRect {
            x0: at(x0),
            y0: at(y0),
            x1: at(x1),
            y1: at(y1),
        }
    }

    /// T6. A gradient of touching strokes stays solid: between two placed lines and beside those
    /// that the edge of the clip keeps where they are.
    #[test]
    fn touching_strokes_stay_solid() {
        for start in FRACTIONS {
            let y = |i: i32| 10.0 + start + 1.3 * f64::from(i);
            let subs: Vec<Subpath> = (0..40)
                .map(|i| sub(&[(10.0, y(i)), (40.0, y(i))], false))
                .collect();
            let clip = clipped(12.0, y(0).ceil(), 38.0, y(39).floor());
            let got = paint(&subs, 1.3, &Area::Rect(clip), &|s| {
                s.grid = Some(Grid { clip, ..GRID });
            });
            assert_eq!(got, Runs::from_rect(&clip), "{start}");
        }
    }

    /// T6. The same for the other ways to hatch: one path to and fro, any cap, a closed or doubled
    /// line, lines of unequal length, lines that overlap, frames one inside another.
    #[test]
    fn hatched_area_stays_solid() {
        for (start, turn) in FRACTIONS.iter().flat_map(|f| [(f, false), (f, true)]) {
            for (width, pitch) in [(1.3, 1.3), (1.3, 1.17), (1.45, 1.45), (2.4, 2.4)] {
                let y = |i: i32| 10.0 + start + pitch * f64::from(i);
                let one = |i: i32, x1: f64, back: &[DPoint], closed| {
                    let mut line = vec![(10.0, y(i)), (x1, y(i))];
                    line.extend(back);
                    sub(&turned(&line, turn), closed)
                };
                let each = |go: &dyn Fn(i32) -> Subpath| (0..24).map(go).collect::<Vec<_>>();
                let zigzag: Vec<DPoint> = (0..24)
                    .flat_map(|i| {
                        let (a, b) = ((10.0, y(i)), (40.0, y(i)));
                        if i % 2 == 0 { [a, b] } else { [b, a] }
                    })
                    .collect();
                let plain = each(&|i| one(i, 40.0, &[], false));
                for (name, subs, cap) in [
                    (
                        "zigzag",
                        vec![sub(&turned(&zigzag, turn), false)],
                        Cap::Butt,
                    ),
                    ("2 J", plain.clone(), Cap::Square),
                    ("1 J", plain, Cap::Round),
                    ("m l h", each(&|i| one(i, 40.0, &[], true)), Cap::Butt),
                    (
                        "m l l",
                        each(&|i| one(i, 40.0, &[(10.0, y(i))], false)),
                        Cap::Butt,
                    ),
                    (
                        "a triangle",
                        each(&|i| one(i, 40.0 + f64::from(i), &[], false)),
                        Cap::Butt,
                    ),
                ] {
                    let got = whole(&subs, width, &|s| s.cap = cap);
                    // Between the middles of the first line and the last, clear of the ends.
                    let (from, to) = ((4.0 * y(0)) as i32, (4.0 * y(23)) as i32);
                    let inside = PixelRect {
                        x0: if turn { from } else { 60 },
                        y0: if turn { 60 } else { from },
                        x1: if turn { to } else { 140 },
                        y1: if turn { 140 } else { to },
                    };
                    assert_eq!(
                        got.clip_rect(&inside),
                        Runs::from_rect(&inside),
                        "{name}, {width} each {pitch} at {start}, {turn}"
                    );
                }
                let frame = |i: i32| sub(&rect(y(i), y(i), 90.0 - y(i), 90.0 - y(i)), true);
                let got = whole(&(0..10).map(frame).collect::<Vec<_>>(), width, &|_| {});
                let (from, to) = ((4.0 * y(0)) as i32, (4.0 * y(9)) as i32);
                for (y0, y1) in [(from, to), (360 - to, 360 - from)] {
                    let inside = PixelRect {
                        x0: 160,
                        y0,
                        x1: 200,
                        y1,
                    };
                    assert_eq!(
                        got.clip_rect(&inside),
                        Runs::from_rect(&inside),
                        "frames, {width} each {pitch} at {start}"
                    );
                }
            }
        }
    }

    /// T7. At the picture's edge a line steps in; along an edge of its clip nothing moves.
    #[test]
    fn edges_of_picture_and_clip() {
        // The picture: 50 × 50 pixels of the raster's 100.
        let grid = Grid {
            picture: clipped(0.0, 0.0, 50.0, 50.0),
            clip: PAGE,
            whole: true,
        };
        let edit = |s: &mut Stroke<'_>| s.grid = Some(grid);
        for turn in [false, true] {
            let at = |v: f64| [sub(&turned(&[(10.0, v), (30.0, v)], turn), false)];
            let strip = if turn {
                [49, 10, 50, 31]
            } else {
                [10, 49, 31, 50]
            };
            for width in [0.0, 1.0] {
                assert_eq!(whole(&at(50.0), width, &edit), pixels(&[strip]), "{width}");
            }
            let outside = whole(&at(50.5), 1.0, &edit);
            assert!(outside.clip_rect(&grid.picture).is_empty());
        }

        let own = |s: &mut Stroke<'_>, clip: PixelRect| s.grid = Some(Grid { clip, ..GRID });
        for f in FRACTIONS {
            let (y0, y1) = (30.0 + f, 50.0 + f);
            for width in [0.0, 1.0] {
                for outside in [0.0, 0.5] {
                    // Two cells with the border x = 40 + f.
                    for (x0, x1) in [(20.0 + f, 40.0 + f), (40.0 + f, 60.0 + f)] {
                        let o = outside;
                        let clip = clipped(x0 - o, y0 - o, x1 + o, y1 + o);
                        let cell = [sub(&rect(x0, y0, x1, y1), true)];
                        let area = Area::Rect(clip);
                        assert_eq!(
                            paint(&cell, width, &area, &|s| own(s, clip)),
                            paint(&cell, width, &area, &|s| s.grid = None),
                            "{width} at {f}, clip {outside} outside"
                        );
                    }
                }
                let clip = clipped(20.0, 20.0, 60.0, 60.0);
                let line = [sub(&[(30.0, 22.0 + f), (50.0, 22.0 + f)], false)];
                let got = paint(&line, width, &Area::Rect(clip), &|s| own(s, clip));
                assert_eq!(got, pixels(&[[30, 22, 51, 23]]), "{width} at {f}");
            }
        }
        // `1 w` that touches the clip from outside: its place at 39.75 would be inside.
        let clip = clipped(20.0, 20.25, 60.0, 60.0);
        let line = [sub(&[(30.0, 19.75), (50.0, 19.75)], false)];
        let area = Area::Rect(clip);
        assert_eq!(
            paint(&line, 1.0, &area, &|s| own(s, clip)),
            paint(&line, 1.0, &area, &|s| s.grid = None)
        );
    }
}
