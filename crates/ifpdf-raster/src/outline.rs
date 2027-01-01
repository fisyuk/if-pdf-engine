//! A device path in `fixed`: flattening (§3) and the guard box (R4). The result is subpaths as
//! polylines; an edge is a segment between neighbouring points of a subpath and the implicit
//! closing.

use crate::fixed::to_fixed;
use crate::flatten::{self, FPoint};
use crate::guard::{Frame, inside};
use crate::limits::{Error, Limits, check, reserve};
use crate::path::{DPoint, Item, Path};

/// The flattening method (§3.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Method {
    /// Exact sampling with an end correction (fill of up to 50 subpaths, any clip).
    Exact,
    /// Halving with a floor (fill of more than 50 subpaths).
    Bisect,
}

/// A box in `fixed`: [x0, x1] × [y0, y1].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FBox {
    pub(crate) x0: i64,
    pub(crate) y0: i64,
    pub(crate) x1: i64,
    pub(crate) y1: i64,
}

impl FBox {
    fn point(p: FPoint) -> FBox {
        FBox {
            x0: p.0,
            y0: p.1,
            x1: p.0,
            y1: p.1,
        }
    }

    fn add(&mut self, p: FPoint) {
        self.x0 = self.x0.min(p.0);
        self.y0 = self.y0.min(p.1);
        self.x1 = self.x1.max(p.0);
        self.y1 = self.y1.max(p.1);
    }
}

/// A polyline point in memory: `fixed` coordinates of 32 bits each — which is what `to_fixed`
/// gives, and flattening does not leave the box of the control points. The count is in [`FPoint`]
/// ([`wide`]).
pub(crate) type Stored = (i32, i32);

/// A point for counting.
pub(crate) fn wide(p: Stored) -> FPoint {
    (i64::from(p.0), i64::from(p.1))
}

/// A point to memory; values beyond 32 bits do not come here, the clamp does not panic.
fn store(p: FPoint) -> Stored {
    let narrow = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    (narrow(p.0), narrow(p.1))
}

/// Subpaths as polylines in `fixed`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Outline {
    pub(crate) points: Vec<Stored>,
    /// The end of a subpath in `points` (exclusive), in order.
    pub(crate) ends: Vec<usize>,
    /// The box of the source path with the control points of curves (§4.2 item 1).
    pub(crate) source: Option<FBox>,
    /// The subpaths that [`Outline::touch`] moved.
    pub(crate) touched: usize,
}

impl Outline {
    /// A subpath without an area on a whole coordinate goes one unit into the pixel that holds it,
    /// to the right and down ([`crate::Coverage::Touched`]).
    pub(crate) fn touch(&mut self) {
        let whole = |v: i32| v & 255 == 0;
        let mut start = 0;
        for &end in &self.ends {
            let sub = self.points.get_mut(start..end).unwrap_or_default();
            start = end;
            let Some(&(x, y)) = sub.first() else {
                continue;
            };
            let (mut on_x, mut on_y) = (whole(x), whole(y));
            for p in &*sub {
                on_x &= p.0 == x;
                on_y &= p.1 == y;
                if !on_x && !on_y {
                    break;
                }
            }
            if !on_x && !on_y {
                continue;
            }
            self.touched += 1;
            for p in sub {
                p.0 = p.0.saturating_add(i32::from(on_x));
                p.1 = p.1.saturating_add(i32::from(on_y));
                if let Some(source) = &mut self.source {
                    source.add(wide(*p));
                }
            }
        }
    }

    /// Subpaths: slices of points.
    pub(crate) fn subpaths(&self) -> impl Iterator<Item = &[Stored]> {
        let mut start = 0;
        self.ends.iter().map(move |&end| {
            let sub = self.points.get(start..end).unwrap_or_default();
            start = end;
            sub
        })
    }

    /// Edges: a subpath of m points has m (m − 1 segments and the closing).
    pub(crate) fn edges(&self) -> usize {
        self.points.len()
    }

    /// A byte estimate: points and subpath ends.
    pub(crate) fn memory(&self) -> u64 {
        (self.points.capacity() * size_of::<Stored>() + self.ends.capacity() * size_of::<usize>())
            as u64
    }

    /// The box of the flattened path.
    pub(crate) fn bounds(&self) -> Option<FBox> {
        let mut points = self.points.iter();
        let mut b = FBox::point(wide(*points.next()?));
        for p in points {
            b.add(wide(*p));
        }
        Some(b)
    }
}

fn fix(p: DPoint) -> FPoint {
    (i64::from(to_fixed(p.0)), i64::from(to_fixed(p.1)))
}

/// A point sink: count or write.
trait Points {
    fn push(&mut self, p: FPoint);
    /// The flattening points of a curve in `fixed` after P₀.
    fn curve(&mut self, p: &[FPoint; 4], k: u32, method: Method);
    /// The count passed the limit: the walk can stop.
    fn over(&self) -> bool {
        false
    }
}

/// Counting points with a limit: a curve in `fixed` — by the number of points in closed form,
/// without a walk. Beyond the limit the count freezes (R11): the walk further only finishes
/// counting the box of the source path (§4.2) — an invisible path over the limit gives no refusal.
struct Count {
    points: u64,
    limit: u64,
}

impl Points for Count {
    fn push(&mut self, _: FPoint) {
        if !self.over() {
            self.points = self.points.saturating_add(1);
        }
    }

    fn curve(&mut self, p: &[FPoint; 4], k: u32, method: Method) {
        if self.over() {
            return;
        }
        let n = match method {
            Method::Exact => flatten::exact_count(p, k as i32),
            Method::Bisect => 1u64.checked_shl(k).unwrap_or(u64::MAX),
        };
        self.points = self.points.saturating_add(n);
    }

    fn over(&self) -> bool {
        self.points > self.limit
    }
}

impl Points for Vec<Stored> {
    fn push(&mut self, p: FPoint) {
        Vec::push(self, store(p));
    }

    fn curve(&mut self, p: &[FPoint; 4], k: u32, method: Method) {
        match method {
            Method::Exact => flatten::exact(p, k as i32, &mut |q| Points::push(self, q)),
            Method::Bisect => flatten::bisect(p, k, &mut |q| Points::push(self, q)),
        }
    }
}

/// A path walk with the chosen sink: the same decisions at counting and at writing.
struct Walk<'a, P: Points> {
    frame: &'a Frame,
    method: Method,
    f: i64,
    out: P,
    /// The last point in the device: the start of the next edge.
    at: DPoint,
    source: Option<FBox>,
}

impl<P: Points> Walk<'_, P> {
    fn note(&mut self, p: FPoint) {
        match &mut self.source {
            Some(b) => b.add(p),
            None => self.source = Some(FBox::point(p)),
        }
    }

    /// A subpath point in `fixed`: in the range — as is, otherwise pressed to the box.
    fn place(&self, p: DPoint) -> FPoint {
        if inside(p) {
            fix(p)
        } else {
            fix(self.frame.clamp(p))
        }
    }

    fn start(&mut self, p: DPoint) {
        let q = self.place(p);
        self.note(q);
        self.out.push(q);
        self.at = p;
    }

    fn line(&mut self, q: DPoint) {
        let p = self.at;
        self.at = q;
        if inside(p) && inside(q) {
            let q = fix(q);
            self.note(q);
            self.out.push(q);
            return;
        }
        // Our own rule R4: an edge with an end beyond ±2²³ — through the box.
        if inside(p) && self.frame.clamp(p) != p {
            let start = fix(self.frame.clamp(p));
            self.note(start);
            self.out.push(start);
        }
        let frame = *self.frame;
        let mut points = Vec::new();
        frame.clip(p, q, &mut |point| points.push(fix(point)));
        // The end is in the range but beyond the box: from the box back to it, so that the next
        // edge inside the range goes without the box. This piece lies outside the box.
        if inside(q) && frame.clamp(q) != q {
            points.push(fix(q));
        }
        for point in points {
            self.note(point);
            self.out.push(point);
        }
    }

    fn curve(&mut self, c1: DPoint, c2: DPoint, c3: DPoint) {
        let p0 = self.at;
        if [p0, c1, c2, c3].iter().all(|p| inside(*p)) {
            let p = [fix(p0), fix(c1), fix(c2), fix(c3)];
            for q in &p {
                self.note(*q);
            }
            let k = flatten::split_depth(&p, self.f);
            self.out.curve(&p, k, self.method);
            self.at = c3;
            return;
        }
        // The count is already beyond the limit: for the box of the source path the control points
        // pressed to the guard box suffice (it is no smaller than the polyline box) — without
        // flattening in `f64`.
        if self.out.over() {
            for q in [c1, c2, c3] {
                let q = fix(self.frame.clamp(q));
                self.note(q);
            }
            self.at = c3;
            return;
        }
        // Our own rule R4: a control point beyond ±2²³ — flattening in `f64`, edges through the
        // box.
        let far = [p0, c1, c2, c3];
        let k = flatten::far_samples(&far, self.f);
        let n = 1u32 << k;
        for i in 1..=n {
            let point = if i == n {
                c3
            } else {
                flatten::far_point(&far, f64::from(i) / f64::from(n))
            };
            self.line(point);
        }
    }
}

/// Counting before writing (R11): the points of the subpaths and the box of the source path with
/// the control points of the curves (§4.2 item 1).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    pub(crate) points: u64,
    pub(crate) source: Option<FBox>,
    limit: u64,
}

impl Plan {
    /// The `edges` limit: beyond the limit `need` is the count at the moment it froze, not the
    /// whole path. It is checked after §4.2: a path that does not touch the clip gives no refusal.
    pub(crate) fn check(&self) -> Result<(), Error> {
        check("edges", self.points, self.limit)
    }

    /// The bytes of writing the points and the ends of the `subpaths` subpaths.
    pub(crate) fn memory(&self, subpaths: usize) -> u64 {
        self.points
            .saturating_mul(size_of::<Stored>() as u64)
            .saturating_add((subpaths as u64).saturating_mul(size_of::<usize>() as u64))
    }
}

/// Counting edges — without writing points; curves are counted in closed form. The box of the
/// source path is finished counting even beyond the `edges` limit.
///
pub(crate) fn plan(
    path: &Path,
    method: Method,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Plan {
    let limit = limits.edges as u64;
    let mut count = Walk {
        frame,
        method,
        f: flatten::tolerance(flatness),
        out: Count { points: 0, limit },
        at: (0.0, 0.0),
        source: None,
    };
    for sub in &path.subpaths {
        walk(&mut count, sub.start, &sub.items, sub.closed);
    }
    Plan {
        points: count.out.points,
        source: count.source,
        limit,
    }
}

/// Writing points by the count `plan` (R11: before allocation).
pub(crate) fn write(
    path: &Path,
    plan: &Plan,
    method: Method,
    flatness: f64,
    frame: &Frame,
) -> Result<Outline, Error> {
    let mut points = Vec::new();
    reserve(&mut points, plan.points as usize)?;
    let mut ends = Vec::new();
    reserve(&mut ends, path.subpaths.len())?;
    let mut write = Walk {
        frame,
        method,
        f: flatten::tolerance(flatness),
        out: points,
        at: (0.0, 0.0),
        source: None,
    };
    for sub in &path.subpaths {
        walk(&mut write, sub.start, &sub.items, sub.closed);
        ends.push(write.out.len());
    }
    Ok(Outline {
        points: write.out,
        ends,
        source: write.source,
        touched: 0,
    })
}

/// A path in `fixed`: first the edge count and the limit, then the writing (for tests).
#[cfg(test)]
pub(crate) fn outline(
    path: &Path,
    method: Method,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Result<Outline, Error> {
    let plan = plan(path, method, flatness, frame, limits);
    plan.check()?;
    write(path, &plan, method, flatness, frame)
}

/// A subpath walk.
fn walk<P: Points>(w: &mut Walk<'_, P>, start: DPoint, items: &[Item], closed: bool) {
    w.start(start);
    for item in items {
        match *item {
            Item::Line(q) => w.line(q),
            Item::Curve(c1, c2, c3) => w.curve(c1, c2, c3),
        }
    }
    // The implicit closing in a fill — a segment from the last point to the first (§2). If one of
    // its ends is beyond the range, it goes through the box explicitly, like any edge.
    if closed || !inside(start) || !inside(w.at) {
        w.line(start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

    fn frame() -> Frame {
        Frame::new(100, 100).unwrap()
    }

    /// The edge count before writing equals the written one; the `edges` limit — before allocation.
    #[test]
    fn count_matches_points_and_limit_applies() {
        let mut p = Path::new(ID);
        p.move_to(10.0, 10.0);
        p.curve_to(90.0, 10.0, 90.0, 90.0, 10.0, 90.0);
        p.line_to(1e9, 50.0);
        p.close();
        let o = outline(&p, Method::Exact, 1.0, &frame(), &Limits::default()).unwrap();
        let edges = o.edges();
        let limits = Limits {
            edges: edges - 1,
            ..Limits::default()
        };
        let err = outline(&p, Method::Exact, 1.0, &frame(), &limits).unwrap_err();
        assert_eq!(
            err,
            Error::Limit {
                what: "edges",
                need: edges as u64,
                limit: edges as u64 - 1
            }
        );
        let limits = Limits {
            edges,
            ..Limits::default()
        };
        assert!(outline(&p, Method::Exact, 1.0, &frame(), &limits).is_ok());
    }

    /// The edge count of a curve — in closed form, and beyond the limit the walk stops: a path of a
    /// thousand curves with a large k fails with the same count as a path of one (the count does
    /// not go beyond the first curve). The closed form equals the written one.
    #[test]
    fn count_stops_at_limit() {
        let curves = |n: usize| {
            let mut p = Path::new(ID);
            p.move_to(0.0, 0.0);
            for _ in 0..n {
                p.curve_to(1e6, 1e6, -1e6, 1e6, 0.0, 0.0);
            }
            p
        };
        let limits = Limits {
            edges: 1000,
            ..Limits::default()
        };
        for method in [Method::Exact, Method::Bisect] {
            let one = outline(&curves(1), method, 1.0, &frame(), &limits).unwrap_err();
            let many = outline(&curves(1000), method, 1.0, &frame(), &limits).unwrap_err();
            assert_eq!(one, many);
            let Error::Limit { need, .. } = one;
            let all = outline(&curves(1), method, 1.0, &frame(), &Limits::default()).unwrap();
            assert_eq!(need, all.edges() as u64);
            assert!(need > 4000);
        }
    }

    /// A closed subpath gets a closing segment; the box of the source path — with the control
    /// points of the curves.
    #[test]
    fn closed_subpath_and_source_box() {
        let mut p = Path::new(ID);
        p.move_to(10.0, 10.0);
        p.curve_to(10.0, -20.0, 30.0, -20.0, 30.0, 10.0);
        p.close();
        let o = outline(&p, Method::Bisect, 1.0, &frame(), &Limits::default()).unwrap();
        assert_eq!(o.points.first(), o.points.last());
        let source = o.source.unwrap();
        assert_eq!(source.y0, -20 * 256);
        assert!(o.bounds().unwrap().y0 > source.y0);
    }
}
