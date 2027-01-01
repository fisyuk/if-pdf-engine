//! The glyph outline for writing to a file: the glyph by the same choice as the render's
//! (`pick`), the outline from FreeType at ppem = upem (a program unit = 1.0 in 26.6) without
//! hinting, without bitmaps; quadratic segments to cubic ones exactly. A tricky font — at the
//! same ppem with native hinting: the FreeType reference, `FT_FACE_FLAG_TRICKY` ('You have to set
//! both FT_LOAD_NO_HINTING and FT_LOAD_NO_AUTOHINT to really disable hinting') and
//! `FT_LOAD_NO_SCALE` (for a tricky font — load at size = upem),
//! https://freetype.org/freetype2/docs/reference/ft2-face_creation.html,
//! https://freetype.org/freetype2/docs/reference/ft2-glyph_retrieval.html.
use std::sync::Arc;

use ifpdf_content::Font;
use ifpdf_freetype::{LoadFlags, Segment as FtSegment};
use ifpdf_model::ObjId;

use crate::{Fonts, Format, Program, Refusal, face_error, glyph, key_of};

/// The outline source: a program stream or a substitution file with fitting.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OutlineSource {
    /// The font program stream (the object number).
    Program(ObjId),
    /// The substitution file and the factor `fit` (the bits of an `f64`).
    Substitute {
        file: &'static str,
        fit: Option<u64>,
    },
}

/// The identity of an outline in the document (R3): the source, the gid and the matrix (the bits of
/// `f64`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutlineKey {
    pub source: OutlineSource,
    pub gid: u32,
    pub matrix: [u64; 6],
}

/// An outline segment in program units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OutlineSegment {
    Move([f64; 2]),
    Line([f64; 2]),
    Cubic([f64; 2], [f64; 2], [f64; 2]),
    Close,
}

/// A glyph outline: the segments in program units, the control point box, and the transition
/// 'program units → text space' (row vectors, as in the standard).
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub key: OutlineKey,
    pub segments: Vec<OutlineSegment>,
    /// The point outlines (all outline points coincide) dropped from `segments`, one point per
    /// outline, in program units, in program order. Only a stroke takes them: ISO 32000-2 §9.3.6,
    /// NOTE 3: a degenerate glyph subpath may become visible when stroked. Fill, clip and raster
    /// take only `segments`.
    pub points: Vec<[f64; 2]>,
    /// The control point box of `segments`; a glyph of points only gets the box of the points.
    pub bbox: [f64; 4],
    pub matrix: [f64; 6],
}

/// Outline load flags: no bitmaps; no hinting — except for a tricky font, whose hinting assembles
/// the glyphs (it is turned off only by both flags together).
pub(crate) fn load_flags(tricky: bool) -> LoadFlags {
    if tricky {
        LoadFlags::NO_BITMAP
    } else {
        LoadFlags::NO_BITMAP | LoadFlags::NO_HINTING | LoadFlags::NO_AUTOHINT
    }
}

/// The control point box (it contains the curves); empty is `None`.
pub fn control_bbox(segments: &[OutlineSegment]) -> Option<[f64; 4]> {
    let mut b: Option<[f64; 4]> = None;
    let mut add = |p: [f64; 2]| {
        let r = b.get_or_insert([p[0], p[1], p[0], p[1]]);
        r[0] = r[0].min(p[0]);
        r[1] = r[1].min(p[1]);
        r[2] = r[2].max(p[0]);
        r[3] = r[3].max(p[1]);
    };
    for s in segments {
        match *s {
            OutlineSegment::Move(p) | OutlineSegment::Line(p) => add(p),
            OutlineSegment::Cubic(a, c, p) => {
                add(a);
                add(c);
                add(p);
            }
            OutlineSegment::Close => {}
        }
    }
    b
}

/// FreeType segments (26.6) → program units; quadratic ones to cubic exactly: c₁ = p₀ + ⅔(q − p₀),
/// c₂ = p₂ + ⅔(q − p₂). A contour is closed before the next one and at the end. A point contour
/// (all its points coincide) is dropped: it has no area, and the glyph bitmap does not draw it,
/// while a path fill would paint a pixel — ISO 32000-2 §10.7.4: a pixel is painted if its area
/// intersects the shape, note 1 — also with an empty interior; the standard lets a glyph be
/// rasterized differently. Its point goes to the second list (`Outline::points`).
///
fn convert(segments: &[FtSegment]) -> (Vec<OutlineSegment>, Vec<[f64; 2]>) {
    let at = |p: [i64; 2]| [p[0] as f64 / 64.0, p[1] as f64 / 64.0];
    let mut out = Vec::with_capacity(segments.len() + 8);
    let mut points = Vec::new();
    let mut cur = [0.0f64; 2];
    // An open contour: the start in `out`, the first point, whether all points equal the first.
    let mut open: Option<(usize, [i64; 2], bool)> = None;
    let finish = |out: &mut Vec<OutlineSegment>,
                  points: &mut Vec<[f64; 2]>,
                  open: Option<(usize, [i64; 2], bool)>| match open {
        Some((start, first, true)) => {
            out.truncate(start);
            points.push(at(first));
        }
        Some(_) => out.push(OutlineSegment::Close),
        None => {}
    };
    for s in segments {
        if let Some((_, first, point)) = open.as_mut() {
            *point &= match *s {
                FtSegment::Move(_) => true,
                FtSegment::Line(p) => p == *first,
                FtSegment::Conic(q, p) => q == *first && p == *first,
                FtSegment::Cubic(a, c, p) => a == *first && c == *first && p == *first,
            };
        }
        match *s {
            FtSegment::Move(p) => {
                finish(&mut out, &mut points, open.take());
                cur = at(p);
                open = Some((out.len(), p, true));
                out.push(OutlineSegment::Move(cur));
            }
            FtSegment::Line(p) => {
                cur = at(p);
                out.push(OutlineSegment::Line(cur));
            }
            FtSegment::Conic(q, p) => {
                let (q, p) = (at(q), at(p));
                let c1 = [
                    cur[0] + 2.0 / 3.0 * (q[0] - cur[0]),
                    cur[1] + 2.0 / 3.0 * (q[1] - cur[1]),
                ];
                let c2 = [
                    p[0] + 2.0 / 3.0 * (q[0] - p[0]),
                    p[1] + 2.0 / 3.0 * (q[1] - p[1]),
                ];
                out.push(OutlineSegment::Cubic(c1, c2, p));
                cur = p;
            }
            FtSegment::Cubic(a, c, p) => {
                cur = at(p);
                out.push(OutlineSegment::Cubic(at(a), at(c), cur));
            }
        }
    }
    finish(&mut out, &mut points, open);
    (out, points)
}

/// The box of points; empty — `None`.
fn points_bbox(points: &[[f64; 2]]) -> Option<[f64; 4]> {
    let (first, rest) = points.split_first()?;
    let mut b = [first[0], first[1], first[0], first[1]];
    for p in rest {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    }
    Some(b)
}

/// The transition 'program units at ppem = upem → text space' (R3), by the same path as the
/// render's (`char_tm` from `Program::matrix`). TrueType — 1/upem × `Program::matrix` (for a
/// substitution, the `fit` adjustment). Type 1 and CFF — `Program::matrix`: at ppem = upem FreeType
/// returns charstring units without the FontMatrix (measurement of `t1-matrix.pfb`: the skew part
/// is not visible in the outline), so it is applied here once (`t1-skew`), for a CID-keyed CFF by
/// the FD of the glyph (`Program::glyph_matrix`, `None` with it).
fn text_matrix(program: &Program, gid: u32, upem: u16) -> Result<Option<[f64; 6]>, Refusal> {
    let Some(m) = program.glyph_matrix(gid)? else {
        return Ok(None);
    };
    Ok(Some(match program.format {
        Format::TrueType => {
            let k = 1.0 / f64::from(upem.max(1));
            [m[0] * k, m[1] * k, m[2] * k, m[3] * k, m[4], m[5]]
        }
        Format::Type1 | Format::Cff => m,
    }))
}

/// What [`Fonts::outline`] finds for a code.
enum Found {
    /// No glyph, or an empty one.
    Nothing,
    /// A glyph with an outline, under a FontMatrix without an inverse.
    Flat,
    Outline(Box<Outline>),
}

impl Fonts<'_, '_> {
    /// The outline of the glyph of code `code` for writing to a file; `None` means there is no
    /// glyph, it is empty or it has no area: a glyph of a CID-keyed CFF whose FontMatrix has no
    /// inverse, which `glyph` and `charpath` refuse ([`Fonts::flat_outline`]). A font without
    /// outlines (bitmap glyphs) is `Refusal::Later`.
    pub fn outline(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<Outline>, Refusal> {
        Ok(match self.found(font, code)? {
            Found::Outline(outline) => Some(*outline),
            Found::Nothing | Found::Flat => None,
        })
    }

    /// Whether [`Fonts::outline`] gives `None` for the FontMatrix alone: the glyph has an outline, but
    /// no area. As a clip it lets nothing through, where a glyph without an outline does not clip
    /// (ISO 32000-2, 9.3.6).
    pub fn flat_outline(&mut self, font: &Arc<Font>, code: u32) -> Result<bool, Refusal> {
        Ok(matches!(self.found(font, code)?, Found::Flat))
    }

    fn found(&mut self, font: &Arc<Font>, code: u32) -> Result<Found, Refusal> {
        self.count_load()?;
        let program = self.program(font)?;
        let key = key_of(font);
        let pick = self.pick(font, code)?;
        if !pick.draw {
            return Ok(Found::Nothing);
        }
        let source = match program.substitute {
            Some(file) => OutlineSource::Substitute {
                file,
                fit: program.fit.map(f64::to_bits),
            },
            None => {
                let stream = self
                    .states
                    .get(&key)
                    .and_then(|s| s.info.as_ref())
                    .and_then(|i| i.program.as_ref())
                    .and_then(|(value, _)| value.id())
                    .ok_or(Refusal::Broken("no program stream"))?;
                OutlineSource::Program(stream)
            }
        };
        let (Some(state), Some(slot)) = (self.states.get_mut(&key), self.faces.get(&key)) else {
            return Err(Refusal::Broken("no font face"));
        };
        let upem = slot.face.units_per_em();
        if upem == 0 {
            return Err(Refusal::Broken("units_per_EM = 0"));
        }
        let size = i64::from(upem) * 64;
        // The face's size is reset: the next bitmap or metric will set its own.
        slot.size = None;
        slot.face
            .set_size(size, size, 72, 72)
            .map_err(|e| face_error(&e))?;
        slot.face.set_transform([0x10000, 0, 0, 0x10000]);
        let flags = load_flags(slot.face.is_tricky());
        let Some(_loaded) =
            glyph::load(&mut slot.face, pick.gid, flags, &mut state.untricked, None)?
        else {
            return Ok(Found::Nothing);
        };
        let raw = slot
            .face
            .outline()
            .map_err(|_| Refusal::Later("glyph without an outline (bitmap font)".into()))?;
        let (segments, points) = convert(&raw);
        let Some(bbox) = control_bbox(&segments).or_else(|| points_bbox(&points)) else {
            return Ok(Found::Nothing);
        };
        let Some(matrix) = text_matrix(&program, pick.gid, upem)? else {
            return Ok(Found::Flat);
        };
        Ok(Found::Outline(Box::new(Outline {
            key: OutlineKey {
                source,
                gid: pick.gid,
                matrix: matrix.map(f64::to_bits),
            },
            segments,
            points,
            bbox,
            matrix,
        })))
    }

    /// The font face is recognized as tricky by FreeType (`FT_FACE_FLAG_TRICKY`).
    pub fn is_tricky(&mut self, font: &Arc<Font>) -> Result<bool, Refusal> {
        self.program(font)?;
        let key = key_of(font);
        self.face(key)?;
        Ok(self
            .faces
            .get(&key)
            .is_some_and(|slot| slot.face.is_tricky()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face_flags(file: &str) -> (bool, LoadFlags) {
        let path = format!("{}/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
        let bytes: Arc<[u8]> = Arc::from(std::fs::read(path).unwrap());
        let library = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
        let face = ifpdf_freetype::Face::new(&library, bytes).unwrap();
        let tricky = face.is_tricky();
        (tricky, load_flags(tricky))
    }

    /// Rollback 20: a tricky face is loaded with native hinting — without `NO_HINTING` and without
    /// `NO_AUTOHINT`; an ordinary one — with both.
    #[test]
    fn tricky_face_keeps_native_hinting() {
        let (tricky, flags) = face_flags("tricky.ttf");
        assert!(tricky);
        assert!(!flags.contains(LoadFlags::NO_HINTING));
        assert!(!flags.contains(LoadFlags::NO_AUTOHINT));
        let (tricky, flags) = face_flags("pdfetest-sans.ttf");
        assert!(!tricky);
        assert!(flags.contains(LoadFlags::NO_HINTING | LoadFlags::NO_AUTOHINT));
    }

    /// Rollback 8: the box is by control points; a cubic curve whose control points lie beyond its
    /// on-curve points widens the box to them.
    #[test]
    fn bbox_holds_control_points() {
        let segments = [
            OutlineSegment::Move([0.0, 0.0]),
            OutlineSegment::Cubic([0.0, 100.0], [100.0, 100.0], [100.0, 0.0]),
            OutlineSegment::Close,
        ];
        // On-curve points no higher than 75 (t = ½); control points — 100.
        assert_eq!(control_bbox(&segments), Some([0.0, 0.0, 100.0, 100.0]));
    }

    /// A point contour is dropped from the segments (step 7 stand): a glyph of points only has no
    /// segments, and beside a real contour the points change no segments. The point of each such
    /// contour goes to `points`, in order.
    #[test]
    fn point_contour_is_dropped() {
        let p = [64, 128];
        let point = [FtSegment::Move(p), FtSegment::Conic(p, p)];
        let (segments, points) = convert(&point);
        assert_eq!(segments, Vec::<OutlineSegment>::new());
        assert_eq!(control_bbox(&segments), None);
        assert_eq!(points, vec![[1.0, 2.0]]);
        assert_eq!(points_bbox(&points), Some([1.0, 2.0, 1.0, 2.0]));
        let square = [
            FtSegment::Move([0, 0]),
            FtSegment::Line([64, 0]),
            FtSegment::Line([64, 64]),
            FtSegment::Line([0, 0]),
        ];
        let other = [FtSegment::Move([-32, 640]), FtSegment::Line([-32, 640])];
        let around: Vec<FtSegment> = point.iter().chain(&square).chain(&other).copied().collect();
        let (with_points, points) = convert(&around);
        assert_eq!(with_points, convert(&square).0);
        assert_eq!(points, vec![[1.0, 2.0], [-0.5, 10.0]]);
        assert!(convert(&square).1.is_empty());
    }
}
