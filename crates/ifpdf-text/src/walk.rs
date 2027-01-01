//! The sink of the page interpreter: one run per executed show, at its place.
use std::collections::HashMap;
use std::sync::Arc;

use ifpdf_content::{
    Flow, Font, FontKind, Glyph as Shown, Lookup, Operator, Paint, PaintKind, Pos, Scope, Sink,
};
use ifpdf_font::{Fonts, Refusal};
use ifpdf_geometry::paints::pattern_key;
use ifpdf_model::{Document, ErrorKind, ObjId, Object, Value};

use crate::inks::{self, Inks, Painting};
use crate::place::{Node, Step};
use crate::shape::{Shape, extent, then};
use crate::{Error, Glyph, Limits, Place, Run, Tiling, limit_error};

/// A glyph of the show under way.
#[derive(Clone, Copy, PartialEq)]
struct Seen {
    code: u32,
    raw: u64,
    len: u8,
    origin: Option<[f64; 2]>,
}

impl Seen {
    fn new(glyph: &Shown) -> Seen {
        let origin = glyph.matrix.map(|matrix| {
            let [_, _, _, _, x, y] = matrix.exact;
            [x, y]
        });
        Seen {
            code: glyph.code,
            raw: glyph.raw,
            len: glyph.len,
            origin,
        }
    }
}

/// The painted batches of a show, until its operator event.
struct Show {
    font: Arc<Font>,
    glyphs: Vec<Seen>,
    /// The last batch was filled (`Tr` 0 of a show of mode 2 or 6 with a tiling pattern): its
    /// length. The stroke paints the same glyphs once more.
    filled: usize,
    /// The ordinals of its text paints, the repeated stroke's included; kept only under
    /// `Options::shown`.
    batches: Vec<u64>,
}

/// A region under execution.
#[derive(Default)]
struct Frame {
    /// `None`: the page itself.
    step: Option<Step>,
    /// Made with the first run inside, with those of the regions around.
    node: Option<Arc<Node>>,
    /// The last operator or paint event: it names the operator that causes the next `enter`.
    last: Option<Pos>,
    /// The last show and the number of shows at its position.
    shows: Option<(Pos, u32)>,
    /// The last operator that ran a cell and the number of its cells, the skipped ones included.
    cells: Option<(Option<Pos>, u32, u32)>,
    /// The last annotation and the number of its pieces.
    pieces: Option<(usize, u32)>,
    show: Option<Show>,
    pattern: Option<Tiling>,
    /// The innermost pattern cell around, by [`Inks::cell`].
    cell: Option<usize>,
    /// The place of that cell among the frames, which is that of the interpreter: 0 is the page.
    depth: usize,
    /// The coloured cell whose record the paints go to: the innermost one, none in an uncoloured
    /// cell. The cells around it have a link to it: a cell runs for a paint, and the paint is
    /// visible where one inside the cell is.
    record: Option<ObjId>,
    /// The fill and the stroke of the last paint event with a tiling pattern.
    painted: Option<Box<[Option<Painting>; 2]>>,
    /// Inside a `Watermark` with `/FixedPrint`.
    fixed: bool,
    /// The form or the pattern of this frame.
    stream: Option<ObjId>,
    /// The number of the chain of streams from the page to this one, once asked for
    /// ([`Walk::chain`]).
    chain: Option<u32>,
}

impl Frame {
    /// The shows before the next one at `at`.
    fn before(&self, at: Option<Pos>) -> u32 {
        self.shows
            .filter(|(pos, _)| Some(*pos) == at)
            .map_or(0, |(_, count)| count)
    }
}

/// A font of the list while the page runs.
pub(crate) struct Used {
    pub(crate) font: Arc<Font>,
    /// The first reason the font gave for not drawing.
    pub(crate) broken: Option<String>,
    /// Its program opened.
    pub(crate) readable: bool,
    pub(crate) substitute: Option<&'static str>,
}

/// The Unicode of a code and its characters beyond the first.
type Stated = (Box<str>, usize);

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum FontKey {
    Object(ObjId),
    /// A direct dictionary: the address, held by [`Used::font`].
    Direct(usize),
}

/// What an entry of a hash table takes, in its own sizes: a full table, 7/8 of its places, doubles,
/// and the old and the new one are held together then.
const HASHED: usize = 4;
/// The same for an element of a list.
const LISTED: usize = 3;
/// The bytes of a chain in [`Walk::chains`].
const CHAIN: usize = HASHED * size_of::<((u32, ObjId), u32)>();
/// The bytes one more run of a cell keeps in [`Walk::painted_by`], [`Walk::borrowed`] and [`Inks`].
const RERUN: usize =
    HASHED * size_of::<((usize, u32), usize)>() + LISTED * (size_of::<bool>() + inks::CELL);

pub(crate) struct Walk<'d, 'l> {
    pub(crate) fonts: Fonts<'d, 'l>,
    pub(crate) runs: Vec<Run>,
    /// The runs inside a `Watermark` with `/FixedPrint`, ascending.
    pub(crate) fixed: Vec<usize>,
    pub(crate) used: Vec<Used>,
    pub(crate) error: Option<Error>,
    pub(crate) inks: Inks,
    known: HashMap<FontKey, usize>,
    /// The box of a glyph by font, code and slant ([`Shape::upright`]).
    boxes: HashMap<(usize, u32, u64), Option<[f64; 4]>>,
    /// The Unicode of a code, by font, glyph choice, code and its length: `None` where the file
    /// states none.
    texts: HashMap<(usize, u32, u64, u8), Option<Stated>>,
    /// The program widths by the address of the font, which [`Fonts`] holds, and the code.
    widths: HashMap<(usize, u32), Option<f64>>,
    frames: Vec<Frame>,
    /// The pattern cells that ran: the object, the matrix, inside a `/FixedPrint`; the index of
    /// their first run in [`Inks`].
    cells: HashMap<(ObjId, [u64; 6], bool), usize>,
    /// All their runs, by the first one and the chain of the streams that paint the cell. A cell that
    /// takes a name from these streams shows other text under another chain and runs once for each.
    ///
    painted_by: HashMap<(usize, u32), usize>,
    /// By the index of the run: it asked for a name that neither the cell nor the page has.
    borrowed: Vec<bool>,
    /// The chains of streams that painted a cell: the chain of the caller and the stream.
    chains: HashMap<(u32, ObjId), u32>,
    /// The bytes of the chains and of the runs of cells after the first ones, against
    /// `Limits::content.held`: forms that call each other twice give a short file 2^24 of them.
    held: usize,
    /// The cell that may be entered next: its steps, uncoloured, of a stroke.
    tiling: Option<(Tiling, bool, bool)>,
    /// The text paints the interpreter sent, hidden and empty ones included.
    pub(crate) text_paints: u64,
    /// Keep the ordinals of the batches of each run: `Options::shown`.
    pub(crate) ordinals: bool,
    /// The ordinals of each run's text paints, by run; empty with `ordinals` off.
    pub(crate) batches: Vec<Vec<u64>>,
    glyphs: u64,
    limits: Limits,
    rotate: u16,
    user_unit: f64,
}

impl<'d, 'l> Walk<'d, 'l> {
    /// The number of the chain of streams from the page (0) to the last frame. A new one gets a number
    /// where `add` asks, for a cell that runs: so what is kept is bounded by the runs of cells, not by
    /// the forms a page enters.
    fn chain(&mut self, add: bool) -> Option<u32> {
        let known = self.frames.iter().rposition(|frame| frame.chain.is_some());
        let mut chain = known
            .and_then(|at| self.frames.get(at))
            .and_then(|frame| frame.chain)
            .unwrap_or(0);
        for frame in self.frames.iter_mut().skip(known.map_or(0, |at| at + 1)) {
            if let Some(stream) = frame.stream {
                let next = u32::try_from(self.chains.len() + 1).unwrap_or(u32::MAX);
                chain = match add {
                    true => *self.chains.entry((chain, stream)).or_insert(next),
                    false => *self.chains.get(&(chain, stream))?,
                };
            }
            frame.chain = Some(chain);
        }
        Some(chain)
    }

    /// Marks the open cells that the name of `lookup` passed over: it was found in a stream around
    /// them that is not the page, or nowhere. An uncoloured cell and one around another count too.
    fn pass_over(&mut self, lookup: &Lookup<'_>) {
        let found = match lookup.found {
            // The page's own resources come before those of the calling streams.
            Some(_) if lookup.frame == 0 => return,
            Some(_) => lookup.frame,
            // These three are looked up in one dictionary, never in the calling streams.
            None if matches!(lookup.name, b"DefaultGray" | b"DefaultRGB" | b"DefaultCMYK") => {
                return;
            }
            None => 0,
        };
        let mut frame = self.frames.last();
        while let Some(inner) = frame.filter(|frame| frame.depth > found) {
            if let Some(mark) = inner.cell.and_then(|at| self.borrowed.get_mut(at)) {
                *mark = true;
            }
            frame = self.frames.get(inner.depth - 1);
        }
    }

    pub(crate) fn new(
        fonts: Fonts<'d, 'l>,
        limits: Limits,
        rotate: u16,
        user_unit: f64,
    ) -> Walk<'d, 'l> {
        Walk {
            fonts,
            runs: Vec::new(),
            fixed: Vec::new(),
            used: Vec::new(),
            error: None,
            inks: Inks::new(limits.geometry.points),
            known: HashMap::new(),
            boxes: HashMap::new(),
            texts: HashMap::new(),
            widths: HashMap::new(),
            frames: vec![Frame::default()],
            cells: HashMap::new(),
            painted_by: HashMap::new(),
            borrowed: Vec::new(),
            chains: HashMap::new(),
            held: 0,
            tiling: None,
            text_paints: 0,
            ordinals: false,
            batches: Vec::new(),
            glyphs: 0,
            limits,
            rotate,
            user_unit,
        }
    }

    fn stop(&mut self, error: Error) -> Flow {
        self.error.get_or_insert(error);
        Flow::Stop
    }

    /// Counted before they are kept.
    fn count(&mut self, glyphs: usize) -> Result<(), Error> {
        self.glyphs = self.glyphs.saturating_add(glyphs as u64);
        if self.glyphs > self.limits.glyphs {
            return Err(Error::Limit {
                what: String::from("glyphs of the text list"),
                need: self.glyphs,
                limit: self.limits.glyphs,
            });
        }
        Ok(())
    }

    /// The index of `font` in the list.
    fn font(&mut self, font: &Arc<Font>) -> Result<usize, Error> {
        let key = match font.object() {
            Some(id) => FontKey::Object(id),
            None => FontKey::Direct(Arc::as_ptr(font).cast::<()>() as usize),
        };
        if let Some(&at) = self.known.get(&key) {
            return Ok(at);
        }
        let mut used = Used {
            font: Arc::clone(font),
            broken: None,
            readable: false,
            substitute: None,
        };
        if font.kind != FontKind::Type3 {
            match self.fonts.program(font) {
                Ok(program) => {
                    used.readable = true;
                    used.substitute = program.substitute;
                }
                Err(refusal) => used.broken = Some(reason(refusal)?),
            }
        }
        let at = self.used.len();
        self.used.push(used);
        self.known.insert(key, at);
        Ok(at)
    }

    /// `refusal` spoils the runs of font `at`, not the page.
    fn spoil(&mut self, at: usize, refusal: Refusal) -> Result<(), Error> {
        let why = reason(refusal)?;
        if let Some(used) = self.used.get_mut(at) {
            used.broken.get_or_insert(why);
        }
        Ok(())
    }

    /// The glyphs of a batch into the show of its frame.
    fn add(&mut self, font: &Arc<Font>, glyphs: &[Shown], mode: u8, k: u64) -> Result<(), Error> {
        let ordinals = self.ordinals;
        let seen = glyphs.iter().map(Seen::new);
        if mode == 1
            && let Some(show) = self.frames.last_mut().and_then(|f| f.show.as_mut())
            && show.filled == glyphs.len()
            && show.glyphs.len() >= glyphs.len()
            && show
                .glyphs
                .iter()
                .rev()
                .take(glyphs.len())
                .rev()
                .copied()
                .eq(seen.clone())
        {
            // The stroke of the glyphs just filled.
            show.filled = 0;
            if ordinals {
                show.batches.push(k);
            }
            return Ok(());
        }
        self.count(glyphs.len())?;
        let at = self.font(font)?;
        // As the render: the first code of a page that shows a CID fixes the substitute's glyph.
        if font.kind == FontKind::Type0 && self.used.get(at).is_some_and(|used| used.readable) {
            for glyph in glyphs {
                if let Err(refusal) = self.fonts.cid_code(font, glyph.code, glyph.raw, glyph.len) {
                    self.spoil(at, refusal)?;
                    break;
                }
            }
        }
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let show = frame.show.get_or_insert_with(|| Show {
            font: Arc::clone(font),
            glyphs: Vec::with_capacity(glyphs.len()),
            filled: 0,
            batches: Vec::new(),
        });
        if ordinals {
            show.batches.push(k);
        }
        show.glyphs.extend(seen);
        show.filled = if mode == 0 { glyphs.len() } else { 0 };
        Ok(())
    }

    /// The region of the top frame, made with those around it that have no node yet.
    fn region(&mut self) -> Option<Arc<Node>> {
        let known = self.frames.iter().rposition(|frame| frame.node.is_some());
        let mut region = known
            .and_then(|at| self.frames.get(at))
            .and_then(|frame| frame.node.clone());
        for frame in self.frames.iter_mut().skip(known.map_or(0, |at| at + 1)) {
            if let Some(step) = frame.step {
                let node = Node::new(region.take(), step);
                frame.node = Some(Arc::clone(&node));
                region = Some(node);
            }
        }
        region
    }

    /// The run of a show that is over.
    fn run(&mut self, show: Show, op: &Operator<'_>, before: u32) -> Result<(), Error> {
        let font = self.font(&show.font)?;
        let text = &op.state.text;
        let [a, b, c, d, ..] = text.matrix.then(&op.state.ctm).exact;
        let (size, stretched) = (text.size, text.size * text.scale / 100.0);
        let shape = Shape::new([stretched * a, stretched * b, size * c, size * d]);
        let boxed = shape.solid() && self.used.get(font).is_some_and(|used| used.readable);
        let mut list = String::new();
        let mut glyphs = Vec::with_capacity(show.glyphs.len());
        for seen in &show.glyphs {
            let from = list.len();
            self.text(font, &show.font, seen, &mut list)?;
            let quad = match seen.origin {
                Some(origin) if boxed => self
                    .glyph_box(font, &show.font, seen.code, shape.slant)?
                    .map(|extent| shape.quad(extent, origin)),
                _ => None,
            };
            let offset = |at: usize| {
                u32::try_from(at).map_err(|_| Error::Limit {
                    what: String::from("bytes of the text of one show"),
                    need: at as u64,
                    limit: u64::from(u32::MAX),
                })
            };
            glyphs.push(Glyph {
                code: u32::try_from(seen.raw).unwrap_or(u32::MAX),
                origin: seen.origin,
                quad,
                text: (offset(from)?, offset(list.len())?),
                shown: None,
            });
        }
        // A growing string keeps room for more: the list holds exact sizes.
        list.shrink_to_fit();
        let at = Step::Operator {
            at: Some(op.span.from),
            show: before,
            cell: 0,
        };
        let place = Place::new(self.region(), at);
        let frame = self.frames.last();
        let cell = frame.and_then(|frame| frame.cell);
        let (fill, stroke, paints_known) =
            self.inks.run(self.runs.len(), &show.font, op.state, cell);
        if frame.is_some_and(|frame| frame.fixed) {
            self.fixed.push(self.runs.len());
        }
        if self.ordinals {
            self.batches.push(show.batches);
        }
        self.runs.push(Run {
            place,
            font,
            size: shape.size(self.user_unit),
            angle: shape.angle(self.rotate),
            mirrored: shape.mirrored(),
            vertical: show.font.vertical(),
            mode: text.render,
            fill,
            stroke,
            paints_known,
            pattern: frame.and_then(|frame| frame.pattern),
            x_height: None,
            cap_height: None,
            text: list,
            glyphs,
        });
        Ok(())
    }

    /// Appends the Unicode the file states for a glyph, kept per code. A character beyond the
    /// first counts as one more glyph.
    fn text(
        &mut self,
        at: usize,
        font: &Arc<Font>,
        seen: &Seen,
        list: &mut String,
    ) -> Result<(), Error> {
        let key = (at, seen.code, seen.raw, seen.len);
        if !self.texts.contains_key(&key) {
            let mut out = Vec::new();
            let code = (seen.raw, seen.len);
            let stated = match self.fonts.unicode_stated(font, seen.code, code, &mut out) {
                Ok(stated) => stated.is_some() && !out.is_empty(),
                Err(refusal) => {
                    self.spoil(at, refusal)?;
                    false
                }
            };
            let text = stated.then(|| {
                let text: String = out.iter().collect();
                (text.into_boxed_str(), out.len() - 1)
            });
            self.texts.insert(key, text);
        }
        let more = match self.texts.get(&key) {
            Some(Some((text, more))) => {
                list.push_str(text);
                *more
            }
            _ => 0,
        };
        if more > 0 {
            self.count(more)?;
        }
        Ok(())
    }

    /// The box of the outline of `code` in the axes of the baseline, in units of the size.
    fn glyph_box(
        &mut self,
        at: usize,
        font: &Arc<Font>,
        code: u32,
        slant: f64,
    ) -> Result<Option<[f64; 4]>, Error> {
        let key = (at, code, slant.to_bits());
        if let Some(known) = self.boxes.get(&key) {
            return Ok(*known);
        }
        let found = match self.fonts.outline(font, code) {
            Ok(outline) => {
                outline.and_then(|o| extent(&o.segments, Shape::upright(o.matrix, slant)))
            }
            Err(refusal) => {
                self.spoil(at, refusal)?;
                None
            }
        };
        self.boxes.insert(key, found);
        Ok(found)
    }

    /// The box `glyphs` mark in the space of [`ifpdf_content::MARK_PPI`], as the render device answers it, on
    /// outlines: each edge at a whole pixel.
    fn marks(&mut self, font: &Arc<Font>, glyphs: &[Shown]) -> Result<Option<[f64; 4]>, Refusal> {
        let mut union: Option<[f64; 4]> = None;
        for glyph in glyphs {
            let Some(gs) = glyph.gs else {
                return Ok(None);
            };
            let Some(outline) = self.fonts.outline(font, glyph.code)? else {
                continue;
            };
            let [a, b, c, d, ..] = gs.matrix.map(f64::from);
            let [x, y] = gs.origin.map(|v| v as f64 / 256.0);
            let Some(extent) = extent(&outline.segments, then(outline.matrix, [a, b, c, d, x, y]))
            else {
                continue;
            };
            let [x0, y0, x1, y1] = extent.map(f64::round);
            if !(x1 - x0).is_finite() || !(y1 - y0).is_finite() {
                return Ok(Some(UNMEASURED));
            }
            union = Some(union.map_or([x0, y0, x1, y1], |[a, b, c, d]| {
                [a.min(x0), b.min(y0), c.max(x1), d.max(y1)]
            }));
        }
        Ok(union)
    }
}

/// The answer for a glyph whose box is not finite: the interpreter does not draw the appearance.
const UNMEASURED: [f64; 4] = [
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
    f64::INFINITY,
    f64::INFINITY,
];

/// Why the font is not drawn, for its warning; a limit is an error of the call.
fn reason(refusal: Refusal) -> Result<String, Error> {
    Ok(match refusal {
        Refusal::Limit { what, limit } => return Err(limit_error(what, limit)),
        Refusal::Pdf(error) if error.kind == ErrorKind::Limit => return Err(Error::Pdf(error)),
        Refusal::Pdf(error) => error.message,
        Refusal::Broken(why) => format!("broken font program ({why})"),
        Refusal::Unmapped(_) => String::from("not embedded and without a substitute"),
        Refusal::GsOnly(why) => why.to_owned(),
        Refusal::CMap(fault) => fault.text,
        Refusal::Later(why) => why.into_owned(),
    })
}

/// The value behind a chain of references; `None`: none, or it cannot be read.
pub(crate) fn resolve(doc: &Document, mut value: Value) -> Option<Value> {
    for _ in 0..8 {
        match value.object() {
            Some(Object::Ref(id)) => value = doc.value(*id).ok()??,
            _ => return Some(value),
        }
    }
    None
}

impl Sink for Walk<'_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        let Some(frame) = self.frames.last_mut() else {
            return Flow::Continue;
        };
        let at = op.span.from;
        frame.last = Some(at);
        if !matches!(op.name, b"Tj" | b"TJ" | b"'" | b"\"") {
            return Flow::Continue;
        }
        // Hidden shows count too: a place does not depend on the layers.
        let before = frame.before(Some(at));
        frame.shows = Some((at, before.saturating_add(1)));
        let Some(show) = frame.show.take() else {
            return Flow::Continue;
        };
        match self.run(show, op, before) {
            Ok(()) => Flow::Continue,
            Err(error) => self.stop(error),
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        // Every text paint takes an ordinal, before any return.
        let k = self.text_paints;
        if matches!(paint.kind, PaintKind::Text { .. }) {
            self.text_paints += 1;
        }
        if self.error.is_some() {
            return Flow::Stop;
        }
        if let Some(frame) = self.frames.last_mut() {
            // Of a path, the painting operator.
            frame.last = paint.spans.last().map(|span| span.from);
            if paint.visible {
                if let Some(record) = frame.record {
                    self.inks.in_cell(paint, record);
                }
                let state = paint.state;
                if state.fill.pattern.is_some() || state.stroke.pattern.is_some() {
                    let sides = [&state.fill, &state.stroke];
                    frame.painted = Some(Box::new(sides.map(|color| self.inks.painting(color))));
                }
            }
        }
        let PaintKind::Text { font, glyphs } = &paint.kind else {
            return Flow::Continue;
        };
        if !paint.visible || glyphs.is_empty() {
            return Flow::Continue;
        }
        match self.add(font, glyphs, paint.state.text.render, k) {
            Ok(()) => Flow::Continue,
            Err(error) => self.stop(error),
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if self.error.is_some() {
            return Flow::Stop;
        }
        let tiling = self.tiling.take();
        let depth = self.frames.len();
        let Some(parent) = self.frames.last_mut() else {
            return Flow::Continue;
        };
        let at = parent.last;
        let show = parent.before(at);
        let mut frame = Frame {
            pattern: parent.pattern,
            cell: parent.cell,
            depth: parent.depth,
            record: parent.record,
            fixed: parent.fixed,
            ..Frame::default()
        };
        let mut flow = Flow::Continue;
        let mut cell = 0;
        match scope {
            Scope::Page { .. } => return Flow::Continue,
            Scope::Form { form, .. } => {
                frame.stream = Some(form.id().unwrap_or_else(|| form.holder()));
            }
            Scope::SoftMask { .. } | Scope::Glyph { .. } => flow = Flow::Skip,
            Scope::Pattern {
                pattern, matrix, ..
            } => {
                cell = match parent.cells {
                    Some((pos, before, count)) if (pos, before) == (at, show) => {
                        count.saturating_add(1)
                    }
                    _ => 1,
                };
                parent.cells = Some((at, show, cell));
                let (uncoloured, stroke) = match tiling {
                    Some((tiling, uncoloured, stroke)) => {
                        frame.pattern = Some(tiling);
                        (uncoloured, stroke)
                    }
                    None => (false, false),
                };
                let painted = parent.painted.take();
                let painting = painted
                    .as_ref()
                    .and_then(|sides| sides.get(usize::from(stroke)))
                    .and_then(Option::as_ref);
                let key = (
                    pattern_key(pattern),
                    matrix.exact.map(f64::to_bits),
                    frame.fixed,
                );
                let first = self.cells.get(&key).copied();
                let same = match first {
                    Some(first) if self.borrowed.get(first) == Some(&true) => self
                        .chain(false)
                        .and_then(|callers| self.painted_by.get(&(first, callers)).copied()),
                    first => first,
                };
                if let Some(at) = same {
                    self.inks.again(at, painting);
                    flow = Flow::Skip;
                } else {
                    if first.is_some() {
                        self.inks.rerun();
                    }
                    if !uncoloured && frame.cell.is_some() && frame.record.is_none() {
                        // In an uncoloured cell the colour operators of this one are ignored.
                        self.inks.doubt();
                    }
                    let chains = self.chains.len();
                    let callers = self.chain(true).unwrap_or(0);
                    let added = self.chains.len().saturating_sub(chains);
                    let rerun = if first.is_some() { RERUN } else { 0 };
                    self.held = (self.held)
                        .saturating_add(added.saturating_mul(CHAIN))
                        .saturating_add(rerun);
                    let at = self.inks.cell(painting);
                    frame.cell = Some(at);
                    frame.depth = depth;
                    frame.record = (!uncoloured).then(|| pattern_key(pattern));
                    frame.stream = Some(pattern_key(pattern));
                    let first = *self.cells.entry(key).or_insert(at);
                    self.painted_by.insert((first, callers), at);
                    self.borrowed.resize(at + 1, false);
                    if self.painted_by.len() as u64 > self.limits.content.tiles {
                        // The interpreter counts the tiles a sink names; this one names none.
                        let error = Error::Limit {
                            what: String::from("pattern cells"),
                            need: self.painted_by.len() as u64,
                            limit: self.limits.content.tiles,
                        };
                        return self.stop(error);
                    }
                    if self.held > self.limits.content.held {
                        let error = Error::Limit {
                            what: String::from("bytes held for repeated runs of pattern cells"),
                            need: self.held as u64,
                            limit: self.limits.content.held as u64,
                        };
                        return self.stop(error);
                    }
                }
                if let Some(parent) = self.frames.last_mut() {
                    parent.painted = painted;
                }
            }
            Scope::Annotation { annotation, .. } => {
                let index = annotation.index;
                let piece = match parent.pieces {
                    Some((last, count)) if last == index => count.saturating_add(1),
                    _ => 0,
                };
                parent.pieces = Some((index, piece));
                frame.step = Some(Step::Annotation { index, piece });
                frame.fixed |= annotation.pending().fixed_print;
            }
        }
        if frame.step.is_none() {
            frame.step = Some(Step::Operator { at, show, cell });
        }
        self.frames.push(frame);
        flow
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if !matches!(scope, Scope::Page { .. }) && self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    /// Whether the names of a cell are the same whatever stream paints it.
    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.pass_over(lookup);
        let Some(frame) = self.frames.last().filter(|frame| frame.record.is_some()) else {
            return;
        };
        let borrowed = match lookup.found {
            // The page's own resources come before those of the calling streams.
            Some(_) => (1..frame.depth).contains(&lookup.frame),
            // These three are looked up in one dictionary, never in the calling streams.
            None => !matches!(lookup.name, b"DefaultGray" | b"DefaultRGB" | b"DefaultCMYK"),
        };
        if borrowed {
            self.inks.borrow();
        }
    }

    /// One execution per cell; its steps.
    fn tiles(&mut self, tiling: &ifpdf_content::Tiling<'_>) -> Option<usize> {
        let [a, b, c, d, ..] = tiling.matrix.exact;
        let (x, y) = (tiling.xstep, tiling.ystep);
        let steps = Tiling {
            x: [x * a, x * b],
            y: [y * c, y * d],
        };
        self.tiling = Some((steps, tiling.uncolored, tiling.stroke));
        None
    }

    /// As the render answers; a font that cannot be read spoils its own runs.
    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        let key = (Arc::as_ptr(font).cast::<()>() as usize, code);
        if let Some(known) = self.widths.get(&key) {
            return *known;
        }
        let width = match self.fonts.metrics(font, code) {
            Ok(metrics) => Some(metrics.advance),
            Err(refusal) => {
                if let Err(error) = reason(refusal)
                    && !(hidden && matches!(error, Error::Pdf(_)))
                {
                    self.error.get_or_insert(error);
                }
                None
            }
        };
        self.widths.insert(key, width);
        width
    }

    fn marked(&mut self, font: &Arc<Font>, glyphs: &[Shown]) -> Option<[f64; 4]> {
        match self.marks(font, glyphs) {
            Ok(found) => found,
            Err(refusal) => {
                if let Err(error) = reason(refusal) {
                    self.error.get_or_insert(error);
                }
                None
            }
        }
    }
}
