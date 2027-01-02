//! The sink of the page interpreter (D1–D5, D14–D16, D19): one object per paint, its inks, its
//! optional content and its geometry.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ifpdf_content::{
    Clip, Dash, Flow, Font, FontKind, Lookup, Operator, Paint as Painted, PaintKind, Scope,
    Segment, Sink, Src,
};
use ifpdf_font::{Fonts, Refusal};
use ifpdf_model::{Category, Document, ErrorKind, Layers, ObjId, Object as Obj, Value, Warning};

use crate::clip::{Clips, Node, Shape, meet, rectangle};
use crate::follow::{self, Outcome};
use crate::marked::Marks;
use crate::oc::Oc;
use crate::paints::{Colour, Keep, Paints, Part, Union, pattern_key};
use crate::store::{
    Geometry, GlyphOutline, LineState, Placed, Seg, Stored, Stroke, apply, control_box, finite,
    mul, point_count, quad_box, reach, rect_quad, transform,
};
use crate::{Error, Kind, Object, Options, Paint};

/// A region under execution.
#[derive(Debug, Default)]
struct Frame {
    /// The innermost cell of a tiling pattern around, walked for its inks: its key.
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
    /// The depth of the marked-content stack at the frame's entry.
    depth: usize,
    /// In a `d1` glyph, inherited by the frames inside as the interpreter does.
    d1: bool,
}

/// What a walk gives.
pub(crate) struct Walked {
    pub(crate) objects: Vec<Object>,
    pub(crate) stored: Vec<Stored>,
    pub(crate) clips: Vec<Node>,
    pub(crate) outlines: Vec<GlyphOutline>,
    pub(crate) warnings: Vec<Warning>,
    /// The distinct marked-content levels; empty with `Options::marked` off.
    pub(crate) marked: Vec<crate::Marked>,
    /// The plain colours of the paints; empty with [`Walk::extent`] off.
    pub(crate) colours: Vec<Colour>,
    /// The follower's looks and outcomes; `None` for [`crate::PageGeometry::new`].
    pub(crate) follow: Option<follow::Looks>,
}

/// A font of the walk: its object, or the address of a direct dictionary the walk holds.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum FontKey {
    Object(ObjId),
    Direct(usize),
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
    paints: Paints,
    /// The parts painted by a coloured tiling pattern: object, part (0 fill, 1 stroke), key.
    pending: Vec<(usize, usize, ObjId)>,
    /// The objects inside a `Watermark` with `/FixedPrint`.
    fixed: Vec<usize>,
    points: u64,
    /// The dashes of [`LONG_DASH`] numbers or more some stroke holds, by address, held so that
    /// their addresses stay theirs: each is counted once.
    dashes: HashMap<usize, Arc<Dash>>,
    /// The inks, the links and the records themselves that the unions of the pattern cells read.
    visits: u64,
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
    /// The walk of [`crate::PageGeometry::for_extent`]: it keeps the plain colours.
    pub(crate) extent: bool,
    /// The plain colours of the paints under `extent`, and the indices of the paint whose object
    /// comes next.
    colours: Vec<Colour>,
    tones: [Option<u32>; 2],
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

/// The numbers of a dash from which on it counts in `Limits::points`: one point for each eight,
/// the bytes of a point's segment.
const LONG_DASH: usize = 8;

fn line_state(line: &ifpdf_content::Line) -> LineState {
    LineState {
        width: line.width,
        cap: line.cap,
        join: line.join,
        miter: line.miter,
        dash: Arc::clone(&line.dash),
    }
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
            paints: Paints::default(),
            pending: Vec::new(),
            fixed: Vec::new(),
            points: 0,
            dashes: HashMap::new(),
            visits: 0,
            infinite: 0,
            media,
            clips: Clips::default(),
            outlines: Vec::new(),
            glyphs: HashMap::new(),
            direct: HashMap::new(),
            refused: BTreeSet::new(),
            extent: false,
            colours: Vec::new(),
            tones: [None; 2],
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
        self.within("points of the prepared page", total)
    }

    /// The dash of a stroke about to be stored: a long one counts by its length, once for each
    /// array (a `d` makes a new one at each run).
    fn dash(&mut self, dash: &Arc<Dash>) -> Result<(), Error> {
        let numbers = dash.array.len();
        let address = Arc::as_ptr(dash) as usize;
        if numbers < LONG_DASH || self.dashes.contains_key(&address) {
            return Ok(());
        }
        self.count((numbers / LONG_DASH) as u64)?;
        self.dashes.insert(address, Arc::clone(dash));
        Ok(())
    }

    /// The error of `what` past `Limits::points`.
    fn within(&self, what: &str, need: u64) -> Result<(), Error> {
        let limit = self.options.limits.points;
        if need > limit {
            return Err(Error::Limit {
                what: what.to_string(),
                need,
                limit,
            });
        }
        Ok(())
    }

    fn cell(&self) -> Option<ObjId> {
        self.frames.last().and_then(|frame| frame.cell)
    }

    fn frame(&mut self) -> Option<&mut Frame> {
        self.frames.last_mut()
    }

    /// The paints and the charge of what they keep: an interned list counts its inks and, as each
    /// holds a copy, the bytes of their names. The rest holds nothing by the length of a name.
    /// What a union reads has a count of its own: nested cells are read again for each pattern.
    fn with_paints<T>(
        &mut self,
        of: impl FnOnce(&mut Paints, &mut dyn FnMut(Keep) -> Result<(), Error>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut paints = std::mem::take(&mut self.paints);
        let done = of(&mut paints, &mut |keep| match keep {
            Keep::List { inks, names } => self.count(inks.saturating_add(names)),
            Keep::Visit { inks, links, .. } => {
                let read = inks.saturating_add(links).saturating_add(1);
                self.visits = self.visits.saturating_add(read);
                self.within(
                    "inks and links of the pattern cells of the page",
                    self.visits,
                )
            }
            Keep::Ink { .. } | Keep::Link | Keep::Read { .. } => Ok(()),
        });
        self.paints = paints;
        done
    }

    /// The public paint of `part`.
    fn paint_of(&mut self, part: &Part) -> Result<Paint, Error> {
        self.with_paints(|paints, keep| paints.paint(part, keep))
    }

    /// Keeps the plain colours of the parts of the paint about to be added, under
    /// `extent`. A colour is compared with the last one kept alone: a search of the list
    /// would be quadratic on a page of many colours.
    fn tone(&mut self, parts: [bool; 2], state: &ifpdf_content::GState<'_>) -> Result<(), Error> {
        self.tones = [None; 2];
        if !self.extent {
            return Ok(());
        }
        let colors = [&state.fill, &state.stroke];
        let mut tones = [None; 2];
        for ((tone, painted), color) in tones.iter_mut().zip(parts).zip(colors) {
            if !painted {
                continue;
            }
            if !self.colours.last().is_some_and(|last| last.is(color)) {
                let Some(colour) = Colour::of(color) else {
                    continue;
                };
                self.count(colour.components().len() as u64)?;
                self.colours.push(colour);
            }
            *tone = u32::try_from(self.colours.len() - 1).ok();
        }
        self.tones = tones;
        Ok(())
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
        let tones = std::mem::take(&mut self.tones);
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
            (Some(node), _) if stroke.is_some() => meet_beside(bounds, node.bounds),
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
                .is_some_and(Part::separation)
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
            if let Some(key) = part.as_ref().and_then(Part::cell) {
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
            tones,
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
        if let Some(cell) = self.cell() {
            // Its inks alone, for the paints of the pattern.
            if let PaintKind::Text { font, glyphs } = &paint.kind {
                self.cid_codes(font, glyphs)?;
            }
            self.with_paints(|paints, keep| paints.paint_in(cell, paint, keep))?;
            return Ok(());
        }
        let ctm = state.ctm.exact;
        match &paint.kind {
            PaintKind::Path { path, fill, .. } => {
                let [fill_part, stroke_part] = Part::of_paint(paint);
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
                        self.dash(&line.dash)?;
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
                self.tone([fill_part.is_some(), stroke_part.is_some()], state)?;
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
                let [fill_part, stroke_part] = Part::of_paint(paint);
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
                let [part, _] = Part::of_paint(paint);
                let Some(part) = part else { return Ok(()) };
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
            PaintKind::Shading { shading, .. } => {
                let [Some(part), _] = Part::of_paint(paint) else {
                    return Ok(());
                };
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
        if stroke.is_some() {
            self.dash(&line.dash)?;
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
        // Text under a matrix without an inverse is not on the page: its object stays, so the
        // numbers of the others do, with no glyph.
        let glyph = |glyph: &ifpdf_content::Glyph| glyph.matrix.is_some_and(|m| m.singular());
        let flat = state.text.matrix.singular() || state.ctm.singular() || shown.iter().any(glyph);
        let shown = if flat { &[] } else { shown };
        let (glyphs, bounds) = self.placed(font, shown, stroke.is_some())?;
        let bounds = grow_box(bounds, grow);
        self.count(glyphs.len() as u64)?;
        let stroke_data = stroke.is_some().then(|| Stroke {
            user: Arc::from(Vec::new()),
            ctm,
            line,
        });
        self.tone([fill.is_some(), stroke.is_some()], state)?;
        self.add(
            Kind::Text,
            [fill, stroke],
            (Geometry::Text { glyphs, ctm }, stroke_data),
            bounds,
            None,
            Some(&state.clip),
        )
    }

    /// The glyphs of `shown` with an outline and a place, and the box of their outlines' boxes (with
    /// that of the lone points when `points`).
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
            let own = stored.placed(&matrix, points);
            bounds = [
                bounds[0].min(own[0]),
                bounds[1].min(own[1]),
                bounds[2].max(own[2]),
                bounds[3].max(own[3]),
            ];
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
    /// is marked. `Err(None)`: no measure here, a font without outlines or a box that is not finite.
    pub(crate) fn marks(
        &mut self,
        font: &Arc<Font>,
        glyphs: &[ifpdf_content::Glyph],
    ) -> Result<Option<[f64; 4]>, Option<Error>> {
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
            if !(own[2] - own[0]).is_finite() || !(own[3] - own[1]).is_finite() {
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
                self.outlines
                    .push(GlyphOutline::new(segs, &outline.points, outline.matrix));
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
        let mut resolved: BTreeMap<ObjId, Union> = BTreeMap::new();
        for (object, part, key) in std::mem::take(&mut self.pending) {
            let (list, converted) = match resolved.get(&key) {
                Some(found) => found.clone(),
                None => {
                    let found = self.with_paints(|paints, keep| paints.union(key, keep))?;
                    let found = found.unwrap_or_default();
                    resolved.insert(key, found.clone());
                    found
                }
            };
            if let Some(target) = self.objects.get_mut(object) {
                let paint = if part == 0 {
                    target.fill.as_mut()
                } else {
                    target.stroke.as_mut()
                };
                if let Some(paint) = paint {
                    paint.inks = list;
                    paint.converted = converted;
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
            colours: self.colours,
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
            // The interpreter sends it only from a glyph procedure.
            b"d1" => {
                if let Some(frame) = self.frame() {
                    frame.d1 = true;
                }
            }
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
        let depth = self.oc.depth();
        let parent = self.frames.last();
        let mut frame = Frame {
            glyph: parent.is_some_and(|frame| frame.glyph),
            fixed: parent.is_some_and(|frame| frame.fixed),
            clip: parent.and_then(|frame| frame.clip.clone()),
            cell: parent.and_then(|frame| frame.cell),
            group: parent.map_or(0, |frame| frame.group),
            d1: parent.is_some_and(|frame| frame.d1),
            depth,
            ..Frame::default()
        };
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
                    if let Some(follow) = self.follow.as_deref_mut()
                        && let Err(error) = follow.mask(mask, (matrix, bbox), clip, *group)
                    {
                        return self.stop(error);
                    }
                }
            }
            // Glyphs of these modes shall not be rendered (ISO 32000-2, 9.3.6); the renderer
            // skips them too.
            Scope::Glyph { render: 3 | 7, .. } => flow = Flow::Skip,
            Scope::Glyph { .. } => frame.glyph = true,
            Scope::Pattern { pattern, .. } => {
                let uncoloured = pattern
                    .dict()
                    .and_then(|dict| dict.get(b"PaintType"))
                    .and_then(Obj::as_int)
                    == Some(2);
                let key = pattern_key(pattern);
                if uncoloured || !self.paints.enter(key, frame.cell) {
                    flow = Flow::Skip;
                } else {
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
        let in_cell = frame.cell.is_some();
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
        if matches!(scope, Scope::Page { .. }) || self.frames.len() <= 1 {
            return;
        }
        let Some(frame) = self.frames.pop() else {
            return;
        };
        // What a pattern cell or a `d1` glyph leaves open ends with its stream (ISO 32000-2,
        // 14.6.1), as the content run ends it; a form and a `d0` glyph keep it open. A level of
        // the caller that an `EMC` inside closed stays closed.
        let ends = match scope {
            Scope::Pattern { .. } => true,
            Scope::Glyph { .. } => frame.d1,
            _ => false,
        };
        while ends && self.oc.depth() > frame.depth {
            self.oc.pop();
            if let Some(marks) = &mut self.marks {
                marks.pop();
            }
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

    /// The box own text is placed by; `None` for a font without a measure here.
    fn marked(&mut self, font: &Arc<Font>, glyphs: &[ifpdf_content::Glyph]) -> Option<[f64; 4]> {
        match self.marks(font, glyphs) {
            Ok(found) => found,
            Err(error) => {
                if let Some(error) = error {
                    self.error.get_or_insert(error);
                }
                None
            }
        }
    }

    /// One execution per cell.
    fn tiles(&mut self, _tiling: &ifpdf_content::Tiling<'_>) -> Option<usize> {
        None
    }
}

/// The box of a stroked object within that of its clip. A line along a side of the clip may lie
/// beside it by the rounding of its numbers, which are in single precision: boxes that miss each
/// other by no more on an axis meet on the clip's side there.
fn meet_beside(own: [f64; 4], clip: [f64; 4]) -> [f64; 4] {
    let finite = own.iter().chain(&clip).filter(|v| v.is_finite());
    let far = finite.fold(0.0, |far: f64, v| far.max(v.abs()));
    let least = far / f64::from(1u32 << 21);
    let axis = |own: [f64; 2], clip: [f64; 2]| {
        if own[0] > own[1] || clip[0] > clip[1] {
            None
        } else if own[0] > clip[1] && own[0] - clip[1] <= least {
            Some(clip[1])
        } else if clip[0] > own[1] && clip[0] - own[1] <= least {
            Some(clip[0])
        } else {
            None
        }
    };
    let mut b = meet(own, clip);
    if let Some(side) = axis([own[0], own[2]], [clip[0], clip[2]]) {
        (b[0], b[2]) = (side, side);
    }
    if let Some(side) = axis([own[1], own[3]], [clip[1], clip[3]]) {
        (b[1], b[3]) = (side, side);
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::seen;
    use crate::{PageGeometry, Query, Region, StrokeAs};

    /// The box of an outline is made once for its glyphs, and a query of a region that holds one
    /// of them transforms that one alone.
    #[test]
    fn the_box_of_an_outline_is_made_once() {
        let text = "A".repeat(1_000);
        let content = format!("1 j BT 2 Tr /F 12 Tf 10 10 Td ({text}) Tj ET");
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9000 200] /Contents 4 0 R \
               /Resources << /Font << /F 5 0 R >> >> >>"
                .to_vec(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            )
            .into_bytes(),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        ];
        let doc = Document::open(
            ifpdf_model::Bytes::from(ifpdf_cos::testing::document(&objects)),
            &ifpdf_model::Limits::default(),
        )
        .expect("a document");
        let page = doc.page(1).expect("page 1").expect("page");
        seen::take();
        let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
        let (boxed, moved) = seen::take();
        let [outline] = geometry.outlines.as_slice() else {
            panic!("one outline");
        };
        let points = point_count(&outline.segs);
        println!("{points} points: {boxed} read by boxes, {moved} transformed");
        assert!(
            points > 0 && boxed + moved <= 4 * points,
            "{boxed}, {moved}"
        );
        // The first glyph's middle.
        let mut query = Query {
            region: Region::Rect([12.0, 12.0, 14.0, 14.0]),
            ..Query::default()
        };
        for (fill, strokes) in [
            (true, StrokeAs::Path),
            (false, StrokeAs::Path),
            (false, StrokeAs::Outline),
        ] {
            query.strokes = strokes;
            query.parts.fill = fill;
            query.parts.stroke = !fill;
            seen::take();
            let mut hits = 0;
            geometry
                .edges(&query, &mut |_| {
                    hits += 1;
                    crate::Flow::Continue
                })
                .expect("edges");
            let (_, moved) = seen::take();
            println!("fill {fill}, {strokes:?}: {hits} hits, {moved} points transformed");
            assert!(hits == 1 && moved <= 4 * points, "{hits} hits, {moved}");
        }
    }
}
