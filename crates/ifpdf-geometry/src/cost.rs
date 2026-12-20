//! The work of an edges query in units that track time (brief S1-260, design "Charges"): one unit
//! is about 10 ns of query work on the reference machine. Every charge is an integer from counts,
//! one weight per kind of work; no charge reads a clock (principle 5).
use ifpdf_content::FillRule;
use ifpdf_host::Cancel;

use crate::Error;
use crate::boolean;
use crate::cut::Area;

/// A candidate of the page's index, before its object.
pub(crate) const CANDIDATE: u64 = 2;
/// A control point of a path fed in: an object's path, a placed glyph, a stroke's user path.
pub(crate) const FED: u64 = 1;
/// A flattening step of a curve within the working box, before the steps.
pub(crate) const STEP: u64 = 4;
/// A point that costs no step: a curve outside the working box (its chord), a move, a line; a
/// point of a stroke's line as a path, after.
pub(crate) const POINT: u64 = 1;
/// An input vertex of a normalisation.
pub(crate) const NORMALIZE: u64 = 10;
/// An input vertex of an intersection: its contours' and its clip area's.
pub(crate) const INTERSECT: u64 = 3;
/// An input vertex of a union.
pub(crate) const UNION: u64 = 21;
/// A pair of edges the crossing sweep tests, or an edge it enters.
pub(crate) const PAIR: u64 = 3;
/// The crossing term: `CROSSING · X · isqrt(X / v)`.
pub(crate) const CROSSING: u64 = 32;
/// An output vertex of a polygon operation (the cuts, rings and cleaning that follow), after.
pub(crate) const OUTPUT: u64 = 6;
/// A piece edge of the stroker (`StrokeWork::edges`), within it: `(edges · PIECE_EDGE) >>
/// PIECE_SHIFT`, 11/8 of a unit (the coordinator's ruling after run 2: the stroker's time tracks
/// its piece edges, 13.2 to 16.1 ns each, not its segments).
pub(crate) const PIECE_EDGE: u64 = 11;
/// The shift of [`PIECE_EDGE`].
pub(crate) const PIECE_SHIFT: u32 = 3;
/// A segment of a thin stroke (width 0, or a reach within half the tolerance: stroked at width 0,
/// so it makes thin segments and no piece edges), within the stroker (`StrokeWork::segments`;
/// the coordinator's rulings after run 3, SR2: about 22 ns each in the run-3 probe).
pub(crate) const THIN_SEGMENT: u64 = 2;
/// A contour item of a stroke mark, as it comes.
pub(crate) const MARK: u64 = 1;
/// The edge test of a line against a clip area: `(segments · clip-area vertices) >> EDGE_TEST`.
pub(crate) const EDGE_TEST: u32 = 3;
/// A bounds hit (an image, a form, a shading), before.
pub(crate) const BOUNDS: u64 = 4;
/// One comparison of the visibility test (brief S1-265, security review): a cover a glyph's scan
/// visits, or a group frame a run's chain or a cover's class walks, before.
pub(crate) const SCAN: u64 = 1;

/// The cancel flag is polled every this many units.
const POLL: u64 = 4096;
/// The sweep compares its running charge with the budget left every this many pair tests.
const CHECK: u64 = 1024;
/// The `what` of the error a refused charge ends a query with ([`Work::gave_up`]).
const BUDGET: &str = "the work budget of an edges query";

/// The work of an edges query against its budget: one counter every charge goes through.
pub(crate) struct Work {
    pub(crate) count: u64,
    budget: u64,
    cancel: Cancel,
    poll: u64,
    /// Whether charges are kept (an edges query); `ink` keeps none.
    on: bool,
    /// A charge was refused: the query gives up.
    pub(crate) gave_up: bool,
    /// The edges of the operation being charged, and those it pairs with ([`sweep`]'s `others`).
    edges: Vec<Edge>,
    others: Vec<Edge>,
    /// The buffers of the crossing count.
    sweeper: Sweeper,
    /// The polygon operations run.
    #[cfg(test)]
    ran: u64,
}

impl Work {
    /// No charge kept: the geometry of an `ink` call.
    pub(crate) fn off() -> Work {
        Work {
            count: 0,
            budget: u64::MAX,
            cancel: Cancel::new(),
            poll: 0,
            on: false,
            gave_up: false,
            edges: Vec::new(),
            others: Vec::new(),
            sweeper: Sweeper::default(),
            #[cfg(test)]
            ran: 0,
        }
    }

    /// The work of an edges query; `None`: no budget.
    pub(crate) fn new(budget: Option<u64>, cancel: Cancel) -> Work {
        Work {
            budget: budget.unwrap_or(u64::MAX),
            cancel,
            on: true,
            ..Work::off()
        }
    }

    /// The budget left.
    pub(crate) fn left(&self) -> u64 {
        self.budget.saturating_sub(self.count)
    }

    /// Whether the cancel flag is set.
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Makes the charge `n`, or refuses it whole when it would pass the budget: the count stays,
    /// [`Work::gave_up`] is set and the error is `geometry.limit`. The cancel flag is polled every
    /// 4 096 units.
    pub(crate) fn charge(&mut self, n: u64) -> Result<(), Error> {
        if !self.on {
            return Ok(());
        }
        if n > self.left() {
            self.gave_up = true;
            return Err(Error::Limit {
                what: String::from(BUDGET),
                need: self.count.saturating_add(n),
                limit: self.budget,
            });
        }
        self.count += n;
        if self.count >= self.poll {
            self.poll = self.count.saturating_add(POLL);
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
        }
        Ok(())
    }

    /// Runs a polygon operation.
    fn run(&mut self, run: impl FnOnce() -> Area) -> Area {
        #[cfg(test)]
        {
            self.ran += 1;
        }
        run()
    }
}

/// The vertices of an area.
pub(crate) fn vertices(area: &Area) -> u64 {
    area.iter().flatten().map(|r| r.len() as u64).sum()
}

/// The charge of the edge test of lines of `segments` segments against a clip area of `area`
/// vertices.
pub(crate) fn edge_test(segments: u64, area: u64) -> u64 {
    segments.saturating_mul(area) >> EDGE_TEST
}

/// The charge of the stroker's piece edges.
pub(crate) fn piece_edges(edges: u64) -> u64 {
    edges.saturating_mul(PIECE_EDGE) >> PIECE_SHIFT
}

/// The most piece edges whose charge ([`piece_edges`]) is within `left`: `11e >> 3 <= left` holds
/// exactly when `11e <= 8 · left + 7`.
pub(crate) fn piece_edges_within(left: u64) -> u64 {
    let most =
        ((u128::from(left) << PIECE_SHIFT) + (1 << PIECE_SHIFT) - 1) / u128::from(PIECE_EDGE);
    u64::try_from(most).unwrap_or(u64::MAX)
}

/// The charge of a thin stroke's segments.
pub(crate) fn thin_segments(segments: u64) -> u64 {
    segments.saturating_mul(THIN_SEGMENT)
}

/// The pair tests and the crossings of a sweep.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Sweep {
    pub(crate) pairs: u64,
    pub(crate) crossings: u64,
}

/// `a`, `b`, `c` turn left (above 0), right (below 0) or are collinear (0).
fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// The values are not both above 0 nor both below.
fn apart(x: f64, y: f64) -> bool {
    x <= 0.0 && y >= 0.0 || x >= 0.0 && y <= 0.0
}

/// Two segments whose boxes meet cross: by orientation, touching and collinear overlap included;
/// segments sharing an endpoint do not.
fn crosses(e: [[f64; 2]; 2], f: [[f64; 2]; 2]) -> bool {
    let ([a, b], [c, d]) = (e, f);
    if a == c || a == d || b == c || b == d {
        return false;
    }
    apart(orient(a, b, c), orient(a, b, d)) && apart(orient(c, d, a), orient(c, d, b))
}

/// An edge: the segment between two consecutive vertices of a ring.
type Edge = [[f64; 2]; 2];

/// The box of an edge, closed on every side: `[x0, y0, x1, y1]`.
fn bounds([a, b]: Edge) -> [f64; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].max(b[0]),
        a[1].max(b[1]),
    ]
}

/// An edge's place in an order: its key, then its index.
type Key = (f64, usize);

/// The order of keys: `f64::total_cmp`, ties by index.
fn by_key(a: &Key, b: &Key) -> std::cmp::Ordering {
    a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))
}

/// The live edges of one set by the order of their box's `x0` ([`by_key`]): a tree over the
/// places of that order holding at each node the largest `x1` of the live edges below it (`-inf`:
/// none).
#[derive(Default)]
struct Live {
    /// The `x0` and the edge at each place.
    x0: Vec<Key>,
    /// The tree: the root at 1, the children of `k` at `2k` and `2k + 1`, the leaves from `size`.
    max: Vec<f64>,
    size: usize,
}

impl Live {
    /// The edges of `x0`, none live yet; the buffers are kept.
    fn reset(&mut self, x0: impl Iterator<Item = Key>) {
        self.x0.clear();
        self.x0.extend(x0);
        self.x0.sort_unstable_by(by_key);
        self.size = self.x0.len().next_power_of_two();
        self.max.clear();
        self.max.resize(2 * self.size, f64::NEG_INFINITY);
    }

    /// The edge at `place` becomes live with its `x1`.
    fn insert(&mut self, place: usize, x1: f64) {
        let mut k = self.size + place;
        while let Some(m) = self.max.get_mut(k).filter(|m| **m < x1) {
            *m = x1;
            k /= 2;
        }
    }

    /// The edge at `place` is no longer live.
    fn remove(&mut self, place: usize) {
        let mut k = self.size + place;
        let mut value = f64::NEG_INFINITY;
        while let Some(m) = self.max.get_mut(k) {
            if *m == value {
                return;
            }
            *m = value;
            k /= 2;
            let child = |c: usize| self.max.get(c).copied().unwrap_or(f64::NEG_INFINITY);
            value = child(2 * k).max(child(2 * k + 1));
        }
    }

    /// Pushes to `out`, by place, the places of the live edges whose box meets `[x0, x1]` in
    /// `x`: those whose `x0` is at most `x1` and whose `x1` is at least `x0`.
    fn meeting(&self, [x0, x1]: [f64; 2], out: &mut Vec<usize>) {
        let end = self.x0.partition_point(|&(x, _)| x <= x1);
        self.below(1, 0, self.size, (end, x0), out);
    }

    /// [`Live::meeting`] under node `k`, which holds the places `from..from + len`.
    fn below(
        &self,
        k: usize,
        from: usize,
        len: usize,
        (end, x0): (usize, f64),
        out: &mut Vec<usize>,
    ) {
        if from >= end || self.max.get(k).is_none_or(|&m| m < x0) {
            return;
        }
        if len == 1 {
            out.push(from);
            return;
        }
        let half = len / 2;
        self.below(2 * k, from, half, (end, x0), out);
        self.below(2 * k + 1, from + half, half, (end, x0), out);
    }
}

/// At most this many edges are paired directly, every pair tested for meeting boxes.
const FEW: usize = 128;
/// The buffers of a count over more edges than this are not kept.
const KEEP: usize = 4096;

/// The buffers of the crossing count, kept by a query's [`Work`] from one operation to the next
/// up to [`KEEP`] edges: an operation that fits them allocates nothing.
#[derive(Default)]
pub(crate) struct Sweeper {
    /// The box and the edge of each edge, `edges` then `others`.
    items: Vec<([f64; 4], Edge)>,
    /// The live edges of `edges` and of `others`.
    sets: [Live; 2],
    /// Each edge's place in its set's order of `x0`.
    place: Vec<usize>,
    /// The edges by `y0`.
    by_y: Vec<Key>,
    /// The places [`Live::meeting`] found.
    found: Vec<usize>,
}

/// The pairs of edges whose boxes meet and those of them that cross (design "Charges"): the pairs
/// within `edges` and those between `edges` and `others`, never two of `others` (a normalised
/// area's edges, which do not cross). Edges with a coordinate that is not finite take no part.
///
/// Up to 128 edges every pair is tested for meeting boxes. Over that, a sweep in `y`: the edges in
/// the order of their box's `y0` ([`by_key`]), each meeting the live edges of the sets it pairs
/// with, then made live; the live edges of a set are a tree over the order of `x0` ([`Live`])
/// that finds those whose box meets the edge's in `x`, and one whose box ends below the edge's
/// `y0` leaves its set where found. Either way every pair whose boxes meet is found once and
/// tested by orientation ([`crosses`]), and the sweep's work is about `(n + pairs) · log n`.
/// An edge's entry counts as a pair test. `go_on` sees the running counts after the entries and
/// every 1 024 pair tests; `false` stops the sweep there.
pub(crate) fn sweep(
    edges: &[Edge],
    others: &[Edge],
    buffers: &mut Sweeper,
    go_on: impl FnMut(Sweep) -> bool,
) -> Sweep {
    let counts = buffers.count(edges, others, go_on);
    if buffers.items.capacity() > KEEP {
        *buffers = Sweeper::default();
    }
    counts
}

impl Sweeper {
    /// [`sweep`] in these buffers.
    fn count(
        &mut self,
        edges: &[Edge],
        others: &[Edge],
        mut go_on: impl FnMut(Sweep) -> bool,
    ) -> Sweep {
        let Sweeper {
            items,
            sets,
            place,
            by_y,
            found,
        } = self;
        let n = edges.len();
        items.clear();
        items.extend(edges.iter().chain(others).map(|&e| {
            let finite = e.iter().flatten().all(|v| v.is_finite());
            (if finite { bounds(e) } else { [f64::NAN; 4] }, e)
        }));
        let items: &Vec<([f64; 4], Edge)> = items;
        let live = |b: &[f64; 4]| !b[0].is_nan();
        let mut counts = Sweep {
            pairs: items.iter().filter(|(b, _)| live(b)).count() as u64,
            crossings: 0,
        };
        if !go_on(counts) {
            return counts;
        }
        let mut test = |e: &Edge, f: &Edge, counts: &mut Sweep| {
            counts.pairs += 1;
            if crosses(*e, *f) {
                counts.crossings += 1;
            }
            !counts.pairs.is_multiple_of(CHECK) || go_on(*counts)
        };
        if items.len() <= FEW {
            // An edge of `others` pairs only with those of `edges`, which come before it; a box
            // that is not finite meets none.
            for (i, (b, e)) in items.iter().enumerate().take(n) {
                for (c, f) in items.iter().skip(i + 1) {
                    let meet = c[0] <= b[2] && b[0] <= c[2] && c[1] <= b[3] && b[1] <= c[3];
                    if meet && !test(e, f, &mut counts) {
                        return counts;
                    }
                }
            }
            return counts;
        }
        let keys = |key: fn(&[f64; 4]) -> f64, set: bool| {
            items
                .iter()
                .enumerate()
                .filter(move |(i, (b, _))| live(b) && (*i >= n) == set)
                .map(move |(i, (b, _))| (key(b), i))
        };
        sets[0].reset(keys(|b| b[0], false));
        sets[1].reset(keys(|b| b[0], true));
        place.clear();
        place.resize(items.len(), 0);
        for set in sets.iter() {
            for (at, &(_, i)) in set.x0.iter().enumerate() {
                if let Some(slot) = place.get_mut(i) {
                    *slot = at;
                }
            }
        }
        by_y.clear();
        by_y.extend(keys(|b| b[1], false));
        by_y.extend(keys(|b| b[1], true));
        by_y.sort_unstable_by(by_key);
        for &(y0, i) in by_y.iter() {
            let (Some((b, e)), Some(&at)) = (items.get(i), place.get(i)) else {
                continue;
            };
            let own = usize::from(i >= n);
            for set in sets.iter_mut().take(2 - own) {
                found.clear();
                set.meeting([b[0], b[2]], found);
                for &p in found.iter() {
                    let Some((_, j)) = set.x0.get(p).copied() else {
                        continue;
                    };
                    let Some((c, f)) = items.get(j) else {
                        continue;
                    };
                    if c[3] < y0 {
                        set.remove(p);
                    } else if !test(e, f, &mut counts) {
                        return counts;
                    }
                }
            }
            if let Some(set) = sets.get_mut(own) {
                set.insert(at, b[2]);
            }
        }
        counts
    }
}

/// Puts in `out` the edges of the rings of three vertices or more, the closing one included; with
/// `within` (`[x0, y0, x1, y1]`), only those whose box meets it.
fn edges_of<'a>(
    rings: impl Iterator<Item = &'a Vec<[f64; 2]>>,
    within: Option<[f64; 4]>,
    out: &mut Vec<Edge>,
) {
    let meets = |e: &Edge| {
        let b = bounds(*e);
        within.is_none_or(|w| b[0] <= w[2] && w[0] <= b[2] && b[1] <= w[3] && w[1] <= b[3])
    };
    out.clear();
    for ring in rings.filter(|r| r.len() >= 3) {
        let next = ring.iter().skip(1).chain(ring.first());
        out.extend(ring.iter().zip(next).map(|(a, b)| [*a, *b]).filter(meets));
    }
}

/// The box of the edges (`[inf, inf, -inf, -inf]`: none).
fn extent(edges: &[Edge]) -> [f64; 4] {
    edges.iter().map(|&e| bounds(e)).fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        },
    )
}

/// The charge of an operation: `base` for its vertices, its pair tests and the crossing term
/// `CROSSING · X · isqrt(X / v)` over `v` edges swept.
fn total(base: u64, counts: Sweep, v: u64) -> u64 {
    let x = counts.crossings;
    let term = x.checked_div(v).unwrap_or(0).isqrt();
    base.saturating_add(PAIR.saturating_mul(counts.pairs))
        .saturating_add(CROSSING.saturating_mul(x).saturating_mul(term))
}

/// The largest charge of an operation over `ne` edges of its own and `no` others ([`sweep`]): every
/// pair the count may test (`ne (ne - 1) / 2` within, `ne · no` across) tested and crossing, at the
/// count's weights (the coordinator's rulings after run 4: the gate's pair bound).
fn bound(base: u64, ne: u64, no: u64) -> u64 {
    let pairs = (ne.saturating_mul(ne.saturating_sub(1)) / 2).saturating_add(ne.saturating_mul(no));
    let v = ne.saturating_add(no);
    total(
        base,
        Sweep {
            pairs: v.saturating_add(pairs),
            crossings: pairs,
        },
        v,
    )
}

/// A polygon operation (`run`) over the work's `edges` (and its `others`), charged: `weight` per
/// input vertex (`vertices`), the pair tests of its crossing count and its crossings, one charge
/// made or refused whole; then its output vertices. Over the budget left by its vertices alone the
/// charge is refused before the count. When its largest charge ([`bound`]) fits in the budget left
/// (the gate), the operation runs first and the count after it, whose charge cannot be refused.
/// Otherwise the count runs first and stops once its running charge passes the budget left
/// (checked every 1 024 pair tests), and the charge is made or refused before the operation runs:
/// every crossing is paid before the operation or the operation does not run. Both ways count the
/// same, so a budget not reached changes no charge. The edge buffers over [`KEEP`] edges are not
/// kept.
fn operation(
    work: &mut Work,
    weight: u64,
    vertices: u64,
    run: impl FnOnce() -> Area,
) -> Result<Area, Error> {
    let base = weight.saturating_mul(vertices);
    let left = work.left();
    let (ne, no) = (work.edges.len() as u64, work.others.len() as u64);
    let v = ne.saturating_add(no);
    let gate = base <= left && bound(base, ne, no) <= left;
    let count = |work: &mut Work| {
        let counts = sweep(&work.edges, &work.others, &mut work.sweeper, |counts| {
            gate || total(base, counts, v) <= left
        });
        for buffer in [&mut work.edges, &mut work.others] {
            if buffer.capacity() > KEEP {
                *buffer = Vec::new();
            }
        }
        total(base, counts, v)
    };
    let area = if gate {
        let area = work.run(run);
        let charge = count(work);
        work.charge(charge)?;
        area
    } else {
        let charge = if base > left { base } else { count(work) };
        work.charge(charge)?;
        work.run(run)
    };
    work.charge(OUTPUT.saturating_mul(self::vertices(&area)))?;
    Ok(area)
}

/// The area the contours bound under `fill`, normalised, charged.
pub(crate) fn normalize(
    work: &mut Work,
    contours: &[Vec<[f64; 2]>],
    fill: FillRule,
) -> Result<Area, Error> {
    if work.on {
        edges_of(contours.iter(), None, &mut work.edges);
        work.others.clear();
        let vertices = work.edges.len() as u64;
        return operation(work, NORMALIZE, vertices, || {
            boolean::normalize(contours, fill)
        });
    }
    Ok(boolean::normalize(contours, fill))
}

/// The area the contours bound under `fill` within a normalised area, charged; the crossings
/// counted before are the contours' own and those between the contours and the area's edges whose
/// box meets the contours' box.
pub(crate) fn intersect(
    work: &mut Work,
    contours: &[Vec<[f64; 2]>],
    fill: FillRule,
    area: &Area,
) -> Result<Area, Error> {
    if work.on {
        edges_of(contours.iter(), None, &mut work.edges);
        let input = (work.edges.len() as u64).saturating_add(vertices(area));
        work.others.clear();
        if INTERSECT.saturating_mul(input) <= work.left() {
            let within = extent(&work.edges);
            edges_of(area.iter().flatten(), Some(within), &mut work.others);
        }
        return operation(work, INTERSECT, input, || {
            boolean::intersect(contours, fill, area)
        });
    }
    Ok(boolean::intersect(contours, fill, area))
}

/// The part of a normalised area outside the union of normalised areas, charged like
/// [`intersect`] (brief S1-265, D5). Two areas or more in `minus` are first united by
/// [`union`]'s charge, which counts the crossings among them (security review, finding c); the
/// crossings counted before the difference are then the area's own and those between the area
/// and the edges of the one area left whose box meets the area's box.
pub(crate) fn difference(work: &mut Work, area: &Area, minus: &[&Area]) -> Result<Area, Error> {
    if minus.len() > 1 {
        let united = union_of(work, minus)?;
        return difference(work, area, &[&united]);
    }
    if work.on {
        edges_of(area.iter().flatten(), None, &mut work.edges);
        let others: u64 = minus.iter().map(|a| vertices(a)).sum();
        let input = (work.edges.len() as u64).saturating_add(others);
        work.others.clear();
        if INTERSECT.saturating_mul(input) <= work.left() {
            let within = extent(&work.edges);
            let rings = minus.iter().flat_map(|a| a.iter().flatten());
            edges_of(rings, Some(within), &mut work.others);
        }
        return operation(work, INTERSECT, input, || boolean::difference(area, minus));
    }
    Ok(boolean::difference(area, minus))
}

/// The union of normalised areas given by reference, charged as [`union`].
fn union_of(work: &mut Work, areas: &[&Area]) -> Result<Area, Error> {
    if work.on {
        let rings = areas.iter().flat_map(|a| a.iter().flatten());
        edges_of(rings, None, &mut work.edges);
        work.others.clear();
        let vertices = work.edges.len() as u64;
        return operation(work, UNION, vertices, || boolean::union_of(areas));
    }
    Ok(boolean::union_of(areas))
}

/// The union of normalised areas, charged.
pub(crate) fn union(work: &mut Work, areas: &[Area]) -> Result<Area, Error> {
    if work.on {
        edges_of(areas.iter().flatten().flatten(), None, &mut work.edges);
        work.others.clear();
        let vertices = work.edges.len() as u64;
        return operation(work, UNION, vertices, || boolean::union(areas));
    }
    Ok(boolean::union(areas))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(edges: &[[[f64; 2]; 2]]) -> u64 {
        sweep(edges, &[], &mut Sweeper::default(), |_| true).crossings
    }

    fn edges<'a>(rings: impl Iterator<Item = &'a Vec<[f64; 2]>>) -> Vec<Edge> {
        let mut out = Vec::new();
        edges_of(rings, None, &mut out);
        out
    }

    /// U3 (S1-260, the coordinator's SR1): the crossings between a path and its clip area are
    /// counted and charged before the intersection. `n` horizontal bars over the `m` vertical bars
    /// of a normalised area: the two long sides of each bar cross those of each other, `4nm`
    /// crossings, and no other pair of sides meets across; the intersection is `nm` squares, `4nm`
    /// vertices. A budget that pays twice every charge of the intersection but those crossings
    /// (its input vertices, the bars' `4n` entries and `4n` pair tests, its output) refuses it
    /// whole before it runs: the count stays 0.
    #[test]
    fn crossings_with_the_clip_area() {
        let (n, m) = (30u64, 30u64);
        let bar = |x0: f64, y0: f64, x1: f64, y1: f64| vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        let at = |k: u64| 3.0 * k as f64;
        let path: Vec<_> = (0..n)
            .map(|k| bar(0.0, at(k) + 1.0, 100.0, at(k) + 2.0))
            .collect();
        let area: Area = (0..m)
            .map(|k| vec![bar(at(k) + 1.0, 0.0, at(k) + 2.0, 100.0)])
            .collect();
        let crossings = sweep(
            &edges(path.iter()),
            &edges(area.iter().flatten()),
            &mut Sweeper::default(),
            |_| true,
        )
        .crossings;
        assert_eq!(crossings, 4 * n * m);
        let without = INTERSECT * 4 * (n + m) + PAIR * 8 * n + OUTPUT * 4 * n * m;
        let mut work = Work::new(Some(2 * without), Cancel::new());
        let out = intersect(&mut work, &path, FillRule::NonZero, &area);
        assert!(
            out.is_err() && work.gave_up,
            "the intersection ran: {}",
            out.is_ok()
        );
        assert_eq!(work.count, 0);
    }

    /// U4 (the coordinator's rulings after run 4): the gate. A filled star {n/2}, each edge
    /// crossing two others: with no budget its largest charge (every pair crossing) fits, so it is
    /// normalised before its count; under a budget of its work, which its largest charge passes,
    /// the count runs first; both give the same area and work. Under a budget one unit short of its
    /// charge before the output it gives up before the normalisation runs.
    #[test]
    fn the_gate() {
        let n = 41u64;
        let star = vec![
            (0..n)
                .map(|k| {
                    let a = std::f64::consts::TAU * (2 * k % n) as f64 / n as f64;
                    [100.0 * a.cos(), 100.0 * a.sin()]
                })
                .collect::<Vec<_>>(),
        ];
        let run = |budget: Option<u64>| {
            let mut work = Work::new(budget, Cancel::new());
            let area = normalize(&mut work, &star, FillRule::EvenOdd).ok();
            (area, work.count, work.ran)
        };
        let (area, w, ran) = run(None);
        let area = area.expect("the star normalised with no budget");
        assert_eq!(ran, 1);
        assert!(
            bound(NORMALIZE * n, n, 0) > w,
            "the largest charge fits in {w}"
        );
        let before = w - OUTPUT * vertices(&area);
        assert_eq!(run(Some(w)), (Some(area), w, 1));
        assert_eq!(run(Some(before - 1)), (None, 0, 0));
    }

    /// U5 (the coordinator's SR3): the crossing count has no cap. A filled star {601/300},
    /// even-odd: its count tests more than 256 pairs per vertex (the cap SR3 dropped) and finds
    /// more than 256 crossings per vertex. Under a budget one unit short of its whole charge before
    /// the output, which its charge counted to 256 pairs per vertex fits, it gives up before the
    /// normalisation runs.
    #[test]
    fn the_cap() {
        let n = 601u64;
        let star = vec![
            (0..n)
                .map(|k| {
                    let a = std::f64::consts::TAU * ((n - 1) / 2 * k % n) as f64 / n as f64;
                    [100.0 * a.cos(), 100.0 * a.sin()]
                })
                .collect::<Vec<_>>(),
        ];
        let (own, base, removed) = (edges(star.iter()), NORMALIZE * n, 256 * n);
        let whole = sweep(&own, &[], &mut Sweeper::default(), |_| true);
        let capped = sweep(&own, &[], &mut Sweeper::default(), |c| c.pairs < removed);
        assert!(
            whole.pairs > removed && whole.crossings > removed,
            "{whole:?}"
        );
        let budget = total(base, whole, n) - 1;
        assert!(
            total(base, capped, n) <= budget,
            "the capped charge passes {budget}"
        );
        let mut work = Work::new(Some(budget), Cancel::new());
        let out = normalize(&mut work, &star, FillRule::EvenOdd);
        assert_eq!((work.ran, work.count), (0, 0));
        assert!(out.is_err() && work.gave_up, "the star normalised");
    }

    /// U2 (brief S1-260): the crossing count on segments with a count known by construction.
    #[test]
    fn crossing_count() {
        // Over `FEW` edges: the sweep's tree, not the direct pairing.
        let n = 2 * FEW as u64;
        let ray = |k: u64, r: f64| {
            let a = std::f64::consts::PI * k as f64 / n as f64;
            [r * a.cos(), r * a.sin()]
        };
        // n segments through one point at distinct angles, no shared endpoint: every pair.
        let through: Vec<_> = (0..n)
            .map(|k| {
                let [x, y] = ray(k, 10.0 + k as f64);
                [[-x, -y], [x, y]]
            })
            .collect();
        assert_eq!(count(&through), n * (n - 1) / 2);
        // n segments from one shared endpoint: none.
        let sunburst: Vec<_> = (0..n).map(|k| [[0.0, 0.0], ray(k, 10.0)]).collect();
        assert_eq!(count(&sunburst), 0);
        // n parallel diagonal segments 1 apart, their boxes meeting: none.
        let parallel: Vec<_> = (0..n)
            .map(|k| [[k as f64, 0.0], [k as f64 + 10.0, 10.0]])
            .collect();
        assert_eq!(count(&parallel), 0);
        // A crosses C; B, between them in the sort, misses A in y.
        let three = [
            [[0.0, 0.0], [10.0, 10.0]],
            [[1.0, 20.0], [2.0, 21.0]],
            [[3.0, 6.0], [6.0, 3.0]],
        ];
        assert_eq!(count(&three), 1);
    }
}
