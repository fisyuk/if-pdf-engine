//! The work of an edges query in units that track time: one unit is about 10 ns of query work on
//! the reference machine. Every charge is an integer from counts, one weight per kind of work; no
//! charge reads a clock (principle 5).
mod cells;

use ifpdf_content::FillRule;
use ifpdf_host::Cancel;

use crate::Error;
use crate::boolean;
use crate::cut::Area;
use cells::Cells;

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
/// PIECE_SHIFT`, 11/8 of a unit (the stroker's time tracks its piece edges, 13.2 to 16.1 ns
/// each, not its segments).
pub(crate) const PIECE_EDGE: u64 = 11;
/// The shift of [`PIECE_EDGE`].
pub(crate) const PIECE_SHIFT: u32 = 3;
/// A segment of a thin stroke (width 0, or a reach within half the tolerance: stroked at width 0,
/// so it makes thin segments and no piece edges), within the stroker (`StrokeWork::segments`;
/// about 22 ns each in the run-3 probe).
pub(crate) const THIN_SEGMENT: u64 = 2;
/// A point the stroker makes to look for the depths of an outline's curves (`StrokeWork::depths`),
/// after: about 12 ns. The stroker bounds them for a stroke.
const DEPTH: u64 = 1;
/// A contour item of a stroke mark, as it comes.
pub(crate) const MARK: u64 = 1;
/// The edge test of a line against a clip area: `(segments · clip-area vertices) >> EDGE_TEST`.
pub(crate) const EDGE_TEST: u32 = 3;
/// The sweeps of lines over clip areas ([`Work::sweep`]) that one [`Work`] does not count, and as
/// much again of the search for depths ([`Work::depths`]): some 0.7 ms, 1/32 of the default budget.
const FREE: u64 = 1 << 16;
/// The numbers of a dash made the stroker's, at each call of it: `numbers >> DASH`, before.
pub(crate) const DASH: u32 = 3;
/// The points of a ring left whole compared with those of the object's own subpaths, two for a box:
/// `points >> COMPARED`, rounded up, after.
pub(crate) const COMPARED: u32 = 3;
/// A bounds hit (an image, a form, a shading), before.
pub(crate) const BOUNDS: u64 = 4;
/// One comparison of the visibility test: a cover a glyph's scan visits, or a group frame a
/// run's chain or a cover's class walks, before.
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
    /// What is left of [`FREE`].
    free: u64,
    /// What is left of [`FREE`] for the points of [`Work::depths`].
    depths: u64,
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
            free: FREE,
            depths: FREE,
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

    /// The sweep of one segment over `edges` edges of a clip area with `spans` spans between its
    /// cuts, before it runs: a unit for each edge and step of a search among them, from the free
    /// part first.
    pub(crate) fn sweep(&mut self, edges: u64, spans: u64) -> Result<(), Error> {
        if !self.on {
            return Ok(());
        }
        let steps = u64::from(spans.next_power_of_two().trailing_zeros());
        let units = edges.saturating_mul(steps);
        let free = units.min(self.free);
        self.free -= free;
        self.charge(units - free)
    }

    /// The charge of the `points` a stroke made to look for its depths, after it: from the free
    /// part first.
    pub(crate) fn depths(&mut self, points: u64) -> u64 {
        let free = points.min(self.depths);
        self.depths -= free;
        DEPTH.saturating_mul(points - free)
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

/// The charge of a dash of `numbers` numbers made the stroker's.
pub(crate) fn dash(numbers: u64) -> u64 {
    numbers >> DASH
}

/// The charge of `points` compared for a ring left whole.
pub(crate) fn compared(points: u64) -> u64 {
    points.div_ceil(1 << COMPARED)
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

/// Every coordinate of an edge is finite.
fn finite(e: &Edge) -> bool {
    e.iter().flatten().all(|v| v.is_finite())
}

/// An edge with its box; the box of an edge that is not finite is not a number.
type Item = ([f64; 4], Edge);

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

/// The pieces of a stroke are united this many at a time ([`union_pieces`]).
const GROUP: usize = 8;
/// At most this many edges are paired directly, every pair tested for meeting boxes.
const FEW: usize = 128;
/// The buffers of a count over more edges than this are not kept.
const KEEP: usize = 4096;

/// The buffers of the crossing count, kept by a query's [`Work`] from one operation to the next
/// up to [`KEEP`] edges: an operation that fits them allocates nothing.
#[derive(Default)]
pub(crate) struct Sweeper {
    /// The edges paired at once: `edges` then `others`.
    items: Vec<Item>,
    tree: Tree,
    cells: Cells,
}

/// The buffers of the sweep in `y` over one set of edges.
#[derive(Default)]
struct Tree {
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
/// Up to 128 edges every pair is tested for meeting boxes. Over that, without `others`, the pairs
/// are found in the cells of a grid ([`Cells::pairs`]); with `others`, or where no grid fits, by a
/// sweep in `y` ([`Tree::pairs`]). Every way each pair whose boxes meet is found once and tested by
/// orientation ([`crosses`]), and the work is about `(n + pairs) · log n`. An edge's entry counts
/// as a pair test, once. `go_on` sees the running counts after the entries and every 1 024 pair
/// tests; `false` stops the count there. The order of the pairs depends on the way, so a stopped
/// count does too; a complete one does not.
pub(crate) fn sweep(
    edges: &[Edge],
    others: &[Edge],
    buffers: &mut Sweeper,
    go_on: impl FnMut(Sweep) -> bool,
) -> Sweep {
    let counts = buffers.count(edges, others, go_on);
    if edges.len().max(buffers.items.capacity()) > KEEP {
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
        let Sweeper { items, tree, cells } = self;
        let all = || edges.iter().chain(others);
        let mut counts = Sweep {
            pairs: all().filter(|e| finite(e)).count() as u64,
            crossings: 0,
        };
        if !go_on(counts) {
            return counts;
        }
        let mut test = |e: &Edge, f: &Edge| {
            counts.pairs += 1;
            if crosses(*e, *f) {
                counts.crossings += 1;
            }
            !counts.pairs.is_multiple_of(CHECK) || go_on(counts)
        };
        if others.is_empty() && edges.len() > FEW && cells.pairs(edges, items, tree, &mut test) {
            #[cfg(test)]
            seen::by_cells();
            return counts;
        }
        items.clear();
        items.extend(all().map(|&e| (if finite(&e) { bounds(e) } else { [f64::NAN; 4] }, e)));
        pairs(items, edges.len(), tree, &mut |a, b| test(&a.1, &b.1));
        counts
    }
}

/// Gives `pair` each pair whose boxes meet once: those within the first `n` items and those between
/// them and the rest, never two of the rest. Up to [`FEW`] items every pair is tested, over that by
/// [`Tree::pairs`]. `pair` stops the search with `false`, which is then the answer.
fn pairs(
    items: &[Item],
    n: usize,
    tree: &mut Tree,
    pair: &mut impl FnMut(&Item, &Item) -> bool,
) -> bool {
    if items.len() > FEW {
        return tree.pairs(items, n, pair);
    }
    // An item of the rest pairs only with the first `n`, which come before it; a box that is not
    // finite meets none.
    for (i, a) in items.iter().enumerate().take(n) {
        for d in items.iter().skip(i + 1) {
            #[cfg(test)]
            seen::boxes(1);
            let (b, c) = (&a.0, &d.0);
            let meet = c[0] <= b[2] && b[0] <= c[2] && c[1] <= b[3] && b[1] <= c[3];
            if meet && !pair(a, d) {
                return false;
            }
        }
    }
    true
}

impl Tree {
    /// [`pairs`] by a sweep in `y`: the items in the order of their box's `y0` ([`by_key`]), each
    /// meeting the live ones of the sets it pairs with, then made live; the live items of a set are
    /// a tree over the order of `x0` ([`Live`]) that finds those whose box meets the item's in `x`,
    /// and one whose box ends below the item's `y0` leaves its set where found.
    fn pairs(
        &mut self,
        items: &[Item],
        n: usize,
        pair: &mut impl FnMut(&Item, &Item) -> bool,
    ) -> bool {
        let Tree {
            sets,
            place,
            by_y,
            found,
        } = self;
        let keys = |key: fn(&[f64; 4]) -> f64, set: bool| {
            items
                .iter()
                .enumerate()
                .filter(move |(i, (b, _))| !b[0].is_nan() && (*i >= n) == set)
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
            let (Some(a), Some(&at)) = (items.get(i), place.get(i)) else {
                continue;
            };
            let b = &a.0;
            let own = usize::from(i >= n);
            for set in sets.iter_mut().take(2 - own) {
                found.clear();
                set.meeting([b[0], b[2]], found);
                #[cfg(test)]
                seen::boxes(found.len() as u64);
                for &p in found.iter() {
                    let Some((_, j)) = set.x0.get(p).copied() else {
                        continue;
                    };
                    let Some(c) = items.get(j) else {
                        continue;
                    };
                    if c.0[3] < y0 {
                        set.remove(p);
                    } else if !pair(a, c) {
                        return false;
                    }
                }
            }
            if let Some(set) = sets.get_mut(own) {
                set.insert(at, b[2]);
            }
        }
        true
    }
}

/// What the counts of this thread did, for the tests: it outlives the buffers.
#[cfg(test)]
mod seen {
    use std::cell::Cell;

    thread_local! {
        static BOXES: Cell<u64> = const { Cell::new(0) };
        static CELLS: Cell<u64> = const { Cell::new(0) };
    }

    /// `n` box tests: a pair tested for meeting boxes, or one a tree found by `x`.
    pub(super) fn boxes(n: u64) {
        BOXES.with(|b| b.set(b.get() + n));
    }

    /// A count by cells.
    pub(super) fn by_cells() {
        CELLS.with(|c| c.set(c.get() + 1));
    }

    /// The box tests and the counts by cells since the last call.
    pub(super) fn take() -> (u64, u64) {
        (BOXES.take(), CELLS.take())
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

/// A polygon operation (`run`) over the work's `edges` (and its `others`), charged: `weight` per
/// input vertex (`vertices`), the pair tests of its crossing count and its crossings, one charge
/// made or refused whole; then its output vertices. Over the budget left by its vertices alone the
/// charge is refused before the count. The count stops once its running charge passes the budget
/// left (checked every 1 024 pair tests), and the charge is made or refused before the operation
/// runs: every crossing is paid before the operation or the operation does not run.
fn operation(
    work: &mut Work,
    weight: u64,
    vertices: u64,
    run: impl FnOnce() -> Area,
) -> Result<Area, Error> {
    let base = weight.saturating_mul(vertices);
    let left = work.left();
    let v = (work.edges.len() as u64).saturating_add(work.others.len() as u64);
    let charge = if base > left {
        base
    } else {
        total(base, crossings(work, |c| total(base, c, v) <= left), v)
    };
    paid(work, charge, run)
}

/// The crossing count of the work's `edges` and `others` ([`sweep`]). The edge buffers over
/// [`KEEP`] edges are not kept.
fn crossings(work: &mut Work, go_on: impl FnMut(Sweep) -> bool) -> Sweep {
    let counts = sweep(&work.edges, &work.others, &mut work.sweeper, go_on);
    for buffer in [&mut work.edges, &mut work.others] {
        if buffer.capacity() > KEEP {
            *buffer = Vec::new();
        }
    }
    counts
}

/// A polygon operation once its charge is made, then the charge of its output vertices.
fn paid(work: &mut Work, charge: u64, run: impl FnOnce() -> Area) -> Result<Area, Error> {
    work.charge(charge)?;
    let area = work.run(run);
    work.charge(OUTPUT.saturating_mul(vertices(&area)))?;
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

/// The area of a piece of a stroke under non-zero, normalised on the stroke's grid, charged as
/// [`normalize`]; its contours lie within the grid's room.
pub(crate) fn normalize_piece(
    work: &mut Work,
    contours: &[Vec<[f64; 2]>],
    grid: &boolean::Grid,
) -> Result<Area, Error> {
    if work.on {
        edges_of(contours.iter(), None, &mut work.edges);
        work.others.clear();
        let vertices = work.edges.len() as u64;
        return operation(work, NORMALIZE, vertices, || grid.normalize(contours));
    }
    Ok(grid.normalize(contours))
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
/// [`intersect`]. Two areas or more in `minus` are first united by [`union`]'s charge, which
/// counts the crossings among them; the crossings counted before the difference are then the
/// area's own and those between the area and the edges of the one area left whose box meets
/// the area's box.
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
        let vertices = own_edges(work, areas);
        return operation(work, UNION, vertices, || boolean::union(areas));
    }
    Ok(boolean::union(areas))
}

/// The union of the pieces of a stroke (areas normalised on `grid` in the order of its path),
/// charged. Up to [`GROUP`] areas, or with no more crossings than edges, it is one union, at the
/// charge of [`union`]. With more, whose one union takes a time that grows faster than its input,
/// every [`GROUP`] consecutive areas are united, level by level, until one is left: neighbours on
/// the path overlap, so a group shrinks early. Each group is an operation with its own count and
/// charge, a last group of one too; all are on the grid of the pieces ([`boolean::Grid`]).
///
///
/// The count that chooses stops once it passes the edges, or once the budget left does not hold
/// what either way charges at least: every edge once in a union and the pairs counted so far.
/// Before the groups those pairs are charged.
pub(crate) fn union_pieces(
    work: &mut Work,
    mut areas: Vec<Area>,
    grid: &boolean::Grid,
) -> Result<Area, Error> {
    let v = own_edges(work, &areas);
    if areas.len() <= GROUP {
        return operation(work, UNION, v, || grid.union(&areas));
    }
    let base = UNION.saturating_mul(v);
    let left = work.left();
    if base > left {
        work.charge(base)?;
    }
    let least = |c: Sweep| base.saturating_add(PAIR.saturating_mul(c.pairs));
    let counts = crossings(work, |c| c.crossings <= v && least(c) <= left);
    if least(counts) > left {
        work.charge(least(counts))?;
    }
    if counts.crossings <= v {
        // The count is complete.
        return paid(work, total(base, counts, v), || grid.union(&areas));
    }
    work.charge(PAIR.saturating_mul(counts.pairs))?;
    while areas.len() > 1 {
        let mut next = Vec::with_capacity(areas.len().div_ceil(GROUP));
        for group in areas.chunks(GROUP) {
            let vertices = own_edges(work, group);
            next.push(operation(work, UNION, vertices, || grid.union(group))?);
        }
        areas = next;
    }
    Ok(areas.pop().unwrap_or_default())
}

/// Makes the edges of the areas the work's own, with no others; their number.
fn own_edges(work: &mut Work, areas: &[Area]) -> u64 {
    edges_of(areas.iter().flatten().flatten(), None, &mut work.edges);
    work.others.clear();
    work.edges.len() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole count of `edges`, which every pair tested gives too, with its box tests and
    /// whether it went by cells.
    fn counted(edges: &[Edge]) -> (Sweep, u64, bool) {
        seen::take();
        let counts = sweep(edges, &[], &mut Sweeper::default(), |_| true);
        let (boxes, cells) = seen::take();
        let mut every = Sweep {
            pairs: edges.len() as u64,
            crossings: 0,
        };
        for (i, &e) in edges.iter().enumerate() {
            let b = bounds(e);
            for &f in &edges[i + 1..] {
                let c = bounds(f);
                if c[0] <= b[2] && b[0] <= c[2] && c[1] <= b[3] && b[1] <= c[3] {
                    every.pairs += 1;
                    every.crossings += u64::from(crosses(e, f));
                }
            }
        }
        assert_eq!(counts, every);
        (counts, boxes, cells > 0)
    }

    fn count(edges: &[Edge]) -> u64 {
        counted(edges).0.crossings
    }

    fn edges<'a>(rings: impl Iterator<Item = &'a Vec<[f64; 2]>>) -> Vec<Edge> {
        let mut out = Vec::new();
        edges_of(rings, None, &mut out);
        out
    }

    /// The crossings between a path and its clip area are counted and charged before the
    /// intersection. `n` horizontal bars over the `m` vertical bars of a normalised area: the two
    /// long sides of each bar cross those of each other, `4nm` crossings, and no other pair of
    /// sides meets across; the intersection is `nm` squares, `4nm` vertices. A budget that pays
    /// twice every charge of the intersection but those crossings (its input vertices, the bars'
    /// `4n` entries and `4n` pair tests, its output) refuses it whole before it runs: the count
    /// stays 0.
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

    /// The crossing count has no cap. A filled star {601/300}, even-odd: its count tests more than
    /// 256 pairs per vertex (the cap SR3 dropped) and finds more than 256 crossings per vertex.
    /// Under a budget one unit short of its whole charge before the output, which its charge
    /// counted to 256 pairs per vertex fits, it gives up before the normalisation runs.
    ///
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

    /// The crossing count on segments with a count known by construction; each set gives the
    /// counts of every pair tested ([`counted`]).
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
        // A net of `s · s` squares of side 1, apart: at each inner corner the sides of the squares
        // around it end, touch and run on one another (their borders are those of the cells: the
        // box is `s` wide and the grid divides it evenly). Over it the diagonals of blocks of
        // three squares, through the corners, and lines over the whole net.
        let s = 16u64;
        let mut net: Vec<Edge> = Vec::new();
        for (x, y) in (0..s * s).map(|k| ((k % s) as f64, (k / s) as f64)) {
            net.push([[x, y], [x + 1.0, y]]);
            net.push([[x, y], [x, y + 1.0]]);
            if x + 3.0 <= s as f64 && y + 3.0 <= s as f64 {
                net.push([[x, y], [x + 3.0, y + 3.0]]);
                net.push([[x, y + 2.5], [x + 3.0, y]]);
            }
        }
        net.extend((0..=s).map(|k| [[0.0, k as f64], [s as f64, (s - k) as f64]]));
        let (counts, _, cells) = counted(&net);
        assert!(
            cells && counts.crossings > 0,
            "{counts:?}, by cells: {cells}"
        );
    }

    /// The count stays near its pairs on edges a grid does not part. `n` short lines over one
    /// another, apart in `y`, and one far away, which stretches the grid: one cell holds all but
    /// one. And long lines that all cross, along one row of a field of short ones: each cell of
    /// the row is crowded and holds both. Both counts are those of every pair tested, and the box
    /// tests are at most 3 per edge and pair counted, and not fewer than the lines of the spot
    /// that have one before them.
    #[test]
    fn crowded_cells() {
        let line = |x: f64, y: f64, w: f64, h: f64| [[x, y], [x + w, y + h]];
        let n = 4096;
        let spot = |k: usize| line(500.0, 500.0 + k as f64 / n as f64, 1.0, 0.5 / n as f64);
        let mut far: Vec<Edge> = (0..n).map(spot).collect();
        far.push(line(0.0, 0.0, 1.0, 1.0));
        let mut field: Vec<Edge> = (0..n)
            .map(|k| line((k % 64) as f64, (k / 64) as f64, 0.5, 0.5))
            .collect();
        let slope = |k: usize| 0.2 * k as f64 / 256.0;
        field.extend((0..256).map(|k| line(0.0, 32.4 + slope(k), 64.0, 0.2 - 2.0 * slope(k))));
        for (name, edges) in [("far", far), ("field", field)] {
            let (counts, boxes, cells) = counted(&edges);
            println!("{name}: {counts:?}, {boxes} box tests");
            assert!(cells, "{name}: not by cells");
            assert!(
                (n as u64 - 1..=3 * counts.pairs).contains(&boxes),
                "{name}: {boxes} box tests for {counts:?}"
            );
        }
    }

    /// The largest distance of a vertex of `a` from the lines of `b`.
    fn distance(a: &Area, b: &Area) -> f64 {
        let lines = edges(b.iter().flatten());
        let from = |p: [f64; 2]| {
            let one = |&[a, b]: &Edge| {
                let (d, q) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
                let s = (q[0] * d[0] + q[1] * d[1]) / (d[0] * d[0] + d[1] * d[1]);
                let s = s.clamp(0.0, 1.0);
                (q[0] - s * d[0]).hypot(q[1] - s * d[1])
            };
            lines.iter().map(one).fold(f64::INFINITY, f64::min)
        };
        let points = a.iter().flatten().flatten();
        points.map(|&p| from(p)).fold(0.0, f64::max)
    }

    /// The union of stroke pieces in groups against the one union of the same areas. 41 regular
    /// 24-gons over one another, the last group of the first level one of them: more crossings than
    /// edges, so in groups; the same rings, every vertex of either within one step of the grid from
    /// the other's lines, for less work; that work is enough of a budget and one unit less is not.
    /// 20 of them in a row, only neighbours overlapping: fewer crossings than edges, so the one
    /// union at its charge.
    #[test]
    fn union_in_groups() {
        let polygon = |x: f64, y: f64| -> Area {
            let at = |j: u32| std::f64::consts::TAU * f64::from(j) / 24.0;
            let point = |j| [x + 20.0 * at(j).cos(), y + 20.0 * at(j).sin()];
            vec![vec![(0..24).map(point).collect()]]
        };
        let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
        let around = |k: u32| {
            let (y, x) = (f64::from(k) * golden).sin_cos();
            polygon(300.0 + 2.0 * x, 300.0 + 2.0 * y)
        };
        let spot: Vec<Area> = (0..41).map(around).collect();
        let row: Vec<Area> = (0..20)
            .map(|k| polygon(300.0 + 30.0 * f64::from(k), 300.0))
            .collect();
        let one = |areas: &[Area]| {
            let mut work = Work::new(None, Cancel::new());
            let area = union(&mut work, areas).expect("the one union");
            (area, work.count)
        };
        // The grid of today's union: 2^29 steps over half the larger side, scaled down to a power
        // of two (`FloatPointAdapter::new_conservative`).
        let grid = |areas: &[Area]| {
            let b = extent(&edges(areas.iter().flatten().flatten()));
            let half = (b[2] - b[0]).max(b[3] - b[1]) / 2.0;
            let step = half.log2().ceil().exp2() / f64::from(1u32 << 29);
            let centre = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
            (boolean::Grid::new(centre, half, 1.0 / step), step)
        };
        let pieces = |areas: &[Area], budget: Option<u64>| {
            let mut work = Work::new(budget, Cancel::new());
            let grid = grid(areas).0.expect("a grid");
            let area = union_pieces(&mut work, areas.to_vec(), &grid).ok();
            (area, work.count, work.gave_up)
        };
        let (whole, charge) = one(&spot);
        let (area, count, _) = pieces(&spot, None);
        let area = area.expect("the union in groups");
        let rings = |a: &Area| a.iter().flatten().count();
        assert_eq!(rings(&area), rings(&whole));
        let step = grid(&spot).1;
        let far = distance(&area, &whole).max(distance(&whole, &area));
        println!("spot: {far:e}, step {step:e}, work {count}, one union {charge}");
        assert!(far <= step, "{far:e} over a step of {step:e}");
        assert!(count < charge, "{count} against {charge}");
        assert_eq!(pieces(&spot, Some(count)), (Some(area), count, false));
        let short = pieces(&spot, Some(count - 1));
        assert!(short.0.is_none() && short.2, "{short:?}");
        assert_eq!(pieces(&row, None).1, one(&row).1);
    }
}
