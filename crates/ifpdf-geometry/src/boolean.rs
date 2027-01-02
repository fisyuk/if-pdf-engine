//! The polygon boolean operation: the only module that reaches `i_overlay`. Nothing comes here
//! that D22 has not validated and cut: every point is finite and within the working box, whose
//! sides stay within [`RANGE`], far inside the library's range (its `float` module: finite, at
//! most 2^500 for `f64`). Its integer grid follows the extent of the operands (about extent /
//! 2^29 with the `i32` engine).
use i_overlay::core::fill_rule::FillRule as Rule;
use i_overlay::core::overlay::ShapeType;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::overlay::FloatOverlay;
use i_overlay::i_float::adapter::FloatPointAdapter;
use i_overlay::i_float::float::rect::FloatRect;

use ifpdf_content::FillRule;

use crate::cut::Area;

/// The largest coordinate a working box holds.
pub(crate) const RANGE: f64 = (1u64 << 60) as f64;

fn rule(rule: FillRule) -> Rule {
    match rule {
        FillRule::NonZero => Rule::NonZero,
        FillRule::EvenOdd => Rule::EvenOdd,
    }
}

/// Every point finite and within [`RANGE`]: the library's contract, checked once more.
fn valid<'a>(mut points: impl Iterator<Item = &'a [f64; 2]>) -> bool {
    points.all(|p| p.iter().all(|v| v.is_finite() && v.abs() <= RANGE))
}

/// The contours that bound an area (three points or more).
fn closed(contours: &[Vec<[f64; 2]>]) -> Vec<&[[f64; 2]]> {
    contours
        .iter()
        .filter(|c| c.len() >= 3)
        .map(Vec::as_slice)
        .collect()
}

/// The area the contours bound under `rule`, normalised: outer rings counter-clockwise, holes
/// clockwise, no two shapes overlapping.
pub(crate) fn normalize(contours: &[Vec<[f64; 2]>], fill: FillRule) -> Area {
    let contours = closed(contours);
    if contours.is_empty() || !valid(contours.iter().flat_map(|c| c.iter())) {
        return Area::new();
    }
    FloatOverlay::with_subj(&contours).overlay(OverlayRule::Subject, rule(fill))
}

/// The area the contours bound under `fill`, intersected with a normalised area.
pub(crate) fn intersect(contours: &[Vec<[f64; 2]>], fill: FillRule, area: &Area) -> Area {
    let contours = closed(contours);
    if contours.is_empty()
        || area.is_empty()
        || !valid(contours.iter().flat_map(|c| c.iter()))
        || !valid(area.iter().flatten().flatten())
    {
        return Area::new();
    }
    FloatOverlay::with_subj_and_clip(&contours, area).overlay(OverlayRule::Intersect, rule(fill))
}

/// The union of normalised areas.
pub(crate) fn union(areas: &[Area]) -> Area {
    united(areas.iter())
}

/// The union of normalised areas, by reference.
pub(crate) fn union_of(areas: &[&Area]) -> Area {
    united(areas.iter().copied())
}

fn united<'a>(areas: impl Iterator<Item = &'a Area>) -> Area {
    let contours = closed_rings(areas.flatten().flatten());
    if contours.is_empty() || !valid(contours.iter().flat_map(|c| c.iter())) {
        return Area::new();
    }
    // Normalised shapes wind +1 inside and 0 outside: under non-zero their sum is the union.
    FloatOverlay::with_subj(&contours).overlay(OverlayRule::Subject, Rule::NonZero)
}

/// The integer grid of the pieces of one stroke: the multiples of a part of the stroker's own step
/// from the stroker's centre. Every corner the stroker gives lies on it exactly, so pieces that
/// share a corner share it here too; a vertex once on the grid stays exact in every later union,
/// and only crossings are rounded.
pub(crate) struct Grid {
    adapter: FloatPointAdapter<[f64; 2], i32>,
    /// The box it holds; a point outside is for the caller to cut away ([`crate::cut::contour`]).
    pub(crate) room: [f64; 4],
}

impl Grid {
    /// The finest grid that holds the points up to `half` from `centre` along each axis, the
    /// stroker's `scale` steps a point, doubled as often as they fit. `None`: numbers out of the
    /// library's range.
    pub(crate) fn new(centre: [f64; 2], half: f64, scale: f64) -> Option<Grid> {
        /// Coordinates of 29 bits, one less than the library's strict bound: the conservative
        /// number of `FloatPointAdapter`, here without its rounding of `half` to a power of two.
        const MOST: f64 = (1u32 << 29) as f64;
        const BITS: u32 = 30;
        let mut fine = scale;
        while half > 0.0 && fine > 0.0 && half * fine * 2.0 <= MOST {
            fine *= 2.0;
        }
        let [x, y] = centre;
        let room = [x - half, y - half, x + half, y + half];
        let rect = FloatRect::new(room[0], room[2], room[1], room[3]).ok()?;
        let adapter = FloatPointAdapter::try_with_scale_and_coordinate_bits(rect, fine, BITS);
        let adapter = adapter.ok()?;
        Some(Grid { adapter, room })
    }

    /// [`normalize`] of a piece of the stroke under non-zero, its contours within `room`.
    pub(crate) fn normalize(&self, contours: &[Vec<[f64; 2]>]) -> Area {
        self.united(&closed(contours))
    }

    /// [`union`] of pieces of the stroke normalised here, or of such unions.
    pub(crate) fn union(&self, areas: &[Area]) -> Area {
        self.united(&closed_rings(areas.iter().flatten().flatten()))
    }

    fn united(&self, contours: &[&[[f64; 2]]]) -> Area {
        if contours.is_empty() || !valid(contours.iter().flat_map(|c| c.iter())) {
            return Area::new();
        }
        let points = contours.iter().map(|c| c.len()).sum();
        FloatOverlay::with_adapter(self.adapter.clone(), points)
            .unsafe_add_source(contours, ShapeType::Subject)
            .overlay(OverlayRule::Subject, Rule::NonZero)
    }
}

/// The part of a normalised area outside the union of normalised areas.
pub(crate) fn difference(area: &Area, minus: &[&Area]) -> Area {
    let subject = closed_rings(area.iter().flatten());
    let clip = closed_rings(minus.iter().flat_map(|a| a.iter().flatten()));
    if subject.is_empty() || !valid(subject.iter().flat_map(|c| c.iter())) {
        return Area::new();
    }
    if clip.is_empty() || !valid(clip.iter().flat_map(|c| c.iter())) {
        return area.clone();
    }
    // Normalised shapes wind +1 inside and 0 outside: under non-zero the clip is their union.
    FloatOverlay::with_subj_and_clip(&subject, &clip)
        .overlay(OverlayRule::Difference, Rule::NonZero)
}

fn closed_rings<'a>(rings: impl Iterator<Item = &'a Vec<[f64; 2]>>) -> Vec<&'a [[f64; 2]]> {
    rings.filter(|c| c.len() >= 3).map(Vec::as_slice).collect()
}

/// The area of a normalised area: the shoelace sum over its rings, holes (clockwise) negative.
pub(crate) fn area(area: &Area) -> f64 {
    area.iter()
        .flatten()
        .map(|ring| {
            let mut sum = 0.0;
            for (at, p) in ring.iter().enumerate() {
                let q = ring.get(at + 1).or(ring.first()).copied().unwrap_or(*p);
                sum += p[0] * q[1] - q[0] * p[1];
            }
            sum / 2.0
        })
        .sum()
}
