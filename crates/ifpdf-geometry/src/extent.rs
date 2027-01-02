//! The box of the marks of a page: what the objects that are visible and not white cover, cut
//! to a region, without a raster. For the `bbox` device of the command line only: nothing here
//! is documented.
use std::collections::HashMap;
use std::sync::Arc;

use ifpdf_content::{ColorSpace, FillRule};
use ifpdf_model::Warning;

use crate::clip::{self, Node, Shape, meet};
use crate::cost::{self, Work};
use crate::cut::{self, Area};
use crate::edges::{self, Halt, grow};
use crate::flat::{Meter, point_at};
use crate::ink::warning;
use crate::region::{self, Region};
use crate::store::{self, Geometry, GlyphOutline, Placed, Seg, Stored, Stroke};
use crate::{Error, Kind, Object, PageGeometry};

/// The work one page's box may take, in the units of [`crate::WORK_PER_MS`].
const BUDGET: u64 = 1 << 31;

/// Which marks count and where.
#[doc(hidden)]
pub struct ExtentQuery<'a> {
    /// The area marks count in, `[x0, y0, x1, y1]` in default user space.
    pub region: [f64; 4],
    /// The same for a part or a clip without an area of its own.
    pub lines: [f64; 4],
    /// The tolerance of curves and of the pieces of strokes, points; raised to the page's floor.
    pub tolerance: f64,
    /// Whether a paint colour is white; asked at most once for an entry of the colour list, in
    /// paint order. The page is prepared by [`PageGeometry::for_extent`]: otherwise no colour is
    /// known and nothing is white.
    pub white: &'a mut dyn FnMut(&Arc<ColorSpace>, &[f64]) -> bool,
    pub cancel: ifpdf_host::Cancel,
}

/// What [`PageGeometry::extent`] gives.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extent {
    /// The box of the marks; `None`: no mark.
    pub bounds: Option<[f64; 4]>,
    /// What the box leaves out or gives coarser.
    pub warnings: Vec<Warning>,
}

/// The clip region of a paint: the clip cut to the query's region.
#[derive(Clone)]
enum Room {
    Nothing,
    Rect([f64; 4]),
    /// An area and its box.
    Area(Arc<Area>, [f64; 4]),
    /// The closed box of a clip without area, a point or a line, cut to the query's lines.
    Thin([f64; 4]),
}

/// A closed box has a point.
fn closed(b: [f64; 4]) -> bool {
    b[0] <= b[2] && b[1] <= b[3]
}

fn join(found: &mut Option<[f64; 4]>, b: [f64; 4]) {
    *found = Some(match *found {
        None => b,
        Some(f) => [
            f[0].min(b[0]),
            f[1].min(b[1]),
            f[2].max(b[2]),
            f[3].max(b[3]),
        ],
    });
}

/// The box of the cubic by its extrema; by its control points along an axis where they cannot be
/// computed.
fn cubic_box(c: &[[f64; 2]; 4]) -> [f64; 4] {
    let [p0, p1, p2, p3] = *c;
    let axis = |at: usize| -> [f64; 2] {
        let v = |p: [f64; 2]| p.get(at).copied().unwrap_or(0.0);
        let (a, b, d, e) = (v(p0), v(p1), v(p2), v(p3));
        let (mut low, mut high) = (a.min(e), a.max(e));
        let hull = [low.min(b).min(d), high.max(b).max(d)];
        if hull == [low, high] {
            return hull;
        }
        // The derivative over 3: (b - a) (1 - s)^2 + 2 (d - b) s (1 - s) + (e - d) s^2.
        let (u, w, z) = (b - a, d - b, e - d);
        let (k2, k1) = (u - 2.0 * w + z, w - u);
        let disc = k1 * k1 - k2 * u;
        if !(k2.is_finite() && k1.is_finite() && disc.is_finite()) {
            return hull;
        }
        if disc < 0.0 {
            return [low, high];
        }
        // k2 s^2 + 2 k1 s + u = 0, without a difference of near values.
        let q = -(k1 + disc.sqrt().copysign(k1));
        for s in [q / k2, u / q] {
            if s > 0.0 && s < 1.0 {
                let at = v(point_at(c, s)).clamp(hull[0], hull[1]);
                (low, high) = (low.min(at), high.max(at));
            }
        }
        [low, high]
    };
    let ([x0, x1], [y0, y1]) = (axis(0), axis(1));
    [x0, y0, x1, y1]
}

/// The subpaths of a path in the order of [`crate::flat::Flat::path`], each as its start and its
/// segments. A move with nothing after it is no subpath; one that is closed at once is a point.
fn subpaths(segs: &[Seg], mut each: impl FnMut([f64; 2], &[Seg])) {
    let mut start = [0.0, 0.0];
    // The first segment after the start of the subpath under way, and whether a move opened it.
    let mut from = 0;
    let mut moved = false;
    for (at, seg) in segs.iter().enumerate() {
        match *seg {
            Seg::Move(p) => {
                if from < at {
                    each(start, segs.get(from..at).unwrap_or_default());
                }
                (start, from, moved) = (p, at + 1, true);
            }
            Seg::Close => {
                if from < at || moved {
                    each(start, segs.get(from..at).unwrap_or_default());
                }
                (from, moved) = (at + 1, false);
            }
            Seg::Line(_) | Seg::Cubic(..) => {}
        }
    }
    if from < segs.len() {
        each(start, segs.get(from..).unwrap_or_default());
    }
}

/// The control points of a subpath.
fn points(start: [f64; 2], segs: &[Seg]) -> impl Iterator<Item = [f64; 2]> {
    std::iter::once(start).chain(segs.iter().flat_map(|seg| {
        let (points, n) = match *seg {
            Seg::Move(p) | Seg::Line(p) => ([p; 3], 1),
            Seg::Cubic(a, b, e) => ([a, b, e], 3),
            Seg::Close => ([[0.0; 2]; 3], 0),
        };
        points.into_iter().take(n)
    }))
}

/// The box of a subpath by the extrema of its curves.
fn subpath_box(start: [f64; 2], segs: &[Seg]) -> [f64; 4] {
    let mut found = Some([start[0], start[1], start[0], start[1]]);
    let mut at = start;
    for seg in segs {
        match *seg {
            Seg::Move(p) | Seg::Line(p) => {
                join(&mut found, [p[0], p[1], p[0], p[1]]);
                at = p;
            }
            Seg::Cubic(a, b, e) => {
                join(&mut found, cubic_box(&[at, a, b, e]));
                at = e;
            }
            Seg::Close => {}
        }
    }
    found.unwrap_or_default()
}

/// The segment a subpath without an area lies on: every control point, so every point of its
/// curves, within `eps` of one line. `None`: it has an area.
fn segment(start: [f64; 2], segs: &[Seg], eps: f64) -> Option<[[f64; 2]; 2]> {
    let far = |a: [f64; 2], b: [f64; 2]| libm::hypot(b[0] - a[0], b[1] - a[1]);
    let mut end = start;
    let mut length = 0.0;
    for p in points(start, segs) {
        let d = far(start, p);
        if d > length {
            (end, length) = (p, d);
        }
    }
    let d = [end[0] - start[0], end[1] - start[1]];
    let on = |p: [f64; 2]| {
        length == 0.0 || ((p[0] - start[0]) * d[1] - (p[1] - start[1]) * d[0]).abs() / length <= eps
    };
    // Written so that a distance that is not a number is no line.
    if !points(start, segs).all(on) {
        return None;
    }
    let [x0, y0, x1, y1] = subpath_box(start, segs);
    Some(if d[0] * d[1] < 0.0 {
        [[x0, y1], [x1, y0]]
    } else {
        [[x0, y0], [x1, y1]]
    })
}

/// The box of a clip path without its lone moves; `None`: it has no subpath.
fn clip_box(segs: &[Seg]) -> Option<[f64; 4]> {
    let mut found = None;
    subpaths(segs, |start, rest| {
        join(&mut found, subpath_box(start, rest));
    });
    found
}

/// The box found so far.
struct Found {
    bounds: Option<[f64; 4]>,
    /// The grid of the polygon operation over the region ([`region::Query::eps`]).
    eps: f64,
}

impl Found {
    fn join(&mut self, b: [f64; 4]) {
        join(&mut self.bounds, b);
    }

    /// The box found holds `b`, up to the grid of the polygon operation, or `b` has no point.
    fn known(&self, b: [f64; 4]) -> bool {
        !closed(b)
            || self
                .bounds
                .is_some_and(|found| cut::within(b, grow(found, self.eps)))
    }

    /// What of a part that has an area and the box `b` is settled without a polygon operation:
    /// `true`, nothing is left to do.
    fn settled(&mut self, b: [f64; 4], room: &Room) -> bool {
        let hull = match room {
            Room::Nothing => return true,
            Room::Thin(thin) => {
                let b = meet(b, *thin);
                if closed(b) {
                    self.join(b);
                }
                return true;
            }
            Room::Rect(r) if cut::within(b, *r) => {
                self.join(b);
                return true;
            }
            Room::Rect(r) => *r,
            Room::Area(_, hull) => *hull,
        };
        let b = meet(b, hull);
        region::empty(b) || self.known(b)
    }

    fn area(&mut self, area: &Area) {
        for ring in area.iter().flatten() {
            if let Some(b) = cut::box_of(ring) {
                self.join(b);
            }
        }
    }

    /// One piece of a stroke, flattened, under non-zero.
    fn piece(
        &mut self,
        geo: &mut region::Query<'_>,
        contours: &[Vec<[f64; 2]>],
        room: &Room,
    ) -> Result<(), Error> {
        let mut own = None;
        for contour in contours {
            if let Some(b) = cut::box_of(contour) {
                join(&mut own, b);
            }
        }
        let Some(own) = own else {
            return Ok(());
        };
        if self.settled(own, room) {
            return Ok(());
        }
        let cut_to = |b: [f64; 4]| -> Vec<_> {
            contours
                .iter()
                .map(|contour| cut::contour(contour, b))
                .filter(|ring| ring.len() >= 3)
                .collect()
        };
        let area = match room {
            Room::Rect(r) => cost::normalize(&mut geo.work, &cut_to(*r), FillRule::NonZero)?,
            Room::Area(area, _) => {
                let rings = cut_to(geo.q);
                cost::intersect(&mut geo.work, &rings, FillRule::NonZero, area)?
            }
            Room::Nothing | Room::Thin(_) => return Ok(()),
        };
        self.area(&area);
        Ok(())
    }
}

/// One query.
struct Run<'g, 'q> {
    geo: region::Query<'g>,
    clips: &'g [Node],
    outlines: &'g [GlyphOutline],
    region: [f64; 4],
    lines: [f64; 4],
    /// The clip regions by node.
    rooms: HashMap<u32, Room>,
    /// The closed intersection of the boxes of a chain of rectangles and of clips with a zero
    /// side, and whether one of the latter is in it; `None`: the chain holds another clip.
    chains: HashMap<u32, Option<([f64; 4], bool)>>,
    colours: &'g [crate::paints::Colour],
    white: &'q mut dyn FnMut(&Arc<ColorSpace>, &[f64]) -> bool,
    /// The answers of `white` by the index of the colour.
    asked: Vec<Option<bool>>,
    found: Found,
    /// Stroke outlines that cannot be made.
    unmade: u64,
}

impl Run<'_, '_> {
    fn chain(&mut self, clip: u32) -> Result<Option<([f64; 4], bool)>, Error> {
        let mut unknown = Vec::new();
        let mut at = Some(clip);
        while let Some(id) = at
            && !self.chains.contains_key(&id)
        {
            unknown.push(id);
            at = self.clips.get(id as usize).and_then(|node| node.parent);
        }
        let mut chain = match at {
            Some(id) => self.chains.get(&id).copied().flatten(),
            None => Some((self.lines, false)),
        };
        for id in unknown.into_iter().rev() {
            self.geo.work.charge(cost::CANDIDATE)?;
            chain = match (chain, self.clips.get(id as usize).map(|node| &node.shape)) {
                (Some((b, thin)), Some(Shape::Rect(r))) => Some((meet(b, *r), thin)),
                (Some((b, _)), Some(Shape::Path { segs, .. })) => clip_box(segs)
                    .filter(|r| r[0] == r[2] || r[1] == r[3])
                    .map(|r| (meet(b, r), true)),
                _ => None,
            };
            self.chains.insert(id, chain);
        }
        Ok(chain)
    }

    fn room(&mut self, clip: Option<u32>) -> Result<Room, Error> {
        let Some(id) = clip else {
            return Ok(Room::Rect(self.region));
        };
        if let Some(room) = self.rooms.get(&id) {
            return Ok(room.clone());
        }
        // Where the clip region is "the set of pixels that would be included by a fill operation"
        // (ISO 32000-2, 10.7.4), a clip of zero width or height is one pixel wide.
        let room = match self.chain(id)? {
            Some((b, true)) if closed(b) => Room::Thin(b),
            Some((_, true)) => Room::Nothing,
            _ => match self.geo.region(clip)? {
                Region::Rect(r) if region::empty(r) => Room::Nothing,
                Region::Rect(r) => Room::Rect(r),
                Region::Area(area) => {
                    let mut hull = None;
                    for ring in area.iter().flatten() {
                        if let Some(b) = cut::box_of(ring) {
                            join(&mut hull, b);
                        }
                    }
                    match hull {
                        Some(hull) => Room::Area(area, hull),
                        None => Room::Nothing,
                    }
                }
            },
        };
        self.rooms.insert(id, room.clone());
        Ok(room)
    }

    /// A polyline without an area: its parts in the clip or on its boundary. The point where a
    /// longer line only touches the clip is no part of it, unless the clip itself has no area.
    /// `off`: how far the points of a thin line may lie from the line painted; 0 for another line.
    fn line(
        &mut self,
        points: &[[f64; 2]],
        off: f64,
        within: [f64; 4],
        room: &Room,
    ) -> Result<(), Error> {
        let Some(own) = cut::box_of(points) else {
            return Ok(());
        };
        let eps = self.geo.eps.max(off);
        // The box the line is cut to, and the same for the question whether its part is known.
        let (b, near, area) = match room {
            Room::Nothing => return Ok(()),
            Room::Rect(r) | Room::Thin(r) => {
                let b = meet(*r, within);
                if !closed(b) {
                    return Ok(());
                }
                (b, b, None)
            }
            Room::Area(area, hull) => {
                // A thin line is cut farther out: the corner where an edge of the clip ends then
                // lies farther than `eps` from the end of the line and cuts it. The box found is
                // asked for the hull itself: farther out, one as wide as the clip would not hold
                // a line across it.
                let (wide, near) = if off > 0.0 {
                    (grow(*hull, 4.0 * eps), *hull)
                } else {
                    (grow(*hull, eps), grow(*hull, eps))
                };
                (meet(wide, within), meet(near, within), Some(area))
            }
        };
        let near = meet(own, near);
        let reach = if area.is_some() { b } else { grow(b, off) };
        if !closed(meet(own, reach)) || closed(near) && self.found.known(near) {
            return Ok(());
        }
        let point = own[0] == own[2] && own[1] == own[3];
        let keep = point || matches!(room, Room::Thin(_));
        let mut parts = match area {
            Some(_) => cut::polyline(points, b).0,
            None => cut::thin_line(points, b, off, keep),
        };
        if let Some(area) = area {
            let segments: u64 = parts
                .iter()
                .map(|part| part.len().saturating_sub(1) as u64)
                .sum();
            let charge = cost::edge_test(segments, cost::vertices(area));
            self.geo.work.charge(charge)?;
            let mut inside = Vec::new();
            for part in &parts {
                let (work, meter) = (&mut self.geo.work, &mut self.geo.meter);
                inside.extend(cut::in_area(part, area, eps, work, meter)?.0);
            }
            parts = inside;
        }
        for part in parts {
            if let Some(b) = cut::box_of(&part)
                && (keep || b[0] < b[2] || b[1] < b[3])
            {
                self.found.join(b);
            }
        }
        Ok(())
    }

    /// A fill. With `lines`, a subpath without an area of its own gives its outline: such a shape
    /// paints a line one pixel wide (ISO 32000-2, 10.7.4, NOTE 1).
    fn fill(
        &mut self,
        segs: &[Seg],
        rule: FillRule,
        clip: Option<u32>,
        lines: bool,
    ) -> Result<(), Error> {
        self.geo
            .work
            .charge(cost::FED.saturating_mul(store::point_count(segs)))?;
        let room = self.room(clip)?;
        if matches!(room, Room::Nothing) {
            return Ok(());
        }
        let eps = self.geo.eps;
        let mut solid = None;
        let mut flat = Vec::new();
        subpaths(segs, |start, rest| match segment(start, rest, eps) {
            Some(segment) => flat.push(segment),
            None => join(&mut solid, subpath_box(start, rest)),
        });
        if let Some(b) = solid
            && !self.found.settled(b, &room)
        {
            match (&room, clip::rectangle(segs)) {
                (Room::Rect(r), Some(own)) => self.found.join(meet(own, *r)),
                _ => {
                    let area = self.geo.fill_area(segs, rule, clip)?;
                    self.found.area(&area);
                }
            }
        }
        if lines {
            for segment in flat {
                self.line(&segment, 0.0, self.lines, &room)?;
            }
        }
        Ok(())
    }

    /// A placed glyph's outline on the page, when its box grown by `reach` can widen the one
    /// found.
    fn glyph(
        &mut self,
        glyph: &Placed,
        reach: f64,
        clip: Option<u32>,
    ) -> Result<Option<Vec<Seg>>, Error> {
        self.geo.work.charge(cost::CANDIDATE)?;
        let outlines = self.outlines;
        let Some(outline) = outlines.get(glyph.outline as usize) else {
            return Ok(None);
        };
        let Some(own) = outline.own_box() else {
            return Ok(None);
        };
        let b = grow(
            store::quad_box(&store::rect_quad(own, &glyph.matrix)),
            reach,
        );
        let within = match self.room(clip)? {
            Room::Nothing => return Ok(None),
            Room::Rect(r) | Room::Area(_, r) | Room::Thin(r) => r,
        };
        if self.found.known(meet(b, within)) {
            return Ok(None);
        }
        Ok(Some(store::transform(&outline.segs, &glyph.matrix)))
    }

    /// The pieces of a stroke, each by itself: the box of a union is the union of the boxes.
    fn stroke(&mut self, user: &[Seg], stroke: &Stroke, clip: Option<u32>) -> Result<(), Halt> {
        let room = self.room(clip)?;
        if matches!(room, Room::Nothing) {
            return Ok(());
        }
        let found = &mut self.found;
        let made = edges::pieces(
            &mut self.geo,
            user,
            &stroke.ctm,
            &stroke.line,
            &mut |geo, _, piece| found.piece(geo, &piece, &room),
        )?;
        self.unmade += u64::from(made.unmade);
        // A line of width 0 has no area; one thinner than the tolerance has.
        let within = if stroke.line.width == 0.0 {
            self.lines
        } else {
            self.region
        };
        for hair in &made.hairs {
            self.line(hair, made.off, within, &room)?;
        }
        Ok(())
    }

    fn quad(&mut self, quad: &[[f64; 2]; 4], clip: Option<u32>) -> Result<(), Error> {
        let [a, b, c, d] = *quad;
        let segs = [
            Seg::Move(a),
            Seg::Line(b),
            Seg::Line(c),
            Seg::Line(d),
            Seg::Close,
        ];
        self.fill(&segs, FillRule::NonZero, clip, true)
    }

    /// Whether the part `at` (0 fill, 1 stroke) of an object paints in white.
    fn is_white(&mut self, stored: &Stored, at: usize) -> bool {
        let Some(tone) = stored.tones.get(at).copied().flatten() else {
            return false;
        };
        let tone = tone as usize;
        let (Some(colour), Some(asked)) = (self.colours.get(tone), self.asked.get_mut(tone)) else {
            return false;
        };
        let white = &mut self.white;
        *asked.get_or_insert_with(|| white(colour.space(), colour.components()))
    }

    fn object(&mut self, object: &Object, stored: &Stored) -> Result<(), Halt> {
        self.geo.work.charge(cost::CANDIDATE)?;
        if !object.visible
            || object.kind == Kind::Form
            || self.found.known(meet(object.bounds, self.region))
        {
            return Ok(());
        }
        let clip = stored.clip;
        match &stored.geometry {
            Geometry::Path { segs, fill } => {
                if let (Some(_), Some(rule)) = (&object.fill, fill)
                    && !self.is_white(stored, 0)
                {
                    self.geo.meter.reset();
                    self.fill(segs, *rule, clip, true)?;
                }
                if let (Some(_), Some(stroke)) = (&object.stroke, &stored.stroke)
                    && !self.is_white(stored, 1)
                {
                    self.geo.meter.reset();
                    self.stroke(&stroke.user, stroke, clip)?;
                }
            }
            Geometry::Text { glyphs, ctm } => {
                if object.fill.is_some() && !self.is_white(stored, 0) {
                    self.geo.meter.reset();
                    for glyph in glyphs {
                        if let Some(segs) = self.glyph(glyph, 0.0, clip)? {
                            self.fill(&segs, FillRule::NonZero, clip, false)?;
                        }
                    }
                }
                if let (Some(_), Some(stroke)) = (&object.stroke, &stored.stroke)
                    && !self.is_white(stored, 1)
                {
                    self.geo.meter.reset();
                    let reach = store::reach(&stroke.line, ctm);
                    let inverse = edges::invert(ctm);
                    for glyph in glyphs {
                        let Some(page) = self.glyph(glyph, reach, clip)? else {
                            continue;
                        };
                        match &inverse {
                            Some(inverse) => {
                                self.stroke(&store::transform(&page, inverse), stroke, clip)?;
                            }
                            None => self.unmade += 1,
                        }
                    }
                }
            }
            Geometry::Quad(quad) | Geometry::Shading(Some(quad)) => {
                self.geo.meter.reset();
                self.quad(quad, clip)?;
            }
            Geometry::Shading(None) => match self.room(clip)? {
                Room::Nothing => {}
                Room::Rect(b) | Room::Area(_, b) | Room::Thin(b) => self.found.join(b),
            },
        }
        Ok(())
    }
}

impl PageGeometry {
    /// The box of the marks of the visible objects that are not white, in default user space.
    ///
    /// The region and the lines are finite boxes, the tolerance a finite number above 0:
    /// otherwise [`Error::Options`]. A page whose box takes more work than a fixed bound is
    /// [`Error::Limit`].
    #[doc(hidden)]
    pub fn extent(&self, query: &mut ExtentQuery<'_>) -> Result<Extent, Error> {
        let (t, _) = region::tolerance(query.tolerance, self.media)?;
        for b in [query.region, query.lines] {
            if !b.iter().all(|v| v.is_finite()) {
                return Err(Error::Options(format!(
                    "the region {b:?}: finite numbers are needed"
                )));
            }
        }
        let region = region::bounded(query.region);
        if region::empty(region) {
            return Ok(Extent::default());
        }
        let meter = Meter::new(
            self.limits.flattened,
            "points flattened by one part of a page's box",
            query.cancel.clone(),
        );
        let mut geo = region::Query::new(&self.clips, &self.outlines, region, t, meter);
        geo.work = Work::new(Some(BUDGET), query.cancel.clone());
        let eps = geo.eps;
        let mut run = Run {
            geo,
            clips: &self.clips,
            outlines: &self.outlines,
            region,
            lines: meet(region::bounded(query.lines), region),
            rooms: HashMap::new(),
            chains: HashMap::new(),
            colours: &self.colours,
            white: &mut *query.white,
            asked: vec![None; self.colours.len()],
            found: Found { bounds: None, eps },
            unmade: 0,
        };
        for (object, stored) in self.objects.iter().zip(&self.stored) {
            if let Err(halt) = run.object(object, stored) {
                let gave_up = run.geo.work.gave_up;
                return Err(match halt {
                    Halt::Fail(error) if !(gave_up && matches!(error, Error::Limit { .. })) => {
                        error
                    }
                    _ => Error::Limit {
                        what: String::from("the work of a page's box"),
                        need: BUDGET.saturating_add(1),
                        limit: BUDGET,
                    },
                });
            }
        }
        let mut warnings = Vec::new();
        if run.geo.flat.capped {
            warnings.push(warning(format!(
                "a curve needs more than 2^20 steps at {t} pt: flattened in 2^20, coarser than the tolerance"
            )));
        }
        if run.unmade > 0 {
            warnings.push(edges::unmade(run.unmade));
        }
        Ok(Extent {
            bounds: run.found.bounds,
            warnings,
        })
    }
}
