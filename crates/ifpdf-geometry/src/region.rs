//! The geometry of one query: the working box (D22), the clip region of a paint (D7) with its
//! memo, the fill area (D8) and the stroke as a path (D9).
use std::collections::HashMap;
use std::sync::Arc;

use ifpdf_content::FillRule;

use crate::Error;
use crate::boolean::RANGE;
use crate::clip::{Node, Shape};
use crate::cost::{self, Work};
use crate::cut::{self, Area};
use crate::flat::{Flat, Meter, Metered};
use crate::store::{self, GlyphOutline, Placed, Seg};

/// The tolerance of a call: a non-finite or non-positive `t` is `geometry.options`; one below the
/// floor `E / 2^20` (`E` the larger side of `/MediaBox`) is raised to it (D6), the second value
/// `true`.
pub(crate) fn tolerance(t: f64, media: [f64; 4]) -> Result<(f64, bool), Error> {
    if !t.is_finite() || t <= 0.0 {
        return Err(Error::Options(format!(
            "the tolerance is {t}: a finite number of points above 0 is needed"
        )));
    }
    let floor = side(media) / f64::from(1u32 << 20);
    if t < floor {
        Ok((floor, true))
    } else {
        Ok((t, false))
    }
}

/// The larger side of a box.
pub(crate) fn side(b: [f64; 4]) -> f64 {
    (b[2] - b[0]).abs().max((b[3] - b[1]).abs())
}

/// A box within the range the boolean operation holds.
pub(crate) fn bounded(b: [f64; 4]) -> [f64; 4] {
    b.map(|v| v.clamp(-RANGE, RANGE))
}

/// The working box `W` of the page: `/MediaBox` grown by its larger side on each side (D22).
pub(crate) fn whole(media: [f64; 4]) -> [f64; 4] {
    let e = side(media);
    bounded([media[0] - e, media[1] - e, media[2] + e, media[3] + e])
}

/// A rectangle that bounds no area.
pub(crate) fn empty(r: [f64; 4]) -> bool {
    // Written so that a NaN side is empty too.
    !(r[0] < r[2] && r[1] < r[3])
}

/// The clip region of a paint within the working box.
#[derive(Clone, Debug)]
pub(crate) enum Region {
    /// An axis-aligned rectangle within the working box (empty: no area).
    Rect([f64; 4]),
    /// A normalised area within the working box.
    Area(Arc<Area>),
}

/// A polyline of a stroke as a path (D9) and whether it is a closed subpath kept whole.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line {
    pub(crate) points: Vec<[f64; 2]>,
    pub(crate) closed: bool,
    /// The index of its subpath (in the order of [`Flat::path`]) when the subpath was kept whole.
    pub(crate) sub: Option<usize>,
}

/// The geometry of one call: its working box `Q′`, its flattening, its count of points, the work
/// of an edges query (every charge of the query goes through it) and the clip regions it
/// computed (D7: memoised for the call by node id).
pub(crate) struct Query<'g> {
    clips: &'g [Node],
    outlines: &'g [GlyphOutline],
    pub(crate) q: [f64; 4],
    pub(crate) flat: Flat,
    pub(crate) meter: Meter,
    /// Off but for an edges query.
    pub(crate) work: Work,
    memo: HashMap<u32, Region>,
    /// The distance within which a point is on an area's boundary: a few steps of the boolean
    /// operation's grid over `Q′`.
    pub(crate) eps: f64,
}

impl<'g> Query<'g> {
    pub(crate) fn new(
        clips: &'g [Node],
        outlines: &'g [GlyphOutline],
        q: [f64; 4],
        t: f64,
        meter: Meter,
    ) -> Query<'g> {
        let q = bounded(q);
        Query {
            clips,
            outlines,
            q,
            flat: Flat::new(t),
            meter,
            work: Work::off(),
            memo: HashMap::new(),
            eps: side(q) / f64::from(1u32 << 27),
        }
    }

    /// The clip region of the node `clip` (`None`: no clip, the working box), computed node by
    /// node from the outermost not yet known.
    pub(crate) fn region(&mut self, clip: Option<u32>) -> Result<Region, Error> {
        let mut chain = Vec::new();
        let mut at = clip;
        while let Some(id) = at {
            if self.memo.contains_key(&id) {
                break;
            }
            chain.push(id);
            at = self.clips.get(id as usize).and_then(|node| node.parent);
        }
        let mut region = match at.and_then(|id| self.memo.get(&id)) {
            Some(region) => region.clone(),
            None => Region::Rect(self.q),
        };
        for id in chain.into_iter().rev() {
            let clips = self.clips;
            region = match clips.get(id as usize) {
                Some(node) => self.node(node, &region)?,
                None => Region::Rect([0.0; 4]),
            };
            self.memo.insert(id, region.clone());
        }
        Ok(region)
    }

    /// A node's region: its own geometry within its parent's region.
    fn node(&mut self, node: &Node, parent: &Region) -> Result<Region, Error> {
        if node.broken || !crate::flat::meets(node.bounds, self.q) {
            return Ok(Region::Rect([0.0; 4]));
        }
        let parent_area = match parent {
            Region::Rect(p) if empty(*p) => return Ok(Region::Rect(*p)),
            Region::Rect(p) => {
                if let Shape::Rect(r) = &node.shape {
                    // A rectangle within a rectangle: no boolean.
                    return Ok(Region::Rect(crate::clip::meet(*r, *p)));
                }
                None
            }
            Region::Area(a) if a.is_empty() => return Ok(Region::Rect([0.0; 4])),
            Region::Area(a) => Some(Arc::clone(a)),
        };
        // The box the node's own geometry is cut to: the parent rectangle, or `Q′`.
        let cut_to = match parent {
            Region::Rect(p) => *p,
            Region::Area(_) => self.q,
        };
        let (own, rule) = match &node.shape {
            Shape::Rect(r) => {
                let [x0, y0, x1, y1] = *r;
                let ring = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
                (vec![cut::contour(&ring, cut_to)], FillRule::NonZero)
            }
            Shape::Path { segs, rule } => (self.contours(segs, cut_to)?, *rule),
            Shape::Text(glyphs) => {
                let union = self.glyphs(glyphs, cut_to)?;
                return Ok(Region::Area(Arc::new(match parent_area {
                    Some(a) => {
                        cost::intersect(&mut self.work, &flat_rings(&union), FillRule::NonZero, &a)?
                    }
                    None => union,
                })));
            }
            Shape::Broken => return Ok(Region::Rect([0.0; 4])),
        };
        Ok(Region::Area(Arc::new(match parent_area {
            Some(a) => cost::intersect(&mut self.work, &own, rule, &a)?,
            None => cost::normalize(&mut self.work, &own, rule)?,
        })))
    }

    /// The union of the glyphs' areas within the box `b`, each glyph under non-zero.
    pub(crate) fn glyphs(&mut self, glyphs: &[Placed], b: [f64; 4]) -> Result<Area, Error> {
        let mut areas = Vec::new();
        for glyph in glyphs {
            let Some(outline) = self.outlines.get(glyph.outline as usize) else {
                continue;
            };
            if !outline.may_meet(&glyph.matrix, 0.0, b) {
                continue;
            }
            let segs = store::transform(&outline.segs, &glyph.matrix);
            if !store::control_box(&segs).is_some_and(|own| crate::flat::meets(own, b)) {
                continue;
            }
            let contours = self.contours(&segs, b)?;
            let area = cost::normalize(&mut self.work, &contours, FillRule::NonZero)?;
            if !area.is_empty() {
                areas.push(area);
            }
        }
        Ok(match areas.len() {
            0 => Area::new(),
            1 => areas.pop().unwrap_or_default(),
            _ => cost::union(&mut self.work, &areas)?,
        })
    }

    /// The subpaths of a path flattened against the box `b` (D6) and each cut to it (D22), all
    /// closed implicitly.
    fn contours(&mut self, segs: &[Seg], b: [f64; 4]) -> Result<Vec<Vec<[f64; 2]>>, Error> {
        let mut tally = Metered {
            meter: &mut self.meter,
            work: &mut self.work,
        };
        let subs = self.flat.path(segs, Some(b), &mut tally)?;
        Ok(subs
            .iter()
            .map(|sub| cut::contour(&sub.points, b))
            .filter(|c| c.len() >= 3)
            .collect())
    }

    /// The fill area of a path (D8): under its rule, within `Q′`, intersected with the clip
    /// region of `clip`.
    pub(crate) fn fill_area(
        &mut self,
        segs: &[Seg],
        rule: FillRule,
        clip: Option<u32>,
    ) -> Result<Area, Error> {
        match self.region(clip)? {
            Region::Rect(r) if empty(r) => Ok(Area::new()),
            Region::Rect(r) => {
                let contours = self.contours(segs, r)?;
                cost::normalize(&mut self.work, &contours, rule)
            }
            Region::Area(a) if a.is_empty() => Ok(Area::new()),
            Region::Area(a) => {
                let contours = self.contours(segs, self.q)?;
                cost::intersect(&mut self.work, &contours, rule, &a)
            }
        }
    }

    /// The stroke of a path as its path (D9): each subpath flattened, its parts inside the clip
    /// region or on its boundary; a closed subpath kept whole stays closed (its first point not
    /// repeated), a cut one gives open lines; a lone point is dropped.
    pub(crate) fn stroke_path(
        &mut self,
        segs: &[Seg],
        clip: Option<u32>,
    ) -> Result<Vec<Line>, Error> {
        let region = self.region(clip)?;
        let (b, area) = match &region {
            Region::Rect(r) if empty(*r) => return Ok(Vec::new()),
            Region::Rect(r) => (*r, None),
            Region::Area(a) if a.is_empty() => return Ok(Vec::new()),
            Region::Area(a) => (self.q, Some(Arc::clone(a))),
        };
        let mut tally = Metered {
            meter: &mut self.meter,
            work: &mut self.work,
        };
        let subs = self.flat.path(segs, Some(b), &mut tally)?;
        let area_vertices = area.as_deref().map_or(0, cost::vertices);
        let mut out = Vec::new();
        for (index, sub) in subs.into_iter().enumerate() {
            let mut points = sub.points;
            points.dedup();
            if points.len() < 2 {
                continue;
            }
            let first = points.first().copied();
            if sub.closed && points.last().copied() != first {
                points.extend(first);
            }
            let (mut pieces, mut whole) = cut::polyline(&points, b);
            if let Some(area) = &area {
                let segments: u64 = pieces
                    .iter()
                    .map(|p| p.len().saturating_sub(1) as u64)
                    .sum();
                self.work.charge(cost::edge_test(segments, area_vertices))?;
                let mut inside = Vec::new();
                for piece in &pieces {
                    let (found, kept) =
                        cut::in_area(piece, area, self.eps, &mut self.work, &mut self.meter)?;
                    whole &= kept;
                    inside.extend(found);
                }
                pieces = inside;
            }
            if sub.closed && whole {
                points.pop();
                out.push(Line {
                    points,
                    closed: true,
                    sub: Some(index),
                });
                continue;
            }
            let kept = whole && !sub.closed && pieces.len() == 1;
            for mut piece in pieces {
                piece.dedup();
                if piece.len() >= 2 {
                    out.push(Line {
                        points: piece,
                        closed: false,
                        sub: kept.then_some(index),
                    });
                }
            }
        }
        Ok(out)
    }
}

/// The rings of an area as contours.
pub(crate) fn flat_rings(area: &Area) -> Vec<Vec<[f64; 2]>> {
    area.iter().flatten().cloned().collect()
}
