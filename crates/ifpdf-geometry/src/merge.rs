//! Runs of short line segments of an undashed stroke merged before the stroker (a stroke of 10^5
//! segments across a query cost the stroker every segment and the union every piece). A run keeps
//! its first and its last segment as they are, so every join between runs and next to curves,
//! moves, closes and zero-length segments is the renderer's own; the vertices between them are
//! replaced by one chord. A vertex is dropped when it lies within `eps` of the chord in default
//! user space, the distances of the run's vertices from the chord's start grow along it, and its
//! own turn, and the turns of the two new joins at the chord's ends, are so small that each join
//! reaches less than `eps` beyond the offset `hw` of its segments. With butt or square caps, an
//! open subpath keeps every vertex within `2 hw + eps` of its start or its end, so nothing new
//! reaches a cap. The outline then differs from the renderer's by less than `2 eps` (the path
//! moves by `eps`, a join by `eps` more) plus the flattening tolerance. The result depends on the
//! path, the CTM, `eps`, `hw` and the cap only, not on the query.
use crate::store::{Seg, apply};

/// The largest turn (radians) of a join that may change: its miter, `hw / cos(θ / 2)` from the
/// vertex, reaches at most `eps` beyond the offset `hw` of its segments.
fn turn_limit(hw: f64, eps: f64) -> f64 {
    if hw <= 0.0 {
        return std::f64::consts::PI;
    }
    2.0 * libm::acos(hw / (hw + eps))
}

/// The angle of `v` relative to `base` (radians), in (-π, π].
fn relative(v: [f64; 2], base: f64) -> f64 {
    let mut a = libm::atan2(v[1], v[0]) - base;
    if a <= -std::f64::consts::PI {
        a += std::f64::consts::TAU;
    } else if a > std::f64::consts::PI {
        a -= std::f64::consts::TAU;
    }
    a
}

/// The turn (radians, 0 to π) from direction `a` to direction `b`.
fn turn(a: [f64; 2], b: [f64; 2]) -> f64 {
    libm::atan2(a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1]).abs()
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

/// A vertex in user space and in default user space.
type Vertex = ([f64; 2], [f64; 2]);

/// One run after its kept first segment, which ends at `anchor`.
struct Run {
    /// The anchor in default user space: the chord's start.
    anchor: [f64; 2],
    /// The direction of the kept first segment.
    incoming: [f64; 2],
    /// The directions of a chord from the anchor that keep every dropped vertex within `eps`:
    /// [`lo`, `hi`] relative to `base`, once a dropped vertex lies farther than `eps`.
    cone: Option<(f64, f64, f64)>,
    /// The vertices after the anchor: the one before the last (with the turn at it small) and
    /// the last.
    before: Option<(Vertex, bool)>,
    last: Option<Vertex>,
}

impl Run {
    /// The run's segments after its first: the chord to the vertex before the last, the last.
    fn end(self, out: &mut Vec<Seg>) {
        if let Some(((p, _), _)) = self.before {
            out.push(Seg::Line(p));
        }
        if let Some((p, _)) = self.last {
            out.push(Seg::Line(p));
        }
    }
}

/// The start and the end (default user space) of every open subpath of `user`, in order; a
/// subpath that ends with a close gives `None`.
fn ends(user: &[Seg], ctm: &[f64; 6]) -> Vec<Option<[[f64; 2]; 2]>> {
    let mut out = Vec::new();
    let mut current: Option<[[f64; 2]; 2]> = None;
    for seg in user {
        match *seg {
            Seg::Move(p) => {
                out.push(current.take());
                let p = apply(ctm, p);
                current = Some([p, p]);
            }
            Seg::Line(p) | Seg::Cubic(_, _, p) => {
                if let Some(c) = current.as_mut() {
                    c[1] = apply(ctm, p);
                }
            }
            Seg::Close => {
                current = None;
            }
        }
    }
    out.push(current);
    out
}

/// The path `user` (in user space, mapped by `ctm`) with runs of line segments merged; `None`
/// when no vertex is dropped. `hw` is the largest half width in default user space; `capped`:
/// butt or square caps.
pub(crate) fn lines(
    user: &[Seg],
    ctm: &[f64; 6],
    eps: f64,
    hw: f64,
    capped: bool,
) -> Option<Vec<Seg>> {
    let limit = turn_limit(hw, eps);
    let ends = if capped { ends(user, ctm) } else { Vec::new() };
    // The ends of the current subpath, and the distance from them within which vertices are kept.
    let (mut subpath, guard) = (0usize, 2.0 * hw + eps);
    let near_end = |subpath: usize, q: [f64; 2]| {
        ends.get(subpath).copied().flatten().is_some_and(|e| {
            e.iter()
                .any(|p| libm::hypot(q[0] - p[0], q[1] - p[1]) <= guard)
        })
    };
    let mut out: Vec<Seg> = Vec::with_capacity(user.len());
    let mut dropped = false;
    let mut run: Option<Run> = None;
    // The current point in user space and default user space.
    let mut at: Option<Vertex> = None;
    for seg in user {
        let Seg::Line(p) = *seg else {
            if let Some(r) = run.take() {
                r.end(&mut out);
            }
            out.push(*seg);
            if matches!(seg, Seg::Move(_)) {
                subpath += 1;
            }
            at = match *seg {
                Seg::Move(p) | Seg::Cubic(_, _, p) => Some((p, apply(ctm, p))),
                _ => None,
            };
            continue;
        };
        let q = apply(ctm, p);
        let Some((_, from)) = at else {
            out.push(*seg);
            continue;
        };
        at = Some((p, q));
        if q == from || near_end(subpath, q) {
            // A segment of zero length is kept, and so are its neighbours; so is a vertex near a
            // cap.
            if let Some(r) = run.take() {
                r.end(&mut out);
            }
            out.push(*seg);
            continue;
        }
        let Some(r) = run.as_mut() else {
            // The first segment of a run is kept.
            out.push(*seg);
            run = Some(Run {
                anchor: q,
                incoming: sub(q, from),
                cone: None,
                before: None,
                last: None,
            });
            continue;
        };
        let Some(last) = r.last else {
            r.last = Some((p, q));
            continue;
        };
        // The turn of the original join at the last vertex.
        let prev = r.before.map_or(r.anchor, |(before, _)| before.1);
        let small = turn(sub(last.1, prev), sub(q, last.1)) <= limit;
        let Some((before, before_small)) = r.before else {
            r.before = Some((last, small));
            r.last = Some((p, q));
            continue;
        };
        // Drop `before`: the chord would end at `last`, and the run at `q`.
        let v = sub(last.1, r.anchor);
        let d = libm::hypot(v[0], v[1]);
        let b = sub(before.1, r.anchor);
        let db = libm::hypot(b[0], b[1]);
        let cone = if db > eps {
            let delta = libm::asin(eps / db);
            let (base, lo, hi) = r.cone.unwrap_or((libm::atan2(b[1], b[0]), -delta, delta));
            let phi = relative(b, base);
            Some((base, lo.max(phi - delta), hi.min(phi + delta)))
        } else {
            r.cone
        };
        let inside = cone.is_none_or(|(base, lo, hi)| {
            let phi = relative(v, base);
            lo <= phi && phi <= hi
        });
        let fits = before_small
            && d > db
            && inside
            && turn(r.incoming, v) <= limit
            && turn(v, sub(q, last.1)) <= limit;
        if fits {
            dropped = true;
            r.cone = cone;
            r.before = Some((last, small));
            r.last = Some((p, q));
            continue;
        }
        // The run ends at `last`; a new one starts with the segment to `q`, kept.
        if let Some(r) = run.take() {
            r.end(&mut out);
        }
        out.push(*seg);
        run = Some(Run {
            anchor: q,
            incoming: sub(q, last.1),
            cone: None,
            before: None,
            last: None,
        });
    }
    if let Some(r) = run.take() {
        r.end(&mut out);
    }
    dropped.then_some(out)
}
