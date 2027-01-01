//! Clipping (§5) and the cache of regions by node.
//!
//! A new clip is the intersection of the old one with the path at the moment of `n` or of a paint
//! operation (§5.1): rectangle to rectangle — by the 'any part' rule over the vertices (§5.2),
//! otherwise the set of pixels that a fill of the path by §4 with the rule `W`/`W*` would paint,
//! inside the old one (§5.3). Clip curves always use exact sampling (§3.3), painting uses chains
//! with trapezoids.

use std::sync::Arc;

use crate::fill::{Closing, Coverage, Fill, Paint, Rows, Rule, Variant, pixels_keep, reaches};
use crate::fixed::to_fixed;
use crate::flatten::FPoint;
use crate::guard::Frame;
use crate::limits::{Error, Limits, Need, Work, check_need};
use crate::outline::{Method, Outline, Plan, plan, wide, write};
use crate::path::Path;
use crate::region::{Area, PixelRect, Runs};

/// Clip `old` by the path `path` with rule `rule` and the flatness of the graphics state.
///
/// `None` — neither a path nor a current point: the clip does not change (G10). A path of a single
/// `m` is an empty rectangle at the current point (G09).
///
/// The work's [`Work::need`] covers every comparison of the build: under limits of work and memory
/// at least the need the build gives the same area and work.
pub fn clip(
    old: &Area,
    path: &Path,
    rule: Rule,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Result<Option<(Area, Work)>, Error> {
    clip_with(old, path, rule, Coverage::AnyPart, flatness, frame, limits)
}

/// What a clip by `path` ([`Coverage::AnyPart`] and [`Coverage::Touched`]) reads beside its old
/// area, without building it, and the work of its counting (the plan's points as edges, as the
/// build counts them). `None` where the build is needed for an answer: a path without subpaths (the
/// old area stays, or a point's empty rectangle), or a plan over the `edges` limit (the build
/// refuses where its path touches the old area). Otherwise the pixels that the box of the source
/// path touches (§4.2 item 1, with the control points of curves), rounded outward by 'any part of a
/// pixel', a pixel touching the box at an edge included: the area the build makes lies in it.
pub fn clip_bound(
    path: &Path,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> (Option<PixelRect>, Work) {
    if path.is_empty() {
        return (None, Work::default());
    }
    let plan = plan(path, Method::Exact, flatness, frame, limits);
    let work = Work {
        edges: usize::try_from(plan.points).unwrap_or(usize::MAX),
        ..Work::default()
    };
    (plan_bound(&plan), work)
}

/// The box of [`clip_bound`] from the plan `plan`.
fn plan_bound(plan: &Plan) -> Option<PixelRect> {
    plan.check().ok()?;
    let source = plan.source?;
    let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    Some(PixelRect {
        x0: clamp(-(-source.x0).div_euclid(256) - 1),
        y0: clamp(-(-source.y0).div_euclid(256) - 1),
        x1: clamp(source.x1.div_euclid(256) + 1),
        y1: clamp(source.y1.div_euclid(256) + 1),
    })
}

/// As [`clip`], with the coverage rule `coverage`. [`Coverage::Center`] is the gs text clip (fill
/// adjustment 0): the set of §5.3 with 'centre' coverage, without the rectangle of §5.2 — its rule
/// is 'any part' by vertices.
pub fn clip_with(
    old: &Area,
    path: &Path,
    rule: Rule,
    coverage: Coverage,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Result<Option<(Area, Work)>, Error> {
    match start(old, path, rule, coverage, flatness, frame, limits)? {
        Start::Same => Ok(None),
        Start::Area(area, work) => Ok(Some((area, work))),
        Start::Shape(shape) => shape.whole(old, frame, limits).map(Some),
    }
}

/// What a clip by a path starts as ([`start`]).
pub enum Start {
    /// Neither a path nor a current point: the clip does not change.
    Same,
    /// The clip, found without a fill: a rectangle, or an empty set.
    Area(Area, Work),
    /// The set of §5.3, not filled yet.
    Shape(Box<Shape>),
}

/// The path of a clip ready to fill the set of §5.3 whole or a part of its rows.
///
pub struct Shape {
    outline: Outline,
    rule: Rule,
    coverage: Coverage,
    flatness: f64,
    /// The rows outside which the set has no pixel ([`clip_bound`]).
    rows: (i32, i32),
    /// The need of the comparisons made so far.
    need: Need,
}

/// The chains that the row calls of one walk of a [`Shape`] share.
#[derive(Default)]
pub struct Chains(Closing);

impl Shape {
    /// The rows that the set may have pixels in, over an old clip of the outer box `outer`.
    pub fn rows(&self, outer: &PixelRect) -> (i32, i32) {
        (self.rows.0.max(outer.y0), self.rows.1.min(outer.y1))
    }

    /// An estimate of bytes.
    pub fn memory(&self) -> u64 {
        self.outline.memory()
    }

    /// The work of finding that the set holds every pixel of `outer` by the path alone; `None`
    /// where it is not so. The path is a rectangle with its sides at least a pixel outside, so that
    /// neither the rule nor the fill at the edges counts. The clip inside an old one of that outer
    /// box is then the old one.
    pub fn covers(&self, outer: &PixelRect) -> Option<Work> {
        let rect = rectangle(&self.outline)?;
        let around = by_vertices(self.coverage)
            && rect.x0 < outer.x0
            && rect.y0 < outer.y0
            && rect.x1 > outer.x1
            && rect.y1 > outer.y1;
        around.then(|| Work {
            edges: self.outline.edges(),
            memory: self.outline.memory(),
            need: self.need,
            ..Work::default()
        })
    }

    /// The whole set inside `old`.
    pub fn whole(&self, old: &Area, frame: &Frame, limits: &Limits) -> Result<(Area, Work), Error> {
        let chains = &mut Chains::default();
        let (runs, work) = self.fill(old, frame, limits, None, chains)?;
        Ok((normalize(runs), work))
    }

    /// The set's pixels in the rows `rows` inside `old`, which holds those rows
    /// ([`Area::holds`]).
    pub fn part(
        &self,
        old: &Area,
        frame: &Frame,
        limits: &Limits,
        rows: (i32, i32),
        chains: &mut Chains,
    ) -> Result<(Runs, Work), Error> {
        self.fill(old, frame, limits, Some(rows), chains)
    }

    /// §5.3: the pixels of the path fill by §4, with the clip rule, inside the old clip.
    fn fill(
        &self,
        old: &Area,
        frame: &Frame,
        limits: &Limits,
        rows: Rows,
        Chains(closing): &mut Chains,
    ) -> Result<(Runs, Work), Error> {
        let fill = Fill {
            rule: self.rule,
            coverage: self.coverage,
            variant: Variant::Opaque,
            flatness: self.flatness,
            clip: old,
            frame,
            limits,
        };
        let window = (rows, closing);
        let (runs, mut work, _) =
            pixels_keep(&self.outline, &fill, Paint::Chains, None, window, true)?;
        work.need = work.need.max(self.need);
        Ok((runs, work))
    }
}

/// The rules under which a rectangle is a clip by its vertices (§5.2): it has an area, so they are
/// one there.
fn by_vertices(coverage: Coverage) -> bool {
    matches!(coverage, Coverage::AnyPart | Coverage::Touched)
}

/// The part of [`clip_with`] before the fill of §5.3. Of `old` it reads the kind and the outer box.
pub fn start(
    old: &Area,
    path: &Path,
    rule: Rule,
    coverage: Coverage,
    flatness: f64,
    frame: &Frame,
    limits: &Limits,
) -> Result<Start, Error> {
    if path.is_empty() {
        let Some(point) = path.lone_point() else {
            return Ok(Start::Same);
        };
        let (x, y) = frame.clamp(point);
        let (x, y) = (
            i64::from(to_fixed(x)).div_euclid(256) as i32,
            i64::from(to_fixed(y)).div_euclid(256) as i32,
        );
        let empty = PixelRect {
            x0: x,
            y0: y,
            x1: x,
            y1: y,
        };
        return Ok(Start::Area(Area::Rect(empty), Work::default()));
    }
    let plan = plan(path, Method::Exact, flatness, frame, limits);
    // The §5.3 set of a path that does not touch the old clip (§4.2 item 2) is empty — before the
    // edge limit, point recording and flattening. The §5.2 rectangle is computed even then: its
    // corners stand in place of the empty rectangle.
    let any_part = by_vertices(coverage);
    let rect_case = any_part && matches!(old, Area::Rect(_)) && !path.is_curved();
    if !rect_case && !plan.source.is_some_and(|source| reaches(&source, old)) {
        // The steps of the plan, a curve being counted in one: no edges, whose limit refuses no
        // such path.
        let work = Work {
            records: (path.items as u64).saturating_add(path.subpaths_len() as u64),
            ..Work::default()
        };
        return Ok(Start::Area(Area::Runs(Runs::default()), work));
    }
    plan.check()?;
    let mut need = Need::default();
    check_need("work", plan.points, limits.work, &mut need.work)?;
    let points = plan.memory(path.subpaths_len());
    check_need("memory", points, limits.memory, &mut need.memory)?;
    let mut outline = write(path, &plan, Method::Exact, flatness, frame)?;
    if coverage == Coverage::Touched {
        outline.touch();
    }
    if any_part
        && let Area::Rect(old_rect) = old
        && !path.is_curved()
        && let Some(rect) = rectangle(&outline)
    {
        let work = Work {
            edges: outline.edges(),
            memory: outline.memory(),
            need,
            ..Work::default()
        };
        return Ok(Start::Area(Area::Rect(rect.intersect(old_rect)), work));
    }
    Ok(Start::Shape(Box::new(Shape {
        outline,
        rule,
        coverage,
        flatness,
        rows: plan_bound(&plan).map_or((0, 0), |bound| (bound.y0, bound.y1)),
        need,
    })))
}

/// The facts of a set found from its parts, taken in row order.
#[derive(Default)]
pub struct Facts {
    outer: Option<PixelRect>,
    /// The parts so far are more than one rectangle.
    mixed: bool,
}

impl Facts {
    /// One more part of the set, its rows below those of the parts before.
    pub fn add(&mut self, runs: &Runs) {
        let Some(own) = runs.bounds() else {
            return;
        };
        let rect = runs.as_rect().is_some();
        match &mut self.outer {
            None => {
                self.outer = Some(own);
                self.mixed = !rect;
            }
            Some(outer) => {
                self.mixed |= !rect || (own.x0, own.x1, own.y0) != (outer.x0, outer.x1, outer.y1);
                outer.x0 = outer.x0.min(own.x0);
                outer.x1 = outer.x1.max(own.x1);
                outer.y1 = own.y1;
            }
        }
    }

    /// The area of the set: whole where it is empty or one rectangle, otherwise known in no row.
    pub fn area(self) -> Area {
        match self.outer {
            None => Area::Runs(Runs::default()),
            Some(outer) if !self.mixed => Area::Rect(outer),
            Some(outer) => Area::Cut {
                outer,
                held: PixelRect {
                    y1: outer.y0,
                    ..outer
                },
                runs: Runs::default(),
            },
        }
    }
}

/// A rectangle set is stored as a rectangle: in gs a clip that got one rectangle stays rectangular
/// afterwards (§5.3, an exception by the code; it affects pixels only in degenerate cases, not
/// measured).
fn normalize(runs: Runs) -> Area {
    match runs.as_rect() {
        Some(rect) => Area::Rect(rect),
        None => Area::Runs(runs),
    }
}

/// A rectangle by §5.2: exactly one subpath of four distinct vertices (consecutive repeats do not
/// count, nor does closing back to the start), sides parallel to the axes in `fixed`. In pixels —
/// the 'any part' rule: ⌊x₀/256⌋, ⌊y₀/256⌋, ⌈x₁/256⌉, ⌈y₁/256⌉.
fn rectangle(o: &Outline) -> Option<PixelRect> {
    let mut subpaths = o.subpaths();
    let points = subpaths.next()?;
    if subpaths.next().is_some() {
        return None;
    }
    let mut v: Vec<FPoint> = Vec::with_capacity(5);
    for &p in points {
        let p = wide(p);
        if v.last() != Some(&p) {
            if v.len() == 5 {
                return None;
            }
            v.push(p);
        }
    }
    if v.len() > 1 && v.first() == v.last() {
        v.pop();
    }
    let [a, b, c, d] = <[FPoint; 4]>::try_from(v).ok()?;
    let distinct = a != c && b != d;
    let across = |p: FPoint, q: FPoint| p.1 == q.1;
    let along = |p: FPoint, q: FPoint| p.0 == q.0;
    let sides = (across(a, b) && along(b, c) && across(c, d) && along(d, a))
        || (along(a, b) && across(b, c) && along(c, d) && across(d, a));
    if !distinct || !sides {
        return None;
    }
    let (x0, x1) = (a.0.min(c.0), a.0.max(c.0));
    let (y0, y1) = (a.1.min(c.1), a.1.max(c.1));
    let ceil = |v: i64| -(-v).div_euclid(256);
    Some(PixelRect {
        x0: x0.div_euclid(256) as i32,
        y0: y0.div_euclid(256) as i32,
        x1: ceil(x1) as i32,
        y1: ceil(y1) as i32,
    })
}

/// A cache of clip regions by node.
///
/// The key is the `Arc` of a node of the clip chain; an entry holds it, so the node address is not
/// reused while the entry lives. An entry is removed when the cache stays the only owner of the
/// node ([`ClipCache::sweep`], and before every insertion); beyond that, entries long unneeded are
/// evicted when the number of entries or bytes is exceeded. Lookup is by scanning addresses; the
/// eviction order is by an access counter, not by addresses, so it is deterministic.
#[derive(Debug)]
pub struct ClipCache<K> {
    entries: Vec<Entry<K>>,
    capacity: usize,
    budget: u64,
    tick: u64,
    memory: u64,
}

#[derive(Debug)]
struct Entry<K> {
    key: Arc<K>,
    area: Arc<Area>,
    used: u64,
    memory: u64,
}

impl<K> ClipCache<K> {
    /// A cache of no more than `capacity` entries and `budget` bytes of region estimate.
    pub fn new(capacity: usize, budget: u64) -> ClipCache<K> {
        ClipCache {
            entries: Vec::new(),
            capacity: capacity.max(1),
            budget,
            tick: 0,
            memory: 0,
        }
    }

    /// The region of a node, if it is in the cache.
    pub fn get(&mut self, key: &Arc<K>) -> Option<Arc<Area>> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.iter_mut().find(|e| Arc::ptr_eq(&e.key, key))?;
        entry.used = tick;
        Some(Arc::clone(&entry.area))
    }

    /// Remember the region of a node; the previous entry of the same node is replaced.
    pub fn insert(&mut self, key: Arc<K>, area: Arc<Area>) {
        self.tick += 1;
        if let Some(i) = self.entries.iter().position(|e| Arc::ptr_eq(&e.key, &key)) {
            let old = self.entries.swap_remove(i);
            self.memory -= old.memory;
        }
        self.sweep();
        let memory = area.memory();
        self.memory += memory;
        self.entries.push(Entry {
            key,
            area,
            used: self.tick,
            memory,
        });
        while self.entries.len() > self.capacity
            || (self.memory > self.budget && self.entries.len() > 1)
        {
            let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.used)
                .map(|(i, _)| i)
            else {
                break;
            };
            let old = self.entries.swap_remove(oldest);
            self.memory -= old.memory;
        }
    }

    /// Remove entries whose node nobody holds any more.
    pub fn sweep(&mut self) {
        let mut freed = 0;
        self.entries.retain(|e| {
            let keep = Arc::strong_count(&e.key) > 1;
            if !keep {
                freed += e.memory;
            }
            keep
        });
        self.memory -= freed;
    }

    /// The estimate of cache bytes: regions and entries.
    pub fn memory(&self) -> u64 {
        self.memory + (self.entries.capacity() * size_of::<Entry<K>>()) as u64
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests;
