//! The stroke path in `fixed` (§2 items 3–6): the subpaths of the device path, curve flattening for
//! the stroke (§9), the dash (§10), the segment count before generation and our own rule beyond the
//! gs working range.

use super::dash::{Dasher, Pattern};
use std::cell::{Cell, RefCell};

use super::geom::{Matrix, P, len, miter_bound, sub, trunc};
use super::grid::{Bands, Grid, Line, Placer, Places, Points};
use super::walk::{Ctx, Marks, Search, Step, Steps, Stream, Walker};
use super::{Cap, Gradient, Join, Kind, STROKE_WIDTH, Stroke, StrokeKinds, StrokeWork};
use crate::fill::Variant;
use crate::fixed::{FIXED_LIMIT, to_fixed};
use crate::flatten;
use crate::limits::{Error, Limits, Need};
use crate::path::{DPoint, Item, Path};
use crate::region::Runs;

/// What takes the chords of a dashed stroke's curves before they are looked at or walked over
/// ([`super::stroke_marks_charged`]); its error ends the stroke.
pub(crate) type Pay<'p> = &'p mut dyn FnMut(u64) -> Result<(), Error>;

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
    /// The cut ends of an outline; `None`: the renderer's own depth.
    ends: Option<Ends>,
}

/// The cut ends of the pieces of an outline. A piece is cut square to its chord, the stroke square
/// to the curve, both in user space: how far the one goes beyond the other is read from the points
/// the stroker makes at a depth. Lengths are in 1/256 of a unit of user space; what goes along a
/// direction there is taken to the page by the stretch of that direction.
struct Ends {
    matrix: Matrix,
    /// Half the line width.
    h: f64,
    butt: bool,
    dashed: bool,
    /// Whether a curve may be split further than the renderer does ([`Flat::search`]).
    search: bool,
    /// The points made past the renderer's depths.
    made: Cell<u64>,
}

/// A direction in user space: its unit vector and how much longer it is on the page.
#[derive(Clone, Copy)]
struct Way {
    u: [f64; 2],
    stretch: f64,
}

impl Way {
    fn dot(self, v: [f64; 2]) -> f64 {
        self.u[0] * v[0] + self.u[1] * v[1]
    }

    /// The sine of the angle between two directions, 1 from a right angle on.
    fn sin(self, other: Way) -> f64 {
        if self.dot(other.u) <= 0.0 {
            return 1.0;
        }
        (self.u[0] * other.u[1] - self.u[1] * other.u[0]).abs()
    }
}

/// A point the stroker makes of a curve, with the curve's direction there (`None`: none).
struct Vertex {
    at: P,
    way: Option<Way>,
}

/// A chord between two of them that is not a point: its direction, and its length in user space.
struct Chord<'v> {
    from: &'v Vertex,
    to: &'v Vertex,
    way: Way,
    length: f64,
}

/// What a curve in the chords of one depth goes beyond the stroke, in `fixed`.
struct Over {
    /// The largest term.
    all: f64,
    /// Of each chord of a dashed curve, where a dash may begin or end on it.
    chords: Vec<f64>,
}

/// The depth goes this far past the renderer's...
const DEEPER: u32 = 3;
/// ...and not past this one.
const DEEPEST: u32 = 8;
/// The shortest chord of a deeper split, in `fixed`: a pixel. The direction of a shorter one is
/// noise.
const SHORTEST: f64 = 256.0;
/// The most chords the search for the depths may look into in one stroke, each curve taken at the
/// deepest it may reach. The shallower depths together come to as many again, and the search runs
/// at the count, at the walk and where a dash is carried over the start: at most some six times this
/// many points, about 12 ns each, so some 10 ms.
const SEARCH: u64 = 1 << 17;
/// The pixels in the tolerance of an outline at which every stroke can be made: with more of them
/// [`stroke_depths`] tells whether they serve this one.
const PIXELS: i64 = 4;

/// The deepest depth a curve of the renderer's depth `least` may be split to.
fn deepest(least: u32) -> u32 {
    least.max(DEEPEST.min(least.saturating_add(DEEPER)))
}

/// The halves of a curve, by the midpoints of [`flatten::exact`].
fn halves([p0, p1, p2, p3]: [P; 4]) -> [[P; 4]; 2] {
    let mid = |a: P, b: P| ((a.0 + b.0 + 1) >> 1, (a.1 + b.1 + 1) >> 1);
    let (a, b, c) = (mid(p0, p1), mid(p1, p2), mid(p2, p3));
    let (d, e) = (mid(a, b), mid(b, c));
    let m = mid(d, e);
    [[p0, a, d, m], [m, e, c, p3]]
}

impl Ends {
    /// The ends of `s` that the chords of a curve move: of round ones, none.
    fn new(s: &Stroke<'_>, matrix: &Matrix, hw: f32, dashed: bool) -> Option<Ends> {
        let cut = matches!(s.cap, Cap::Butt | Cap::Square) && hw > 0.0;
        cut.then_some(Ends {
            matrix: *matrix,
            h: f64::from(hw) * 256.0,
            butt: s.cap == Cap::Butt,
            dashed,
            search: false,
            made: Cell::new(0),
        })
    }

    fn user(&self, (x, y): (f64, f64)) -> [f64; 2] {
        let (x, y) = self.matrix.inverse(x, y);
        [x, y]
    }

    fn way(&self, v: (f64, f64)) -> Option<Way> {
        let u = self.user(v);
        let length = len(u[0], u[1]);
        (length > 0.0 && length.is_finite()).then(|| Way {
            u: [u[0] / length, u[1] / length],
            stretch: len(v.0, v.1) / length,
        })
    }

    fn between(&self, a: P, b: P) -> [f64; 2] {
        let d = sub(b, a);
        self.user((d.0 as f64, d.1 as f64))
    }

    /// The direction of the first leg from `p` on that is not zero.
    fn leg(&self, [p, others @ ..]: [P; 4], back: bool) -> Option<Way> {
        let to = others.into_iter().find(|q| *q != p)?;
        let d = if back { sub(p, to) } else { sub(to, p) };
        self.way((d.0 as f64, d.1 as f64))
    }

    /// The points [`flatten::exact`] makes of `p` in 2^`k` chords, without its start.
    fn vertices(&self, p: &[P; 4], k: i32, out: &mut Vec<Vertex>) {
        let [p0, p1, p2, p3] = *p;
        let (first, last) = (
            self.leg([p0, p1, p2, p3], false),
            self.leg([p3, p2, p1, p0], true),
        );
        if k < 0 {
            out.push(Vertex { at: p3, way: last });
            return;
        }
        // It halves a long curve first, by the same midpoints; its count tells where.
        if k > 10 || flatten::exact_count(p, k) != (1 << k) + 2 {
            for half in halves(*p) {
                self.vertices(&half, k - 1, out);
            }
            return;
        }
        // The derivative over 3, by the legs.
        let n = f64::from(1u32 << k);
        let at = |i: f64| {
            let (s, r) = (i / n, 1.0 - i / n);
            let (a, b, c) = (sub(p1, p0), sub(p2, p1), sub(p3, p2));
            let axis = |a: i64, b: i64, c: i64| {
                a as f64 * r * r + 2.0 * b as f64 * r * s + c as f64 * s * s
            };
            self.way((axis(a.0, b.0, c.0), axis(a.1, b.1, c.1)))
        };
        // The point on the tangent of each end comes beside it.
        let mut i = 0.0;
        flatten::exact(p, k, &mut |q| {
            let way = if i == 0.0 {
                first
            } else if i >= n {
                last
            } else {
                at(i)
            };
            out.push(Vertex { at: q, way });
            i += 1.0;
        });
    }

    /// The points of `p` in 2^`k` chords, its start among them.
    fn points(&self, p: &[P; 4], k: u32) -> Vec<Vertex> {
        let [p0, p1, p2, p3] = *p;
        let way = self.leg([p0, p1, p2, p3], false);
        let mut points = vec![Vertex { at: p0, way }];
        self.vertices(p, k as i32, &mut points);
        points
    }

    /// What the chords between `points` go beyond the stroke.
    fn over(&self, points: &[Vertex]) -> Over {
        let pairs = points.iter().zip(points.iter().skip(1));
        let chords: Vec<Option<Chord<'_>>> = pairs.map(|(a, b)| self.chord(a, b)).collect();
        // A zero leg (`v`, `y`) makes a step without length, which is no piece.
        let pieces = || chords.iter().flatten();
        let mut over = Over {
            all: 0.0,
            chords: Vec::new(),
        };
        // At each end of the curve: a piece reaches back by the turn of its corner, less how far on
        // it begins. The cap of a square end covers the second piece.
        let count = match (self.butt, self.dashed) {
            (true, _) => 2,
            (false, false) => 1,
            (false, true) => 0,
        };
        let back = |end: Option<&Vertex>, near: &Vertex, chord: &Chord<'_>, sign: f64| {
            let (end, along) = end.and_then(|end| Some((end, end.way?)))?;
            let on = along.dot(self.between(end.at, near.at)) * sign;
            Some((self.h * along.sin(chord.way) - on) * along.stretch)
        };
        let starts = pieces().take(count);
        let starts = starts.filter_map(|chord| back(points.first(), chord.from, chord, 1.0));
        let stops = pieces().rev().take(count);
        let stops = stops.filter_map(|chord| back(points.last(), chord.to, chord, -1.0));
        over.all = starts.chain(stops).fold(over.all, f64::max);
        if self.dashed {
            let past = |chord: &Chord<'_>| {
                // At a cusp the curve has no direction: a right angle.
                let end = |v: &Vertex| match v.way {
                    Some(way) => self.h * way.sin(chord.way) * way.stretch,
                    None => self.h * chord.way.stretch,
                };
                end(chord.from).max(end(chord.to))
            };
            let all = chords.iter().map(|chord| chord.as_ref().map_or(0.0, past));
            over.chords.extend(all);
            over.all = over.chords.iter().copied().fold(over.all, f64::max);
        }
        // Where the pen is wider than the curve's radius near an end, its corner runs on by up to
        // half a chord.
        let near = |v: &Vertex| {
            let ends = [points.first(), points.last()];
            ends.into_iter().flatten().any(|end| {
                let d = self.between(end.at, v.at);
                len(d[0], d[1]) <= self.h
            })
        };
        for (a, b) in pieces().zip(pieces().skip(1)) {
            let long = if a.length > b.length { a } else { b };
            let turn = len(a.way.u[0] - b.way.u[0], a.way.u[1] - b.way.u[1]);
            if self.h * turn > long.length && near(b.from) {
                over.all = over.all.max(long.length * long.way.stretch / 2.0);
            }
        }
        over
    }

    /// The chord from `from` to `to`; `None`: they are one point.
    fn chord<'v>(&self, from: &'v Vertex, to: &'v Vertex) -> Option<Chord<'v>> {
        let (d, v) = (sub(to.at, from.at), self.between(from.at, to.at));
        Some(Chord {
            from,
            to,
            way: self.way((d.0 as f64, d.1 as f64))?,
            length: len(v[0], v[1]),
        })
    }

    /// The depth of `p` and what is left there: the first from the renderer's `least` on with at
    /// most `most` beyond the stroke, within the bounds of the depth.
    fn depth(&self, p: &[P; 4], least: u32, most: f64) -> (u32, Over) {
        let last = if self.search { deepest(least) } else { least };
        let mut k = least;
        let mut over = self.over(&self.points(p, k));
        while over.all > most && k < last {
            let points = self.points(p, k + 1);
            self.made.set(self.made.get() + points.len() as u64);
            let chords = points.iter().zip(points.iter().skip(1));
            let inner = points.len().saturating_sub(3);
            let short = chords.skip(1).take(inner).any(|(a, b)| {
                let d = sub(b.at, a.at);
                len(d.0 as f64, d.1 as f64) < SHORTEST
            });
            if short {
                break;
            }
            k += 1;
            over = self.over(&points);
        }
        (k, over)
    }
}

impl Flat {
    fn new(m: &Matrix, hw: f32, tolerance: i64, ends: Option<Ends>) -> Flat {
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
            ends,
        }
    }

    /// The depth of a stroke curve: `k` of §9.1 ([`Flat::samples`]), for an outline at least that
    /// ([`Ends::depth`]). No point is made where the curve cannot go deeper.
    fn depth(&self, p: &[P; 4], k: u32) -> u32 {
        match &self.ends {
            Some(ends) if ends.search && k < deepest(k) => ends.depth(p, k, self.f as f64).0,
            _ => k,
        }
    }

    /// Whether the depths of `path` may be looked for, from the control points alone; otherwise every
    /// curve keeps the renderer's depth. So it is with more chords to look into than [`SEARCH`], and
    /// where the segments, in the dashes `pattern` too, could pass `left`: a stroke the
    /// renderer's depth keeps within the limit does not meet it for being split further. And so it
    /// is where the pixels are finer than [`PIXELS`] and a curve is flatter than they let the rule of
    /// §9.1 see ([`Flat::too_fine`]).
    fn search(
        &self,
        path: &Path,
        matrix: &Matrix,
        pattern: Option<&Pattern<'_>>,
        left: u64,
    ) -> bool {
        let (mut chords, mut segments) = (0u64, 0.0);
        // At most the segments of `n` chords along `points`, as the count and the dash charge them.
        // The dash passes a closed subpath twice. The points beside the ends of a curve make its
        // chords longer than its control polygon by less than half.
        let most = |points: &[P], n: u64| {
            let n = n as f64;
            let Some(pattern) = pattern else {
                return n;
            };
            let legs = points.iter().zip(points.iter().skip(1));
            let legs = legs.map(|(a, b)| sub(*b, *a));
            let legs = legs.map(|d| matrix.inverse(d.0 as f64, d.1 as f64));
            let length = legs.map(|(x, y)| len(x, y)).sum::<f64>() / 256.0;
            n + 2.0 * pattern.most(1.5 * length, n)
        };
        for part in &path.subpaths {
            let start = fix(part.start);
            let mut at = start;
            for item in &part.items {
                match *item {
                    Item::Line(q) => {
                        let q = fix(q);
                        segments += most(&[at, q], 1);
                        at = q;
                    }
                    Item::Curve(a, b, c) => {
                        let p = [at, fix(a), fix(b), fix(c)];
                        if self.too_fine(&p) {
                            return false;
                        }
                        let least = self.samples(&p);
                        let k = self.ends.as_ref().map_or(least, |_| deepest(least));
                        chords = chords.saturating_add(1u64.checked_shl(k).unwrap_or(u64::MAX));
                        if chords > SEARCH {
                            return false;
                        }
                        segments += most(&p, flatten::exact_count(&p, k as i32));
                        at = p[3];
                    }
                }
            }
            if part.closed {
                segments += most(&[at, start], 1);
            }
        }
        segments <= left as f64
    }

    /// The sides of the box of a stroke curve.
    fn sides(p: &[P; 4]) -> (i64, i64) {
        let span = |axis: fn(&P) -> i64| {
            let (lo, hi) = p
                .iter()
                .map(axis)
                .fold((i64::MAX, i64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            hi - lo
        };
        (span(|q| q.0), span(|q| q.1))
    }

    /// The tolerance of a stroke curve (§9.1); `None`: the curve is a point.
    fn part(&self, p: &[P; 4]) -> Option<i64> {
        let (ex, ey) = Flat::sides(p);
        if ex == 0 && ey == 0 {
            return None;
        }
        let part = |e: i64, band: i64| {
            (i128::from(self.f) * i128::from(e) / (i128::from(e) + i128::from(band))) as i64
        };
        Some(if ex == 0 {
            part(ey, self.ey)
        } else if ey == 0 {
            part(ex, self.ex)
        } else {
            part(ex, self.ex).min(part(ey, self.ey))
        })
    }

    /// Whether the pixels are finer than [`PIXELS`] and show a side of the curve's box that they
    /// would round away there, or leave nothing of its tolerance: beside a wide pen its depth then
    /// follows its length in pixels, not its shape, and a straight line written as a curve comes to
    /// millions of chords.
    fn too_fine(&self, p: &[P; 4]) -> bool {
        let step = self.f / (PIXELS * 256);
        let (ex, ey) = Flat::sides(p);
        step > 1
            && self.ex.max(self.ey) > 0
            && ([ex, ey].into_iter().any(|e| (1..step).contains(&e)) || self.part(p) == Some(0))
    }

    /// k of a stroke curve (§9.1).
    fn samples(&self, p: &[P; 4]) -> u32 {
        self.part(p).map_or(0, |f| flatten::split_depth(p, f))
    }

    /// The segments of a stroke curve at the limit remainder `left` ([`curve_pieces`]), paid to `pay`
    /// before a point of the curve is made: those of the renderer's depth, then what a deeper one
    /// adds.
    fn curve_count(
        &self,
        p: &[P; 4],
        left: u64,
        pay: &mut Option<Pay<'_>>,
    ) -> Result<Result<u64, u64>, Error> {
        let least = self.samples(p);
        let Some(pay) = pay else {
            return Ok(curve_pieces(p, self.depth(p, least), left));
        };
        let first = match curve_pieces(p, least, left) {
            Ok(first) => first,
            more => return Ok(more),
        };
        pay(first)?;
        let k = self.depth(p, least);
        if k == least {
            return Ok(Ok(first));
        }
        let all = curve_pieces(p, k, left);
        if let Ok(all) = all {
            pay(all.saturating_sub(first))?;
        }
        Ok(all)
    }

    /// The segments of a flattened subpath with the closing — before generation (R14), at the limit
    /// remainder `left`; those of its curves go to `pay` first. More than the remainder — a lower
    /// bound greater than `left` without a full count (see [`curve_pieces`]).
    pub(crate) fn count(
        &self,
        view: &View<'_>,
        left: u64,
        pay: &mut Option<Pay<'_>>,
    ) -> Result<u64, Error> {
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
                    match self.curve_count(&p, left, pay)? {
                        Ok(n) => n,
                        Err(lower) => return Ok(total.saturating_add(lower)),
                    }
                }
            };
            total = total.saturating_add(n);
            // The sum is already greater than the remainder — do not count further.
            //
            if total > left {
                return Ok(total);
            }
        }
        Ok(total)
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
                        over: 0,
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
                over: 0,
            })?;
        }
        Ok(())
    }

    /// The segments of a flattened curve: 'first' is only the first (§9.2).
    fn curve(&self, p: &[P; 4], out: &mut Steps<'_>) -> Result<(), Error> {
        self.chords(p, self.samples(p), false, out)
    }

    /// [`Flat::curve`] at the renderer's depth `k`; `on`: the curve has begun before `p`.
    fn chords(&self, p: &[P; 4], k: u32, on: bool, out: &mut Steps<'_>) -> Result<(), Error> {
        let (k, over) = match &self.ends {
            // The points of so long a curve are not held at once to tell what it leaves: its halves
            // have the same.
            Some(_) if 1u64.checked_shl(k).is_none_or(|n| n > SEARCH) => {
                let [a, b] = halves(*p);
                self.chords(&a, k - 1, on, out)?;
                return self.chords(&b, k - 1, true, out);
            }
            Some(ends) => {
                let (k, over) = ends.depth(p, k, self.f as f64);
                (k, Some(over))
            }
            None => (k, None),
        };
        // What the chord `i` leaves: of a solid line its curve's all, of a dashed one that of the
        // chord and its neighbours.
        let left = |i: usize| {
            let over = over.as_ref()?;
            if over.chords.is_empty() {
                return Some(over.all.ceil() as i64);
            }
            let near = over.chords.iter().skip(i.saturating_sub(1));
            let near = near.take(if i == 0 { 2 } else { 3 });
            Some(near.copied().fold(0.0, f64::max).ceil() as i64)
        };
        let mut i = 0;
        let mut failed = Ok(());
        flatten::exact(p, k as i32, &mut |q| {
            if failed.is_ok() {
                failed = out(Step {
                    e: q,
                    nf: on || i > 0,
                    close: false,
                    line: None,
                    over: left(i).unwrap_or(0),
                });
            }
            i += 1;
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
/// callback. `pay` — what the chords of the curves are paid to where a dash may leave them
/// without a piece.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    path: &Path,
    s: &Stroke<'_>,
    gradient: &mut Gradient,
    spent: &mut StrokeWork,
    (window, cut): (crate::fill::Held, &mut crate::fill::RowCut),
    search: Option<Search<'_>>,
    marks: Option<Marks<'_>>,
    pay: Option<Pay<'_>>,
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
    let ends = match marks {
        Some((_, Some(_), _)) => Ends::new(s, &matrix, hw, pattern.is_some()),
        _ => None,
    };
    let mut flat = Flat::new(&matrix, hw, tolerance, ends);
    let left = s.limits.segments.saturating_sub(spent.segments);
    // A path with a point beyond the range is cut and counted another way; no outline has one.
    let deeper =
        flat.ends.is_some() && !beyond && flat.search(path, &matrix, pattern.as_ref(), left);
    if let Some(ends) = &mut flat.ends {
        ends.search = deeper;
    }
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
    // A solid stroke pays by its pieces, a thin one by its segments.
    let pay = pay.filter(|_| pattern.is_some() && !ctx.thin);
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
        pay,
        out,
    );
    spent.depths = (spent.depths).saturating_add(flat.ends.map_or(0, |ends| ends.made.get()));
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

/// Whether [`super::stroke_marks`] may split the curves of an outline further than the renderer
/// does, known before it makes a point. Otherwise every curve keeps the renderer's depth, since the
/// chords to look into or the segments could be too many ([`Flat::search`]): with more than four
/// pixels in the tolerance ([`Stroke::flatness`]) the stroke is then better made with four, which
/// give fewer segments.
pub fn stroke_depths(path: &Path, s: &Stroke<'_>) -> bool {
    let m = path.matrix();
    if m.iter().any(|v| !v.is_finite()) {
        return true;
    }
    let (matrix, hw) = (Matrix::new(&m), half(s.width));
    let pattern = s.dash.as_ref().and_then(Pattern::new);
    let small = pattern.as_ref().is_some_and(|p| p.small(&matrix, hw));
    let pattern = pattern.filter(|_| !(small && s.gs));
    let ends = Ends::new(s, &matrix, hw, pattern.is_some());
    let numbers = s.dash.as_ref().map_or(0, |dash| dash.array.len() as u64);
    let left = s.limits.segments.saturating_sub(numbers);
    let flat = Flat::new(&matrix, hw, flatten::tolerance(s.flatness), ends);
    flat.search(path, &matrix, pattern.as_ref(), left)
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
    mut pay: Option<Pay<'_>>,
    out: &mut dyn FnMut(&Runs) -> Result<(), Error>,
) -> Result<(), Error> {
    let matrix = ctx.matrix;
    // The callback's lifetime shortened to the walker's (`&mut dyn` is invariant in it).
    let marks = marks.map(|(window, left, give)| -> Marks<'_> { (window, left, give) });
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
            subpath(&view, flat, s.limits.segments, &mut pay, stream)?;
            continue;
        }
        let cut = Cut::new(s, reach, tolerance);
        // The count — before generation, without walking the points: each element, including the
        // points of distant curves outside the box; then two passes as a stream, without a copy.
        //
        let left = stream.left(s.limits.segments);
        let count = cut.count(sub, flat, left, &mut pay)?;
        stream.charge(count, s.limits.segments)?;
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
fn subpath(
    view: &View<'_>,
    flat: &Flat,
    limit: u64,
    pay: &mut Option<Pay<'_>>,
    stream: &mut dyn Stream,
) -> Result<(), Error> {
    let left = stream.left(limit);
    stream.charge(flat.count(view, left, pay)?, limit)?;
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
    fn count(
        &self,
        sub: &crate::path::Subpath,
        flat: &Flat,
        left: u64,
        pay: &mut Option<Pay<'_>>,
    ) -> Result<u64, Error> {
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
                        match flat.curve_count(&p, left, pay)? {
                            Ok(n) => n,
                            Err(lower) => return Ok(total.saturating_add(lower)),
                        }
                    } else {
                        let n = 1u64 << flatten::far_samples(&[at, a, b, c], self.tolerance);
                        if let Some(pay) = pay {
                            pay(n)?;
                        }
                        n
                    };
                    at = c;
                    n
                }
            };
            total = total.saturating_add(n);
            // The sum is already greater than the remainder — do not count further.
            if total > left {
                return Ok(total);
            }
        }
        Ok(total)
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
            over: 0,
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
        let flat = Flat::new(&m, 0.5, 256, None);
        let scan = cut.scan(&sub).unwrap();
        assert!(scan.cut && scan.open);
        assert_eq!(scan.head, Some(0));
        // The count — all elements with the closing one, outside the box too.
        assert_eq!(cut.count(&sub, &flat, u64::MAX, &mut None).unwrap(), 4);
    }

    /// What `stroke_marks` makes of `curves` curves under a pen of 600 px, all but the first away
    /// from it, in an outline of a tolerance of four pixels or as the renderer does.
    #[derive(Debug, PartialEq)]
    struct Made {
        marks: Vec<crate::stroke::record::Mark>,
        segments: u64,
        told: i64,
        searched: u64,
    }

    fn made(curves: usize, dash: Option<&[f32]>, outline: bool) -> Made {
        let mut path = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        path.move_to(0.0, 0.0);
        for i in 0..curves {
            // Quarter circles of 400 px, on and on.
            let (x, y) = (400.0 * i as f64, 400.0 * i as f64);
            path.curve_to(x + 221.0, y, x + 400.0, y + 179.0, x + 400.0, y + 400.0);
        }
        let clip = crate::Area::Rect(crate::PixelRect {
            x0: 0,
            y0: 0,
            x1: 1,
            y1: 1,
        });
        let frame = crate::Frame::new(1, 1).unwrap();
        let limits = crate::StrokeLimits::default();
        let s = Stroke {
            width: 600.0,
            cap: Cap::Butt,
            join: Join::Bevel,
            miter: 10.0,
            dash: dash.map(|array| super::super::Dash { array, phase: 0.0 }),
            adjust: false,
            gs_adjust: false,
            gs: false,
            glyph: false,
            output_pixel: 1,
            grid: None,
            flatness: PIXELS as f64,
            variant: Variant::Opaque,
            reflected: false,
            clip: &clip,
            frame: &frame,
            fill_limits: &Limits::default(),
            limits: &limits,
        };
        let (mut marks, mut told) = (Vec::new(), 0);
        let mut spent = StrokeWork::default();
        // The box of the first curve, grown by half the pen.
        let window = Some([-77_000, -77_000, 180_000, 180_000]);
        let left = outline.then_some(&mut told);
        super::super::stroke_marks(&path, &s, window, left, &mut spent, &mut |mark| {
            marks.push(mark);
            Ok(())
        })
        .unwrap();
        Made {
            marks,
            segments: spent.segments,
            told,
            searched: spent.depths,
        }
    }

    /// The search for the depths of an outline's curves is bounded for the whole stroke, before a
    /// point of it is made. Up to the bound a curve is made as it is alone; past it the stroke has
    /// the renderer's segments, however many curves, and tells more.
    #[test]
    fn the_search_for_the_depths_is_bounded() {
        let first: &[f32] = &[300.0, 1.0e9];
        let p = [
            (0, 0),
            (221 * 256, 0),
            (400 * 256, 179 * 256),
            (400 * 256, 400 * 256),
        ];
        let m = Matrix::new(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let least = Flat::new(&m, 300.0, PIXELS * 256, None).samples(&p);
        let most = (SEARCH >> deepest(least)) as usize;
        for dash in [Some(first), None] {
            let (half, full) = (made(most / 2, dash, true), made(most, dash, true));
            assert!(half.searched > 0 && full.searched > half.searched);
            assert!(
                full.searched <= 6 * (SEARCH + 2 * most as u64),
                "{}",
                full.searched
            );
            let (over, twice) = (made(most + 1, dash, true), made(2 * most, dash, true));
            assert_eq!((over.searched, twice.searched), (0, 0));
            for (made, curves) in [(&over, most + 1), (&twice, 2 * most)] {
                assert_eq!(made.segments, self::made(curves, dash, false).segments);
            }
            assert!(over.told > full.told, "{} and {}", over.told, full.told);
            if dash.is_some() {
                // One dash, on the first curve.
                let alone = made(1, dash, true);
                assert_eq!((&full.marks, full.told), (&alone.marks, alone.told));
                assert_eq!((&over.marks, over.told), (&twice.marks, twice.told));
            }
        }
    }
}
