//! Under smoothing (`Stroke::output_pixel` over 1) the straight lines of a stroke of width 0 or
//! with `/SA true` stand on the pixels of the finished picture (ISO 32000-2 10.7.5: "the line
//! width and the coordinates of a stroke shall automatically be adjusted"). Here: which subpaths,
//! how thick, where; [`super::walk`] draws.
//!
//! A pixel is one of the finished picture, `side` × `side` samples; `fixed` counts 1/256 sample. An
//! axis is 0 for x, 1 for y; a line is named by the axis across it: a vertical one is `across` 0.

use super::geom::{Matrix, P};
use crate::path::{DPoint, Item};
use crate::region::PixelRect;

/// The pixels of the finished picture for one stroke ([`super::Stroke::grid`]), in pixels of this
/// raster, counted from the whole page's corner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Grid {
    /// The finished picture; its corner is where the blocks of the averaging start. It can begin
    /// before the raster and end past it.
    pub picture: PixelRect,
    /// The box of the stroke's whole clip, whatever the window. A side on or past the picture's
    /// is no edge; for a side on the raster's own the caller gives one outside the picture.
    pub clip: PixelRect,
}

/// The shortest line in pixels whose free ends stand on pixels too: dashes cut by hand into short
/// strokes keep their gaps.
const LONG: i64 = 8;

/// The most straight lines of a subpath that may be shorter than a pixel.
const FEW: usize = 4;

/// Coordinates past it are off every raster and are held there, so sums fit `i64`.
const FAR: i64 = 1 << 50;

/// A line on its place.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Line {
    /// The centre across the line; [`Line::at`] ± [`Line::half`] are edges of pixels.
    pub(crate) at: i64,
    pub(crate) half: i64,
    /// The axis across the line.
    pub(crate) across: usize,
    /// Under a pixel wide before the adjustment.
    pub(crate) thin: bool,
    /// The free ends stand on pixels.
    pub(crate) long: bool,
}

/// What a line covers, before the placing or the adjustment and after.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Band {
    /// Across itself before it.
    pub(crate) raw: (i64, i64),
    /// Along itself, on the path.
    pub(crate) along: (i64, i64),
    /// Across itself as drawn, in whole samples.
    pub(crate) drawn: (i64, i64),
    /// Placed; otherwise a line that its subpath keeps where it is.
    pub(crate) placed: bool,
}

/// A line and whether a fill, an image or text came after it.
type Last = Option<(Band, bool)>;

/// The last two lines of a pixel and wider across each axis: a frame has two. An area drawn as
/// touching strokes stays solid: a line whose band touches that of one of them, where the places
/// of the two leave a gap, is widened to meet it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Bands {
    /// By the axis across the line, the later first.
    last: ((Last, Last), (Last, Last)),
    /// Lines widened to meet one from before a fill, an image or text.
    pub(crate) after: u64,
}

/// What the rounding to `fixed` can open between two bands that touch in the document: a unit for
/// each truncated half width, a half for each coordinate.
const SLACK: i64 = 3;

impl Bands {
    /// `band`, the next line across `axis`, as it is drawn.
    pub(crate) fn meet(&mut self, axis: usize, mut band: Band) -> Band {
        // How far two spans overlap, below zero the distance between them.
        let common = |a: (i64, i64), b: (i64, i64)| a.1.min(b.1).saturating_sub(a.0.max(b.0));
        let (later, earlier) = on(self.last, axis);
        for (last, event) in [later, earlier].into_iter().flatten() {
            // Two lines that are not placed are the recognizer's alone ([`super::adjust`]).
            if (last.placed || band.placed)
                && common(last.raw, band.raw) >= -SLACK
                && common(last.along, band.along) > SLACK
                && common(last.drawn, band.drawn) < 0
            {
                if band.drawn.0 > last.drawn.1 {
                    band.drawn.0 = last.drawn.1;
                } else {
                    band.drawn.1 = last.drawn.0;
                }
                self.after += u64::from(event);
            }
        }
        self.keep(axis, band);
        band
    }

    fn keep(&mut self, axis: usize, band: Band) {
        let last = if axis == 0 {
            &mut self.last.0
        } else {
            &mut self.last.1
        };
        *last = (Some((band, false)), last.0);
    }

    /// A fill, an image or text came.
    pub(crate) fn event(&mut self) {
        let (x, y) = &mut self.last;
        for (_, event) in [&mut x.0, &mut x.1, &mut y.0, &mut y.1]
            .into_iter()
            .flatten()
        {
            *event = true;
        }
    }
}

/// The value of `p` on `axis`.
pub(crate) fn on<T>(p: (T, T), axis: usize) -> T {
    if axis == 0 { p.0 } else { p.1 }
}

/// The point or vector with `a` on `axis` and `b` on the other one.
pub(crate) fn point(axis: usize, a: i64, b: i64) -> P {
    if axis == 0 { (a, b) } else { (b, a) }
}

/// A line's thickness by the axis across it.
#[derive(Clone, Copy, Debug)]
struct Pen {
    /// In pixels.
    n: i64,
    thin: bool,
    /// Half of the band before the adjustment, in `fixed`: at least half a pixel.
    raw: f64,
}

/// The grid of one stroke.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placer {
    /// A pixel in `fixed`.
    pixel: i64,
    /// By axis, as the two below.
    pens: (Pen, Pen),
    /// The picture in `fixed`.
    picture: ((i64, i64), (i64, i64)),
    /// The edges of the clip strictly inside the picture.
    clip: ([Option<i64>; 2], [Option<i64>; 2]),
    dashed: bool,
}

impl Placer {
    /// `thin`: the whole stroke is thin ([`Matrix::thin_everywhere`]); `dashed`: the free ends stay
    /// where they are.
    pub(crate) fn new(
        grid: &Grid,
        m: &Matrix,
        (hw, side): (f32, u8),
        thin: bool,
        dashed: bool,
    ) -> Placer {
        let pixel = 256 * i64::from(side.max(1));
        let pen = |a: f32, b: f32| {
            let (a, b) = (f64::from(a), f64::from(b));
            let width = 2.0 * f64::from(hw) * (a * a + b * b).sqrt() / f64::from(side.max(1));
            // A half that f32 leaves a hair below goes up as an exact one does.
            let near = width + (-20f64).exp2();
            let thin = thin || near < 1.0;
            Pen {
                n: if thin { 1 } else { (near + 0.5).floor() as i64 },
                thin,
                raw: width.max(1.0) * pixel as f64 / 2.0,
            }
        };
        let axis = |a: i32, b: i32| (256 * i64::from(a), 256 * i64::from(b));
        let (page, clip) = (&grid.picture, &grid.clip);
        let picture = (axis(page.x0, page.x1), axis(page.y0, page.y1));
        let edges = |(from, to): (i64, i64), (a, b): (i64, i64)| {
            [a, b].map(|v| (from < v && v < to).then_some(v))
        };
        Placer {
            pixel,
            pens: (pen(m.xx, m.yx), pen(m.xy, m.yy)),
            picture,
            clip: (
                edges(picture.0, axis(clip.x0, clip.x1)),
                edges(picture.1, axis(clip.y0, clip.y1)),
            ),
            dashed,
        }
    }

    fn pen(&self, axis: usize) -> Pen {
        on(self.pens, axis)
    }

    /// Half the thickness of a line across `axis`.
    pub(crate) fn half(&self, axis: usize) -> i64 {
        self.pen(axis).n * self.pixel / 2
    }

    /// The first pixel edge on `axis` at or before `v`, moved by `n` halves of a pixel.
    fn floor(&self, axis: usize, v: i64, n: i64) -> i64 {
        let origin = on(self.picture, axis).0;
        let twice = 2 * (v.clamp(-FAR, FAR) - origin) + n * self.pixel;
        origin + twice.div_euclid(2 * self.pixel) * self.pixel
    }

    /// The centre of the line across `axis` at `v`: the nearest place, on a tie the one to the
    /// right and down.
    pub(crate) fn centre(&self, axis: usize, v: i64) -> i64 {
        self.floor(axis, v, 1 - self.pen(axis).n) + self.half(axis)
    }

    /// A flat free end at `v` on the axis `axis` along the line, its `high` or its low one: with a
    /// crossing line an odd number of pixels thick it covers the pixel that holds it.
    pub(crate) fn end(&self, axis: usize, v: i64, high: bool) -> i64 {
        if self.pen(axis).n % 2 == 1 {
            self.floor(axis, v, 0) + if high { self.pixel } else { 0 }
        } else {
            self.floor(axis, v, 1)
        }
    }

    /// The centre of a line across `axis` at `v`, one pixel further in where the line reaches the
    /// picture and its place is wholly outside.
    fn place(&self, axis: usize, v: i64) -> i64 {
        let (at, half, pen) = (self.centre(axis, v), self.half(axis), self.pen(axis));
        let (from, to) = on(self.picture, axis);
        let reaches = if pen.thin {
            from <= v && v <= to
        } else {
            let v = v as f64;
            (v + pen.raw).min(to as f64) - (v - pen.raw).max(from as f64) >= 128.0
        };
        if from >= to || !reaches {
            at
        } else if at + half <= from {
            at + self.pixel
        } else if at - half >= to {
            at - self.pixel
        } else {
            at
        }
    }

    /// An edge of the clip runs along the line across `axis` at `v`, as near as placing can move
    /// the line: such a border may be drawn again by a neighbour under its own clip.
    fn cut(&self, axis: usize, v: i64) -> bool {
        let near = self.pen(axis).raw + self.pixel as f64;
        on(self.clip, axis)
            .iter()
            .flatten()
            .any(|edge| ((edge - v.clamp(-FAR, FAR)) as f64).abs() < near)
    }

    fn line(&self, run: &Run) -> Line {
        Line {
            at: self.place(run.across, run.hi),
            half: self.half(run.across),
            across: run.across,
            thin: self.pen(run.across).thin,
            // The unit: both ends are rounded to `fixed`.
            long: !self.dashed && run.length().saturating_add(1) >= LONG * self.pixel,
        }
    }

    /// What `line`, the place of `run`, covers.
    fn band(&self, line: &Line, run: &Run) -> Band {
        let raw = self.pen(run.across).raw as i64;
        Band {
            raw: (run.lo.saturating_sub(raw), run.hi.saturating_add(raw)),
            along: run.along,
            drawn: (line.at - line.half, line.at + line.half),
            placed: true,
        }
    }

    /// The places of the lines of a subpath, `None` where it stays as it is: a curve or a slant in
    /// it, short stairs, an edge of its clip along one of its lines. Whole or not at all, so a
    /// placed line never meets one that is not.
    pub(crate) fn lines<'a>(&'a self, points: Points<'a>) -> Option<Lines<'a>> {
        let (mut count, mut short, mut at) = (0usize, false, 0usize);
        let mut ends: Option<(Run, Run)> = None;
        let holds = |run: &Run| run.hi.saturating_sub(run.lo) <= 1 && !self.cut(run.across, run.hi);
        let is_short = |run: &Run| run.length().saturating_add(1) < self.pixel;
        while at < points.len() {
            let run = points.run(at)?;
            at = run.next;
            // The first and the last are looked at below: they can be one line.
            if let Some((_, last)) = &ends
                && count > 1
            {
                if !holds(last) {
                    return None;
                }
                short |= is_short(last);
            }
            count += 1;
            ends = Some((ends.map_or(run, |(first, _)| first), run));
        }
        let (first, last) = ends?;
        let joint =
            (points.closed && count > 1 && (first.across, first.up) == (last.across, last.up))
                .then(|| Run {
                    lo: first.lo.min(last.lo),
                    hi: first.hi.max(last.hi),
                    along: (
                        first.along.0.min(last.along.0),
                        first.along.1.max(last.along.1),
                    ),
                    ..first
                });
        let (first, last) = (joint.unwrap_or(first), joint.unwrap_or(last));
        if !(holds(&first) && holds(&last)) {
            return None;
        }
        short |= is_short(&first) || is_short(&last);
        if short && count - usize::from(joint.is_some()) > FEW {
            return None;
        }
        Some(Lines {
            placer: self,
            points,
            joint: joint.map(|run| (self.line(&run), run)),
            bands: Bands::default(),
            at: 0,
            next: 0,
            line: None,
        })
    }
}

/// A run of segments of one direction along an axis.
#[derive(Clone, Copy, Debug)]
struct Run {
    across: usize,
    /// Towards greater coordinates.
    up: bool,
    /// The coordinates across: the least and the greatest.
    lo: i64,
    hi: i64,
    /// Where it begins and ends along itself, the lesser coordinate first.
    along: (i64, i64),
    /// The first segment after it.
    next: usize,
}

impl Run {
    fn length(&self) -> i64 {
        self.along.1.saturating_sub(self.along.0)
    }
}

/// The points of a subpath in `fixed`: 0 is the start, `i` + 1 the end of the segment `i`.
#[derive(Clone, Copy)]
pub(crate) struct Points<'a> {
    pub(crate) start: P,
    pub(crate) closed: bool,
    pub(crate) items: &'a [Item],
    pub(crate) fix: fn(DPoint) -> P,
}

impl Points<'_> {
    /// The segments, with the closing one.
    fn len(&self) -> usize {
        self.items.len() + usize::from(self.closed)
    }

    /// `None` for the end of a curve.
    fn at(&self, i: usize) -> Option<P> {
        match i.checked_sub(1).map(|i| self.items.get(i)) {
            Some(Some(Item::Line(q))) => Some((self.fix)(*q)),
            Some(Some(Item::Curve(..))) => None,
            None | Some(None) => Some(self.start),
        }
    }

    /// The straight line that begins with the segment `from`, segments without a length passed
    /// over; `None`: there is none.
    fn run(&self, from: usize) -> Option<Run> {
        let mut p = self.at(from)?;
        let mut run: Option<Run> = None;
        for i in from..self.len() {
            let q = self.at(i + 1)?;
            if p == q {
                run = run.map(|run| Run { next: i + 1, ..run });
                continue;
            }
            let (dx, dy) = (q.0.saturating_sub(p.0), q.1.saturating_sub(p.1));
            let (across, along) = if dy.abs() <= 1 && dx.abs() > dy.abs() {
                (1, dx)
            } else if dx.abs() <= 1 && dy.abs() > dx.abs() {
                (0, dy)
            } else {
                return None;
            };
            let (a, b) = (on(p, across), on(q, across));
            let (from, to) = (on(p, 1 - across), on(q, 1 - across));
            let old = match run {
                None => Run {
                    across,
                    up: along > 0,
                    lo: a,
                    hi: a,
                    along: (from, from),
                    next: i,
                },
                Some(run) if (run.across, run.up) == (across, along > 0) => run,
                Some(_) => return run,
            };
            run = Some(Run {
                lo: old.lo.min(b),
                hi: old.hi.max(b),
                along: (old.along.0.min(to), old.along.1.max(to)),
                next: i + 1,
                ..old
            });
            p = q;
        }
        run
    }
}

/// The lines of a placed subpath, segment by segment.
#[derive(Clone)]
pub(crate) struct Lines<'a> {
    placer: &'a Placer,
    points: Points<'a>,
    /// The line through the start of a closed subpath, after its first segment as it is drawn.
    joint: Option<(Line, Run)>,
    /// The lines before the line of now.
    bands: Bands,
    at: usize,
    /// The first segment after the line of now.
    next: usize,
    line: Option<Line>,
}

impl Lines<'_> {
    /// The line of the next segment.
    pub(crate) fn next(&mut self) -> Option<Line> {
        if self.at >= self.next {
            self.line = self.points.run(self.at).map(|run| {
                self.next = run.next;
                match self.joint {
                    Some((line, whole)) if self.at == 0 => {
                        let line = self.meet(line, &whole);
                        self.joint = Some((line, whole));
                        line
                    }
                    // Its end is drawn as its beginning was.
                    Some((line, whole)) if run.next == self.points.len() => {
                        if !line.thin {
                            self.bands
                                .keep(line.across, self.placer.band(&line, &whole));
                        }
                        line
                    }
                    _ => self.meet(self.placer.line(&run), &run),
                }
            });
        }
        self.at += 1;
        self.line
    }

    /// The place `line` of `run`, widened to the line before it (D11).
    fn meet(&mut self, line: Line, run: &Run) -> Line {
        if line.thin {
            return line;
        }
        let band = self.placer.band(&line, run);
        let (from, to) = self.bands.meet(line.across, band).drawn;
        Line {
            at: (from + to) / 2,
            half: (to - from) / 2,
            ..line
        }
    }

    /// The lines are drawn after `bands`; what they leave for the next subpath. Every walk of the
    /// subpath starts from the same `bands`, so a line has one place in all of them.
    pub(crate) fn follow(&mut self, bands: Bands) -> Bands {
        self.bands = bands;
        if self.placer.pens.0.thin && self.placer.pens.1.thin {
            return bands;
        }
        let mut lines = self.clone();
        while lines.next < lines.points.len() {
            lines.at = lines.next;
            if lines.next().is_none() {
                break;
            }
        }
        lines.bands
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placer(w: (f32, f32), k: u8, d: i32) -> Placer {
        let picture = PixelRect {
            x0: 0,
            y0: d,
            x1: 400 * i32::from(k),
            y1: d + 400 * i32::from(k),
        };
        let grid = Grid {
            picture,
            clip: picture,
        };
        // The width is 1; the matrix makes `w.0` pixels of a vertical line, `w.1` of a horizontal.
        let k32 = f32::from(k);
        let m = Matrix::new(&[w.0 * k32, 0.0, 0.0, -w.1 * k32, 0.0, 0.0]);
        Placer::new(&grid, &m, (0.5, k), false, false)
    }

    /// D3, D4: the thickness in whole pixels and the first pixel of a line at 10 + 0, .25, .5, .75
    /// pixels, counted from the picture's corner; the other axis has a width of its own.
    #[test]
    fn thickness_and_place() {
        let table = [
            (0.0, 1, [10, 10, 10, 10]),
            (0.1, 1, [10, 10, 10, 10]),
            (0.6, 1, [10, 10, 10, 10]),
            (1.0, 1, [10, 10, 10, 10]),
            (1.25, 1, [10, 10, 10, 10]),
            (1.5, 2, [9, 9, 10, 10]),
            (2.0, 2, [9, 9, 10, 10]),
            (2.5, 3, [9, 9, 9, 9]),
            (3.0, 3, [9, 9, 9, 9]),
        ];
        for (k, d) in [(4u8, 0), (4, 2), (3, 0), (3, 2)] {
            let pixel = 256 * i64::from(k);
            for (w, n, first) in table {
                for axis in [0, 1] {
                    let origin = if axis == 0 { 0 } else { 256 * i64::from(d) };
                    let p = placer(if axis == 0 { (w, 5.0) } else { (5.0, w) }, k, d);
                    let got = [0, 1, 2, 3].map(|quarter| {
                        let at = p.place(axis, origin + 10 * pixel + quarter * pixel / 4);
                        (at - p.half(axis) - origin, 2 * p.half(axis))
                    });
                    let want = first.map(|first| (first * pixel, n * pixel));
                    assert_eq!(got, want, "{w} px, k {k}, d {d}, axis {axis}");
                }
            }
        }
    }

    /// D5: which subpaths are placed; coordinates in samples, k 4, a line of 1 pixel.
    #[test]
    fn placed_subpaths() {
        let placed = |start: DPoint, items: &[Item], closed: bool| {
            let fix = |p: DPoint| ((p.0 * 256.0) as i64, (p.1 * 256.0) as i64);
            let p = placer((1.0, 1.0), 4, 0);
            p.lines(Points {
                start: fix(start),
                closed,
                items,
                fix,
            })
            .is_some()
        };
        let lines =
            |points: &[DPoint]| -> Vec<Item> { points.iter().map(|p| Item::Line(*p)).collect() };
        let unit = 1.0 / 256.0;
        let rounded = [
            Item::Line((90.0, 40.0)),
            Item::Curve((95.0, 40.0), (100.0, 45.0), (100.0, 50.0)),
            Item::Line((100.0, 90.0)),
            Item::Line((40.0, 90.0)),
        ];
        assert!(!placed((40.0, 40.0), &rounded, true), "a rounded corner");
        let flat = lines(&[(40.0, 20.0), (80.0, 20.0), (100.0, 40.0)]);
        assert!(!placed((20.0, 40.0), &flat, false), "a flat top");
        let slope: Vec<DPoint> = (1..=1000)
            .map(|i| (f64::from(i), 40.0 + f64::from(i) * unit))
            .collect();
        assert!(!placed((0.0, 40.0), &lines(&slope), false), "a slope");
        let stairs: Vec<DPoint> = (2..40)
            .map(|i| (f64::from(i / 2), f64::from((i + 1) / 2)))
            .collect();
        assert!(!placed((1.0, 1.0), &lines(&stairs), false), "stairs");

        assert!(placed((20.0, 40.0), &lines(&[(80.0, 40.0)]), true), "back");
        let low = lines(&[(80.0, 40.0), (80.0, 40.0), (20.0, 40.0)]);
        assert!(placed((20.0, 40.0), &low, true), "no height");
        let middle = lines(&[
            (80.0, 40.0),
            (80.0, 90.0),
            (20.0, 90.0),
            (20.0, 40.0 + unit),
        ]);
        assert!(placed((50.0, 40.0), &middle, true), "from a side's middle");
        let pieces: Vec<DPoint> = (1..=1000)
            .map(|i| (f64::from(i), 40.0 + f64::from(i % 2) * unit))
            .collect();
        assert!(placed((0.0, 40.0), &lines(&pieces), false), "in pieces");
    }
}
