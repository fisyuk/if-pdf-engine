//! Own clipping (D22): a closed contour to a box (Sutherland–Hodgman, which keeps the winding
//! number of every point inside the box, so both fill rules hold), a polyline to a box
//! (Liang–Barsky) and a polyline to an area. Every computation takes halves first, so points
//! near the f64 limit give finite results.

use std::ops::Range;

use crate::Error;
use crate::cost::{self, Work};
use crate::flat::Meter;

/// A segment of at most this many spans between its cuts asks the area for each of them; one of
/// more is swept.
const FEW: usize = 8;

/// An area: shapes, each an outer ring (counter-clockwise) and its holes (clockwise), as the
/// boolean operation normalises them; every ring is closed implicitly.
pub(crate) type Area = Vec<Vec<Vec<[f64; 2]>>>;

/// `a + (b - a) s` for `s` in 0..=1, as a convex combination: finite for finite ends.
fn lerp(a: f64, b: f64, s: f64) -> f64 {
    if s <= 0.0 {
        a
    } else if s >= 1.0 {
        b
    } else {
        a * (1.0 - s) + b * s
    }
}

pub(crate) fn lerp2(a: [f64; 2], b: [f64; 2], s: f64) -> [f64; 2] {
    [lerp(a[0], b[0], s), lerp(a[1], b[1], s)]
}

/// The parts of a polyline that were kept, and whether nothing was cut away.
pub(crate) type Parts = (Vec<Vec<[f64; 2]>>, bool);

/// The box of the points; `None` for none.
pub(crate) fn box_of(points: &[[f64; 2]]) -> Option<[f64; 4]> {
    let first = points.first()?;
    let mut b = [first[0], first[1], first[0], first[1]];
    for p in points {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    }
    Some(b)
}

/// `b` lies within `outer`.
pub(crate) fn within(b: [f64; 4], outer: [f64; 4]) -> bool {
    b[0] >= outer[0] && b[1] >= outer[1] && b[2] <= outer[2] && b[3] <= outer[3]
}

/// The contour, closed implicitly, cut to the box `b` (Sutherland–Hodgman, one pass per side).
/// Every point of the result lies in `b`. A contour whose box misses `b` winds around no point of
/// it and gives nothing.
pub(crate) fn contour(points: &[[f64; 2]], b: [f64; 4]) -> Vec<[f64; 2]> {
    let Some(own) = box_of(points) else {
        return Vec::new();
    };
    if within(own, b) {
        return points.to_vec();
    }
    if !crate::flat::meets(own, b) {
        return Vec::new();
    }
    let mut out = points.to_vec();
    // Axis 0 is x, 1 is y; the side keeps the points at or beyond `edge` in its sense.
    for (axis, edge, low) in [
        (0, b[0], true),
        (0, b[2], false),
        (1, b[1], true),
        (1, b[3], false),
    ] {
        out = pass(&out, axis, edge, low);
        if out.is_empty() {
            return out;
        }
    }
    for p in &mut out {
        p[0] = p[0].clamp(b[0], b[2]);
        p[1] = p[1].clamp(b[1], b[3]);
    }
    out
}

/// One Sutherland–Hodgman pass against the line `axis = edge`, keeping `axis >= edge` when `low`.
fn pass(input: &[[f64; 2]], axis: usize, edge: f64, low: bool) -> Vec<[f64; 2]> {
    let inside = |p: &[f64; 2]| {
        let v = p.get(axis).copied().unwrap_or(f64::NAN);
        if low { v >= edge } else { v <= edge }
    };
    let cross = |p: [f64; 2], q: [f64; 2]| {
        let (pv, qv) = (p.get(axis).copied(), q.get(axis).copied());
        let (pv, qv) = (pv.unwrap_or(0.0), qv.unwrap_or(0.0));
        let s = (edge / 2.0 - pv / 2.0) / (qv / 2.0 - pv / 2.0);
        let mut at = lerp2(p, q, s);
        if let Some(v) = at.get_mut(axis) {
            *v = edge;
        }
        at
    };
    let mut out = Vec::with_capacity(input.len() + 4);
    let Some(&last) = input.last() else {
        return out;
    };
    let mut prev = last;
    for &p in input {
        match (inside(&prev), inside(&p)) {
            (true, true) => out.push(p),
            (true, false) => out.push(cross(prev, p)),
            (false, true) => {
                out.push(cross(prev, p));
                out.push(p);
            }
            (false, false) => {}
        }
        prev = p;
    }
    out
}

/// The parameter range of the segment `p`–`q` within the box `b`, sides included
/// (Liang–Barsky); `None`: it misses the box.
pub(crate) fn segment_in(p: [f64; 2], q: [f64; 2], b: [f64; 4]) -> Option<(f64, f64)> {
    let (mut s0, mut s1) = (0.0f64, 1.0f64);
    let d = [q[0] / 2.0 - p[0] / 2.0, q[1] / 2.0 - p[1] / 2.0];
    for (axis, low, high) in [(0, b[0], b[2]), (1, b[1], b[3])] {
        let (pv, dv) = (p.get(axis).copied()?, d.get(axis).copied()?);
        if dv == 0.0 {
            if pv < low || pv > high {
                return None;
            }
            continue;
        }
        let a = (low / 2.0 - pv / 2.0) / dv;
        let e = (high / 2.0 - pv / 2.0) / dv;
        let (enter, leave) = if a < e { (a, e) } else { (e, a) };
        s0 = s0.max(enter);
        s1 = s1.min(leave);
        if s0 > s1 {
            return None;
        }
    }
    Some((s0, s1))
}

/// Adds the part `a`–`b` of a polyline to its pieces: it continues the last piece when it starts
/// where that one ends and `joined`.
pub(crate) fn extend(pieces: &mut Vec<Vec<[f64; 2]>>, a: [f64; 2], b: [f64; 2], joined: bool) {
    match pieces.last_mut() {
        Some(piece) if joined && piece.last() == Some(&a) => piece.push(b),
        _ => pieces.push(vec![a, b]),
    }
}

/// The parts of the polyline within the box `b`, its sides included, and whether nothing was cut
/// away.
pub(crate) fn polyline(points: &[[f64; 2]], b: [f64; 4]) -> Parts {
    if box_of(points).is_some_and(|own| within(own, b)) {
        return (vec![points.to_vec()], true);
    }
    let mut pieces = Vec::new();
    let mut whole = true;
    let mut joined = false;
    for pair in points.windows(2) {
        let &[p, q] = pair else { continue };
        match segment_in(p, q, b) {
            Some((s0, s1)) => {
                whole &= s0 <= 0.0 && s1 >= 1.0;
                extend(
                    &mut pieces,
                    lerp2(p, q, s0),
                    lerp2(p, q, s1),
                    joined && s0 <= 0.0,
                );
                joined = s1 >= 1.0;
            }
            None => {
                whole = false;
                joined = false;
            }
        }
    }
    (pieces, whole)
}

/// The parts of a thin line within the box `b`, its sides included, where its points lie up to `off`
/// from the line painted: the line is cut farther out by that and put into the box. Where a longer
/// line leaves at most 2 `off` it only touches the box: no part, but with `touch`.
///
pub(crate) fn thin_line(
    points: &[[f64; 2]],
    b: [f64; 4],
    off: f64,
    touch: bool,
) -> Vec<Vec<[f64; 2]>> {
    if off <= 0.0 {
        return polyline(points, b).0;
    }
    let long = |line: &[[f64; 2]]| {
        let steps = line.iter().zip(line.iter().skip(1));
        let length: f64 = steps.map(|(p, q)| (q[0] - p[0]).hypot(q[1] - p[1])).sum();
        length > 2.0 * off
    };
    let touch = touch || !long(points);
    let mut parts = polyline(points, [b[0] - off, b[1] - off, b[2] + off, b[3] + off]).0;
    parts.retain(|part| touch || long(part));
    for [x, y] in parts.iter_mut().flatten() {
        *x = x.max(b[0]).min(b[2]);
        *y = y.max(b[1]).min(b[3]);
    }
    parts
}

/// The edges of an area whose box meets `b`, as `(from, to)`.
fn edges_near(area: &Area, b: [f64; 4]) -> Vec<([f64; 2], [f64; 2])> {
    let mut out = Vec::new();
    for ring in area.iter().flatten() {
        let Some(&last) = ring.last() else { continue };
        let mut prev = last;
        for &p in ring {
            #[cfg(test)]
            seen::edge();
            let e = [
                prev[0].min(p[0]),
                prev[1].min(p[1]),
                prev[0].max(p[0]),
                prev[1].max(p[1]),
            ];
            if crate::flat::meets(e, b) {
                out.push((prev, p));
            }
            prev = p;
        }
    }
    out
}

fn cross(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

/// The distance from `p` to the segment `a`–`b`.
pub(crate) fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = sub(b, a);
    let len = d[0] * d[0] + d[1] * d[1];
    let s = if len > 0.0 {
        ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len
    } else {
        0.0
    };
    let s = s.clamp(0.0, 1.0);
    libm::hypot(p[0] - a[0] - s * d[0], p[1] - a[1] - s * d[1])
}

/// The winding number of the area's rings around `p` (non-zero: inside).
fn winding(area: &Area, p: [f64; 2]) -> i32 {
    let mut w = 0;
    for ring in area.iter().flatten() {
        let Some(&last) = ring.last() else { continue };
        let mut a = last;
        for &b in ring {
            #[cfg(test)]
            seen::edge();
            if a[1] <= p[1] {
                if b[1] > p[1] && cross(sub(b, a), sub(p, a)) > 0.0 {
                    w += 1;
                }
            } else if b[1] <= p[1] && cross(sub(b, a), sub(p, a)) < 0.0 {
                w -= 1;
            }
            a = b;
        }
    }
    w
}

/// The edges of the area that a horizontal ray at a y from `low` to `high` may cross.
fn edges_at(area: &Area, low: f64, high: f64) -> Vec<([f64; 2], [f64; 2])> {
    let mut out = Vec::new();
    for ring in area.iter().flatten() {
        let Some(&last) = ring.last() else { continue };
        let mut a = last;
        for &b in ring {
            #[cfg(test)]
            seen::edge();
            if a[1].min(b[1]) <= high && a[1].max(b[1]) > low {
                out.push((a, b));
            }
            a = b;
        }
    }
    out
}

/// The middles of the spans of a segment from `a` along `d`, by their parameter, in order. The
/// point is `a + s d`: with `s` each coordinate goes one way or stays, which a convex combination
/// does not keep in the last bit, and every search below rests on it.
struct Middles {
    at: Vec<f64>,
    a: [f64; 2],
    d: [f64; 2],
}

impl Middles {
    fn point(&self, s: f64) -> [f64; 2] {
        [self.a[0] + s * self.d[0], self.a[1] + s * self.d[1]]
    }

    /// The point of the middle `k`.
    fn middle(&self, k: usize) -> [f64; 2] {
        self.point(self.at.get(k).copied().unwrap_or(0.0))
    }

    /// The end of the points of `run` for which `holds`, which come first.
    fn end(&self, run: Range<usize>, holds: impl Fn([f64; 2]) -> bool) -> usize {
        let from = run.start;
        let run = self.at.get(run).unwrap_or_default();
        from + run.partition_point(|&s| {
            #[cfg(test)]
            seen::edge();
            holds(self.point(s))
        })
    }

    /// The middles the edge `a`–`b` winds around, as [`winding`] counts it, and its share.
    fn wound(&self, a: [f64; 2], b: [f64; 2]) -> (Range<usize>, i32) {
        let up = a[1] <= b[1];
        let share = if up { 1 } else { -1 };
        let (low, high) = if up { (a[1], b[1]) } else { (b[1], a[1]) };
        let all = 0..self.at.len();
        let run = if self.d[1] >= 0.0 {
            self.end(all.clone(), |p| p[1] < low)..self.end(all, |p| p[1] < high)
        } else {
            self.end(all.clone(), |p| p[1] >= high)..self.end(all, |p| p[1] >= low)
        };
        if run.is_empty() {
            return (run, share);
        }
        let side = |p: [f64; 2]| {
            let c = cross(sub(b, a), sub(p, a));
            if up { c > 0.0 } else { c < 0.0 }
        };
        let ends = (side(self.middle(run.start)), side(self.middle(run.end - 1)));
        let run = match ends {
            (true, true) => run,
            (false, false) => run.start..run.start,
            (true, false) => run.start..self.end(run, side),
            (false, true) => self.end(run.clone(), |p| !side(p))..run.end,
        };
        (run, share)
    }

    /// The middles within `eps` of the edge `c`–`e`. The distance is a convex function of the
    /// parameter: they are one run around the place of the least. That place is the crossing, an
    /// end of the segment or the foot of an end of the edge, whichever is nearest: for an edge
    /// along the segment up to rounding the crossing alone may lie anywhere.
    fn on(&self, c: [f64; 2], e: [f64; 2], eps: f64) -> Range<usize> {
        let f = sub(e, c);
        let den = cross(self.d, f);
        let crossing = if den != 0.0 {
            (cross(sub(c, self.a), f) / den).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let len = self.d[0] * self.d[0] + self.d[1] * self.d[1];
        let foot = |p: [f64; 2]| {
            let q = sub(p, self.a);
            ((q[0] * self.d[0] + q[1] * self.d[1]) / len).clamp(0.0, 1.0)
        };
        let mut best = (f64::INFINITY, 0.0);
        for s in [crossing, 0.0, 1.0, foot(c), foot(e)] {
            let far = to_segment(self.point(s), c, e);
            if far < best.0 {
                best = (far, s);
            }
        }
        let near = best.1;
        let middle = self.at.partition_point(|&s| s < near);
        self.end(0..middle, |p| to_segment(p, c, e) > eps)
            ..self.end(middle..self.at.len(), |p| to_segment(p, c, e) <= eps)
    }

    /// For each middle, whether it lies within `eps` of an edge of `near` or inside the area.
    fn held(
        &self,
        area: &Area,
        near: &[([f64; 2], [f64; 2])],
        eps: f64,
        work: &mut Work,
        meter: &mut Meter,
    ) -> Result<Vec<bool>, Error> {
        let spans = self.at.len();
        let ends = [self.middle(0)[1], self.middle(spans.saturating_sub(1))[1]];
        meter.read(cost::vertices(area))?;
        let across = edges_at(area, ends[0].min(ends[1]), ends[0].max(ends[1]));
        work.sweep((across.len() + near.len()) as u64, spans as u64)?;
        // Where a run starts and ends: the winding number and the edges the middle lies on.
        let mut steps = vec![[0i32; 2]; spans + 1];
        let mut add = |run: Range<usize>, turn: i32, on: i32| {
            for (at, sign) in [(run.start, 1), (run.end, -1)] {
                if let Some(step) = steps.get_mut(at) {
                    step[0] += sign * turn;
                    step[1] += sign * on;
                }
            }
        };
        for &(a, b) in &across {
            meter.read(1)?;
            let (run, share) = self.wound(a, b);
            add(run, share, 0);
        }
        for &(c, e) in near {
            meter.read(1)?;
            add(self.on(c, e, eps), 0, 1);
        }
        let mut sum = [0i32; 2];
        steps.truncate(spans);
        Ok(steps
            .into_iter()
            .map(|step| {
                sum = [sum[0] + step[0], sum[1] + step[1]];
                sum != [0, 0]
            })
            .collect())
    }
}

/// Puts `feet`, the ends of edges beside a segment, among its `cuts`, which are in order: one that
/// lies farther than `least` from the cut before it, a foot too, and from the crossing after it.
/// For each cut, whether it is a foot; empty where `feet` is.
fn join_feet(cuts: &mut Vec<f64>, mut feet: Vec<f64>, least: f64) -> Vec<bool> {
    if feet.is_empty() {
        return Vec::new();
    }
    feet.sort_by(f64::total_cmp);
    let mut feet = feet.into_iter().peekable();
    let crossings = std::mem::take(cuts);
    let mut joined = Vec::with_capacity(crossings.len() + feet.len());
    let mut last = f64::NEG_INFINITY;
    for next in crossings {
        while let Some(foot) = feet.next_if(|&foot| foot < next) {
            if foot - last > least && next - foot > least {
                cuts.push(foot);
                joined.push(true);
                last = foot;
            }
        }
        cuts.push(next);
        joined.push(false);
        last = next;
    }
    joined
}

/// The parts of the polyline inside the area or on its boundary (within `eps`), and whether
/// nothing was cut away. The spans the area's edges cut a segment into count in `meter`, all but
/// one; a sweep over them is charged to `work`.
pub(crate) fn in_area(
    points: &[[f64; 2]],
    area: &Area,
    eps: f64,
    work: &mut Work,
    meter: &mut Meter,
) -> Result<Parts, Error> {
    parts(points, area, eps, FEW, work, meter)
}

/// [`in_area`], with a sweep for a segment of more than `few` spans.
fn parts(
    points: &[[f64; 2]],
    area: &Area,
    eps: f64,
    few: usize,
    work: &mut Work,
    meter: &mut Meter,
) -> Result<Parts, Error> {
    let vertices = cost::vertices(area);
    let mut pieces: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut whole = true;
    let mut joined = false;
    for pair in points.windows(2) {
        let &[a, b] = pair else { continue };
        let reach = [
            a[0].min(b[0]) - eps,
            a[1].min(b[1]) - eps,
            a[0].max(b[0]) + eps,
            a[1].max(b[1]) + eps,
        ];
        meter.read(vertices)?;
        let near = edges_near(area, reach);
        let d = sub(b, a);
        let len = d[0] * d[0] + d[1] * d[1];
        let along = |p: [f64; 2]| ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len;
        let mut cuts = vec![0.0, 1.0];
        let mut feet = Vec::new();
        for &(c, e) in &near {
            let f = sub(e, c);
            let den = cross(d, f);
            let ca = sub(c, a);
            if den != 0.0 {
                let s = cross(ca, f) / den;
                let u = cross(ca, d) / den;
                if (0.0..=1.0).contains(&u) && s > 0.0 && s < 1.0 {
                    cuts.push(s);
                }
                // An edge along the segment is parallel to it only up to rounding, and a vertex on
                // it may lie just past the crossings of both its edges: the ends beside the segment
                // cut it too. Between two cuts the distance to an edge is linear, so a middle
                // within `eps` allows an end up to twice that off.
                let off = cross(ca, d);
                for (end, off) in [(c, off), (e, off - den)] {
                    if off * off <= 4.0 * eps * eps * len {
                        let s = along(end);
                        if s > 0.0 && s < 1.0 {
                            feet.push(s);
                        }
                    }
                }
            } else {
                // Parallel: the ends of a collinear edge cut the segment.
                if len > 0.0 {
                    for end in [c, e] {
                        let s = along(end);
                        if s > 0.0 && s < 1.0 && to_segment(end, a, b) <= eps {
                            cuts.push(s);
                        }
                    }
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        let feet = join_feet(&mut cuts, feet, eps / len.sqrt());
        let spans = cuts.len() - 1;
        if spans > 1 {
            meter.add(spans as u64 - 1)?;
        }
        let swept = if spans > few {
            let at = cuts.windows(2).map(|span| span.iter().sum::<f64>() / 2.0);
            let middles = Middles {
                at: at.collect(),
                a,
                d,
            };
            Some(middles.held(area, &near, eps, work, meter)?)
        } else {
            meter.read(vertices.saturating_mul(spans as u64))?;
            None
        };
        for (at, span) in cuts.windows(2).enumerate() {
            let &[s0, s1] = span else { continue };
            let held = match &swept {
                Some(held) => held.get(at).copied().unwrap_or(false),
                None => {
                    let m = lerp2(a, b, (s0 + s1) / 2.0);
                    near.iter().any(|&(c, e)| {
                        #[cfg(test)]
                        seen::edge();
                        to_segment(m, c, e) <= eps
                    }) || winding(area, m) != 0
                }
            };
            if held {
                // A foot between two kept spans is no point: the last one moves on.
                let foot = joined && feet.get(at).copied().unwrap_or(false);
                let last = pieces.last_mut().filter(|_| foot);
                match last.and_then(|piece| piece.last_mut()) {
                    Some(last) => *last = lerp2(a, b, s1),
                    None => extend(&mut pieces, lerp2(a, b, s0), lerp2(a, b, s1), joined),
                }
                joined = true;
            } else {
                whole = false;
                joined = false;
            }
        }
    }
    Ok((pieces, whole))
}

/// The edge tests of [`in_area`] by this thread, for the tests.
#[cfg(test)]
mod seen {
    use std::cell::Cell;

    thread_local! {
        static EDGES: Cell<u64> = const { Cell::new(0) };
    }

    pub(super) fn edge() {
        EDGES.set(EDGES.get() + 1);
    }

    /// The tests since the last call.
    pub(super) fn take() -> u64 {
        EDGES.take()
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_host::Cancel;

    use super::*;

    /// A comb of `teeth` teeth of width 1 at distance 1, from y 0 to 10, on a bar below.
    fn comb(teeth: u32) -> Area {
        let mut ring = vec![[0.0, -1.0], [2.0 * f64::from(teeth), -1.0]];
        for k in (0..teeth).rev() {
            let x = 2.0 * f64::from(k);
            ring.extend([[x + 1.0, 0.0], [x + 1.0, 10.0], [x, 10.0], [x, 0.0]]);
        }
        vec![vec![ring]]
    }

    /// Where a comb stands in [`slanted`]: `(x, y)` at `x along + y up`, moved up by `foot`.
    type Place = ([f64; 2], [f64; 2], f64);

    fn place([x, y]: [f64; 2], (along, up, foot): Place) -> [f64; 2] {
        [x * along[0] + y * up[0], x * along[1] + y * up[1] + foot]
    }

    /// The two slanted places of a comb: turned by 22.7 degrees and on a slope of 3/7.
    fn places() -> [(&'static str, Place); 2] {
        let (sin, cos) = 22.7f64.to_radians().sin_cos();
        [
            ("a turned comb", ([cos, sin], [-sin, cos], 0.0)),
            ("a comb on a slope of 3/7", ([7.0, 3.0], [0.0, 1.0], 37.0)),
        ]
    }

    /// Slanted combs and the line along their tops, cut to a box: collinear with the edges only up
    /// to rounding.
    fn slanted(teeth: u32) -> [(&'static str, Area, [[f64; 2]; 2]); 2] {
        places().map(|(name, at)| {
            let ring = comb(teeth).concat().concat();
            let ring = ring.into_iter().map(|p| place(p, at)).collect();
            let line = [place([-20.0, 10.0], at), place([500.0, 10.0], at)];
            let (kept, _) = polyline(&line, [-50.0, -50.0, 211.3, 223.7]);
            let kept = kept.concat();
            (name, vec![vec![ring]], [kept[0], kept[1]])
        })
    }

    /// [`parts`] without a budget.
    fn cut_by(line: &[[f64; 2]], area: &Area, eps: f64, few: usize) -> Parts {
        let mut meter = Meter::new(u64::MAX, "points", Cancel::new());
        parts(line, area, eps, few, &mut Work::off(), &mut meter).expect("no bound")
    }

    /// The sweep keeps the same parts as the area asked for each span, on lines over, along and
    /// beside vertices and edges.
    #[test]
    fn a_sweep_keeps_the_parts_of_a_line() {
        const STEP: f64 = 0.7;
        let scaled = |area: Area| -> Area {
            let ring = |ring: Vec<[f64; 2]>| ring.into_iter().map(|p| p.map(|v| v * STEP + 0.1));
            let shape = |shape: Vec<Vec<[f64; 2]>>| shape.into_iter().map(|r| ring(r).collect());
            area.into_iter().map(|s| shape(s).collect()).collect()
        };
        type Lines = Vec<[[f64; 2]; 2]>;
        let mut cases: Vec<(&str, Area, Lines)> = Vec::new();
        let teeth = scaled(comb(60));
        let top = 10.0 * STEP + 0.1;
        let across = |from: f64, to: f64| [[-1.0, from], [90.0, to]];
        cases.push((
            "a comb",
            teeth,
            vec![
                across(top + 0.01, top + 0.01),
                across(top, top),
                across(top - 1e-5, top - 1e-5),
                across(0.1, 0.1),
                across(0.1 - STEP, 0.1 - STEP),
                across(0.05, top + 0.05),
                [[90.0, 3.3], [-1.0, 3.3]],
            ],
        ));
        // Triangles of one shared vertex, 100 edges from it, on a line and beside it.
        let hub = [7.1, 7.1];
        let fan: Area = (0..50)
            .map(|k| {
                let at = |turn: f64| {
                    let (sin, cos) = (turn * std::f64::consts::TAU / 100.0).sin_cos();
                    [hub[0] + 6.3 * cos, hub[1] + 6.3 * sin]
                };
                let k = 2.0 * f64::from(k);
                vec![vec![hub, at(k + 0.3), at(k + 1.3)]]
            })
            .collect();
        cases.push((
            "a fan",
            fan,
            vec![
                [[0.0, 7.1], [15.0, 7.1]],
                [[0.0, 7.0], [15.0, 7.0]],
                [[0.0, 0.0], [14.2, 14.2]],
                [[7.1, 0.0], [7.1, 15.0]],
            ],
        ));
        let square = |low: f64, high: f64| vec![[low, low], [high, low], [high, high], [low, high]];
        let mut hole = square(3.0, 7.0);
        hole.reverse();
        let ring = scaled(vec![vec![square(0.0, 10.0), hole]]);
        let (edge, inner) = (0.1, 3.0 * STEP + 0.1);
        cases.push((
            "a ring",
            ring,
            vec![
                [[-1.0, 3.3], [9.0, 3.3]],
                [[-1.0, inner], [9.0, inner]],
                [[-1.0, edge], [9.0, edge]],
                [[inner, 9.0], [inner, -1.0]],
                [[-1.0, -1.0], [9.0, 9.0]],
            ],
        ));
        for teeth in [5, 12, 100] {
            for (name, area, line) in slanted(teeth) {
                cases.push((name, area, vec![line, [line[1], line[0]]]));
            }
        }
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 20) % below
        };
        for _ in 0..200 {
            let edges = 100 + next(301);
            let ring = (0..edges)
                .map(|_| [next(20) as f64, next(20) as f64])
                .collect();
            let at = |k: u64| k as f64 * STEP + 0.1;
            let (row, column) = (at(next(20)), at(next(20)));
            let lines = vec![
                [[-1.0, row], [15.0, row]],
                [[column, -1.0], [column, 15.0]],
                [[-1.0, at(next(20))], [15.0, at(next(20))]],
            ];
            cases.push(("a polygon", scaled(vec![vec![ring]]), lines));
        }
        let mut most = 0;
        for (name, area, lines) in &cases {
            for line in lines {
                let asked = cut_by(line, area, 1e-7, usize::MAX);
                most = most.max(asked.0.len());
                assert_eq!(cut_by(line, area, 1e-7, 0), asked, "{name}, {line:?}");
            }
        }
        assert!(most >= 30, "{most} parts at most");
    }

    /// The ends of an edge cut the line that runs along it or through them, and a vertex the line
    /// passes without leaving the area gives no point.
    #[test]
    fn the_ends_of_an_edge_cut_a_line_along_it() {
        const EPS: f64 = 1e-7;
        let far = |a: [f64; 2], b: [f64; 2]| libm::hypot(b[0] - a[0], b[1] - a[1]);
        // The name, the area, the line, the parts inside in the order of the line.
        type Case = (&'static str, Area, [[f64; 2]; 2], Vec<[[f64; 2]; 2]>);
        let mut cases: Vec<Case> = Vec::new();
        for teeth in [5, 12, 100] {
            for ((name, area, line), (_, at)) in slanted(teeth).into_iter().zip(places()) {
                let top = |k: u32| {
                    let x = 2.0 * f64::from(k);
                    [place([x, 10.0], at), place([x + 1.0, 10.0], at)]
                };
                // The box ends the line, in a top or between two.
                let tops = (0..teeth).map(top).filter(|top| top[0][0] < line[1][0]);
                let tops = tops.map(|[a, b]| [a, if b[0] < line[1][0] { b } else { line[1] }]);
                cases.push((name, area, line, tops.collect()));
            }
        }
        let square = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let over = |x: f64| [x, 10.0 + 0.13 * EPS * x];
        let (start, end) = (over(0.0), over(14.0));
        cases.push((
            "an edge that ends 1.3 eps beside the line",
            vec![vec![square]],
            [start, end],
            vec![[start, over(10.0)]],
        ));
        let corner = [3.4, 7.1];
        let (from, to) = ([3.5, 4.3], [3.1, 15.5]);
        cases.push((
            "a line out through a vertex",
            vec![vec![vec![[0.3, 2.7], [8.0, 1.4], corner]]],
            [from, to],
            vec![[from, corner]],
        ));
        let (low, high) = ([0.7, 0.5], [7.9, 5.9]);
        let side = vec![vec![vec![low, [4.3, 3.2], high, [0.7, 5.9]]]];
        cases.push((
            "a side with a vertex in its middle",
            side.clone(),
            [low, high],
            vec![[low, high]],
        ));
        let mut wrong = Vec::new();
        for (name, area, line, want) in &cases {
            for (back, few) in [
                (false, 0),
                (false, usize::MAX),
                (true, 0),
                (true, usize::MAX),
            ] {
                let (mut line, mut want) = (*line, want.clone());
                if back {
                    line.reverse();
                    want.reverse();
                    want.iter_mut().for_each(|part| part.reverse());
                }
                let (found, _) = cut_by(&line, area, EPS, few);
                let near = |part: &Vec<[f64; 2]>, want: &[[f64; 2]; 2]| {
                    far(part[0], want[0]) <= 3.0 * EPS
                        && far(part[part.len() - 1], want[1]) <= 3.0 * EPS
                        && part.windows(2).all(|step| far(step[0], step[1]) >= EPS)
                };
                let same = found.len() == want.len()
                    && found.iter().zip(&want).all(|(part, want)| near(part, want));
                if !same {
                    let length = |p: &Vec<[f64; 2]>| far(p[0], p[p.len() - 1]);
                    let sum = found.iter().map(length).sum::<f64>();
                    let all = want.iter().map(|w| far(w[0], w[1])).sum::<f64>();
                    wrong.push(format!(
                        "{name}, back {back}, few {few}: {} parts of {sum} pt, not {} of {all} pt",
                        found.len(),
                        want.len()
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        for few in [0, usize::MAX] {
            let (found, _) = cut_by(&[low, high], &side, EPS, few);
            assert_eq!(found, [[low, high]], "no point at the vertex passed");
        }
    }

    /// Without a budget and with one span a segment nothing is counted, and the cancel flag
    /// still ends the reading of the edges.
    #[test]
    fn reading_the_edges_of_an_area_is_cancelled() {
        let ring = (0..1_000)
            .map(|k| {
                let (sin, cos) = (f64::from(k) * std::f64::consts::TAU / 1_000.0).sin_cos();
                [100.0 * cos, 100.0 * sin]
            })
            .collect();
        let line: Vec<_> = (0..=100).map(|k| [f64::from(k % 2), 0.3]).collect();
        let cancel = Cancel::new();
        let mut meter = Meter::new(u64::MAX, "points", cancel.clone());
        // Its first poll is spent before the flag is set.
        meter.add(1).expect("a point");
        cancel.cancel();
        let area = vec![vec![ring]];
        let error = in_area(&line, &area, 1e-6, &mut Work::off(), &mut meter);
        assert_eq!(error.expect_err("a stop").code(), "geometry.cancelled");
    }

    /// The edge tests of a line over a comb of 1 000 teeth grow with its edges and its spans, not
    /// with their product.
    #[test]
    fn the_spans_of_a_line_do_not_multiply_its_edges() {
        let area = comb(1_000);
        let edges = area.iter().flatten().map(Vec::len).sum::<usize>() as u64;
        for line in [
            [[-1.0, 5.0], [2_001.0, 5.0]],
            [[-1.0, 1.0], [2_001.0, 9.0]],
            [[2_001.0, 3.0], [-1.0, 4.0]],
        ] {
            seen::take();
            let (pieces, whole) = cut_by(&line, &area, 1e-6, FEW);
            let tests = seen::take();
            let spans = 2_001;
            println!("{edges} edges, {spans} spans: {tests} tests");
            assert_eq!((pieces.len(), whole), (1_000, false));
            assert!(tests <= 64 * (edges + spans), "{tests} tests");
        }
    }
}
