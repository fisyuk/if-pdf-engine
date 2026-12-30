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

/// The integer grid [`union`] takes for a set of areas, for unions of parts of it: a vertex once on
/// the grid stays exact in every later union, and only new crossings are rounded.
pub(crate) struct Grid(FloatPointAdapter<[f64; 2], i32>);

impl Grid {
    /// The grid of the areas; `None`: no ring, or a point [`union`] takes no area with.
    pub(crate) fn of(areas: &[Area]) -> Option<Grid> {
        let contours = closed_rings(areas.iter().flatten().flatten());
        let points = || contours.iter().flat_map(|c| c.iter());
        if !valid(points()) {
            return None;
        }
        let rect = FloatRect::with_iter(points()).ok()??;
        Some(Grid(FloatPointAdapter::new_conservative(rect)))
    }

    /// The union of some of the grid's areas, or of such unions.
    pub(crate) fn union(&self, areas: &[Area]) -> Area {
        let contours = closed_rings(areas.iter().flatten().flatten());
        let points = contours.iter().map(|c| c.len()).sum();
        FloatOverlay::with_adapter(self.0.clone(), points)
            .unsafe_add_source(&contours, ShapeType::Subject)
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
