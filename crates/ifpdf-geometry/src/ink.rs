//! Item 1 (design "Item 1"): the paths painted in one ink.
use ifpdf_host::Cancel;
use ifpdf_model::Warning;

use crate::cut::Area;
use crate::flat::Meter;
use crate::region::{self, Query};
use crate::store::Geometry;
use crate::{Apart, Error, InkPath, InkPaths, Kind, PageGeometry, Paint, Ring, Shape};

/// A part reaches the ink (D4): the ink is among its inks at a tint above 0 or varying, or the
/// part's space (or the base of its Indexed space or uncoloured tiling pattern) is a Separation of
/// that name, at any tint.
fn reaches(paint: &Paint, separation: bool, ink: &[u8]) -> bool {
    paint
        .inks
        .iter()
        .any(|found| found.name == ink && (separation || found.tint.is_none_or(|t| t > 0.0)))
}

/// An area as its shapes.
pub(crate) fn shapes(area: Area) -> Vec<Shape> {
    area.into_iter()
        .filter_map(|shape| {
            let mut rings = shape.into_iter().map(|points| Ring {
                points,
                closed: true,
            });
            let outer = rings.next()?;
            Some(Shape {
                outer,
                holes: rings.collect(),
            })
        })
        .collect()
}

pub(crate) fn warning(text: String) -> Warning {
    Warning {
        code: "geometry.tolerance",
        text,
        object: None,
        offset: None,
    }
}

impl PageGeometry {
    /// Item 1: the paths painted in the ink `ink` (a colourant name, `#xx` decoded; process inks
    /// as `Cyan`, `Magenta`, `Yellow`, `Black`), in paint order, optional content that is off
    /// included ([`crate::Object::visible`] tells it, [`crate::Object::oc`] names its groups).
    ///
    /// A path whose fill reaches the ink gives its fill area, under its fill rule and within its
    /// clip; one whose stroke reaches it gives the stroke's path (not its width) within the clip:
    /// a closed subpath kept whole as a closed ring, a cut one as open rings. A part reaches the
    /// ink when the ink is among its inks at a tint over 0 or varying, or when it paints in a
    /// Separation of that name, at any tint. Curves are flattened to `tolerance` points. Text,
    /// images, image masks, shadings, pattern fills and the paints of Type 3 glyphs in the ink are
    /// named in [`InkPaths::apart`]. Everything is cut to the page's `/MediaBox` grown by its
    /// larger side on each side.
    ///
    /// A `tolerance` that is not finite or not above 0 is [`Error::Options`]; one below the
    /// page's floor (the larger side of `/MediaBox` / 2^20) is raised to it, with a
    /// `geometry.tolerance` warning. The flattened points of the call are bounded by
    /// [`crate::Limits::flattened`]; `cancel` is polled per object, every 4 096 points and
    /// every 65 536 edges of a clip area that are read to cut the lines of the strokes.
    pub fn ink(&self, ink: &[u8], tolerance: f64, cancel: &Cancel) -> Result<InkPaths, Error> {
        let (t, raised) = region::tolerance(tolerance, self.media)?;
        let mut warnings = Vec::new();
        if raised {
            warnings.push(warning(format!(
                "the tolerance {tolerance} pt is below the page's floor: raised to {t} pt"
            )));
        }
        let meter = Meter::new(
            self.limits.flattened,
            "points flattened by one ink call",
            cancel.clone(),
        );
        let mut query = Query::new(
            &self.clips,
            &self.outlines,
            region::whole(self.media),
            t,
            meter,
        );
        let mut paths = Vec::new();
        let mut apart = Vec::new();
        for (object, stored) in self.objects.iter().zip(&self.stored) {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let [fill_sep, stroke_sep] = stored.separation;
            let fill = object
                .fill
                .as_ref()
                .filter(|paint| reaches(paint, fill_sep, ink));
            let stroke = object
                .stroke
                .as_ref()
                .filter(|paint| reaches(paint, stroke_sep, ink));
            if fill.is_none() && stroke.is_none() || object.kind == Kind::Form {
                continue;
            }
            let patterned = [fill, stroke]
                .iter()
                .flatten()
                .any(|paint| paint.pattern.is_some());
            let path = match (&stored.geometry, object.kind, object.in_glyph) {
                (Geometry::Path { segs, fill: rule }, Kind::Path, false) => Some((segs, rule)),
                _ => None,
            };
            let Some((segs, rule)) = path else {
                apart.push(Apart {
                    object: object.index,
                });
                continue;
            };
            // The parts without a pattern give geometry; a pattern fill is named apart.
            let area = match (fill.filter(|paint| paint.pattern.is_none()), rule) {
                (Some(_), Some(rule)) => shapes(query.fill_area(segs, *rule, stored.clip)?),
                _ => Vec::new(),
            };
            let lines = match stroke.filter(|paint| paint.pattern.is_none()) {
                Some(_) => query
                    .stroke_path(segs, stored.clip)?
                    .into_iter()
                    .map(|line| Ring {
                        points: line.points,
                        closed: line.closed,
                    })
                    .collect(),
                None => Vec::new(),
            };
            if !area.is_empty() || !lines.is_empty() {
                paths.push(InkPath {
                    object: object.index,
                    area,
                    lines,
                });
            }
            if patterned {
                apart.push(Apart {
                    object: object.index,
                });
            }
        }
        if query.flat.capped {
            warnings.push(warning(format!(
                "a curve needs more than 2^20 steps at {t} pt: flattened in 2^20, coarser than the tolerance"
            )));
        }
        Ok(InkPaths {
            paths,
            apart,
            tolerance: t,
            warnings,
        })
    }
}
