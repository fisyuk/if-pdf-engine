//! The sink of the page interpreter (D1–D5, D14–D16, D19): one object per paint, its inks, its
//! optional content and its geometry.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ifpdf_content::{
    Clip, Color, ColorSpace, Flow, Font, FontKind, Lookup, Operator, Paint as Painted, PaintKind,
    Scope, Segment, Sink, Src,
};
use ifpdf_font::{Fonts, Refusal};
use ifpdf_model::{Category, Document, ErrorKind, Layers, ObjId, Object as Obj, Value, Warning};

use crate::clip::{Clips, Node, Shape, meet, rectangle};
use crate::follow::{self, Outcome};
use crate::inks::{self, Found};
use crate::marked::Marks;
use crate::oc::Oc;
use crate::store::{
    Geometry, GlyphOutline, LineState, Placed, Seg, Stored, Stroke, apply, control_box, finite,
    mul, point_count, quad_box, reach, rect_quad, transform,
};
use crate::{Error, Ink, Kind, Object, Options, Paint, PatternKind};

/// A region under execution.
#[derive(Debug, Default)]
struct Frame {
    /// The cell of a tiling pattern walked for its inks: its key.
    cell: Option<ObjId>,
    glyph: bool,
    /// The frame-held optional content entries, each with the stack depth at the frame's entry.
    held: Vec<(usize, u32)>,
    /// The clip of the last event of the frame: the clip at a `Do`.
    clip: Option<Arc<Clip>>,
    /// Inside a `Watermark` with `/FixedPrint`.
    fixed: bool,
    /// The innermost group frame of the follower.
    group: u32,
}

/// The inks the paints of a pattern cell give, and the coloured patterns they paint with.
#[derive(Debug, Default)]
struct CellInks {
    inks: BTreeSet<Vec<u8>>,
    converted: bool,
    links: BTreeSet<ObjId>,
}

/// The key of an interned ink list: names and tint bits.
type InkKey = Vec<(Vec<u8>, Option<u32>)>;

/// What a walk gives.
pub(crate) struct Walked {
    pub(crate) objects: Vec<Object>,
    pub(crate) stored: Vec<Stored>,
    pub(crate) clips: Vec<Node>,
    pub(crate) outlines: Vec<GlyphOutline>,
    pub(crate) warnings: Vec<Warning>,
    /// The distinct marked-content levels; empty with `Options::marked` off.
    pub(crate) marked: Vec<crate::Marked>,
    /// The follower's looks and outcomes; `None` for [`crate::PageGeometry::new`].
    pub(crate) follow: Option<follow::Looks>,
}

/// A font of the walk: its object, or the address of a direct dictionary the walk holds.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum FontKey {
    Object(ObjId),
    Direct(usize),
}

/// What a part paints before interning.
struct Part {
    found: Found,
    pattern: Option<PatternKind>,
    /// A coloured tiling pattern: the inks come from its cell, after the walk.
    cell: Option<ObjId>,
}

pub(crate) struct Walk<'d, 'l> {
    pub(crate) fonts: Fonts<'d, 'l>,
    oc: Oc<'d>,
    /// The marked-content mirror under `Options::marked`; `None`: off.
    marks: Option<Marks<'d>>,
    options: Options,
    pub(crate) error: Option<Error>,
    pub(crate) objects: Vec<Object>,
    stored: Vec<Stored>,
    warnings: Vec<Warning>,
    frames: Vec<Frame>,
    /// The last `/Properties` search: the name and what it found.
    lookup: Option<(Vec<u8>, Option<Value>)>,
    inks: BTreeMap<InkKey, Arc<[Ink]>>,
    cells: BTreeMap<ObjId, CellInks>,
    /// The parts painted by a coloured tiling pattern: object, part (0 fill, 1 stroke), key.
    pending: Vec<(usize, usize, ObjId)>,
    /// The objects inside a `Watermark` with `/FixedPrint`.
    fixed: Vec<usize>,
    points: u64,
    /// `geometry.content` warnings of non-finite points.
    infinite: u64,
    media: [f64; 4],
    clips: Clips,
    outlines: Vec<GlyphOutline>,
    /// The outline of a code by font: its index in `outlines`; `None`: no outline.
    glyphs: HashMap<(FontKey, u32), Option<u32>>,
    /// The direct font dictionaries met by address, held so that their addresses stay theirs.
    direct: HashMap<usize, Arc<Font>>,
    /// The fonts already warned about (`geometry.font`).
    refused: BTreeSet<FontKey>,
    /// The follower of `ifpdf-text`: light text, the looks of the paints, the outcomes of
    /// the text paints. `None` for [`crate::PageGeometry::new`].
    pub(crate) follow: Option<Box<follow::State<'d>>>,
}

/// A path's segments as the store keeps them; `re` becomes its closed subpath (ISO 32000-2,
/// 8.5.2.1).
fn segments(path: &[Segment]) -> Vec<Seg> {
    let mut out = Vec::with_capacity(path.len());
    for segment in path {
        match *segment {
            Segment::Move(x, y) => out.push(Seg::Move([x, y])),
            Segment::Line(x, y) => out.push(Seg::Line([x, y])),
            Segment::Curve(x1, y1, x2, y2, x3, y3) => {
                out.push(Seg::Cubic([x1, y1], [x2, y2], [x3, y3]));
            }
            Segment::Rect(x, y, w, h) => {
                out.push(Seg::Move([x, y]));
                out.push(Seg::Line([x + w, y]));
                out.push(Seg::Line([x + w, y + h]));
                out.push(Seg::Line([x, y + h]));
                out.push(Seg::Close);
            }
            Segment::Close => out.push(Seg::Close),
        }
    }
    out
}

fn line_state(line: &ifpdf_content::Line) -> LineState {
    LineState {
        width: line.width,
        cap: line.cap,
        join: line.join,
        miter: line.miter,
        dash: line.dash.array.clone(),
        phase: line.dash.phase,
    }
}

/// The key of a pattern or a pattern cell.
fn pattern_key(pattern: &Value) -> ObjId {
    pattern.id().unwrap_or_else(|| pattern.holder())
}

impl<'d, 'l> Walk<'d, 'l> {
    pub(crate) fn new(
        doc: &'d Document,
        fonts: Fonts<'d, 'l>,
        layers: Layers<'d>,
        options: &Options,
        media: [f64; 4],
    ) -> Walk<'d, 'l> {
        Walk {
            fonts,
            oc: Oc::new(
                doc,
                layers,
                options.limits.points,
                options.limits.content.items,
            ),
            marks: options
                .marked
                .then(|| Marks::new(doc, options.limits.marked, options.cancel.clone())),
            options: options.clone(),
            error: None,
            objects: Vec::new(),
            stored: Vec::new(),
            warnings: Vec::new(),
            frames: vec![Frame::default()],
            lookup: None,
            inks: BTreeMap::new(),
            cells: BTreeMap::new(),
            pending: Vec::new(),
            fixed: Vec::new(),
            points: 0,
            infinite: 0,
            media,
            clips: Clips::default(),
            outlines: Vec::new(),
            glyphs: HashMap::new(),
            direct: HashMap::new(),
            refused: BTreeSet::new(),
            follow: None,
        }
    }

    /// Something the page paints has no bounds here: a point that is not finite, or a text in a font
    /// whose outlines are not read.
    pub(crate) fn unbounded(&self) -> bool {
        self.infinite > 0 || !self.refused.is_empty()
    }

    fn stop(&mut self, error: Error) -> Flow {
        self.error.get_or_insert(error);
        Flow::Stop
    }

    /// The stored points and interned entries against `Limits::points`.
    fn count(&mut self, points: u64) -> Result<(), Error> {
        self.points = self.points.saturating_add(points);
        let total = self.points.saturating_add(self.oc.points);
        let limit = self.options.limits.points;
        if total > limit {
            return Err(Error::Limit {
                what: String::from("points of the prepared page"),
                need: total,
                limit,
            });
        }
        Ok(())
    }

    fn in_cell(&self) -> bool {
        self.frames.iter().any(|frame| frame.cell.is_some())
    }

    fn frame(&mut self) -> Option<&mut Frame> {
        self.frames.last_mut()
    }

    /// The interned list of `found`'s inks.
    fn intern(&mut self, found: &[(Vec<u8>, Option<f32>)]) -> Result<Arc<[Ink]>, Error> {
        let key: InkKey = found
            .iter()
            .map(|(name, tint)| (name.clone(), tint.map(f32::to_bits)))
            .collect();
        if let Some(list) = self.inks.get(&key) {
            return Ok(Arc::clone(list));
        }
        self.count(key.len() as u64)?;
        let list: Arc<[Ink]> = found
            .iter()
            .map(|(name, tint)| Ink {
                name: name.clone(),
                tint: *tint,
            })
            .collect();
        self.inks.insert(key, Arc::clone(&list));
        Ok(list)
    }

    /// What a colour paints (D4, D15).
    fn part(&self, color: &Color<'_>) -> Option<Part> {
        let part = match (&color.pattern, color.space.as_ref()) {
            (Some(pattern), _) if pattern.tiling && pattern.uncolored => Part {
                found: inks::of_color(color),
                pattern: Some(PatternKind::Uncoloured),
                cell: None,
            },
            (Some(pattern), _) if pattern.tiling => Part {
                found: Found::default(),
                pattern: Some(PatternKind::Coloured),
                cell: Some(pattern_key(&pattern.pattern)),
            },
            (Some(pattern), _) => Part {
                found: pattern
                    .shading
                    .as_ref()
                    .map(|(space, _)| inks::of_space(space, None).varying())
                    .unwrap_or_default(),
                pattern: Some(PatternKind::Shading),
                cell: None,
            },
            (None, ColorSpace::Pattern { .. }) => return None,
            (None, _) => Part {
                found: inks::of_color(color),
                pattern: None,
                cell: None,
            },
        };
        (!part.found.nothing).then_some(part)
    }

    /// The inks of `part` go to every cell under walk.
    fn cell_inks(&mut self, part: &Part) {
        for frame in &self.frames {
            let Some(key) = frame.cell else { continue };
            let cell = self.cells.entry(key).or_default();
            cell.inks
                .extend(part.found.inks.iter().map(|(name, _)| name.clone()));
            cell.converted |= part.found.converted;
            if let Some(inner) = part.cell {
                cell.links.insert(inner);
            }
        }
    }

    /// The public paint of `part`.
    fn paint_of(&mut self, part: &Part) -> Result<Paint, Error> {
        Ok(Paint {
            inks: self.intern(&part.found.inks)?,
            converted: part.found.converted,
            pattern: part.pattern,
        })
    }

    /// Adds an object; `own` is an entry the object itself holds (an image's `/OC`).
    fn add(
        &mut self,
        kind: Kind,
        parts: [Option<Part>; 2],
        (geometry, stroke): (Geometry, Option<Stroke>),
        bounds: [f64; 4],
        own: Option<u32>,
        clip: Option<&Arc<Clip>>,
    ) -> Result<(), Error> {
        let clip = match clip {
            Some(clip) => self.clip_id(clip)?,
            None => None,
        };
        let node = clip.and_then(|id| self.clips.node(id));
        if node.is_some_and(|node| node.broken) {
            self.infinite();
            return Ok(());
        }
        let bounds = match (node, kind) {
            // D13: the clip region, within the shading's `/BBox` when present.
            (Some(node), Kind::Shading) if bounds == self.media => node.bounds,
            (Some(node), _) => meet(bounds, node.bounds),
            (None, _) => bounds,
        };
        let index = self.objects.len();
        let limit = self.options.limits.objects;
        if index >= limit as usize {
            return Err(Error::Limit {
                what: String::from("objects of the page"),
                need: index as u64 + 1,
                limit: u64::from(limit),
            });
        }
        let mut held: Vec<(usize, u32)> = self
            .frames
            .iter()
            .flat_map(|frame| frame.held.iter().copied())
            .collect();
        if let Some(own) = own {
            held.push((self.oc.depth(), own));
        }
        let (oc, visible) = self.oc.list(&held)?;
        self.count(0)?;
        let separation = [0, 1].map(|at| {
            parts
                .get(at)
                .and_then(Option::as_ref)
                .is_some_and(|part| part.found.separation)
        });
        let [fill_part, stroke_part] = parts;
        let fill = match &fill_part {
            Some(part) => Some(self.paint_of(part)?),
            None => None,
        };
        let stroke_paint = match &stroke_part {
            Some(part) => Some(self.paint_of(part)?),
            None => None,
        };
        for (at, part) in [&fill_part, &stroke_part].into_iter().enumerate() {
            if let Some(key) = part.as_ref().and_then(|part| part.cell) {
                self.pending.push((index, at, key));
            }
        }
        let marked = match &mut self.marks {
            Some(marks) => marks.current()?,
            None => None,
        };
        let in_glyph = self.frames.iter().any(|frame| frame.glyph);
        let fixed = self.frames.last().is_some_and(|frame| frame.fixed);
        let index32 = u32::try_from(index).unwrap_or(u32::MAX);
        self.objects.push(Object {
            index: index32,
            kind,
            fill,
            stroke: stroke_paint,
            oc,
            visible,
            in_glyph,
            bounds,
            marked,
        });
        self.stored.push(Stored {
            geometry,
            stroke,
            clip,
            separation,
        });
        if fixed {
            self.fixed.push(index);
        }
        let group = self.frames.last().map_or(0, |frame| frame.group);
        if let Some(follow) = self.follow.as_deref_mut() {
            follow.looks.push(follow::Look {
                group,
                ..follow.next
            });
        }
        Ok(())
    }

    /// A drawing of the page; for the follower, the look of its object and the outcome of a text
    /// paint.
    fn paint(&mut self, paint: &Painted<'_>) -> Result<(), Error> {
        let Some(follow) = self.follow.as_deref_mut() else {
            return self.paint_one(paint);
        };
        follow.next = follow.look(paint.state, &paint.kind);
        follow.nothing = false;
        let text = matches!(paint.kind, PaintKind::Text { .. });
        let before = self.objects.len();
        let done = self.paint_one(paint);
        let added = self.objects.len() > before;
        if text && let Some(follow) = self.follow.as_deref_mut() {
            follow.outcomes.push(if added {
                Outcome::Object(u32::try_from(before).unwrap_or(u32::MAX))
            } else if follow.nothing {
                Outcome::Nothing
            } else {
                Outcome::NotJudged
            });
        }
        done
    }

    fn paint_one(&mut self, paint: &Painted<'_>) -> Result<(), Error> {
        let state = paint.state;
        if let Some(frame) = self.frame() {
            frame.clip = Some(Arc::clone(&state.clip));
        }
        if !paint.visible {
            return Ok(());
        }
        let ctm = state.ctm.exact;
        let in_cell = self.in_cell();
        match &paint.kind {
            PaintKind::Path {
                path, fill, stroke, ..
            } => {
                let fill_part = fill.and_then(|_| self.part(&state.fill));
                let stroke_part = stroke.then(|| self.part(&state.stroke)).flatten();
                if in_cell {
                    for part in [&fill_part, &stroke_part].into_iter().flatten() {
                        self.cell_inks(part);
                    }
                    return Ok(());
                }
                if fill_part.is_none() && stroke_part.is_none() {
                    // D20: an `n` paints nothing.
                    return Ok(());
                }
                let user = segments(&path.segments);
                let page = transform(&user, &ctm);
                if !finite(&page) {
                    self.infinite();
                    return Ok(());
                }
                let mut bounds = control_box(&page).unwrap_or(EMPTY);
                let mut points = point_count(&page);
                let stroke = match stroke_part {
                    Some(_) => {
                        let line = line_state(&state.line);
                        let grow = reach(&line, &ctm);
                        if !grow.is_finite() {
                            // A CTM whose singular value overflows.
                            self.infinite();
                            return Ok(());
                        }
                        bounds = grow_box(bounds, grow);
                        points = points.saturating_add(point_count(&user));
                        Some(Stroke {
                            user: Arc::from(user),
                            ctm,
                            line,
                        })
                    }
                    None => None,
                };
                self.count(points)?;
                let geometry = Geometry::Path {
                    segs: Arc::from(page),
                    fill: fill_part.as_ref().and(*fill),
                };
                self.add(
                    Kind::Path,
                    [fill_part, stroke_part],
                    (geometry, stroke),
                    bounds,
                    None,
                    Some(&state.clip),
                )
            }
            PaintKind::Text { font, glyphs } => {
                self.cid_codes(font, glyphs)?;
                if font.kind == FontKind::Type3 || glyphs.is_empty() {
                    // D11: the glyph procedures' paints are the objects.
                    return Ok(());
                }
                let mode = state.text.render;
                let fill_part = matches!(mode, 0 | 2 | 4 | 6)
                    .then(|| self.part(&state.fill))
                    .flatten();
                let stroke_part = matches!(mode, 1 | 2 | 5 | 6)
                    .then(|| self.part(&state.stroke))
                    .flatten();
                if in_cell {
                    for part in [&fill_part, &stroke_part].into_iter().flatten() {
                        self.cell_inks(part);
                    }
                    return Ok(());
                }
                if fill_part.is_none() && stroke_part.is_none() {
                    if let Some(follow) = self.follow.as_deref_mut() {
                        follow.nothing = true;
                    }
                    return Ok(());
                }
                self.text(font, glyphs, fill_part, stroke_part, state)
            }
            PaintKind::Image(image) => {
                let stencil = image.masks.stencil;
                let part = if stencil {
                    self.part(&state.fill)
                } else {
                    let found = match &image.space {
                        Some(space) => inks::of_space(space, None).varying(),
                        None => inks::of_space(&ColorSpace::DeviceRGB, None),
                    };
                    Some(Part {
                        found,
                        pattern: None,
                        cell: None,
                    })
                };
                let Some(part) = part else { return Ok(()) };
                if in_cell {
                    self.cell_inks(&part);
                    return Ok(());
                }
                let own = match &image.dict {
                    Src::Value(value) => match value.key(b"OC") {
                        Some(oc) => {
                            let entry = self.oc.entry(&oc)?;
                            self.count(0)?;
                            entry
                        }
                        None => None,
                    },
                    Src::Inline(_) => None,
                };
                let quad = rect_quad([0.0, 0.0, 1.0, 1.0], &ctm);
                if !quad.iter().flatten().all(|v| v.is_finite()) {
                    self.infinite();
                    return Ok(());
                }
                let kind = if stencil {
                    Kind::ImageMask
                } else {
                    Kind::Image
                };
                self.add(
                    kind,
                    [Some(part), None],
                    (Geometry::Quad(quad), None),
                    quad_box(&quad),
                    own,
                    Some(&state.clip),
                )
            }
            PaintKind::Shading { shading, space } => {
                let part = Part {
                    found: inks::of_space(space, None).varying(),
                    pattern: None,
                    cell: None,
                };
                if in_cell {
                    self.cell_inks(&part);
                    return Ok(());
                }
                let bbox = shading
                    .dict()
                    .and_then(|dict| dict.get(b"BBox"))
                    .and_then(rect_of)
                    .map(|bbox| rect_quad(bbox, &ctm))
                    .filter(|quad| quad.iter().flatten().all(|v| v.is_finite()));
                let bounds = match &bbox {
                    Some(quad) => quad_box(quad),
                    None => self.media,
                };
                self.add(
                    Kind::Shading,
                    [Some(part), None],
                    (Geometry::Shading(bbox), None),
                    bounds,
                    None,
                    Some(&state.clip),
                )
            }
        }
    }

    /// A text show (D11): one object, its glyphs placed by their matrices.
    fn text(
        &mut self,
        font: &Arc<Font>,
        shown: &[ifpdf_content::Glyph],
        fill: Option<Part>,
        stroke: Option<Part>,
        state: &ifpdf_content::GState<'_>,
    ) -> Result<(), Error> {
        let ctm = state.ctm.exact;
        let line = line_state(&state.line);
        let grow = if stroke.is_some() {
            reach(&line, &ctm)
        } else {
            0.0
        };
        if !grow.is_finite() {
            self.infinite();
            return Ok(());
        }
        if self.follow.is_some() {
            // Light text: its clip, parts and look; no glyph, no bounds, out of the index.
            //
            let stroke_data = stroke.is_some().then(|| Stroke {
                user: Arc::from(Vec::new()),
                ctm,
                line,
            });
            let geometry = Geometry::Text {
                glyphs: Vec::new(),
                ctm,
            };
            let clip = Some(&state.clip);
            return self.add(
                Kind::Text,
                [fill, stroke],
                (geometry, stroke_data),
                EMPTY,
                None,
                clip,
            );
        }
        let (glyphs, bounds) = self.placed(font, shown, stroke.is_some())?;
        let bounds = grow_box(bounds, grow);
        self.count(glyphs.len() as u64)?;
        let stroke_data = stroke.is_some().then(|| Stroke {
            user: Arc::from(Vec::new()),
            ctm,
            line,
        });
        self.add(
            Kind::Text,
            [fill, stroke],
            (Geometry::Text { glyphs, ctm }, stroke_data),
            bounds,
            None,
            Some(&state.clip),
        )
    }

    /// The glyphs of `shown` with an outline and a place, and the box of their outlines (with the
    /// lone points when `points`).
    fn placed(
        &mut self,
        font: &Arc<Font>,
        shown: &[ifpdf_content::Glyph],
        points: bool,
    ) -> Result<(Vec<Placed>, [f64; 4]), Error> {
        let mut glyphs = Vec::with_capacity(shown.len());
        let mut bounds = EMPTY;
        for glyph in shown {
            let Some(trm) = glyph.matrix else { continue };
            let Some(outline) = self.glyph(font, glyph.code)? else {
                continue;
            };
            let Some(stored) = self.outlines.get(outline as usize) else {
                continue;
            };
            let matrix = mul(&stored.matrix, &trm.exact);
            if !matrix.iter().all(|v| v.is_finite()) {
                self.infinite();
                continue;
            }
            let own = control_box(&stored.segs);
            let lone = stored.points.iter().filter(|_| points);
            for p in own
                .into_iter()
                .flat_map(|[x0, y0, x1, y1]| [[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
                .chain(lone.copied())
            {
                let [x, y] = apply(&matrix, p);
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x),
                    bounds[3].max(y),
                ];
            }
            glyphs.push(Placed { outline, matrix });
        }
        Ok((glyphs, bounds))
    }

    fn font_key(&mut self, font: &Arc<Font>) -> FontKey {
        match font.object() {
            Some(id) => FontKey::Object(id),
            None => {
                let address = Arc::as_ptr(font).cast::<()>() as usize;
                self.direct
                    .entry(address)
                    .or_insert_with(|| Arc::clone(font));
                FontKey::Direct(address)
            }
        }
    }

    /// As the render: the first code of a page that shows a CID fixes the substitute's glyph.
    fn cid_codes(&mut self, font: &Arc<Font>, shown: &[ifpdf_content::Glyph]) -> Result<(), Error> {
        if font.kind != FontKind::Type0 || self.fonts.program(font).is_err() {
            return Ok(());
        }
        for glyph in shown {
            if let Err(refusal) = self.fonts.cid_code(font, glyph.code, glyph.raw, glyph.len) {
                self.refuse(font, refusal)?;
                break;
            }
        }
        Ok(())
    }

    /// The box `glyphs` mark in the space of [`ifpdf_content::MARK_PPI`], on outlines, its sizes
    /// within [`crate::markup::MARK_ERROR`] of what the render device measures; `Ok(None)`: nothing
    /// is marked. `Err(None)`: no measure here, a font without outlines or a glyph too large.
    pub(crate) fn marks(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[ifpdf_content::Glyph],
    ) -> Result<Option<[f64; 4]>, Option<Error>> {
        let [_, largest] = ifpdf_model::OWN_TEXT_MAP_FONT_SIZES;
        // Two ems at the largest size of own text, the largest glyph the render measures.
        let largest = 2.0 * largest * ifpdf_content::MARK_PPI / 72.0;
        let mut found = EMPTY;
        for glyph in glyphs {
            if self.options.cancel.is_cancelled() {
                return Err(Some(Error::Cancelled));
            }
            let Some(gs) = glyph.gs else {
                return Ok(None);
            };
            let outline = match self.fonts.outline(font, glyph.code) {
                Ok(Some(outline)) => outline,
                Ok(None) => continue,
                Err(refusal) => return Err(reason(refusal).err()),
            };
            let program = outline.matrix;
            let [a, b, c, d, ..] = gs.matrix.map(f64::from);
            let [x, y] = gs.origin.map(|v| v as f64 / 256.0);
            let place = |p: [f64; 2]| {
                let [u, v] = apply(&program, p);
                [u * a + v * c + x, u * b + v * d + y]
            };
            let mut own = EMPTY;
            let mut join = |[x, y]: [f64; 2]| {
                own = [own[0].min(x), own[1].min(y), own[2].max(x), own[3].max(y)];
            };
            let mut current = [0.0; 2];
            for segment in &outline.segments {
                match *segment {
                    ifpdf_font::OutlineSegment::Move(p) => current = place(p),
                    ifpdf_font::OutlineSegment::Line(p) => {
                        join(current);
                        current = place(p);
                        join(current);
                    }
                    ifpdf_font::OutlineSegment::Cubic(p1, p2, p3) => {
                        let (p1, p2, p3) = (place(p1), place(p2), place(p3));
                        for step in 0..=64u32 {
                            let t = f64::from(step) / 64.0;
                            let s = 1.0 - t;
                            let at = |i: usize| -> f64 {
                                let of = |p: [f64; 2]| p.get(i).copied().unwrap_or_default();
                                s * s * s * of(current)
                                    + 3.0 * s * s * t * of(p1)
                                    + 3.0 * s * t * t * of(p2)
                                    + t * t * t * of(p3)
                            };
                            join([at(0), at(1)]);
                        }
                        current = p3;
                    }
                    ifpdf_font::OutlineSegment::Close => {}
                }
            }
            if own == EMPTY {
                continue;
            }
            let side = (own[2] - own[0]).max(own[3] - own[1]);
            if side.is_nan() || side > largest {
                return Err(None);
            }
            found = [
                found[0].min(own[0]),
                found[1].min(own[1]),
                found[2].max(own[2]),
                found[3].max(own[3]),
            ];
        }
        Ok((found != EMPTY).then_some(found))
    }

    /// One `geometry.font` warning per font; a limit is an error of the call.
    fn refuse(&mut self, font: &Arc<Font>, refusal: Refusal) -> Result<(), Error> {
        let why = reason(refusal)?;
        let key = self.font_key(font);
        if self.refused.insert(key) {
            let name = font
                .value
                .key(b"BaseFont")
                .and_then(|value| value.object().and_then(Obj::as_name).map(<[u8]>::to_vec))
                .map(|name| String::from_utf8_lossy(&name).into_owned())
                .unwrap_or_default();
            self.warnings.push(Warning {
                code: "geometry.font",
                text: format!("font /{name}: {why}: its glyphs give no edge"),
                object: font.object(),
                offset: None,
            });
        }
        Ok(())
    }

    /// The outline of `code` in `font`, loaded once (D11, D19); `None`: no outline.
    fn glyph(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<u32>, Error> {
        let key = (self.font_key(font), code);
        if let Some(known) = self.glyphs.get(&key) {
            return Ok(*known);
        }
        if self.options.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let found = match self.fonts.outline(font, code) {
            Ok(Some(outline)) => {
                let segs: Vec<Seg> = outline
                    .segments
                    .iter()
                    .map(|segment| match *segment {
                        ifpdf_font::OutlineSegment::Move(p) => Seg::Move(p),
                        ifpdf_font::OutlineSegment::Line(p) => Seg::Line(p),
                        ifpdf_font::OutlineSegment::Cubic(a, b, c) => Seg::Cubic(a, b, c),
                        ifpdf_font::OutlineSegment::Close => Seg::Close,
                    })
                    .collect();
                self.count(point_count(&segs).saturating_add(outline.points.len() as u64))?;
                let at = u32::try_from(self.outlines.len()).unwrap_or(u32::MAX);
                self.outlines.push(GlyphOutline {
                    segs: Arc::from(segs),
                    points: outline.points,
                    matrix: outline.matrix,
                });
                Some(at)
            }
            Ok(None) => None,
            Err(refusal) => {
                self.refuse(font, refusal)?;
                None
            }
        };
        self.glyphs.insert(key, found);
        Ok(found)
    }

    /// The id of `clip`'s node, its unseen nodes stored first, outermost first (D7); `None`:
    /// no clip.
    fn clip_id(&mut self, clip: &Arc<Clip>) -> Result<Option<u32>, Error> {
        for node in self.clips.unseen(clip) {
            let (shape, own) = match &*node {
                Clip::Page => continue,
                Clip::Path {
                    path, ctm, rule, ..
                } => {
                    let segs = transform(&segments(&path.segments), &ctm.exact);
                    self.count(point_count(&segs))?;
                    if !finite(&segs) {
                        (Shape::Broken, EMPTY)
                    } else if let Some(rect) = rectangle(&segs) {
                        (Shape::Rect(rect), rect)
                    } else {
                        let own = control_box(&segs).unwrap_or(EMPTY);
                        let shape = Shape::Path {
                            segs: Arc::from(segs),
                            rule: *rule,
                        };
                        (shape, own)
                    }
                }
                Clip::Text {
                    glyphs, implicit, ..
                } => {
                    let mut placed = Vec::with_capacity(glyphs.len());
                    let mut own = EMPTY;
                    let mut missing = false;
                    for (font, glyph) in glyphs.iter() {
                        let (found, bounds) =
                            self.placed(font, std::slice::from_ref(glyph), false)?;
                        missing |= found.is_empty();
                        placed.extend(found);
                        own = [
                            own[0].min(bounds[0]),
                            own[1].min(bounds[1]),
                            own[2].max(bounds[2]),
                            own[3].max(bounds[3]),
                        ];
                    }
                    // An implicit node whose glyphs have no outline clips everything away.
                    if *implicit && missing {
                        placed.clear();
                        own = EMPTY;
                    }
                    self.count(placed.len() as u64)?;
                    (Shape::Text(placed), own)
                }
            };
            self.clips.add(node, shape, own);
        }
        Ok(self.clips.known(clip))
    }

    /// A point not finite after the CTM drops its object (D22).
    fn infinite(&mut self) {
        self.infinite = self.infinite.saturating_add(1);
    }

    /// The objects, their stored geometry and the walk's warnings. `fixed`: the run had no usable
    /// media for a `Watermark` with `/FixedPrint` (a run given none places it on the page's
    /// `MediaBox`, ISO 32000-2 Table 193), so the objects inside it are left out, as `ifpdf-text`
    /// leaves out its text.
    pub(crate) fn finish(mut self, fixed: bool) -> Result<Walked, Error> {
        // Coloured tiling patterns: the inks of their cells, nested patterns included.
        let mut resolved: BTreeMap<ObjId, (BTreeSet<Vec<u8>>, bool)> = BTreeMap::new();
        for &(_, _, key) in &self.pending {
            if resolved.contains_key(&key) {
                continue;
            }
            let mut inks = BTreeSet::new();
            let mut converted = false;
            let mut seen = BTreeSet::from([key]);
            let mut next = vec![key];
            while let Some(at) = next.pop() {
                if let Some(cell) = self.cells.get(&at) {
                    inks.extend(cell.inks.iter().cloned());
                    converted |= cell.converted;
                    for link in &cell.links {
                        if seen.insert(*link) {
                            next.push(*link);
                        }
                    }
                }
            }
            resolved.insert(key, (inks, converted));
        }
        for (object, part, key) in std::mem::take(&mut self.pending) {
            let Some((inks, converted)) = resolved.get(&key) else {
                continue;
            };
            let found: Vec<(Vec<u8>, Option<f32>)> =
                inks.iter().map(|name| (name.clone(), None)).collect();
            let list = self.intern(&found)?;
            if let Some(target) = self.objects.get_mut(object) {
                let paint = if part == 0 {
                    target.fill.as_mut()
                } else {
                    target.stroke.as_mut()
                };
                if let Some(paint) = paint {
                    paint.inks = list;
                    paint.converted = *converted;
                }
            }
        }
        debug_assert!(
            self.follow.is_none() || self.frames.len() == 1,
            "the follower's frames are back to the page"
        );
        let mut follow = self.follow.take().map(|follow| follow.into_looks());
        let mut objects = self.objects;
        let mut stored = self.stored;
        if fixed && !self.fixed.is_empty() {
            let drop: BTreeSet<usize> = self.fixed.iter().copied().collect();
            if let Some(follow) = &mut follow {
                renumber(follow, &drop);
            }
            let mut at = 0;
            objects.retain(|_| {
                at += 1;
                !drop.contains(&(at - 1))
            });
            let mut at = 0;
            stored.retain(|_| {
                at += 1;
                !drop.contains(&(at - 1))
            });
            for (index, object) in objects.iter_mut().enumerate() {
                object.index = u32::try_from(index).unwrap_or(u32::MAX);
            }
        }
        let mut warnings = self.oc.warnings;
        warnings.append(&mut self.warnings);
        let marked = match self.marks {
            Some(marks) => {
                let (table, mut found) = marks.finish();
                warnings.append(&mut found);
                table
            }
            None => Vec::new(),
        };
        if self.infinite > 0 {
            warnings.push(Warning {
                code: "geometry.content",
                text: format!(
                    "{} object(s) with a point that is not finite after the CTM: left out",
                    self.infinite
                ),
                object: None,
                offset: None,
            });
        }
        Ok(Walked {
            objects,
            stored,
            clips: self.clips.nodes,
            outlines: self.outlines,
            warnings,
            marked,
            follow,
        })
    }
}

/// The follower's looks and outcomes without the objects `drop`.
fn renumber(follow: &mut follow::Looks, drop: &BTreeSet<usize>) {
    let mut at = 0;
    follow.looks.retain(|_| {
        at += 1;
        !drop.contains(&(at - 1))
    });
    // The dropped objects below each index up to the count of objects, in one pass (no count of
    // the drops per outcome).
    let mut below = Vec::with_capacity(at + 1);
    let mut count = 0usize;
    for index in 0..=at {
        below.push(count);
        if drop.contains(&index) {
            count += 1;
        }
    }
    for outcome in &mut follow.outcomes {
        if let Outcome::Object(index) = *outcome {
            let index = index as usize;
            *outcome = if drop.contains(&index) {
                Outcome::NotJudged
            } else {
                let before = match below.get(index) {
                    Some(before) => *before,
                    None => drop.range(..index).count(),
                };
                Outcome::Object(u32::try_from(index - before).unwrap_or(u32::MAX))
            };
        }
    }
}

/// No box: grows to any point.
pub(crate) const EMPTY: [f64; 4] = [
    f64::INFINITY,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
];

fn grow_box(b: [f64; 4], by: f64) -> [f64; 4] {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

/// A rectangle array, normalised.
fn rect_of(object: &Obj) -> Option<[f64; 4]> {
    let Obj::Array(items) = object else {
        return None;
    };
    let mut values = items.iter().map(|item| match item {
        Obj::Int(v) => Some(*v as f64),
        Obj::Real(v) => Some(v.value()),
        _ => None,
    });
    let (a, b, c, d) = (
        values.next()??,
        values.next()??,
        values.next()??,
        values.next()??,
    );
    Some([a.min(c), b.min(d), a.max(c), b.max(d)])
}

/// Why the font is not read, for its warning; a limit is an error of the call.
pub(crate) fn reason(refusal: Refusal) -> Result<String, Error> {
    Ok(match refusal {
        Refusal::Limit { what, limit } => {
            return Err(Error::Limit {
                what: format!("fonts: {what}"),
                need: limit.saturating_add(1),
                limit,
            });
        }
        Refusal::Pdf(error) if error.kind == ErrorKind::Limit => return Err(Error::Pdf(error)),
        Refusal::Pdf(error) => error.message,
        Refusal::Broken(why) => format!("broken font program ({why})"),
        Refusal::Unmapped(_) => String::from("not embedded and without a substitute"),
        Refusal::GsOnly(why) => why.to_owned(),
        Refusal::CMap(fault) => fault.text,
        Refusal::Later(why) => why.into_owned(),
    })
}

impl Sink for Walk<'_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}

    /// The objects of the page are those the renderer draws.
    fn draws_broken_cmaps(&self) -> bool {
        true
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        if let Some(frame) = self.frame() {
            frame.clip = Some(Arc::clone(&op.state.clip));
        }
        let lookup = self.lookup.take();
        if let Some(marks) = &mut self.marks {
            match op.name {
                b"BMC" | b"BDC" => marks.push(op, lookup.as_ref()),
                b"EMC" => marks.pop(),
                _ => {}
            }
        }
        match op.name {
            b"BMC" => self.oc.push(None),
            b"BDC" => {
                // An entry carries a membership only where the interpreter evaluates one: a
                // `/OC /name` whose `/Properties` search found a dictionary (D3). The interpreter
                // takes the last two operands.
                let entry = match (op.operands, lookup) {
                    ([.., Obj::Name(tag), Obj::Name(name)], Some((searched, Some(found))))
                        if tag.as_bytes() == b"OC" && name.as_bytes() == searched.as_slice() =>
                    {
                        match self.oc.entry(&found).and_then(|entry| {
                            self.count(0)?;
                            Ok(entry)
                        }) {
                            Ok(entry) => entry,
                            Err(error) => return self.stop(error),
                        }
                    }
                    _ => None,
                };
                self.oc.push(entry);
            }
            b"EMC" => self.oc.pop(),
            _ => {}
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Painted<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        match Walk::paint(self, paint) {
            Ok(()) => Flow::Continue,
            Err(error) => self.stop(error),
        }
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        if lookup.category == Category::Properties {
            self.lookup = Some((
                lookup.name.to_vec(),
                lookup.found.map(|(value, _)| value.clone()),
            ));
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        let parent = self.frames.last();
        let mut frame = Frame {
            glyph: parent.is_some_and(|frame| frame.glyph),
            fixed: parent.is_some_and(|frame| frame.fixed),
            clip: parent.and_then(|frame| frame.clip.clone()),
            group: parent.map_or(0, |frame| frame.group),
            ..Frame::default()
        };
        let depth = self.oc.depth();
        let mut flow = Flow::Continue;
        let mut form = None;
        match scope {
            Scope::Page { group } => {
                if let Some(follow) = self.follow.as_deref_mut() {
                    follow.page(*group);
                }
                return Flow::Continue;
            }
            Scope::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => {
                flow = Flow::Skip;
                if self.follow.is_some() {
                    let clip = match self.clip_id(clip) {
                        Ok(clip) => clip,
                        Err(error) => return self.stop(error),
                    };
                    if let Some(follow) = self.follow.as_deref_mut() {
                        follow.mask(mask, (matrix, bbox), clip, *group);
                    }
                }
            }
            Scope::Glyph { .. } => frame.glyph = true,
            Scope::Pattern { pattern, .. } => {
                let uncoloured = pattern
                    .dict()
                    .and_then(|dict| dict.get(b"PaintType"))
                    .and_then(Obj::as_int)
                    == Some(2);
                let key = pattern_key(pattern);
                if uncoloured || self.cells.contains_key(&key) {
                    flow = Flow::Skip;
                } else {
                    self.cells.insert(key, CellInks::default());
                    frame.cell = Some(key);
                }
            }
            Scope::Form {
                form: value,
                matrix,
                bbox,
                group,
                caller,
            } => {
                if let (Some(follow), Some(group)) = (self.follow.as_deref_mut(), group) {
                    match follow.form(frame.group, caller, group) {
                        Ok(at) => frame.group = at,
                        Err(error) => return self.stop(error),
                    }
                }
                if let Some(oc) = value.key(b"OC") {
                    match self.oc.entry(&oc) {
                        Ok(Some(entry)) => frame.held.push((depth, entry)),
                        Ok(None) => {}
                        Err(error) => return self.stop(error),
                    }
                }
                let quad = rect_quad(
                    [bbox.left, bbox.bottom, bbox.right, bbox.top],
                    &matrix.exact,
                );
                form = Some(quad);
            }
            Scope::Annotation { annotation, .. } => {
                if let Some(follow) = self.follow.as_deref_mut() {
                    match follow.annotation(frame.group, annotation) {
                        Ok(at) => frame.group = at,
                        Err(error) => return self.stop(error),
                    }
                }
                frame.fixed |= annotation.pending().fixed_print;
                let mut values = Vec::new();
                if let Some(oc) = annotation.value.key(b"OC") {
                    values.push(oc);
                }
                if let ifpdf_model::Appearance::Stream(stream) = annotation.appearance()
                    && let Some(oc) = stream.key(b"OC")
                {
                    values.push(oc);
                }
                for oc in values {
                    match self.oc.entry(&oc) {
                        Ok(Some(entry)) => frame.held.push((depth, entry)),
                        Ok(None) => {}
                        Err(error) => return self.stop(error),
                    }
                }
            }
        }
        if let Err(error) = self.count(0) {
            return self.stop(error);
        }
        let in_cell = self.in_cell() || frame.cell.is_some();
        // The clip at the `Do`: the caller's.
        let caller = frame.clip.clone();
        self.frames.push(frame);
        if let Some(quad) = form
            && !in_cell
            && flow == Flow::Continue
        {
            if !quad.iter().flatten().all(|v| v.is_finite()) {
                self.infinite();
            } else if let Err(error) = self.add(
                Kind::Form,
                [None, None],
                (Geometry::Quad(quad), None),
                quad_box(&quad),
                None,
                caller.as_ref(),
            ) {
                return self.stop(error);
            }
        }
        flow
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if !matches!(scope, Scope::Page { .. }) && self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    /// As the render answers; a refusal leaves the place unknown.
    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        match self.fonts.metrics(font, code) {
            Ok(metrics) => Some(metrics.advance),
            Err(Refusal::Pdf(_)) if hidden => None,
            Err(refusal) => {
                if let Err(error) = reason(refusal) {
                    self.error.get_or_insert(error);
                }
                None
            }
        }
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let program = self.fonts.program(font).ok()?;
        match program.format {
            ifpdf_font::Format::Type1 | ifpdf_font::Format::Cff if !program.cid => {
                Some([program.matrix[0] as f32, program.matrix[1] as f32])
            }
            _ => None,
        }
    }

    fn substitute_type1(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let program = self.fonts.program(font).ok()?;
        (matches!(program.format, ifpdf_font::Format::Type1)
            && !program.cid
            && program.substitute.is_some()
            && program.unread.is_none())
        .then(|| [program.matrix[0] as f32, program.matrix[1] as f32])
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.fonts.cid_matrix(font, code).ok().flatten()
    }

    /// One execution per cell.
    fn tiles(&mut self, _tiling: &ifpdf_content::Tiling<'_>) -> Option<usize> {
        None
    }
}
