//! The share of a glyph's area that shows (brief S1-265, D4 to D6), over the page the follower
//! stored. For `ifpdf-text` only: nothing here is documented.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ifpdf_content::FillRule;

use crate::boolean;
use crate::clip::{Node, meet, rectangle};
use crate::cost::{self, Work};
use crate::cut::{self, Area};
use crate::flat::{Meter, meets};
use crate::follow::{Class, Followed, Mask, MaskFrame, Outcome};
use crate::region::{self, Query, Region, empty};
use crate::store::{Geometry, quad_box, reach};
use crate::{Error, Kind};

/// A glyph's quad: the corners in default user space.
pub type Quad = [[f64; 2]; 4];

/// The judgement of one glyph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Judged {
    /// The part of its area that shows, 0 to 1.
    pub share: f32,
    /// Something the test does not evaluate may hide more.
    pub unsure: bool,
}

/// The judgements of one run's glyphs to judge, in their order; `None`: not judged.
#[derive(Debug)]
pub struct Verdicts {
    pub found: Vec<Option<Judged>>,
    /// The test stopped at this run: the glyph under way and every later one are `None`.
    pub stopped: Option<Error>,
    /// The stop is the budget's.
    pub budget: bool,
    /// The index of the glyph under way at the stop.
    pub at: usize,
}

/// The test over one page: its work against one budget, run after run in list order.
pub struct Shares<'f> {
    followed: &'f Followed,
    /// The nodes of each clip's chain, itself and its ancestors: the most a region walks.
    depths: Vec<u64>,
    work: Work,
    flattened: u64,
    cancel: ifpdf_host::Cancel,
    t: f64,
    stopped: bool,
}

/// The clip and cover curves are flattened within this many points (D5).
const TOLERANCE: f64 = 0.05;

/// The Hides covers whose area meets one glyph's, at most (security review, finding c): one more
/// stops the test with `geometry.limit`.
const COVERS: usize = 1 << 12;

const ZERO: Judged = Judged {
    share: 0.0,
    unsure: false,
};

/// `b` holds `a`.
fn holds(b: [f64; 4], a: [f64; 4]) -> bool {
    b[0] <= a[0] && b[1] <= a[1] && b[2] >= a[2] && b[3] >= a[3]
}

/// The box of an area; `None` when it has no point.
fn area_box(area: &Area) -> Option<[f64; 4]> {
    let mut points = area.iter().flatten().flatten().peekable();
    points.peek()?;
    Some(points.fold(crate::walk::EMPTY, |b, p| {
        [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ]
    }))
}

/// The nodes of each clip's chain, itself and its ancestors, in one pass: a node's parent comes
/// before it.
fn depths(clips: &[Node]) -> Vec<u64> {
    let mut depths: Vec<u64> = Vec::with_capacity(clips.len());
    for (id, node) in clips.iter().enumerate() {
        let above = node
            .parent
            .map(|parent| parent as usize)
            .filter(|parent| *parent < id)
            .and_then(|parent| depths.get(parent).copied())
            .unwrap_or(0);
        depths.push(above.saturating_add(1));
    }
    depths
}

/// The quad counter-clockwise.
fn ccw(quad: &Quad) -> Vec<[f64; 2]> {
    let mut ring = quad.to_vec();
    if boolean::area(&vec![vec![ring.clone()]]) < 0.0 {
        ring.reverse();
    }
    ring
}

/// The quad with each side moved out by `by` (D4): the parallelogram of the same centre whose
/// sides grow by `2 by |other side| / |cross|`.
fn grown(quad: &Quad, by: f64) -> Quad {
    if by <= 0.0 {
        return *quad;
    }
    let [p0, p1, _, p3] = *quad;
    let u = [p1[0] - p0[0], p1[1] - p0[1]];
    let v = [p3[0] - p0[0], p3[1] - p0[1]];
    let cross = (u[0] * v[1] - u[1] * v[0]).abs();
    if cross <= 0.0 {
        return *quad;
    }
    let (lu, lv) = (libm::hypot(u[0], u[1]), libm::hypot(v[0], v[1]));
    let (su, sv) = (by * lv / cross, by * lu / cross);
    // p0 + s u + t v for s in [-su, 1 + su], t in [-sv, 1 + sv].
    let at = |s: f64, t: f64| [p0[0] + s * u[0] + t * v[0], p0[1] + s * u[1] + t * v[1]];
    [
        at(-su, -sv),
        at(1.0 + su, -sv),
        at(1.0 + su, 1.0 + sv),
        at(-su, 1.0 + sv),
    ]
}

/// A cover of the run: a later object part of class Hides or Unsure against its glyphs.
struct Covers {
    hides: Vec<usize>,
    unsure: Vec<[f64; 4]>,
}

impl<'f> Shares<'f> {
    /// `budget` in the units of [`crate::WORK_PER_MS`]; `flattened` bounds the points one run
    /// flattens.
    pub fn new(
        followed: &'f Followed,
        budget: u64,
        flattened: u64,
        cancel: ifpdf_host::Cancel,
    ) -> Shares<'f> {
        let t = region::tolerance(TOLERANCE, followed.media).map_or(TOLERANCE, |(t, _)| t);
        Shares {
            followed,
            depths: depths(&followed.clips),
            work: Work::new(Some(budget), cancel.clone()),
            flattened,
            cancel,
            t,
            stopped: false,
        }
    }

    /// The work charged so far.
    pub fn work(&self) -> u64 {
        self.work.count
    }

    /// Judges the glyphs of a run: `batches`, the ordinals of its text paints; `mode`, its
    /// rendering mode; `quads`, the quads of its glyphs to judge. A run with no glyph to judge
    /// charges nothing.
    pub fn run(&mut self, batches: &[u64], mode: u8, quads: &[Quad]) -> Verdicts {
        let mut found = vec![None; quads.len()];
        if quads.is_empty() || self.stopped {
            return Verdicts {
                found,
                stopped: None,
                budget: false,
                at: 0,
            };
        }
        let mut at = 0;
        match self.judge(batches, mode, quads, (&mut found, &mut at)) {
            Ok(()) => Verdicts {
                found,
                stopped: None,
                budget: false,
                at: 0,
            },
            Err(error) => {
                self.stopped = true;
                Verdicts {
                    found,
                    stopped: Some(error),
                    budget: self.work.gave_up,
                    at,
                }
            }
        }
    }

    fn judge(
        &mut self,
        batches: &[u64],
        mode: u8,
        quads: &[Quad],
        (found, under_way): (&mut [Option<Judged>], &mut usize),
    ) -> Result<(), Error> {
        let f = self.followed;
        // D6: the grid lookup is charged before any shortcut.
        self.work.charge(cost::BOUNDS)?;
        let first = match batches.first().map(|k| f.outcome(*k)) {
            Some(Outcome::Object(at)) => at as usize,
            Some(Outcome::Nothing) => {
                found.fill(Some(ZERO));
                return Ok(());
            }
            _ => return Ok(()),
        };
        let own: Vec<usize> = batches
            .iter()
            .filter_map(|k| match f.outcome(*k) {
                Outcome::Object(at) => Some(at as usize),
                _ => None,
            })
            .collect();
        let last = own.iter().copied().max().unwrap_or(first);
        let (Some(look), Some(stored)) = (f.looks.looks.get(first), f.stored.get(first)) else {
            return Ok(());
        };
        let groups = &f.looks.groups;
        // The glyph's frames, innermost first, and which frames hold it: one comparison each.
        let mut chain = Vec::new();
        let mut holds_glyph = HashSet::new();
        let mut at = Some(look.group);
        while let Some(g) = at.filter(|g| !holds_glyph.contains(g)) {
            self.work.charge(cost::SCAN)?;
            chain.push(g);
            holds_glyph.insert(g);
            at = groups.get(g as usize).and_then(|frame| frame.parent);
        }
        let frames = || chain.iter().filter_map(|g| groups.get(*g as usize));
        let caller_alpha: f64 = frames().map(|frame| frame.alpha).product();
        let has = |part: usize| {
            own.iter()
                .filter_map(|at| f.objects.get(*at))
                .any(|object| {
                    if part == 0 {
                        object.fill.is_some()
                    } else {
                        object.stroke.is_some()
                    }
                })
        };
        let live = [
            matches!(mode, 0 | 2 | 4 | 6) && has(0) && look.alpha[0] * caller_alpha > 0.0,
            matches!(mode, 1 | 2 | 5 | 6) && has(1) && look.alpha[1] * caller_alpha > 0.0,
        ];
        // D4: share 0 with nothing else computed.
        if mode == 3 || mode == 7 || !(live[0] || live[1]) {
            found.fill(Some(ZERO));
            return Ok(());
        }
        let masks: Vec<Mask> = look
            .mask
            .into_iter()
            .chain(frames().filter_map(|frame| frame.mask))
            .collect();
        let own_unsure =
            !masks.is_empty() || (live[0] && look.white[0]) || (live[1] && look.white[1]);
        let cutting: Vec<MaskFrame> = masks
            .iter()
            .filter_map(|mask| match mask {
                Mask::Frame(at) => f.looks.masks.get(*at as usize).copied(),
                Mask::Unknown => None,
            })
            .filter(|frame| frame.built && frame.zero_outside)
            .collect();
        let grow = if live[1] {
            own.iter()
                .filter_map(|at| f.stored.get(*at)?.stroke.as_ref())
                .map(|stroke| reach(&stroke.line, &stroke.ctm))
                .next()
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let a0: Vec<Option<Quad>> = quads
            .iter()
            .map(|quad| {
                let a0 = grown(quad, grow);
                a0.iter().flatten().all(|v| v.is_finite()).then_some(a0)
            })
            .collect();
        let q = a0.iter().flatten().fold(crate::walk::EMPTY, |b, a0| {
            let o = quad_box(a0);
            [
                b[0].min(o[0]),
                b[1].min(o[1]),
                b[2].max(o[2]),
                b[3].max(o[3]),
            ]
        });
        if !(q[0] <= q[2] && q[1] <= q[3]) {
            return Ok(());
        }
        let meter = Meter::new(
            self.flattened,
            "points flattened by the visibility test of a run",
            self.cancel.clone(),
        );
        let mut query = Query::new(&f.clips, &f.outlines, q, self.t, meter);
        query.work = std::mem::replace(&mut self.work, Work::off());
        let run = Run {
            f,
            depths: &self.depths,
            last,
            holds_glyph: &holds_glyph,
            own_unsure,
            cutting: &cutting,
            clip: stored.clip,
        };
        let done = run.shares(&mut query, &a0, (found, under_way));
        self.work = std::mem::replace(&mut query.work, Work::off());
        done
    }
}

/// One run under judgement.
struct Run<'r> {
    f: &'r Followed,
    depths: &'r [u64],
    /// Its last object: covers come after it.
    last: usize,
    /// The frames that hold its glyphs.
    holds_glyph: &'r HashSet<u32>,
    own_unsure: bool,
    cutting: &'r [MaskFrame],
    clip: Option<u32>,
}

impl Run<'_> {
    /// Charges the walk of a region up the chain of `clip` (diff review D10): a query's memo lives
    /// one run, so every run may walk a chain from its root again; one comparison a node, before.
    fn chain(&self, work: &mut Work, clip: Option<u32>) -> Result<(), Error> {
        let depth = clip
            .and_then(|id| self.depths.get(id as usize).copied())
            .unwrap_or(0);
        work.charge(cost::SCAN.saturating_mul(depth))
    }

    /// The callers' class of the frames from `g` outward up to the first frame that also holds
    /// the glyph, and the frame where that walk ends (D3.4). Memoised per run in `memo`, so each
    /// frame is walked once a run, at one comparison (security review, finding b).
    fn lift(
        &self,
        g: u32,
        memo: &mut HashMap<u32, (Class, u32)>,
        work: &mut Work,
    ) -> Result<(Class, u32), Error> {
        let groups = &self.f.looks.groups;
        let mut path = Vec::new();
        let mut at = g;
        // Hides is the least class: no frame walked changes nothing.
        let (mut class, end) = loop {
            if let Some(known) = memo.get(&at) {
                break *known;
            }
            if self.holds_glyph.contains(&at) || path.len() >= groups.len() {
                break (Class::Hides, at);
            }
            let Some(frame) = groups.get(at as usize) else {
                break (Class::Hides, at);
            };
            work.charge(cost::SCAN)?;
            path.push(at);
            match frame.parent {
                Some(parent) => at = parent,
                None => break (Class::Hides, at),
            }
        };
        for g in path.into_iter().rev() {
            if let Some(frame) = groups.get(g as usize) {
                class = class.max(frame.class);
            }
            memo.insert(g, (class, end));
        }
        Ok((class, end))
    }

    /// The effective class of a part of class `part` in the group `g` against the glyph (D3.4).
    fn effective(
        &self,
        part: Class,
        g: u32,
        memo: &mut HashMap<u32, (Class, u32)>,
        work: &mut Work,
    ) -> Result<Class, Error> {
        let (callers, end) = self.lift(g, memo, work)?;
        let class = part.max(callers);
        let knockout = self
            .f
            .looks
            .groups
            .get(end as usize)
            .is_some_and(|frame| frame.knockout);
        Ok(if class == Class::Clear && knockout {
            Class::Unsure
        } else {
            class
        })
    }

    /// The covers among the index's candidates for the working box (D5).
    fn covers(&self, query: &mut Query<'_>) -> Result<Covers, Error> {
        let f = self.f;
        let found = f.index.find(query.q);
        query
            .work
            .charge(cost::CANDIDATE.saturating_mul(found.len() as u64))?;
        let mut covers = Covers {
            hides: Vec::new(),
            unsure: Vec::new(),
        };
        let mut memo = HashMap::new();
        for at in found {
            let at = at as usize;
            if at <= self.last {
                continue;
            }
            let (Some(object), Some(look), Some(stored)) =
                (f.objects.get(at), f.looks.looks.get(at), f.stored.get(at))
            else {
                continue;
            };
            if object.in_glyph {
                continue;
            }
            let fill = match (object.kind, &stored.geometry) {
                (Kind::Path, Geometry::Path { fill: Some(_), .. }) => object.fill.is_some(),
                (Kind::Image | Kind::ImageMask | Kind::Shading, _) => true,
                _ => false,
            };
            let stroke = object.kind == Kind::Path && object.stroke.is_some();
            let (mut hides, mut unsure) = (false, false);
            for (present, part) in [(fill, look.class[0]), (stroke, look.class[1])] {
                if !present {
                    continue;
                }
                match self.effective(part, look.group, &mut memo, &mut query.work)? {
                    Class::Hides => hides = true,
                    Class::Unsure => unsure = true,
                    Class::Clear => {}
                }
            }
            if hides {
                if matches!(object.kind, Kind::Path | Kind::Image) {
                    covers.hides.push(at);
                } else {
                    unsure = true;
                }
            }
            if unsure {
                covers.unsure.push(object.bounds);
            }
        }
        Ok(covers)
    }

    /// The area a Hides cover paints within the working box and its clip region (D5).
    fn cover_area(&self, query: &mut Query<'_>, at: usize) -> Result<Area, Error> {
        let Some(stored) = self.f.stored.get(at) else {
            return Ok(Area::new());
        };
        match &stored.geometry {
            Geometry::Path {
                segs,
                fill: Some(rule),
            } => {
                self.chain(&mut query.work, stored.clip)?;
                query.fill_area(segs, *rule, stored.clip)
            }
            Geometry::Quad(quad) => {
                let ring = ccw(quad);
                self.chain(&mut query.work, stored.clip)?;
                match query.region(stored.clip)? {
                    Region::Rect(r) if empty(r) => Ok(Area::new()),
                    Region::Rect(r) => {
                        let ring = cut::contour(&ring, meet(r, query.q));
                        Ok(if ring.len() >= 3 {
                            vec![vec![ring]]
                        } else {
                            Area::new()
                        })
                    }
                    Region::Area(a) if a.is_empty() => Ok(Area::new()),
                    Region::Area(a) => {
                        let ring = cut::contour(&ring, query.q);
                        cost::intersect(&mut query.work, &[ring], FillRule::NonZero, &a)
                    }
                }
            }
            _ => Ok(Area::new()),
        }
    }

    /// The rectangle a Hides cover paints when it is one: a rectangle path or an axis-aligned
    /// image within a rectangular clip region (D5).
    fn cover_rect(&self, query: &mut Query<'_>, at: usize) -> Result<Option<[f64; 4]>, Error> {
        let Some(stored) = self.f.stored.get(at) else {
            return Ok(None);
        };
        let own = match &stored.geometry {
            Geometry::Path { segs, .. } => rectangle(segs),
            Geometry::Quad(quad) => {
                let [p0, p1, p2, p3] = *quad;
                let upright =
                    (p0[0] == p3[0] && p1[0] == p2[0] && p0[1] == p1[1] && p2[1] == p3[1])
                        || (p0[1] == p3[1] && p1[1] == p2[1] && p0[0] == p1[0] && p2[0] == p3[0]);
                upright.then(|| quad_box(quad))
            }
            _ => None,
        };
        let Some(own) = own else {
            return Ok(None);
        };
        self.chain(&mut query.work, stored.clip)?;
        Ok(match query.region(stored.clip)? {
            Region::Rect(r) => Some(meet(own, r)),
            Region::Area(_) => None,
        })
    }

    /// The area of a cutting mask frame: its quad within its clip region.
    fn mask_area(&self, query: &mut Query<'_>, frame: &MaskFrame) -> Result<Area, Error> {
        let ring = cut::contour(&ccw(&frame.quad), query.q);
        if ring.len() < 3 {
            return Ok(Area::new());
        }
        self.chain(&mut query.work, frame.clip)?;
        match query.region(frame.clip)? {
            Region::Rect(r) if empty(r) => Ok(Area::new()),
            Region::Rect(r) => {
                let ring = cut::contour(&ring, r);
                Ok(if ring.len() >= 3 {
                    vec![vec![ring]]
                } else {
                    Area::new()
                })
            }
            Region::Area(a) if a.is_empty() => Ok(Area::new()),
            Region::Area(a) => cost::intersect(&mut query.work, &[ring], FillRule::NonZero, &a),
        }
    }

    fn shares(
        &self,
        query: &mut Query<'_>,
        a0: &[Option<Quad>],
        (found, under_way): (&mut [Option<Judged>], &mut usize),
    ) -> Result<(), Error> {
        let covers = self.covers(query)?;
        self.chain(&mut query.work, self.clip)?;
        let region = query.region(self.clip)?;
        let mut masks: Option<Vec<Area>> = None;
        let mut areas: HashMap<usize, (Arc<Area>, Option<[f64; 4]>)> = HashMap::new();
        let mut rects: HashMap<usize, Option<[f64; 4]>> = HashMap::new();
        for (at, (slot, a0)) in found.iter_mut().zip(a0).enumerate() {
            *under_way = at;
            let Some(a0) = a0 else { continue };
            query.work.charge(cost::BOUNDS)?;
            let whole = boolean::area(&vec![vec![ccw(a0)]]);
            if !(whole > 0.0 && whole.is_finite()) {
                continue;
            }
            let b = quad_box(a0);
            let mut v: Area = match &region {
                Region::Rect(r) if empty(*r) || !meets(*r, b) => {
                    *slot = Some(ZERO);
                    continue;
                }
                Region::Rect(r) if holds(*r, b) => vec![vec![ccw(a0)]],
                Region::Rect(r) => {
                    let ring = cut::contour(&ccw(a0), *r);
                    if ring.len() < 3 {
                        *slot = Some(ZERO);
                        continue;
                    }
                    vec![vec![ring]]
                }
                Region::Area(a) => {
                    if !area_box(a).is_some_and(|own| meets(own, b)) {
                        *slot = Some(ZERO);
                        continue;
                    }
                    cost::intersect(&mut query.work, &[ccw(a0)], FillRule::NonZero, a)?
                }
            };
            if !self.cutting.is_empty() {
                let cut_to = match masks.take() {
                    Some(known) => known,
                    None => {
                        let mut known = Vec::with_capacity(self.cutting.len());
                        for frame in self.cutting {
                            known.push(self.mask_area(query, frame)?);
                        }
                        known
                    }
                };
                for mask in &cut_to {
                    if v.is_empty() {
                        break;
                    }
                    v = cost::intersect(
                        &mut query.work,
                        &region::flat_rings(&v),
                        FillRule::NonZero,
                        mask,
                    )?;
                }
                masks = Some(cut_to);
            }
            let Some(vb) = area_box(&v) else {
                *slot = Some(ZERO);
                continue;
            };
            // Each glyph's scan visits every cover of the run, at one comparison each (security
            // review, finding b): the Hides covers here, the Unsure ones for `unsure` below.
            let visits = covers.hides.len().saturating_add(covers.unsure.len()) as u64;
            query.work.charge(cost::SCAN.saturating_mul(visits))?;
            let mut minus = Vec::new();
            let mut hidden = false;
            for &at in &covers.hides {
                let Some(object) = self.f.objects.get(at) else {
                    continue;
                };
                if !meets(object.bounds, vb) {
                    continue;
                }
                let rect = match rects.get(&at) {
                    Some(rect) => *rect,
                    None => {
                        let rect = self.cover_rect(query, at)?;
                        rects.insert(at, rect);
                        rect
                    }
                };
                if rect.is_some_and(|r| holds(r, b)) {
                    hidden = true;
                    break;
                }
                let (area, own) = match areas.get(&at) {
                    Some((area, own)) => (Arc::clone(area), *own),
                    None => {
                        let area = Arc::new(self.cover_area(query, at)?);
                        let own = area_box(&area);
                        areas.insert(at, (Arc::clone(&area), own));
                        (area, own)
                    }
                };
                if own.is_some_and(|own| meets(own, vb)) {
                    if minus.len() >= COVERS {
                        return Err(Error::Limit {
                            what: String::from("covers of one glyph in the visibility test"),
                            need: minus.len() as u64 + 1,
                            limit: COVERS as u64,
                        });
                    }
                    minus.push(area);
                }
            }
            if hidden {
                *slot = Some(ZERO);
                continue;
            }
            if !minus.is_empty() {
                let minus: Vec<&Area> = minus.iter().map(|area| &**area).collect();
                v = cost::difference(&mut query.work, &v, &minus)?;
            }
            let share = (boolean::area(&v) / whole).clamp(0.0, 1.0);
            let unsure = share > 0.0
                && (self.own_unsure
                    || area_box(&v)
                        .is_some_and(|vb| covers.unsure.iter().any(|ub| meets(*ub, vb))));
            *slot = Some(Judged {
                share: share as f32,
                unsure,
            });
        }
        Ok(())
    }
}
