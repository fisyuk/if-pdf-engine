//! The pass and the collection: one interpreter run per page; the places of the text operators,
//! the glyph matrices M = Trm × CTM⁻¹, the executed streams, the P1 refusals.
use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ifpdf_content::edit::{OpRecord, OpTarget, each_operator};
use ifpdf_content::{
    ColorSpace, Flow, Font, FontKind, GState, Lookup, Operator, Paint, PaintKind, Scope, Segment,
    Sink, Span, StreamRef,
};
use ifpdf_font::{Fonts, Format, Outline, Refusal};
use ifpdf_model::{Body, Category, Chain, Dict, Document, Name, ObjId, Object, Rect, Step, Value};

use crate::seen::{Seen, seen};
use crate::write::{
    DictRef, SetFont, StateFont, copy_weight, dict_at, dict_in, end, extent, numbers, set_font,
    stream_holder,
};
use crate::{Error, Invisible, Place, Report, TextPaths, Unembedded, codes};

pub(crate) mod chosen;

use chosen::{Chosen, Counts, Listed, Rank, Stand, Turn, codes_in, key};

/// A path drawing operator: a fill (modes 0, 4), a stroke (1, 5; 2, 6 for a glyph of points alone), a
/// fill and a stroke (2, 6; T4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Op {
    Fill,
    Stroke,
    FillStroke,
}

/// What a glyph draws at the place of the show.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Piece {
    /// The bytes as they are (the operands of `"` and `TD`).
    Bytes(Vec<u8>),
    /// A glyph shape.
    Form(Shape),
    /// A stroke shape: the shape index and the shift of M (R6, T3).
    Stroke(usize, [f64; 2]),
    /// A path in place: the outline, Outline::matrix × M, the operator; for a stroke also the
    /// outline points (T19).
    Path(Arc<Outline>, [f64; 6], Op),
    /// The clip at the place of `ET`: the outlines with Outline::matrix × M, then `W n`.
    Clip(Vec<(Arc<Outline>, [f64; 6])>),
    /// A transparency group: the shape index and what it draws, never a group.
    Group(usize, Vec<Piece>),
}

/// A call of a glyph shape.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shape {
    pub form: u32,
    /// The plain Type 3 form differs from its group form at this call, by overprint (`op` or `OP` true
    /// at the call or set by the glyph) or by the transparency of the glyph itself: it may not give
    /// way to the group form there (`near_sites`, `commit`).
    pub differs: bool,
    /// The operator that gives the stroke of a `d1` glyph the fill colour of the show (Table 111).
    pub stroke: Option<Arc<Vec<u8>>>,
    /// M.
    pub m: [f64; 6],
}

/// A place replacement: the pieces and the largest CTM modulus of the place (T10).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Site {
    pub pieces: Vec<Piece>,
    pub ctm: f64,
}

/// A stroke shape (R6): the outline × Outline::matrix × L, the points, the operator.
#[derive(Clone, Debug)]
pub(crate) struct Stroke {
    pub outline: Arc<Outline>,
    /// L is the linear part of M of the first call.
    pub linear: [f64; 4],
    pub op: Op,
    /// The largest CTM modulus over the calls (T10).
    pub ctm: f64,
    /// The largest over the calls of w/2 · max(miter limit, √2): the `/BBox` margin.
    pub reach: f64,
}

/// A new shape: of a glyph (P1), of a stroke (P2) or of a Type 3 glyph (P3).
#[derive(Clone, Debug)]
pub(crate) enum Form {
    Glyph(Arc<Outline>),
    Stroke(Stroke),
    Type3(Type3Form),
    /// A transparency group of a place, its content in [`Piece::Group`].
    Group,
}

/// The shape key: of a glyph `Outline::key`; of a stroke also L in 10 digits (the digit limit of
/// `cm`, T10) and the operator; of Type 3 the font, the `CharProcs` stream and whether the form
/// has a `/Group`; of a group the stream, the offset of its first show and the number of its
/// first glyph there.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FormKey {
    Glyph(ifpdf_font::OutlineKey),
    Stroke(ifpdf_font::OutlineKey, [i64; 4], Op),
    Type3(T3Key, ObjId, bool),
    Group(ObjId, u64, usize),
}

/// A Type 3 font: the dictionary number; for a direct dictionary the holder and the name.
///
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum T3Key {
    Object(ObjId),
    Direct(ObjId, Name),
}

/// Values of the document by their places: the object and the way in it ([`Value::path`]).
#[derive(Default)]
pub(crate) struct Places(BTreeMap<ObjId, BTreeSet<Vec<Step>>>);

/// The charge of a remembered place, or of what is kept by one, without the bytes beside it.
const PLACE: usize = 128;

impl Places {
    pub fn has(&self, value: &Value) -> bool {
        let paths = self.0.get(&value.holder());
        paths.is_some_and(|paths| paths.contains(value.path()))
    }

    fn insert(&mut self, value: &Value) {
        let paths = self.0.entry(value.holder()).or_default();
        paths.insert(value.path().to_vec());
    }
}

/// What a Type 3 font brings into its forms: read once for it, one for all of them.
#[derive(Debug)]
pub(crate) struct Type3Source {
    /// The `/FontMatrix` of the font as is, past its reference.
    pub matrix: Object,
    /// The `/Resources` of the font: a reference, a direct dictionary (one new object per font) or
    /// none.
    pub resources: Option<Object>,
}

/// A Type 3 font over the document, by its place. Not its [`Value`]: that keeps the whole object it lies
/// in, past the cache of the store.
#[derive(Default)]
pub(crate) struct Type3Font {
    /// For a font written directly, what [`direct_name`] has found.
    name: Option<Option<Name>>,
    /// `Some(None)`: no `/FontMatrix`.
    source: Option<Option<Arc<Type3Source>>>,
}

/// A lexical pass over a `CharProcs` stream: the `d1` box (normalized; `None` is `d0`) and the
/// stream ranges that are not written into the shape (the first operator, item 7), each with the
/// bytes in its place, none for most.
#[derive(Clone, Debug)]
pub(crate) struct Lex {
    pub d1: Option<[f64; 4]>,
    pub cut: Vec<(u64, u64, Vec<u8>)>,
}

/// A Type 3 glyph shape.
#[derive(Clone, Debug)]
pub(crate) struct Type3Form {
    pub font: T3Key,
    pub proc: ObjId,
    pub source: Arc<Type3Source>,
    pub lex: Arc<Lex>,
    /// A stroke is among the paints of a `d1` glyph: its `/BBox` holds the drawing box too.
    pub strokes: bool,
    /// The form has a `/Group`.
    pub group: bool,
}

/// What a call of a `CharProcs` stream paints, over all calls. Without the cells of patterns, the
/// groups of masks and the inside of a form with a `/Group`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Facts {
    /// The paints of one call, the largest number; a `B` is one, a form with a `/Group` too.
    pub paints: u32,
    /// A paint strokes; one fills and strokes in one operator.
    pub strokes: bool,
    pub both: bool,
    /// A `gs` sets `ca`, `CA`, `BM`, `SMask` or `AIS`; one sets `op` or `OP`, whatever the value.
    pub own: bool,
    pub own_op: bool,
    /// What the glyph itself draws is transparent by Annex Q (ISO 32000-2), at any depth, but for
    /// the group of a mask: a paint in an opaque show, a form with a transparency `/Group`, an image
    /// with a soft mask.
    pub soft: bool,
    /// At any depth a paint has `op` or `OP` true in a call whose show has neither.
    pub own_over: bool,
    /// In a run with a list: text is shown in a call, at any depth, whatever its mode.
    pub text: bool,
}

/// What [`d1_form`] says of a form, or why it cannot be read ([`Chosen::text`]).
type Against = Result<Option<String>, Arc<str>>;

/// What was collected over the document.
#[derive(Default)]
pub(crate) struct Collected {
    /// A stream → a place → the replacement variants (by calls, without repeats).
    pub sites: BTreeMap<ObjId, BTreeMap<Span, Vec<Site>>>,
    /// The shapes by first occurrence.
    pub forms: Vec<Form>,
    pub form_index: BTreeMap<FormKey, usize>,
    /// Streams executed by the pass.
    pub executed: BTreeSet<ObjId>,
    /// Streams of `/Contents` parts → pages (from 1).
    pub contents: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Executed streams → pages (from 1) on which the pass executed them.
    pub pages: BTreeMap<ObjId, BTreeSet<usize>>,
    pub memory: usize,
    pub segments: usize,
    /// What is visible of the glyphs, once asked for; the inner `None`: it cannot be told.
    pub seen: Option<Option<Seen>>,
    /// `CharProcs` streams that drew in at least one call of modes 0, 1, 2, 4, 5, 6.
    pub t3_drew: BTreeSet<ObjId>,
    /// Drawing box of a `CharProcs` stream in glyph space over all calls of these modes (the `d0`
    /// box, item 6).
    pub t3_ext: BTreeMap<ObjId, [f64; 4]>,
    /// What the calls of a `CharProcs` stream paint.
    pub t3_facts: BTreeMap<ObjId, Facts>,
    /// Fonts that the `/Font` of an ExtGState has set (ISO 32000-2, Table 57).
    pub gs_fonts: BTreeSet<StateFont>,
    /// The places of those among them that are written directly.
    pub gs_places: Places,
    /// The Type 3 fonts shown, by the place of each.
    pub t3_fonts: BTreeMap<ObjId, BTreeMap<Vec<Step>, Type3Font>>,
    /// Type 3 fonts with a warning [`codes::KNOCKOUT`].
    pub t3_told: BTreeSet<T3Key>,
    /// Comparisons of glyph boxes over the document ([`BOX_PAIRS_ALL`]).
    pub pairs: usize,
    /// Comparisons of pieces of the variants of a place, the segments and points of the outlines shown
    /// inside a Type 3 glyph, at each show, and what [`direct_name`] passes ([`COMPARED`]).
    pub compared: usize,
    /// Values read for the line keys of a `gs` after `d1` ([`RESOLVED`]).
    pub resolved: usize,
    /// Lexical pass over (font, `CharProcs` stream); with a list also why it refuses the glyph, which
    /// ends no run there.
    pub t3_lex: BTreeMap<(T3Key, ObjId), Result<Arc<Lex>, Arc<str>>>,
    /// Lexical passes made.
    #[cfg(test)]
    pub lexed: usize,
    /// Forms that a `d1` glyph calls: what stands against the call ([`d1_form`]); with a list also why
    /// the form cannot be read.
    pub t3_inner: BTreeMap<ObjId, Against>,
    /// Calls of [`d1_form`].
    #[cfg(test)]
    pub inner_read: Cell<usize>,
    /// Glyphs asked of the font for an outline.
    #[cfg(test)]
    pub outlines_read: usize,
    /// Type 3 font dictionaries whose shows were translated: their `/Resources` follow R7.
    pub type3_fonts: BTreeSet<ObjId>,
    /// The list of a run with one: then `sites` and `gs_fonts` stay empty.
    pub chosen: Option<Chosen>,
}

impl Collected {
    /// Bytes that stay to the end of the run.
    pub fn charge(&mut self, bytes: usize, limits: &crate::Limits) -> Result<(), Error> {
        self.memory = self.memory.saturating_add(bytes);
        if self.memory > limits.memory {
            return Err(Error::limit("memory", limits.memory as u64));
        }
        Ok(())
    }

    /// The page `page` runs the stream `stream`.
    fn ran(&mut self, stream: ObjId, page: usize, limits: &crate::Limits) -> Result<(), Error> {
        if !has(&self.pages, stream, page) {
            self.charge(PAIR, limits)?;
            self.pages.entry(stream).or_default().insert(page);
        }
        Ok(())
    }

    /// The stream `stream` is a part of the `/Contents` of the page `page`.
    fn part(&mut self, stream: ObjId, page: usize, limits: &crate::Limits) -> Result<(), Error> {
        if !has(&self.contents, stream, page) {
            self.charge(PAIR, limits)?;
            self.contents.entry(stream).or_default().insert(page);
        }
        Ok(())
    }

    /// What is kept of the Type 3 font `font`, a new record counted.
    fn t3_font(&mut self, font: &Value, limits: &crate::Limits) -> Result<&mut Type3Font, Error> {
        let (holder, path) = (font.holder(), font.path());
        let known = self.t3_fonts.get(&holder);
        if !known.is_some_and(|fonts| fonts.contains_key(path)) {
            self.charge(PLACE, limits)?;
        }
        let fonts = self.t3_fonts.entry(holder).or_default();
        Ok(fonts.entry(path.to_vec()).or_default())
    }
}

/// The charge of a page in [`Collected::pages`] or [`Collected::contents`].
const PAIR: usize = 24;

fn has(of: &BTreeMap<ObjId, BTreeSet<usize>>, stream: ObjId, page: usize) -> bool {
    of.get(&stream).is_some_and(|pages| pages.contains(&page))
}

/// `steps` more in the counter `compared` that [`COMPARED`] bounds.
pub(crate) fn compare(compared: &mut usize, steps: usize) -> Result<(), Error> {
    *compared = compared.saturating_add(steps);
    if *compared > COMPARED {
        return Err(Error::limit("comparisons", COMPARED as u64));
    }
    Ok(())
}

/// The array items and the pairs of `dict`, at any depth, and the long names and strings there by 64
/// bytes: what a comparison with it passes at most.
fn compared_items(dict: &Dict) -> usize {
    let mut sum = 0usize;
    let mut stack = vec![dict];
    let mut arrays: Vec<&[Object]> = Vec::new();
    loop {
        let value = |o: &Object| match o {
            Object::Name(name) => name.as_bytes().len() / 64,
            Object::Str(bytes) => bytes.len() / 64,
            Object::Real(real) => real.lexeme().len() / 64,
            _ => 0,
        };
        if let Some(dict) = stack.pop() {
            sum = sum.saturating_add(dict.len());
            for (name, o) in dict.iter() {
                sum = sum.saturating_add(name.as_bytes().len() / 64 + value(o));
                match o {
                    Object::Dict(dict) => stack.push(dict),
                    Object::Array(items) => arrays.push(items),
                    _ => {}
                }
            }
        } else if let Some(items) = arrays.pop() {
            sum = sum.saturating_add(items.len());
            for o in items {
                sum = sum.saturating_add(value(o));
                match o {
                    Object::Dict(dict) => stack.push(dict),
                    Object::Array(items) => arrays.push(items),
                    _ => {}
                }
            }
        } else {
            return sum;
        }
    }
}

/// Name of the direct font dictionary `want` in the first of `dicts` that has one equal to it: the last
/// `Tf` is not restored by `Q`. Equal dictionaries give equal `/Resources`, merging their keys is
/// harmless. `None` means not found. Each entry passed is a step of `compared`, and one that can be
/// equal as many more as `want` has items.
fn direct_name(
    want: &Dict,
    dicts: &[Option<DictRef<'_>>],
    compared: &mut usize,
) -> Result<Option<Name>, Error> {
    let items = compared_items(want);
    for dict in dicts.iter().flatten() {
        for (name, value) in dict.iter() {
            compare(compared, 1)?;
            if let Object::Dict(found) = value
                && found.len() == want.len()
            {
                compare(compared, items)?;
                if found == want {
                    return Ok(Some(name.clone()));
                }
            }
        }
    }
    Ok(None)
}

/// The `/Font` of a dictionary.
fn fonts_in<'a>(doc: &Document, of: Option<&'a Dict>) -> Option<DictRef<'a>> {
    dict_at(doc, of?.get(b"Font")?)
}

/// What the font said of a glyph, by the code; of a refusal the text.
type Asked<T> = HashMap<u32, Result<T, Arc<str>>>;

/// Why the outlines of a font are not its own.
#[derive(Clone, Copy)]
enum StandIn {
    /// The font has no program in the file.
    Absent,
    /// It has one that is not read, as gs does not read it ([`ifpdf_font::Program::unread`]).
    Unread(&'static str),
}

/// What is known of a font of the page.
struct OfFont {
    /// Its address is the key: no other font takes it while this one is held.
    _font: Arc<Font>,
    outlines: Asked<Option<Arc<Outline>>>,
    /// Whether a glyph of a clip without an outline is one under a FontMatrix without an inverse.
    flat: Asked<bool>,
    stands_in: Option<StandIn>,
    /// The warning of it was given.
    told: bool,
}

/// The fonts of a page by their addresses.
#[derive(Default)]
struct OfFonts(HashMap<usize, OfFont>);

impl OfFonts {
    fn of(&mut self, font: &Arc<Font>, fonts: &mut Fonts<'_, '_>) -> &mut OfFont {
        let key = Arc::as_ptr(font) as *const () as usize;
        self.0.entry(key).or_insert_with(|| {
            let stands_in = if font.embedded {
                // A program that cannot be opened at all is the refusal of its first glyph.
                let program = fonts.program(font).ok();
                program
                    .and_then(|program| program.unread)
                    .map(StandIn::Unread)
            } else {
                Some(StandIn::Absent)
            };
            OfFont {
                _font: Arc::clone(font),
                outlines: HashMap::new(),
                flat: HashMap::new(),
                stands_in,
                told: false,
            }
        })
    }
}

pub(crate) struct Pass<'d, 'l, 'c> {
    pub doc: &'d Document,
    pub fonts: Fonts<'d, 'l>,
    pub plan: &'c TextPaths,
    pub limits: &'c crate::Limits,
    pub page: usize,
    pub out: &'c mut Collected,
    pub report: &'c mut Report,
    pub error: Option<Error>,
    /// Draws of an unfinished show: pieces are built at the event of its operator, by the true
    /// mode.
    draws: Vec<Draw>,
    /// Glyphs in `draws`.
    drawn: usize,
    of_fonts: OfFonts,
    /// Whether the stream has its own `/Resources`; if not (form, cell, appearance without them), a
    /// path in place instead of `Do` (T3).
    own: BTreeMap<ObjId, bool>,
    /// Open text object: the condition R12, T17, clip.
    text: Option<TextObject>,
    xobject: Option<ObjId>,
    /// The ExtGState that a `gs` has found.
    extgstate: Option<Value>,
    pub objects: Vec<(ObjId, u64, u64)>,
    open: Option<(ObjId, u64)>,
    /// State of the calling streams (`enter` saves, `leave` restores): the draws of an unfinished
    /// show and the open text object belong to their own stream. The interpreter runs a
    /// tiling-pattern cell in the middle of a show, after a batch of glyphs, and its operators
    /// must not take the draws of the show.
    callers: Vec<Caller>,
    /// Bytes that `callers` hold, also within the collection memory limit (`hold`).
    held_below: usize,
    /// Name of the last found font (`Tf`): the key of a direct Type 3 dictionary.
    font_name: Vec<u8>,
    /// Names of the Type 3 fonts that a `Tf` has set, the last one of each, for messages.
    t3_names: BTreeMap<ObjId, Vec<u8>>,
    /// Entry into a Type 3 glyph after the draw of a show.
    pending: Option<Call>,
    /// Open Type 3 glyph calls.
    glyph_calls: Vec<Call>,
    /// With a list, until the event of the show: why it cannot be drawn, and why a width of it cannot
    /// be read.
    refused: Option<Error>,
    unread: Option<Error>,
    /// With a list: what [`Pass::settle`] gives for the text object.
    settled: Vec<(Span, Site)>,
}

/// Type 3 glyph call: CTM⁻¹ at entry, `CharProcs` stream, show mode.
#[derive(Default)]
pub(crate) struct Call {
    inverse: Option<[f64; 6]>,
    pub proc: Option<ObjId>,
    pub render: u8,
    /// The show is opaque; `op` or `OP` is true in it.
    pub opaque: bool,
    over: bool,
    pub facts: Facts,
    /// Open regions whose paints are not those of the glyph: a cell, a mask, a form with a
    /// `/Group`, and what they enter.
    quiet: usize,
    /// Of these the group of a mask and what it enters: nothing there is an element of the page.
    mask: usize,
    /// Of these the cell of a tiling pattern and what it enters: it shows inside the path it fills.
    cell: usize,
}

impl Call {
    /// Whether what is drawn now is of the page.
    fn draws(&self) -> bool {
        self.mask == 0 && !matches!(self.render, 3 | 7)
    }

    /// The call of the last glyph of a show in the state `st`; `None` for another font. The
    /// interpreter ends a batch at each glyph of a Type 3 font.
    pub(crate) fn shown(
        st: &GState<'_>,
        font: &Font,
        glyphs: &[ifpdf_content::Glyph],
    ) -> Option<Self> {
        let (t, g) = (font.type3.as_ref()?, glyphs.last()?);
        let (fill, stroke) = see(st);
        Some(Call {
            inverse: g.matrix.and_then(|trm| invert(&mul(&t.matrix, &trm.exact))),
            proc: t.procs.get(&g.code).and_then(|v| v.id()),
            opaque: !(fill || stroke),
            over: st.overprint.fill || st.overprint.stroke,
            ..Call::default()
        })
    }

    /// Whether a paint of the glyph is one of [`Facts::soft`].
    pub(crate) fn soft(&self, doc: &Document, paint: &Paint<'_>) -> bool {
        let (fill, stroke) = see(paint.state);
        self.draws()
            && sides(paint) != (false, false)
            && (self.opaque && (fill || stroke)
                || matches!(&paint.kind, PaintKind::Image(i) if soft_image(doc, i)))
    }

    /// The glyph enters the region `scope`, no glyph. `true`: a form with a transparency `/Group`
    /// that it draws, one of [`Facts::soft`].
    pub(crate) fn enter(&mut self, scope: &Scope<'_>) -> bool {
        let group = matches!(scope, Scope::Form { group: Some(g), .. } if g.transparency);
        let soft = group && self.draws();
        if self.mask > 0 || matches!(scope, Scope::SoftMask { .. }) {
            self.mask += 1;
        }
        if self.cell > 0 || matches!(scope, Scope::Pattern { .. }) {
            self.cell += 1;
        }
        if self.quiet > 0
            || group
            || matches!(scope, Scope::Pattern { .. } | Scope::SoftMask { .. })
        {
            if self.quiet == 0 && group && !matches!(self.render, 3 | 7) {
                self.facts.paints = self.facts.paints.saturating_add(1);
            }
            self.quiet += 1;
        }
        soft
    }

    /// The end of the region.
    pub(crate) fn leave(&mut self) {
        self.quiet = self.quiet.saturating_sub(1);
        self.mask = self.mask.saturating_sub(1);
        self.cell = self.cell.saturating_sub(1);
    }

    /// A glyph shown inside a glyph is drawn by both.
    pub(crate) fn include(&mut self, inner: &Facts) {
        if self.draws() {
            self.facts.soft |= inner.soft;
            self.facts.own_over |= inner.own_over;
        }
    }
}

/// Stream state for the time of a nested region (`Sink::enter`).
struct Caller {
    draws: Vec<Draw>,
    drawn: usize,
    text: Option<TextObject>,
    open: Option<(ObjId, u64)>,
    refused: Option<Error>,
    unread: Option<Error>,
}

/// Draw of a show (the `paint` event) before the event of its operator: the draw mode and all the
/// state a piece needs.
struct Draw {
    mode: u8,
    font: Arc<Font>,
    glyphs: Vec<ifpdf_content::Glyph>,
    span: Option<Span>,
    ctm: [f64; 6],
    inverse: Option<[f64; 6]>,
    /// `Tm`, its linear part as in the file ([`flat`]).
    tm: [f64; 6],
    /// Pattern of the fill colour.
    fill_pattern: bool,
    /// Pattern of the stroke colour: `Some(tiling)`.
    stroke_pattern: Option<bool>,
    /// The stream has its own `/Resources`.
    own: bool,
    /// Transparency of fill and stroke is non-trivial (the render rule, R12).
    see_fill: bool,
    see_stroke: bool,
    /// `ca` is not `CA`; `AIS` is true.
    uneven: bool,
    shape: bool,
    /// `op`, `OP`.
    over: [bool; 2],
    tk: bool,
    width: f64,
    miter: f64,
    join: u8,
    /// Type 3 font key and the stroke colour of its `d1` glyphs.
    t3: Option<(T3Key, Ink)>,
}

/// How the stroke of a `d1` glyph takes the fill colour of the show (Table 111).
enum Ink {
    /// The stroke colour is the fill colour.
    Same,
    /// By this operator.
    Set(Arc<Vec<u8>>),
    /// The fill colour has a space of this kind: not written.
    Refused(&'static str),
}

/// What the draws of a show give: the pieces, the largest CTM modulus, and for a group that would
/// hold it the reason it cannot be one and the glyphs counted so far.
#[derive(Default)]
struct Show {
    pieces: Vec<Piece>,
    ctm: f64,
    why: Option<&'static str>,
    number: usize,
}

/// A show of a text object under `TK` and transparency, with a list any show: written at `ET`.
struct Waiting {
    span: Span,
    segment: usize,
    show: Show,
    /// With a list.
    turn: Option<Box<Turn>>,
}

/// Clip glyph: outline, M and the glyph CTM.
struct ClipGlyph {
    outline: Arc<Outline>,
    m: [f64; 6],
    ctm: [f64; 6],
}

/// Text object: `TK` true at `BT` or at a drawing show (the latter only through an invalid
/// `Q` inside `BT`…`ET`: `TK` set by `gs` inside a text object is ignored, ISO 32000-2
/// §9.3.8), non-trivial transparency of a drawing glyph, glyph drawing boxes in device space:
/// the R12 condition. Mode and "shown glyph": T17; clip outlines: p. 3.
struct TextObject {
    place: Place,
    tk: bool,
    transparent: bool,
    /// The boxes with their segments.
    boxes: Vec<([f64; 4], usize)>,
    /// The number of the segment: a run of shows with only text operators between them, one state
    /// of colour, transparency and overprint.
    segment: usize,
    /// Segments with an opaque show under `op` or `OP`.
    over: Vec<usize>,
    waiting: Vec<Waiting>,
    /// Bytes of `waiting` ([`weight`]), each show two pieces more.
    waits: usize,
    mode: u8,
    shown: bool,
    clip: Vec<ClipGlyph>,
    clip_degenerate: u64,
    /// A clip glyph under a FontMatrix without an inverse: alone it clips everything.
    clip_flat: bool,
    /// With a list.
    listed: Option<Box<Listed>>,
}

impl TextObject {
    /// Bytes held until `ET` (an estimate).
    fn held(&self) -> usize {
        RECORD
            .saturating_mul(self.clip.len())
            .saturating_add(self.waits)
            .saturating_add(self.listed.as_ref().map_or(0, |listed| listed.held()))
    }
}

/// Box comparisons in the search for an intersection are at most this many for a text object, and
/// at most [`BOX_PAIRS_ALL`] for the document; beyond that, count as an intersection (a refusal, not
/// half).
const BOX_PAIRS: usize = 1 << 24;
const BOX_PAIRS_ALL: usize = 1 << 30;

/// Comparisons of pieces between the variants of a place and steps along the outlines that text inside
/// a Type 3 glyph shows ([`Pass::build`]), over the document; beyond that, `transform.limit`.
pub(crate) const COMPARED: usize = 1 << 31;

/// Values read for the line keys of the `gs` after `d1`, over the document: every dash of a `/D` is
/// one, once for each name of its ExtGState in a pass over a glyph; beyond that, `transform.limit`.
const RESOLVED: usize = 1 << 24;

/// Where the clip of an `sh` has no path: a box beyond any page, in device space.
const FAR: Rect = Rect {
    left: -1e7,
    bottom: -1e7,
    right: 1e7,
    top: 1e7,
};

/// The box of a glyph whose extent is not known.
const EVERYWHERE: [f64; 4] = [
    f64::NEG_INFINITY,
    f64::NEG_INFINITY,
    f64::INFINITY,
    f64::INFINITY,
];

/// The reasons a group is refused in more than one place.
const UNEVEN: &str = "a stroke with ca unlike CA";
const OWN: &str = "the glyph sets a transparency parameter itself";
const BOTH: &str = "a fill and a stroke in one operator with op and OP true";

const STATE_TYPE3: &str =
    "/Font of an ExtGState: a Type 3 font that is no reference (ISO 32000-2, Table 57)";

/// Bytes of collection memory per replacement piece (an estimate, `Limits::memory`).
const PIECE: usize = 72;
const _: () = assert!(std::mem::size_of::<Piece>() <= PIECE);

/// Bytes of collection memory of `pieces`: a clip holds a piece for each outline, a group its own and
/// itself, bytes are counted beside their piece.
fn weight(pieces: &[Piece]) -> usize {
    pieces.iter().fold(0usize, |n, p| {
        n.saturating_add(match p {
            Piece::Clip(v) => PIECE.saturating_mul(v.len().max(1)),
            Piece::Group(_, v) => PIECE.saturating_mul(v.len().saturating_add(1)),
            Piece::Bytes(b) => PIECE.saturating_add(b.len()),
            _ => PIECE,
        })
    })
}

/// Glyphs and clip outlines are in the estimate of collection memory per item.
const RECORD: usize = std::mem::size_of::<ifpdf_content::Glyph>();

/// Non-trivial fill and stroke transparency by the same rule by which the render opens a `TK` group
/// (`compose_text_show`): `ca` (`CA` for the stroke) ≠ 1, a soft mask, `BM` (of an array the first
/// name the reader knows, Table 51) not `Normal`/`Compatible` (R12).
fn see(st: &GState<'_>) -> (bool, bool) {
    let blend = ifpdf_content::blend_effective(&st.blend);
    let common = st.soft_mask.is_some() || !matches!(blend, b"Normal" | b"Compatible");
    (
        common || st.alpha.fill.clamp(0.0, 1.0) != 1.0,
        common || st.alpha.stroke.clamp(0.0, 1.0) != 1.0,
    )
}

/// Whether a paint fills and whether it strokes.
fn sides(paint: &Paint<'_>) -> (bool, bool) {
    match &paint.kind {
        PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
        PaintKind::Text { .. } => {
            let mode = paint.state.text.render;
            (matches!(mode, 0 | 2 | 4 | 6), matches!(mode, 1 | 2 | 5 | 6))
        }
        PaintKind::Image(_) | PaintKind::Shading { .. } => (true, false),
    }
}

/// The ExtGState `v`, past its reference where it is one.
fn state_value(doc: &Document, v: Value) -> Option<Value> {
    match v.object() {
        Some(Object::Ref(id)) => doc.value(end(doc, *id)?).ok()?,
        _ => Some(v),
    }
}

/// Whether the ExtGState `state` sets the font `font`: its object, or the very dictionary written in
/// the `/Font` array there.
fn sets_font(doc: &Document, state: &Value, font: &Value) -> bool {
    let set = |set: SetFont<'_>| match set {
        SetFont::Object(id) => Some(font.id() == Some(id)),
        SetFont::Direct(Some(array), _) => {
            Some(font.holder() == array && font.path() == [Step::Index(0)])
        }
        SetFont::Direct(None, _) => {
            let inside = font.path().strip_prefix(state.path());
            let item = |path: &[Step]| {
                matches!(path, [Step::Key(key), Step::Index(0)]
                    if key.name().as_bytes() == b"Font")
            };
            Some(font.holder() == state.holder() && inside.is_some_and(item))
        }
    };
    let found = state.dict().and_then(|dict| set_font(doc, dict, set));
    found == Some(true)
}

/// An image with an `/SMask` stream or, of a JPX, `/SMaskInData` above 0 (ISO 32000-2 Table 87, Q.4),
/// read as `ifpdf-flatten` reads it.
fn soft_image(doc: &Document, image: &ifpdf_content::Image) -> bool {
    let ifpdf_content::Src::Value(value) = &image.dict else {
        return false;
    };
    let Some(dict) = value.dict().filter(|_| image.masks.soft) else {
        return false;
    };
    let stream = |id: ObjId| {
        matches!(doc.follow(id), Ok(ifpdf_model::Chain::End(end))
            if matches!(doc.get(end), Ok(Some(p)) if matches!(p.body, Body::Stream(_))))
    };
    dict.get(b"SMask")
        .and_then(Object::as_ref_id)
        .is_some_and(stream)
        || image.filters.last().map(Name::as_bytes) == Some(b"JPXDecode")
            && dict
                .get(b"SMaskInData")
                .and_then(|v| ifpdf_content::edit::resolve(doc, v).ok()?)
                .as_ref()
                .and_then(number)
                .is_some_and(|v| v > 0.0)
}

/// Pair check: the true mode is 2 or 6 and the draws are in modes 0 and 1 (tiling-pattern fill):
/// each draw of mode 1 repeats the previous draw of mode 0 (`same`: codes and M in order) and is
/// dropped. Otherwise only the draws in the true mode. A violation is the text of a refusal.
///
fn pairs<T>(
    draws: Vec<T>,
    mode: u8,
    mode_of: impl Fn(&T) -> u8,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Vec<T>, String> {
    let mut out: Vec<T> = Vec::with_capacity(draws.len());
    let mut open = false;
    for d in draws {
        match mode_of(&d) {
            m if m == mode && !open => out.push(d),
            0 if matches!(mode, 2 | 6) && !open => {
                out.push(d);
                open = true;
            }
            1 if open => {
                if !out.last().is_some_and(|z| same(z, &d)) {
                    return Err(format!(
                        "mode {mode}: stroke painting does not repeat fill painting"
                    ));
                }
                open = false;
            }
            m => {
                return Err(format!(
                    "mode {mode}: painting in mode {m} is out of the 'fill, stroke' order"
                ));
            }
        }
    }
    if open {
        return Err(format!("mode {mode}: fill painting without stroke"));
    }
    Ok(out)
}

/// The segments in which two boxes intersect (sort by x0 and a sweep; at most [`BOX_PAIRS`]
/// comparisons, `spent` counts those of the document). An intersection of two segments or a search
/// over the limit is the reason of a refusal.
fn overlap(
    boxes: &mut [([f64; 4], usize)],
    spent: &mut usize,
) -> Result<BTreeSet<usize>, &'static str> {
    boxes.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    let one = boxes.windows(2).all(|w| matches!(w, [a, b] if a.1 == b.1));
    let mut found = BTreeSet::new();
    let mut pairs = 0usize;
    for (i, (a, segment)) in boxes.iter().enumerate() {
        for (b, other) in boxes.iter().skip(i + 1) {
            if b[0] > a[2] {
                break;
            }
            pairs += 1;
            *spent = spent.saturating_add(1);
            if pairs > BOX_PAIRS || *spent > BOX_PAIRS_ALL {
                return Err("too many glyphs to compare");
            }
            if b[1] <= a[3] && a[1] <= b[3] {
                if segment != other {
                    return Err("the glyphs differ in state");
                }
                found.insert(*segment);
                if one {
                    return Ok(found);
                }
            }
        }
    }
    Ok(found)
}

/// Two pieces are the same; `spent` counts the comparisons.
fn same_piece(a: &Piece, b: &Piece, spent: &mut usize) -> bool {
    *spent = spent.saturating_add(1);
    match (a, b) {
        (Piece::Path(o, m, p), Piece::Path(q, n, r)) => p == r && m == n && o.key == q.key,
        (Piece::Clip(x), Piece::Clip(y)) => {
            x.len() == y.len()
                && x.iter().zip(y).all(|((o, m), (q, n))| {
                    *spent = spent.saturating_add(1);
                    m == n && o.key == q.key
                })
        }
        (Piece::Group(i, x), Piece::Group(j, y)) => {
            i == j && x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_piece(p, q, spent))
        }
        _ => a == b,
    }
}

/// Whether the variants of a place have `site`; `spent` counts the comparisons.
fn known(variants: &[Site], site: &Site, spent: &mut usize) -> bool {
    variants.iter().any(|v| {
        *spent = spent.saturating_add(1);
        v.ctm == site.ctm
            && v.pieces.len() == site.pieces.len()
            && v.pieces
                .iter()
                .zip(&site.pieces)
                .all(|(a, b)| same_piece(a, b, spent))
    })
}

/// The groups among `pieces`.
fn groups(pieces: &[Piece]) -> u64 {
    let groups = pieces.iter().filter(|p| matches!(p, Piece::Group(..)));
    groups.count() as u64
}

/// The least decimal that reads back as the component `v`.
fn component(out: &mut Vec<u8>, v: f64) {
    let text = (0..=17)
        .map(|digits| format!("{v:.digits$}"))
        .find(|t| {
            t.parse::<f64>()
                .ok()
                .and_then(|d| ifpdf_model::Real::new(d).ok())
                .is_some_and(|r| f64::from(r.gs().0) == v)
        })
        .unwrap_or_else(|| format!("{v}"));
    out.extend_from_slice(text.as_bytes());
    out.push(b' ');
}

/// The stroke colour of the `d1` glyphs of a show in the state `st`.
fn ink(st: &GState<'_>) -> Ink {
    let (fill, stroke) = (&st.fill, &st.stroke);
    let operator = match *fill.space {
        ColorSpace::DeviceGray => "G ",
        ColorSpace::DeviceRGB => "RG ",
        ColorSpace::DeviceCMYK => "K ",
        _ => "",
    };
    let device = !operator.is_empty()
        && std::mem::discriminant(&*fill.space) == std::mem::discriminant(&*stroke.space);
    if (device || Arc::ptr_eq(&fill.space, &stroke.space)) && fill.components == stroke.components {
        return Ink::Same;
    }
    if operator.is_empty() {
        return Ink::Refused(match *fill.space {
            ColorSpace::CalGray(_) => "CalGray",
            ColorSpace::CalRGB(_) => "CalRGB",
            ColorSpace::CalCMYK(_) => "CalCMYK",
            ColorSpace::Lab(_) => "Lab",
            ColorSpace::IccBased { .. } => "ICCBased",
            ColorSpace::Indexed { .. } => "Indexed",
            ColorSpace::Separation { .. } => "Separation",
            ColorSpace::DeviceN { .. } => "DeviceN",
            _ => "Pattern",
        });
    }
    let mut out = Vec::new();
    for v in fill.components.iter() {
        component(&mut out, *v);
    }
    out.extend_from_slice(operator.as_bytes());
    Ink::Set(Arc::new(out))
}

/// Why a `gs` after `d1` is not written: the key that refuses it, or a limit.
enum Refused {
    Key(String),
    Limit(Error),
}

/// The operators written for a `gs` after `d1`. Their bytes are held against the limit before they
/// are made: a number takes its lexeme from the source, and one long real may stand behind every
/// dash of a `/D`.
struct Line<'a> {
    doc: &'a Document,
    bytes: Vec<u8>,
    /// What `Limits::memory` has left for them.
    left: usize,
    /// `Limits::memory`.
    limit: usize,
    /// [`Collected::resolved`].
    resolved: &'a mut usize,
}

impl Line<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        if bytes.len() > self.left.saturating_sub(self.bytes.len()) {
            return Err(Refused::Limit(Error::limit("memory", self.limit as u64)));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn resolve(&mut self, o: &Object) -> Result<Option<Object>, Refused> {
        *self.resolved = self.resolved.saturating_add(1);
        if *self.resolved > RESOLVED {
            return Err(Refused::Limit(Error::limit("resolves", RESOLVED as u64)));
        }
        ifpdf_content::edit::resolve(self.doc, o).map_err(|e| Refused::Key(e.to_string()))
    }

    /// The operator of a line key of an ExtGState (Table 57), the numbers as in the source. A value
    /// out of the range of ISO 32000-2, where the key and the operator may part, is refused.
    fn operator(&mut self, key: &str, value: &Object) -> Result<(), Refused> {
        let wrong = || Refused::Key(format!("/{key} of a value that no operator repeats"));
        let within = |v: &Object, low: f64, high: f64| {
            number(v)
                .filter(|n| (low..=high).contains(n))
                .ok_or_else(wrong)
        };
        let (low, high, operator) = match (key, value) {
            ("LW", _) => (0.0, f64::MAX, " w\n"),
            ("LC", Object::Int(_)) => (0.0, 2.0, " J\n"),
            ("LJ", Object::Int(_)) => (0.0, 2.0, " j\n"),
            ("ML", _) => (1.0, f64::MAX, " M\n"),
            ("FL", _) => (0.0, 100.0, " i\n"),
            ("D", Object::Array(pair)) => {
                let [dashes, phase] = pair.as_slice() else {
                    return Err(wrong());
                };
                let Some(Object::Array(dashes)) = self.item(dashes, wrong)? else {
                    return Err(wrong());
                };
                self.put(b"[")?;
                let mut long = dashes.is_empty();
                for (i, dash) in dashes.iter().enumerate() {
                    let dash = self.item(dash, wrong)?.ok_or_else(wrong)?;
                    long |= within(&dash, 0.0, f64::MAX)? > 0.0;
                    if i > 0 {
                        self.put(b" ")?;
                    }
                    self.put(&lexeme(&dash).ok_or_else(wrong)?)?;
                }
                if !long {
                    return Err(wrong());
                }
                self.put(b"] ")?;
                let phase = self.item(phase, wrong)?.ok_or_else(wrong)?;
                within(&phase, 0.0, f64::MAX)?;
                self.put(&lexeme(&phase).ok_or_else(wrong)?)?;
                return self.put(b" d\n");
            }
            _ => return Err(wrong()),
        };
        within(value, low, high)?;
        self.put(&lexeme(value).ok_or_else(wrong)?)?;
        self.put(operator.as_bytes())
    }

    /// [`Line::resolve`] inside the value of a key: what cannot be read is a wrong value of the key.
    fn item(&mut self, o: &Object, wrong: impl Fn() -> Refused) -> Result<Option<Object>, Refused> {
        self.resolve(o).map_err(|e| match e {
            Refused::Key(_) => wrong(),
            limit => limit,
        })
    }
}

/// What is written for a `gs` after `d1` (8.6.8, Table 111 ignore the keys of colour and of
/// transparency): `None` it stays as it is, else the operators of its line keys (none: it is cut like
/// a colour operator), put into the empty `out`.
fn d1_state(dict: &Dict, mut out: Line<'_>) -> Result<Option<Vec<u8>>, Refused> {
    let (mut line, mut cut) = (Vec::new(), None);
    for (k, v) in dict.iter() {
        match k.as_bytes() {
            b"Type" => {}
            b"LW" | b"LC" | b"LJ" | b"ML" | b"D" | b"FL" | b"SM" | b"SA" => line.push((k, v)),
            b"BM" | b"CA" | b"ca" | b"SMask" | b"AIS" | b"TK" | b"TR" | b"TR2" | b"HT" | b"BG"
            | b"BG2" | b"UCR" | b"UCR2" | b"UseBlackPtComp" => cut = Some(k),
            other => {
                return Err(Refused::Key(format!("/{}", ifpdf_cos::quote(other))));
            }
        }
    }
    let Some(cut) = cut else {
        return Ok(None);
    };
    for (k, v) in line {
        let name = String::from_utf8_lossy(k.as_bytes());
        if name == "SA" {
            let cut = String::from_utf8_lossy(cut.as_bytes());
            return Err(Refused::Key(format!(
                "/SA beside /{cut}: no operator sets it"
            )));
        }
        // `sh` is ignored here, so `SM` has nothing to act on.
        if name == "SM" {
            continue;
        }
        // `None` is an absent key.
        if let Some(value) = out.resolve(v)? {
            out.operator(&name, &value)?;
        }
    }
    Ok(Some(out.bytes))
}

/// A resource category in a pass over a glyph: its dictionary and each name in it are read once.
struct Named<'a> {
    category: Entries<'a>,
    /// The bytes that stand in place of the operator with the name; `None`: it stays. A name that
    /// refuses the glyph ends the pass.
    names: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
}

/// The dictionary `key` of the resources `of` a glyph, read when it is asked.
struct Entries<'a> {
    doc: &'a Document,
    of: Option<&'a Dict>,
    key: &'static [u8],
    dict: OnceCell<Option<DictRef<'a>>>,
}

impl<'a> Named<'a> {
    fn new(doc: &'a Document, of: Option<&'a Dict>, key: &'static [u8]) -> Self {
        let dict = OnceCell::new();
        Named {
            category: Entries { doc, of, key, dict },
            names: BTreeMap::new(),
        }
    }
}

impl Entries<'_> {
    /// The resource `name` that is a dictionary or a stream, with its object if it is one.
    fn get(&self, name: &[u8]) -> Option<(Option<ObjId>, DictRef<'_>)> {
        let read = || dict_at(self.doc, self.of?.get(self.key)?);
        match self.dict.get_or_init(read).as_ref()?.get(name)? {
            Object::Ref(id) => {
                let end = end(self.doc, *id)?;
                Some((Some(end), dict_in(self.doc, end)?))
            }
            found => Some((None, dict_at(self.doc, found)?)),
        }
    }
}

/// What stands against `Do` of the form `form` after `d1`: an operator that names a resource or
/// sets a colour, or a transparency group. A form without them paints with the colour and the line
/// of the call whatever stands around it, so it is called as it is.
fn d1_form(doc: &Document, form: ObjId, dict: &Dict) -> Result<Option<String>, ifpdf_model::Error> {
    use ifpdf_content::edit::{resolve, resolve_dict};
    if let Some(group) = dict.get(b"Group")
        && let Some(group) = resolve_dict(doc, group)?
        && let Some(kind) = group.get(b"S")
        && resolve(doc, kind)?.as_ref().and_then(Object::as_name) == Some(b"Transparency")
    {
        return Ok(Some("/Group".into()));
    }
    let mut why = None;
    each_operator(doc, OpTarget::Stream(form), &mut |o| {
        let against = match o.name.as_slice() {
            b"CS" | b"cs" | b"SC" | b"SCN" | b"sc" | b"scn" | b"G" | b"g" | b"RG" | b"rg"
            | b"K" | b"k" | b"ri" | b"sh" | b"gs" | b"Do" | b"BT" | b"Tf" => true,
            b"BI" => !inline_flag(&o, b"IM") && !inline_flag(&o, b"ImageMask"),
            _ => false,
        };
        if against {
            why = Some(String::from_utf8_lossy(&o.name).into_owned());
        }
        !against
    })?;
    Ok(why)
}

pub(crate) fn mul(a: &[f64; 6], b: &[f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn font_kind(fonts: &mut Fonts<'_, '_>, font: &Arc<Font>) -> String {
    match (font.kind, fonts.program(font).map(|p| p.format)) {
        (FontKind::Type3, _) => "Type3".into(),
        (FontKind::Type0, Ok(Format::TrueType)) => "CIDTrueType".into(),
        (FontKind::Type0, _) => "CIDCFF".into(),
        (_, Ok(Format::TrueType)) => "TrueType".into(),
        (_, Ok(Format::Type1)) => "Type1".into(),
        _ => "CFF".into(),
    }
}

/// Bytes of a number operand as in the source.
fn lexeme(o: &Object) -> Option<Cow<'_, [u8]>> {
    match o {
        Object::Int(i) => Some(Cow::Owned(i.to_string().into_bytes())),
        Object::Real(r) => Some(Cow::Borrowed(r.lexeme())),
        _ => None,
    }
}

/// The same operand with the sign changed, the digits as bytes of the source.
fn negated(o: &Object) -> Option<Vec<u8>> {
    let l = lexeme(o)?;
    if l.iter().all(|b| matches!(b, b'0' | b'.' | b'-' | b'+')) {
        return Some(b"0".to_vec());
    }
    Some(match l.split_first() {
        Some((b'-', rest)) => rest.to_vec(),
        Some((b'+', rest)) => [b"-".as_slice(), rest].concat(),
        _ => [b"-".as_slice(), &*l].concat(),
    })
}

/// Number of an operand.
pub(crate) fn number(o: &Object) -> Option<f64> {
    match o {
        Object::Int(i) => Some(*i as f64),
        Object::Real(r) => Some(r.value()),
        _ => None,
    }
}

/// Colour space `cs`/`CS`, `/CS` or `/ColorSpace` in `BI` is a resource name (§8.9.7, table
/// 91): not `Device*`, `G`, `RGB`, `CMYK`, `Pattern`.
fn res_space(o: &Object) -> bool {
    o.as_name().is_some_and(|n| {
        !n.starts_with(b"Device") && !matches!(n, b"G" | b"RGB" | b"CMYK" | b"Pattern")
    })
}

/// Inverse matrix; a degenerate one is `None`.
fn invert(m: &[f64; 6]) -> Option<[f64; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    Some([
        m[3] / det,
        -m[1] / det,
        -m[2] / det,
        m[0] / det,
        (m[2] * m[5] - m[3] * m[4]) / det,
        (m[1] * m[4] - m[0] * m[5]) / det,
    ])
}

/// Whether the glyph matrix `m` under the text matrix `tm` has no inverse: such a glyph draws nothing
/// (ISO 32000-2, 8.3.4, NOTE 3, leaves it open; gs draws none). `m` alone has gone through the page
/// matrix and back, so a `Tm` of rank 1 can leave a determinant that is not 0.
fn flat(m: &[f64; 6], tm: &[f64; 6]) -> bool {
    let det = |m: &[f64; 6]| m[0] * m[3] - m[1] * m[2];
    det(m) == 0.0 || det(tm) == 0.0
}

/// Box `b` after matrix `m`.
pub(crate) fn boxed(b: [f64; 4], m: &[f64; 6]) -> [f64; 4] {
    let pts = [[b[0], b[1]], [b[0], b[3]], [b[2], b[1]], [b[2], b[3]]]
        .map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
    let mut r = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for [x, y] in pts {
        r = [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)];
    }
    r
}

fn grown(b: [f64; 4], pad: f64) -> [f64; 4] {
    [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad]
}

fn union(a: Option<[f64; 4]>, b: [f64; 4]) -> [f64; 4] {
    a.map_or(b, |a| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// Refusal of the place of a Type 3 show: a pattern in the colour, a stream without its own
/// `/Resources`. Called by both `record` (before the lexical pass of the glyph) and
/// `build_type3`.
fn t3_refusal(pattern: bool, own: bool) -> Option<&'static str> {
    if pattern {
        Some(
            "pattern in the fill or stroke colour: the colour is chosen by the glyph, the pattern in the form is not checked",
        )
    } else if !own {
        Some("showing stream has no /Resources of its own: the form cannot be named")
    } else {
        None
    }
}

/// The operators of Tables 103 and 105 to 107: they change no colour, transparency or overprint.
fn text_operator(name: &[u8]) -> bool {
    matches!(
        name,
        b"Tc"
            | b"Tw"
            | b"Tz"
            | b"TL"
            | b"Tf"
            | b"Tr"
            | b"Ts"
            | b"BT"
            | b"ET"
            | b"Td"
            | b"TD"
            | b"Tm"
            | b"T*"
            | b"Tj"
            | b"TJ"
            | b"'"
            | b"\""
    )
}

/// The index of a form in a piece.
fn small(index: usize) -> Result<u32, Error> {
    u32::try_from(index).map_err(|_| Error::limit("forms", u64::from(u32::MAX)))
}

/// Flag `true` in the dictionary of an inline image.
fn inline_flag(o: &OpRecord, key: &[u8]) -> bool {
    o.inline
        .as_ref()
        .and_then(|i| i.dict.as_ref())
        .and_then(|d| d.get(key))
        .is_some_and(|v| matches!(v, Object::Bool(true)))
}

/// The text of a refusal to keep for the next that asks, its bytes charged. Without a list `e` ends the
/// run, and so does a limit in any: then it is given back.
fn kept(
    e: Error,
    chosen: &mut Option<Chosen>,
    charge: &impl Fn(usize) -> Result<(), Error>,
) -> Result<Arc<str>, Error> {
    let Some(chosen) = chosen.as_mut().filter(|_| e.code != codes::LIMIT) else {
        return Err(e);
    };
    let (why, bytes) = chosen.text(&e.text);
    charge(bytes)?;
    Ok(why)
}

impl<'d, 'l, 'c> Pass<'d, 'l, 'c> {
    pub fn new(
        doc: &'d Document,
        fonts: Fonts<'d, 'l>,
        plan: &'c TextPaths,
        limits: &'c crate::Limits,
        page: usize,
        out: &'c mut Collected,
        report: &'c mut Report,
    ) -> Self {
        Pass {
            doc,
            fonts,
            plan,
            limits,
            page,
            out,
            report,
            error: None,
            draws: Vec::new(),
            drawn: 0,
            of_fonts: OfFonts::default(),
            own: BTreeMap::new(),
            text: None,
            xobject: None,
            extgstate: None,
            objects: Vec::new(),
            open: None,
            callers: Vec::new(),
            held_below: 0,
            font_name: Vec::new(),
            t3_names: BTreeMap::new(),
            pending: None,
            glyph_calls: Vec::new(),
            refused: None,
            unread: None,
            settled: Vec::new(),
        }
    }

    fn place(&self, span: &Span, op: &[u8]) -> Place {
        Place {
            page: self.page,
            stream: Some(span.from.stream.id()),
            offset: Some(span.from.offset),
            operator: Some(String::from_utf8_lossy(op).into_owned()),
        }
    }

    fn fail(&mut self, e: Error) -> Flow {
        if self.error.is_none() {
            self.error = Some(e);
        }
        Flow::Stop
    }

    fn site(&mut self, span: Span, pieces: Vec<Piece>, ctm: f64) -> Result<(), Error> {
        let stream = span.from.stream.id();
        let site = Site { pieces, ctm };
        self.report.knockout_groups += groups(&site.pieces);
        if self.out.chosen.is_some() {
            self.settled.push((span, site));
            return Ok(());
        }
        let variants = self
            .out
            .sites
            .entry(stream)
            .or_default()
            .entry(span)
            .or_default();
        let spent = &mut self.out.compared;
        let known = known(variants, &site, spent);
        if *spent > COMPARED {
            return Err(Error::limit("comparisons", COMPARED as u64));
        }
        if !known {
            // The check is before the place is saved.
            let weight = weight(&site.pieces).saturating_add(PIECE);
            self.out.memory = self.out.memory.saturating_add(weight);
            if self.out.memory > self.limits.memory {
                return Err(Error::limit("memory", self.limits.memory as u64));
            }
            variants.push(site);
        }
        Ok(())
    }

    /// Whether the stream of a show has its own `/Resources`, by the rule by which the forms are
    /// entered (the `/Contents` parts take the resources of the page).
    fn own_resources(&mut self, stream: Option<StreamRef>) -> bool {
        let Some(stream) = stream else {
            return true;
        };
        if matches!(stream, StreamRef::Contents { .. }) {
            return true;
        }
        let doc = self.doc;
        *self
            .own
            .entry(stream.id())
            .or_insert_with(|| match doc.get(stream.id()) {
                Ok(Some(p)) => match &p.body {
                    Body::Stream(_) => stream_holder(doc, stream.id(), None).is_some(),
                    Body::Object(_) => true,
                },
                _ => true,
            })
    }

    /// Bytes the open stream holds (an estimate): its draws and its text object.
    fn held(&self) -> usize {
        RECORD
            .saturating_mul(self.drawn)
            .saturating_add(self.text.as_ref().map_or(0, TextObject::held))
    }

    /// The draws of a show accumulate until its operator, the clip outlines and the shows of an
    /// object under `TK` and transparency until `ET`: their memory is in the collection limit
    /// already on the way, otherwise a show of 2^28 glyphs or 10^6 short shows of mode 7 would eat
    /// the memory before the first check.
    fn hold(&self) -> Result<(), Error> {
        let held = self
            .held()
            .saturating_add(RECORD)
            .saturating_add(self.held_below);
        if self.out.memory.saturating_add(held) > self.limits.memory {
            return Err(Error::limit("memory", self.limits.memory as u64));
        }
        Ok(())
    }

    fn outline(&mut self, font: &Arc<Font>, code: u32) -> Result<Option<Arc<Outline>>, Error> {
        let again = |why: &Arc<str>| Error::new(codes::FONT, &**why);
        let known = self.of_fonts.of(font, &mut self.fonts);
        if let Some(known) = known.outlines.get(&code) {
            return known.clone().map_err(|why| again(&why));
        }
        #[cfg(test)]
        {
            self.out.outlines_read += 1;
        }
        let o = match self.fonts.outline(font, code) {
            Ok(o) => o.map(Arc::new),
            Err(r) => {
                let why = self.refused(r)?;
                let error = again(&why);
                let known = self.of_fonts.of(font, &mut self.fonts);
                known.outlines.insert(code, Err(why));
                return Err(error);
            }
        };
        // Outline points (`Outline::points`) are in the same limit: an outline in the cache holds
        // them even if the show does not write them.
        if let Some(o) = &o {
            self.out.segments += o.segments.len() + o.points.len();
            if self.out.segments > self.limits.segments {
                return Err(Error::limit("segments", self.limits.segments as u64));
            }
        }
        let known = self.of_fonts.of(font, &mut self.fonts);
        known.outlines.insert(code, Ok(o.clone()));
        Ok(o)
    }

    /// The glyph of `code` has no outline for its FontMatrix alone (`Fonts::flat_outline`).
    fn flat_outline(&mut self, font: &Arc<Font>, code: u32) -> Result<bool, Error> {
        if self.outline(font, code)?.is_some() {
            return Ok(false);
        }
        let known = self.of_fonts.of(font, &mut self.fonts);
        if let Some(known) = known.flat.get(&code) {
            return known.clone().map_err(|why| Error::new(codes::FONT, &*why));
        }
        let flat = match self.fonts.flat_outline(font, code) {
            Ok(flat) => Ok(flat),
            Err(r) => Err(self.refused(r)?),
        };
        let known = self.of_fonts.of(font, &mut self.fonts);
        known.flat.insert(code, flat.clone());
        flat.map_err(|why| Error::new(codes::FONT, &*why))
    }

    /// With a list, the text of a refusal of a glyph, for the next show that asks. Without one the
    /// refusal ends the run, as a limit does in any: an error.
    fn refused(&mut self, refusal: Refusal) -> Result<Arc<str>, Error> {
        let e = match refusal {
            Refusal::Limit { what, limit } => return Err(Error::limit(what, limit)),
            r => Error::new(codes::FONT, r.to_string()),
        };
        let Some(chosen) = self.out.chosen.as_mut() else {
            return Err(e);
        };
        let (why, bytes) = chosen.text(&e.text);
        self.charge(bytes)?;
        Ok(why)
    }

    /// Count of the glyphs of a show by font kind and mode.
    fn tally(&mut self, font: &Arc<Font>, mode: u8, n: u64) {
        let kind = font_kind(&mut self.fonts, font);
        *self.report.glyphs.entry((kind, mode)).or_default() += n;
    }

    /// The key of a Type 3 font: its object, or the holder and the name of its dictionary, looked for
    /// once. Where it has none, that of the last `Tf` is taken.
    fn t3_key(&mut self, font: &Font) -> Result<T3Key, Error> {
        if let Some(id) = font.value.id() {
            return Ok(T3Key::Object(id));
        }
        let holder = font.value.holder();
        let name = match &self.out.t3_font(&font.value, self.limits)?.name {
            Some(name) => name.clone(),
            None => {
                let doc = self.doc;
                let in_holder = dict_in(doc, holder);
                let of = in_holder.as_deref();
                let resources = of
                    .and_then(|d| d.get(b"Resources"))
                    .and_then(|o| dict_at(doc, o));
                let name = match font.value.dict() {
                    Some(want) => direct_name(
                        want,
                        &[
                            fonts_in(doc, resources.as_deref()),
                            fonts_in(doc, of),
                            of.map(DictRef::Direct),
                        ],
                        &mut self.out.compared,
                    )?,
                    None => None,
                };
                self.out.t3_font(&font.value, self.limits)?.name = Some(name.clone());
                name
            }
        };
        let name = name.unwrap_or_else(|| Name::new(self.font_name.clone()));
        Ok(T3Key::Direct(holder, name))
    }

    /// The `/FontMatrix` and the `/Resources` of a Type 3 font for its forms; `None` without the first.
    fn t3_source(&mut self, font: &Font) -> Result<Option<Arc<Type3Source>>, Error> {
        if let Some(source) = &self.out.t3_font(&font.value, self.limits)?.source {
            return Ok(source.clone());
        }
        let doc = self.doc;
        let dict = font.value.dict();
        let matrix = dict.and_then(|d| d.get(b"FontMatrix"));
        let parsed = match matrix {
            Some(Object::Ref(id)) => match doc.follow(*id).map_err(|e| Error::model(&e))? {
                Chain::End(end) => doc.get(end).map_err(|e| Error::model(&e))?,
                Chain::Loop(_) => None,
            },
            _ => None,
        };
        let matrix = match (matrix, parsed.as_deref().map(|p| &p.body)) {
            (Some(Object::Ref(_)), Some(Body::Object(object))) => Some(object),
            (Some(Object::Ref(_)), _) => None,
            (matrix, _) => matrix,
        };
        let matrix = matrix.filter(|o| !matches!(o, Object::Null));
        let resources = dict.and_then(|d| d.get(b"Resources"));
        self.charge(copy_weight(matrix.into_iter().chain(resources)))?;
        let source = matrix.map(|matrix| {
            Arc::new(Type3Source {
                matrix: matrix.clone(),
                resources: resources.cloned(),
            })
        });
        self.out.t3_font(&font.value, self.limits)?.source = Some(source.clone());
        Ok(source)
    }

    /// Lexical pass over the `CharProcs` stream `proc` of font `font`: the first operator, names
    /// without `/Resources`, `sh` without `/BBox` in `d0`, what is cut out and the refusals of
    /// `d1`, text, `BI` with a resource name. Records one by one (`each_operator`): memory does not
    /// grow with the number of operators; `PIECE` per pass, per each name read ([`Named`]) and per
    /// each cut piece, with the bytes of the name and of what is written, goes into
    /// `Limits::memory` on the way. `d0` or `d1` not first is a refusal (table 110); `Tf` is a
    /// refusal of item 8, like `BT`.
    ///
    fn lex(&mut self, font: &Font, proc: ObjId) -> Result<Lex, Error> {
        #[cfg(test)]
        {
            self.out.lexed += 1;
        }
        let memory = Cell::new(self.out.memory.saturating_add(PIECE));
        let mut resolved = self.out.resolved;
        let mut inner = std::mem::take(&mut self.out.t3_inner);
        let mut chosen = self.out.chosen.take();
        let lex = self.read_glyph(font, proc, &memory, &mut resolved, &mut inner, &mut chosen);
        // With a list a refusal ends no run: what the pass has read stays counted and known.
        self.out.memory = memory.get();
        self.out.resolved = resolved;
        self.out.t3_inner = inner;
        self.out.chosen = chosen;
        lex
    }

    /// The pass of [`Pass::lex`], with the counts and the forms it shares with the others.
    fn read_glyph(
        &self,
        font: &Font,
        proc: ObjId,
        memory: &Cell<usize>,
        resolved: &mut usize,
        inner: &mut BTreeMap<ObjId, Against>,
        chosen: &mut Option<Chosen>,
    ) -> Result<Lex, Error> {
        let doc = self.doc;
        let page = self.page;
        let limit = self.limits.memory;
        let res_obj = font.value.dict().and_then(|d| d.get(b"Resources"));
        let res = res_obj.and_then(|r| dict_at(doc, r));
        let named = |key: &'static [u8]| Named::new(doc, res.as_deref(), key);
        let mut states = named(b"ExtGState");
        let (mut xobjects, mut shadings) = (named(b"XObject"), named(b"Shading"));
        let at = |o: Option<&OpRecord>, why: &str| {
            Error::at(
                codes::NOT_READY,
                format!("Type 3 glyph: {why}"),
                Place {
                    page,
                    stream: Some(proc),
                    offset: Some(o.map_or(0, |o| o.span.from.offset)),
                    operator: o.map(|o| ifpdf_cos::quote(&o.name)),
                },
            )
        };
        // `None` means the first operator has not come yet; `Some(None)` is `d0`.
        let mut d1: Option<Option<[f64; 4]>> = None;
        let mut cut: Vec<(u64, u64, Vec<u8>)> = Vec::new();
        let charge = |bytes: usize| {
            memory.set(memory.get().saturating_add(PIECE).saturating_add(bytes));
            if memory.get() > limit {
                return Err(Error::limit("memory", limit as u64));
            }
            Ok(())
        };
        let keep = |read: &mut Named<'_>, name: &[u8], instead: Option<Vec<u8>>| {
            charge(name.len() + instead.as_ref().map_or(0, Vec::len))?;
            read.names.insert(name.to_vec(), instead);
            Ok(())
        };
        let mut step = |o: &OpRecord| -> Result<(), Error> {
            let n = o.name.as_slice();
            let name = o.operands.first().and_then(Object::as_name);
            let span = (o.span.from.offset, o.span.to.offset);
            let Some(frame) = d1 else {
                d1 = Some(match n {
                    b"d0" => None,
                    b"d1" => {
                        let v: Vec<f64> = o.operands.iter().filter_map(number).collect();
                        let &[_, _, x0, y0, x1, y1] = v.as_slice() else {
                            return Err(at(Some(o), "d1 operands"));
                        };
                        Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
                    }
                    _ => {
                        return Err(at(
                            Some(o),
                            "first operator is not d0 and not d1 (Table 110: 'as its first operator')",
                        ));
                    }
                });
                cut.push((span.0, span.1, Vec::new()));
                return charge(0);
            };
            if matches!(n, b"d0" | b"d1") {
                return Err(at(
                    Some(o),
                    "d0 or d1 is not the first operator (Table 110: only the first)",
                ));
            }
            let bi_space = n == b"BI"
                && o.inline
                    .as_ref()
                    .and_then(|i| i.dict.as_ref())
                    .and_then(|d| d.get(b"CS").or_else(|| d.get(b"ColorSpace")))
                    .is_some_and(res_space);
            let calls = match n {
                b"Do" | b"gs" | b"sh" | b"Tf" => o.operands.iter().any(|x| x.as_name().is_some()),
                b"scn" | b"SCN" => o.operands.last().is_some_and(|x| x.as_name().is_some()),
                b"BDC" | b"DP" => o.operands.get(1).is_some_and(|x| x.as_name().is_some()),
                b"cs" | b"CS" => o.operands.first().is_some_and(res_space),
                _ => bi_space,
            };
            if matches!(n, b"BT" | b"Tf") {
                return Err(at(
                    Some(o),
                    &format!(
                        "text inside a glyph ({}): it inherits the showing state, and the form is one",
                        String::from_utf8_lossy(n)
                    ),
                ));
            }
            if bi_space {
                return Err(at(Some(o), "BI with a colour space resource name"));
            }
            if calls && res_obj.is_none() {
                return Err(at(
                    Some(o),
                    "font has no /Resources, and the glyph calls a resource name (Table 110)",
                ));
            }
            if frame.is_some() {
                match n {
                    b"gs" => {
                        let refuse = |why: String| {
                            at(Some(o), &format!("d1: operator gs with {why} (§8.6.8)"))
                        };
                        let absent = || refuse("a name not in /Resources".into());
                        let name = name.ok_or_else(absent)?;
                        if !states.names.contains_key(name) {
                            let (_, state) = states.category.get(name).ok_or_else(absent)?;
                            let out = Line {
                                doc,
                                bytes: Vec::new(),
                                left: limit.saturating_sub(memory.get().saturating_add(PIECE)),
                                limit,
                                resolved: &mut *resolved,
                            };
                            let line = d1_state(&state, out).map_err(|e| match e {
                                Refused::Limit(e) => e,
                                Refused::Key(why) => refuse(why),
                            })?;
                            drop(state);
                            keep(&mut states, name, line)?;
                        }
                        if let Some(Some(line)) = states.names.get(name) {
                            charge(line.len())?;
                            cut.push((span.0, span.1, line.clone()));
                        }
                    }
                    b"CS" | b"cs" | b"SC" | b"SCN" | b"sc" | b"scn" | b"G" | b"g" | b"RG"
                    | b"rg" | b"K" | b"k" | b"ri" | b"sh" => {
                        cut.push((span.0, span.1, Vec::new()));
                        charge(0)?;
                    }
                    b"BI" if !inline_flag(o, b"IM") && !inline_flag(o, b"ImageMask") => {
                        cut.push((span.0, span.1, Vec::new()));
                        charge(0)?;
                    }
                    b"Do" => {
                        if let Some(name) = name
                            && !xobjects.names.contains_key(name)
                        {
                            let x = xobjects.category.get(name);
                            let is = |x: &Dict, kind: &[u8]| {
                                x.get(b"Subtype").and_then(Object::as_name) == Some(kind)
                            };
                            let stays = match &x {
                                Some((id, x)) if is(x, b"Form") => {
                                    let Some(id) = *id else {
                                        return Err(at(
                                            Some(o),
                                            "d1: Do of a form that is no object",
                                        ));
                                    };
                                    let why = match inner.entry(id) {
                                        std::collections::btree_map::Entry::Occupied(e) => {
                                            e.into_mut()
                                        }
                                        std::collections::btree_map::Entry::Vacant(e) => {
                                            charge(0)?;
                                            #[cfg(test)]
                                            {
                                                let read = &self.out.inner_read;
                                                read.set(read.get() + 1);
                                            }
                                            let why = d1_form(doc, id, x);
                                            e.insert(match why.map_err(|e| Error::model(&e)) {
                                                Ok(why) => Ok(why),
                                                Err(e) => Err(kept(e, chosen, &charge)?),
                                            })
                                        }
                                    };
                                    match why {
                                        Ok(None) => true,
                                        Ok(Some(why)) => {
                                            return Err(at(
                                                Some(o),
                                                &format!("d1: Do of a form with {why}"),
                                            ));
                                        }
                                        Err(why) => {
                                            return Err(Error::new(codes::NOT_READY, &**why));
                                        }
                                    }
                                }
                                Some((_, x)) => {
                                    matches!(x.get(b"ImageMask"), Some(Object::Bool(true)))
                                }
                                None => false,
                            };
                            drop(x);
                            keep(&mut xobjects, name, (!stays).then(Vec::new))?;
                        }
                        let stays =
                            name.is_some_and(|n| matches!(xobjects.names.get(n), Some(None)));
                        if !stays {
                            cut.push((span.0, span.1, Vec::new()));
                            charge(0)?;
                        }
                    }
                    _ => {}
                }
            } else if n == b"sh" && name.is_none_or(|name| !shadings.names.contains_key(name)) {
                let boxed = |name: &&[u8]| {
                    let found = shadings.category.get(name);
                    found.is_some_and(|(_, d)| d.contains_key(b"BBox"))
                };
                let Some(name) = name.filter(boxed) else {
                    return Err(at(
                        Some(o),
                        "d0: sh without the shading /BBox: the form bounding box cannot be found",
                    ));
                };
                keep(&mut shadings, name, None)?;
            }
            Ok(())
        };
        let mut failed: Option<Error> = None;
        let pass = each_operator(doc, OpTarget::Stream(proc), &mut |o| match step(&o) {
            Ok(()) => true,
            Err(e) => {
                failed = Some(e);
                false
            }
        });
        if let Some(e) = failed {
            return Err(e);
        }
        pass.map_err(|e| Error::model(&e))?;
        let Some(d1) = d1 else {
            return Err(at(
                None,
                "first operator is not d0 and not d1 (Table 110: 'as its first operator')",
            ));
        };
        Ok(Lex { d1, cut })
    }

    /// Drawing inside a Type 3 glyph: the 'draws' flag and what widens the box ([`Pass::widen`]): a
    /// path by its anchor points with the stroke margin w/2·max(miter limit, √2), an image is the unit
    /// square, `sh` is the `/BBox` of the shading, without one the box of the clip. The box of text
    /// comes from [`Pass::build`].
    fn glyph_paint(&mut self, paint: &Paint<'_>) {
        let Some(call) = self.glyph_calls.last_mut() else {
            return;
        };
        if matches!(call.render, 3 | 7) {
            return;
        }
        let st = paint.state;
        let (fills, strokes) = sides(paint);
        let paints = match &paint.kind {
            PaintKind::Text { glyphs, .. } => u32::try_from(glyphs.len()).unwrap_or(u32::MAX),
            _ => 1,
        };
        if !fills && !strokes {
            return;
        }
        call.facts.soft |= call.soft(self.doc, paint);
        call.facts.own_over |=
            call.draws() && !call.over && (st.overprint.fill || st.overprint.stroke);
        if call.quiet == 0 {
            call.facts.paints = call.facts.paints.saturating_add(paints);
            call.facts.strokes |= strokes;
            call.facts.both |= fills && strokes;
        }
        if let Some(proc) = call.proc {
            self.out.t3_drew.insert(proc);
        }
        let mut ctm = st.ctm.exact;
        let user = match &paint.kind {
            PaintKind::Path { path, stroke, .. } => {
                let mut b: Option<[f64; 4]> = None;
                for seg in &path.segments {
                    let pts: &[(f64, f64)] = &match *seg {
                        Segment::Move(x, y) | Segment::Line(x, y) => [(x, y); 3],
                        Segment::Curve(a, b, c, d, e, f) => [(a, b), (c, d), (e, f)],
                        Segment::Rect(x, y, w, h) => [(x, y), (x + w, y + h), (x, y)],
                        Segment::Close => continue,
                    };
                    for &(x, y) in pts {
                        b = Some(union(b, [x, y, x, y]));
                    }
                }
                let pad = if *stroke {
                    st.line.width / 2.0 * st.line.miter.max(std::f64::consts::SQRT_2)
                } else {
                    0.0
                };
                b.map(|b| grown(b, pad))
            }
            PaintKind::Image(_) => Some([0.0, 0.0, 1.0, 1.0]),
            PaintKind::Shading { shading, .. } => {
                let own = shading.dict().and_then(|d| numbers(self.doc, d, b"BBox"));
                match own {
                    Some([x0, y0, x1, y1]) => {
                        Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
                    }
                    None => {
                        ctm = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
                        st.clip_box(FAR).map(|c| [c.left, c.bottom, c.right, c.top])
                    }
                }
            }
            // `build` has the outlines.
            PaintKind::Text { .. } => None,
        };
        if let Some(user) = user {
            self.widen(user, &ctm);
        }
    }

    /// The box `user` under `ctm`, drawn now, widens the drawing box of every open glyph call: what a
    /// nested glyph draws, the outer one draws too. Up to a call that does not draw it on the page, or
    /// draws it in the cell of a pattern, whose path has a box of its own. A box that is not finite
    /// widens nothing.
    fn widen(&mut self, user: [f64; 4], ctm: &[f64; 6]) {
        for call in self.glyph_calls.iter().rev() {
            if !call.draws() || call.cell > 0 {
                break;
            }
            let (Some(proc), Some(inverse)) = (call.proc, call.inverse) else {
                continue;
            };
            let e = boxed(user, &mul(ctm, &inverse));
            if e.iter().all(|v| v.is_finite()) {
                let old = self.out.t3_ext.get(&proc).copied();
                self.out.t3_ext.insert(proc, union(old, e));
            }
        }
    }

    /// Draw of a show (the `paint` event): a record before the operator event.
    fn record_draw(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[ifpdf_content::Glyph],
    ) -> Result<(), Error> {
        let st = paint.state;
        let span = paint.spans.first().copied();
        let (see_fill, see_stroke) = see(st);
        let own = self.own_resources(span.map(|s| s.from.stream));
        self.drawn += glyphs.len();
        self.hold()?;
        // Type 3: refusals of the place of a show, the lexical pass of the glyphs of a show in the
        // drawing modes (before entering the glyph) and the entry into the glyph.
        //
        let t3 = match (font.kind, font.type3.as_ref()) {
            (FontKind::Type3, Some(t)) => {
                let key = self.t3_key(font)?;
                if !matches!(st.text.render, 3 | 7)
                    && let Some(why) = t3_refusal(
                        st.fill.pattern.is_some() || st.stroke.pattern.is_some(),
                        own,
                    )
                {
                    return Err(Error::at(
                        codes::NOT_READY,
                        format!("Type 3: {why}"),
                        Place {
                            page: self.page,
                            stream: span.map(|s| s.from.stream.id()),
                            offset: span.map(|s| s.from.offset),
                            operator: None,
                        },
                    ));
                }
                for g in glyphs.iter().filter(|_| !matches!(st.text.render, 3 | 7)) {
                    let Some(proc) = t.procs.get(&g.code).and_then(|v| v.id()) else {
                        continue;
                    };
                    if t.broken.contains(&g.code) {
                        continue;
                    }
                    let glyph = (key.clone(), proc);
                    match self.out.t3_lex.get(&glyph) {
                        Some(Ok(_)) => continue,
                        Some(Err(why)) => return Err(Error::new(codes::NOT_READY, &**why)),
                        None => {}
                    }
                    let lex = match self.lex(font, proc) {
                        Ok(lex) => Ok(Arc::new(lex)),
                        Err(e) => {
                            self.keep_refusal(glyph, &e)?;
                            return Err(e);
                        }
                    };
                    self.out.t3_lex.insert(glyph, lex);
                }
                self.pending = Call::shown(st, font, glyphs);
                Some((key, ink(st)))
            }
            _ => None,
        };
        self.draws.push(Draw {
            mode: st.text.render,
            font: font.clone(),
            glyphs: glyphs.to_vec(),
            span,
            ctm: st.ctm.exact,
            inverse: st.ctm.inverse(),
            tm: st.text.matrix.exact,
            fill_pattern: st.fill.pattern.is_some(),
            stroke_pattern: st.stroke.pattern.as_ref().map(|p| p.tiling),
            own,
            see_fill,
            see_stroke,
            uneven: st.alpha.fill.clamp(0.0, 1.0) != st.alpha.stroke.clamp(0.0, 1.0),
            shape: st.alpha.is_shape,
            over: [st.overprint.fill, st.overprint.stroke],
            tk: st.text_knockout,
            width: st.line.width,
            miter: st.line.miter.max(1.0),
            join: st.line.join,
            t3,
        });
        Ok(())
    }

    /// With a list, why the pass over a glyph refuses it: for the next show, which does not read it again.
    fn keep_refusal(&mut self, glyph: (T3Key, ObjId), e: &Error) -> Result<(), Error> {
        let Some(chosen) = self.out.chosen.as_mut().filter(|_| e.code != codes::LIMIT) else {
            return Ok(());
        };
        let (why, bytes) = chosen.text(&e.text);
        self.out.t3_lex.insert(glyph, Err(why));
        self.charge(bytes)
    }

    /// Form by key: found or new (`make`), within the `Limits::forms` limit.
    fn form(&mut self, key: FormKey, make: impl FnOnce() -> Form) -> Result<usize, Error> {
        if let Some(&i) = self.out.form_index.get(&key) {
            return Ok(i);
        }
        let i = self.out.forms.len();
        if i >= self.limits.forms {
            return Err(Error::limit("forms", self.limits.forms as u64));
        }
        self.out.form_index.insert(key, i);
        self.out.forms.push(make());
        Ok(i)
    }

    /// The box of a drawn glyph for R12, in the segment of its show.
    fn push_box(&mut self, b: [f64; 4], opaque_over: bool) -> Result<(), Error> {
        if let Some(t) = self.text.as_mut() {
            let segment = t.segment;
            t.boxes.push((b, segment));
            if opaque_over && t.over.last() != Some(&segment) {
                t.over.push(segment);
            }
            self.out.memory += 48;
            if self.out.memory > self.limits.memory {
                return Err(Error::limit("memory", self.limits.memory as u64));
            }
        }
        Ok(())
    }

    /// Pieces of draw `d` in the true mode `mode`.
    fn build(&mut self, d: Draw, mode: u8, show: &mut Show) -> Result<(), Error> {
        let span = d.span;
        let page = self.page;
        let place = move || Place {
            page,
            stream: span.map(|s| s.from.stream.id()),
            offset: span.map(|s| s.from.offset),
            operator: None,
        };
        let font = &d.font;
        let n = d.glyphs.len() as u64;
        // The shown glyph is as for the interpreter: not Type 3 (T17).
        if let Some(t) = self.text.as_mut() {
            t.shown |= n > 0 && font.kind != FontKind::Type3;
        }
        if font.kind == FontKind::Type3 {
            return self.build_type3(d, mode, show);
        }
        if mode == 3 && self.plan.invisible.is_none() {
            return Err(Error::at(
                codes::INVISIBLE,
                "invisible text (mode 3), the invisible field is not set",
                place(),
            ));
        }
        // Invisible text is removed before the embedding check: its outlines are not needed, there
        // is no `unembedded` refusal and no substitution warning for it.
        if mode == 3 {
            debug_assert_eq!(self.plan.invisible, Some(Invisible::Drop));
            self.tally(font, mode, n);
            self.report.dropped += n;
            return Ok(());
        }
        let known = self.of_fonts.of(font, &mut self.fonts);
        if let Some(stands_in) = known.stands_in {
            match self.plan.unembedded {
                None => {
                    let text = match stands_in {
                        StandIn::Absent => "non-embedded font".to_owned(),
                        StandIn::Unread(why) => format!("embedded font that is not read ({why})"),
                    };
                    return Err(Error::at(
                        codes::UNEMBEDDED,
                        format!("{text}, the unembedded field is not set"),
                        place(),
                    ));
                }
                Some(Unembedded::Substitute) if known.told => {}
                Some(Unembedded::Substitute) => {
                    known.told = true;
                    let name = self.fonts.base_font(font).unwrap_or_default();
                    let text = match stands_in {
                        StandIn::Absent => format!("non-embedded /{name}"),
                        StandIn::Unread(why) => format!("embedded /{name} is not read ({why})"),
                    };
                    self.report.warnings.push(ifpdf_model::Warning {
                        code: codes::SUBSTITUTED,
                        text: format!("{text}: substitution outlines"),
                        object: font.value.id(),
                        offset: None,
                    });
                }
            }
        }
        self.tally(font, mode, n);
        let fill = matches!(mode, 0 | 2 | 4 | 6);
        let stroke = matches!(mode, 1 | 2 | 5 | 6);
        let clip = mode >= 4;
        let Some(inv) = d.inverse else {
            self.report.degenerate += n;
            return Ok(());
        };
        let ctm = d.ctm;
        show.ctm = ctm[..4].iter().fold(show.ctm, |m, v| m.max(v.abs()));
        let see = (fill && d.see_fill) || (stroke && d.see_stroke);
        if mode != 7
            && let Some(t) = self.text.as_mut()
        {
            t.tk |= d.tk;
        }
        // The box of a stroking glyph is wider by r = w/2, at `j` 0 by w/2 × the miter limit
        // (§8.4.3.5), in device space by r·√(a² + c²) along x, by r·√(b² + d²) along y (R12).
        let r = if stroke {
            d.width / 2.0 * if d.join == 0 { d.miter } else { 1.0 }
        } else {
            0.0
        };
        let grow = [
            r * (ctm[0] * ctm[0] + ctm[2] * ctm[2]).sqrt(),
            r * (ctm[1] * ctm[1] + ctm[3] * ctm[3]).sqrt(),
        ];
        // Margin of the `/BBox` of a stroke form: w/2 · max(miter limit, √2) (R6).
        let reach = d.width / 2.0 * d.miter.max(std::f64::consts::SQRT_2);
        let fill_in_place = d.fill_pattern || !d.own;
        let stroke_in_place = d.stroke_pattern.is_some() || !d.own;
        // Why a group cannot hold a glyph of this draw.
        let why = if !d.own {
            Some("showing stream has no /Resources of its own")
        } else if d.shape {
            Some("AIS true")
        } else if fill && d.fill_pattern || stroke && d.stroke_pattern.is_some() {
            Some("a pattern in the colour")
        } else if stroke && d.uneven {
            Some(UNEVEN)
        } else if fill && stroke && d.over == [true, true] {
            Some(BOTH)
        } else {
            None
        };
        let opaque_over = !(d.see_fill || d.see_stroke) && d.over != [false, false];
        for g in &d.glyphs {
            show.number += 1;
            let Some(trm) = g.matrix else {
                return Err(Error::at(
                    codes::POSITION,
                    "glyph position is unknown",
                    place(),
                ));
            };
            let m = mul(&trm.exact, &inv);
            if clip
                && self.flat_outline(font, g.code)?
                && let Some(t) = self.text.as_mut()
            {
                t.clip_flat = true;
            }
            // With an invertible CTM (a show at `0 Tf` and `0 Tz` is skipped by the interpreter with a
            // repair). For a clip the glyph would give only outlines (§9.3.6, 'if any'): one without
            // them is not counted.
            if flat(&m, &d.tm) {
                if !clip {
                    self.report.degenerate += 1;
                } else if let Some(o) = self.outline(font, g.code)?
                    && !o.segments.is_empty()
                {
                    self.report.degenerate += 1;
                    if let Some(t) = self.text.as_mut() {
                        t.clip_degenerate += 1;
                    }
                }
                continue;
            }
            let Some(outline) = self.outline(font, g.code)? else {
                continue;
            };
            let segments = !outline.segments.is_empty();
            let points = !outline.points.is_empty();
            // Fill and stroke of a glyph are one group with knockout (§11.7.4.4): a separate `S` of
            // the points would lie as a second object, so such a glyph is a group of its own.
            let grouped = matches!(mode, 2 | 6) && points && (d.see_fill || d.see_stroke);
            if grouped && let Some(why) = why {
                return Err(Error::at(
                    codes::NOT_READY,
                    format!("mode {mode}: glyph points under transparency: {why}"),
                    place(),
                ));
            }
            let draws = (fill && segments) || (stroke && (segments || points));
            if draws && !self.glyph_calls.is_empty() {
                // The walk is at every show: a file may change the matrix at each.
                let spent = &mut self.out.compared;
                *spent = spent.saturating_add(outline.segments.len() + outline.points.len());
                if *spent > COMPARED {
                    return Err(Error::limit("comparisons", COMPARED as u64));
                }
                let b = extent(&outline, &mul(&outline.matrix, &m));
                self.widen(grown(b, if stroke { reach } else { 0.0 }), &ctm);
            }
            if draws && let Some(t) = self.text.as_mut() {
                t.transparent |= see;
                show.why = show.why.or(why);
                if t.tk || d.tk {
                    let dm = mul(&outline.matrix, &trm.exact);
                    let b = outline.bbox;
                    let corners =
                        [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]].map(|p| {
                            [
                                dm[0] * p[0] + dm[2] * p[1] + dm[4],
                                dm[1] * p[0] + dm[3] * p[1] + dm[5],
                            ]
                        });
                    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                    for [x, y] in corners {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                    }
                    self.push_box(
                        [x0 - grow[0], y0 - grow[1], x1 + grow[0], y1 + grow[1]],
                        opaque_over,
                    )?;
                }
            }
            if clip
                && segments
                && let Some(t) = self.text.as_mut()
            {
                t.clip.push(ClipGlyph {
                    outline: outline.clone(),
                    m,
                    ctm,
                });
                self.hold()?;
            }
            let op = match mode {
                0 | 4 if segments => Op::Fill,
                1 | 5 if segments || points => Op::Stroke,
                2 | 6 if segments => Op::FillStroke,
                2 | 6 if points => Op::Stroke,
                _ => continue,
            };
            let in_place = match op {
                Op::Fill => fill_in_place,
                Op::Stroke => stroke_in_place,
                Op::FillStroke => fill_in_place || stroke_in_place,
            };
            if in_place {
                self.report.in_place += 1;
                let om = mul(&outline.matrix, &m);
                show.pieces.push(Piece::Path(outline, om, op));
                continue;
            }
            let index = if op == Op::Fill {
                let o = outline.clone();
                self.form(FormKey::Glyph(outline.key.clone()), move || Form::Glyph(o))?
            } else {
                let linear = [m[0], m[1], m[2], m[3]];
                let key = FormKey::Stroke(
                    outline.key.clone(),
                    linear.map(|v| (v * 1e10).round() as i64),
                    op,
                );
                let o = outline.clone();
                let i = self.form(key, move || {
                    Form::Stroke(Stroke {
                        outline: o,
                        linear,
                        op,
                        ctm: 0.0,
                        reach: 0.0,
                    })
                })?;
                if let Some(Form::Stroke(s)) = self.out.forms.get_mut(i) {
                    s.ctm = ctm[..4].iter().fold(s.ctm, |a, v| a.max(v.abs()));
                    s.reach = s.reach.max(reach);
                }
                i
            };
            let piece = if op == Op::Fill {
                Piece::Form(Shape {
                    form: small(index)?,
                    differs: false,
                    stroke: None,
                    m,
                })
            } else {
                Piece::Stroke(index, [m[4], m[5]])
            };
            show.pieces.push(match span {
                Some(span) if grouped => {
                    let key = FormKey::Group(span.from.stream.id(), span.from.offset, show.number);
                    Piece::Group(self.form(key, || Form::Group)?, vec![piece])
                }
                _ => piece,
            });
        }
        Ok(())
    }

    /// The shows of an object under `TK` and transparency, at its `ET`: the shows of a segment whose
    /// glyphs overlap become one group in the place of the first of them, the rest are written as
    /// they are.
    fn settle(&mut self, t: &mut TextObject) -> Result<(), Error> {
        let place = t.place.clone();
        let refuse = |why: &str| {
            Error::at(
                codes::NOT_READY,
                format!("text knockout (TK, transparency, glyphs overlap): {why}"),
                place.clone(),
            )
        };
        let mut grouped = BTreeSet::new();
        if t.transparent && t.tk {
            grouped = overlap(&mut t.boxes, &mut self.out.pairs).map_err(refuse)?;
            // The object is a group from its first transparent show on: an opaque show in it still
            // knocks out the inks of the glyph below.
            if t.over.iter().any(|s| grouped.contains(s)) {
                return Err(refuse("opaque glyphs under overprint"));
            }
        }
        let mut shows = std::mem::take(&mut t.waiting).into_iter().peekable();
        while let Some(first) = shows.next() {
            let alone = first.turn.as_ref().is_some_and(|turn| !turn.groups);
            if alone || !grouped.contains(&first.segment) {
                self.site(first.span, first.show.pieces, first.show.ctm)?;
                continue;
            }
            let segment = first.segment;
            let mut run = vec![first];
            while let Some(next) = shows.next_if(|w| w.segment == segment) {
                run.push(next);
            }
            let mut ctm = 0.0f64;
            for w in &run {
                if let Some(why) = w.show.why {
                    return Err(refuse(why));
                }
                ctm = ctm.max(w.show.ctm);
            }
            let mut inner = Vec::new();
            let mut head = None;
            for (i, w) in run.iter_mut().enumerate() {
                let (bytes, drawn): (Vec<Piece>, Vec<Piece>) = std::mem::take(&mut w.show.pieces)
                    .into_iter()
                    .partition(|p| matches!(p, Piece::Bytes(_)));
                w.show.pieces = bytes;
                if !drawn.is_empty() && head.is_none() {
                    head = Some(i);
                }
                for p in drawn {
                    match p {
                        Piece::Group(_, v) => inner.extend(v),
                        Piece::Form(s) => inner.push(Piece::Form(self.plain(s)?)),
                        p => inner.push(p),
                    }
                }
            }
            if let Some(w) = head.and_then(|i| run.get_mut(i)) {
                let key = FormKey::Group(w.span.from.stream.id(), w.span.from.offset, 0);
                w.show
                    .pieces
                    .push(Piece::Group(self.form(key, || Form::Group)?, inner));
                w.show.ctm = ctm;
            }
            for w in run {
                self.site(w.span, w.show.pieces, w.show.ctm)?;
            }
        }
        Ok(())
    }

    /// The end of a text object without its `ET`: at a second `BT`, and where its stream ends, the page
    /// or a form. The shows that wait are written as at `ET`.
    fn end_object(&mut self) {
        if let Some(mut t) = self.text.take()
            && self.error.is_none()
            && let Err(e) = self.settle(&mut t)
        {
            self.error = Some(e);
        }
    }

    /// A call of the plain form of a Type 3 glyph in place of its group form: inside a group all is
    /// opaque.
    fn plain(&mut self, mut s: Shape) -> Result<Shape, Error> {
        if let Some(Form::Type3(t)) = self.out.forms.get(s.form as usize)
            && t.group
        {
            let mut t = t.clone();
            t.group = false;
            let key = FormKey::Type3(t.font.clone(), t.proc, false);
            s.form = small(self.form(key, move || Form::Type3(t))?)?;
        }
        Ok(s)
    }

    /// Pieces of a Type 3 show in the true mode `mode`: for a glyph that draws, `q M cm /Name Do
    /// Q`; mode 3 is dropped; mode 7 gives nothing, and nothing goes into the clip (§9.3.6).
    ///
    fn build_type3(&mut self, d: Draw, mode: u8, show: &mut Show) -> Result<(), Error> {
        let span = d.span;
        let page = self.page;
        let place = move || Place {
            page,
            stream: span.map(|s| s.from.stream.id()),
            offset: span.map(|s| s.from.offset),
            operator: None,
        };
        let refuse = |why: &str| Error::at(codes::NOT_READY, format!("Type 3: {why}"), place());
        let font = &d.font;
        let n = d.glyphs.len() as u64;
        if mode == 3 {
            if self.plan.invisible.is_none() {
                return Err(Error::at(
                    codes::INVISIBLE,
                    "invisible text (mode 3), the invisible field is not set",
                    place(),
                ));
            }
            self.tally(font, mode, n);
            self.report.dropped += n;
            return Ok(());
        }
        self.tally(font, mode, n);
        if mode == 7 {
            return Ok(());
        }
        if let Some(why) = t3_refusal(d.fill_pattern || d.stroke_pattern.is_some(), d.own) {
            return Err(refuse(why));
        }
        let (Some(t), Some((key, ink))) = (font.type3.as_ref(), d.t3.as_ref()) else {
            return Ok(());
        };
        let Some(inv) = d.inverse else {
            self.report.degenerate += n;
            return Ok(());
        };
        let ctm = d.ctm;
        show.ctm = ctm[..4].iter().fold(show.ctm, |m, v| m.max(v.abs()));
        // A Type 3 show ignores `Tr`: its glyphs fill and stroke by themselves.
        let transparent = d.see_fill || d.see_stroke;
        if let Some(tx) = self.text.as_mut() {
            tx.tk |= d.tk;
        }
        let boxed_glyphs = self.text.as_ref().is_some_and(|t| t.tk);
        if let Some(id) = font.value.id() {
            self.out.type3_fonts.insert(id);
        }
        let source = self.t3_source(font)?;
        let refuse_glyph =
            |why: &str| Error::at(codes::NOT_READY, format!("Type 3 glyph: {why}"), place());
        for g in &d.glyphs {
            let Some(trm) = g.matrix else {
                return Err(Error::at(
                    codes::POSITION,
                    "glyph position is unknown",
                    place(),
                ));
            };
            let Some(proc) = t.procs.get(&g.code).and_then(|v| v.id()) else {
                continue;
            };
            if t.broken.contains(&g.code) || !self.out.t3_drew.contains(&proc) {
                continue;
            }
            let m = mul(&trm.exact, &inv);
            if flat(&m, &d.tm) {
                self.report.degenerate += 1;
                continue;
            }
            let Some(Ok(lex)) = self.out.t3_lex.get(&(key.clone(), proc)).cloned() else {
                continue;
            };
            if let Some(tx) = self.text.as_mut() {
                tx.transparent |= transparent;
            }
            let Some(source) = &source else {
                return Err(refuse("no /FontMatrix"));
            };
            let facts = self.out.t3_facts.get(&proc).copied().unwrap_or_default();
            if facts.text && self.out.chosen.is_some() {
                return Err(refuse_glyph("it shows text, which would stay in the form"));
            }
            let d1 = lex.d1.is_some();
            let own_op = !d1 && facts.own_op;
            let over = d.over.map(|v| v || own_op);
            let mut stroke = None;
            if d1 && facts.strokes {
                if d.over[0] != d.over[1] {
                    return Err(refuse_glyph("d1: overprint of fill and stroke differ"));
                }
                match ink {
                    Ink::Same => {}
                    Ink::Set(c) => stroke = Some(c.clone()),
                    Ink::Refused(space) => {
                        return Err(refuse_glyph(&format!(
                            "d1: a stroke in a fill colour of {space}"
                        )));
                    }
                }
            }
            // Why the paints of a `d0` glyph cannot lie in a group: its own state stays in the
            // form, and the call has one alpha.
            let why = if d1 {
                None
            } else if facts.own {
                Some(OWN)
            } else if facts.strokes && d.uneven {
                Some(UNEVEN)
            } else if facts.both && over == [true, true] {
                Some(BOTH)
            } else {
                None
            };
            // At `TK` false the glyph is one object in an opaque show too (9.3.8). Where it is
            // transparent itself, so is the page without the group. What of it a layer hides needs
            // none: the visible paints are opaque, one by one they give the knockout result (11.4.6).
            // For overprint alone a group would bring transparency into an output that may hold none:
            // a warning.
            let several = !d1 && facts.paints > 1;
            let soft = several && facts.soft && !self.seen_opaque(proc);
            let alone = several && !d.tk && !transparent;
            let group = transparent && (facts.paints > 1 || d1 && facts.strokes && d.uneven)
                || alone && soft;
            if alone && !soft && (d.over != [false, false] || facts.own_over) {
                self.tell_knockout(key, font);
            }
            // An opaque show gives the group no alpha of its own: no reason stands against it.
            if transparent
                && group
                && let Some(why) = why
            {
                return Err(refuse_glyph(&format!("d0: under transparency: {why}")));
            }
            show.why = show
                .why
                .or(why)
                .or(if d.shape { Some("AIS true") } else { None });
            if boxed_glyphs {
                let b = self
                    .out
                    .t3_ext
                    .get(&proc)
                    .map(|e| boxed(*e, &mul(&t.matrix, &trm.exact)))
                    .filter(|b| b.iter().all(|v| v.is_finite()))
                    .unwrap_or(EVERYWHERE);
                self.push_box(b, !transparent && over != [false, false])?;
            }
            let index = self.form(FormKey::Type3(key.clone(), proc, group), move || {
                Form::Type3(Type3Form {
                    font: key.clone(),
                    proc,
                    source: Arc::clone(source),
                    strokes: facts.strokes,
                    lex,
                    group,
                })
            })?;
            if facts.strokes
                && let Some(Form::Type3(f)) = self.out.forms.get_mut(index)
            {
                f.strokes = true;
            }
            show.pieces.push(Piece::Form(Shape {
                form: small(index)?,
                differs: over != [false, false] || soft,
                stroke,
                m,
            }));
        }
        Ok(())
    }

    /// Whether in print the glyph is seen, and nothing transparent of it ([`crate::seen`]): asked only
    /// of a document with layers.
    fn seen_opaque(&mut self, proc: ObjId) -> bool {
        let (doc, limits) = (self.doc, self.limits);
        doc.catalog().contains_key(b"OCProperties")
            && self
                .out
                .seen
                .get_or_insert_with(|| seen(doc, crate::content_options(limits)))
                .as_ref()
                .is_some_and(|s| s.opaque(proc))
    }

    /// The font `font` that a `gs` has set; what is kept of one without an object, once for its place, is
    /// in `Limits::memory`.
    fn keep_state_font(&mut self, font: &Value) -> Result<(), Error> {
        if let Some(id) = font.id() {
            self.out.gs_fonts.insert(StateFont::Object(id));
            return Ok(());
        }
        if self.out.gs_places.has(font) {
            return Ok(());
        }
        self.charge(PLACE)?;
        self.out.gs_places.insert(font);
        if let Some(font) = font.dict().and_then(StateFont::direct) {
            if let StateFont::Direct(bytes) = &font
                && !self.out.gs_fonts.contains(&font)
            {
                self.charge(bytes.len())?;
            }
            self.out.gs_fonts.insert(font);
        }
        Ok(())
    }

    /// The warning [`codes::KNOCKOUT`], one for a font over the document.
    fn tell_knockout(&mut self, key: &T3Key, font: &Font) {
        if !self.out.t3_told.insert(key.clone()) {
            return;
        }
        let name = match key {
            T3Key::Object(id) => self.t3_names.get(id).map(Vec::as_slice),
            T3Key::Direct(_, name) => Some(name.as_bytes()),
        };
        let name = match (name, font.value.id()) {
            (Some(name), _) => format!("/{}", String::from_utf8_lossy(name)),
            (None, Some(id)) => format!("{} {} R", id.num, id.r#gen),
            (None, None) => "font".into(),
        };
        self.report.warnings.push(ifpdf_model::Warning {
            code: codes::KNOCKOUT,
            text: format!(
                "Type 3 {name}: at /TK false the paints of a d0 glyph are written one by one; \
                 where they overlap under overprint the output can differ (ISO 32000-2, 9.3.8)"
            ),
            object: font.value.id(),
            offset: None,
        });
    }

    /// T17: a change of `Tr` 4–7 → 0–3 inside `BT` without a shown glyph is, for the interpreter
    /// without a repair (implicit `ET`, `BT`), a refusal; with a shown glyph it is a repair,
    /// `text_repair`.
    fn operator_text(&mut self, op: &Operator<'_>) -> Result<(), Error> {
        if op.name == b"Tr"
            && let Some(t) = &self.text
            && t.mode >= 4
            && op.state.text.render < 4
            && !t.shown
        {
            return Err(Error::at(
                codes::NOT_READY,
                format!(
                    "Tr {} → {} inside a text object without a shown glyph",
                    t.mode, op.state.text.render
                ),
                self.place(&op.span, op.name),
            ));
        }
        Ok(())
    }

    /// Clip in the place of `ET`: the outlines of the glyphs of modes 4–7 as one path, `W n`. No
    /// outlines or a degenerate CTM(ET) gives nothing; all clip glyphs degenerate is a refusal (T18);
    /// CTM(ET) ≠ the glyph CTM is a refusal. Glyphs under a FontMatrix without an inverse add nothing
    /// to the path; with no other it is an empty rectangle, which clips everything.
    ///
    fn clip(&mut self, op: &Operator<'_>, t: TextObject) -> Result<(Vec<Piece>, f64), Error> {
        if t.clip.is_empty() {
            if t.clip_degenerate > 0 {
                return Err(Error::at(
                    codes::NOT_READY,
                    "all clipping glyphs have a degenerate matrix",
                    self.place(&op.span, op.name),
                ));
            }
            if t.clip_flat {
                self.report.clips += 1;
                return Ok((vec![Piece::Bytes(b"0 0 0 0 re W n\n".to_vec())], 0.0));
            }
            return Ok((Vec::new(), 0.0));
        }
        if op.state.ctm.inverse().is_none() {
            return Ok((Vec::new(), 0.0));
        }
        let ctm = op.state.ctm.exact;
        if t.clip.iter().any(|c| c.ctm != ctm) {
            return Err(Error::at(
                codes::NOT_READY,
                "CTM at ET is not equal to the CTM of the clipping glyph (Q inside BT)",
                self.place(&op.span, op.name),
            ));
        }
        self.report.clips += 1;
        let m = ctm[..4].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let paths = t
            .clip
            .into_iter()
            .map(|c| {
                let om = mul(&c.outline.matrix, &c.m);
                (c.outline, om)
            })
            .collect();
        Ok((vec![Piece::Clip(paths)], m))
    }

    fn operator_inner(&mut self, op: &Operator<'_>) -> Result<(), Error> {
        let stream = op.span.from.stream.id();
        self.out.executed.insert(stream);
        self.out.ran(stream, self.page, self.limits)?;
        if let ifpdf_content::StreamRef::Contents { id, .. } = op.span.from.stream {
            self.out.part(id, self.page, self.limits)?;
        }
        if let Some(t) = self.text.as_mut()
            && !text_operator(op.name)
        {
            t.segment += 1;
        }
        let result = self.operator_text(op);
        // Object mode after each operator (`Tr`, `Q` inside `BT`), for T17.
        if let Some(t) = self.text.as_mut() {
            t.mode = op.state.text.render;
        }
        let listed = self.out.chosen.is_some();
        if !listed {
            result?;
        } else if let Err(e) = result
            && let Some(listed) = self.text.as_mut().and_then(|t| t.listed.as_mut())
        {
            listed.refused.get_or_insert(e);
        }
        if op.name == b"Tf"
            && let Some(font) = &op.state.text.font
            && font.type3.is_some()
            && let (Some(id), Some(name)) = (
                font.value.id(),
                op.operands.first().and_then(Object::as_name),
            )
        {
            self.t3_names.insert(id, name.to_vec());
        }
        if listed {
            return self.operator_listed(op);
        }
        match op.name {
            b"BT" => {
                self.end_object();
                self.report.text_objects += 1;
                self.open = Some((stream, op.span.from.offset));
                self.text = Some(self.text_object(op));
                self.site(op.span, Vec::new(), 0.0)?;
            }
            b"ET" => {
                if let Some((s, from)) = self.open.take() {
                    self.objects.push((s, from, op.span.to.offset));
                }
                let mut t = self.text.take();
                if let Some(t) = t.as_mut() {
                    self.settle(t)?;
                }
                let (pieces, ctm) = match t {
                    Some(t) => self.clip(op, t)?,
                    None => (Vec::new(), 0.0),
                };
                self.site(op.span, pieces, ctm)?;
            }
            b"Td" | b"Tm" | b"T*" | b"Tf" => self.site(op.span, Vec::new(), 0.0)?,
            b"TD" => self.site(op.span, vec![self.leading(op)?], 0.0)?,
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                let show = self.built(op)?;
                let (see_fill, see_stroke) = see(op.state);
                match self.text.as_mut() {
                    Some(t) if t.tk && (see_fill || see_stroke) => {
                        t.waits = t
                            .waits
                            .saturating_add(weight(&show.pieces).saturating_add(2 * PIECE));
                        t.waiting.push(Waiting {
                            span: op.span,
                            segment: t.segment,
                            show,
                            turn: None,
                        });
                        self.hold()?;
                    }
                    _ => self.site(op.span, show.pieces, show.ctm)?,
                }
            }
            b"gs" => {
                if let Some((font, type3)) = self.font_set(op) {
                    // The form of a Type 3 glyph is named by the object of its font.
                    if type3 && font.id().is_none() {
                        return Err(Error::at(
                            codes::NOT_READY,
                            STATE_TYPE3,
                            self.place(&op.span, op.name),
                        ));
                    }
                    self.keep_state_font(&font)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The font that the `gs` of `op` has set, and whether it is a Type 3 font: known by its place, an
    /// equal one written elsewhere is another.
    fn font_set(&mut self, op: &Operator<'_>) -> Option<(Value, bool)> {
        let (state, font) = (self.extgstate.take()?, op.state.text.font.as_ref()?);
        let state = state_value(self.doc, state)?;
        sets_font(self.doc, &state, &font.value).then(|| (font.value.clone(), font.type3.is_some()))
    }

    fn text_object(&self, op: &Operator<'_>) -> TextObject {
        TextObject {
            place: self.place(&op.span, op.name),
            tk: op.state.text_knockout,
            transparent: false,
            boxes: Vec::new(),
            segment: 0,
            over: Vec::new(),
            waiting: Vec::new(),
            waits: 0,
            mode: op.state.text.render,
            shown: false,
            clip: Vec::new(),
            clip_degenerate: 0,
            clip_flat: false,
            listed: None,
        }
    }

    /// What is written for `TD`: the leading it sets (Table 106).
    fn leading(&self, op: &Operator<'_>) -> Result<Piece, Error> {
        let ty = op.operands.get(1).and_then(negated).ok_or_else(|| {
            Error::at(
                codes::NOT_READY,
                "TD operand",
                self.place(&op.span, op.name),
            )
        })?;
        Ok(Piece::Bytes([ty, b" TL\n".to_vec()].concat()))
    }

    /// The pieces of a show, at its event.
    fn built(&mut self, op: &Operator<'_>) -> Result<Show, Error> {
        self.report.shows += 1;
        let mut show = Show::default();
        if op.name == b"\"" {
            let (Some(aw), Some(ac)) = (
                op.operands.first().and_then(lexeme),
                op.operands.get(1).and_then(lexeme),
            ) else {
                return Err(Error::at(
                    codes::NOT_READY,
                    "\" operands",
                    self.place(&op.span, op.name),
                ));
            };
            show.pieces.push(Piece::Bytes(
                [&*aw, b" Tw ".as_slice(), &*ac, b" Tc\n".as_slice()].concat(),
            ));
        }
        let draws = std::mem::take(&mut self.draws);
        self.drawn = 0;
        let mode = op.state.text.render;
        let draws = pairs(
            draws,
            mode,
            |d| d.mode,
            |a, b| {
                a.ctm == b.ctm
                    && a.glyphs.len() == b.glyphs.len()
                    && a.glyphs.iter().zip(&b.glyphs).all(|(x, y)| {
                        x.code == y.code && x.matrix.map(|m| m.exact) == y.matrix.map(|m| m.exact)
                    })
            },
        )
        .map_err(|why| Error::at(codes::NOT_READY, why, self.place(&op.span, op.name)))?;
        for d in draws {
            self.build(d, mode, &mut show)?;
        }
        Ok(show)
    }

    fn charge(&mut self, bytes: usize) -> Result<(), Error> {
        self.out.charge(bytes, self.limits)
    }

    /// [`Pass::record_draw`]; with a list only for a show that turns, of any other what a text object
    /// asks. What refuses the show waits for its event.
    fn record(
        &mut self,
        paint: &Paint<'_>,
        font: &Arc<Font>,
        glyphs: &[ifpdf_content::Glyph],
    ) -> Result<(), Error> {
        let Some(chosen) = &self.out.chosen else {
            return self.record_draw(paint, font, glyphs);
        };
        let type3 = font.type3.is_some();
        let (fills, strokes) = match sides(paint) {
            _ if type3 && !matches!(paint.state.text.render, 3 | 7) => (true, true),
            sides => sides,
        };
        let (see_fill, see_stroke) = see(paint.state);
        if let Some(listed) = self.text.as_mut().and_then(|t| t.listed.as_mut()) {
            listed.transparent |= fills && see_fill || strokes && see_stroke;
        }
        let span = paint.spans.first();
        if !span.is_some_and(|span| chosen.open(&key(span)))
            || !self.glyph_calls.is_empty()
            || self.refused.is_some()
        {
            return Ok(());
        }
        // The form of a Type 3 glyph is named by the object of its font.
        if type3 && font.value.id().is_none() && chosen.state_fonts.has(&font.value) {
            self.refused = Some(Error::new(codes::NOT_READY, STATE_TYPE3));
            return Ok(());
        }
        match self.record_draw(paint, font, glyphs) {
            Err(e) if e.code != codes::LIMIT => {
                self.refused = Some(e);
                Ok(())
            }
            result => result,
        }
    }

    /// `run` with its counts apart; its warnings are those of the run.
    fn counted<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> (R, Counts) {
        let outer = std::mem::take(&mut *self.report);
        let result = run(self);
        let mut inner = std::mem::replace(&mut *self.report, outer);
        self.report.warnings.append(&mut inner.warnings);
        (result, Counts::of(inner))
    }

    /// An operator in a run with a list.
    fn operator_listed(&mut self, op: &Operator<'_>) -> Result<(), Error> {
        match op.name {
            b"BT" => {
                self.end_listed(Some(op))?;
                let mut text = self.text_object(op);
                let mut listed = Box::new(Listed::new(op.span.from));
                listed.push_move(op.span, Vec::new());
                text.listed = Some(listed);
                self.text = Some(text);
            }
            b"ET" => return self.end_listed(Some(op)),
            b"Tj" | b"TJ" | b"'" | b"\"" => self.show_listed(op)?,
            b"gs" => {
                if let Some((font, true)) = self.font_set(op)
                    && font.id().is_none()
                    && let Some(chosen) = self.out.chosen.as_mut()
                    && !chosen.state_fonts.has(&font)
                {
                    chosen.state_fonts.insert(&font);
                    self.charge(PLACE)?;
                }
            }
            _ => {}
        }
        let leading = (op.name == b"TD").then(|| self.leading(op));
        let Some(listed) = self.text.as_mut().and_then(|t| t.listed.as_mut()) else {
            return Ok(());
        };
        listed.clips |= op.state.text.render >= 4;
        listed.knocks |= op.state.text_knockout;
        match leading {
            Some(Ok(piece)) => listed.push_move(op.span, vec![piece]),
            Some(Err(e)) => {
                listed.refused.get_or_insert(e);
            }
            None if matches!(op.name, b"Td" | b"Tm" | b"T*") => {
                listed.push_move(op.span, Vec::new());
            }
            None => listed.pair(op.name, op.span, op.state),
        }
        self.hold()
    }

    /// A show in a run with a list.
    fn show_listed(&mut self, op: &Operator<'_>) -> Result<(), Error> {
        for call in &mut self.glyph_calls {
            call.facts.text = true;
        }
        let refused = self.unread.take().or(self.refused.take());
        let at = key(&op.span);
        let inside = self.text.is_some();
        let Some(chosen) = self.out.chosen.as_mut() else {
            return Ok(());
        };
        let named = chosen.has(&at);
        let open = chosen.open(&at);
        if named {
            let bytes = chosen.runs(at, !inside);
            self.charge(bytes)?;
        }
        let ready = |why: &str| Some(Error::new(codes::NOT_READY, why));
        let refused = if !self.glyph_calls.is_empty() {
            ready("a show in a Type 3 glyph procedure, or in what it calls")
        } else if !inside && matches!(op.name, b"'" | b"\"") {
            ready("a move to the next line outside a text object")
        } else {
            refused
        };
        let built = match refused {
            _ if !open => None,
            Some(e) => Some(Err(e)),
            None => {
                let (built, counts) = self.counted(|pass| pass.built(op));
                Some(built.map(|show| (show, counts)))
            }
        };
        self.draws.clear();
        self.drawn = 0;
        let turned = match built {
            Some(Err(e)) if e.code == codes::LIMIT => return Err(e),
            Some(Err(e)) => {
                if let Some(chosen) = self.out.chosen.as_mut() {
                    let bytes = chosen.leave(at, &e);
                    self.charge(bytes)?;
                }
                None
            }
            Some(Ok(turned)) => Some(turned),
            None => None,
        };
        let Some(text) = self.text.as_mut() else {
            let Some((show, mut counts)) = turned else {
                if let Some(chosen) = self.out.chosen.as_mut() {
                    chosen.stays_outside();
                }
                return Ok(());
            };
            counts.grouped(groups(&show.pieces));
            return self.turn(op.span, show, counts);
        };
        let Some(listed) = text.listed.as_mut() else {
            return Ok(());
        };
        if named {
            listed.items.push(at);
        }
        let Some((show, counts)) = turned else {
            listed.stay();
            text.boxes = Vec::new();
            text.over = Vec::new();
            text.clip = Vec::new();
            return Ok(());
        };
        let head = show
            .pieces
            .iter()
            .take_while(|p| matches!(p, Piece::Bytes(_)));
        let head = head.count();
        let stand = Stand::of(op.state);
        let draws = show.pieces.len() > head;
        let unchanged = !draws && (stand.draws_nothing() || !codes_in(op.operands));
        listed.turns += usize::from(!unchanged);
        let tail = if unchanged {
            None
        } else {
            stand.operators(draws)
        };
        let (see_fill, see_stroke) = see(op.state);
        let turn = Turn {
            counts,
            head,
            tail,
            unchanged,
            groups: text.tk && (see_fill || see_stroke),
        };
        text.waits = text
            .waits
            .saturating_add(weight(&show.pieces).saturating_add(2 * PIECE))
            .saturating_add(turn.size());
        text.waiting.push(Waiting {
            span: op.span,
            segment: text.segment,
            show,
            turn: Some(Box::new(turn)),
        });
        Ok(())
    }

    /// The show at `span` is replaced by `show` in this run.
    fn turn(&mut self, span: Span, show: Show, counts: Counts) -> Result<(), Error> {
        let Some(chosen) = self.out.chosen.as_mut() else {
            return Ok(());
        };
        let bytes = chosen.turned(key(&span), counts);
        self.charge(bytes)?;
        let site = Site {
            pieces: show.pieces,
            ctm: show.ctm,
        };
        self.put(span, Rank::Operator, None, site)
    }

    /// [`Chosen::place`], with its bytes in the limits.
    fn put(
        &mut self,
        span: Span,
        rank: Rank,
        object: Option<usize>,
        site: Site,
    ) -> Result<(), Error> {
        let Some(chosen) = self.out.chosen.as_mut() else {
            return Ok(());
        };
        let bytes = chosen.place(span, rank, object, site, &mut self.out.compared);
        if self.out.compared > COMPARED {
            return Err(Error::limit("comparisons", COMPARED as u64));
        }
        self.charge(bytes)
    }

    /// The end of a text object with a list, at its `ET`, at a second `BT` or where its stream ends: it
    /// goes whole, or it is split at each show that turns.
    fn end_listed(&mut self, op: Option<&Operator<'_>>) -> Result<(), Error> {
        let Some(mut text) = self.text.take() else {
            return Ok(());
        };
        let Some(mut listed) = text.listed.take() else {
            return Ok(());
        };
        let end = op.filter(|op| op.name == b"ET");
        let to = op.map(|op| {
            if op.name == b"ET" {
                op.span.to
            } else {
                op.span.from
            }
        });
        let whole = !listed.stays && !listed.items.is_empty();
        let Some(chosen) = self.out.chosen.as_mut() else {
            return Ok(());
        };
        let paired = !whole && !listed.ends.is_empty();
        let (object, bytes) = chosen.object(listed.begin, to, &listed.items, whole, paired);
        self.charge(bytes)?;
        let Some(object) = object else {
            return Ok(());
        };
        let result = match listed.refused.take() {
            Some(e) => Err(e),
            None if whole => self.whole(text, *listed, end, object),
            None => self.split(text, *listed, object),
        };
        self.settled.clear();
        match result {
            Err(e) if e.code != codes::LIMIT => {
                if let Some(chosen) = self.out.chosen.as_mut() {
                    let bytes = chosen.leave_object(object, &e);
                    self.charge(bytes)?;
                }
                Ok(())
            }
            result => result,
        }
    }

    /// The text object is written as a run without a list writes it, but for its `Tf`, which lasts
    /// beyond `ET` (9.3.1).
    fn whole(
        &mut self,
        mut text: TextObject,
        listed: Listed,
        end: Option<&Operator<'_>>,
        object: usize,
    ) -> Result<(), Error> {
        let mut counts = Vec::with_capacity(text.waiting.len());
        for waiting in &mut text.waiting {
            if let Some(turn) = waiting.turn.as_mut() {
                counts.push((key(&waiting.span), std::mem::take(&mut turn.counts)));
            }
        }
        let (clip, own) = self.counted(|pass| {
            pass.settle(&mut text)?;
            end.map(|op| pass.clip(op, text).map(|clip| (op.span, clip)))
                .transpose()
        });
        let clip = clip?;
        let shows = std::mem::take(&mut self.settled);
        let Some(chosen) = self.out.chosen.as_mut() else {
            return Ok(());
        };
        let mut bytes = chosen.count(object, own);
        for (show, counts) in counts {
            bytes += chosen.turned(show, counts);
        }
        self.charge(bytes)?;
        for (span, site) in shows {
            self.put(span, Rank::Operator, None, site)?;
        }
        for (span, pieces) in listed.moves {
            self.put(
                span,
                Rank::Operator,
                Some(object),
                Site { pieces, ctm: 0.0 },
            )?;
        }
        if let Some((span, (pieces, ctm))) = clip {
            self.put(span, Rank::Operator, Some(object), Site { pieces, ctm })?;
        }
        Ok(())
    }

    /// Each show that turns is taken out alone, and the object ends and begins around the pairs
    /// that hold one (D5).
    fn split(&mut self, text: TextObject, listed: Listed, object: usize) -> Result<(), Error> {
        let ready = |why: &str| Error::new(codes::NOT_READY, why);
        if listed.clips {
            return Err(ready(
                "a clipping mode in a text object with text that stays: the clip is made of all its \
                 glyphs",
            ));
        }
        if listed.knocks && listed.transparent {
            return Err(ready(
                "text knockout (TK, transparency) in a text object with text that stays: it is one group",
            ));
        }
        let lost = || Error::new(codes::POSITION, "no operators give the position behind it");
        if listed.ends.iter().any(|(_, _, bytes)| bytes.is_none()) {
            return Err(lost());
        }
        for mut waiting in text.waiting {
            let at = key(&waiting.span);
            let (Some(turn), Some(chosen)) = (waiting.turn.take(), self.out.chosen.as_mut()) else {
                continue;
            };
            let mut turn = *turn;
            if turn.unchanged {
                chosen.unchanged(at);
                continue;
            }
            let Some(tail) = turn.tail else {
                let bytes = chosen.leave(at, &lost());
                self.charge(bytes)?;
                continue;
            };
            let mut show = waiting.show;
            turn.counts.grouped(groups(&show.pieces));
            if show.pieces.len() > turn.head {
                show.pieces
                    .insert(turn.head, Piece::Bytes(b"ET\n".to_vec()));
            }
            if !tail.is_empty() {
                show.pieces.push(Piece::Bytes(tail));
            }
            self.turn(waiting.span, show, turn.counts)?;
        }
        for (at, rank, bytes) in listed.ends {
            let site = Site {
                pieces: vec![Piece::Bytes(bytes.unwrap_or_default())],
                ctm: 0.0,
            };
            self.put(Span { from: at, to: at }, rank, Some(object), site)?;
        }
        Ok(())
    }
}

impl Sink for Pass<'_, '_, '_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}

    /// The paths are those the renderer draws.
    fn draws_broken_cmaps(&self) -> bool {
        true
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        match self.operator_inner(op) {
            Ok(()) => Flow::Continue,
            Err(e) => self.fail(e),
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if !self.glyph_calls.is_empty() {
            self.glyph_paint(paint);
        }
        let PaintKind::Text { font, glyphs } = &paint.kind else {
            return Flow::Continue;
        };
        match self.record(paint, font, glyphs) {
            Ok(()) => Flow::Continue,
            Err(e) => self.fail(e),
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Glyph { render, .. } = scope {
            let mut call = self.pending.take().unwrap_or_default();
            call.render = *render;
            self.glyph_calls.push(call);
        } else if let Some(call) = self.glyph_calls.last_mut() {
            call.facts.soft |= call.enter(scope);
        }
        self.held_below = self.held_below.saturating_add(self.held());
        self.callers.push(Caller {
            draws: std::mem::take(&mut self.draws),
            drawn: std::mem::replace(&mut self.drawn, 0),
            text: self.text.take(),
            open: self.open.take(),
            refused: self.refused.take(),
            unread: self.unread.take(),
        });
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::Glyph { .. }) {
            if let Some(Call { proc, facts, .. }) = self.glyph_calls.pop() {
                if let Some(proc) = proc {
                    let all = self.out.t3_facts.entry(proc).or_default();
                    all.paints = all.paints.max(facts.paints);
                    all.strokes |= facts.strokes;
                    all.both |= facts.both;
                    all.own |= facts.own;
                    all.own_op |= facts.own_op;
                    all.soft |= facts.soft;
                    all.own_over |= facts.own_over;
                    all.text |= facts.text;
                }
                if let Some(outer) = self.glyph_calls.last_mut() {
                    outer.include(&facts);
                }
            }
        } else if let Some(call) = self.glyph_calls.last_mut() {
            call.leave();
        }
        if self.out.chosen.is_none() {
            self.end_object();
        } else if self.error.is_none()
            && let Err(e) = self.end_listed(None)
        {
            self.error = Some(e);
        }
        if let Some(c) = self.callers.pop() {
            self.draws = c.draws;
            self.drawn = c.drawn;
            self.text = c.text;
            self.open = c.open;
            self.refused = c.refused;
            self.unread = c.unread;
            self.held_below = self.held_below.saturating_sub(self.held());
        }
    }

    fn lookup(&mut self, l: &Lookup<'_>) {
        // The keys a glyph sets itself: the dictionary may be direct.
        if l.category == Category::ExtGState
            && let Some(call) = self.glyph_calls.last_mut()
            && call.quiet == 0
            && let Some((v, _)) = l.found
        {
            let state = state_value(self.doc, v.clone());
            let dict = state.as_ref().and_then(Value::dict);
            let has = |keys: &[&[u8]]| {
                dict.is_some_and(|dict| keys.iter().any(|key| dict.contains_key(key)))
            };
            call.facts.own |= has(&[b"ca", b"CA", b"BM", b"SMask", b"AIS"]);
            call.facts.own_op |= has(&[b"op", b"OP"]);
        }
        let found = l.found.and_then(|(v, _)| match v.object() {
            Some(Object::Ref(r)) => Some(*r),
            _ => v.id(),
        });
        match l.category {
            Category::XObject => self.xobject = found,
            Category::ExtGState => self.extgstate = l.found.map(|(v, _)| v.clone()),
            Category::Font => self.font_name = l.name.to_vec(),
            _ => {}
        }
    }

    fn width(&mut self, font: &Arc<Font>, code: u32, hidden: bool) -> Option<f64> {
        match self.fonts.metrics(font, code) {
            Ok(m) => Some(m.advance),
            Err(Refusal::Limit { what, limit }) => {
                self.error.get_or_insert(Error::limit(what, limit));
                None
            }
            Err(Refusal::Pdf(e)) if !hidden && self.out.chosen.is_some() => {
                self.unread.get_or_insert(Error::model(&e));
                None
            }
            Err(Refusal::Pdf(e)) if !hidden => {
                self.error.get_or_insert(Error::model(&e));
                None
            }
            Err(_) => None,
        }
    }

    fn font_matrix(&mut self, font: &Arc<Font>) -> Option<[f32; 2]> {
        let p = self.fonts.program(font).ok()?;
        match p.format {
            Format::Type1 | Format::Cff if !p.cid => Some([p.matrix[0] as f32, p.matrix[1] as f32]),
            _ => None,
        }
    }

    fn cid_matrix(&mut self, font: &Arc<Font>, code: u32) -> Option<[f32; 4]> {
        self.fonts.cid_matrix(font, code).ok().flatten()
    }
}

#[cfg(test)]
#[path = "../../ifpdf-font/tests/common/fd_matrix.rs"]
mod fd_matrix;

#[cfg(test)]
pub(crate) mod tests {
    use ifpdf_content::edit::{OpTarget, Selection, operators};
    use ifpdf_model::{Bytes, Document, ObjId};

    use super::{COMPARED, Chosen, Collected, Pass, fd_matrix, pairs};
    use crate::{Error, Item, Limits, Outcome, Report, TextPaths, Unembedded, codes};

    pub(crate) fn stream(keys: &str, data: &str) -> String {
        let length = data.len();
        format!("<< {keys} /Length {length} >>\nstream\n{data}\nendstream")
    }

    /// A document of `objects`, numbered from 1; the catalogue is the first.
    pub(crate) fn document(objects: &[String]) -> Document {
        document_within(objects, &Default::default())
    }

    fn document_within(objects: &[String], limits: &ifpdf_model::Limits) -> Document {
        let size = objects.len() + 1;
        let mut file = "%PDF-1.7\n".to_owned();
        let mut table = format!("xref\n0 {size}\n0000000000 65535 f \n");
        for (i, object) in objects.iter().enumerate() {
            table += &format!("{:010} 00000 n \n", file.len());
            file += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
        }
        let xref = file.len();
        file +=
            &format!("{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n");
        Document::open(Bytes::from(file.into_bytes()), limits).unwrap()
    }

    /// Every `Tj` of the streams `streams`.
    fn shows_of(doc: &Document, streams: impl IntoIterator<Item = u32>) -> Selection {
        let mut list = Selection::default();
        for num in streams {
            let stream = OpTarget::Stream(ObjId { num, r#gen: 0 });
            for o in operators(doc, stream).unwrap() {
                if o.name == b"Tj" {
                    list.add_operator(o.span);
                }
            }
        }
        list
    }

    /// What is done with each item of `chosen`: the code and the text where it is left.
    fn outcomes(chosen: Chosen) -> Vec<Option<(&'static str, String)>> {
        let items = chosen.finish(&mut Report::default());
        let left = |item: &Item| match &item.outcome {
            Outcome::Left { code, text } => Some((*code, text.to_string())),
            _ => None,
        };
        items.iter().map(left).collect()
    }

    /// The pass over the pages of `doc`, into `out`.
    fn pass(doc: &Document, out: &mut Collected, report: &mut Report) -> Option<Error> {
        pass_within(doc, out, report, &Limits::default())
    }

    fn pass_within(
        doc: &Document,
        out: &mut Collected,
        report: &mut Report,
        limits: &Limits,
    ) -> Option<Error> {
        let plan = TextPaths {
            unembedded: Some(Unembedded::Substitute),
            ..TextPaths::default()
        };
        let library = ifpdf_font::Library::new(&limits.fonts.freetype).unwrap();
        let options = crate::content_options(limits);
        let interpreter =
            ifpdf_content::Interpreter::with_layers(doc, doc.layers_ignored(), options);
        (1..=doc.page_count()).find_map(|number| {
            let page = doc.page(number).unwrap().unwrap();
            if let Some(chosen) = out.chosen.as_mut() {
                let parts = page.contents().unwrap().value;
                chosen.begin(number, parts.iter().filter_map(|part| part.id()).collect());
            }
            let fonts = ifpdf_font::Fonts::new(doc, &library, &limits.fonts).unwrap();
            let mut pass = Pass::new(doc, fonts, &plan, limits, number, out, report);
            interpreter.run(&page, &mut pass).unwrap();
            pass.error.take()
        })
    }

    /// The conversion of a page with one Type 3 glyph whose form draws `form`, /F its font,
    /// with `compared` steps spent before.
    fn collected(form: &str, compared: usize) -> (Option<Error>, Collected) {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << /Font << /T 5 0 R >> >> >>"
                .to_owned(),
            stream("", "BT /T 40 Tf 10 100 Td (a) Tj ET"),
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FirstChar 97 /LastChar 97 \
             /FontMatrix [0.001 0 0 0.001 0 0] /Widths [1000] /CharProcs << /a 6 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a] >> \
             /Resources << /XObject << /X 7 0 R >> >> >>"
                .to_owned(),
            stream("", "1000 0 d0 /X Do"),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000] \
                 /Resources << /Font << /F 8 0 R >> >>",
                form,
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        let mut out = Collected {
            compared,
            ..Collected::default()
        };
        let error = pass(&document(&objects), &mut out, &mut Report::default());
        (error, out)
    }

    /// The box of a glyph shown inside a Type 3 glyph takes a walk along its outline at each show, here
    /// each under a matrix of its own: every step is in the budget of the document. The budget ends
    /// inside a show, not after it.
    #[test]
    fn outlines_shown_in_a_glyph_are_counted_at_each_show() {
        let shows = 8;
        let form: String = (1..=shows)
            .map(|i| format!("BT /F {i}00 Tf (A) Tj ET "))
            .collect();
        let (error, out) = collected(&form, 0);
        assert_eq!(error, None);
        assert!(out.segments > 0 && !out.t3_ext.is_empty());
        let steps = shows * out.segments;
        assert_eq!(out.compared, steps);
        assert_eq!(collected(&form, COMPARED - steps).0, None);
        let one = "BT /F 100 Tf (AAAAAAAA) Tj ET";
        let (error, out) = collected(one, COMPARED + 1 - out.segments);
        assert_eq!(out.compared, COMPARED + 1, "the first glyph is the last");
        let error = error.unwrap();
        assert_eq!(error.code, codes::LIMIT, "{error}");
        assert!(error.text.contains("comparisons"), "{error}");
    }

    /// With a list a refused glyph ends no run: each font reads its stream once, whatever shows it, and
    /// what was read before the refusal stays counted and known.
    #[test]
    fn a_refused_glyph_is_read_once() {
        let font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FirstChar 97 \
                    /LastChar 97 /FontMatrix [0.001 0 0 0.001 0 0] /Widths [1000] \
                    /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
                    /Resources << /ExtGState << /G << /ca 0.5 /LW 7 >> >> /XObject << /X 7 0 R >> >> >>";
        let shows = 1000;
        let text = format!(
            "BT /T 40 Tf 10 100 Td {}/S 40 Tf (a) Tj ET",
            "(a) Tj ".repeat(shows)
        );
        let doc = document(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << /Font << /T 5 0 R /S 8 0 R >> >> >>"
                .to_owned(),
            stream("", &text),
            font.to_owned(),
            stream("", "1000 0 0 0 1000 1000 d1 /G gs /X Do BT ET"),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000]",
                "0 0 500 500 re f",
            ),
            font.to_owned(),
        ]);
        let mut out = Collected {
            chosen: Some(Chosen::new(&shows_of(&doc, [4])).0),
            ..Collected::default()
        };
        let mut report = Report::default();
        assert_eq!(pass(&doc, &mut out, &mut report), None);
        let items = out.chosen.take().unwrap().finish(&mut report);
        assert_eq!(items.len(), shows + 1);
        for item in &items {
            let Outcome::Left { code, text } = &item.outcome else {
                panic!("{item:?}");
            };
            assert_eq!(*code, codes::NOT_READY);
            assert!(text.contains("text inside a glyph"), "{text}");
        }
        assert_eq!(out.lexed, 2, "one for each font");
        assert_eq!(out.resolved, 2, "the /LW of each");
        assert_eq!(out.t3_inner.len(), 1, "the form of both");
    }

    /// A page with a list of its three shows, each of another glyph after `d1` that calls the form `form`;
    /// the font is object 5, the form object 6, object 10 a dictionary of 100 keys.
    fn glyphs_of_a_form(form: String, limits: &ifpdf_model::Limits) -> (Document, Collected) {
        let glyph = || stream("", "1000 0 0 0 1000 1000 d1 /X Do");
        let doc = document_within(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                 /Resources << /Font << /T 5 0 R >> >> >>"
                    .to_owned(),
                stream("", "BT /T 40 Tf 10 100 Td (a) Tj (b) Tj (c) Tj ET"),
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FirstChar 97 \
                 /LastChar 99 /FontMatrix [0.001 0 0 0.001 0 0] /Widths [1000 1000 1000] \
                 /CharProcs << /a 7 0 R /b 8 0 R /c 9 0 R >> \
                 /Encoding << /Type /Encoding /Differences [97 /a /b /c] >> \
                 /Resources << /XObject << /X 6 0 R >> >> >>"
                    .to_owned(),
                form,
                glyph(),
                glyph(),
                glyph(),
                format!(
                    "<< {}>>",
                    (0..100).map(|i| format!("/K{i} 0 ")).collect::<String>()
                ),
            ],
            limits,
        );
        let out = Collected {
            chosen: Some(Chosen::new(&shows_of(&doc, [4])).0),
            ..Collected::default()
        };
        (doc, out)
    }

    /// With a list a form that cannot be read ends no run: it is read once for all glyphs that call it,
    /// and each is refused for what reading it says.
    #[test]
    fn a_form_with_a_broken_end_is_read_once() {
        let form = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000]",
            "0 0 500 500 re f (cut",
        );
        let (doc, mut out) = glyphs_of_a_form(form, &Default::default());
        let id = ObjId { num: 6, r#gen: 0 };
        let why = operators(&doc, OpTarget::Stream(id)).unwrap_err();
        let mut report = Report::default();
        assert_eq!(pass(&doc, &mut out, &mut report), None);
        let items = out.chosen.take().unwrap().finish(&mut report);
        assert_eq!(items.len(), 3);
        for item in &items {
            let Outcome::Left { code, text } = &item.outcome else {
                panic!("{item:?}");
            };
            assert_eq!((*code, &**text), (codes::NOT_READY, &*why.to_string()));
        }
        assert_eq!(out.lexed, 3, "one for each glyph");
        assert_eq!(out.inner_read.get(), 1, "the form of the three");
    }

    /// A limit inside such a form ends the run at the first glyph, and nothing is kept of it.
    #[test]
    fn a_limit_inside_a_form_of_a_glyph_ends_the_run() {
        let form = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000] /Group 10 0 R",
            "0 0 500 500 re f (cut",
        );
        let limits = ifpdf_model::Limits {
            items: 64,
            ..Default::default()
        };
        let (doc, mut out) = glyphs_of_a_form(form, &limits);
        let error = pass(&doc, &mut out, &mut Report::default()).unwrap();
        assert_eq!(error.code, codes::LIMIT, "{error}");
        assert_eq!((out.lexed, out.inner_read.get()), (1, 1));
        assert!(out.t3_inner.is_empty() && out.t3_lex.is_empty());
    }

    /// A page with `shows` shows of CID 36 (A) of a CFF whose two Font DICTs differ and whose FDSelect gives
    /// another glyph a dictionary that is not there: each glyph is loaded, then its matrix refuses it.
    fn shows_of_a_refused_outline(shows: usize) -> (Document, Collected) {
        let source = include_bytes!("../../ifpdf-font/tests/fixtures/cid-fdarray.cff");
        let mut program = fd_matrix::with_matrices(source, None, [0.001, 0.002]);
        // Format 3 at 347, six ranges of three bytes from 350; the fifth begins at glyph 66.
        assert_eq!((program[347], &program[362..365]), (3, &[0, 66, 0][..]));
        program[364] = 9;
        let hex: String = program.iter().map(|byte| format!("{byte:02x}")).collect();
        let doc = document(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << /Font << /T 5 0 R >> >> >>"
                .to_owned(),
            stream(
                "",
                &format!("BT /T 40 Tf 10 100 Td {}ET", "<0024> Tj ".repeat(shows)),
            ),
            "<< /Type /Font /Subtype /Type0 /BaseFont /F /Encoding /Identity-H \
             /DescendantFonts [6 0 R] >>"
                .to_owned(),
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /F /FontDescriptor 7 0 R \
             /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>"
                .to_owned(),
            "<< /Type /FontDescriptor /FontName /F /Flags 4 /FontFile3 8 0 R >>".to_owned(),
            stream(
                "/Subtype /CIDFontType0C /Filter /ASCIIHexDecode",
                &format!("{hex}>"),
            ),
        ]);
        let out = Collected {
            chosen: Some(Chosen::new(&shows_of(&doc, [4])).0),
            ..Collected::default()
        };
        (doc, out)
    }

    /// With a list a refused outline ends no run: the font is asked for it once, whatever shows it.
    #[test]
    fn a_refused_outline_is_asked_for_once() {
        let shows = 50;
        let (doc, mut out) = shows_of_a_refused_outline(shows);
        assert_eq!(pass(&doc, &mut out, &mut Report::default()), None);
        let why = "broken font program (CFF: FDSelect not readable)";
        assert_eq!(
            outcomes(out.chosen.take().unwrap()),
            vec![Some((codes::FONT, why.to_owned())); shows]
        );
        assert_eq!(out.outlines_read, 1);
    }

    /// A limit met at the outline ends the run, with a list too, and leaves no item.
    #[test]
    fn a_limit_at_an_outline_ends_the_run() {
        let (doc, mut out) = shows_of_a_refused_outline(2);
        let mut limits = Limits::default();
        limits.fonts.loads = 0;
        let error = pass_within(&doc, &mut out, &mut Report::default(), &limits).unwrap();
        assert_eq!(error.code, codes::LIMIT, "{error}");
        assert_eq!(out.outlines_read, 1);
        assert_eq!(out.chosen.unwrap().left(), 0);
    }

    /// A torn stream gives back the edit of each show of a text object: an item is asked for its own edit
    /// and once for the object, not for the edit of every other.
    #[test]
    fn the_items_of_a_torn_stream_are_gone_over_once() {
        let shows = 100;
        let file = |end: &str| {
            let text = format!("BT /T 40 Tf 10 100 Td {}ET{end}", "(a) Tj ".repeat(shows));
            document(&[
                "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
                 /Resources << /Font << /T 5 0 R >> >> >>"
                    .to_owned(),
                stream("", &text),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
            ])
        };
        // The operators of a torn stream are not given: the offsets are those of the whole one.
        let list = shows_of(&file(""), [4]);
        let mut doc = file(" (torn");
        let mut out = Collected {
            chosen: Some(Chosen::new(&list).0),
            ..Collected::default()
        };
        let mut report = Report::default();
        assert_eq!(pass(&doc, &mut out, &mut report), None);
        let mut chosen = out.chosen.take().unwrap();
        chosen.settle(&out.forms, &mut out.compared).unwrap();
        assert_eq!(chosen.left(), 0, "all turn until the stream is edited");
        let before = chosen.asked;
        let limits = Limits::default();
        crate::write::commit_chosen(
            &mut doc,
            &mut out,
            &mut chosen,
            None,
            false,
            &limits,
            &mut report,
        )
        .unwrap();
        assert_eq!(chosen.left(), shows);
        let asked = chosen.asked - before;
        assert!(asked <= 2 * shows, "{asked} for {shows} items");
    }

    /// The text objects of `n` pages go into one part that the pages share, and the show of the first stays:
    /// it takes each of the others with it, and the users of the part are gone over once.
    #[test]
    fn the_text_objects_of_a_shared_part_are_gone_over_once() {
        let asked = |n: usize| {
            let first = 7;
            let kids: String = (0..=n).map(|i| format!("{} 0 R ", first + i)).collect();
            let content = |i: usize| first + n + 1 + i % n;
            let font = |name: &str| {
                format!(
                    "<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>"
                )
            };
            let mut objects = vec![
                "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
                format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", n + 1),
                stream("", "ET"),
                font("Helvetica"),
                font("Times-Roman"),
                "null".to_owned(),
            ];
            // The last page runs the content of the first with another font.
            objects.extend((0..=n).map(|i| {
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents [{} 0 R 3 0 R] \
                     /Resources << /Font << /T {} 0 R >> >> >>",
                    content(i),
                    if i == n { 5 } else { 4 },
                )
            }));
            objects.extend((0..n).map(|_| stream("", "BT /T 40 Tf 10 100 Td (a) Tj")));
            let doc = document(&objects);
            let shows = (0..n).map(|i| content(i) as u32);
            let mut out = Collected {
                chosen: Some(Chosen::new(&shows_of(&doc, shows)).0),
                ..Collected::default()
            };
            assert_eq!(pass(&doc, &mut out, &mut Report::default()), None);
            let mut chosen = out.chosen.take().unwrap();
            chosen.settle(&out.forms, &mut out.compared).unwrap();
            let asked = chosen.objects_asked;
            let left = outcomes(chosen);
            assert_eq!(left.len(), n);
            for (i, left) in left.iter().enumerate() {
                let (code, text) = left.as_ref().unwrap();
                let why = if i == 0 {
                    "different replacements"
                } else {
                    "a text object that stays goes into it"
                };
                assert!(
                    *code == codes::CONTEXT && text.ends_with(why),
                    "{i}: {text}"
                );
            }
            asked
        };
        let (one, two) = (asked(20), asked(40));
        assert!(two <= 2 * one, "{one}, {two}");
    }

    /// A text object of `names` items goes into `parts` parts that another page has behind an object that
    /// stays: its items are gone over once, not for each part.
    #[test]
    fn the_items_of_an_object_over_shared_parts_are_gone_over_once() {
        let asked = |names: usize, parts: usize| {
            let shared: String = (0..parts).map(|i| format!("{} 0 R ", 8 + i)).collect();
            let page = |content: usize| {
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents [{content} 0 R {shared}] \
                     /Resources << /Font << /T 7 0 R >> >> >>"
                )
            };
            let shows = |n: usize| {
                stream(
                    "",
                    &format!("BT /T 40 Tf 10 100 Td {}", "(a) Tj ".repeat(n)),
                )
            };
            let mut objects = vec![
                "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
                "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
                page(5),
                page(6),
                shows(names),
                shows(1),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
            ];
            objects.extend((1..=parts).map(|i| stream("", if i == parts { "ET" } else { "" })));
            let doc = document(&objects);
            let mut out = Collected {
                chosen: Some(Chosen::new(&shows_of(&doc, [5])).0),
                ..Collected::default()
            };
            assert_eq!(pass(&doc, &mut out, &mut Report::default()), None);
            let mut chosen = out.chosen.take().unwrap();
            chosen.settle(&out.forms, &mut out.compared).unwrap();
            let asked = chosen.asked;
            let why = "stream is executed in different contexts: different replacements";
            assert_eq!(
                outcomes(chosen),
                vec![Some((codes::CONTEXT, why.to_owned())); names]
            );
            asked
        };
        assert_eq!(asked(20, 4), asked(20, 40));
        assert_eq!(2 * asked(20, 4), asked(40, 4));
    }

    /// What is left is not gone over again: a text object that is refused on `pages` pages and has one
    /// more item on each, the streams of a page whose names are not known, all items for a page that
    /// does not open.
    #[test]
    fn what_is_left_is_not_gone_over_again() {
        let asked = |pages: usize| {
            let kids: String = (0..pages).map(|i| format!("{} 0 R ", 6 + i)).collect();
            let show = |i: usize| 6 + pages + i;
            let mut objects = vec![
                "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
                format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>"),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
                stream("", "BT /T 40 Tf 7 Tr 10 100 Td (a) Tj"),
                stream("", "ET"),
            ];
            objects.extend((0..pages).map(|i| {
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents [4 0 R {} 0 R 5 0 R] \
                     /Resources << /Font << /T 3 0 R >> >> >>",
                    show(i)
                )
            }));
            objects.extend((0..pages).map(|_| stream("", "(a) Tj")));
            let doc = document(&objects);
            let streams = || (0..pages).map(|i| show(i) as u32);
            let list = shows_of(&doc, streams());
            let mut out = Collected {
                chosen: Some(Chosen::new(&list).0),
                ..Collected::default()
            };
            assert_eq!(pass(&doc, &mut out, &mut Report::default()), None);
            let mut chosen = out.chosen.take().unwrap();
            assert_eq!(chosen.left(), pages);
            let asked = chosen.asked;
            let streams = streams().map(|num| ObjId { num, r#gen: 0 }).collect();
            let error = Error::new(codes::NOT_READY, "again");
            let _ = chosen.leave_on(&streams, &error);
            let once = chosen.asked;
            let _ = chosen.leave_on(&streams, &error);
            let _ = chosen.leave_every(&error);
            let again = chosen.asked - once;
            for left in outcomes(chosen) {
                let (code, text) = left.unwrap();
                assert!(
                    code == codes::NOT_READY && text.starts_with("a clipping mode"),
                    "{text}"
                );
            }
            assert_eq!(again, 0);
            asked
        };
        assert_eq!(2 * asked(10), asked(20));
    }

    /// Pages whose run fails share what they reach: `/Resources`, an object or inherited, or `/Annots` of
    /// `names` entries. It is gone over once, and only the appearance of an annotation counts.
    #[test]
    fn what_failed_pages_share_is_walked_once() {
        let walk = |shape: &str, pages: usize, names: usize, limit: usize| {
            let list = |entry: &str| -> String {
                (0..names)
                    .map(|i| entry.replace('#', &i.to_string()))
                    .collect()
            };
            let show = stream("", "BT /T 40 Tf 10 100 Td (a) Tj ET");
            let resources = format!("<< /XObject << {}>> >>", list("/X# 3 0 R "));
            let (node, page, shared) = match shape {
                "object" => ("".to_owned(), "/Resources 7 0 R", resources),
                "inherited" => (format!("/Resources {resources}"), "", "null".to_owned()),
                _ => (
                    "".to_owned(),
                    "/Annots 7 0 R",
                    format!(
                        "[{}]",
                        list("<< /AP << /N 4 0 R >> /Parent 5 0 R /A 5 0 R >> ")
                    ),
                ),
            };
            let kids: String = (0..pages).map(|i| format!("{} 0 R ", 8 + i)).collect();
            let mut objects = vec![
                "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
                format!("<< /Type /Pages /Kids [{kids}] /Count {pages} {node} >>"),
                show.clone(),
                show.clone(),
                show.clone(),
                show,
                shared,
            ];
            objects.extend((1..=pages).map(|number| {
                let content = if number == pages {
                    "/Contents 6 0 R"
                } else {
                    ""
                };
                format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {page} {content} >>")
            }));
            let doc = document(&objects);
            let mut chosen = Chosen::new(&shows_of(&doc, 3..=6)).0;
            for number in 1..=pages {
                let page = doc.page(number).unwrap().unwrap();
                let error = Error::new(codes::NOT_READY, format!("page {number}"));
                chosen.begin(number, Vec::new());
                let _ = chosen.failed(&doc, &page, &error, limit)?;
            }
            let visited = chosen.visited;
            let left = |number: usize| Some((codes::NOT_READY, format!("page {number}")));
            let (form, appearance) = match shape {
                "annotations" => (None, left(1)),
                _ => (left(1), None),
            };
            assert_eq!(
                outcomes(chosen),
                [form, appearance, None, left(pages)],
                "{shape}"
            );
            Ok::<usize, Error>(visited)
        };
        for shape in ["object", "inherited", "annotations"] {
            let visited = |pages, names| walk(shape, pages, names, usize::MAX).unwrap();
            let more = |names| visited(8, names) - visited(4, names);
            assert_eq!(more(50), more(100), "{shape}");
            // The values are in the limit, not the objects alone.
            let all = visited(4, 50);
            assert!(visited(4, 100) >= all + 50, "{shape}");
            assert_eq!(walk(shape, 4, 50, all), Ok(all));
            let error = walk(shape, 4, 50, all - 1).unwrap_err();
            assert_eq!(error, Error::limit("reachable", all as u64 - 1));
        }
    }

    /// The walk from a page whose run failed takes a resource of any name, `/P` and `/Parent` too, and
    /// stops at a page or a node: behind the `/P` of an annotation another page stands.
    #[test]
    fn the_walk_of_a_failed_page_stops_at_pages_not_at_keys() {
        let show = || stream("", "BT /T 40 Tf 10 100 Td (a) Tj ET");
        let doc = document(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << \
             /XObject << /P 5 0 R /Parent 6 0 R >> /Properties << /M 8 0 R >> >> >>"
                .to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 7 0 R >>".to_owned(),
            show(),
            show(),
            show(),
            "<< /Type /Annot /Subtype /Link /P 4 0 R /Parent 2 0 R >>".to_owned(),
        ]);
        let mut chosen = Chosen::new(&shows_of(&doc, 5..=7)).0;
        let page = doc.page(1).unwrap().unwrap();
        let error = Error::new(codes::NOT_READY, "the page");
        chosen.begin(1, Vec::new());
        let _ = chosen.failed(&doc, &page, &error, usize::MAX).unwrap();
        let left = Some((codes::NOT_READY, "the page".to_owned()));
        assert_eq!(outcomes(chosen), [left.clone(), left, None]);
    }

    /// Pair check: a stroke repeating the fill is one record; not repeating it, a fill without a
    /// stroke, another mode is a refusal.
    #[test]
    fn pairs_check_strokes_repeat_fills() {
        let run = |d: Vec<(u8, u32)>, mode| pairs(d, mode, |d| d.0, |a, b| a.1 == b.1);
        assert_eq!(
            run(vec![(0, 1), (1, 1), (0, 2), (1, 2)], 6),
            Ok(vec![(0, 1), (0, 2)])
        );
        assert_eq!(run(vec![(2, 1), (2, 2)], 2), Ok(vec![(2, 1), (2, 2)]));
        assert!(run(vec![(0, 1), (1, 2)], 2).is_err());
        assert!(run(vec![(0, 1)], 2).is_err());
        assert!(run(vec![(1, 1)], 2).is_err());
        assert!(run(vec![(0, 1), (1, 1)], 1).is_err());
    }

    /// The search for the name of a font written directly counts each entry it passes, and of one that
    /// can be equal the items of the font too.
    #[test]
    fn the_search_for_a_direct_font_is_counted() {
        let numbers: String = (0..1_000).map(|i| format!("/K{i} {i} ")).collect();
        let font = |matrix: u32| {
            format!("<< /Subtype /Type3 /FontMatrix [{matrix} 0 0 1 0 0] /Widths [7 8 9] >>")
        };
        let (other, own) = (font(2), font(1));
        let doc = document(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [] /Count 0 >>".to_owned(),
            format!("<< {numbers} /F1 {other} /F2 {own} >>"),
            own,
        ]);
        let of = |num| super::dict_in(&doc, ObjId { num, r#gen: 0 }).unwrap();
        let mut compared = 5;
        let name = super::direct_name(&of(4), &[None, Some(of(3))], &mut compared).unwrap();
        assert_eq!(name.unwrap().as_bytes(), b"F2");
        // Three pairs, six numbers of the matrix and three widths.
        assert_eq!(compared, 5 + 1_002 + 2 * 12);
        let mut compared = COMPARED - 100;
        let error = super::direct_name(&of(4), &[Some(of(3))], &mut compared).unwrap_err();
        assert!(
            error.code == codes::LIMIT && error.text.contains("comparisons"),
            "{error}"
        );
    }
}
