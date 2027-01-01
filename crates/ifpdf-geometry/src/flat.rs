//! Flattening (D6): curves into polylines within a tolerance in points, against a working box,
//! and the count of the points a call makes.
use ifpdf_host::Cancel;

use crate::Error;
use crate::cost::{self, Work};
use crate::store::Seg;

/// The steps beyond which a cubic whose control box meets the working box is split at its
/// parameter middle.
const SPLIT: u64 = 1 << 10;
/// The most steps of one (sub)curve.
pub(crate) const CAP: u64 = 1 << 20;
/// The depth of the middle splits.
const DEPTH: u32 = 48;
/// The cancel flag is polled every this many points.
const POLL: u64 = 4096;
/// And every this many edges of an area read ([`Meter::read`]).
const READ: u64 = 1 << 16;

/// The count of the points a call makes, against its limit; the cancel flag is polled every
/// 4 096 points and every 65 536 edges of a clip area read.
pub(crate) struct Meter {
    pub(crate) count: u64,
    limit: u64,
    what: &'static str,
    cancel: Cancel,
    poll: u64,
    /// The edges read since the last poll for them.
    read: u64,
}

impl Meter {
    pub(crate) fn new(limit: u64, what: &'static str, cancel: Cancel) -> Meter {
        Meter {
            count: 0,
            limit,
            what,
            cancel,
            poll: 0,
            read: 0,
        }
    }

    /// `edges` of an area are read, which counts nothing: `geometry.cancelled` once the flag is
    /// set.
    pub(crate) fn read(&mut self, edges: u64) -> Result<(), Error> {
        self.read = self.read.saturating_add(edges);
        if self.read >= READ {
            self.read = 0;
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
        }
        Ok(())
    }

    /// Starts the count again (one hit of `edges`).
    pub(crate) fn reset(&mut self) {
        self.count = 0;
        self.poll = 0;
    }

    /// Counts `points` more: `geometry.limit` past the limit, `geometry.cancelled` once the flag
    /// is set.
    pub(crate) fn add(&mut self, points: u64) -> Result<(), Error> {
        self.count = self.count.saturating_add(points);
        if self.count > self.limit {
            return Err(Error::Limit {
                what: String::from(self.what),
                need: self.count,
                limit: self.limit,
            });
        }
        if self.count >= self.poll {
            self.poll = self.count.saturating_add(POLL);
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
        }
        Ok(())
    }
}

/// What flattening counts, before it makes the points: the meter's points, and for an edges
/// query its work, steps and chords weighed apart.
pub(crate) trait Tally {
    /// `n` steps of a curve within the working box.
    fn steps(&mut self, n: u64) -> Result<(), Error>;
    /// One point that costs no step: a curve outside the working box (its chord), a move, a line.
    fn point(&mut self) -> Result<(), Error>;
}

impl Tally for Meter {
    fn steps(&mut self, n: u64) -> Result<(), Error> {
        self.add(n)
    }

    fn point(&mut self) -> Result<(), Error> {
        self.add(1)
    }
}

/// The meter of a hit with the work of its edges query: a step or a point is charged before it
/// is made, the meter counting its points for [`crate::Limits::flattened`].
pub(crate) struct Metered<'a> {
    pub(crate) meter: &'a mut Meter,
    pub(crate) work: &'a mut Work,
}

impl Tally for Metered<'_> {
    fn steps(&mut self, n: u64) -> Result<(), Error> {
        self.work.charge(n.saturating_mul(cost::STEP))?;
        self.meter.add(n)
    }

    fn point(&mut self) -> Result<(), Error> {
        self.work.charge(cost::POINT)?;
        self.meter.add(1)
    }
}

/// A flattened subpath: its points and whether `h` (or `re`) closed it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sub {
    pub(crate) points: Vec<[f64; 2]>,
    pub(crate) closed: bool,
}

/// The flattening of one call: the tolerance and whether a curve was capped.
pub(crate) struct Flat {
    pub(crate) t: f64,
    /// A (sub)curve took [`CAP`] steps: its points may lie farther than `t` from the curve.
    pub(crate) capped: bool,
}

/// The least `n` that keeps every point of the cubic within `t` of its polyline of `n` equal
/// parameter steps: `ceil(sqrt(3 d / (4 t)))`, `d` the larger length of the two second
/// differences of the control points; 1 when `d` is 0. Saturates for a huge `d`.
pub(crate) fn steps(c: &[[f64; 2]; 4], t: f64) -> u64 {
    // Halves first: the differences of points near the f64 limit stay finite.
    let second = |a: [f64; 2], b: [f64; 2], e: [f64; 2]| {
        let x = a[0] / 2.0 - b[0] + e[0] / 2.0;
        let y = a[1] / 2.0 - b[1] + e[1] / 2.0;
        2.0 * libm::hypot(x, y)
    };
    let [p0, p1, p2, p3] = *c;
    let d = second(p0, p1, p2).max(second(p1, p2, p3));
    if d == 0.0 {
        return 1;
    }
    let n = (3.0 * d / (4.0 * t)).sqrt().ceil();
    if n.is_finite() && n >= 1.0 {
        // `as` saturates at `u64::MAX`.
        n as u64
    } else if n.is_finite() {
        1
    } else {
        u64::MAX
    }
}

/// The point of the cubic at parameter `s`.
pub(crate) fn point_at(c: &[[f64; 2]; 4], s: f64) -> [f64; 2] {
    let r = 1.0 - s;
    let w = [r * r * r, 3.0 * r * r * s, 3.0 * r * s * s, s * s * s];
    let [p0, p1, p2, p3] = *c;
    [
        w[0] * p0[0] + w[1] * p1[0] + w[2] * p2[0] + w[3] * p3[0],
        w[0] * p0[1] + w[1] * p1[1] + w[2] * p2[1] + w[3] * p3[1],
    ]
}

fn mid(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] / 2.0 + b[0] / 2.0, a[1] / 2.0 + b[1] / 2.0]
}

/// The two halves of the cubic at its parameter middle.
fn split(c: &[[f64; 2]; 4]) -> ([[f64; 2]; 4], [[f64; 2]; 4]) {
    let [p0, p1, p2, p3] = *c;
    let a = mid(p0, p1);
    let b = mid(p1, p2);
    let e = mid(p2, p3);
    let ab = mid(a, b);
    let be = mid(b, e);
    let m = mid(ab, be);
    ([p0, a, ab, m], [m, be, e, p3])
}

fn control_box(c: &[[f64; 2]; 4]) -> [f64; 4] {
    let mut b = [c[0][0], c[0][1], c[0][0], c[0][1]];
    for p in c {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    }
    b
}

/// The boxes meet (closed sides).
pub(crate) fn meets(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

impl Flat {
    pub(crate) fn new(t: f64) -> Flat {
        Flat { t, capped: false }
    }

    /// Appends the points of the cubic after its start to `out`. With a working box `q`: a
    /// (sub)curve whose control box misses `q` is its chord, one that meets it and needs more
    /// than 2^10 steps is split at its middle, to a depth of 48. A (sub)curve that still needs
    /// more than 2^20 steps takes 2^20 and sets `capped`.
    pub(crate) fn cubic<T: Tally>(
        &mut self,
        c: [[f64; 2]; 4],
        q: Option<[f64; 4]>,
        meter: &mut T,
        out: &mut Vec<[f64; 2]>,
    ) -> Result<(), Error> {
        let mut stack = vec![(c, 0u32)];
        while let Some((c, depth)) = stack.pop() {
            if let Some(q) = q
                && !meets(control_box(&c), q)
            {
                meter.point()?;
                out.push(c[3]);
                continue;
            }
            let mut n = steps(&c, self.t);
            if n > SPLIT && q.is_some() && depth < DEPTH {
                let (head, tail) = split(&c);
                stack.push((tail, depth + 1));
                stack.push((head, depth + 1));
                continue;
            }
            if n > CAP {
                n = CAP;
                self.capped = true;
            }
            meter.steps(n)?;
            out.reserve(usize::try_from(n).unwrap_or(usize::MAX));
            let steps = n as f64;
            for at in 1..n {
                out.push(point_at(&c, at as f64 / steps));
            }
            out.push(c[3]);
        }
        Ok(())
    }

    /// The subpaths of a path, curves flattened (`q` as in [`Flat::cubic`]). A segment after `h`
    /// without a move starts a new subpath at the closed one's start (ISO 32000-2, 8.5.2.1).
    pub(crate) fn path<T: Tally>(
        &mut self,
        segs: &[Seg],
        q: Option<[f64; 4]>,
        meter: &mut T,
    ) -> Result<Vec<Sub>, Error> {
        let mut subs = Vec::new();
        let mut open: Option<Sub> = None;
        let mut start = [0.0, 0.0];
        let mut at = [0.0, 0.0];
        for seg in segs {
            match *seg {
                Seg::Move(p) => {
                    subs.extend(open.take());
                    meter.point()?;
                    open = Some(Sub {
                        points: vec![p],
                        closed: false,
                    });
                    start = p;
                    at = p;
                }
                Seg::Line(p) => {
                    meter.point()?;
                    let sub = open.get_or_insert_with(|| Sub {
                        points: vec![at],
                        closed: false,
                    });
                    sub.points.push(p);
                    at = p;
                }
                Seg::Cubic(a, b, e) => {
                    let sub = open.get_or_insert_with(|| Sub {
                        points: vec![at],
                        closed: false,
                    });
                    self.cubic([at, a, b, e], q, meter, &mut sub.points)?;
                    at = e;
                }
                Seg::Close => {
                    if let Some(mut sub) = open.take() {
                        sub.closed = true;
                        subs.push(sub);
                    }
                    at = start;
                }
            }
        }
        subs.extend(open);
        Ok(subs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The distance from `p` to the segment `a`–`b`.
    fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx * dx + dy * dy;
        let s = if len == 0.0 {
            0.0
        } else {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0.0, 1.0)
        };
        (p[0] - a[0] - s * dx).hypot(p[1] - a[1] - s * dy)
    }

    /// The largest distance of 1 000 samples of the cubic from its polyline.
    fn worst(c: &[[f64; 2]; 4], line: &[[f64; 2]]) -> f64 {
        (0..=1000)
            .map(|at| {
                let p = point_at(c, f64::from(at) / 1000.0);
                line.windows(2)
                    .map(|w| to_segment(p, w[0], w[1]))
                    .fold(f64::INFINITY, f64::min)
            })
            .fold(0.0, f64::max)
    }

    /// D6's bound, computed here from its formula.
    fn bound(c: &[[f64; 2]; 4], t: f64) -> u64 {
        let len = |a: [f64; 2], b: [f64; 2], e: [f64; 2]| {
            libm::hypot(a[0] - 2.0 * b[0] + e[0], a[1] - 2.0 * b[1] + e[1])
        };
        let d = len(c[0], c[1], c[2]).max(len(c[1], c[2], c[3]));
        if d == 0.0 {
            1
        } else {
            (3.0 * d / (4.0 * t)).sqrt().ceil() as u64
        }
    }

    /// T2 `flatten_bound`: every sample of each curve lies within `t` of its polyline, and the
    /// count of segments is D6's bound; a curve with a control point 10^12 pt away and no
    /// working box takes 2^20 steps and is capped.
    #[test]
    fn flatten_bound() {
        let t = 0.1;
        let curves: [(&str, [[f64; 2]; 4]); 5] = [
            (
                "straight",
                [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [30.0, 0.0]],
            ),
            (
                "tiny",
                [[5.0, 5.0], [5.02, 5.04], [5.04, 5.02], [5.06, 5.0]],
            ),
            (
                "s-shaped",
                [[0.0, 0.0], [100.0, 120.0], [0.0, -120.0], [100.0, 0.0]],
            ),
            (
                "cusp",
                [[0.0, 0.0], [100.0, 100.0], [0.0, 100.0], [100.0, 0.0]],
            ),
            // A quadratic arc raised to a cubic: its second derivative is constant, so the bound
            // is tight and half the count misses `t`.
            (
                "page-sized",
                [[0.0, 0.0], [400.0, 1200.0], [800.0, 1200.0], [1200.0, 0.0]],
            ),
        ];
        for (name, c) in curves {
            let mut flat = Flat::new(t);
            let mut meter = Meter::new(u64::MAX, "points", Cancel::new());
            let mut line = vec![c[0]];
            flat.cubic(c, None, &mut meter, &mut line)
                .expect("flattened");
            let n = (line.len() - 1) as u64;
            assert_eq!(n, bound(&c, t), "{name}: the count");
            assert!(!flat.capped, "{name}: not capped");
            let far = worst(&c, &line);
            assert!(far <= t, "{name}: a sample {far} pt from the polyline");
        }
        assert_eq!(bound(&curves[0].1, t), 1, "a straight cubic is one segment");
        assert_eq!(bound(&curves[1].1, t), 1, "a tiny cubic is one segment");
        assert!(
            bound(&curves[4].1, t) > 50,
            "a page-sized cubic is many segments"
        );
        // A control point 10^12 pt away, no working box: 2^20 steps, capped.
        let far = [[0.0, 0.0], [1e12, 1e12], [200.0, 0.0], [300.0, 0.0]];
        let mut flat = Flat::new(t);
        let mut meter = Meter::new(u64::MAX, "points", Cancel::new());
        let mut line = vec![far[0]];
        flat.cubic(far, None, &mut meter, &mut line)
            .expect("flattened");
        assert!(bound(&far, t) > CAP);
        assert_eq!((line.len() - 1) as u64, CAP);
        assert!(flat.capped);
        assert_eq!(meter.count, CAP);
    }
}
