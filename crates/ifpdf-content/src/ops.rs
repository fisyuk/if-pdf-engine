//! Content operators (Table A.1) by the four-case rule.
use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_cos::lexer::{Lexer, TokenKind, whitespace};
use ifpdf_model::{
    Annotation, AnnotationChoice, Appearance, BorderNote, Category, Chain, Dict, Error, ErrorKind,
    LinkBorder, LinkView, Name, ObjId, Object, OcKind, OwnAppearance, OwnDrawing, OwnKind,
    OwnPiece, Painted, Rect, Value,
};

use crate::census::Feature;
use crate::color::{Color, ColorSpace, PatternRef, SizeSkip, Src};
use crate::content::{
    Content, EndSearch, InlineEnd, Row, inline_dict, inline_end, inline_get, inline_id,
    without_nulls,
};
use crate::events::{Caller, CellTransparency, FormRegion, OcValue, Outer, PaintKind, StreamRef};
use crate::font::{Font, Refusal, Unloaded};
use crate::image::{DictKeys, DictNote, Image, Masks, NoteKind, Shape, Skip, check_dict};
use crate::inline_end::{WALKED_PER_WORK, inline_length};
use crate::matrix::{Matrix, apply, scale32, translate32};
use crate::memo::{Dangle, Null};
use crate::memo::{ENTRY, OcPlace, Owner, Place, limit};
use crate::ops::search::{Dangling, Miss};
use crate::own_run::Inherited;
use crate::read::{Bridge, FREE, Reads, gs_number, loop_at, measure, number, resolve};
use crate::repairs::{self, Param, Side, Use, group_resets, unmark};
use crate::run::{
    At, Bounds, Cont, Level, Mark, NewFrame, Omit, Run, ScopeData, ScopeKey, box_of, corners,
    quoted,
};
use crate::space::{
    ALTERNATE_SEPARATION_IMAGE, DefaultKey, DefaultValue, Node, Parsed, SHORT_TABLE,
    ShadingRefusal, Taker, above_size, device, kept, parse_entry, parse_read, shading_refusal,
    short_table, strict,
};
use crate::state::{BlackPoint, Clip, Dash, FillRule, GState, Group, Segment, SoftMask};
use crate::text::Setting;

/// A found resource: the value, the place and the context where it was found.
type Found = (Value, Place, usize);

/// A space by operand name and the resource it resolved (`None` for a family name).
type Named = (Result<Parsed, Refusal>, Option<Value>);

/// An image read, or its refusal.
type ImageFound = Result<Arc<Image>, ImageRefusal>;

/// The names a parse looked up inside colour-space arrays, each with the place found (`None`: not
/// held), as a cache entry keeps them.
pub(crate) type Names = Arc<[(Name, Option<Place>)]>;

/// The [`Names`] of a parse; `None` for a parse without the member lookup.
pub(crate) type Looked = Option<Names>;

/// [`Reads`] of a parse at a site with the member lookup of the gs reading: the run memory, and a
/// member name looked up as `cs` looks it up, in the top frame, each lookup an operator; the names
/// with their places go into `looked`.
struct Members<'a, 'i, 'd> {
    run: &'a mut Run<'i, 'd>,
    looked: Vec<(Name, Option<Place>)>,
}

impl Reads for Members<'_, '_, '_> {
    fn fetch(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        self.run.memo.fetch(id)
    }

    fn follow(&mut self, id: ObjId) -> Result<Chain, Error> {
        self.run.memo.follow(id)
    }

    fn profile_header(&mut self, profile: &Value) -> crate::IccHeader {
        self.run.memo.profile_header(profile)
    }

    fn ink(&mut self, written: &Name) -> Result<Name, Error> {
        self.run.memo.ink(written)
    }

    fn walked(&mut self, elements: usize) -> Result<(), Error> {
        self.run.memo.walked(elements)
    }

    fn again(&mut self, list: &Value, elements: usize, free: usize) -> Result<(), Error> {
        self.run.memo.again(list, elements, free)
    }

    fn table_len(&mut self, lookup: &Value) -> Option<usize> {
        self.run.memo.table_len(lookup)
    }

    fn device_by_n(&self) -> bool {
        self.run.memo.device_by_n()
    }

    fn size_miss(&self, raw: &Object) -> Option<ObjId> {
        self.run.memo.size_miss(raw)
    }

    fn members(&self) -> bool {
        true
    }

    fn space_name(&mut self, name: &Name) -> Result<Option<Value>, Error> {
        self.run.count_member()?;
        let found = self
            .run
            .resolve(Category::ColorSpace, name, Dangling::Stops)?;
        self.looked.push((
            name.clone(),
            found.as_ref().map(|(_, place, _)| place.clone()),
        ));
        Ok(found.map(|(value, _, _)| value))
    }
}

/// The weight of the names of a cache entry.
fn names_weight(names: &[(Name, Option<Place>)]) -> usize {
    names
        .iter()
        .map(|(name, _)| ENTRY + name.as_bytes().len())
        .sum()
}

/// The held weight of a [`Run::space_at`] entry: the space, its notes and refusal, the names.
fn space_entry_weight(found: &Result<Parsed, Refusal>, looked: &Looked) -> usize {
    let texts = |notes: &[DictNote]| notes.iter().map(|note| note.text.len()).sum::<usize>();
    let weight = match found {
        Ok((space, reading)) => {
            space.weight()
                + reading.as_ref().map_or(0, |reading| {
                    texts(&reading.notes)
                        + texts(&reading.named)
                        + reading.refusal.as_ref().map_or(0, String::len)
                })
        }
        Err(refusal) => refusal.len(),
    };
    ENTRY + weight + looked.as_deref().map_or(0, names_weight)
}

/// The parses of [`Run::space_at`]. An entry stays to the end of the run, charged in full: the
/// registration, the images, the shadings and the graphics states hold its `Arc` without a charge
/// of their own.
///
/// A place has a parse for each set of places its names led to. The nodes lie in one list and name
/// each other by number: the file chooses how many names a parse looks up, and nodes that own each
/// other would be dropped by recursion.
#[derive(Default)]
struct Spaces {
    nodes: Vec<SpaceNode>,
    /// The first node of a place, by the lookup bit.
    first: BTreeMap<(Place, bool), usize>,
    /// The node after a name node, by the place its name led to.
    next: BTreeMap<(usize, Option<Place>), usize>,
}

/// A node of [`Spaces`].
enum SpaceNode {
    /// The next name the parse looks up.
    Name(Name),
    Parsed(Result<Parsed, Refusal>, Looked),
}

/// What leads to a node of [`Spaces`].
#[derive(Clone)]
enum SpaceLink {
    First(Place, bool),
    Next(usize, Option<Place>),
}

impl SpaceLink {
    /// What a node behind this link takes: the node and its map entry, twice, as a B-tree may be
    /// half empty.
    fn node_weight(&self) -> usize {
        let entry = match self {
            SpaceLink::First(..) => std::mem::size_of::<((Place, bool), usize)>(),
            SpaceLink::Next(..) => std::mem::size_of::<((usize, Option<Place>), usize)>(),
        };
        std::mem::size_of::<SpaceNode>() + 2 * entry
    }
}

impl Spaces {
    /// The node behind `link`, with its number.
    fn at(&self, link: &SpaceLink) -> Option<(usize, &SpaceNode)> {
        let number = match link.clone() {
            SpaceLink::First(place, lookup) => *self.first.get(&(place, lookup))?,
            SpaceLink::Next(node, place) => *self.next.get(&(node, place))?,
        };
        Some((number, self.nodes.get(number)?))
    }

    /// Put `node` behind `link` and give its number. A node that was there loses its link and
    /// keeps its own ones, which are by its number.
    fn put(&mut self, link: SpaceLink, node: SpaceNode) -> usize {
        let number = self.nodes.len();
        self.nodes.push(node);
        match link {
            SpaceLink::First(place, lookup) => self.first.insert((place, lookup), number),
            SpaceLink::Next(node, place) => self.next.insert((node, place), number),
        };
        number
    }
}

/// A note of a name inside the colour space with the site prefix `site`.
fn named_note(site: &str, note: &DictNote) -> DictNote {
    DictNote {
        omit: note.omit,
        kind: note.kind,
        text: format!("{site}: {}", note.text),
    }
}

/// The refusal of an image XObject: its `/ColorSpace` does not parse, or another reason;
/// the text is the same either way.
#[derive(Clone, Debug)]
pub(crate) enum ImageRefusal {
    Space(Refusal),
    Other(Refusal),
}

pub(crate) mod search;

/// The warning of an external stream file that gives no data: the stream is skipped (ISO
/// 32000-2, 7.3.8.2).
const EXTERNAL_FILE: &str = "pdf.external_file";

/// A bound frame: a pattern cell, a Type 3 glyph, a soft mask group, an annotation appearance: gs
/// looks for the name at the page before the callers, and behind such a frame below T the page
/// resources follow at once.
fn bound(level: Level) -> bool {
    matches!(
        level,
        Level::Pattern | Level::Glyph | Level::Mask | Level::Annotation
    )
}

/// The holder's own `/Resources` is present while the model reads none: null or a reference to an
/// undefined object ([`crate::run::Frame::void`]).
fn void(holder: &Value) -> bool {
    holder
        .dict()
        .is_some_and(|dict| dict.get(b"Resources").is_some())
}

/// A frame below which the lookup is class G (decision 2026-11-28; in gs, the errors section): a
/// pattern cell, a Type 3 glyph (`d0` and `d1`), a soft mask group.
fn cuts(level: Level) -> bool {
    matches!(level, Level::Pattern | Level::Glyph | Level::Mask)
}

/// The operand kind.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Arg {
    Num,
    Name,
    Str,
    Array,
    /// A name or a dictionary (the property of `BDC`/`DP`).
    Prop,
}

fn fits(object: &Object, arg: Arg) -> bool {
    match arg {
        Arg::Num => number(object).is_some(),
        Arg::Name => matches!(object, Object::Name(_)),
        Arg::Str => matches!(object, Object::Str(_)),
        Arg::Array => matches!(object, Object::Array(_)),
        Arg::Prop => matches!(object, Object::Name(_) | Object::Dict(_)),
    }
}

/// The operand number (checked by `fits`).
pub(crate) fn num(object: &Object) -> f64 {
    number(object).unwrap_or(0.0)
}

/// A value as gs reads it (`read::gs_number`) or exact, for dictionary numbers.
fn gs_or_exact(object: &Object) -> Option<(f64, f64, bool)> {
    let exact = number(object)?;
    let (gs, beyond) = gs_number(object)?;
    Some((exact, gs, beyond))
}

/// The numbers of an array key: exact, as gs reads them, and whether the gs read limit was hit.
pub(crate) struct Numbers {
    exact: Vec<f64>,
    gs: Vec<f64>,
    beyond: bool,
}

/// A rectangle from the corners `[x1 y1 x2 y2]`, normalized.
fn rect_from(corners: &[f64]) -> Option<Rect> {
    let [x1, y1, x2, y2] = <[f64; 4]>::try_from(corners).ok()?;
    Some(Rect {
        left: x1.min(x2),
        bottom: y1.min(y2),
        right: x1.max(x2),
        top: y1.max(y2),
    })
}

/// The dereferenced `/OC` is null, or `None` for a missing object, which is null (§7.3.10): no
/// optional content.
fn is_null(value: Option<&Value>) -> bool {
    value.is_none_or(|value| matches!(value.object(), Some(Object::Null)))
}

/// The operand name.
pub(crate) fn name_of(object: &Object) -> Name {
    match object {
        Object::Name(name) => name.clone(),
        _ => Name::new(Vec::new()),
    }
}

/// A tiling cell after drawing.
pub(crate) struct Cell<'d> {
    pub(crate) pattern: Arc<PatternRef<'d>>,
    pub(crate) color: Color<'d>,
    /// A stroke cell, not a fill one.
    pub(crate) stroke: bool,
    /// The parsed cell and the sink's tiles, after the first entry; `next` is the number of the
    /// next tile.
    pub(crate) ready: Option<Arc<Ready<'d>>>,
    pub(crate) next: usize,
    /// A tile of the cell entered (or its one execution without tiles): with none at the end, a
    /// sink that takes records gets the records run ([`crate::Sink::takes_records`]).
    pub(crate) ran: bool,
    /// After the last tile: the stroke of `B`, `b` (a fill with a tiling pattern) or the rest of
    /// the text show.
    pub(crate) then: Option<Then>,
    /// The paint that runs the cell ([`Outer`]).
    pub(crate) outer: Outer,
    /// The layer set in effect at the painting operator that queued the cell: the cells of an
    /// image mask run after its `Do` has returned, so the cell frame takes this set, not
    /// `xobject_oc`; 0 without the layers switch.
    pub(crate) layers: u32,
}

/// The continuation after the tiles of a cell.
pub(crate) enum Then {
    /// The stroke of `B`, `b` after the fill tiles.
    Late(Box<LateStroke>),
    /// The text show after the fill tiles of a glyph batch.
    Show(Box<crate::text::Show>),
}

impl Then {
    fn cont<'d>(self) -> Cont<'d> {
        match self {
            Then::Late(late) => Cont::Late(late),
            Then::Show(show) => Cont::Show(show),
        }
    }
}

/// The stroke of `B`, `b` after the fill tiles: the path, the places, the `W` clip of the same
/// operator.
pub(crate) struct LateStroke {
    path: Arc<crate::state::Path>,
    spans: Vec<crate::events::Span>,
    clip: Option<FillRule>,
    /// The paint `B`, `b` whose stroke this is ([`Outer`]).
    outer: Outer,
    /// The mark its clip leaves ([`Run::clip_mark`]).
    clip_mark: Option<Arc<repairs::Mark>>,
}

/// The colour is a tiling pattern.
fn tiling_color(color: &Color<'_>) -> bool {
    matches!(&*color.space, ColorSpace::Pattern { .. })
        && color.pattern.as_ref().is_some_and(|p| p.tiling)
}

/// The stroke of `B`, `b` after the fill tiles: drawing the stroke, its tiling pattern cell,
/// then the `W` clip of the operator.
pub(crate) fn late_stroke(run: &mut Run<'_, '_>, late: LateStroke) -> Result<(), Error> {
    run.paint(
        PaintKind::Path {
            path: &late.path,
            fill: None,
            stroke: true,
            clip: None,
        },
        &late.spans,
    );
    if let Some(rule) = late.clip {
        let segments = late.path.segments.len();
        let Some((parent, ctm, flatness)) = run.frame().map(|frame| {
            (
                frame.state.clip.clone(),
                frame.state.ctm,
                frame.state.flatness,
            )
        }) else {
            return Ok(());
        };
        run.push_clip(
            Clip::Path {
                parent,
                path: late.path,
                ctm,
                rule,
                flatness,
            },
            segments,
        )?;
        if let Some(mark) = &late.clip_mark {
            run.raise(Param::Clip, mark);
        }
    }
    if let Some(cell) = stroke_cell(run, &late.outer)
        && let Some(frame) = run.frame_mut()
    {
        frame.cont = Some(Cont::Cells(vec![cell]));
    }
    Ok(())
}

/// A cell parsed once per drawing: executed for every tile.
#[derive(Clone)]
pub(crate) struct Ready<'d> {
    value: Value,
    id: ObjId,
    bbox: Rect,
    ctm: Matrix,
    context: usize,
    inherited: Option<bool>,
    void: bool,
    content: Arc<Content>,
    mode: crate::run::Mode,
    /// The start of a cell with the matrix `ctm`, without the `BBox` clip and the tile alpha: for
    /// an uncoloured pattern (§8.7.3.3) the fill and the stroke are the `scn` colour.
    ///
    start: GState<'d>,
    key: Option<ScopeKey>,
    /// The number of the sink's tiles ([`crate::Sink::tiles`]); `None` is one execution.
    tiles: Option<usize>,
}

/// A parsed ExtGState (Table 58): only the keys that are set.
#[derive(Clone, Debug, Default)]
pub(crate) struct ExtG {
    width: Option<f64>,
    cap: Option<u8>,
    join: Option<u8>,
    miter: Option<f64>,
    dash: Option<Arc<Dash>>,
    intent: Option<Name>,
    /// `/RI` with an unknown name: `intent` is `RelativeColorimetric` (decision 2026-11-28, item
    /// 3).
    intent_unknown: bool,
    stroke_overprint: Option<bool>,
    fill_overprint: Option<bool>,
    /// The key `op` is in the dictionary, with any value: then `OP` sets only the stroke, even if
    /// `op` stopped the parse.
    ///
    fill_overprint_key: bool,
    /// The place of the first line key (`LW`, `ML`, `D`) with a number beyond the gs read limit
    /// (`pdf.gs_limit`): after a stop before it, it does not apply.
    line_beyond: Option<u8>,
    mode: Option<u8>,
    /// The font and the size: exact and as gs reads them.
    font: Option<(Arc<Font>, f64, f32)>,
    device: [Option<Value>; 7],
    /// The effective transfer (`/TR2`, without it `/TR`) has a function after the parse stop: the
    /// `transfer` feature.
    transfer: bool,
    /// As gs reads it (R15); `flatness_beyond` is beyond the gs read limit.
    flatness: Option<f64>,
    flatness_beyond: bool,
    smoothness: Option<f64>,
    adjust: Option<bool>,
    blend: Option<Arc<Object>>,
    mask: Option<Option<MaskSpec>>,
    mask_no_g: bool,
    stroke_alpha: Option<f64>,
    fill_alpha: Option<f64>,
    is_shape: Option<bool>,
    knockout: Option<bool>,
    /// `/UseBlackPtComp` (ISO 32000-2 §8.6.5.9): `ON`, `OFF` or `Default`; outside the gs key
    /// order (gs does not read it), so a stop of the gs parse does not cancel it.
    black_point: Option<BlackPoint>,
    /// `/UseBlackPtComp` with an unknown value: `Default` with a `pdf.content` note.
    black_point_unknown: bool,
    /// What to say at every `gs` with this ExtGState, with the key place in gs order: the remarks
    /// of keys after the stop place are dropped (gs does not reach them).
    issues: Vec<(u8, Issue)>,
    /// The places of the keys that have a value, applied or not.
    keys: Vec<u8>,
    /// The place of the key the parse stopped at ([`ExtG::cut`]).
    stop: Option<u8>,
}

/// What gs reads as no value at a resource lookup, with the start of its note.
///
enum Gone {
    /// The entry of the name.
    Entry(String),
    /// The `/XObject` category itself: an empty category.
    Category(String),
}

/// An ExtGState parse remark: class G (`pdf.gs_repair`) or 2 (`pdf.content`).
#[derive(Clone, Debug)]
enum Issue {
    Repair(String),
    Content(String),
    /// A repair drawn where `gs` stands, in every stream kind; gs stops on it under
    /// `-dPDFSTOPONERROR` (D5).
    Stop(String),
    /// A repair drawn as gs draws it that gs never stops on (`/CA`, `/ca` outside [0, 1]).
    ///
    Drawn(String),
    /// `pdf.by_standard`: a value read at the end of a reference chain where gs departs, raised
    /// at every `gs` in every stream kind.
    Chain(String),
    /// [`Issue::Content`] of an `/SMask` value the run skips, with the ExtGState's object: the
    /// soft mask the file asks for is left out (`mask_dropped`).
    Mask(String, Option<ObjId>),
}

/// How Ghostscript 10.08 reads an ExtGState key whose value is a reference chain: `true` — it
/// stops reading the ExtGState at the key, `false` — it reports an error there; `None` — it
/// follows the chain silently (`/BM`, `/SMask`, `/CA`, `/ca`).
fn chain_stops(key: &[u8]) -> Option<bool> {
    match key {
        b"LW" | b"LC" | b"LJ" | b"ML" | b"D" | b"RI" | b"OP" | b"op" | b"OPM" | b"Font" | b"BG"
        | b"BG2" | b"UCR" | b"UCR2" | b"TR" | b"TR2" | b"FL" | b"SM" | b"SA" => Some(true),
        b"HT" | b"AIS" | b"TK" => Some(false),
        _ => None,
    }
}

/// The `pdf.by_standard` text of `what` that refers to the object `first`, whose value is a
/// reference, read at the chain's end `end` (ISO 32000-2 §7.3.10).
fn chain_text(what: &str, first: ObjId, end: ObjId) -> String {
    format!(
        "standard: {what} refers to object {} {}, whose value is a reference: the value is object \
         {} {} at the chain's end (§7.3.10)",
        first.num, first.r#gen, end.num, end.r#gen
    )
}

/// `read` with no value where the object is broken (a chain that loops, an object that cannot be
/// read): what it is asked for does without. Any other error goes up.
pub(crate) fn unless_broken<T>(read: Result<Option<T>, Error>) -> Result<Option<T>, Error> {
    match read {
        Err(error) if error.kind == ErrorKind::Malformed => Ok(None),
        read => read,
    }
}

/// What gs reads otherwise than the standard at a key of an ExtGState.
#[derive(Clone, Copy)]
enum Departs {
    /// The value is a reference chain: the object named and the chain's end.
    Chain(ObjId, ObjId),
    /// The value is a boolean that is an object of its own outside an object stream: gs
    /// cannot read one.
    Flag(ObjId),
    /// The value is null: an absent key.
    Null,
    /// The value refers to an undefined object: an absent key (the same measure).
    Undefined(ObjId),
    /// The value refers to a number above `/Size`, missing by ISO 32000-2 Table 15.
    AboveSize(ObjId),
}

impl Departs {
    /// The `pdf.by_standard` text of `what`.
    fn text(self, what: &str) -> String {
        match self {
            Departs::Chain(first, end) => chain_text(what, first, end),
            Departs::Flag(id) => format!(
                "standard: {what} refers to object {} {}, a boolean: the value is that boolean \
                 (§7.3.10)",
                id.num, id.r#gen
            ),
            Departs::Null => format!("standard: {what} is null: an absent key (§7.3.7)"),
            Departs::Undefined(id) => format!(
                "standard: {what} refers to object {} {}, which is not defined: an absent key \
                 (§7.3.7, §7.3.10)",
                id.num, id.r#gen
            ),
            Departs::AboveSize(id) => format!(
                "standard: {what} refers to object {} {} above /Size: missing (ISO 32000-2 \
                 Table 15), an absent key",
                id.num, id.r#gen
            ),
        }
    }
}

/// The `pdf.by_standard` note of `what`, read at the chain's end, from
/// [`Run::chained`]'s finding; `None` without one.
fn chain_note(found: Option<(&'static [u8], ObjId, ObjId)>, what: &str) -> Option<String> {
    found.map(|(key, first, end)| {
        let what = format!("{what} /{}", quoted(key));
        chain_text(&what, first, end)
    })
}

/// The refusal of a shading whose `/ColorSpace` is a Pattern space, met by `sh` and by a shading
/// pattern ([`SHADING_PATTERN_NOTE`]).
const SHADING_PATTERN_SPACE: &str = "shading space is Pattern";

/// The `pdf.content` note of [`SHADING_PATTERN_SPACE`].
const SHADING_PATTERN_NOTE: &str =
    "shading space is Pattern (ISO 32000-2 Table 77: any space but a Pattern space)";

/// The refusals of a pattern dictionary at `scn`, each naming its clause: a tiling pattern that
/// is no stream, its `/PaintType`, the `/PatternType`, a shading pattern without `/Shading`.
///
const TILING_NOT_STREAM: &str =
    "tiling pattern is not a stream (ISO 32000-2 8.7.3.1: defined by a content stream)";
const PAINT_TYPE: &str = "pattern /PaintType is neither 1 nor 2 (ISO 32000-2 Table 74: 1 or 2)";
const PATTERN_TYPE: &str = "/PatternType is neither 1 nor 2 (ISO 32000-2 8.7.2: 1 or 2)";
/// The clause of the records of the paints a refused shading pattern leaves without it, where its
/// text names none: the shading dictionaries.
const SHADING: &str = "ISO 32000-2 8.7.4.3";
const NO_SHADING: &str = "shading pattern has no /Shading (ISO 32000-2 Table 75: required)";

/// The result of checking a device parameter.
enum Device {
    /// The value is set.
    Set,
    /// A gs complaint without stopping the parse: the key is not set.
    Complain(&'static str),
    /// A parse stop at this key.
    Stop(String),
}

/// The place of an ExtGState key in gs parse order: on the first invalid key gs stops, it and the
/// keys after it do not apply, the keys before it apply; the write order does not matter.
///
///
///
fn gs_rank(key: &[u8]) -> Option<u8> {
    EXT_KEYS
        .iter()
        .position(|name| *name == key)
        .map(|place| place as u8)
}

/// The keys of [`gs_rank`], in the gs parse order.
const EXT_KEYS: [&[u8]; 26] = [
    b"LW", b"LC", b"LJ", b"ML", b"D", b"RI", b"OP", b"op", b"OPM", b"Font", b"BG", b"BG2", b"UCR",
    b"UCR2", b"TR", b"TR2", b"HT", b"FL", b"SM", b"SA", b"BM", b"SMask", b"CA", b"ca", b"AIS",
    b"TK",
];

/// The parameter the ExtGState key of place `rank` sets (Table 57): that of its operator, where
/// there is one. The two keys of one function (`TR` and `TR2`) are one parameter.
fn ext_param(rank: u8) -> Option<Param> {
    Some(match *EXT_KEYS.get(usize::from(rank))? {
        b"LW" => Param::Width,
        b"LC" => Param::Cap,
        b"LJ" => Param::Join,
        b"ML" => Param::Miter,
        b"D" => Param::Dash,
        b"RI" => Param::Intent,
        b"FL" => Param::Flatness,
        b"Font" => Param::Font,
        b"ca" => Param::Alpha(Side::Fill),
        b"CA" => Param::Alpha(Side::Stroke),
        b"OP" => Param::Key("OP"),
        b"op" => Param::Key("op"),
        b"OPM" => Param::Key("OPM"),
        b"BG" | b"BG2" => Param::Key("BG"),
        b"UCR" | b"UCR2" => Param::Key("UCR"),
        b"TR" | b"TR2" => Param::Key("TR"),
        b"HT" => Param::Key("HT"),
        b"SM" => Param::Key("SM"),
        b"SA" => Param::Key("SA"),
        b"BM" => Param::Key("BM"),
        b"SMask" => Param::Key("SMask"),
        b"AIS" => Param::Key("AIS"),
        b"TK" => Param::Key("TK"),
        _ => return None,
    })
}

//
//
//
fn dict_int(object: &Object) -> Option<(i64, bool)> {
    match object {
        Object::Int(value) => Some((i64::from(*value as i32), false)),
        Object::Real(_) => {
            let (value, _) = gs_number(object)?;
            (value.fract() == 0.0 && value.abs() < 2_147_483_648.0).then_some((value as i64, true))
        }
        _ => None,
    }
}

/// A dash array as gs reads it: elements not less than 0 and not all zeros; an empty one is a
/// solid line. The [`dash_valid`] fault of a negative or non-finite element.
///
const DASH_NEGATIVE: &str = "has a negative element";

fn dash_valid(array: &[f64]) -> Result<(), &'static str> {
    if array.iter().any(|value| *value < 0.0 || !value.is_finite()) {
        return Err(DASH_NEGATIVE);
    }
    if !array.is_empty() && array.iter().all(|value| *value == 0.0) {
        return Err("is all zeros");
    }
    Ok(())
}

/// A value that makes its key absent (ISO 32000-2 §7.3.7, §7.3.10): null, or none at the end of a
/// reference.
fn absent(found: Option<&Value>) -> bool {
    found.is_none_or(|found| matches!(found.object(), Some(Object::Null)))
}

/// The modes that gs accepts in `/BM` by name (Table 136 of ISO 32000-1; `Compatible` as
/// Normal): another name is an error.
fn blend_known(name: &[u8]) -> bool {
    matches!(
        name,
        b"Normal"
            | b"Compatible"
            | b"Multiply"
            | b"Screen"
            | b"Overlay"
            | b"Darken"
            | b"Lighten"
            | b"ColorDodge"
            | b"ColorBurn"
            | b"HardLight"
            | b"SoftLight"
            | b"Difference"
            | b"Exclusion"
            | b"Hue"
            | b"Saturation"
            | b"Color"
            | b"Luminosity"
            | b"CompatibleOverprint"
    )
}

/// The note of an annotation `/Rect` of zero width or height, drawn by translation only;
/// [`crate::keeps_text`] keys on it.
pub(crate) const ZERO_RECT: &str =
    "annotation /Rect of zero width or height: the appearance drawn without scaling";

/// The effective `/BM` mode: a name or the first known name of an array, otherwise Normal
/// (§11.3.5).
pub fn blend_effective(blend: &Object) -> &[u8] {
    match blend {
        Object::Name(name) => name.as_bytes(),
        Object::Array(items) => items
            .iter()
            .filter_map(Object::as_name)
            .find(|name| blend_known(name))
            .unwrap_or(b"Normal"),
        _ => b"Normal",
    }
}

/// A `/BM` array as the state holds it: its first item, null where that is no name, then the names
/// [`blend_known`] knows, each once, in the order of the file. Every reader takes either the first
/// item or the first name of a set within the known ones, so the answers are those of the whole
/// array, and a use does not cost the length of the array.
fn blend_reduced(items: &[Object]) -> Object {
    let mut kept: Vec<Object> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item {
            Object::Name(name) if index == 0 || blend_known(name.as_bytes()) => {
                if !kept.contains(item) {
                    kept.push(item.clone());
                }
            }
            _ if index == 0 => kept.push(Object::Null),
            _ => {}
        }
    }
    Object::Array(kept)
}

impl ExtG {
    /// A parse stop at the key of place `rank`: it and the keys further in gs order do not apply.
    fn cut(&mut self, rank: u8) {
        let off = |key: &[u8]| gs_rank(key).is_some_and(|place| place >= rank);
        if off(b"LW") {
            self.width = None;
        }
        if off(b"LC") {
            self.cap = None;
        }
        if off(b"LJ") {
            self.join = None;
        }
        if off(b"ML") {
            self.miter = None;
        }
        if off(b"D") {
            self.dash = None;
        }
        if off(b"RI") {
            self.intent = None;
            self.intent_unknown = false;
        }
        if off(b"OP") {
            self.stroke_overprint = None;
        }
        if off(b"op") {
            self.fill_overprint = None;
        }
        if off(b"OPM") {
            self.mode = None;
        }
        if off(b"Font") {
            self.font = None;
        }
        // The `device` slots: TR, TR2, BG, BG2, UCR, UCR2, HT.
        let keys: [&[u8]; 7] = [b"TR", b"TR2", b"BG", b"BG2", b"UCR", b"UCR2", b"HT"];
        for (slot, key) in self.device.iter_mut().zip(keys) {
            if off(key) {
                *slot = None;
            }
        }
        if off(b"FL") {
            self.flatness = None;
            self.flatness_beyond = false;
        }
        if off(b"SM") {
            self.smoothness = None;
        }
        if off(b"SA") {
            self.adjust = None;
        }
        if off(b"BM") {
            self.blend = None;
        }
        if off(b"SMask") {
            self.mask = None;
        }
        if off(b"CA") {
            self.stroke_alpha = None;
        }
        if off(b"ca") {
            self.fill_alpha = None;
        }
        if off(b"AIS") {
            self.is_shape = None;
        }
        if off(b"TK") {
            self.knockout = None;
        }
        if self.line_beyond.is_some_and(|place| place >= rank) {
            self.line_beyond = None;
        }
        // gs does not read the keys after the stop place: they have no remarks. The remark of the
        // stop key itself stays.
        self.issues.retain(|(place, _)| *place <= rank);
    }

    /// An estimate of the bytes of a parsed ExtGState for `Spent::held`: the dash, a copy of `/BM`,
    /// the function and mask values. The font is a shared `Arc` of the font memory.
    fn weight(&self) -> usize {
        let dash = self.dash.as_ref().map_or(0, |dash| 8 * dash.array.len());
        let blend = self
            .blend
            .as_ref()
            .map_or(0, |blend| 32 * crate::read::items(blend));
        let device = self.device.iter().flatten().count() * ENTRY;
        let mask = self.mask.as_ref().map_or(0, |_| 4 * ENTRY);
        let issues: usize = self
            .issues
            .iter()
            .map(|(_, issue)| match issue {
                Issue::Repair(text)
                | Issue::Content(text)
                | Issue::Stop(text)
                | Issue::Drawn(text)
                | Issue::Chain(text)
                | Issue::Mask(text, _) => ENTRY + text.len(),
            })
            .sum();
        4 * ENTRY + dash + blend + device + mask + issues
    }
}

#[derive(Clone, Debug)]
struct MaskSpec {
    subtype: Name,
    group: Value,
    backdrop: Option<Value>,
    transfer: Option<Value>,
}

/// `/BM /Normal` is one `Arc` per process: resetting the mode in a form group does not allocate.
fn normal_blend() -> Arc<Object> {
    static NORMAL: std::sync::OnceLock<Arc<Object>> = std::sync::OnceLock::new();
    NORMAL
        .get_or_init(|| Arc::new(Object::Name(Name::new(&b"Normal"[..]))))
        .clone()
}

/// A resource pattern.
#[derive(Clone, Debug)]
pub(crate) struct PatternInfo {
    pub(crate) value: Value,
    tiling: bool,
    pub(crate) uncolored: bool,
    /// The space and the shading type of PatternType 2.
    shading: Option<(Arc<ColorSpace>, u8)>,
    /// The `pdf.by_standard` note of a chained key: gs paints nothing with it.
    chain: Option<String>,
    /// The note of its shading's `/ColorSpace` name.
    nested: Option<NestedNote>,
}

/// A shading of a resource or of a pattern.
#[derive(Clone, Debug)]
struct ShadingInfo {
    value: Value,
    space: Arc<ColorSpace>,
    kind: u8,
    /// The note of a `/ColorSpace` name read under the gs reading.
    nested: Option<NestedNote>,
}

/// A top-level name at a nested colour space site (a shading's or an image XObject's
/// `/ColorSpace`, a group `/CS`) under the gs reading.
#[derive(Clone, Debug)]
pub(crate) enum Nested {
    /// `/G`, `/RGB`, `/CMYK`: an inline-image abbreviation (ISO 32000-2 8.9.7, Table 92), read as
    /// its device family before any lookup (D2).
    Device(Name, ColorSpace),
    /// A name outside the families that a `/ColorSpace` resource of the frame of the paint holds:
    /// the value and its place (D1).
    Resource(Name, Value, Place),
    /// A name outside the families not looked up, or not found (a null or dangling entry
    /// included).
    Unknown(Name),
}

/// Where [`Run::nested_name`] looks a name up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NameLookup {
    /// No lookup: a luminosity soft mask group.
    No,
    /// As `cs` looks it up, in the top frame: the frame of the paint, or the frame that runs `Do`.
    Frame,
    /// In the page resources: the page group, read before the page frame exists.
    Page,
}

/// The site of a form group read: the group cache keys by it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum GroupSite {
    /// A form drawn by `Do`.
    Do,
    /// A luminosity soft mask group.
    Luminosity,
    /// An alpha soft mask group or an annotation appearance: today's reading.
    Plain,
}

/// What a group `/CS` name gives beside the group.
#[derive(Clone, Debug)]
pub(crate) enum GroupName {
    /// The note of an abbreviation or of a found resource.
    Note(NestedNote),
    /// A name outside the families that the lookup did not find.
    Unfound(Name),
}

impl Nested {
    /// The place of the found resource: the reading depends on the caller's resources there.
    pub(crate) fn place(&self) -> Option<Place> {
        match self {
            Nested::Resource(_, _, place) => Some(place.clone()),
            _ => None,
        }
    }
}

/// The note of a [`Nested`] reading, without its site prefix.
#[derive(Clone, Debug)]
pub(crate) enum NestedNote {
    /// D2: a drawn `pdf.gs_repair`, never a stop.
    Device(String),
    /// D1: `pdf.gs_reading`.
    Resource(String),
}

impl NestedNote {
    /// The note of `nested` at the key `key` (`/ColorSpace` or `/CS`); `None` for
    /// [`Nested::Unknown`].
    pub(crate) fn of(key: &str, nested: &Nested) -> Option<NestedNote> {
        match nested {
            Nested::Device(name, space) => Some(NestedNote::Device(format!(
                "{key} /{} is an inline-image abbreviation (ISO 32000-2 8.9.7, Table 92): read as \
                 {}",
                quoted(name.as_bytes()),
                space.family()
            ))),
            Nested::Resource(name, _, _) => Some(NestedNote::Resource(format!(
                "{key} /{} names a /ColorSpace resource (ISO 32000-2 8.6.3: a colour space outside \
                 a content stream is given directly): read as that resource",
                quoted(name.as_bytes())
            ))),
            Nested::Unknown(_) => None,
        }
    }

    /// The note as an image dictionary note, with the site prefix `site`.
    fn dict(&self, site: &str) -> DictNote {
        match self {
            NestedNote::Device(text) => DictNote {
                omit: None,
                kind: NoteKind::DrawnRepair,
                text: format!("{site}: {text}"),
            },
            NestedNote::Resource(text) => DictNote {
                omit: None,
                kind: NoteKind::Reading,
                text: format!("{site}: {text}"),
            },
        }
    }
}

/// A form: BBox, `/Matrix`, group. `*_gs` are numbers as gs reads them for the gs chain and the
/// render clip; `beyond` means that some of them were beyond the gs read limit.
#[derive(Clone, Debug)]
struct FormInfo {
    bbox: Rect,
    bbox_gs: Rect,
    matrix: [f64; 6],
    matrix_gs: [f64; 6],
    beyond: bool,
    /// The first of `/BBox`, `/Matrix` whose value is a reference chain: the key, the object named
    /// and the chain's end.
    chain: Option<(&'static [u8], ObjId, ObjId)>,
}

const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// A group and what its `/CS` name gives.
pub(crate) type GroupRead = (Option<Group>, Option<GroupName>);

/// A shading read, or its refusal with the kind of a `/ColorSpace` refusal.
type ShadingFound = Result<Arc<ShadingInfo>, (Refusal, ShadingRefusal)>;

/// A pattern read, or its refusal with the kind of its shading's `/ColorSpace` refusal
/// ([`ShadingRefusal::Other`] for every other refusal).
type PatternFound = Result<Arc<PatternInfo>, (Refusal, ShadingRefusal)>;

/// gs's operand count for the space array `value` of a `cs` or `CS` skipped by the standard, as
/// the array gives it without reading another object: `/Indexed` and `/Separation` 1, `/DeviceN`
/// the length of its names array if it is a direct array; `None` (unknown) for every other family.
///
fn kept_count(value: &Value) -> Option<usize> {
    let family = value.item(0)?;
    let Object::Name(family) = family.object()? else {
        return None;
    };
    match family.as_bytes() {
        b"Indexed" | b"Separation" => Some(1),
        b"DeviceN" => match value.item(1)?.object()? {
            Object::Array(names) => Some(names.len()),
            _ => None,
        },
        _ => None,
    }
}

/// The abbreviations the dictionary of an image XObject holds ([`Run::image_key`]).
#[derive(Default)]
struct Short {
    /// [`DictKeys::abbreviated`].
    alone: Vec<&'static str>,
    /// [`DictKeys::beside`].
    beside: Vec<String>,
}

/// The run caches by value place or object number: a shared object is parsed once, however many
/// contexts and names refer to it. Each entry goes into `Spent::held`.
#[derive(Default)]
pub(crate) struct Caches<'d> {
    /// By place and by the places of the names the parse looked up.
    spaces: Spaces,
    extgs: BTreeMap<Place, Result<Arc<ExtG>, Refusal>>,
    /// By the pattern's place and the place of its shading's `/ColorSpace` resource found by name:
    /// one object reads a different space in each caller's resources. With the names the parse
    /// looked up inside colour-space arrays.
    patterns: BTreeMap<(Place, Option<Place>), (PatternFound, Names)>,
    shadings: BTreeMap<(Place, Option<Place>), (ShadingFound, Names)>,
    pub(crate) fonts: BTreeMap<Place, Result<Arc<Font>, Unloaded>>,
    /// The codes of the characters of own appearance texts.
    pub(crate) codes: crate::own_codes::Kept,
    forms: BTreeMap<ObjId, Result<Arc<FormInfo>, Refusal>>,
    /// A form group: the parse of `/Group` and `/CS` is once per form, site and place of the
    /// `/CS` resource found by name, not per `Do`.
    pub(crate) groups: BTreeMap<(ObjId, GroupSite, Option<Place>), GroupRead>,
    /// Image filters and their census features by the `/Filter` object, if it is by reference.
    filters: BTreeMap<ObjId, Filters>,
    /// By the image and the place of its `/ColorSpace` resource found by name, with the names the
    /// parse looked up inside colour-space arrays.
    images: BTreeMap<(ObjId, Option<Place>), (ImageFound, Names)>,
    /// The choice of `/Alternates` (E10) by the image object: the array walk is once per run, not
    /// per `Do`.
    alternates: BTreeMap<ObjId, Option<Value>>,
    /// The `/Default*` of a context by key and what was said about it: the parse, what was
    /// said, and the found value, for the lookup event from the cache.
    ///
    pub(crate) defaults:
        BTreeMap<(usize, DefaultKey), (DefaultValue, crate::space::Said, Option<Value>)>,
    /// The replacement of places of Device spaces of a shared space: (the space address, the
    /// `/Default*` address) → (the space, the replacement).
    pub(crate) substituted: BTreeMap<(usize, usize), (Arc<ColorSpace>, Arc<ColorSpace>)>,
    /// The contexts whose `/Default*` were parsed on entry outside a soft mask group (measurement
    /// Sh0.9).
    pub(crate) default_outside_mask: std::collections::BTreeSet<usize>,
    _life: std::marker::PhantomData<&'d ()>,
}

/// The XObject kind by `/Subtype`.
#[derive(Clone, Copy)]
enum XKind {
    Image,
    Form,
    Absent,
    Other,
}

/// Path construction operators.
fn construction(name: &[u8]) -> bool {
    matches!(name, b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re")
}

/// Path painting operators.
fn painting(name: &[u8]) -> bool {
    matches!(
        name,
        b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n"
    )
}

/// Text operators that need `BT`.
fn needs_text(name: &[u8]) -> bool {
    matches!(
        name,
        b"Td" | b"TD" | b"Tm" | b"T*" | b"Tj" | b"TJ" | b"'" | b"\"" | b"ET"
    )
}

/// Whether the operands of a text operator met outside a text object fit it: those of a
/// text-showing operator are checked by [`show_fault`]; a positioning operator or `ET` needs its
/// kinds at the end of the operands, as the text operators read them.
fn fitting(name: &[u8], ops: &[Object]) -> bool {
    let kinds: &[Arg] = match name {
        b"Td" | b"TD" => &[Arg::Num; 2],
        b"Tm" => &[Arg::Num; 6],
        _ => &[],
    };
    ops.len()
        .checked_sub(kinds.len())
        .and_then(|from| ops.get(from..))
        .is_some_and(|tail| {
            tail.iter()
                .zip(kinds)
                .all(|(object, kind)| fits(object, *kind))
        })
}

//
//
//
//
fn drawn_fault(name: &[u8], few: bool) -> bool {
    match name {
        b"cs" | b"CS" | b"sc" | b"SC" | b"scn" | b"SCN" | b"g" | b"G" | b"rg" | b"RG" | b"k"
        | b"K" | b"Tj" | b"TJ" => true,
        // gs draws the page as without the operator and its operands, stops under
        // `-dPDFSTOPONERROR`, and ends the page content there inside a text object.
        //
        b"m" | b"l" | b"c" | b"v" | b"y" => true,
        //
        //
        //
        b"\"" | b"re" | b"d" => few,
        _ => false,
    }
}

/// The operand fault of a text-showing operator, checked as `Run::args` and the `TJ` item check
/// do, without a note: `Some((few, text))` with the text they raise, `None` when the operands
/// fit or `name` shows no text.
fn show_fault(name: &[u8], ops: &[Object]) -> Option<(bool, String)> {
    let kinds = crate::text::show_kinds(name);
    if kinds.is_empty() {
        return None;
    }
    let Some(tail) = ops
        .len()
        .checked_sub(kinds.len())
        .and_then(|from| ops.get(from..))
    else {
        let text = format!("too few operands for {}: operator skipped", quoted(name));
        return Some((true, text));
    };
    if tail
        .iter()
        .zip(kinds)
        .any(|(object, kind)| !fits(object, *kind))
    {
        let text = format!(
            "invalid operand type for {}: operator skipped",
            quoted(name)
        );
        return Some((false, text));
    }
    match tail.first() {
        Some(Object::Array(items)) if crate::text::bad_item(items) => {
            Some((false, crate::text::TJ_ITEM.to_owned()))
        }
        _ => None,
    }
}

/// The filters outside ISO 32000-2 Table 6 that gs does not draw a form XObject with (K6) and
/// does not read a font program with.
///
pub(crate) const UNDRAWN_FILTERS: [&[u8]; 6] = [
    b"XXXDecode",
    b"BCPDecode",
    b"TBCPDecode",
    b"ReusableStreamDecode",
    b"PixelDifferenceDecode",
    b"NullEncode",
];

/// The refusal text of a name the resources of `category` do not hold, a byte 0x00 written
/// `#00`.
fn not_found(category: Category, name: &Name) -> Refusal {
    format!(
        "resource /{} /{} not found",
        String::from_utf8_lossy(crate::memo::category_key(category)),
        quoted(name.as_bytes())
    )
}

/// The operators of Table A.1 that take no operands.
///
pub(crate) fn no_operands(name: &[u8]) -> bool {
    matches!(
        name,
        b"b" | b"B"
            | b"b*"
            | b"B*"
            | b"BT"
            | b"BX"
            | b"EX"
            | b"ET"
            | b"EMC"
            | b"f"
            | b"F"
            | b"f*"
            | b"h"
            | b"n"
            | b"q"
            | b"Q"
            | b"s"
            | b"S"
            | b"T*"
            | b"W"
            | b"W*"
    )
}

/// The operators of Table A.1 a glued token holding them is not measured with (`BI` as a
/// part stays, `nBI`).
fn unmeasured_part(name: &[u8]) -> bool {
    matches!(name, b"BI" | b"ID" | b"EI")
}

/// The reading of a glued token by the shapes of its splits into operators of Table A.1, as
/// for an empty operand stack; the caller reads the shapes with operands on the stack.
///
#[derive(Debug, PartialEq, Eq)]
enum Glued<'n> {
    /// (a) The one split, every part taking no operands: gs executes the parts in order (they
    /// are dropped at the first part).
    Parts(Vec<&'n [u8]>),
    /// (b) Every split's first part takes operands: gs skips the token with the operands before
    /// it and stops under `-dPDFSTOPONERROR`.
    Skip,
    /// (c) Every split's first part takes none and a later part does: with the stack empty gs
    /// skips the token and never stops.
    Lenient,
    /// (d) Any other glued token: not measured.
    Other,
}

/// `name` as two operators of Table A.1, the first taking no operands, the second taking some
/// (`fg`: `f` `g`; `Qcm`: `Q` `cm`).
fn two_parts(name: &[u8]) -> Option<(&[u8], &[u8])> {
    (1..=3_usize).find_map(|n| {
        let (first, second) = (name.get(..n)?, name.get(n..)?);
        let takes = known(second) && !no_operands(second) && !unmeasured_part(second);
        (no_operands(first) && takes).then_some((first, second))
    })
}

/// What the splits of a suffix of a glued token hold: a split with an unmeasured part, a split
/// without one that holds a part taking operands, and the number of splits whose parts all take
/// no operands (up to 2).
#[derive(Clone, Copy, Default)]
struct Tail {
    unmeasured: bool,
    operands: bool,
    empty: u8,
}

impl Tail {
    fn any(self) -> bool {
        self.unmeasured || self.operands || self.empty > 0
    }
}

/// The shape of `name`, a glued token ([`glued`]), as for an empty operand stack: every split is
/// weighed by one pass from the end, so the number of splits does not count.
fn glued_shape(name: &[u8]) -> Glued<'_> {
    let len = name.len();
    let mut tails = vec![Tail::default(); len + 1];
    if let Some(end) = tails.get_mut(len) {
        end.empty = 1;
    }
    // The heads at each start: the parts of length 1 to 3 that are operators.
    let heads = |start: usize| {
        (1..=3_usize).filter_map(move |n| {
            let end = start + n;
            name.get(start..end)
                .filter(|part| known(part))
                .map(|part| (part, end))
        })
    };
    for start in (0..len).rev() {
        let mut tail = Tail::default();
        for (part, end) in heads(start) {
            let rest = tails.get(end).copied().unwrap_or_default();
            if unmeasured_part(part) {
                tail.unmeasured |= rest.any();
            } else if no_operands(part) {
                tail.empty = tail.empty.saturating_add(rest.empty).min(2);
                tail.operands |= rest.operands;
                tail.unmeasured |= rest.unmeasured;
            } else {
                tail.operands |= rest.operands || rest.empty > 0;
                tail.unmeasured |= rest.unmeasured;
            }
        }
        if let Some(slot) = tails.get_mut(start) {
            *slot = tail;
        }
    }
    // The shapes of the splits by their first part.
    let (mut a, mut b, mut c, mut d) = (0u8, false, false, false);
    for (part, end) in heads(0) {
        let rest = tails.get(end).copied().unwrap_or_default();
        if unmeasured_part(part) {
            d |= rest.any();
        } else if no_operands(part) {
            a = a.saturating_add(rest.empty).min(2);
            c |= rest.operands;
            d |= rest.unmeasured;
        } else {
            b |= rest.operands || rest.empty > 0;
            d |= rest.unmeasured;
        }
    }
    match (a, b, c, d) {
        (0, true, false, false) => Glued::Skip,
        (0, false, true, false) => Glued::Lenient,
        (1, false, false, false) => {
            // The one split whose parts all take no operands, part by part.
            let mut parts = Vec::new();
            let mut start = 0;
            while start < len {
                let next = heads(start).find(|&(part, end)| {
                    no_operands(part) && tails.get(end).is_some_and(|rest| rest.empty > 0)
                });
                let Some((part, end)) = next else {
                    return Glued::Other;
                };
                parts.push(part);
                start = end;
            }
            Glued::Parts(parts)
        }
        _ => Glued::Other,
    }
}

/// Whether gs skips the unknown operator `name` as one token. Not when the name can be cut into two
/// or more operators of Table A.1 (under the gs reading [`Run::glued_token`]), when its first byte
/// is a digit, a sign or a dot (gs reads a number first: `rp_op_num*`), or when the token is a
/// closing delimiter that reaches the operators (`]`, `>>`, `}`: gs ignores it and keeps the
/// operands).
///
///
///
fn skipped_whole(name: &[u8]) -> bool {
    let Some(first) = name.first() else {
        return false;
    };
    if first.is_ascii_digit() || matches!(first, b'+' | b'-' | b'.') {
        return false;
    }
    if matches!(name, b"]" | b">>" | b"}") {
        return false;
    }
    !glued(name)
}

/// Whether `name` is two or more operators of Table A.1 written together. The longest operator
/// has three bytes: one pass, three bits of state.
fn glued(name: &[u8]) -> bool {
    // Whether the prefixes that end 0, 1 and 2 bytes before the current byte are rows of whole
    // operators.
    let mut cut = [true, false, false];
    for end in 1..=name.len() {
        let whole = cut
            .iter()
            .zip(1..=3_usize)
            .any(|(&row, len)| row && end >= len && name.get(end - len..end).is_some_and(known));
        let [one, two, _] = cut;
        cut = [whole, one, two];
    }
    let [whole, ..] = cut;
    whole && !known(name)
}

/// The operators of Table A.1, one list for the check of a word and for the walk over them.
macro_rules! operators {
    ($($name:literal)*) => {
        /// All operators of Table A.1.
        fn known(name: &[u8]) -> bool {
            matches!(name, $($name)|*)
        }

        const OPERATORS: &[&[u8]] = &[$($name),*];
    };
}

operators! {
    b"b" b"B" b"b*" b"B*" b"BDC" b"BI" b"BMC" b"BT" b"BX" b"c" b"cm" b"CS" b"cs" b"d" b"d0"
    b"d1" b"Do" b"DP" b"EMC" b"ET" b"EX" b"f" b"F" b"f*" b"G" b"g" b"gs" b"h" b"i" b"j" b"J"
    b"K" b"k" b"l" b"m" b"M" b"MP" b"n" b"q" b"Q" b"re" b"RG" b"rg" b"ri" b"s" b"S" b"SC" b"sc"
    b"SCN" b"scn" b"sh" b"T*" b"Tc" b"Td" b"TD" b"Tf" b"Tj" b"TJ" b"TL" b"Tm" b"Tr" b"Ts" b"Tw"
    b"Tz" b"v" b"w" b"W" b"W*" b"y" b"'" b"\""
}

/// Whether the unknown word `name` is a proper beginning of an operator ([`known`]): the word a
/// content stream cut inside an operator ends with.
fn cut_operator(name: &[u8]) -> bool {
    OPERATORS
        .iter()
        .any(|operator| operator.len() > name.len() && operator.starts_with(name))
}

impl<'i, 'd> Run<'i, 'd> {
    /// Whether the token at `at` ends with the last byte of the content.
    fn last_byte(&self, at: At) -> bool {
        self.frame()
            .is_some_and(|frame| at.to >= frame.content.len())
    }

    /// The last `kinds.len()` operands of the needed kinds; too few or a wrong kind is G, extra
    /// ones are class 2.
    pub(crate) fn args<'o>(
        &mut self,
        name: &[u8],
        operands: &'o [Object],
        kinds: &[Arg],
        at: At,
    ) -> Option<&'o [Object]> {
        let need = kinds.len();
        if operands.len() < need {
            self.operand_repair(
                name,
                operands,
                true,
                format!("too few operands for {}: operator skipped", quoted(name)),
                at,
            );
            return None;
        }
        let tail = operands.get(operands.len() - need..)?;
        if tail
            .iter()
            .zip(kinds)
            .any(|(object, kind)| !fits(object, *kind))
        {
            self.operand_repair(
                name,
                operands,
                false,
                format!(
                    "invalid operand type for {}: operator skipped",
                    quoted(name)
                ),
                at,
            );
            return None;
        }
        if operands.len() > need {
            self.extra(name, |run| {
                run.content(
                    format!(
                        "extra operands for {}: the last {need} are taken (class 2)",
                        quoted(name)
                    ),
                    at.from,
                );
            });
        }
        Some(tail)
    }

    /// The operand numbers as gs reads them for the gs chain and the render. A number beyond the gs
    /// read limit is exact, with `pdf.gs_limit`.
    pub(crate) fn gs_values(&mut self, name: &[u8], operands: &[Object], at: At) -> Vec<f64> {
        let mut beyond = false;
        let values = operands
            .iter()
            .map(|object| {
                let (value, over) = gs_number(object).unwrap_or((0.0, false));
                beyond |= over;
                value
            })
            .collect();
        if beyond {
            self.gs_limit_number(&quoted(name), at.from);
        }
        values
    }

    /// `pdf.gs_limit`: a number beyond the gs read limit (`what` is where).
    fn gs_limit_number(&mut self, what: &str, at: usize) {
        self.note(
            "pdf.gs_limit",
            format!(
                "number in {what}: |integer part| ≥ 2^31 (real) or above 2^32 − 1 (integer); the value is taken by the standard"
            ),
            at,
        );
    }

    /// Whether there are enough operands: the check goes before the list of kinds, which for
    /// DeviceN with N names would cost N per `sc`. Too few is as in `args`.
    ///
    fn enough(&mut self, name: &[u8], operands: &[Object], need: usize, at: At) -> bool {
        if operands.len() < need {
            self.operand_repair(
                name,
                operands,
                true,
                format!("too few operands for {}: operator skipped", quoted(name)),
                at,
            );
            return false;
        }
        true
    }

    /// Too few operands or an invalid operand type (of `operands`): the operator is skipped.
    /// Drawn for a colour operator (`cs CS sc SC scn SCN g G rg RG k K`). Drawn for `Tj` and `TJ`
    /// with either fault and for `"` with too few operands (`few`), in every stream kind: gs
    /// draws the page as without the operator. Any other operator stays a refusal, not measured.
    /// `'` with either fault performs `T*` (D1 (a); `q_int`, `q_none`); `"` with a type fault
    /// whose third operand is a string, second a number and first not a number sets the character
    /// spacing only (D1 (b); `dq_aw_name`, `dq_aw_str`), any other type fault skips it
    /// (`dq_ac_name`, `dq_s_*`, `dq_strings`). Without the gs reading both stay a refusal.
    ///
    ///
    ///
    ///
    ///
    ///
    ///
    ///
    fn operand_repair(
        &mut self,
        name: &[u8],
        operands: &[Object],
        few: bool,
        text: String,
        at: At,
    ) {
        // The skipped operator's record (`operands`) comes with the note; a path
        // construction operator marks the path, a state operator its parameters.
        self.skip(name, "operands", |run| {
            run.operand_skip(name, operands, few, text, at);
        });
    }

    /// [`Run::operand_repair`]'s notes.
    fn operand_skip(&mut self, name: &[u8], operands: &[Object], few: bool, text: String, at: At) {
        // The open marks are dropped at an operand fault (not measured with a closer after it:
        // gs draws alike either way).
        if let Some(frame) = self.frame_mut() {
            frame.drop_marks();
        }
        if few && self.unpaired_args && matches!(name, b"BDC" | b"DP") {
            // The property list was a dictionary whose items do not pair, dropped with its tag
            // on the stack; gs skips the operator. The note of the drop carries the stop class.
            //
            self.drawn_repair(text, at.from);
        } else if self.it.gs_reading && name == b"'" {
            crate::text::next_line(self);
            let fault = if few {
                "too few operands"
            } else {
                "invalid operand type"
            };
            let text = format!("{fault} for ': read as T*, the show skipped");
            self.stop_repair(text, at.from);
        } else if self.it.gs_reading && name == b"\"" && !few {
            let tail = operands.get(operands.len().saturating_sub(3)..);
            let spacing = match tail {
                Some([first, second, Object::Str(_)]) if number(first).is_none() => {
                    number(second).map(|_| second)
                }
                _ => None,
            };
            let Some(second) = spacing else {
                self.stop_repair(text, at.from);
                return;
            };
            let value = num(second);
            let gs = self.gs_values(name, std::slice::from_ref(second), at);
            if let Some(frame) = self.frame_mut() {
                let state = &mut frame.state.text;
                state.char_spacing = value;
                state.gs.char_spacing = gs.first().map_or(0.0, |v| *v as f32);
            }
            self.spare(Param::CharSpace);
            self.stop_repair(
                "invalid operand type for \": the character spacing set from its second operand, \
                 the rest skipped",
                at.from,
            );
        } else if drawn_fault(name, few) {
            self.stop_repair(text, at.from);
        } else if name == b"'" {
            // gs `pdfwrite` never stops on it.
            self.lenient_repair(text, at.from);
        } else {
            self.repair(text, at.from);
        }
    }

    /// The filter of the form stream `value` if `/Filter` is a name of [`UNDRAWN_FILTERS`]; gs
    /// draws the page without such a form. Likewise any name that is not a filter of ISO 32000-2
    /// Table 6 the reader maps ([`ifpdf_cos::filter::Filter::from_name`]), not an image codec name,
    /// not `/Crypt` and not `/BrotliDecode`, as `/Filter` itself or as an item of a filter array.
    /// gs draws a form whose `/BrotliDecode` data are Brotli, so that name keeps its refusal. The
    /// answer of a form is kept for the run.
    ///
    ///
    ///
    fn undrawn_filter(&mut self, value: &Value) -> Result<Option<String>, Error> {
        let Some(id) = value.id() else {
            return self.undrawn_filter_read(value);
        };
        if let Some(found) = self.memo.undrawn.get(&id) {
            return Ok(found.clone());
        }
        let found = self.undrawn_filter_read(value)?;
        let bytes = ENTRY + found.as_ref().map_or(0, String::len);
        self.memo.retain(bytes, Some(id))?;
        self.memo.undrawn.insert(id, found.clone());
        Ok(found)
    }

    /// [`Run::undrawn_filter`], read.
    fn undrawn_filter_read(&mut self, value: &Value) -> Result<Option<String>, Error> {
        #[cfg(test)]
        crate::memo::look("filter", value.holder(), None);
        const CODECS: [&[u8]; 8] = [
            b"DCTDecode",
            b"DCT",
            b"JPXDecode",
            b"JBIG2Decode",
            b"CCITTFaxDecode",
            b"CCF",
            b"Crypt",
            b"BrotliDecode",
        ];
        let Some(filter) = self.key(value, b"Filter")? else {
            return Ok(None);
        };
        let unknown = |name: &&[u8]| {
            UNDRAWN_FILTERS.contains(name)
                || (ifpdf_cos::filter::Filter::from_name(name).is_none() && !CODECS.contains(name))
        };
        Ok(match filter.object() {
            Some(Object::Array(items)) => items.iter().filter_map(Object::as_name).find(unknown),
            Some(object) => object.as_name().filter(unknown),
            None => None,
        }
        .map(quoted))
    }

    /// A name the resources do not hold at `cs`/`CS`, `gs`, `scn`/`SCN` in a Pattern space,
    /// `sh`, `Do` and `BDC /OC`: gs skips the operator (the `/OC` content is visible). Drawn
    /// with or without the dictionary of the category or `/Resources` (absent, null or
    /// referring to an object the file does not define), on the page, inherited and in nested
    /// streams, so the category no longer narrows it.
    ///
    ///
    /// Under the stop variant gs stops on the miss by the shape of the entry that made it
    /// ([`search::Miss`]): on the page always, but for `scn` only with the page `/Resources` null
    /// or undefined or the category null; in a form, a pattern cell or an annotation appearance
    /// always, but not for a pattern cell's null `/Resources`, and for an undefined item or a
    /// calling stream's dangling entry only when no stream below holds the name.
    ///
    ///
    /// A miss where a reference on the search path points to a number above `/Size`
    /// (`Run::above`) never stops, at any level: the object is missing by ISO 32000-2 Table 15
    /// and gs reads it, so the note is `pdf.by_standard` about that object, with and without the
    /// stop variant; the operator is skipped as before. `operator` and `name` name it.
    fn missing(
        &mut self,
        operator: &str,
        category: Category,
        name: &Name,
        text: String,
        at: usize,
    ) -> Result<(), Error> {
        // A `Do` or `sh` of a missing name is left out whole.
        let omit = match category {
            Category::XObject => Omit::operator(b"Do", "resource_missing"),
            Category::Shading => Omit::operator(b"sh", "resource_missing"),
            _ => None,
        };
        let mut result = Ok(());
        if category == Category::Pattern {
            // The colour stays without a pattern: its paints are left out.
            let stroke = operator.contains("SCN");
            self.pattern_omitting(stroke, "resource_missing", None, |run| {
                result = run.missing_note(operator, category, name, text, at);
            });
            return result;
        }
        let note = |run: &mut Self| {
            result = run.missing_note(operator, category, name, text, at);
        };
        match category {
            // A `cs` or `gs` skipped leaves its parameters as they were.
            Category::ColorSpace | Category::ExtGState => {
                self.skip(operator.as_bytes(), "resource_missing", note);
            }
            _ => self.omitting(omit, note),
        }
        result
    }

    /// [`Run::missing`]'s notes.
    fn missing_note(
        &mut self,
        operator: &str,
        category: Category,
        name: &Name,
        text: String,
        at: usize,
    ) -> Result<(), Error> {
        let (miss, held) = std::mem::take(&mut self.miss);
        if let Some(end) = self.above.take() {
            let note = format!(
                "{operator}: resource /{} /{}: object {} is above /Size: missing (ISO 32000-2 \
                 Table 15)",
                String::from_utf8_lossy(crate::memo::category_key(category)),
                quoted(name.as_bytes()),
                end.num
            );
            self.note(crate::BY_STANDARD, note, at);
            return Ok(());
        }
        // The appearance of a kept annotation: only a category its own `/Resources` holds
        // null stops (`n117-ap_cat_n`; undefined does not, `ap_cat_m`).
        let kept_stop = self.kept()
            && self.it.gs_stop
            && self
                .frame()
                .is_some_and(|frame| frame.level == Level::Annotation)
            && miss == Miss::Own(Dangle::Category(Null::Direct));
        // In a soft mask group under the switch gs paints as with no soft mask.
        //
        let drop = self.mask_drop_here();
        if kept_stop {
            self.repair(format!("{text}{}", ifpdf_model::GS_STOP), at);
        } else if let Some(index) = drop
            && self.miss_stops(category, miss, held)?
        {
            self.drop_mask(index, text, at);
        } else if self.stops_here() && self.miss_stops(category, miss, held)? {
            // At a cut site gs ends the page there.
            if self.cuts_here() {
                self.cut(text, at);
            } else {
                self.repair(format!("{text}{}", ifpdf_model::GS_STOP), at);
            }
        } else {
            self.drawn_repair(text, at);
        }
        Ok(())
    }

    //
    fn miss_stops(&mut self, category: Category, miss: Miss, held: bool) -> Result<bool, Error> {
        if self.page_level() {
            if category != Category::Pattern {
                return Ok(true);
            }
            return Ok(match miss {
                // `pat_res_n`, `pat_res_m` stop; `pat_res_a`, `pat_cat_a`, `undef_pattern` not.
                Miss::Plain => {
                    let raw = self.page.dict().get(b"Resources");
                    matches!(
                        self.memo.null_of(raw)?,
                        Some(Null::Direct | Null::Undefined)
                    )
                }
                // `pat_cat_m`, `pat_item_m`.
                Miss::Own(Dangle::Category(Null::Undefined) | Dangle::Item(Null::Undefined)) => {
                    false
                }
                _ => true,
            });
        }
        Ok(match miss {
            // `patc_res_n`, `patc_res_n_x`.
            Miss::Resources(Null::Direct) => self
                .frame()
                .is_none_or(|frame| frame.level != Level::Pattern),
            // `form_item_m` against `form_item_m_x`; `form2_cat_mid`, `form2_item_mid`.
            Miss::Own(Dangle::Item(Null::Undefined)) | Miss::Caller => !held,
            _ => true,
        })
    }

    /// The first of `keys` of `holder` whose value is a reference chain (an object whose value is a
    /// reference): the key, the object named and the chain's end.
    fn chained(
        &self,
        holder: &Value,
        keys: &[&'static [u8]],
    ) -> Option<(&'static [u8], ObjId, ObjId)> {
        let dict = holder.dict()?;
        keys.iter().find_map(|key| match dict.get(key) {
            Some(Object::Ref(first)) => match self.memo.doc.follow(*first) {
                Ok(Chain::End(end)) if end != *first => Some((*key, *first, end)),
                _ => None,
            },
            _ => None,
        })
    }

    /// The entry `name` of `category` in the resources of `context` as written: a reference is
    /// not followed; `None` where the category or the entry is not there.
    fn written_entry(
        &mut self,
        context: usize,
        category: Category,
        name: &Name,
    ) -> Result<Option<Object>, Error> {
        if self.memo.empty(context) {
            return Ok(None);
        }
        let key = crate::memo::category_key(category);
        // The subdictionary is not copied: `BDC` may repeat on a big `/Properties`.
        let sub = match self
            .memo
            .resources(context)
            .and_then(|resources| resources.dict().get(key))
        {
            Some(Object::Dict(dict)) => return Ok(dict.get(name.as_bytes()).cloned()),
            Some(Object::Ref(id)) => *id,
            _ => return Ok(None),
        };
        Ok(self.memo.end_value(sub)?.and_then(|sub| {
            sub.dict()
                .and_then(|dict| dict.get(name.as_bytes()).cloned())
        }))
    }

    /// The start of the note of the entry `name` of `category` in the top frame's resources whose
    /// lookup failed with `error` because gs reads it as no value: a reference that names a
    /// compressed object that is a single reference, or a chain that loops. An entry of
    /// `/ExtGState`, `/ColorSpace`, `/Pattern`, `/Shading`, `/XObject`; also the `/XObject`
    /// category itself ([`Gone::Category`]). `None` for any other failure, category or an entry
    /// not in those resources: the lookup refuses as before.
    fn unusable_entry(
        &mut self,
        category: Category,
        name: &Name,
        error: &Error,
    ) -> Result<Option<Gone>, Error> {
        if !matches!(
            category,
            Category::ExtGState
                | Category::ColorSpace
                | Category::Pattern
                | Category::Shading
                | Category::XObject
        ) {
            return Ok(None);
        }
        let Some(context) = self.frame().map(|frame| frame.context) else {
            return Ok(None);
        };
        if self.memo.empty(context) {
            return Ok(None);
        }
        let key = crate::memo::category_key(category);
        let sub = self
            .memo
            .resources(context)
            .and_then(|resources| resources.dict().get(key));
        // Only references are read further, and only they are copied.
        let entry = match sub {
            Some(Object::Dict(dict)) => dict.get(name.as_bytes()).and_then(Object::as_ref_id),
            Some(&Object::Ref(id)) => {
                let what = format!("/{}", String::from_utf8_lossy(key));
                if category == Category::XObject
                    && let Some(text) = self.memo.unusable_text(id, error, &what)
                {
                    return Ok(Some(Gone::Category(text)));
                }
                self.memo
                    .end_value(id)?
                    .and_then(|sub| sub.dict()?.get(name.as_bytes())?.as_ref_id())
            }
            _ => None,
        };
        let Some(id) = entry else {
            return Ok(None);
        };
        let what = format!(
            "/{} /{}",
            String::from_utf8_lossy(key),
            quoted(name.as_bytes())
        );
        Ok(self.memo.unusable_text(id, error, &what).map(Gone::Entry))
    }

    /// Under the gs reading a resource entry that gs reads as no value ([`Run::unusable_entry`])
    /// is drawn as gs draws it, in every stream kind: `operator` is skipped; with a pattern the
    /// fill or stroke paints nothing and gs never stops on it ([`Run::drawn_repair`]), with the
    /// other categories it stops under `-dPDFSTOPONERROR` ([`Run::stop_repair`]: in a Type 3 glyph
    /// the page content is cut, in a soft mask group the mask dropped). The `/XObject` category is
    /// an empty one: the note, and then the name's note as for a name it does not hold. Any other
    /// failure is `error` again.
    fn gone(
        &mut self,
        operator: &[u8],
        category: Category,
        name: &Name,
        error: Error,
        at: usize,
    ) -> Result<(), Error> {
        if !self.memo.doc.gs_reading() {
            return Err(error);
        }
        let Some(gone) = self.unusable_entry(category, name, &error)? else {
            return Err(error);
        };
        let op = quoted(operator);
        let shown = quoted(name.as_bytes());
        match gone {
            Gone::Category(text) => {
                self.stop_repair(format!("{op}: {text}: read as an empty category"), at);
                let text = format!("{op}: {}", not_found(category, name));
                self.missing(&op, category, name, text, at)
            }
            Gone::Entry(text) => {
                match category {
                    Category::Pattern => {
                        self.pattern_omitting(
                            operator == b"SCN",
                            "resource_missing",
                            None,
                            |run| {
                                run.drawn_repair(
                                    format!(
                                        "{op}: {text}: the fill or stroke with the pattern paints \
                                     nothing"
                                    ),
                                    at,
                                );
                            },
                        );
                    }
                    Category::ColorSpace => self.skip(operator, "resource_missing", |run| {
                        run.stop_repair(
                            format!(
                                "{op}: {text}: a colour space that does not parse: {op} is \
                                 skipped, the space and the colour stay"
                            ),
                            at,
                        );
                    }),
                    Category::ExtGState => self.skip(operator, "resource_missing", |run| {
                        run.stop_repair(format!("{text}: {op} /{shown} is skipped"), at);
                    }),
                    _ => {
                        // A `Do` or `sh` skipped is left out whole.
                        let omit = match category {
                            Category::XObject => Omit::operator(b"Do", "resource_missing"),
                            Category::Shading => Omit::operator(b"sh", "resource_missing"),
                            _ => None,
                        };
                        self.omitting(omit, |run| {
                            run.stop_repair(format!("{text}: {op} /{shown} is skipped"), at);
                        });
                    }
                }
                Ok(())
            }
        }
    }

    /// A glued token under the gs reading outside `BX`…`EX`, by its shape ([`glued_shape`])
    /// and the operand stack. ISO 32000-2 §7.8.2: an unrecognised operator outside `BX`…`EX`
    /// is an error; gs reads it as below. With operands on the stack: (a') the parts run, the
    /// operands dropped at the first part (`1 fQ`, gs never stops); (e) two parts, the first
    /// taking none and the second some, the first runs without the operands and the second is
    /// skipped, a kind gs stops on (`0.5 fg`, `… Qcm`); (b) as with an empty stack; any other
    /// shape (d).
    ///
    fn glued_token(&mut self, name: &[u8], ops: &mut Vec<Object>, at: At) -> Result<(), Error> {
        let text = format!("unknown operator {}: skipped", quoted(name));
        let empty = ops.is_empty();
        match glued_shape(name) {
            Glued::Parts(parts) => {
                let list: Vec<String> = parts.iter().map(|part| quoted(part)).collect();
                let tail = if empty {
                    ""
                } else {
                    "; the operands before it dropped"
                };
                self.drawn_repair(
                    format!(
                        "unknown operator {}: read as the operators {}{tail}",
                        quoted(name),
                        list.join(" ")
                    ),
                    at.from,
                );
                ops.clear();
                for part in parts {
                    self.dispatch(part, ops, at)?;
                }
            }
            Glued::Skip => self.stop_repair(text, at.from),
            Glued::Lenient if empty => self.lenient_repair(text, at.from),
            Glued::Lenient if let Some((first, second)) = two_parts(name) => {
                ops.clear();
                self.dispatch(first, ops, at)?;
                self.stop_repair(
                    format!(
                        "unknown operator {}: read as the operators {} {}: {} skipped without \
                         operands",
                        quoted(name),
                        quoted(first),
                        quoted(second),
                        quoted(second)
                    ),
                    at.from,
                );
            }
            Glued::Lenient | Glued::Other => self.repair(text, at.from),
        }
        Ok(())
    }

    /// A glued token inside `BX`…`EX` under the gs reading. By ISO 32000-2 §7.8.2 an
    /// unrecognised operator there is ignored without error, with its operands, and nothing
    /// stops; gs runs the shapes (a), (a'), (a'') as their parts and stops on (b): those get
    /// `pdf.by_standard`, any other shape the class A note.
    ///
    fn glued_in_compat(&mut self, name: &[u8], at: At) {
        // Noted where gs reads such a token otherwise (`docs/guide/compatibility.md`).
        let differs = matches!(glued_shape(name), Glued::Parts(_) | Glued::Skip);
        if differs {
            self.note(
                crate::BY_STANDARD,
                format!(
                    "by the standard (ISO 32000-2 §7.8.2): unknown operator {} in BX…EX skipped",
                    quoted(name)
                ),
                at.from,
            );
        } else {
            self.content(
                format!(
                    "unknown operator {} in BX…EX skipped (§7.8.2, class A)",
                    quoted(name)
                ),
                at.from,
            );
        }
    }

    /// Execute an operator.
    /// The execution of an operator. The operands stay in `ops` (the run buffer is reused); text
    /// operators are given them whole.
    pub(crate) fn dispatch(
        &mut self,
        name: &[u8],
        ops: &mut Vec<Object>,
        at: At,
    ) -> Result<(), Error> {
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let compat = frame.compat > 0;
        let in_path = frame.path.open();
        let in_text = frame.text.is_some();
        let nested = frame.text.as_ref().is_some_and(|text| text.nested);
        let brace = frame.brace;
        if !known(name) {
            // gs drops the open marks at an unknown operator it reports; it reads a glued
            // token as its operators.
            if !(self.it.gs_reading && glued(name))
                && let Some(frame) = self.frame_mut()
            {
                frame.drop_marks();
            }
            if compat && self.it.gs_reading && glued(name) {
                self.glued_in_compat(name, at);
            } else if compat {
                self.content(
                    format!(
                        "unknown operator {} in BX…EX skipped (§7.8.2, class A)",
                        quoted(name)
                    ),
                    at.from,
                );
            } else {
                let text = format!("unknown operator {}: skipped", quoted(name));
                if name == b"{" {
                    // gs skips `{` with the operands before it, in every stream kind.
                    //
                    //
                    self.drawn_repair(text, at.from);
                } else if matches!(name, b")" | b">") && !ops.is_empty() {
                    // gs ignores the token and keeps the operands before it, which only the gs
                    // reading does (`Run::token`); here they are dropped, another drawing. With
                    // no operand before the token skipping and ignoring coincide: R4 below.
                    //
                    self.repair(text, at.from);
                } else if self.it.gs_reading && glued(name) {
                    return self.glued_token(name, ops, at);
                } else if self.last_byte(at) && cut_operator(name) {
                    // The stream ends inside an operator (ISO 32000-2 7.8.2).
                    self.truncated("ISO 32000-2 7.8.2", |run| {
                        if skipped_whole(name) {
                            run.drawn_repair(text, at.from);
                        } else {
                            run.repair(text, at.from);
                        }
                    });
                } else if skipped_whole(name) {
                    self.drawn_repair(text, at.from);
                } else if name == b"}" && brace {
                    // A `}` after a `{` in its stream is skipped with the operands before it, with
                    // and without the gs reading, in every stream kind.
                    //
                    //
                    self.drawn_repair(text, at.from);
                } else {
                    self.repair(text, at.from);
                }
            }
            return Ok(());
        }
        if in_path && !construction(name) && !painting(name) && !matches!(name, b"W" | b"W*") {
            // gs draws `Do` and `sh` in place silently and keeps the path and a pending `W`, as
            // `BI`.
            let text = |run| {
                let name = quoted(name);
                format!("{name} inside path construction (Figure 9, class 2): {run}the path stays")
            };
            if matches!(name, b"Do" | b"sh") {
                self.misplaced(name, |run| run.content(text("executed, "), at.from));
            } else {
                self.content(text(""), at.from);
            }
        }
        if needs_text(name) && !in_text {
            // Outside a text object gs draws an operand fault of `Tj`, `TJ` and `"` as without
            // the operator, so the operand check of D4 runs first; without the gs reading `'` and
            // the type fault of `"` keep the refusal. With fitting operands gs reads the
            // operator; ISO 32000-2 9.4.1 and Figure 9 give no reading. The positioning operators
            // act as inside, `ET` does nothing, a show runs as `crate::text` reads it outside a
            // text object.
            //
            //
            match show_fault(name, ops) {
                Some((few, text)) if drawn_fault(name, few) => {
                    self.skip(name, "operands", |run| run.stop_repair(text, at.from));
                    return Ok(());
                }
                // Read by `crate::text` as inside a text object.
                //
                Some((few, _))
                    if self.it.gs_reading && (name == b"'" || (name == b"\"" && !few)) => {}
                None if fitting(name, ops) => self.misplaced(name, |run| {
                    run.drawn_repair(
                        format!("{} outside a text object: read", quoted(name)),
                        at.from,
                    );
                }),
                _ => {
                    self.skip(name, "misplaced", |run| {
                        run.repair(
                            format!("{} outside a text object: skipped", quoted(name)),
                            at.from,
                        );
                    });
                    return Ok(());
                }
            }
        }
        if in_text {
            if matches!(name, b"q" | b"Q") {
                self.content(
                    format!("{} inside BT (class 2): takes effect", quoted(name)),
                    at.from,
                );
            } else if name == b"BT" && nested {
                //
                //
                self.lenient_repair("BT inside a text object: executed", at.from);
            } else if construction(name)
                || painting(name)
                || matches!(name, b"cm" | b"W" | b"W*" | b"sh" | b"Do" | b"BT")
            {
                // gs draws them in place with a warning and stops on none under
                // `-dPDFSTOPONERROR`; a pending text clip takes effect only at `ET` (ISO 32000-2
                // §9.3.6), and a nested `BT` ends nothing (`crate::text`).
                //
                self.misplaced(name, |run| {
                    run.drawn_repair(
                        format!("{} inside a text object: drawn", quoted(name)),
                        at.from,
                    );
                });
            }
        }
        match name {
            b"q" => self.save(ops, at),
            b"Q" => self.restore(ops, at),
            b"cm" => self.concat(ops, at),
            b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" => self.line_state(name, ops, at),
            b"gs" => self.ext_state(ops, at),
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => self.construct(name, ops, at),
            b"W" | b"W*" => self.clip(name, ops, at),
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                self.paint_path(name, ops, at)
            }
            b"CS" | b"cs" => self.set_space(name, ops, at),
            b"SC" | b"sc" | b"SCN" | b"scn" => self.set_color(name, ops, at),
            b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" => self.device_color(name, ops, at),
            b"sh" => self.shade(ops, at),
            b"Do" => self.invoke(ops, at),
            b"BMC" | b"BDC" | b"EMC" | b"MP" | b"DP" => self.marked(name, ops, at),
            b"BX" => {
                if let Some(frame) = self.frame_mut() {
                    frame.compat += 1;
                }
                self.args(name, ops, &[], at);
                self.emit(name, ops, at);
                Ok(())
            }
            b"EX" => {
                self.args(name, ops, &[], at);
                match self.frame_mut() {
                    Some(frame) if frame.compat > 0 => frame.compat -= 1,
                    _ => self.content("EX without BX (class 2)", at.from),
                }
                self.emit(name, ops, at);
                Ok(())
            }
            b"d0" | b"d1" => self.glyph_metrics(name, ops, at),
            b"BI" => {
                let omit = Omit::operator(b"BI", "image_dict");
                self.omitting(omit, |run| run.repair("BI without data", at.from));
                Ok(())
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                self.show_tint(name, ops, at)?;
                crate::text::operator(self, name, std::mem::take(ops), at)
            }
            _ => crate::text::operator(self, name, std::mem::take(ops), at),
        }
    }

    //
    //
    //
    fn show_tint(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        if show_fault(name, ops).is_some() {
            return Ok(());
        }
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let text = &frame.state.text;
        if text.font.is_none() || text.size == 0.0 || text.scale == 0.0 {
            return Ok(());
        }
        let render = text.render;
        self.tint_stop(
            name,
            matches!(render, 0 | 2 | 4 | 6),
            matches!(render, 1 | 2 | 5 | 6),
            at.from,
        )
    }

    fn save(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        self.args(b"q", ops, &[], at);
        self.saves += 1;
        if self.saves > self.it.options.limits.saves {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(at.from).stream.id());
            return Err(crate::memo::limit("page q depth limit exceeded", place));
        }
        // A copy holds beyond the previous one what is its own: the dash and the colour components.
        // The dashes in the `q` stacks are at most one operand stack's worth: otherwise `[N
        // numbers] 0 d q` × K holds K dashes.
        let Some(frame) = self.frames.last() else {
            return Ok(());
        };
        let (dash, own) = frame.state.own(frame.origin());
        let place = frame.content.pos(at.from).stream.id();
        let bytes = std::mem::size_of::<GState<'_>>() + own;
        self.saved_bytes += bytes;
        self.hold_dash(dash, Some(place))?;
        if let Some(frame) = self.frame_mut() {
            let mut copy = frame.state.clone();
            copy.saved_dash = dash;
            copy.saved_bytes = bytes;
            frame.saved.push(copy);
        }
        self.emit(b"q", ops, at);
        Ok(())
    }

    fn restore(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        self.args(b"Q", ops, &[], at);
        let restored = match self.frames.last_mut() {
            Some(frame) => match frame.saved.pop() {
                Some(mut state) => {
                    self.saved_dash = self.saved_dash.saturating_sub(state.saved_dash);
                    self.saved_bytes = self.saved_bytes.saturating_sub(state.saved_bytes);
                    // Inside a text object the text matrices are its state, not of the graphics;
                    // outside one `Q` restores those its `q` saved, as gs does.
                    //
                    if frame.text.is_some() {
                        state.text.matrix = frame.state.text.matrix;
                        state.text.line = frame.state.text.line;
                        state.text.known = frame.state.text.known;
                    }
                    frame.state = state;
                    true
                }
                None => false,
            },
            None => false,
        };
        if !restored {
            self.drawn_repair("Q without q: skipped", at.from);
            return Ok(());
        }
        self.saves = self.saves.saturating_sub(1);
        self.emit(b"Q", ops, at);
        Ok(())
    }

    fn concat(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(b"cm", ops, &[Arg::Num; 6], at) else {
            return Ok(());
        };
        let mut m = [0.0; 6];
        for (slot, value) in m.iter_mut().zip(args) {
            *slot = num(value);
        }
        let mut gs = [0.0; 6];
        for (slot, value) in gs.iter_mut().zip(self.gs_values(b"cm", args, at)) {
            *slot = value;
        }
        if let Some(frame) = self.frame_mut() {
            frame.state.ctm = Matrix::read(m, gs).then(&frame.state.ctm);
        }
        self.emit(b"cm", ops, at);
        Ok(())
    }

    /// The line parameters: the numbers are as gs reads them, the cap and join codes are with gs
    /// extensions.
    fn line_state(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        match name {
            b"w" => {
                let Some(args) = self.args(name, ops, &[Arg::Num], at) else {
                    return Ok(());
                };
                let mut width = self
                    .gs_values(name, args, at)
                    .first()
                    .copied()
                    .unwrap_or(1.0);
                if width < 0.0 {
                    self.content(
                        "negative line width is read as |w| (§8.4.3.2, class 2)",
                        at.from,
                    );
                    width = width.abs();
                }
                if let Some(frame) = self.frame_mut() {
                    frame.state.line.width = width;
                }
            }
            b"J" | b"j" => {
                let Some(args) = self.args(name, ops, &[Arg::Num], at) else {
                    return Ok(());
                };
                // `J` 0…3 (3 is a triangular cap), `j` 0…4 (3 is 'no join', 4 is triangular); an
                // integer written as a real is an integer with a gs warning; a fractional one and
                // one out of range: the operator is skipped (measurement Z3).
                let top = if name == b"J" { 3.0 } else { 4.0 };
                let object = args.first();
                let value = self
                    .gs_values(name, args, at)
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                if !(0.0..=top).contains(&value) || value.fract() != 0.0 {
                    let text = format!("{} outside 0…{top} or fractional: skipped", quoted(name));
                    self.skip(name, "value", |run| {
                        if name == b"j" {
                            // gs skips `j` and stops on it under `-dPDFSTOPONERROR`; ISO 32000-2
                            // 8.4.3.4, Table 55.
                            run.stop_repair(format!("{text} (ISO 32000-2 8.4.3.4)"), at.from);
                        } else {
                            run.repair(text, at.from);
                        }
                    });
                    return Ok(());
                }
                if matches!(object, Some(Object::Real(_))) {
                    self.content(
                        format!(
                            "{}: an integer written as a real, read as {value} (class A)",
                            quoted(name)
                        ),
                        at.from,
                    );
                }
                if value == top || (name == b"j" && value == 3.0) {
                    self.content(
                        format!(
                            "{value} {} outside ISO 32000 (0…2): an extension (class 2)",
                            quoted(name)
                        ),
                        at.from,
                    );
                }
                if let Some(frame) = self.frame_mut() {
                    if name == b"J" {
                        frame.state.line.cap = value as u8;
                    } else {
                        frame.state.line.join = value as u8;
                    }
                }
            }
            b"M" => {
                let Some(args) = self.args(name, ops, &[Arg::Num], at) else {
                    return Ok(());
                };
                let value = self
                    .gs_values(name, args, at)
                    .first()
                    .copied()
                    .unwrap_or(10.0);
                if value < 1.0 {
                    self.content("M less than 1 (class 2)", at.from);
                }
                if let Some(frame) = self.frame_mut() {
                    frame.state.line.miter = value;
                }
            }
            b"d" => {
                let Some(args) = self.args(name, ops, &[Arg::Array, Arg::Num], at) else {
                    return Ok(());
                };
                let (Some(Object::Array(items)), Some(phase)) = (args.first(), args.get(1)) else {
                    return Ok(());
                };
                // Numbers as gs reads them; a negative phase is allowed (ISO 32000-2:2020
                // §8.4.3.6): class 1.
                let mut beyond = false;
                let array: Option<Vec<f64>> = items
                    .iter()
                    .map(|item| {
                        gs_number(item).map(|(value, over)| {
                            beyond |= over;
                            value
                        })
                    })
                    .collect();
                let phase = gs_number(phase).map(|(value, over)| {
                    beyond |= over;
                    value
                });
                let (Some(array), Some(phase)) = (array, phase) else {
                    // gs skips `d` and stops on it under `-dPDFSTOPONERROR`; ISO 32000-2 8.4.3.6
                    // makes the dash array one of numbers. With and without the gs reading (it
                    // only skips an operator).
                    //
                    self.skip(name, "value", |run| {
                        run.stop_repair("dash is not made of numbers: skipped", at.from);
                    });
                    return Ok(());
                };
                if let Err(reason) = dash_valid(&array) {
                    // A negative element is skipped and gs stops on it under `-dPDFSTOPONERROR`;
                    // the other kinds keep the refusal.
                    self.skip(name, "value", |run| {
                        if reason == DASH_NEGATIVE {
                            run.stop_repair(format!("dash {reason}: skipped"), at.from);
                        } else {
                            run.repair(format!("dash {reason}: skipped"), at.from);
                        }
                    });
                    return Ok(());
                }
                if beyond {
                    self.gs_limit_number(&quoted(name), at.from);
                }
                if let Some(frame) = self.frame_mut() {
                    frame.state.line.dash = Arc::new(Dash { array, phase });
                }
            }
            b"ri" => {
                let Some(args) = self.args(name, ops, &[Arg::Name], at) else {
                    return Ok(());
                };
                let intent = args
                    .first()
                    .map(name_of)
                    .unwrap_or_else(|| Name::new(Vec::new()));
                // An unknown name is `RelativeColorimetric`, as in gs and by §8.6.5.8 (decision
                // 2026-11-28, item 3): a reset, not the previous one.
                let intent = if intent_known(intent.as_bytes()) {
                    intent
                } else {
                    self.content(
                        "unknown rendering intent ri: RelativeColorimetric (§8.6.5.8, class A)",
                        at.from,
                    );
                    Name::new(&b"RelativeColorimetric"[..])
                };
                self.memo.feature(Feature::Intent);
                if let Some(frame) = self.frame_mut() {
                    frame.state.intent = intent;
                }
            }
            _ => {
                let Some(args) = self.args(name, ops, &[Arg::Num], at) else {
                    return Ok(());
                };
                let value = args.first().map_or(1.0, num);
                if !(0.0..=100.0).contains(&value) {
                    self.content("i outside 0…100 (class 2)", at.from);
                }
                // gs sets `i` greater than 1 to 1; the common clamp 0.2…100 is in the render.
                //
                let flatness = self
                    .gs_values(name, args, at)
                    .first()
                    .copied()
                    .unwrap_or(1.0)
                    .min(1.0);
                if let Some(frame) = self.frame_mut() {
                    frame.state.flatness = flatness;
                }
            }
        }
        self.emit(name, ops, at);
        Ok(())
    }

    // ---- paths ----

    fn construct(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let kinds: &[Arg] = match name {
            b"m" | b"l" => &[Arg::Num; 2],
            b"c" => &[Arg::Num; 6],
            b"v" | b"y" | b"re" => &[Arg::Num; 4],
            _ => &[],
        };
        let Some(args) = self.args(name, ops, kinds, at) else {
            return Ok(());
        };
        let n = self.gs_values(name, args, at);
        let value = |index: usize| n.get(index).copied().unwrap_or(0.0);
        let current = self.frame().and_then(|frame| frame.path.current);
        let needs_point = matches!(name, b"l" | b"c" | b"v" | b"y");
        if needs_point && current.is_none() {
            self.omitting(Some(Omit::path("misplaced")), |run| {
                run.repair(
                    format!("{} without a current point: skipped", quoted(name)),
                    at.from,
                );
            });
            return Ok(());
        }
        if name == b"h" && current.is_none() {
            self.content("h without a path: nothing (class 2)", at.from);
            self.emit(name, ops, at);
            return Ok(());
        }
        let span = self.span(at);
        if let Some(frame) = self.frame_mut() {
            let path = &mut frame.path;
            let (cx, cy) = current.unwrap_or((0.0, 0.0));
            let segment = match name {
                b"m" => {
                    path.current = Some((value(0), value(1)));
                    path.start = path.current;
                    Segment::Move(value(0), value(1))
                }
                b"l" => {
                    path.current = Some((value(0), value(1)));
                    Segment::Line(value(0), value(1))
                }
                b"c" => {
                    path.current = Some((value(4), value(5)));
                    Segment::Curve(value(0), value(1), value(2), value(3), value(4), value(5))
                }
                // Table 59: for `v` the first control point is the current one.
                b"v" => {
                    path.current = Some((value(2), value(3)));
                    Segment::Curve(cx, cy, value(0), value(1), value(2), value(3))
                }
                // for `y` the second control point is the end one.
                b"y" => {
                    path.current = Some((value(2), value(3)));
                    Segment::Curve(value(0), value(1), value(2), value(3), value(2), value(3))
                }
                b"re" => {
                    path.current = Some((value(0), value(1)));
                    path.start = path.current;
                    Segment::Rect(value(0), value(1), value(2), value(3))
                }
                _ => {
                    path.current = path.start;
                    Segment::Close
                }
            };
            path.path.segments.push(segment);
            if let Some(span) = span {
                path.spans.push(span);
            }
        }
        self.segments()?;
        self.emit(name, ops, at);
        Ok(())
    }

    fn clip(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        self.args(name, ops, &[], at);
        let span = self.span(at);
        if let Some(frame) = self.frame_mut() {
            if frame.path.clip.is_some() {
                frame.path.repeats += 1;
            }
            frame.path.clip = Some(if name == b"W" {
                FillRule::NonZero
            } else {
                FillRule::EvenOdd
            });
            if let Some(span) = span {
                frame.path.spans.push(span);
            }
        }
        self.segments()?;
        self.emit(name, ops, at);
        Ok(())
    }

    fn paint_path(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        self.args(name, ops, &[], at);
        let (fill, stroke, close) = match name {
            b"S" => (None, true, false),
            b"s" => (None, true, true),
            b"f" | b"F" => (Some(FillRule::NonZero), false, false),
            b"f*" => (Some(FillRule::EvenOdd), false, false),
            b"B" => (Some(FillRule::NonZero), true, false),
            b"B*" => (Some(FillRule::EvenOdd), true, false),
            b"b" => (Some(FillRule::NonZero), true, true),
            b"b*" => (Some(FillRule::EvenOdd), true, true),
            _ => (None, false, false),
        };
        let span = self.span(at);
        let Some(frame) = self.frame_mut() else {
            return Ok(());
        };
        let mut built = std::mem::take(&mut frame.path);
        // A path with a skipped construction operator births
        // the paint's record, whole if nothing of the path is left; `n` and a clip births none.
        let kind = match (fill.is_some(), stroke) {
            (true, true) => Some(Painted::FillStroke),
            (true, false) => Some(Painted::Fill),
            (false, true) => Some(Painted::Stroke),
            (false, false) => None,
        };
        let mut clip_mark = None;
        if built.skipped.is_some() || built.repaired.is_some() {
            clip_mark = self.clip_mark(&built);
            if let Some(mark) = built.repaired.take().filter(|_| kind.is_some()) {
                self.wait(mark);
            }
        }
        if let (Some(kind), Some(skip)) = (kind, built.skipped.take()) {
            let empty = built.path.segments.is_empty();
            let bounds = self.path_box(&built.path, kind);
            let omit = Omit {
                whole: empty,
                ..Omit::part(kind, skip.reason)
                    .bounds(Bounds::Page(bounds))
                    .family(skip.family)
            };
            self.birth(omit, skip.code, &skip.text, skip.at);
        }
        if built.path.segments.is_empty() {
            self.content(
                format!("{} without a path: nothing (class 2)", quoted(name)),
                at.from,
            );
            self.emit(name, ops, at);
            // No clip is pushed: the later paints are not clipped at all.
            if let Some(mark) = &clip_mark {
                self.raise(Param::Clip, mark);
            }
            return Ok(());
        }
        // A paint whose tint function leaves fewer results than outputs.
        self.tint_stop(name, fill.is_some(), stroke, at.from)?;
        if close && built.current.is_some() {
            built.path.segments.push(Segment::Close);
        }
        if let Some(span) = span {
            built.spans.push(span);
        }
        let visible = self.visible() && !self.frame().is_some_and(|frame| frame.mode.paint_off);
        if visible && (fill.is_some() || stroke) {
            self.memo.feature(Feature::Path);
            if stroke {
                self.memo.feature(Feature::Stroke);
                //
                //
                //
                if self.frame().is_some_and(|frame| {
                    matches!(*frame.state.stroke.space, ColorSpace::Pattern { .. })
                        && !tiling_color(&frame.state.stroke)
                }) {
                    self.memo.feature(Feature::StrokePattern);
                }
            }
            if let Some(frame) = self.frame() {
                let colors: Vec<_> = [
                    fill.map(|_| frame.state.fill.clone()),
                    stroke.then(|| frame.state.stroke.clone()),
                ]
                .into_iter()
                .flatten()
                .collect();
                for color in colors {
                    self.color_features(&color)?;
                }
            }
        }
        // `B`, `b` with a tiling pattern fill: the fill tiles are drawn before the stroke (the
        // fill, then the stroke: ISO 32000-1 §8.5.3.1): the stroke, its cells and the `W` clip
        // go as a continuation after the tiles.
        let late = visible
            && stroke
            && fill.is_some()
            && self
                .frame()
                .is_some_and(|frame| tiling_color(&frame.state.fill));
        // The paint that runs a tiling cell is the cell's outer paint.
        let outer = match kind {
            Some(kind)
                if visible
                    && self.frame().is_some_and(|frame| {
                        (fill.is_some() && tiling_color(&frame.state.fill))
                            || (stroke && tiling_color(&frame.state.stroke))
                    }) =>
            {
                let bounds = self.path_box(&built.path, kind);
                Some(self.outer(kind, bounds, at.from))
            }
            _ => None,
        };
        let painted = self.paint(
            PaintKind::Path {
                path: &built.path,
                fill,
                stroke: stroke && !late,
                clip: built.clip,
            },
            &built.spans,
        );
        if painted
            && visible
            && let Some(kind) = kind
        {
            let bounds = self.path_box(&built.path, kind);
            if !self.cal_record(kind, fill.is_some(), stroke, (|| bounds, None), at.from)? {
                let uses = Use::Path {
                    fill: fill.is_some(),
                    stroke,
                };
                self.mend_colours(uses);
                if self.under_mark() {
                    self.state_repairs(
                        &Omit::part(kind, "").bounds(Bounds::Page(bounds)),
                        uses,
                        outer.as_ref().map(|outer| outer.occurrence),
                        at.from,
                    );
                }
            }
        }
        if late
            && painted
            && let Some(outer) = outer.clone()
        {
            self.emit(name, ops, at);
            let late = Box::new(LateStroke {
                path: Arc::new(built.path),
                spans: built.spans,
                clip: built.clip,
                outer,
                clip_mark,
            });
            let cell = self.frame().and_then(|frame| {
                let color = &frame.state.fill;
                color.pattern.clone().map(|pattern| Cell {
                    outer: with_object(&late.outer, &pattern),
                    pattern,
                    color: color.clone(),
                    stroke: false,
                    ready: None,
                    next: 0,
                    ran: false,
                    then: None,
                    layers: self.context,
                })
            });
            match cell {
                Some(mut cell) => {
                    cell.then = Some(Then::Late(late));
                    if let Some(frame) = self.frame_mut() {
                        frame.cont = Some(Cont::Cells(vec![cell]));
                    }
                }
                None => late_stroke(self, *late)?,
            }
            return Ok(());
        }
        if let Some(rule) = built.clip {
            let segments = built.path.segments.len();
            let (parent, ctm, flatness) = match self.frame() {
                Some(frame) => (
                    frame.state.clip.clone(),
                    frame.state.ctm,
                    frame.state.flatness,
                ),
                None => return Ok(()),
            };
            self.push_clip(
                Clip::Path {
                    parent,
                    path: Arc::new(built.path),
                    ctm,
                    rule,
                    flatness,
                },
                segments,
            )?;
            if let Some(mark) = &clip_mark {
                self.raise(Param::Clip, mark);
            }
        }
        self.emit(name, ops, at);
        // The cells of tiling patterns are executed at every drawing (decision 2).
        if visible
            && painted
            && let Some(outer) = &outer
        {
            let mut cells = Vec::new();
            if let Some(frame) = self.frame() {
                let colors = [
                    fill.map(|_| (&frame.state.fill, false)),
                    stroke.then_some((&frame.state.stroke, true)),
                ];
                for (color, stroke) in colors.into_iter().flatten() {
                    if let Some(pattern) = &color.pattern
                        && pattern.tiling
                    {
                        cells.push(Cell {
                            outer: with_object(outer, pattern),
                            pattern: pattern.clone(),
                            color: color.clone(),
                            stroke,
                            ready: None,
                            next: 0,
                            ran: false,
                            then: None,
                            layers: self.context,
                        });
                    }
                }
            }
            if !cells.is_empty()
                && let Some(frame) = self.frame_mut()
            {
                frame.cont = Some(Cont::Cells(cells));
            }
        }
        Ok(())
    }

    /// The mark the clip of `built` leaves for the paints after it: of the path's first skipped
    /// construction operator, else of its first operand read another way. The clip is then another
    /// one than the file asks for, or none.
    #[cold]
    #[inline(never)]
    fn clip_mark(&self, built: &crate::run::PathBuild) -> Option<Arc<repairs::Mark>> {
        built.clip.filter(|_| self.takes_repairs)?;
        let Some(skip) = built.skipped.as_ref() else {
            let mark = built.repaired.as_ref()?;
            return Some(Arc::new(repairs::Mark {
                reason: Param::Clip.reason(),
                clause: mark.clause,
                code: mark.code,
                text: Arc::clone(&mark.text),
                stream: mark.stream,
                offset: mark.offset,
                own: false,
            }));
        };
        let (stream, offset) = self.place_at(skip.at);
        Some(Arc::new(repairs::Mark {
            reason: Param::Clip.reason(),
            clause: Omit::part(Painted::Fill, skip.reason)
                .family(skip.family)
                .clause_of(skip.code, &skip.text),
            code: skip.code,
            text: Arc::from(skip.text.as_str()),
            stream,
            offset,
            own: false,
        }))
    }

    /// The record of a paint (a path, a show, a stencil; `bounds` and `object` its own) whose
    /// fill or stroke colour space is a CalRGB or CalGray with a fault of [`crate::cal_check`]
    /// (ISO 32000-2 Tables 62, 63): the converter draws nothing of that colour, with
    /// the note [`crate::CalFault::note`]; or whose side a skipped `scn`/`SCN` left without its
    /// pattern ([`GState::pattern_gone`]); or whose side's space paints nothing by a fault
    /// noted where it was set ([`GState::space_fault`]; an uncoloured pattern in a Pattern space
    /// over a Pattern space, 8.7.3.3). The record carries that note's code and text, the fill's
    /// first, whole when no painted part is left. The answer: whether the paint is left out whole.
    pub(crate) fn cal_record(
        &mut self,
        kind: Painted,
        fill: bool,
        stroke: bool,
        (bounds, object): (impl FnOnce() -> Option<Rect>, Option<ObjId>),
        at: usize,
    ) -> Result<bool, Error> {
        let Some(frame) = self.frame() else {
            return Ok(false);
        };
        // One a soft mask group inherits under a default space is drawn there as without that
        // default space.
        let mask = frame.mode.mask;
        let cal = |color: &Color<'d>| {
            (matches!(*color.space, ColorSpace::CalRGB(_) | ColorSpace::CalGray(_))
                && !(mask && color.default_outside))
                .then(|| color.space.clone())
        };
        // A side left without its pattern by a skipped `scn`/`SCN` paints nothing.
        let [fill_gone, stroke_gone] = &frame.state.pattern_gone;
        let gone = |color: &Color<'d>, mark: &Option<Arc<crate::run::PatternGone>>| {
            mark.clone().filter(|_| color.pattern.is_none())
        };
        let gones = [
            fill.then(|| gone(&frame.state.fill, fill_gone)).flatten(),
            stroke
                .then(|| gone(&frame.state.stroke, stroke_gone))
                .flatten(),
        ];
        // A space fault that paints nothing leaves the paint out.
        let [fill_fault, stroke_fault] = &frame.state.space_fault;
        let nothing = |color: &Color<'d>, mark: &Option<Arc<crate::run::SpaceFault>>| {
            if let Some(mark) = mark
                && Arc::ptr_eq(&mark.space, &color.space)
            {
                return Some(mark.text.clone());
            }
            let over_pattern = matches!(&*color.space, ColorSpace::Pattern { base: Some(base) }
                if matches!(**base, ColorSpace::Pattern { .. }));
            (over_pattern && color.pattern.as_ref().is_some_and(|p| p.uncolored))
                .then(|| crate::space::PATTERN_UNDER_PATTERN.to_string())
        };
        let nothings = [
            fill.then(|| nothing(&frame.state.fill, fill_fault))
                .flatten(),
            stroke
                .then(|| nothing(&frame.state.stroke, stroke_fault))
                .flatten(),
        ];
        let spaces = [
            fill.then(|| cal(&frame.state.fill)).flatten(),
            stroke.then(|| cal(&frame.state.stroke)).flatten(),
        ];
        if spaces.iter().all(Option::is_none)
            && gones.iter().all(Option::is_none)
            && nothings.iter().all(Option::is_none)
        {
            return Ok(false);
        }
        let mut faults = [None, None];
        for (fault, space) in faults.iter_mut().zip(&spaces) {
            if let Some(space) = space {
                *fault = crate::space::cal_painted(&mut self.memo, space)?;
            }
        }
        let [fill_left, stroke_left] = [0, 1].map(|side| {
            faults.get(side).is_some_and(Option::is_some)
                || gones.get(side).is_some_and(Option::is_some)
                || nothings.get(side).is_some_and(Option::is_some)
        });
        let whole = (!fill || fill_left) && (!stroke || stroke_left);
        // The fill's side first, as the paint runs.
        for ((fault, gone), nothing) in faults.iter().zip(&gones).zip(nothings) {
            let (reason, code, text) = match (fault, gone, nothing) {
                (Some(fault), _, _) => ("colour", "pdf.content", fault.note().to_string()),
                (None, Some(gone), _) => (gone.reason, gone.code, gone.text.clone()),
                (None, None, Some(text)) => ("colour", "pdf.content", text),
                (None, None, None) => continue,
            };
            let omit = Omit {
                whole,
                clause: fault
                    .is_none()
                    .then_some(gone.as_ref())
                    .flatten()
                    .and_then(|gone| gone.clause),
                ..Omit::part(kind, reason)
                    .bounds(Bounds::Page(bounds()))
                    .object(object)
            };
            self.birth(omit, code, &text, at);
            return Ok(whole);
        }
        Ok(false)
    }

    /// The record `omit` of an object whose own space `space` has a Cal fault (Table 63): the
    /// converter refuses the space, so the object is not drawn (the answer).
    fn cal_space_record(
        &mut self,
        omit: Omit,
        space: &ColorSpace,
        at: usize,
    ) -> Result<bool, Error> {
        let fault = crate::space::cal_painted(&mut self.memo, space)?;
        if let Some(fault) = &fault {
            self.birth(omit, "pdf.content", fault.note(), at);
        }
        Ok(fault.is_some())
    }

    /// The features of the painting colour: the space, and for a shading pattern its type and
    /// space.
    pub(crate) fn color_features(&mut self, color: &Color<'d>) -> Result<(), Error> {
        if color.gs_differs {
            self.default_gs_differs += 1;
        }
        self.space_features(&color.space)?;
        if let Some(pattern) = &color.pattern
            && let Some((space, kind)) = &pattern.shading
        {
            self.memo.feature(Feature::ShadingPattern);
            self.shading_feature(*kind);
            self.space_features(space)?;
        }
        Ok(())
    }

    /// The features of the painting space.
    pub(crate) fn space_features(&mut self, space: &ColorSpace) -> Result<(), Error> {
        // CalRGB and CalGray in the tree of the painting space of a soft mask (and of the groups
        // nested in it): the render's mask target has no model for them (`prepare`, 'R5+').
        //
        if self.frame().is_some_and(|frame| frame.mode.mask) && cal_inside(space) {
            self.memo.feature(Feature::CalInSoftMask);
        }
        let feature = match space {
            ColorSpace::DeviceGray => Some(Feature::DeviceGray),
            ColorSpace::DeviceRGB => Some(Feature::DeviceRgb),
            ColorSpace::DeviceCMYK => Some(Feature::DeviceCmyk),
            ColorSpace::CalGray(_) => Some(Feature::CalGray),
            ColorSpace::CalRGB(_) => Some(Feature::CalRgb),
            ColorSpace::CalCMYK(_) => Some(Feature::CalCmyk),
            ColorSpace::Lab(_) => Some(Feature::Lab),
            ColorSpace::IccBased { .. } => Some(Feature::IccBased),
            ColorSpace::Indexed { base, .. } => {
                self.memo.feature(Feature::Indexed);
                return self.space_features(base);
            }
            ColorSpace::Pattern { base } => {
                if let Some(base) = base {
                    return self.space_features(base);
                }
                None
            }
            // A name cut at byte 0 to `All` or `None` is not the special name.
            ColorSpace::Separation { name, cut, .. } => Some(match name.as_bytes() {
                b"All" if !cut => Feature::SeparationAll,
                b"None" if !cut => Feature::SeparationNone,
                _ => Feature::Separation,
            }),
            ColorSpace::DeviceN { .. } => {
                if space.nchannel() {
                    self.memo.feature(Feature::NChannel);
                }
                Some(Feature::DeviceN)
            }
        };
        if let Some(feature) = feature {
            self.memo.feature(feature);
        }
        Ok(())
    }

    // ---- colour ----

    /// The data length of an inline image with the dictionary `dict` as the edit scanner counts it
    /// (`inline_length`), a named space from the resources of the current frame.
    fn inline_expected(&mut self, dict: &ifpdf_model::Dict) -> Result<Option<u128>, Error> {
        // The space the count asks for, if any.
        let asked = std::cell::RefCell::new(None);
        let length = inline_length(dict, &|space| {
            asked.replace(Some(space.clone()));
            None
        });
        let components = match asked.into_inner() {
            None => return Ok(length),
            Some(Object::Name(name)) => match name.as_bytes() {
                b"I" | b"Indexed" => None,
                family => match device(family, true) {
                    Some(space) => Some(space.components()),
                    None => (self.space_named(&name, Dangling::Passes)?)
                        .and_then(|space| space.ok())
                        .map(|(space, _)| space.components()),
                },
            },
            Some(space) => {
                let read = self.parse_looking(Node::Inline(space), self.it.gs_reading)?;
                read.0.ok().map(|(space, _)| space.components())
            }
        };
        Ok(inline_length(dict, &|_| components))
    }

    /// The space of a resource or family by operand name; `None`: the resources do not hold the
    /// name.
    fn space_named(
        &mut self,
        name: &Name,
        dangling: Dangling,
    ) -> Result<Option<Result<Parsed, Refusal>>, Error> {
        Ok(self.space_found(name, dangling)?.map(|(space, _)| space))
    }

    /// [`Self::space_named`] with the resource it resolved (`None` for a family name).
    fn space_found(&mut self, name: &Name, dangling: Dangling) -> Result<Option<Named>, Error> {
        if let Some(space) = device(name.as_bytes(), false) {
            return Ok(Some((Ok((Arc::new(space), None)), None)));
        }
        let name = self.operand_name(name);
        let Some((value, place, _)) = self.resolve(Category::ColorSpace, &name, dangling)? else {
            return Ok(None);
        };
        let space = self.space_at(place, value.clone(), self.it.gs_reading)?.0;
        Ok(Some((space, Some(value))))
    }

    /// Parse a space at a site, with the member lookup of the gs reading if `lookup`: the
    /// parse and the names it looked up.
    fn parse_looking(
        &mut self,
        node: Node,
        lookup: bool,
    ) -> Result<(Result<Parsed, Refusal>, Looked), Error> {
        if !lookup {
            return Ok((parse_read(&mut self.memo, node)?, None));
        }
        let mut members = Members {
            run: self,
            looked: Vec::new(),
        };
        let found = parse_read(&mut members, node)?;
        Ok((found, Some(members.looked.into())))
    }

    /// Whether the names a cached parse looked up resolve to the same places in the current
    /// frame: each checked by [`Run::quiet_place`], an operator.
    fn holds(&mut self, names: &[(Name, Option<Place>)]) -> Result<bool, Error> {
        for (name, place) in names {
            self.count_member()?;
            if self.quiet_place(name)? != *place {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// [`Self::space_of`] whose looked-up names go into `names` (a shading, a pattern, an image:
    /// their cache entries keep them).
    fn space_into(
        &mut self,
        value: Value,
        lookup: bool,
        names: &mut Vec<(Name, Option<Place>)>,
    ) -> Result<Result<Parsed, Refusal>, Error> {
        let (found, looked) = self.space_of(value, lookup)?;
        names.extend(looked.iter().flat_map(|looked| looked.iter().cloned()));
        Ok(found)
    }

    /// [`parse_entry`] of a DeviceN `/Colorants` entry at the inks' first setting, with the member
    /// lookup of the gs reading: a name entry is resolved and its value parsed in place of it.
    ///
    pub(crate) fn entry_parse(&mut self, node: Node) -> Result<Result<ColorSpace, Refusal>, Error> {
        if !self.it.gs_reading {
            return parse_entry(&mut self.memo, node);
        }
        let mut members = Members {
            run: self,
            looked: Vec::new(),
        };
        parse_entry(&mut members, node)
    }

    /// A member lookup of the gs reading is an operator.
    pub(crate) fn count_member(&mut self) -> Result<(), Error> {
        self.count_operator(
            "page operator limit exceeded: names inside colour-space arrays",
            |run| {
                run.frame()
                    .map(|frame| frame.content.pos(frame.pos).stream.id())
            },
        )
    }

    /// The space of a value by place: one parse per place per run; with the member lookup of the
    /// gs reading if `lookup`, and the names it looked up. An entry holds where its parse made the
    /// lookup exactly if `lookup` and its names resolve as they did (D4): each name is checked by
    /// [`Run::quiet_place`], an operator. Where they lead elsewhere the place gets one more entry
    /// ([`Spaces`]).
    pub(crate) fn space_at(
        &mut self,
        place: Place,
        value: Value,
        lookup: bool,
    ) -> Result<(Result<Parsed, Refusal>, Looked), Error> {
        let first = SpaceLink::First(place, lookup);
        let mut link = first.clone();
        while let Some((number, node)) = self.cache.spaces.at(&link) {
            let name = match node {
                SpaceNode::Parsed(found, looked) => return Ok((found.clone(), looked.clone())),
                SpaceNode::Name(name) => name.clone(),
            };
            self.count_member()?;
            link = SpaceLink::Next(number, self.quiet_place(&name)?);
        }
        let holder = value.holder();
        let (found, looked) = self.parse_looking(Node::File(value), lookup)?;
        self.memo
            .retain(space_entry_weight(&found, &looked), Some(holder))?;
        // The path of this parse. Two parses that agree on the first names ask for the same next
        // one; a node that disagrees all the same is left without its link.
        let mut link = first;
        for (name, place) in looked.as_deref().unwrap_or_default() {
            let known = match self.cache.spaces.at(&link) {
                Some((number, SpaceNode::Name(known))) if known == name => Some(number),
                _ => None,
            };
            let number = match known {
                Some(number) => number,
                None => {
                    self.memo.retain(link.node_weight(), Some(holder))?;
                    self.cache.spaces.put(link, SpaceNode::Name(name.clone()))
                }
            };
            link = SpaceLink::Next(number, place.clone());
        }
        self.memo.retain(link.node_weight(), Some(holder))?;
        self.cache
            .spaces
            .put(link, SpaceNode::Parsed(found.clone(), looked.clone()));
        Ok((found, looked))
    }

    /// The space of a nested value (`/ColorSpace` of a shading and an image, `/CS` of a group): by
    /// reference one parse per object per run; a direct one is parsed within the held count, its
    /// cache entry of the owner holds it. With the member lookup if `lookup` ([`Self::space_at`]).
    pub(crate) fn space_of(
        &mut self,
        value: Value,
        lookup: bool,
    ) -> Result<(Result<Parsed, Refusal>, Looked), Error> {
        if let Some(id) = value.id() {
            return self.space_at(Place::Object(id), value, lookup);
        }
        let holder = value.holder();
        let (found, looked) = self.parse_looking(Node::File(value), lookup)?;
        if let Ok((space, _)) = &found {
            self.memo.retain(space.weight(), Some(holder))?;
        }
        Ok((found, looked))
    }

    /// A resource in the resources of the top frame; for inherited ones, class A or G.
    pub(crate) fn lookup(
        &mut self,
        category: Category,
        name: &Name,
        dangling: Dangling,
    ) -> Result<Option<Value>, Error> {
        Ok(self
            .resolve(category, name, dangling)?
            .map(|(value, _, _)| value))
    }

    /// A lookup step beyond the resources of the top frame is an operator.
    ///
    fn walk(&mut self) -> Result<(), Error> {
        self.count_operator(
            "page operator limit exceeded: probes of the page resources and of the calling streams",
            |run| {
                run.frame()
                    .map(|frame| frame.content.pos(frame.pos).stream.id())
            },
        )
    }

    /// An ExtGState by resource name.
    /// `None`: the resources do not hold the name.
    fn ext_named(&mut self, name: &Name) -> Result<Option<Result<Arc<ExtG>, Refusal>>, Error> {
        let name = self.operand_name(name);
        let Some((value, place, _)) = self.resolve(Category::ExtGState, &name, Dangling::Stops)?
        else {
            return Ok(None);
        };
        self.ext_at(value, place).map(Some)
    }

    /// The ExtGState `value` of the place `place`, parsed once.
    fn ext_at(&mut self, value: Value, place: Place) -> Result<Result<Arc<ExtG>, Refusal>, Error> {
        if let Some(found) = self.cache.extgs.get(&place) {
            return Ok(found.clone());
        }
        let holder = value.holder();
        let found = self.ext_info(value, &place)?.map(Arc::new);
        let weight = match &found {
            Ok(ext) => ext.weight(),
            Err(refusal) => refusal.len(),
        };
        self.memo.retain(ENTRY + weight, Some(holder))?;
        self.cache.extgs.insert(place, found.clone());
        Ok(found)
    }

    //
    //
    //
    //
    //
    fn miss_kept(&mut self) -> Result<bool, Error> {
        if self.above.is_some() || matches!(self.miss.0, Miss::Resources(_)) {
            return Ok(true);
        }
        if !self.it.gs_stop || !self.page_level() {
            return Ok(false);
        }
        let raw = self.page.dict().get(b"Resources");
        Ok(matches!(
            self.memo.null_of(raw)?,
            Some(Null::Direct | Null::Undefined)
        ))
    }

    fn set_space(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(name, ops, &[Arg::Name], at) else {
            return Ok(());
        };
        let resource = args
            .first()
            .map(name_of)
            .unwrap_or_else(|| Name::new(Vec::new()));
        let named = match self.space_found(&resource, Dangling::Stops) {
            Ok(named) => named,
            Err(error) => {
                return self.gone(name, Category::ColorSpace, &resource, error, at.from);
            }
        };
        let keeps_miss = named.is_none() && self.miss_kept()?;
        let (space, value) = match named {
            Some(found) => found,
            // `/G`, `/RGB`, `/CMYK` are inline image abbreviations (ISO 32000-2 8.9.7, Table
            // 92), no `cs` operand (8.6.8, Table 73); with no resource of that name gs reads
            // the device space, never a stop.
            None if !keeps_miss
                && device(resource.as_bytes(), false).is_none()
                && let Some(space) = device(resource.as_bytes(), true) =>
            {
                self.miss = Default::default();
                self.skip(name, "value", |run| {
                    run.drawn_repair(
                        format!(
                            "{}: /{} is an inline image abbreviation (ISO 32000-2 Table 92) and \
                             no /ColorSpace resource holds it: read as /{}",
                            quoted(name),
                            quoted(resource.as_bytes()),
                            space.family()
                        ),
                        at.from,
                    );
                });
                (Ok((Arc::new(space), None)), None)
            }
            None => {
                let text = not_found(Category::ColorSpace, &resource);
                let text = format!("{}: {text}", quoted(name));
                return self.missing(
                    &quoted(name),
                    Category::ColorSpace,
                    &resource,
                    text,
                    at.from,
                );
            }
        };
        let mut by_n = false;
        let mut nothing = None;
        let space = match space {
            Ok((space, reading)) => {
                if let Some(reading) = reading {
                    by_n = reading.by_n;
                    nothing.clone_from(&reading.nothing);
                    for note in &reading.notes {
                        if matches!(note.kind, NoteKind::StopRepair) {
                            // The inner Separation is set; a stop under the switch.
                            self.skip(name, "value", |run| {
                                run.stop_repair(
                                    format!("{}: {}", quoted(name), note.text),
                                    at.from,
                                );
                            });
                        } else {
                            self.space_note(name, note, at.from);
                        }
                    }
                    for note in &reading.named {
                        self.space_note(name, &named_note(&quoted(name), note), at.from);
                    }
                }
                space
            }
            Err(refusal) if above_size(&refusal) => {
                // A member above `/Size` is missing by the standard, gs reads the object;
                // never a stop.
                let text = format!(
                    "{}: colour space /{}: {refusal}: skipped",
                    quoted(name),
                    quoted(resource.as_bytes())
                );
                self.skip(name, "value", |run| {
                    run.note(crate::BY_STANDARD, text, at.from);
                });
                // The kept colour of that side carries the mark, with gs's operand count where
                // the resource's space array gives it.
                let count = value.as_ref().and_then(kept_count);
                if let Some(frame) = self.frame_mut() {
                    let color = if name == b"cs" {
                        &mut frame.state.fill
                    } else {
                        &mut frame.state.stroke
                    };
                    color.size_skip = Some(SizeSkip { count });
                }
                return Ok(());
            }
            Err(refusal) => {
                let text = format!("{}: {refusal}", quoted(name));
                self.skip(name, "value", |run| {
                    if kept(&refusal) {
                        run.repair(text, at.from);
                    } else {
                        // gs skips the operator of a space that does not parse, nested refusals
                        // included; the current space and colour stay; it stops on it under
                        // `-dPDFSTOPONERROR`.
                        //
                        run.stop_repair(text, at.from);
                    }
                });
                return Ok(());
            }
        };
        let mode = self.frame().map(|frame| frame.mode).unwrap_or_default();
        if mode.d1 {
            self.content(
                "colour in a d1 glyph has no effect (§9.6.5, class A)",
                at.from,
            );
            return Ok(());
        }
        // A tint function that does not parse (ISO 32000-2 7.10) or has fewer outputs than the
        // alternate's components (8.6.6.4): as a space that does not parse, gs skips the operator
        // (the colour before stays) and stops on it under `-dPDFSTOPONERROR`.
        //
        if !mode.uncolored
            && let Some(fault) = self.tint_fault(&space)?
        {
            self.skip(name, "value", |run| {
                run.stop_repair(format!("{}: {fault}", quoted(name)), at.from);
            });
            return Ok(());
        }
        // ISO 32000-2 §8.6.5.6: DeviceGray, DeviceRGB, DeviceCMYK (itself, the base of Indexed, the
        // alternate) use the stream's `/Default*`.
        let parsed = Arc::clone(&space);
        let selected = self.select(&space, true, at.from)?;
        let space = selected.space;
        self.register_as(&space, at.from, true, true)?;
        if mode.uncolored {
            self.content(
                "colour in a cell of an uncoloured pattern has no effect (§8.6.8, class 2)",
                at.from,
            );
            if let Some(frame) = self.frame_mut() {
                let slot = usize::from(name != b"cs");
                if let Some(shadow) = frame.shadow.get_mut(slot) {
                    *shadow = Some(space);
                }
            }
            self.emit(name, ops, at);
            return Ok(());
        }
        // An `/Indexed` top with a short table where the space registers (not in a soft mask; a
        // `d1` glyph returned above): gs reads the missing bytes as 0 and stops on it under
        // `-dPDFSTOPONERROR`; the colour carries the mark.
        let short = !mode.mask && short_table(&mut self.memo, &space);
        if short {
            self.skip(name, "value", |run| {
                run.stop_repair(format!("{}: {SHORT_TABLE}", quoted(name)), at.from);
            });
        }
        let span = self.span(at);
        if let Some(frame) = self.frame_mut() {
            let mut color = Color::initial(space);
            color.set_by = span;
            color.gs_differs = selected.differs;
            color.short_table = short;
            color.default_in_mask = selected.default_in_mask;
            color.default_outside = selected.default_outside;
            if by_n {
                // Under the switch gs keeps the current colour when the current space is the
                // device space of `/N`, else it sets every component to 0.
                //
                let current = if name == b"cs" {
                    &frame.state.fill
                } else {
                    &frame.state.stroke
                };
                let same = std::mem::discriminant(current.space.as_ref())
                    == std::mem::discriminant(parsed.as_ref());
                color.components = if same && current.components.len() == color.components.len() {
                    current.components.clone()
                } else {
                    vec![0.0; color.components.len()].into()
                };
            }
            if let Some(gone) = frame.state.pattern_gone.get_mut(usize::from(name != b"cs")) {
                *gone = None;
            }
            // A space that paints nothing by its fault: the paints in it birth their records.
            if let Some(fault) = frame.state.space_fault.get_mut(usize::from(name != b"cs")) {
                *fault = nothing.map(|text| {
                    Arc::new(crate::run::SpaceFault {
                        space: Arc::clone(&color.space),
                        text,
                    })
                });
            }
            if name == b"cs" {
                frame.state.fill = color;
            } else {
                frame.state.stroke = color;
            }
        }
        self.emit(name, ops, at);
        Ok(())
    }

    /// A note of the space `cs` or `CS` (`name`) reads: one of a repair kind marks the space, a
    /// value reading (`pdf.content`, `pdf.gs_reading`) does not.
    fn space_note(&mut self, name: &[u8], note: &DictNote, at: usize) {
        match note.kind {
            NoteKind::Repair | NoteKind::DrawnRepair | NoteKind::StopRepair => {
                self.skip(name, "value", |run| run.dict_note(note, at));
            }
            NoteKind::Content | NoteKind::Reading | NoteKind::Standard => self.dict_note(note, at),
        }
    }

    fn set_color(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let fill = matches!(name, b"sc" | b"scn");
        let extended = matches!(name, b"SCN" | b"scn");
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let mode = frame.mode;
        let shadow = frame
            .shadow
            .get(usize::from(!fill))
            .cloned()
            .flatten()
            .filter(|_| mode.uncolored);
        // The mark of D7 stays while the space stays current, as the mark of D5.
        //
        let (space, mut gs_differs, short_table, by_default, size_skip) = match shadow {
            Some(space) => (space, false, false, (false, false), None),
            None if fill => (
                frame.state.fill.space.clone(),
                frame.state.fill.gs_differs,
                frame.state.fill.short_table,
                (
                    frame.state.fill.default_in_mask,
                    frame.state.fill.default_outside,
                ),
                frame.state.fill.size_skip,
            ),
            None => (
                frame.state.stroke.space.clone(),
                frame.state.stroke.gs_differs,
                frame.state.stroke.short_table,
                (
                    frame.state.stroke.default_in_mask,
                    frame.state.stroke.default_outside,
                ),
                frame.state.stroke.size_skip,
            ),
        };
        if mode.d1 {
            self.content(
                "colour in a d1 glyph has no effect (§9.6.5, class A)",
                at.from,
            );
            return Ok(());
        }
        let n = space.components();
        let mut pattern = None;
        let mut noted = false;
        let components: Vec<f64>;
        if let ColorSpace::Pattern { base } = &*space {
            if !extended {
                self.skip(name, "value", |run| {
                    run.repair(
                        format!(
                            "{} in a Pattern space (not measured): skipped",
                            quoted(name)
                        ),
                        at.from,
                    );
                });
                return Ok(());
            }
            let need = base.as_ref().map_or(0, |base| base.components()) + 1;
            if !self.enough(name, ops, need, at) {
                return Ok(());
            }
            let mut kinds = vec![Arg::Num; need - 1];
            kinds.push(Arg::Name);
            let Some(args) = self.args(name, ops, &kinds, at) else {
                return Ok(());
            };
            let resource = args
                .last()
                .map(name_of)
                .unwrap_or_else(|| Name::new(Vec::new()));
            components = self.gs_values(
                name,
                args.get(..args.len().saturating_sub(1)).unwrap_or_default(),
                at,
            );
            let named = match self.pattern_named(&resource) {
                Ok(named) => named,
                Err(error) => {
                    return self.gone(name, Category::Pattern, &resource, error, at.from);
                }
            };
            match named {
                Some(Ok(info)) => {
                    let Some((set, differs)) = self.pattern_ref(&info, name, at.from)? else {
                        return Ok(());
                    };
                    // An uncoloured cell in a soft mask is painted in the underlying space, whose
                    // difference `cs` found.
                    gs_differs = differs || gs_differs && mode.mask && set.uncolored;
                    pattern = Some(set);
                }
                // gs skips the operator of a shading pattern whose shading has a colour space of an
                // unknown family; the colour, its space and its pattern stay; never a stop, also
                // inside a soft mask group (`pt_maskb`). The paints with the colour left without a
                // pattern birth their records, and those of a pattern set before keep the mark of
                // the skipped operator.
                Some(Err((refusal, ShadingRefusal::UnknownFamily))) => {
                    self.skip(name, "value", |run| {
                        run.pattern_omitting(!fill, "colour", Some(SHADING), |run| {
                            run.drawn_repair(
                                format!("{}: shading pattern: {refusal}: skipped", quoted(name)),
                                at.from,
                            );
                        });
                    });
                    return Ok(());
                }
                // ISO 32000-2 Table 77. `scn` is skipped with a `pdf.content` note naming the
                // table; the colour before it stays, as gs does (gs warns and never stops on it).
                // The paints with the colour left without a pattern birth their records.
                //
                //
                Some(Err((refusal, _))) if refusal == SHADING_PATTERN_SPACE => {
                    self.pattern_omitting(!fill, "colour", Some(SHADING), |run| {
                        run.content(
                            format!(
                                "{}: shading pattern: {SHADING_PATTERN_NOTE}: skipped",
                                quoted(name)
                            ),
                            at.from,
                        );
                    });
                    return Ok(());
                }
                // A CIE fault of H2 (drawn before H2) takes only its object, as the Table 77 arm
                // above: `scn` is skipped with a `pdf.content` note naming the clause, the colour
                // before stays; never a stop. The paints left without a pattern birth their
                // records.
                //
                Some(Err((refusal, _))) if crate::space::cal_alternate(&refusal) => {
                    self.pattern_omitting(!fill, "colour", Some(SHADING), |run| {
                        run.content(
                            format!("{}: shading pattern: {refusal}: skipped", quoted(name)),
                            at.from,
                        );
                    });
                    return Ok(());
                }
                // Every other refusal of the pattern (a Separation or DeviceN alternate that
                // is Indexed, Pattern or DeviceN, 8.6.6.4, 8.6.6.5; a broken pattern
                // dictionary; a Lab `/Range`, 8.6.5.4): gs skips `scn` with a warnings list,
                // keeps the colour before and never stops. The Table 77 arm's shape: `scn`
                // skipped, a `pdf.content` note, the paints with the colour left birth their
                // records.
                Some(Err((refusal, ShadingRefusal::Other))) => {
                    let what = if [TILING_NOT_STREAM, PAINT_TYPE, PATTERN_TYPE].contains(&&*refusal)
                    {
                        "pattern"
                    } else {
                        "shading pattern"
                    };
                    self.pattern_omitting(!fill, "colour", Some(SHADING), |run| {
                        run.content(
                            format!("{}: {what}: {refusal}: skipped", quoted(name)),
                            at.from,
                        );
                    });
                    return Ok(());
                }
                None => {
                    let text = not_found(Category::Pattern, &resource);
                    let text = format!("{}: {text}", quoted(name));
                    return self.missing(
                        &quoted(name),
                        Category::Pattern,
                        &resource,
                        text,
                        at.from,
                    );
                }
            }
        } else {
            // After a `cs` skipped by the standard gs reads the member and its space; too few
            // operands for the kept space, all numbers and not too few for gs's count where it is
            // known: skipped by the standard, never a stop.
            //
            if let Some(skip) = size_skip
                && ops.len() < n
                && skip.count.is_none_or(|count| ops.len() >= count)
                && ops
                    .iter()
                    .all(|op| matches!(op, Object::Int(_) | Object::Real(_)))
            {
                self.skip(name, "value", |run| {
                    run.note(
                        crate::BY_STANDARD,
                        format!(
                            "{}: too few operands for the space kept after the cs skipped by the standard: skipped",
                            quoted(name)
                        ),
                        at.from,
                    );
                });
                return Ok(());
            }
            if !self.enough(name, ops, n, at) {
                return Ok(());
            }
            let Some(args) = self.args(name, ops, &vec![Arg::Num; n], at) else {
                return Ok(());
            };
            let mut values = self.gs_values(name, args, at);
            // The first min(N, P) components come from the operands, the others keep the initial
            // 0.0 (ISO 32000-2 Table 73; gs keeps K 1.0 there, a departure).
            //
            if let ColorSpace::IccBased { n, p: Some(_), .. } = &*space
                && let Some(rest) = values.get_mut(usize::from(*n)..)
            {
                rest.fill(0.0);
            }
            components = values;
            let table74 = matches!(
                &*space,
                ColorSpace::Separation { .. }
                    | ColorSpace::DeviceN { .. }
                    | ColorSpace::IccBased { .. }
            );
            if !extended && table74 {
                let side = if fill { Side::Fill } else { Side::Stroke };
                self.content(repairs::operator_note(side, space.family()), at.from);
                noted = true;
            }
        }
        if mode.uncolored {
            self.content(
                "colour in a cell of an uncoloured pattern has no effect (§8.6.8, class 2)",
                at.from,
            );
            self.emit(name, ops, at);
            return Ok(());
        }
        let span = self.span(at);
        if let Some(frame) = self.frame_mut() {
            let color = Color {
                space,
                components: components.into(),
                pattern,
                set_by: span,
                gs_differs,
                short_table,
                default_in_mask: by_default.0,
                default_outside: by_default.1,
                size_skip,
                noted,
            };
            if let Some(gone) = frame.state.pattern_gone.get_mut(usize::from(!fill)) {
                *gone = None;
            }
            if fill {
                frame.state.fill = color;
            } else {
                frame.state.stroke = color;
            }
        }
        self.emit(name, ops, at);
        Ok(())
    }

    fn device_color(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let (space, n) = match name {
            b"G" | b"g" => (ColorSpace::DeviceGray, 1),
            b"RG" | b"rg" => (ColorSpace::DeviceRGB, 3),
            _ => (ColorSpace::DeviceCMYK, 4),
        };
        let Some(args) = self.args(name, ops, &vec![Arg::Num; n], at) else {
            return Ok(());
        };
        let components = self.gs_values(name, args, at);
        let mode = self.frame().map(|frame| frame.mode).unwrap_or_default();
        if mode.d1 {
            self.content(
                "colour in a d1 glyph has no effect (§9.6.5, class A)",
                at.from,
            );
            return Ok(());
        }
        if mode.uncolored {
            self.content(
                "colour in a cell of an uncoloured pattern has no effect (§8.6.8, class 2)",
                at.from,
            );
            self.emit(name, ops, at);
            return Ok(());
        }
        // ISO 32000-2 §8.6.5.6: `g`, `rg`, `k` (and `G`, `RG`, `K`) select a Device space: the
        // stream's `/Default*`.
        let selected = self.select(&Arc::new(space), false, at.from)?;
        if !matches!(*selected.space, ColorSpace::DeviceRGB) {
            self.register(&selected.space, at.from)?;
        }
        let span = self.span(at);
        let fill = name.iter().all(u8::is_ascii_lowercase);
        if let Some(frame) = self.frame_mut() {
            let color = Color {
                space: selected.space,
                components: components.into(),
                pattern: None,
                set_by: span,
                gs_differs: selected.differs,
                short_table: false,
                default_in_mask: selected.default_in_mask,
                default_outside: selected.default_outside,
                size_skip: None,
                noted: false,
            };
            if let Some(gone) = frame.state.pattern_gone.get_mut(usize::from(!fill)) {
                *gone = None;
            }
            if fill {
                frame.state.fill = color;
            } else {
                frame.state.stroke = color;
            }
        }
        self.emit(name, ops, at);
        Ok(())
    }

    /// The pattern `info` as the colour operator `name` of the current frame sets it, for page
    /// content and for the `/DA` of an own appearance text, and whether gs has another space for
    /// its shading. `None`: no frame.
    pub(crate) fn pattern_ref(
        &mut self,
        info: &PatternInfo,
        name: &[u8],
        at: usize,
    ) -> Result<Option<(Arc<PatternRef<'d>>, bool)>, Error> {
        if let Some(text) = &info.chain {
            self.chain_note(text.clone(), at);
        }
        if let Some(note) = &info.nested {
            let site = format!("{}: shading pattern", quoted(name));
            self.nested_note(&site, note, at);
        }
        let mut shading = info.shading.clone();
        let mut differs = false;
        let mut by_default = (false, false);
        if let Some((space, kind)) = &info.shading {
            // The space of a pattern's shading is the `/Default*` of the stream where the pattern is
            // set (ISO 32000-2 §8.6.5.6).
            let selected = self.select(space, true, at)?;
            differs = selected.differs;
            by_default = (selected.default_in_mask, selected.default_outside);
            // A shading pattern sets the space at once, also in a hidden one (R: V1).
            self.register(&selected.space, at)?;
            shading = Some((selected.space, *kind));
        }
        let depth = self.frames.len();
        let (context, base, start) = match self.frame() {
            Some(frame) => (frame.context, frame.state.base, Arc::clone(&frame.origin)),
            None => return Ok(None),
        };
        let Some(resources) = self.memo.resources(context).cloned() else {
            return Ok(None);
        };
        let pattern = Arc::new(PatternRef {
            pattern: info.value.clone(),
            resources,
            base,
            tiling: info.tiling,
            uncolored: info.uncolored,
            id: info.value.id(),
            context,
            shading,
            default_in_mask: by_default.0,
            default_outside: by_default.1,
            start,
            depth,
        });
        Ok(Some((pattern, differs)))
    }

    /// A resource pattern; `None`: the resources do not hold the name.
    fn pattern_named(&mut self, name: &Name) -> Result<Option<PatternFound>, Error> {
        let name = self.operand_name(name);
        let Some((value, place, _)) = self.resolve(Category::Pattern, &name, Dangling::Stops)?
        else {
            return Ok(None);
        };
        self.pattern_at(value, place).map(Some)
    }

    /// The pattern `value` at `place`, read once for the names it depends on.
    pub(crate) fn pattern_at(&mut self, value: Value, place: Place) -> Result<PatternFound, Error> {
        let nested = self.pattern_nested(&value)?;
        let key = (place, nested.as_ref().and_then(Nested::place));
        // Only the growth over a replaced entry is retained.
        let mut replaced = 0;
        if let Some((found, names)) = self.cache.patterns.get(&key).cloned() {
            if self.holds(&names)? {
                return Ok(found);
            }
            replaced = 4 * ENTRY + names_weight(&names);
        }
        let holder = value.holder();
        let mut names = Vec::new();
        let found = self.pattern_info(value, nested, &mut names)?.map(Arc::new);
        self.memo.retain(
            (4 * ENTRY + names_weight(&names)).saturating_sub(replaced),
            Some(holder),
        )?;
        self.cache
            .patterns
            .insert(key, (found.clone(), names.into()));
        Ok(found)
    }

    //
    fn pattern_nested(&mut self, pattern: &Value) -> Result<Option<Nested>, Error> {
        if !self.it.gs_reading || self.int_key(pattern, b"PatternType")? != Some(2) {
            return Ok(None);
        }
        match self.key(pattern, b"Shading")? {
            Some(shading) => self.shading_nested(&shading),
            None => Ok(None),
        }
    }

    //
    fn shading_nested(&mut self, shading: &Value) -> Result<Option<Nested>, Error> {
        if !self.it.gs_reading || shading.dict().is_none() {
            return Ok(None);
        }
        match self.key(shading, b"ColorSpace")? {
            Some(space) => self.nested_name(&space, NameLookup::Frame),
            None => Ok(None),
        }
    }

    /// Under the gs reading, a top-level name `space` at a nested colour space site. `/G`,
    /// `/RGB`, `/CMYK` read as their device family before any lookup; another name outside the
    /// families is looked up as `cs` looks it up, in the frame of the paint, if `lookup`. `None`:
    /// not the gs reading, not a name, or a name of a family (today's path).
    ///
    pub(crate) fn nested_name(
        &mut self,
        space: &Value,
        lookup: NameLookup,
    ) -> Result<Option<Nested>, Error> {
        if !self.it.gs_reading {
            return Ok(None);
        }
        let Some(Object::Name(name)) = space.object() else {
            return Ok(None);
        };
        let name = name.clone();
        if device(name.as_bytes(), false).is_none()
            && let Some(device) = device(name.as_bytes(), true)
        {
            return Ok(Some(Nested::Device(name, device)));
        }
        if shading_refusal(&mut self.memo, Node::File(space.clone()))?
            != ShadingRefusal::UnknownFamily
        {
            return Ok(None);
        }
        let found = match lookup {
            NameLookup::No => return Ok(Some(Nested::Unknown(name))),
            NameLookup::Frame => self
                .resolve(Category::ColorSpace, &name, Dangling::Stops)?
                .map(|(value, place, _)| (value, place)),
            NameLookup::Page => {
                self.resolve_in(self.page_context, 0, Category::ColorSpace, name.as_bytes())?
            }
        };
        Ok(Some(match found {
            Some((value, place)) if !matches!(value.object(), Some(Object::Null)) => {
                Nested::Resource(name, value, place)
            }
            _ => Nested::Unknown(name),
        }))
    }

    //
    pub(crate) fn group_cs_nested(
        &mut self,
        group: &Value,
        lookup: NameLookup,
    ) -> Result<Option<Nested>, Error> {
        if !self.it.gs_reading || group.dict().is_none() {
            return Ok(None);
        }
        match self.key(group, b"CS")? {
            Some(space) => self.nested_name(&space, lookup),
            None => Ok(None),
        }
    }

    //
    fn group_nested(&mut self, form: &Value, site: GroupSite) -> Result<Option<Nested>, Error> {
        let lookup = match site {
            GroupSite::Do => NameLookup::Frame,
            GroupSite::Luminosity => NameLookup::No,
            GroupSite::Plain => return Ok(None),
        };
        if !self.it.gs_reading {
            return Ok(None);
        }
        match self.key(form, b"Group")? {
            Some(group) => self.group_cs_nested(&group, lookup),
            None => Ok(None),
        }
    }

    /// The note of a [`Nested`] reading at the site `site`.
    pub(crate) fn nested_note(&mut self, site: &str, note: &NestedNote, at: usize) {
        let note = note.dict(site);
        self.dict_note(&note, at);
    }

    /// The pattern `value`, or its refusal with the kind of its shading's `/ColorSpace`
    /// refusal: [`ShadingRefusal::UnknownFamily`] only for a shading pattern whose shading
    /// refuses so, [`ShadingRefusal::Other`] for every other refusal.
    fn pattern_info(
        &mut self,
        value: Value,
        nested: Option<Nested>,
        names: &mut Vec<(Name, Option<Place>)>,
    ) -> Result<Result<PatternInfo, (Refusal, ShadingRefusal)>, Error> {
        let other = |text: &str| Ok(Err((text.into(), ShadingRefusal::Other)));
        let kind = self.int_key(&value, b"PatternType")?;
        match kind {
            Some(1) => {
                if value.stream().is_none() {
                    return other(TILING_NOT_STREAM);
                }
                let paint = self.int_key(&value, b"PaintType")?;
                let uncolored = match paint {
                    Some(1) => false,
                    Some(2) => true,
                    _ => return other(PAINT_TYPE),
                };
                //
                let found = self.chained(
                    &value,
                    &[b"Matrix", b"BBox", b"XStep", b"YStep", b"PaintType"],
                );
                let chain = chain_note(found, "a tiling pattern's");
                Ok(Ok(PatternInfo {
                    value,
                    tiling: true,
                    uncolored,
                    shading: None,
                    chain,
                    nested: None,
                }))
            }
            Some(2) => {
                let Some(shading) = self.key(&value, b"Shading")? else {
                    return other(NO_SHADING);
                };
                let found = self.chained(&value, &[b"Shading"]);
                let chain = match chain_note(found, "a shading pattern's") {
                    None => unless_broken(self.pattern_absent(&value))?,
                    chain => chain,
                };
                match self.shading_info(shading, nested, names)? {
                    Ok(info) => Ok(Ok(PatternInfo {
                        value,
                        tiling: false,
                        uncolored: false,
                        shading: Some((info.space.clone(), info.kind)),
                        chain,
                        nested: info.nested,
                    })),
                    Err(refused) => Ok(Err(refused)),
                }
            }
            _ => other(PATTERN_TYPE),
        }
    }

    /// A key value after dereferencing.
    pub(crate) fn key(&mut self, value: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
        match value.key(key) {
            Some(child) => resolve(&mut self.memo, child),
            None => Ok(None),
        }
    }

    /// [`Run::key`] of an image dictionary: a null value is an absent key (ISO 32000-2 7.3.7),
    /// also through a reference (7.3.10).
    fn held(&mut self, value: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
        let found = self.key(value, key)?;
        Ok(found.filter(|found| !matches!(found.object(), Some(Object::Null))))
    }

    /// An integer of a key; not an integer gives `None`.
    fn int_key(&mut self, value: &Value, key: &[u8]) -> Result<Option<i64>, Error> {
        Ok(self
            .key(value, key)?
            .and_then(|found| found.object().and_then(number))
            .filter(|number| number.fract() == 0.0)
            .map(|number| number as i64))
    }

    /// An array of `n` numbers of a key: no key gives `Ok(None)`, a wrong one gives `Err(())`.
    fn numbers_key(
        &mut self,
        value: &Value,
        key: &[u8],
        n: usize,
    ) -> Result<Result<Option<Numbers>, ()>, Error> {
        let Some(found) = self.key(value, key)? else {
            return Ok(Ok(None));
        };
        let Some(Object::Array(items)) = found.object() else {
            return Ok(Err(()));
        };
        if items.len() != n {
            return Ok(Err(()));
        }
        let mut out = Numbers {
            exact: Vec::with_capacity(n),
            gs: Vec::with_capacity(n),
            beyond: false,
        };
        for index in 0..n {
            let item = match found.item(index) {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            match item.and_then(|item| item.object().and_then(gs_or_exact)) {
                Some((exact, gs, beyond)) if exact.is_finite() => {
                    out.exact.push(exact);
                    out.gs.push(gs);
                    out.beyond |= beyond;
                }
                _ => return Ok(Err(())),
            }
        }
        Ok(Ok(Some(out)))
    }

    /// The shading `value`, or its refusal with the kind of a `/ColorSpace` refusal
    /// ([`ShadingRefusal::Other`] for every refusal outside the space).
    fn shading_info(
        &mut self,
        value: Value,
        nested: Option<Nested>,
        names: &mut Vec<(Name, Option<Place>)>,
    ) -> Result<Result<ShadingInfo, (Refusal, ShadingRefusal)>, Error> {
        let other = |text: &str| Ok(Err((text.into(), ShadingRefusal::Other)));
        if value.dict().is_none() {
            return other("shading is neither a dictionary nor a stream");
        }
        let kind = match self.int_key(&value, b"ShadingType")? {
            Some(kind @ 1..=7) => kind as u8,
            _ => return other("/ShadingType is not 1…7"),
        };
        if kind >= 4 && value.stream().is_none() {
            return other("shading of type 4–7 is not a stream");
        }
        let Some(space) = self.key(&value, b"ColorSpace")? else {
            return other("shading has no /ColorSpace");
        };
        // Under the gs reading an abbreviation is its device family, a held name its resource,
        // parsed as if written here.
        let note = nested
            .as_ref()
            .and_then(|nested| NestedNote::of("/ColorSpace", nested));
        // With the member lookup; a name written here was looked up already.
        let gs = self.it.gs_reading;
        let space = match nested {
            Some(Nested::Device(_, device)) => Ok(Arc::new(device)),
            Some(Nested::Resource(_, found, _)) => {
                strict(self.space_into(found.clone(), gs, names)?)
                    .map_err(|refusal| (refusal, found))
            }
            _ => {
                let lookup = gs && !matches!(space.object(), Some(Object::Name(_)));
                strict(self.space_into(space.clone(), lookup, names)?)
                    .map_err(|refusal| (refusal, space))
            }
        };
        let space = match space {
            Ok(space) => space,
            Err((refusal, space)) => {
                let node = Node::File(space);
                let mut kind = shading_refusal(&mut self.memo, node.clone())?;
                // A top-level name the `/ColorSpace` resources hold is no unknown family: it keeps
                // the refusal outside the gs reading (gs resolves it and paints).
                //
                if kind == ShadingRefusal::UnknownFamily
                    && let Some(name) = node.name()
                    && self
                        .resolve(Category::ColorSpace, &name, Dangling::Passes)?
                        .is_some()
                {
                    kind = ShadingRefusal::Other;
                }
                return Ok(Err((refusal, kind)));
            }
        };
        if matches!(*space, ColorSpace::Pattern { .. }) {
            return other(SHADING_PATTERN_SPACE);
        }
        Ok(Ok(ShadingInfo {
            value,
            space,
            kind,
            nested: note,
        }))
    }

    /// `None`: the resources do not hold the name.
    fn shading_named(&mut self, name: &Name) -> Result<Option<ShadingFound>, Error> {
        let name = self.operand_name(name);
        let Some((value, place, _)) = self.resolve(Category::Shading, &name, Dangling::Stops)?
        else {
            return Ok(None);
        };
        let nested = self.shading_nested(&value)?;
        let key = (place, nested.as_ref().and_then(Nested::place));
        // Only the growth over a replaced entry is retained.
        let mut replaced = 0;
        if let Some((found, names)) = self.cache.shadings.get(&key).cloned() {
            if self.holds(&names)? {
                return Ok(Some(found));
            }
            replaced = 3 * ENTRY + names_weight(&names);
        }
        let holder = value.holder();
        let mut names = Vec::new();
        let found = self.shading_info(value, nested, &mut names)?.map(Arc::new);
        self.memo.retain(
            (3 * ENTRY + names_weight(&names)).saturating_sub(replaced),
            Some(holder),
        )?;
        self.cache
            .shadings
            .insert(key, (found.clone(), names.into()));
        Ok(Some(found))
    }

    fn shading_feature(&mut self, kind: u8) {
        self.memo.feature(match kind {
            1 => Feature::ShadingFunction,
            2 => Feature::ShadingAxial,
            3 => Feature::ShadingRadial,
            4 => Feature::ShadingFreeForm,
            5 => Feature::ShadingLattice,
            6 => Feature::ShadingCoons,
            _ => Feature::ShadingTensor,
        });
    }

    fn shade(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(b"sh", ops, &[Arg::Name], at) else {
            return Ok(());
        };
        let resource = args
            .first()
            .map(name_of)
            .unwrap_or_else(|| Name::new(Vec::new()));
        let named = match self.shading_named(&resource) {
            Ok(named) => named,
            Err(error) => {
                return self.gone(b"sh", Category::Shading, &resource, error, at.from);
            }
        };
        // The record of `sh` left out (bounds: the current clip).
        let omit = |reason: &'static str| Omit::operator(b"sh", reason);
        let info = match named {
            Some(Ok(info)) => info,
            // gs draws nothing for a shading on a Lab space whose `/Range` is not 4 numbers and
            // stops on it under `-dPDFSTOPONERROR`.
            Some(Err((refusal, _))) if refusal == crate::space::LAB_RANGE_BROKEN => {
                self.omitting(omit("colour"), |run| {
                    run.stop_repair(format!("sh: {refusal}"), at.from);
                });
                return Ok(());
            }
            // gs paints nothing for a shading of an unknown family and stops on it under
            // `-dPDFSTOPONERROR`; inside a soft mask group it drops the mask.
            //
            Some(Err((refusal, ShadingRefusal::UnknownFamily))) => {
                self.omitting(omit("shading"), |run| {
                    run.stop_repair(format!("sh: {refusal}"), at.from);
                });
                return Ok(());
            }
            // ISO 32000-2 Table 77 excludes a Pattern space; gs paints nothing with an error and
            // stops on it under `-dPDFSTOPONERROR`: the operator takes only its object.
            //
            Some(Err((refusal, _))) if refusal == SHADING_PATTERN_SPACE => {
                let text = format!("sh: {SHADING_PATTERN_NOTE}: not painted");
                self.omitting(omit("shading"), |run| {
                    if run.it.gs_stop {
                        run.stop_repair(text, at.from);
                    } else {
                        run.content(text, at.from);
                    }
                });
                return Ok(());
            }
            // A Separation or DeviceN whose alternate is Indexed, Pattern or DeviceN (ISO
            // 32000-2 §8.6.6.4, §8.6.6.5, named by the refusal): the operator takes only its
            // object. So does a CIE fault of H2 (drawn before H2; gs not measured at `sh`).
            //
            Some(Err((refusal, _)))
                if crate::space::special_alternate(&refusal)
                    || crate::space::cal_alternate(&refusal) =>
            {
                self.omitting(omit("colour"), |run| {
                    run.content(format!("sh: {refusal}: not painted"), at.from);
                });
                return Ok(());
            }
            Some(Err((refusal, ShadingRefusal::Other))) => {
                self.omitting(omit("shading"), |run| {
                    run.repair(format!("sh: {refusal}"), at.from);
                });
                return Ok(());
            }
            None => {
                let text = format!("sh: {}", not_found(Category::Shading, &resource));
                return self.missing("sh", Category::Shading, &resource, text, at.from);
            }
        };
        if let Some(note) = &info.nested {
            self.nested_note("sh", note, at.from);
        }
        //
        let found = self.chained(
            &info.value,
            &[
                b"ShadingType",
                b"ColorSpace",
                b"Coords",
                b"Function",
                b"Extend",
            ],
        );
        if let Some(text) = chain_note(found, "a shading's") {
            self.chain_note(text, at.from);
        }
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        // In a `d1` glyph and the streams it invokes (the mode is inherited) `sh` "shall be
        // ignored" (ISO 32000-2 §8.6.8, §9.6.4), as a sampled image is there; gs draws nothing
        // of it (measure `p4`, `t3_d1_shg_*`).
        if frame.mode.d1 {
            let omit = Omit::whole(Painted::Shading, "place")
                .object(info.value.id())
                .clause("ISO 32000-2 9.6.4");
            self.omitting(Some(omit), |run| {
                run.content(
                    "sh: a shading in a d1 glyph (ISO 32000-2 §8.6.8, §9.6.4): ignored, not drawn",
                    at.from,
                );
            });
            return Ok(());
        }
        // The same in a cell of an uncoloured tiling pattern and the streams it invokes (ISO
        // 32000-2 §8.6.8). gs paints the area of the shading in the colour of `scn`, without a
        // message (measures `p1`, `p1b`, `unc_*`).
        if frame.mode.uncolored {
            let omit = Omit::whole(Painted::Shading, "place")
                .object(info.value.id())
                .clause("ISO 32000-2 8.6.8");
            self.omitting(Some(omit), |run| {
                run.content(
                    "sh: a shading in a cell of an uncoloured tiling pattern (ISO 32000-2 §8.6.8): \
                     ignored, not drawn",
                    at.from,
                );
            });
            return Ok(());
        }
        let singular = frame.state.ctm.singular();
        let visible = self.visible();
        // ISO 32000-2 §8.6.5.6: `/ColorSpace /Device*` of a shading is the `/Default*` of the
        // stream where `sh` is.
        let selected = self.select(&info.space, true, at.from)?;
        let space = selected.space;
        if visible {
            self.register(&space, at.from)?;
        }
        if singular {
            let omit = Omit::operator(b"sh", "shading").map(|omit| omit.object(info.value.id()));
            self.omitting(omit, |run| {
                run.repair("sh with a degenerate CTM: nothing is drawn", at.from);
            });
            return Ok(());
        }
        if visible {
            self.shading_feature(info.kind);
            self.space_features(&space)?;
            if selected.differs {
                self.default_gs_differs += 1;
            }
        }
        let left = match Omit::operator(b"sh", "colour") {
            Some(omit) => self.cal_space_record(omit.object(info.value.id()), &space, at.from)?,
            None => false,
        };
        let spans: Vec<_> = self.span(at).into_iter().collect();
        self.paint_marked(
            PaintKind::Shading {
                shading: &info.value,
                space: &space,
            },
            &spans,
            selected.default_in_mask,
        );
        if !left {
            self.mend_space(&space);
            let omit = Omit::part(Painted::Shading, "")
                .bounds(Bounds::Shading(None))
                .object(info.value.id());
            self.state_repairs(&omit, Use::Shading, None, at.from);
        }
        self.emit(b"sh", ops, at);
        Ok(())
    }

    // ---- ExtGState ----

    fn ext_state(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(b"gs", ops, &[Arg::Name], at) else {
            return Ok(());
        };
        let resource = args
            .first()
            .map(name_of)
            .unwrap_or_else(|| Name::new(Vec::new()));
        let found = match self.ext_named(&resource) {
            Ok(found) => found,
            Err(error) => {
                return self.gone(b"gs", Category::ExtGState, &resource, error, at.from);
            }
        };
        let ext = match found {
            Some(Ok(ext)) => ext,
            // An ExtGState that is not a dictionary (the one refusal of the parse) is skipped; gs
            // stops on it under `-dPDFSTOPONERROR`.
            Some(Err(refusal)) => {
                self.skip(b"gs", "value", |run| {
                    run.stop_repair(format!("gs: {refusal}"), at.from);
                });
                return Ok(());
            }
            None => {
                let text = format!("gs: {}", not_found(Category::ExtGState, &resource));
                return self.missing("gs", Category::ExtGState, &resource, text, at.from);
            }
        };
        for (rank, issue) in &ext.issues {
            // The parameters the note leaves wrong: its key's, and with the note the parse stops
            // at also those of the keys after it, which are not applied (the one cause of all).
            let mut params: Vec<Param> = Vec::new();
            if self.takes_repairs
                && matches!(
                    issue,
                    Issue::Repair(_) | Issue::Content(_) | Issue::Stop(_) | Issue::Drawn(_)
                )
            {
                // A value reading says no key was skipped: it marks nothing.
                let marks = !matches!(issue, Issue::Content(text) if !text.contains("skipped"));
                let stops =
                    ext.stop == Some(*rank) && matches!(issue, Issue::Repair(_) | Issue::Stop(_));
                let after = ext.keys.iter().filter(|key| stops && *key > rank);
                if marks {
                    params.extend(
                        std::iter::once(rank)
                            .chain(after)
                            .filter_map(|key| self.ext_param(*key)),
                    );
                }
            }
            self.marking(&params, "graphics_state", |run| run.ext_issue(issue, at));
        }
        // gs parses `AIS` and `TK` after `/SMask`: the mask snapshot gets their values from
        // before this `ExtGState`.
        let held = self
            .frame()
            .map(|frame| (frame.state.alpha.is_shape, frame.state.text_knockout));
        self.apply_ext(&ext, at)?;
        if self.takes_repairs {
            let reached = ext
                .keys
                .iter()
                .filter(|key| ext.stop.is_none_or(|stop| **key < stop));
            let mut set: Vec<Param> = reached.filter_map(|key| self.ext_param(*key)).collect();
            // `/OP` without the key `/op` sets both (Table 57).
            if set.contains(&Param::Key("OP")) && !ext.fill_overprint_key {
                set.push(Param::Key("op"));
            }
            self.applied(&set);
        }
        self.emit(b"gs", ops, at);
        // `Force::opaque`: `/SMask` is not applied; nor in a `d1` glyph (9.6.4).
        if self.force.opaque || self.frame().is_some_and(|frame| frame.mode.d1) {
            return Ok(());
        }
        if let (Some(Some(spec)), Some(held)) = (&ext.mask, held) {
            self.soft_mask(spec, held, at)?;
        }
        Ok(())
    }

    /// One remark of the ExtGState parse, at a `gs`.
    fn ext_issue(&mut self, issue: &Issue, at: At) {
        match issue {
            Issue::Repair(text) => self.repair(format!("gs: {text}"), at.from),
            Issue::Content(text) => self.content(format!("gs: {text}"), at.from),
            Issue::Stop(text) => self.stop_repair(format!("gs: {text}"), at.from),
            Issue::Drawn(text) => self.drawn_repair(format!("gs: {text}"), at.from),
            // In every stream kind.
            Issue::Chain(text) => self.chain_note(text.clone(), at.from),
            Issue::Mask(text, object) => {
                let omit = Omit::part(Painted::Form, "mask_dropped")
                    .bounds(Bounds::None)
                    .object(*object);
                self.mask_omitting(omit, None, |run| {
                    run.content(format!("gs: {text}"), at.from);
                });
            }
        }
    }

    /// The parameter the ExtGState key of place `rank` sets here; None: the key does not apply (the
    /// options, a `d1` glyph; [`Run::apply_ext`]).
    fn ext_param(&self, rank: u8) -> Option<Param> {
        let param = ext_param(rank)?;
        let d1 = self.frame().is_some_and(|frame| frame.mode.d1);
        let applies = match param {
            Param::Key("OP" | "op" | "OPM") => !self.force.overprint_off,
            Param::Key("BM" | "SMask") | Param::Alpha(_) => !self.force.opaque && !d1,
            Param::Key("AIS" | "TK") => !d1,
            _ => true,
        };
        applies.then_some(param)
    }

    /// Why the key `key` of the ExtGState `dict` is absent by the standard though it is written: its
    /// value is null or refers to an undefined object (ISO 32000-2 §7.3.7, §7.3.10); `None` — it has
    /// a value, or it is not written.
    fn ext_absent(&mut self, dict: &Dict, key: &[u8]) -> Result<Option<Departs>, Error> {
        let raw = dict.get(key);
        Ok(match (self.memo.null_of(raw)?, raw) {
            (Some(Null::AboveSize(end)), _) => Some(Departs::AboveSize(end)),
            (Some(Null::Undefined), Some(Object::Ref(id))) => Some(Departs::Undefined(*id)),
            (Some(Null::Direct | Null::Undefined), _) => Some(Departs::Null),
            (Some(Null::Other) | None, _) => None,
        })
    }

    /// The `/BM` array `blend`, reduced ([`blend_reduced`]), with the names its `items` refer to in
    /// their place (ISO 32000-2 §7.3.10): the state holds no references. An item that is no name,
    /// or cannot be read, is null: none of them is a mode. With it the object named and the end of
    /// the chain the mode comes by, where it does: gs follows one reference there and no more
    /// (measure `s245_keys`, `bi_*`).
    fn blend_names(
        &mut self,
        blend: &Value,
        items: &[Object],
    ) -> Result<(Object, Option<(ObjId, ObjId)>), Error> {
        let mut names = Vec::with_capacity(items.len());
        let mut mode = None;
        for (index, raw) in items.iter().enumerate() {
            let item = match blend.item(index) {
                Some(child) => unless_broken(resolve(&mut self.memo, child))?,
                None => None,
            };
            let Some(Object::Name(name)) = item.as_ref().and_then(Value::object) else {
                names.push(Object::Null);
                continue;
            };
            if mode.is_none() && blend_known(name.as_bytes()) {
                mode = Some(raw.as_ref_id());
            }
            names.push(Object::Name(name.clone()));
        }
        let chain = match mode.flatten() {
            Some(named) => match self.memo.doc.follow(named)? {
                Chain::End(end) if end != named => Some((named, end)),
                _ => None,
            },
            None => None,
        };
        Ok((blend_reduced(&names), chain))
    }

    /// The note of a shading pattern whose `/ExtGState`, or a key in it, is null or refers to an
    /// undefined object, absent by the standard: gs does not paint with the pattern where it stops
    /// at the key. `/SMask` is left out: gs paints there when no compositor is on.
    ///
    fn pattern_absent(&mut self, pattern: &Value) -> Result<Option<String>, Error> {
        let Some(dict) = pattern
            .dict()
            .filter(|dict| dict.get(b"ExtGState").is_some())
        else {
            return Ok(None);
        };
        if let Some(departs) = self.ext_absent(dict, b"ExtGState")? {
            return Ok(Some(departs.text("a shading pattern's /ExtGState")));
        }
        let ext = self.key(pattern, b"ExtGState")?;
        let Some((list, ext)) = ext.as_ref().and_then(|ext| Some((ext, ext.dict()?))) else {
            return Ok(None);
        };
        self.memo.again(list, ext.len(), FREE)?;
        for (key, _) in ext.iter() {
            let key = key.as_bytes();
            if gs_rank(key).is_some()
                && key != b"SMask"
                && let Some(departs) = self.ext_absent(ext, key)?
                && self.memo.stops_at_absent(key, ext)
            {
                let what = format!("a shading pattern's ExtGState /{}", quoted(key));
                return Ok(Some(departs.text(&what)));
            }
        }
        Ok(None)
    }

    /// ExtGState parse by place `place` without copying values: only the dash (numbers) and `/BM`
    /// (one `Arc` per ExtGState) are copied.
    fn ext_info(&mut self, value: Value, place: &Place) -> Result<Result<ExtG, Refusal>, Error> {
        let Some(dict) = value.dict() else {
            return Ok(Err("ExtGState is not a dictionary".into()));
        };
        let keys: Vec<Name> = dict.iter().map(|(name, _)| name.clone()).collect();
        let has_bg2 = self.ext_absent(dict, b"BG2")?.is_none() && dict.get(b"BG2").is_some();
        let has_ucr2 = self.ext_absent(dict, b"UCR2")?.is_none() && dict.get(b"UCR2").is_some();
        let mut ext = ExtG::default();
        let mut stop: Option<u8> = None;
        // The first key in gs order where gs departs from the standard, of the class gs stops
        // at and of the class gs reports or reads: rank, key and why.
        let mut stops_at: Option<(u8, &Name, Departs)> = None;
        let mut reports_at: Option<(u8, &Name, Departs)> = None;
        // The last key in gs order that has a value.
        let mut last: Option<u8> = None;
        // The `/Font` font is loaded after the pass, only if the gs parse reaches it.
        //
        let mut pending_font = None;
        for key in &keys {
            if key.as_bytes() == b"UseBlackPtComp" {
                let found = self.key(&value, key.as_bytes())?;
                if absent(found.as_ref()) {
                    continue;
                }
                let name = found.as_ref().and_then(|found| match found.object() {
                    Some(Object::Name(name)) => Some(name.as_bytes().to_vec()),
                    _ => None,
                });
                let (black_point, unknown) = black_point_read(name.as_deref());
                ext.black_point = Some(black_point);
                ext.black_point_unknown |= unknown;
                continue;
            }
            // Keys that are not in the gs order are not read.
            let Some(rank) = gs_rank(key.as_bytes()) else {
                continue;
            };
            // §16.1: with `BG2` the key `BG` is not read, with `UCR2` the key `UCR` is not.
            //
            if (key.as_bytes() == b"BG" && has_bg2) || (key.as_bytes() == b"UCR" && has_ucr2) {
                continue;
            }
            // Under the gs reading a `/LW` member that is a single reference to N is the width N,
            // drawn; a `/D` member and a loop under a key gs does not follow a chain at stop the
            // parse there, as an unknown `/BM`. Any other member or loop refuses below.
            //
            if self.memo.doc.gs_reading()
                && let Some(Object::Ref(id)) = dict.get(key.as_bytes())
                && let Some((member, text)) = self
                    .memo
                    .unusable_ref(*id, &format!("/{} ExtGState", quoted(key.as_bytes())))
            {
                match (key.as_bytes(), member) {
                    (b"LW", Some(reference)) => {
                        ext.width = Some(f64::from(reference.num));
                        ext.issues.push((
                            rank,
                            Issue::Drawn(format!("{text}: read as the integer {}", reference.num)),
                        ));
                        continue;
                    }
                    (b"D", Some(_)) | (_, None) if chain_stops(key.as_bytes()) == Some(true) => {
                        stop = Some(stop.map_or(rank, |stop| stop.min(rank)));
                        ext.issues.push((
                            rank,
                            Issue::Stop(format!(
                                "{text}: ExtGState parsing stops at this key; it and the keys \
                                 after it in the order the keys are applied have no effect"
                            )),
                        ));
                        continue;
                    }
                    _ => {}
                }
            }
            let found = self.key(&value, key.as_bytes())?;
            let mut first = |departs: Departs, stops: bool| {
                let slot = if stops {
                    &mut stops_at
                } else {
                    &mut reports_at
                };
                if slot.is_none_or(|(held, ..)| rank < held) {
                    *slot = Some((rank, key, departs));
                }
            };
            let Some(found) = found.filter(|found| !absent(Some(found))) else {
                // ISO 32000-2 §7.3.7, §7.3.10: an absent key. gs stops there (§16.2).
                if let Some(departs) = self.ext_absent(dict, key.as_bytes())? {
                    let above = matches!(departs, Departs::AboveSize(_));
                    if above || self.memo.stops_at_absent(key.as_bytes(), dict) {
                        first(departs, !above);
                    }
                }
                continue;
            };
            last = last.max(Some(rank));
            ext.keys.push(rank);
            if let Some(stops) = chain_stops(key.as_bytes())
                && let Some(Object::Ref(named)) = dict.get(key.as_bytes())
                && let Ok(Chain::End(end)) = self.memo.doc.follow(*named)
            {
                if end != *named {
                    first(Departs::Chain(*named, end), stops);
                } else if matches!(found.object(), Some(Object::Bool(_))) && !self.memo.packed(end)
                {
                    // At `/AIS` too gs does not go on to `/TK` (measure `s245_later`, `tk_flag`).
                    first(Departs::Flag(end), stops || key.as_bytes() == b"AIS");
                }
            }
            let object = found.object();
            let numeric = object.and_then(number);
            let boolean = match object {
                Some(Object::Bool(flag)) => Some(*flag),
                _ => None,
            };
            let bad = |what: &str| format!("/{what} ExtGState has an invalid type");
            let wrong = |what: &str| format!("/{} ExtGState {what}", quoted(key.as_bytes()));
            // The reason for the gs parse stop at this key.
            // Of the texts that leave through the shared exit below only the unknown `/BM`
            // name is drawn.
            let mut unknown_blend = false;
            let failure: Option<String> = 'key: {
                match key.as_bytes() {
                    //
                    //
                    //
                    //
                    b"LW" => match object.and_then(gs_number) {
                        Some((width, beyond)) => {
                            ext.width = Some(width.abs());
                            if beyond {
                                ext.line_beyond =
                                    Some(ext.line_beyond.map_or(rank, |r| r.min(rank)));
                            }
                        }
                        None => break 'key Some(bad("LW")),
                    },
                    b"LC" | b"LJ" => {
                        let name = if key.as_bytes() == b"LC" { "LC" } else { "LJ" };
                        let top = if key.as_bytes() == b"LC" { 3 } else { 4 };
                        let Some((code, real)) = object.and_then(dict_int) else {
                            break 'key Some(if numeric.is_some() {
                                wrong("is fractional")
                            } else {
                                bad(name)
                            });
                        };
                        if !(0..=top).contains(&code) {
                            break 'key Some(wrong(&format!("is outside 0…{top}")));
                        }
                        if real {
                            ext.issues.push((
                                rank,
                                Issue::Content(format!(
                                    "/{name} ExtGState: an integer written as a real, read as {code} (class A)"
                                )),
                            ));
                        }
                        if code == top || (name == "LJ" && code == 3) {
                            ext.issues.push((
                                rank,
                                Issue::Content(format!(
                                    "/{name} {code} ExtGState is outside ISO 32000 (0…2): an extension (class 2)"
                                )),
                            ));
                        }
                        if name == "LC" {
                            ext.cap = Some(code as u8);
                        } else {
                            ext.join = Some(code as u8);
                        }
                    }
                    b"ML" => match object.and_then(gs_number) {
                        Some((value, beyond)) if value >= 1.0 => {
                            ext.miter = Some(value);
                            if beyond {
                                ext.line_beyond =
                                    Some(ext.line_beyond.map_or(rank, |r| r.min(rank)));
                            }
                        }
                        Some(_) => break 'key Some(wrong("is less than 1")),
                        None => break 'key Some(bad("ML")),
                    },
                    b"D" => {
                        let Some(Object::Array(items)) = object else {
                            break 'key Some(bad("D"));
                        };
                        if items.len() < 2 {
                            break 'key Some(wrong("has fewer than two elements"));
                        }
                        let first = match found.item(0) {
                            Some(child) => resolve(&mut self.memo, child)?,
                            None => None,
                        };
                        let phase = match found.item(1) {
                            Some(child) => resolve(&mut self.memo, child)?,
                            None => None,
                        };
                        let Some(first) = first else {
                            break 'key Some(bad("D"));
                        };
                        let Some(Object::Array(elements)) = first.object() else {
                            break 'key Some(bad("D"));
                        };
                        self.memo.again(&first, elements.len(), FREE)?;
                        let mut beyond = false;
                        let mut array = Vec::with_capacity(elements.len());
                        for index in 0..elements.len() {
                            let element = match first.item(index) {
                                Some(child) => resolve(&mut self.memo, child)?,
                                None => None,
                            };
                            let Some((value, over)) = element
                                .as_ref()
                                .and_then(|e| e.object().and_then(gs_number))
                            else {
                                break 'key Some(bad("D"));
                            };
                            beyond |= over;
                            array.push(value);
                        }
                        let Some((phase, over)) =
                            phase.as_ref().and_then(|p| p.object().and_then(gs_number))
                        else {
                            break 'key Some(bad("D"));
                        };
                        if let Err(reason) = dash_valid(&array) {
                            break 'key Some(wrong(reason));
                        }
                        if beyond || over {
                            ext.line_beyond = Some(ext.line_beyond.map_or(rank, |r| r.min(rank)));
                        }
                        ext.dash = Some(Arc::new(Dash { array, phase }));
                    }
                    b"RI" => match object {
                        Some(Object::Name(name)) => {
                            let (intent, unknown) = intent_read(name);
                            ext.intent = Some(intent);
                            ext.intent_unknown |= unknown;
                        }
                        _ => break 'key Some(bad("RI")),
                    },
                    b"OP" => match boolean {
                        Some(flag) => ext.stroke_overprint = Some(flag),
                        None => break 'key Some(bad("OP")),
                    },
                    b"op" => {
                        ext.fill_overprint_key = true;
                        match boolean {
                            Some(flag) => ext.fill_overprint = Some(flag),
                            None => break 'key Some(bad("op")),
                        }
                    }
                    // An integer by the gs rule: the low 32 bits as signed, `1.0` with a warning
                    // (class 2), a fractional one and a non-number is a stop.
                    //
                    b"OPM" => {
                        let (whole, real) = match object {
                            Some(Object::Int(value)) => (Some(*value), false),
                            Some(object @ Object::Real(_)) => match number(object) {
                                Some(value) if value.is_finite() && value.fract() == 0.0 => {
                                    (Some(value as i64), true)
                                }
                                _ => (None, false),
                            },
                            _ => (None, false),
                        };
                        match whole.map(|value| value as i32) {
                            Some(mode @ (0 | 1)) => {
                                ext.mode = Some(mode as u8);
                                if real {
                                    ext.issues.push((
                                        rank,
                                        Issue::Content(
                                            "/OPM is a real with an integer value: an integer (class 2)"
                                                .into(),
                                        ),
                                    ));
                                }
                            }
                            Some(_) => break 'key Some("/OPM is neither 0 nor 1 (rangecheck)".into()),
                            None => {
                                break 'key Some("/OPM is neither 0 nor 1: not an integer (typecheck)".into());
                            }
                        }
                    }
                    b"Font" => {
                        let font = match found.item(0) {
                            Some(child) => resolve(&mut self.memo, child)?,
                            None => None,
                        };
                        // The size is exact and as gs reads it.
                        let size = match found.item(1) {
                            Some(child) => resolve(&mut self.memo, child)?.and_then(|size| {
                                size.object().and_then(|object| {
                                    Some((number(object)?, gs_number(object)?.0 as f32))
                                })
                            }),
                            None => None,
                        };
                        let (Some(font), Some(size)) = (font, size) else {
                            break 'key Some(bad("Font"));
                        };
                        let at = Place::within(&font, place);
                        pending_font = Some((font, size, at));
                    }
                    // `BG` with `BG2` and `UCR` with `UCR2` are not read (the skip is at the start
                    // of the loop, before reading the value); an invalid `/BG` or `/UCR` name is a
                    // complaint without a stop, the key is not set (an invalid `/TR`); a wrong
                    // type or form is a stop.
                    //
                    b"TR" | b"TR2" | b"BG" | b"BG2" | b"UCR" | b"UCR2" | b"HT" => {
                        let key = key.as_bytes();
                        match self.device_check(key, &found)? {
                            Device::Set => {
                                let index = match key {
                                    b"TR" => 0,
                                    b"TR2" => 1,
                                    b"BG" => 2,
                                    b"BG2" => 3,
                                    b"UCR" => 4,
                                    b"UCR2" => 5,
                                    _ => 6,
                                };
                                if let Some(slot) = ext.device.get_mut(index) {
                                    *slot = Some(found);
                                }
                            }
                            // An invalid `/TR`, `/TR2` name: gs stops on it under
                            // `-dPDFSTOPONERROR` and otherwise draws as without the key. `/BG`,
                            // `/UCR` names are not measured.
                            //
                            Device::Complain(text) if matches!(key, b"TR" | b"TR2") => {
                                ext.issues.push((rank, Issue::Stop(text.into())));
                            }
                            Device::Complain(text) => {
                                ext.issues.push((rank, Issue::Repair(text.into())));
                            }
                            Device::Stop(reason) => break 'key Some(reason),
                        }
                    }
                    b"FL" => match object.and_then(gs_number) {
                        Some((value, beyond)) => {
                            ext.flatness = Some(value);
                            ext.flatness_beyond = beyond;
                        }
                        None => break 'key Some(bad("FL")),
                    },
                    // The gs read, as is; outside [0, 1] the standard is violated (ISO 32000-1
                    // §10.6.3), gs is silent: class 2.
                    b"SM" => match object.and_then(gs_number) {
                        Some((value, _)) => {
                            ext.smoothness = Some(value);
                            if !(0.0..=1.0).contains(&value) {
                                ext.issues.push((
                                    rank,
                                    Issue::Content(
                                        "/SM outside [0, 1] (ISO 32000-1 §10.6.3): the number as is; at least 1/255 takes effect"
                                            .into(),
                                    ),
                                ));
                            }
                        }
                        None => break 'key Some(bad("SM")),
                    },
                    b"SA" => match boolean {
                        Some(flag) => ext.adjust = Some(flag),
                        None => break 'key Some(bad("SA")),
                    },
                    // R3 item 5: the name is among the known ones, otherwise gs stops the parse
                    // with an error; an array is reduced once, here ([`blend_reduced`]), the
                    // choice is the drawer's.
                    b"BM" => match object {
                        Some(Object::Name(name)) if blend_known(name.as_bytes()) => {
                            ext.blend = Some(Arc::new(Object::Name(name.clone())))
                        }
                        Some(Object::Array(items)) => {
                            self.memo.again(&found, items.len(), FREE)?;
                            let blend;
                            if items.iter().any(|item| item.as_ref_id().is_some()) {
                                let chain;
                                (blend, chain) = self.blend_names(&found, items)?;
                                if let Some((named, end)) = chain {
                                    let text = chain_text(
                                        "the mode of ExtGState /BM, an array item,",
                                        named,
                                        end,
                                    );
                                    ext.issues.push((rank, Issue::Chain(text)));
                                }
                            } else {
                                blend = blend_reduced(items);
                            }
                            ext.blend = Some(Arc::new(blend));
                        }
                        Some(Object::Name(name)) => {
                            unknown_blend = true;
                            break 'key Some(format!(
                                "/BM /{}: unknown mode (error executing PDF token)",
                                quoted(name.as_bytes())
                            ));
                        }
                        _ => break 'key Some(bad("BM")),
                    },
                    // gs silently skips (class 2) the name of a found ExtGState resource and a
                    // value that is neither a name nor a dictionary, a name without a resource
                    // stops the parse with a warning (G), the dictionary is not checked at parse
                    // time (the complaint comes at the mask, G).
                    //
                    b"SMask" => match object {
                        Some(Object::Name(name)) if name.as_bytes() == b"None" => {
                            ext.mask = Some(None);
                            ext.mask_no_g = false;
                        }
                        Some(Object::Name(name)) => {
                            if self
                                .resolve(Category::ExtGState, name, Dangling::Passes)?
                                .is_none()
                            {
                                break 'key Some(format!(
                                    "/SMask /{}: no such resource",
                                    quoted(name.as_bytes())
                                ));
                            }
                            ext.issues.push((rank, Issue::Mask(format!(
                            "/SMask /{} is the name of an ExtGState resource, not a mask: key skipped, the mask does not change (class 2)",
                            quoted(name.as_bytes())
                        ), value.id())));
                        }
                        Some(Object::Dict(_)) => {
                            let (spec, issue, no_g) = self.mask_spec(&found)?;
                            if let Some(text) = issue {
                                ext.issues.push((rank, Issue::Repair(text)));
                            }
                            ext.mask = Some(spec);
                            ext.mask_no_g = no_g;
                        }
                        _ => ext.issues.push((
                            rank,
                            Issue::Mask(
                                "/SMask is neither a name nor a dictionary: key skipped, the mask does not change (class 2)"
                                    .into(),
                                value.id(),
                            ),
                        )),
                    },
                    // R3 item 4: outside [0, 1] gs clamps with a warning, the parse goes on. ISO
                    // 32000-2 Table 57 and §11.6.4.4 use the constants as opacities in [0, 1]: a
                    // drawn note that never stops, gs does not stop on it.
                    //
                    b"CA" => match numeric {
                        Some(value) => {
                            if !(0.0..=1.0).contains(&value) {
                                ext.issues.push((
                                    rank,
                                    Issue::Drawn(format!(
                                        "/CA {value} outside [0, 1]: clamped"
                                    )),
                                ));
                            }
                            ext.stroke_alpha = Some(value.clamp(0.0, 1.0));
                        }
                        None => break 'key Some(bad("CA")),
                    },
                    b"ca" => match numeric {
                        Some(value) => {
                            if !(0.0..=1.0).contains(&value) {
                                ext.issues.push((
                                    rank,
                                    Issue::Drawn(format!(
                                        "/ca {value} outside [0, 1]: clamped"
                                    )),
                                ));
                            }
                            ext.fill_alpha = Some(value.clamp(0.0, 1.0));
                        }
                        None => break 'key Some(bad("ca")),
                    },
                    b"AIS" => match boolean {
                        Some(flag) => ext.is_shape = Some(flag),
                        None => break 'key Some(bad("AIS")),
                    },
                    b"TK" => match boolean {
                        Some(flag) => ext.knockout = Some(flag),
                        None => break 'key Some(bad("TK")),
                    },
                    _ => {}
                }
                None
            };
            if let Some(reason) = failure {
                stop = Some(stop.map_or(rank, |stop| stop.min(rank)));
                let text = format!(
                    "{reason}: ExtGState parsing stops at this key; it and the keys after it in the order the keys are applied have no effect"
                );
                let issue = if unknown_blend {
                    Issue::Stop(text)
                } else {
                    Issue::Repair(text)
                };
                ext.issues.push((rank, issue));
            }
        }
        // The font only if gs reaches `/Font`; if it did not load, a stop at it.
        //
        if let Some((font, size, at)) = pending_font
            && let Some(rank) = gs_rank(b"Font")
            && stop.is_none_or(|stop| stop > rank)
        {
            let unset = match crate::text::set_of(self, font, at)? {
                Setting::Font(font) => {
                    ext.font = Some((font, size.0, size.1));
                    None
                }
                Setting::Refused(refusal) => Some((refusal.to_string(), false)),
                // No stand-in, the font before stays; under the stop variant the page content ends
                // there.
                Setting::UnknownCMap(fault) => Some((fault, true)),
            };
            if let Some((refusal, stops)) = unset {
                stop = Some(rank);
                let text = format!(
                    "/Font ExtGState: font not loaded ({refusal}); parsing of ExtGState stops at /Font: /Font and the keys after it in the order the keys are applied have no effect"
                );
                let issue = if stops {
                    Issue::Stop(text)
                } else {
                    Issue::Repair(text)
                };
                ext.issues.push((rank, issue));
            }
        }
        // gs stops at an absent key and drops the keys after it: where there is none, it draws the
        // same. An absent `/op` beside `/OP`: gs sets the stroke alone.
        let stops_at = stops_at.filter(|(rank, key, departs)| {
            !matches!(departs, Departs::Null | Departs::Undefined(_))
                || last > Some(*rank)
                || (key.as_bytes() == b"op" && ext.stroke_overprint.is_some())
        });
        // One note: the first key gs stops at, else the first it reports.
        if let Some((rank, key, departs)) = stops_at.or(reports_at) {
            // At `/HT` and `/TK` gs does not apply the value; at `/AIS` no effect is measured.
            // Where gs stops, the keys after it apply by the standard: the words keep the two notes
            // of one key apart.
            //
            let what = format!("ExtGState /{}", quoted(key.as_bytes()));
            let mut text = departs.text(&what);
            if stops_at.is_some() {
                text.push_str("; the keys after it are applied");
            }
            ext.issues.push((rank, Issue::Chain(text)));
        }
        if let Some(stop) = stop {
            ext.cut(stop);
            ext.stop = Some(stop);
        }
        // The effective transfer is after the stop: gs does not read the keys behind it (`/LC 5 /TR
        // <function>` gives no transfer).
        let [tr, tr2, ..] = &ext.device;
        if let Some(transfer) = tr2.as_ref().or(tr.as_ref()) {
            ext.transfer = self.transfer_has_function(transfer)?;
        }
        Ok(Ok(ext))
    }

    //
    //
    fn device_check(&mut self, key: &[u8], found: &Value) -> Result<Device, Error> {
        let label = String::from_utf8_lossy(key).into_owned();
        let name = found.object().and_then(Object::as_name);
        let function =
            found.stream().is_some() || found.object().is_some_and(|o| o.as_dict().is_some());
        Ok(match key {
            b"BG" | b"UCR" | b"BG2" | b"UCR2" => {
                let second = matches!(key, b"BG2" | b"UCR2");
                match name {
                    Some(name) if second && matches!(name, b"Identity" | b"Default") => Device::Set,
                    Some(_) => Device::Complain(if matches!(key, b"BG" | b"BG2") {
                        "/BG or /BG2 with an invalid name: the key is not set"
                    } else {
                        "/UCR or /UCR2 with an invalid name: the key is not set"
                    }),
                    None if function => match self.function_shape(found, 0)? {
                        Some((_, 1)) => Device::Set,
                        _ => Device::Stop(format!(
                            "/{label}: function is not built or does not have 1 output (error executing PDF token)"
                        )),
                    },
                    None => Device::Stop(format!("/{label} ExtGState has an invalid type")),
                }
            }
            b"TR" | b"TR2" => match found.object() {
                Some(Object::Name(name)) => {
                    let allowed = name.as_bytes() == b"Identity"
                        || (key == b"TR2" && name.as_bytes() == b"Default");
                    if allowed {
                        Device::Set
                    } else {
                        Device::Complain("/TR or /TR2 with an invalid name: the key is not set")
                    }
                }
                Some(Object::Array(items)) => {
                    let count = items.len();
                    let mut good = count == 4;
                    for index in 0..count {
                        if !good {
                            break;
                        }
                        let item = match found.item(index) {
                            Some(child) => resolve(&mut self.memo, child)?,
                            None => None,
                        };
                        good = match item {
                            Some(item) => match item.object().and_then(Object::as_name) {
                                Some(name) => matches!(name, b"Identity" | b"Default"),
                                None => self.transfer_function(&item)?,
                            },
                            None => false,
                        };
                    }
                    if good {
                        Device::Set
                    } else {
                        Device::Stop(format!(
                            "/{label} as an array: not 4 elements or an element is not /Identity, /Default or a 1 → 1 function (error executing PDF token)"
                        ))
                    }
                }
                _ if function => {
                    if self.transfer_function(found)? {
                        Device::Set
                    } else {
                        Device::Stop(format!(
                            "/{label}: function is not built or is not 1 → 1 (error executing PDF token)"
                        ))
                    }
                }
                _ => Device::Stop(format!("/{label} ExtGState has an invalid type")),
            },
            _ => match name {
                Some(b"Default") => Device::Set,
                Some(_) => Device::Stop(
                    "/HT as a name other than /Default (error executing PDF token)".to_string(),
                ),
                None if !function || self.key(found, b"HalftoneType")?.is_none() => {
                    Device::Complain("/HT is not a halftone: the halftone stays")
                }
                None if self.halftone_transfer_dict(found)? => Device::Complain(
                    "/TransferFunction of the halftone is not a stream: the halftone stays",
                ),
                None => Device::Set,
            },
        })
    }

    /// A '1 input → 1 output' function (the transfer `/TR`, `/TR2`).
    fn transfer_function(&mut self, value: &Value) -> Result<bool, Error> {
        let function =
            value.stream().is_some() || value.object().is_some_and(|o| o.as_dict().is_some());
        Ok(function && self.function_shape(value, 0)? == Some((1, 1)))
    }

    /// The transfer has a function: the value is itself a function or an array with a function.
    fn transfer_has_function(&mut self, value: &Value) -> Result<bool, Error> {
        if let Some(Object::Array(items)) = value.object() {
            for index in 0..items.len() {
                let item = match value.item(index) {
                    Some(child) => resolve(&mut self.memo, child)?,
                    None => None,
                };
                if item.is_some_and(|item| item.object().and_then(Object::as_name).is_none()) {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        Ok(value.object().and_then(Object::as_name).is_none())
    }

    /// The number of inputs and outputs of a device parameter function by the dictionary shape:
    /// `/FunctionType` 0 and 4 is a stream with `/Domain` and `/Range`; 2 is a dictionary, the
    /// outputs are the length of `/C0` and `/C1` (1 without them, if they differ it is not built);
    /// 3 is a dictionary with `/Functions`, the outputs are by `/Range` or by the first function.
    /// The samples and the type 4 program are not checked. `None` is not a function.
    fn function_shape(
        &mut self,
        value: &Value,
        depth: usize,
    ) -> Result<Option<(usize, usize)>, Error> {
        if depth > 8 {
            return Ok(None);
        }
        let pairs = |found: &Option<Value>| match found.as_ref().and_then(Value::object) {
            Some(Object::Array(items)) if !items.is_empty() && items.len() % 2 == 0 => {
                Some(items.len() / 2)
            }
            _ => None,
        };
        let length = |found: &Option<Value>| match found.as_ref().map(Value::object) {
            None => Some(1),
            Some(Some(Object::Array(items))) => Some(items.len()),
            Some(_) => None,
        };
        let Some(kind) = self.int_key(value, b"FunctionType")? else {
            return Ok(None);
        };
        let Some(inputs) = pairs(&self.key(value, b"Domain")?) else {
            return Ok(None);
        };
        let range = pairs(&self.key(value, b"Range")?);
        let stream = value.stream().is_some();
        let outputs = match kind {
            0 | 4 if stream => range,
            2 if !stream => {
                let c0 = length(&self.key(value, b"C0")?);
                let c1 = length(&self.key(value, b"C1")?);
                match (c0, c1) {
                    (Some(c0), Some(c1)) if c0 == c1 && c0 > 0 => Some(c0),
                    _ => None,
                }
            }
            3 if !stream => {
                let first = match self.key(value, b"Functions")? {
                    Some(functions) => match functions.item(0) {
                        Some(child) => resolve(&mut self.memo, child)?,
                        None => None,
                    },
                    None => None,
                };
                match (range, first) {
                    (Some(range), Some(_)) => Some(range),
                    (None, Some(first)) => {
                        self.function_shape(&first, depth + 1)?.map(|(_, out)| out)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        Ok(outputs.map(|outputs| (inputs, outputs)))
    }

    /// For a halftone (`/HT`) or its type 5 components `/TransferFunction` is a dictionary, not a
    /// stream (measurement P1: gs complains `typecheck`, the plates do not change).
    fn halftone_transfer_dict(&mut self, halftone: &Value) -> Result<bool, Error> {
        let dict_function = |found: &Option<Value>| {
            found
                .as_ref()
                .is_some_and(|value| value.stream().is_none() && value.dict().is_some())
        };
        if dict_function(&self.key(halftone, b"TransferFunction")?) {
            return Ok(true);
        }
        let entries = halftone.dict().map_or(0, Dict::len);
        self.memo.again(halftone, entries, FREE)?;
        let names: Vec<Name> = halftone
            .dict()
            .map(|dict| dict.iter().map(|(name, _)| name.clone()).collect())
            .unwrap_or_default();
        for name in names {
            if name.as_bytes() == b"TransferFunction" {
                continue;
            }
            if let Some(part) = self.key(halftone, name.as_bytes())?
                && part.dict().is_some()
                && dict_function(&self.key(&part, b"TransferFunction")?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The `/SMask` dictionary: the mask (none means no mask) and the gs complaint. The ExtGState
    /// parse does not stop at it (an unknown `/S` is a Luminosity mask, without `/G` there is no
    /// mask, the previous one is removed too).
    fn mask_spec(
        &mut self,
        value: &Value,
    ) -> Result<(Option<MaskSpec>, Option<String>, bool), Error> {
        let mut issue = None;
        let subtype = match self.key(value, b"S")?.as_ref().and_then(Value::object) {
            Some(Object::Name(name)) if matches!(name.as_bytes(), b"Luminosity" | b"Alpha") => {
                name.clone()
            }
            _ => {
                issue = Some(
                    "/S of the soft mask is neither Luminosity nor Alpha: Luminosity taken"
                        .to_string(),
                );
                Name::new(&b"Luminosity"[..])
            }
        };
        let Some(group) = self.key(value, b"G")? else {
            return Ok((
                None,
                Some("soft mask has no /G: there is no mask".into()),
                true,
            ));
        };
        if group.stream().is_none() {
            return Ok((
                None,
                Some("/G of the soft mask is not a form stream: there is no mask".into()),
                true,
            ));
        }
        let backdrop = self.key(value, b"BC")?;
        let transfer = self.key(value, b"TR")?;
        Ok((
            Some(MaskSpec {
                subtype,
                group,
                backdrop,
                transfer,
            }),
            issue,
            false,
        ))
    }

    fn apply_ext(&mut self, ext: &ExtG, at: At) -> Result<(), Error> {
        let force = self.force;
        let mut features = Vec::new();
        if ext.intent.is_some() {
            features.push(Feature::Intent);
        }
        if ext.intent_unknown {
            self.content(INTENT_UNKNOWN, at.from);
        }
        if ext.flatness_beyond {
            self.gs_limit_number("/FL", at.from);
        }
        if ext.black_point_unknown {
            self.content(BLACK_POINT_UNKNOWN, at.from);
        }
        if ext.line_beyond.is_some() {
            self.gs_limit_number("ExtGState line key", at.from);
        }
        if ext.transfer {
            features.push(Feature::Transfer);
        }
        let gs_mode = self.it.gs_mode;
        let mut tk_ignored = false;
        if let Some(frame) = self.frame_mut() {
            let in_text = frame.text.is_some();
            // ISO 32000-2 9.6.4: a `d1` glyph ignores "colour-related parameters including
            // transparency": `/BM`, `/CA`, `/ca`, `/SMask`, `/AIS`, `/TK` are not applied there
            // (gs = the glyph without them, measure `p4` `t3_d1_sm*`).
            let d1 = frame.mode.d1;
            let state = &mut frame.state;
            if let Some(width) = ext.width {
                state.line.width = width;
            }
            if let Some(cap) = ext.cap {
                state.line.cap = cap;
            }
            if let Some(join) = ext.join {
                state.line.join = join;
            }
            if let Some(miter) = ext.miter {
                state.line.miter = miter;
            }
            if let Some(dash) = &ext.dash {
                state.line.dash = dash.clone();
            }
            if let Some(intent) = &ext.intent {
                state.intent = intent.clone();
            }
            // ISO 32000-2 §8.6.8: `UseBlackPtComp` is ignored in a `d1` glyph and in an
            // uncoloured pattern cell.
            if let Some(black_point) = ext.black_point
                && !frame.mode.d1
                && !frame.mode.uncolored
            {
                state.black_point = black_point;
            }
            // Table 58, measurement G1: `/OP` without the key `/op` sets `op` as well; the key
            // `/op` with any value, even a wrong one, cancels this. `Force::overprint_off`:
            // `/OP`, `/op`, `/OPM` are not applied.
            if !force.overprint_off {
                if let Some(stroke) = ext.stroke_overprint {
                    state.overprint.stroke = stroke;
                    if !ext.fill_overprint_key {
                        state.overprint.fill = stroke;
                    }
                }
                if let Some(fill) = ext.fill_overprint {
                    state.overprint.fill = fill;
                }
                if let Some(mode) = ext.mode {
                    state.overprint.mode = mode;
                }
                if ext.stroke_overprint == Some(true) || ext.fill_overprint == Some(true) {
                    features.push(Feature::Overprint);
                }
            }
            if let Some((font, size, size_gs)) = &ext.font {
                state.text.font = Some(font.clone());
                state.text.size = *size;
                state.text.gs.size = *size_gs;
            }
            if ext.device.iter().any(Option::is_some) {
                let mut device = (*state.device).clone();
                let slots = [
                    &mut device.transfer,
                    &mut device.transfer2,
                    &mut device.black_generation,
                    &mut device.black_generation2,
                    &mut device.undercolor,
                    &mut device.undercolor2,
                    &mut device.halftone,
                ];
                for (slot, value) in slots.into_iter().zip(&ext.device) {
                    if let Some(value) = value {
                        *slot = Some(value.clone());
                    }
                }
                state.device = Arc::new(device);
                features.push(Feature::DeviceParams);
            }
            if let Some(flatness) = ext.flatness {
                state.flatness = flatness;
            }
            if let Some(smoothness) = ext.smoothness {
                state.smoothness = Some(smoothness);
            }
            if let Some(adjust) = ext.adjust {
                state.stroke_adjust = Some(adjust);
            }
            // `Force::opaque`: `/BM`, `/CA`, `/ca`, `/SMask` are not applied.
            let (blend, stroke_alpha, fill_alpha, mask_off) = if force.opaque || d1 {
                (None, None, None, false)
            } else {
                (
                    ext.blend.as_ref(),
                    ext.stroke_alpha,
                    ext.fill_alpha,
                    matches!(&ext.mask, Some(None)),
                )
            };
            if let Some(blend) = blend {
                state.blend = blend.clone();
                let effective = blend_effective(blend);
                if !matches!(effective, b"Normal" | b"Compatible") {
                    features.push(Feature::BlendMode);
                }
                if effective == b"SoftLight" {
                    features.push(Feature::SoftLight);
                }
            }
            if let Some(alpha) = stroke_alpha {
                state.alpha.stroke = alpha;
                if alpha < 1.0 {
                    features.push(Feature::ConstantAlpha);
                }
            }
            if let Some(alpha) = fill_alpha {
                state.alpha.fill = alpha;
                if alpha < 1.0 {
                    features.push(Feature::ConstantAlpha);
                }
            }
            if let Some(shape) = ext.is_shape.filter(|_| !d1) {
                state.alpha.is_shape = shape;
                if shape {
                    features.push(Feature::AlphaIsShape);
                }
            }
            if let Some(knockout) = ext.knockout.filter(|_| !d1) {
                // ISO 32000-2 §9.3.8: `TK` set between `BT` and `ET` is ignored; gs
                // mode applies it at once.
                if in_text && !gs_mode {
                    tk_ignored = knockout != state.text_knockout;
                } else {
                    state.text_knockout = knockout;
                }
                if !knockout {
                    features.push(Feature::TextKnockout);
                }
            }
            if mask_off {
                state.soft_mask = None;
                state.mask_no_g = ext.mask_no_g;
                state.mask_omit = None;
            }
        }
        if tk_ignored {
            self.tk_in_text = self.tk_in_text.saturating_add(1);
        }
        if features.contains(&Feature::ConstantAlpha) {
            self.composes();
        }
        for feature in features {
            self.memo.feature(feature);
        }
        if let Some((font, ..)) = &ext.font {
            crate::text::font_set(self, font, at.from);
        }
        Ok(())
    }

    /// A soft mask at `gs`: the group is executed as a separate region with the CTM of this moment
    /// (§11.6.5.2); it gives no spot colourants.
    ///
    /// The group state is a copy of the state at the moment of `gs`, after the keys of this
    /// `ExtGState` up to `/SMask` in gs order (colour, line, text, clip, `/RI`, `/SM`, `/FL` and
    /// the rest): the standard sets only the CTM of the mask (ISO 32000-1 §11.6.5.2), gs draws the
    /// mask stream in the taken copy. gs parses `AIS` and `TK` after `/SMask`: `held` is their
    /// values from before this `ExtGState` (A3 `ShM-6-ais`, `ShM-6-tk`). The reset is by §11.6.6
    /// for a transparency group: mode Normal, alphas 1, no mask; the group's `/BBox` is added to
    /// the clip.
    ///
    ///
    fn soft_mask(&mut self, spec: &MaskSpec, held: (bool, bool), at: At) -> Result<(), Error> {
        // gs drops a luminosity soft mask whose group `/CS` is a name outside the families,
        // silently, with no lookup, never a stop.
        //
        if spec.subtype.as_bytes() == b"Luminosity"
            && let Some(Nested::Unknown(name)) =
                self.group_nested(&spec.group, GroupSite::Luminosity)?
        {
            if let Some(frame) = self.frame_mut() {
                frame.state.soft_mask = None;
                frame.state.mask_no_g = false;
                frame.state.mask_omit = None;
            }
            // A mask the file asks for and the engine does not apply: marked as every other
            // mask drop, its bounds the group's
            // `/BBox` through its `/Matrix` and the matrix of the `gs` (11.6.5.1).
            let ctm = self.frame().map(|frame| frame.state.ctm);
            let bounds = match (ctm, self.form_info(&spec.group)?) {
                (Some(ctm), Ok(info)) => {
                    let matrix = Matrix::read(info.matrix, info.matrix_gs).then(&ctm);
                    box_of(
                        corners(&info.bbox)
                            .iter()
                            .map(|&(x, y)| apply(&matrix.exact, x, y)),
                    )
                }
                _ => None,
            };
            let omit = Omit::part(Painted::Form, "mask_dropped")
                .bounds(Bounds::Page(bounds))
                .object(spec.group.id());
            self.mask_omitting(omit, None, |run| {
                run.reading(
                    format!(
                        "soft mask group /CS /{} is not a colour space: the soft mask dropped",
                        quoted(name.as_bytes())
                    ),
                    at.from,
                );
            });
            return Ok(());
        }
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let ctm = frame.state.ctm;
        let clip = frame.state.clip.clone();
        let parent_mode = frame.mode;
        let caller = frame.state.clone();
        let mask = Arc::new(SoftMask {
            subtype: spec.subtype.clone(),
            group: spec.group.clone(),
            backdrop: spec.backdrop.clone(),
            transfer: spec.transfer.clone(),
            ctm,
        });
        self.memo.feature(if spec.subtype.as_bytes() == b"Alpha" {
            Feature::SoftMaskAlpha
        } else {
            Feature::SoftMaskLuminosity
        });
        self.composes();
        if let Some(frame) = self.frame_mut() {
            frame.state.soft_mask = Some(mask.clone());
            frame.state.mask_no_g = false;
            frame.state.mask_omit = None;
        }
        let group = spec.group.clone();
        let Some(id) = group.id() else {
            return Ok(());
        };
        let omit = Omit::part(Painted::Form, "mask_dropped")
            .bounds(Bounds::None)
            .object(Some(id));
        if self.active(id) {
            self.mask_omitting(omit, None, |run| {
                run.repair("loop: a soft mask group runs inside itself", at.from);
            });
            return Ok(());
        }
        let info = match self.form_info(&group)? {
            // A chained `/BBox`.
            Ok(info) if matches!(info.chain, Some((b"BBox", ..))) => {
                let found = info.chain;
                if let Some(text) = chain_note(found, "a soft mask group's") {
                    self.chain_note(text, at.from);
                }
                info
            }
            Ok(info) => info,
            Err(refusal) => {
                self.mask_omitting(omit, None, |run| {
                    run.repair(format!("soft mask group: {refusal}"), at.from);
                });
                return Ok(());
            }
        };
        if info.beyond {
            self.gs_limit_number("/BBox or /Matrix of a soft mask group", at.from);
        }
        let matrix = Matrix::read(info.matrix, info.matrix_gs).then(&ctm);
        let site = if spec.subtype.as_bytes() == b"Luminosity" {
            GroupSite::Luminosity
        } else {
            GroupSite::Plain
        };
        let (form_group, name) = self.form_group(id, &group, site)?;
        if let Some(GroupName::Note(note)) = &name {
            self.nested_note("soft mask group", note, at.from);
        }
        // A mask group with a CIE `/CS` is the same condition as in `open_mask` of the render:
        // `/CS`, otherwise `/ColorSpace`, for any mask `/S` and group dictionary.
        if let Some(found) = &form_group
            && let Some(space) = found.space.as_ref().or(found.color_space.as_ref())
            && matches!(
                **space,
                ColorSpace::IccBased { .. }
                    | ColorSpace::CalGray(_)
                    | ColorSpace::CalRGB(_)
                    | ColorSpace::Lab(_)
            )
        {
            self.memo.feature(Feature::SoftMaskCie);
        }
        let (context, inherited, void) = self.bound_resources(Owner::Object(id), &group)?;
        let bytes = self.memo.decode(&group)?;
        self.ended_early(&group, None, at.from);
        // A mask set in a Type 3 glyph procedure is `R10+` for the render (gs draws it not with the
        // taken colour): here it is as outside a glyph.
        let mut state = caller;
        state.ctm = matrix;
        state.base = matrix;
        state.blend = Arc::new(Object::Name(Name::new(&b"Normal"[..])));
        let (is_shape, text_knockout) = held;
        state.alpha = crate::state::Alpha {
            is_shape,
            ..crate::state::Alpha::default()
        };
        state.text_knockout = text_knockout;
        state.soft_mask = None;
        state.mask_no_g = false;
        state.mask_omit = None;
        unmark(&mut state.repairs, group_resets);
        state.saved_dash = 0;
        state.saved_bytes = 0;
        self.bbox_clip(&mut state, &info.bbox_gs, matrix);
        let mode = crate::run::Mode {
            mask: true,
            ..parent_mode
        };
        // The repeat-skip key in `inks` is by the mask group state taken at `gs` (R3 item 7; step
        // 6): the pattern colours and the font are as for a form (`key_for`).
        let key = self.skip_repeats.then(|| {
            let mut key = ScopeKey::of(
                Level::Mask,
                id,
                0,
                inherited.map(|_| context),
                self.visible(),
                mode,
                &state,
            );
            key.census = self.census_key(&state);
            key
        });
        self.enter(NewFrame {
            scope: ScopeData::SoftMask {
                mask,
                matrix,
                bbox: info.bbox,
                clip,
                group: form_group,
            },
            level: Level::Mask,
            content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
            context,
            inherited,
            void,
            state,
            mode,
            object: Some(id),
            key,
        })?;
        Ok(())
    }

    /// The own `/Resources` of a cell, a Type 3 glyph, a mask group or an annotation appearance;
    /// none gives the page resources, as in gs. The flag: the own `/Resources` is null or refers to
    /// an undefined object: the context is the page's too, and the search ends after the own step
    /// ([`crate::run::Frame::void`]).
    pub(crate) fn bound_resources(
        &mut self,
        owner: Owner,
        holder: &Value,
    ) -> Result<(usize, Option<bool>, bool), Error> {
        match self.memo.resources_of(owner, holder)? {
            Some(context) => Ok((context, None, false)),
            None => Ok((self.page_context, Some(true), void(holder))),
        }
    }

    /// The own `/Resources` of a form; none gives the page resources, from wherever it is called
    /// (ISO 32000-2 §7.8.3). With the gs rule ([`crate::Interpreter::set_form_resources_gs`]) it is
    /// the gs context of the calling frame (decision 2026-11-28). A form whose own `/Resources` is
    /// null or refers to an undefined object takes the page context under both rules, with the
    /// flag: by the standard the entry is omitted (§7.3.9, §7.3.10); with the gs rule its search
    /// takes no step at all ([`crate::run::Frame::void`]).
    ///
    ///
    /// Under the gs reading an own `/Resources` that refers to a single-reference member or a loop
    /// is empty resources, with the note at `at`.
    pub(crate) fn resources_for(
        &mut self,
        owner: Owner,
        holder: &Value,
        at: usize,
    ) -> Result<(usize, Option<bool>, bool), Error> {
        let (found, note) = self.memo.form_resources_of(owner, holder)?;
        if let Some(text) = note {
            self.stop_repair(format!("Do: {text}: read as empty resources"), at);
        }
        match found {
            Some(context) => Ok((context, None, false)),
            None if void(holder) => Ok((self.page_context, Some(true), true)),
            None => {
                let context = if self.it.form_resources_gs {
                    self.caller_gs_context()
                } else {
                    self.page_context
                };
                Ok((context, Some(context == self.page_context), false))
            }
        }
    }

    /// The gs context of the top frame: the caller for a new frame (for a page before entering, the
    /// page).
    pub(crate) fn caller_gs_context(&self) -> usize {
        self.frame()
            .map_or(self.page_context, |frame| frame.gs_context)
    }

    /// The repeat key field of a form without its own `/Resources`: the frame context and the gs
    /// context of the caller, if it is not a page. For a cell, a glyph and a mask without their
    /// own resources the gs context is the page: the field is one context ([`ScopeKey::of`]).
    ///
    pub(crate) fn inherit_key(
        &self,
        context: usize,
        inherited: Option<bool>,
    ) -> Option<(usize, Option<usize>)> {
        let gs = self.caller_gs_context();
        inherited.map(|_| (context, (gs != self.page_context).then_some(gs)))
    }

    /// Whether the object is being executed now: a cycle of forms, patterns, glyphs.
    pub(crate) fn active(&self, id: ObjId) -> bool {
        self.frames.iter().any(|frame| frame.object == Some(id))
    }

    /// A clip by the BBox of the region in its space.
    pub(crate) fn bbox_clip(&self, state: &mut GState<'d>, bbox: &Rect, ctm: Matrix) {
        let parent = state.clip.clone();
        let clip = Clip::Path {
            parent,
            path: Arc::new(Run::rect_path(bbox)),
            ctm,
            rule: FillRule::NonZero,
            flatness: state.flatness,
        };
        state.clip_bounds = state.clip_bounds.narrowed(&clip);
        state.clip = Arc::new(clip);
        state.clip_segments += 1;
        state.clip_nodes += 1;
    }

    fn form_info(&mut self, value: &Value) -> Result<Result<Arc<FormInfo>, Refusal>, Error> {
        let id = value.id().unwrap_or_else(|| value.holder());
        if let Some(found) = self.cache.forms.get(&id) {
            return Ok(found.clone());
        }
        let found = self.form_info_uncached(value)?.map(Arc::new);
        self.memo.retain(3 * ENTRY, Some(id))?;
        self.cache.forms.insert(id, found.clone());
        Ok(found)
    }

    fn form_info_uncached(&mut self, value: &Value) -> Result<Result<FormInfo, Refusal>, Error> {
        let (bbox, bbox_gs, bbox_beyond) = match self.numbers_key(value, b"BBox", 4)? {
            Ok(Some(numbers)) => match (rect_from(&numbers.exact), rect_from(&numbers.gs)) {
                (Some(bbox), Some(gs)) => (bbox, gs, numbers.beyond),
                _ => return Ok(Err("form /BBox is not 4 numbers".into())),
            },
            Ok(None) => return Ok(Err("form has no /BBox".into())),
            Err(()) => return Ok(Err("form /BBox is not 4 numbers".into())),
        };
        let (matrix, matrix_gs, matrix_beyond) = match self.numbers_key(value, b"Matrix", 6)? {
            Ok(Some(numbers)) => match (
                <[f64; 6]>::try_from(numbers.exact),
                <[f64; 6]>::try_from(numbers.gs),
            ) {
                (Ok(matrix), Ok(gs)) => (matrix, gs, numbers.beyond),
                _ => return Ok(Err("form /Matrix is not 6 numbers".into())),
            },
            Ok(None) => (IDENTITY, IDENTITY, false),
            Err(()) => return Ok(Err("form /Matrix is not 6 numbers".into())),
        };
        // gs does not draw the form.
        let chain = self.chained(value, &[b"BBox", b"Matrix"]);
        Ok(Ok(FormInfo {
            bbox,
            bbox_gs,
            matrix,
            matrix_gs,
            beyond: bbox_beyond || matrix_beyond,
            chain,
        }))
    }

    // ---- XObject ----

    fn invoke(&mut self, ops: &[Object], at: At) -> Result<(), Error> {
        let Some(args) = self.args(b"Do", ops, &[Arg::Name], at) else {
            return Ok(());
        };
        let resource = args
            .first()
            .map(name_of)
            .unwrap_or_else(|| Name::new(Vec::new()));
        // A `Do` left out by name is as one whose `/OC` is off: its resource is not looked up.
        if self.leaving() {
            self.emit_hidden(b"Do", ops, at);
            return Ok(());
        }
        self.names_under(at);
        let key = self.operand_name(&resource);
        let found = match self.lookup(Category::XObject, &key, Dangling::Stops) {
            Ok(found) => found,
            // Under the gs reading an entry gs reads as no value skips `Do`, in every stream
            // kind.
            Err(error) => {
                return self.gone(b"Do", Category::XObject, &resource, error, at.from);
            }
        };
        let Some(value) = found else {
            let text = format!("Do: {}", not_found(Category::XObject, &resource));
            return self.missing("Do", Category::XObject, &resource, text, at.from);
        };
        if value.stream().is_none() {
            let text = "Do: XObject is not a stream";
            // An entry that is a direct integer, in a page content stream under the gs reading, is
            // skipped as gs draws it; the stop variant refuses, as for an entry gs reads as no
            // value.
            let direct_int = value.id().is_none() && matches!(value.object(), Some(Object::Int(_)));
            let omit = Omit::operator(b"Do", "resource_kind").map(|omit| omit.object(value.id()));
            self.omitting(omit, |run| {
                if direct_int && run.memo.doc.gs_reading() && run.page_level() {
                    run.stop_repair(text, at.from);
                } else {
                    run.repair(text, at.from);
                }
            });
            return Ok(());
        }
        // The XObject kind without copying the name: `/Subtype` may be long, and `Do` may
        // repeat.
        let subtype = self.key(&value, b"Subtype")?;
        let kind = match subtype
            .as_ref()
            .map(|found| found.object().and_then(Object::as_name))
        {
            None => XKind::Absent,
            Some(Some(b"Image")) => XKind::Image,
            Some(Some(b"Form")) => XKind::Form,
            Some(_) => XKind::Other,
        };
        // /OC of an XObject: a switched-off one is not executed (§8.11.3.3). The value is not
        // copied: a direct OCMD may carry `/OCGs` of a million references, and `Do` may repeat.
        let holder = value.clone();
        let mut own = 0;
        // The evaluated `/OC` for the form region event: its object and kind.
        let mut evaluated = None;
        if let Some(raw) = holder.dict().and_then(|dict| dict.get(b"OC")) {
            let resolved = self.key(&value, b"OC")?;
            // Null, or a missing object, which is null (§7.3.10), is no `/OC`: drawn, no repair.
            let null = is_null(resolved.as_ref());
            if !null {
                self.memo.feature(Feature::XObjectOc);
            }
            // `/OC` is not a dictionary: gs writes 'Optional content (/OC) did not reference a
            // dictionary object' and draws: a repair (measurement Z1 `do_oc_*`).
            let not_dict = !null
                && resolved
                    .as_ref()
                    .is_some_and(|found| found.stream().is_some() || found.dict().is_none());
            if not_dict {
                // gs `pdfwrite` never stops on it.
                self.mending(b"Do", "resource_kind", |run| {
                    run.lenient_repair(
                        "Do: /OC of the XObject is not a dictionary (§8.11.3.3): drawn",
                        at.from,
                    );
                });
            } else {
                let layers = &self.it.layers;
                let place = OcPlace::Object(value.holder());
                let seen = self
                    .memo
                    .visible(layers, raw, resolved.as_ref(), place, self.layers)?;
                if !seen.visible {
                    self.emit_hidden(b"Do", ops, at);
                    return Ok(());
                }
                own = seen.set;
                if self.form_events {
                    evaluated = OcValue::of(raw, resolved.as_ref(), seen.kind)
                        .map(|oc| (oc.object, oc.membership));
                }
            }
        }
        // The XObject's own `/OC` holds its frame or its image's paint.
        let outer = std::mem::replace(&mut self.xobject_oc, own);
        self.relayer()?;
        let done = self.xobject_kind(value, holder, subtype, kind, evaluated, ops, at);
        self.xobject_oc = outer;
        self.relayer()?;
        done
    }

    /// The `Do` of the XObject `value` of `kind` past its `/OC`.
    #[allow(clippy::too_many_arguments)]
    fn xobject_kind(
        &mut self,
        value: Value,
        holder: Value,
        subtype: Option<Value>,
        kind: XKind,
        oc: Option<(Option<ObjId>, bool)>,
        ops: &[Object],
        at: At,
    ) -> Result<(), Error> {
        // gs draws as the engine does when the stream has `/BBox` and neither `/Width` nor
        // `/Height`, in every stream kind; a stream with image keys or without `/BBox` is
        // drawn otherwise by gs and stays a refusal. gs stops on it under `-dPDFSTOPONERROR`.
        //
        //
        let form_like = holder.dict().is_some_and(|dict| {
            dict.get(b"BBox").is_some()
                && dict.get(b"Width").is_none()
                && dict.get(b"Height").is_none()
        });
        match kind {
            XKind::Image => self.image_xobject(value, ops, at),
            XKind::Form => self.form(value, oc, ops, at),
            XKind::Absent => {
                let text = "XObject without /Subtype: executed as a form";
                self.mending(b"Do", "resource_kind", |run| {
                    if form_like {
                        run.stop_repair(text, at.from);
                    } else {
                        run.repair(text, at.from);
                    }
                });
                self.form(value, oc, ops, at)
            }
            XKind::Other => {
                let dict = holder.dict();
                let has = |key: &[u8]| dict.is_some_and(|dict| dict.get(key).is_some());
                let (bbox, width, height) = (has(b"BBox"), has(b"Width"), has(b"Height"));
                let name = subtype
                    .as_ref()
                    .and_then(|found| found.object())
                    .and_then(Object::as_name)
                    .map(quoted);
                if name.is_some() && !bbox && width && height && self.it.gs_reading {
                    // A cut in a text object draws nothing, as at a form `Do`.
                    //
                    //
                    //
                    self.mending(b"Do", "resource_kind", |run| {
                        run.stop_repair(
                            "XObject of unknown /Subtype with /Width and /Height: drawn as an image",
                            at.from,
                        );
                    });
                    if self.cutting {
                        return Ok(());
                    }
                    return self.image_xobject(value, ops, at);
                }
                if let Some(name) = name.filter(|_| !bbox && !width && !height) {
                    // The `Do` is left out, as below.
                    //
                    //
                    let omit =
                        Omit::operator(b"Do", "resource_kind").map(|omit| omit.object(value.id()));
                    self.omitting(omit, |run| {
                        run.stop_repair(
                            format!(
                                "XObject of /Subtype /{name} without /BBox, /Width and /Height: \
                                 not drawn"
                            ),
                            at.from,
                        );
                    });
                    return Ok(());
                }
                let text = "XObject of unknown /Subtype: skipped";
                let omit =
                    Omit::operator(b"Do", "resource_kind").map(|omit| omit.object(value.id()));
                self.omitting(omit, |run| {
                    if form_like {
                        run.stop_repair(text, at.from);
                    } else {
                        run.repair(text, at.from);
                    }
                });
                Ok(())
            }
        }
    }

    /// The event of an operator that did not execute a region: `visible: false`.
    fn emit_hidden(&mut self, name: &[u8], ops: &[Object], at: At) {
        let hidden = self.hidden;
        self.hidden += 1;
        self.emit(name, ops, at);
        self.hidden = hidden;
    }

    /// A form whose external file gives no data is not drawn, with
    /// `pdf.external_file`; the stop variant refuses.
    fn external_form(&mut self, text: String, object: Option<ObjId>, at: At) {
        let text = format!("Do: form: external stream file {text}: not drawn");
        let omit = Omit::whole(Painted::Form, "external_file")
            .bounds(Bounds::None)
            .object(object);
        self.omitting(Some(omit), |run| {
            if run.it.gs_stop {
                run.repair(format!("{text}{}", ifpdf_model::GS_STOP), at.from);
            } else {
                run.note(EXTERNAL_FILE, text, at.from);
            }
        });
    }

    /// `oc`: the object and the membership kind of the form's `/OC` the run evaluated.
    ///
    fn form(
        &mut self,
        value: Value,
        oc: Option<(Option<ObjId>, bool)>,
        ops: &[Object],
        at: At,
    ) -> Result<(), Error> {
        let Some(id) = value.id() else {
            let omit = Omit::whole(Painted::Form, "form").bounds(Bounds::None);
            self.omitting(Some(omit), |run| {
                run.repair("form without an object number", at.from);
            });
            return Ok(());
        };
        // An external file that gives no data skips the form with `pdf.external_file`, in every
        // reading; the stop variant refuses. A file over what the run left of its decode budget
        // gives no data either: that check follows a failed decode only, as a form the run decoded
        // already is answered from the cache and reads and charges nothing.
        //
        //
        if let Some(Err(text)) = value
            .dict()
            .and_then(|dict| self.memo.doc.external_file(dict, usize::MAX))
        {
            self.external_form(text, value.id(), at);
            return Ok(());
        }
        let info = match self.form_info(&value)? {
            Ok(info) => info,
            Err(refusal) => {
                let omit = Omit::whole(Painted::Form, "form")
                    .bounds(Bounds::None)
                    .object(Some(id));
                self.omitting(Some(omit), |run| {
                    run.repair(format!("Do: {refusal}: form skipped"), at.from);
                });
                return Ok(());
            }
        };
        // The record of this form left out (bounds: `/BBox` through `/Matrix` and
        // `ctm.exact`).
        let omit = |reason: &'static str| {
            Some(
                Omit::whole(Painted::Form, reason)
                    .bounds(Bounds::Form {
                        bbox: info.bbox,
                        matrix: info.matrix,
                    })
                    .object(Some(id)),
            )
        };
        // In every stream kind.
        if let Some((key, first, end)) = info.chain {
            let what = format!("a form's /{}", quoted(key));
            let text = chain_text(&what, first, end);
            self.chain_note(text, at.from);
        }
        if info.bbox.right - info.bbox.left == 0.0 || info.bbox.top - info.bbox.bottom == 0.0 {
            let text = "form with a BBox of zero width or height is not drawn (class A)";
            self.content(text, at.from);
            // The empty result is the right one: a note, no omission. Nothing is painted, so the
            // repairs that wait at this `Do` stay without a record.
            if self.takes_repairs
                && let Some(omit) = omit("form_empty")
            {
                let (stream, offset) = self.place_at(at.from);
                let mark = repairs::Mark {
                    reason: omit.reason,
                    clause: Some("ISO 32000-2 8.10.2"),
                    code: "pdf.content",
                    text: Arc::from(text),
                    stream,
                    offset,
                    own: false,
                };
                self.repaired(&omit, None, at.from, &mark);
            }
            self.emit(b"Do", ops, at);
            return Ok(());
        }
        if self.active(id) {
            // K3: drawn when every frame of the object was entered by a form `Do`, also through
            // other forms (a measured gs repair kind is drawn as gs); a mask group, an
            // annotation appearance or a pattern among them is not measured and stays a
            // refusal.
            let form = self
                .frames
                .iter()
                .filter(|frame| frame.object == Some(id))
                .all(|frame| frame.level == Level::Form);
            self.omitting(omit("form_loop"), |run| {
                if form {
                    // gs stops on it under `-dPDFSTOPONERROR`.
                    run.stop_repair("form loop: repeated Do skipped", at.from);
                } else {
                    run.repair("form loop: repeated Do skipped", at.from);
                }
            });
            return Ok(());
        }
        let (mut group, name) = self.form_group(id, &value, GroupSite::Do)?;
        match &name {
            Some(GroupName::Note(note)) => self.nested_note("Do: form group", note, at.from),
            // gs does not paint the form and stops on it under `-dPDFSTOPONERROR`.
            //
            Some(GroupName::Unfound(name)) => {
                self.omitting(omit("group"), |run| {
                    run.stop_repair(
                        format!(
                            "Do: form group /CS /{} is neither a colour space nor a /ColorSpace \
                             resource of the calling stream: the form is not drawn",
                            quoted(name.as_bytes())
                        ),
                        at.from,
                    );
                });
                return Ok(());
            }
            None => {}
        }
        // A transparency group in a `d1` glyph: the glyph's description determines its shape
        // only (ISO 32000-2 9.6.4), so the form runs as a form without `/Group` (no group, no
        // state reset), as the arm below; gs draws nothing of such a glyph (measure `p4`,
        // `t3_d1_grp*`): the drawn form carries [`GROUP_IN_D1`].
        let d1_group = group.as_ref().is_some_and(|group| group.transparency)
            && self.frame().is_some_and(|frame| frame.mode.d1);
        if d1_group {
            group = None;
        }
        if let Some(group) = &mut group {
            self.group_select(group, false, at.from)?;
        }
        if let Some(group) = &group
            && group.transparency
        {
            self.group_features(group, false);
            if self.visible() {
                self.memo.feature(Feature::FormGroup);
                // Another group is painted as its content without it: an equal picture (ISO
                // 32000-2, 11.4.4, NOTE 5), so its transparency composes the page, not the group.
                if group.isolated || group.knockout {
                    self.composes();
                }
            }
        }
        // A `/Group` whose `/S` is not `/Transparency` defines no group (ISO 32000-2 Table 94: "The
        // only group subtype defined is Transparency"): the form runs as a form without `/Group`,
        // no group and no state reset. gs draws a single object of such a form as without `/Group`
        // (`pd_gr_ca`), but composites overlapping objects as a group (`table_p3_4`,
        // `form.group.foo_ca`: the overlap at 0.5 where the state kept gives 0.75): the drawn form
        // carries [`GROUP_NOT_TRANSPARENCY`].
        let other_group = group.as_ref().is_some_and(|group| !group.transparency);
        let group = group.filter(|group| group.transparency);
        let (context, inherited, void) = self.mending(b"Do", "resource_kind", |run| {
            run.resources_for(Owner::Object(id), &value, at.from)
        })?;
        // What the run has left right before the decode: the group above may have charged it
        // with a `/CS` profile or lookup table.
        let left = self
            .memo
            .limits
            .decoded
            .saturating_sub(self.memo.spent.decoded);
        let decoded = if self.it.gs_reading {
            self.memo.decode_content(&value)
        } else {
            self.memo.decode(&value).map(|bytes| (bytes, None))
        };
        let bytes = match decoded {
            Ok((bytes, kind)) => {
                // The note at the `Do`; a cut there draws nothing of the form.
                if let Some(kind) = kind {
                    let part = Omit::part(Painted::Form, "stream_data")
                        .bounds(Bounds::Form {
                            bbox: info.bbox,
                            matrix: info.matrix,
                        })
                        .object(Some(id));
                    self.decode_note(kind, part, at.from);
                    if self.cutting {
                        return Ok(());
                    }
                }
                self.ended_early(&value, None, at.from);
                bytes
            }
            Err(error) => {
                // A Limit from decoding an external form skips it as a file over the remainder
                // does.
                match value
                    .dict()
                    .and_then(|dict| self.memo.doc.external_file(dict, left))
                {
                    Some(Err(text)) => {
                        self.external_form(text, value.id(), at);
                        return Ok(());
                    }
                    Some(Ok(path)) if error.kind == ErrorKind::Limit => {
                        self.external_form(
                            format!("{}: {}", path.display(), error.message),
                            value.id(),
                            at,
                        );
                        return Ok(());
                    }
                    _ => {}
                }
                if self.it.gs_reading
                    && error.kind == ErrorKind::Unsupported
                    && let Some(name) = self.undrawn_filter(&value)?
                {
                    // gs stops on it under `-dPDFSTOPONERROR`.
                    self.omitting(omit("form"), |run| {
                        run.stop_repair(
                            format!("Do: form with filter /{name}: the form is not drawn"),
                            at.from,
                        );
                    });
                    return Ok(());
                }
                return Err(error);
            }
        };
        let drawn = Omit::part(Painted::Form, "")
            .bounds(Bounds::Form {
                bbox: info.bbox,
                matrix: info.matrix,
            })
            .object(Some(id));
        self.direct_repairs(&drawn, at.from);
        self.emit(b"Do", ops, at);
        if other_group && self.visible() {
            // Once per form and page: the per-page set of `pdf.by_standard` texts, the form named.
            let text = format!("{GROUP_NOT_TRANSPARENCY}: form {} {}", id.num, id.r#gen);
            self.chain_note(text, at.from);
        }
        if d1_group && self.visible() {
            let text = format!("{GROUP_IN_D1}: form {} {}", id.num, id.r#gen);
            self.chain_note(text, at.from);
        }
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        let matrix = Matrix::read(info.matrix, info.matrix_gs).then(&frame.state.ctm);
        let mut state = frame.state.clone();
        state.ctm = matrix;
        state.base = matrix;
        let caller = Box::new(Caller {
            alpha: state.alpha,
            blend: state.blend.clone(),
            soft_mask: state.soft_mask.clone(),
            overprint: state.overprint,
        });
        // §11.6.6: inside a transparency group `ca`, `CA` are 1, the mode is Normal, there is no
        // mask; `AIS` is as the caller's.
        if group.as_ref().is_some_and(|group| group.transparency) {
            state.alpha.fill = 1.0;
            state.alpha.stroke = 1.0;
            state.blend = normal_blend();
            state.soft_mask = None;
            state.mask_no_g = false;
            unmark(&mut state.repairs, group_resets);
        }
        let mode = frame.mode;
        if info.beyond {
            self.gs_limit_number("/BBox or /Matrix of the form", at.from);
        }
        let mut key = self.key_for(Level::Form, id, 0, inherited.map(|_| context));
        if let Some(key) = key.as_mut() {
            key.inherited = self.inherit_key(context, inherited);
        }
        self.bbox_clip(&mut state, &info.bbox_gs, matrix);
        // The form region event: the form's own `/OC`, read again from its dictionary without
        // a copy.
        let holder = self.form_events.then(|| value.clone());
        let raw = holder
            .as_ref()
            .and_then(|holder| holder.dict())
            .and_then(|dict| dict.get(b"OC"));
        let own: Vec<OcValue<'_>> = match (oc, raw) {
            (Some((object, membership)), Some(raw)) => vec![OcValue {
                object,
                raw,
                membership,
            }],
            _ => Vec::new(),
        };
        let mut new = NewFrame {
            scope: ScopeData::Form {
                form: value,
                matrix,
                bbox: info.bbox,
                group,
                caller,
            },
            level: Level::Form,
            content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
            context,
            inherited,
            void,
            state,
            mode,
            object: Some(id),
            key,
        };
        let repeat = if self.form_events {
            self.ask_inherited(&mut new);
            self.repeat_of(new.key.as_ref())
        } else {
            None
        };
        if let Some(number) = repeat {
            // Skipped as a repeat: the event in place of `enter` and `leave`.
            self.sink.form_region(&FormRegion {
                scope: &new.scope.view(),
                number,
                skipped: true,
                visible: self.visible(),
                oc: &own,
            });
        }
        let entered = self.enter(new)?;
        if entered && self.form_events {
            self.form_entered(&own);
        }
        self.segments()?;
        Ok(())
    }

    /// The form group `id` read at `site`: `/Group` and its `/CS` are parsed once per run and
    /// site, and place of a `/CS` resource found by name; the group features are set by the
    /// first parse.
    fn form_group(
        &mut self,
        id: ObjId,
        value: &Value,
        site: GroupSite,
    ) -> Result<GroupRead, Error> {
        // `Force::opaque`: `/Group` of a form is not announced, the form is a plain form.
        if self.force.opaque {
            return Ok((None, None));
        }
        let nested = self.group_nested(value, site)?;
        let key = (id, site, nested.as_ref().and_then(Nested::place));
        if let Some(found) = self.cache.groups.get(&key) {
            return Ok(found.clone());
        }
        let read = match self.key(value, b"Group")? {
            Some(group) => self.group(&group, nested)?,
            None => (None, None),
        };
        self.memo.retain(3 * ENTRY, Some(id))?;
        self.cache.groups.insert(key, read.clone());
        Ok(read)
    }

    /// The repeat-skip key (decision 9) by the state of the top frame.
    pub(crate) fn key_for(
        &self,
        level: Level,
        object: ObjId,
        code: u32,
        inherited: Option<usize>,
    ) -> Option<ScopeKey> {
        let frame = self.frame()?;
        self.key_with(level, object, code, inherited, &frame.state)
    }

    /// The repeat-skip key (decision 9) by the state `state`: for a pattern cell it is its
    /// start; the mode and the visibility are the top frame's.
    pub(crate) fn key_with(
        &self,
        level: Level,
        object: ObjId,
        code: u32,
        inherited: Option<usize>,
        state: &GState<'d>,
    ) -> Option<ScopeKey> {
        if !self.skip_repeats {
            return None;
        }
        let frame = self.frame()?;
        let mut key = ScopeKey::of(
            level,
            object,
            code,
            inherited,
            self.visible(),
            frame.mode,
            state,
        );
        key.census = self.census_key(state);
        Some(key)
    }

    fn image_info(&mut self, value: &Value) -> Result<Result<Arc<Image>, ImageRefusal>, Error> {
        let id = value.id().unwrap_or_else(|| value.holder());
        let nested = self.image_nested(value)?;
        let key = (id, nested.as_ref().and_then(Nested::place));
        // Only the growth over a replaced entry is retained.
        let mut replaced = 0;
        if let Some((found, names)) = self.cache.images.get(&key).cloned() {
            if self.holds(&names)? {
                return Ok(found);
            }
            replaced = 4 * ENTRY + names_weight(&names);
        }
        let mut names = Vec::new();
        let found = self
            .image_uncached(value, nested, &mut names)?
            .map(Arc::new);
        self.memo.retain(
            (4 * ENTRY + names_weight(&names)).saturating_sub(replaced),
            Some(id),
        )?;
        self.cache.images.insert(key, (found.clone(), names.into()));
        Ok(found)
    }

    //
    fn image_nested(&mut self, value: &Value) -> Result<Option<Nested>, Error> {
        if !self.it.gs_reading {
            return Ok(None);
        }
        let space = match self.held(value, b"ColorSpace")? {
            Some(space) => Some(space),
            None => self.held(value, b"CS")?,
        };
        match space {
            Some(space) => self.nested_name(&space, NameLookup::Frame),
            None => Ok(None),
        }
    }

    pub(crate) fn image_uncached(
        &mut self,
        value: &Value,
        nested: Option<Nested>,
        names: &mut Vec<(Name, Option<Place>)>,
    ) -> Result<Result<Image, ImageRefusal>, Error> {
        let mut short = Short::default();
        let width = self.image_key(value, b"Width", "W", &mut short)?;
        let height = self.image_key(value, b"Height", "H", &mut short)?;
        let number_of =
            |found: &Option<Value>| found.as_ref().and_then(|f| f.object().and_then(number));
        if number_of(&width).is_none() || number_of(&height).is_none() {
            return Ok(Err(ImageRefusal::Other(
                "image has no /Width or /Height".into(),
            )));
        }
        let image_mask = self
            .image_key(value, b"ImageMask", "IM", &mut short)?
            .is_some_and(|found| matches!(found.object(), Some(Object::Bool(true))));
        let bits = self.image_key(value, b"BitsPerComponent", "BPC", &mut short)?;
        let space_key = self.image_key(value, b"ColorSpace", "CS", &mut short)?;
        let decode = self.image_key(value, b"Decode", "D", &mut short)?;
        let interpolate = self.image_key(value, b"Interpolate", "I", &mut short)?;
        let intent = self.held(value, b"Intent")?;
        let mask = self.held(value, b"Mask")?;
        let (filters, filter_features) = self.filters(value)?;
        let jpx = filters
            .last()
            .is_some_and(|name| name.as_bytes() == b"JPXDecode");
        // E8, E9: an `ImageMask` with `/ColorSpace` is a mask at BPC 1 without `/Mask`, otherwise
        // an ordinary image; gs gives a message in both cases.
        let bpc_one = bits
            .as_ref()
            .is_none_or(|found| found.object().and_then(number) == Some(1.0));
        let both = image_mask && space_key.is_some();
        let stencil = image_mask && (!both || (bpc_one && mask.is_none()));
        let mut reading = None;
        // An abbreviation is its device family, a held name its resource.
        let nested_note = nested
            .as_ref()
            .and_then(|nested| NestedNote::of("/ColorSpace", nested))
            .filter(|_| space_key.is_some() && !stencil)
            .map(|note| note.dict("Do: image"));
        let device_space = match &nested {
            Some(Nested::Device(_, device)) => Some(Arc::new(device.clone())),
            _ => None,
        };
        // With the member lookup; a name written here was looked up already.
        let (space_key, lookup) = match (space_key, nested) {
            (Some(_), Some(Nested::Resource(_, found, _))) => (Some(found), self.it.gs_reading),
            (space_key, _) => {
                let name = space_key
                    .as_ref()
                    .is_some_and(|found| matches!(found.object(), Some(Object::Name(_))));
                (space_key, self.it.gs_reading && !name)
            }
        };
        let space = match &space_key {
            Some(_) if !stencil && device_space.is_some() => device_space,
            Some(found) if !stencil => match self.space_into(found.clone(), lookup, names)? {
                // gs does not draw an image in the inner Separation of a Separation
                // alternate.
                Ok((_, Some(read))) if read.inner => {
                    return Ok(Err(ImageRefusal::Space(ALTERNATE_SEPARATION_IMAGE.into())));
                }
                Ok((space, read)) => {
                    reading = read;
                    Some(space)
                }
                Err(refusal) => return Ok(Err(ImageRefusal::Space(refusal))),
            },
            _ => None,
        };
        let components = if stencil {
            Some(1)
        } else {
            space.as_ref().map(|space| space.components())
        };
        let decode_items = match &decode {
            Some(found) => Some(self.number_items(found)?),
            None => None,
        };
        let key_items = match &mask {
            Some(found) if matches!(found.object(), Some(Object::Array(_))) => {
                Some(self.number_items(found)?)
            }
            _ => None,
        };
        let keys = DictKeys {
            width: width.as_ref().and_then(Value::object),
            height: height.as_ref().and_then(Value::object),
            bits: bits.as_ref().and_then(Value::object),
            decode: decode_items,
            key: key_items,
            intent: intent.as_ref().and_then(Value::object),
            interpolate: interpolate.as_ref().and_then(Value::object),
            abbreviated: short.alone,
            beside: short.beside,
        };
        let mut checked = check_dict(
            &keys,
            &Shape {
                stencil,
                components,
                jpx,
            },
        );
        if both {
            checked.notes.push(image_mask_space(self.it.gs_stop));
        }
        checked.notes.extend(nested_note);
        if let Some(reading) = reading {
            checked.notes.extend(reading.notes.iter().cloned());
            let named = reading.named.iter();
            checked
                .notes
                .extend(named.map(|note| named_note("Do: image", note)));
        }
        if !stencil && space.is_none() && !jpx {
            // gs draws the page without the image, in every stream kind, also under
            // `-dPDFSTOPONERROR`.
            checked.notes.push(DictNote {
                omit: Some(("image_dict", true, None)),
                kind: NoteKind::DrawnRepair,
                text: "image XObject without /ColorSpace: not drawn".into(),
            });
            checked.skip = Skip::All;
        }
        // `Force::opaque`: `/SMask` and `/SMaskInData` are not read.
        let smask = if self.force.opaque {
            None
        } else {
            self.held(value, b"SMask")?
        };
        // By reference too, as the reader of the mask resolves it (`ifpdf_image::smask`): a damaged
        // value of this optional key is none and must not fail the page.
        let soft_interpolate = match smask.as_ref().filter(|smask| smask.stream().is_some()) {
            Some(smask) => unless_broken(self.key(smask, b"Interpolate"))?
                .is_some_and(|found| matches!(found.object(), Some(Object::Bool(true)))),
            None => false,
        };
        let masks = Masks {
            stencil,
            color_key: matches!(
                mask.as_ref().and_then(Value::object),
                Some(Object::Array(_))
            ),
            explicit: mask.as_ref().is_some_and(|mask| mask.stream().is_some()),
            // `/SMaskInData` has a meaning for a JPX image only (ISO 32000-2, Table 87).
            soft: smask.is_some()
                || (!self.force.opaque
                    && jpx
                    && self
                        .int_key(value, b"SMaskInData")?
                        .is_some_and(|flag| flag != 0)),
            soft_interpolate,
        };
        let interpolate = interpolate
            .as_ref()
            .is_some_and(|found| matches!(found.object(), Some(Object::Bool(true))));
        Ok(Ok(Image {
            shared_space: true,
            written_space: false,
            dict: Src::Value(value.clone()),
            space,
            width: checked.width,
            height: checked.height,
            bits: checked.bits,
            masks,
            filters,
            filter_features,
            decode: decode.is_some(),
            interpolate,
            data: None,
            inline_bytes: None,
            notes: checked.notes.into(),
            skip: checked.skip,
            short_table: false,
            default_in_mask: false,
            default_rgb: None,
            default_cmyk: None,
            gray_default_space: None,
            declared_device: None,
            past_ei: false,
            short_data: false,
        }))
    }

    /// An image dictionary key; none gives the abbreviation of the inline one (E13: gs accepts it
    /// with a message). Beside one of another value the full name is taken, by the standard (ISO
    /// 32000-2 8.9.7), where gs takes the abbreviation. The comparison goes through the values at all
    /// levels and through the bytes of strings: the value of the short key is measured for its price,
    /// a walk no longer than the comparison.
    fn image_key(
        &mut self,
        value: &Value,
        long: &[u8],
        short: &'static str,
        read: &mut Short,
    ) -> Result<Option<Value>, Error> {
        let full = self.held(value, long)?;
        let found = self.held(value, short.as_bytes())?;
        let Some(full) = full else {
            if found.is_some() {
                read.alone.push(short);
            }
            return Ok(found);
        };
        if let Some(found) = found {
            if let Some(object) = found.object() {
                let (items, bytes) = measure(object);
                self.memo
                    .again(&found, items.saturating_add(bytes / 64), FREE)?;
            }
            if found.object().is_none() || found.object() != full.object() {
                let long = String::from_utf8_lossy(long);
                read.beside.push(format!("/{long} beside /{short}"));
            }
        }
        Ok(Some(full))
    }

    /// The array numbers by elements (`None` means not a number); a non-array is one `None`.
    fn number_items(&mut self, found: &Value) -> Result<Vec<Option<f64>>, Error> {
        let Some(Object::Array(items)) = found.object() else {
            return Ok(vec![None]);
        };
        self.memo.again(found, items.len(), FREE)?;
        let mut out = Vec::with_capacity(items.len().min(64));
        for index in 0..items.len() {
            let item = match found.item(index) {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            out.push(item.and_then(|item| item.object().and_then(number)));
        }
        // The copy of the numbers is in the run's memory estimate, as the filter list.
        self.memo.objects += 8 * out.len();
        Ok(out)
    }

    /// `/Alternates` (§8.9.5.4, E10): an entry with `/DefaultForPrinting true` replaces the image,
    /// the others do not apply. The choice is one per image object per run; the array walk is
    /// charged to the element work (`Spent::items`) one per element, so a long array runs into
    /// `Limits::items`, and repeated `Do` do not walk it.
    ///
    fn alternate(&mut self, value: &Value) -> Result<Option<Value>, Error> {
        let id = value.id().unwrap_or_else(|| value.holder());
        if let Some(found) = self.cache.alternates.get(&id) {
            return Ok(found.clone());
        }
        let found = self.alternate_uncached(value, id)?;
        self.memo.retain(2 * ENTRY, Some(id))?;
        self.cache.alternates.insert(id, found.clone());
        Ok(found)
    }

    fn alternate_uncached(&mut self, value: &Value, id: ObjId) -> Result<Option<Value>, Error> {
        let Some(list) = self.key(value, b"Alternates")? else {
            return Ok(None);
        };
        let Some(Object::Array(items)) = list.object() else {
            return Ok(None);
        };
        let count = items.len();
        self.memo.charge(count, Some(id))?;
        for index in 0..count {
            let Some(child) = list.item(index) else {
                continue;
            };
            let Some(entry) = resolve(&mut self.memo, child)? else {
                continue;
            };
            let printing = self
                .key(&entry, b"DefaultForPrinting")?
                .is_some_and(|found| matches!(found.object(), Some(Object::Bool(true))));
            if printing
                && let Some(image) = self.key(&entry, b"Image")?
                && image.stream().is_some()
            {
                return Ok(Some(image));
            }
        }
        Ok(None)
    }

    /// The `/Filter` names in order.
    /// The image filters. A `/Filter` by reference is one list per object per run, not a copy per
    /// image; a direct one belongs to one image, which is parsed once.
    ///
    ///
    /// The census features by filter are computed here too, once per list: a walk of a shared
    /// `/Filter` at every `Do` would cost its length per operator outside `Spent`.
    ///
    ///
    /// For a stream whose `/F` is a file specification the names are `/FFilter`, which apply
    /// to the external file's data (ISO 32000-2, 7.3.8.2, Table 5).
    fn filters(&mut self, value: &Value) -> Result<Filters, Error> {
        let key: &[u8] = match value.dict() {
            Some(dict) if self.memo.doc.external_file(dict, usize::MAX).is_some() => b"FFilter",
            _ => b"Filter",
        };
        let shared = match value.dict().and_then(|dict| dict.get(key)) {
            Some(Object::Ref(id)) => Some(*id),
            _ => None,
        };
        if let Some(id) = shared
            && let Some(found) = self.cache.filters.get(&id)
        {
            return Ok(found.clone());
        }
        let Some(found) = self.key(value, key)? else {
            return Ok((Arc::from(Vec::new()), Arc::from(Vec::new())));
        };
        let list: Arc<[Name]> = match found.object() {
            Some(Object::Name(name)) => Arc::from(vec![name.clone()]),
            Some(Object::Array(items)) => {
                let mut out = Vec::new();
                for index in 0..items.len() {
                    if let Some(child) = found.item(index)
                        && let Some(item) = resolve(&mut self.memo, child)?
                        && let Some(Object::Name(name)) = item.object()
                    {
                        out.push(name.clone());
                    }
                }
                out.into()
            }
            _ => Arc::from(Vec::new()),
        };
        let features = filter_features(&list);
        // The copy of the names and the features are in the run's memory estimate: for a shared
        // object, one; for a direct one, per image, which is parsed once.
        self.memo.objects += 2 * crate::memo::ENTRY + 16 * list.len();
        let filters = (list, features);
        if let Some(id) = shared {
            self.cache.filters.insert(id, filters.clone());
        }
        Ok(filters)
    }

    fn image_xobject(&mut self, value: Value, ops: &[Object], at: At) -> Result<(), Error> {
        let value = self.alternate(&value)?.unwrap_or(value);
        // An external file that gives no data skips the image with `pdf.external_file`, in every
        // reading; gs reads no external file and never stops on it. Checked against the file size
        // limit only: the image chain reads the file within the page's image work and charges it
        // there.
        if let Some(Err(text)) = value
            .dict()
            .and_then(|dict| self.memo.doc.external_file(dict, usize::MAX))
        {
            let text = format!("Do: image: external stream file {text}: not drawn");
            let omit = Omit::whole(Painted::Image, "external_file").object(value.id());
            self.omitting(Some(omit), |run| run.note(EXTERNAL_FILE, text, at.from));
            return Ok(());
        }
        // The first chained key gs reads otherwise.
        let undrawn = self.chained(
            &value,
            &[b"Width", b"Height", b"BitsPerComponent", b"ColorSpace"],
        );
        let text = match undrawn {
            Some(_) => chain_note(undrawn, "an image's"),
            None => self
                .chained(&value, &[b"Decode", b"Mask", b"SMask"])
                .filter(|(key, _, end)| {
                    *key != b"Mask"
                        || self
                            .memo
                            .doc
                            .value(*end)
                            .ok()
                            .flatten()
                            .is_some_and(|end| matches!(end.object(), Some(Object::Array(_))))
                })
                .and_then(|(key, first, end)| chain_note(Some((key, first, end)), "an image's")),
        };
        if let Some(text) = text {
            self.chain_note(text, at.from);
        }
        // The image's record, by the refusal.
        let omit =
            |reason: &'static str| Some(Omit::whole(Painted::Image, reason).object(value.id()));
        let image = match self.image_info(&value)? {
            Ok(image) => image,
            Err(ImageRefusal::Space(refusal)) if above_size(&refusal) => {
                // Not drawn, never a stop.
                self.omitting(omit("colour"), |run| {
                    run.note(
                        crate::BY_STANDARD,
                        format!("Do: image: colour space: {refusal}: not drawn"),
                        at.from,
                    );
                });
                return Ok(());
            }
            Err(ImageRefusal::Space(refusal)) if !kept(&refusal) => {
                // gs draws the page without an image whose colour space does not parse, also
                // under `-dPDFSTOPONERROR`.
                //
                self.omitting(omit("colour"), |run| {
                    run.drawn_repair(format!("Do: image: {refusal}"), at.from);
                });
                return Ok(());
            }
            Err(ImageRefusal::Space(refusal)) => {
                self.omitting(omit("colour"), |run| {
                    run.repair(format!("Do: image: {refusal}"), at.from);
                });
                return Ok(());
            }
            Err(ImageRefusal::Other(refusal)) => {
                self.omitting(omit("image_dict"), |run| {
                    run.repair(format!("Do: image: {refusal}"), at.from);
                });
                return Ok(());
            }
        };
        self.draw_image(&image, at)?;
        self.emit(b"Do", ops, at);
        Ok(())
    }

    /// The note of an image dictionary or of a space reading, by its kind.
    pub(crate) fn dict_note(&mut self, note: &DictNote, at: usize) {
        match note.kind {
            NoteKind::Repair => self.repair(note.text.clone(), at),
            NoteKind::DrawnRepair => self.drawn_repair(note.text.clone(), at),
            NoteKind::StopRepair => self.stop_repair(note.text.clone(), at),
            NoteKind::Content => self.content(note.text.clone(), at),
            NoteKind::Reading => self.reading(note.text.clone(), at),
            NoteKind::Standard => self.note(crate::BY_STANDARD, note.text.clone(), at),
        }
    }

    /// The drawing of an image: the space is registered only in a visible one.
    fn draw_image(&mut self, image: &Image, at: At) -> Result<(), Error> {
        // The first note that leaves the image out whole births its record; an own
        // mask dropped births one in part only while the image is drawn.
        let kind = if image.inline() {
            Painted::InlineImage
        } else {
            Painted::Image
        };
        let object = match &image.dict {
            Src::Value(value) => value.id(),
            Src::Inline(_) => None,
        };
        let operator: &[u8] = if image.inline() { b"BI" } else { b"Do" };
        let drawn = image.skip == Skip::No;
        let mut born = false;
        for note in image.notes.iter() {
            let omit = match note.omit {
                Some((reason, true, rule)) if !born => {
                    born = true;
                    let omit = Omit::whole(kind, reason).object(object);
                    Some(match rule {
                        Some([xobject, inline]) => {
                            omit.clause(if image.inline() { inline } else { xobject })
                        }
                        None => omit,
                    })
                }
                Some((reason, false, _)) if drawn => Some(Omit::part(kind, reason).object(object)),
                _ => None,
            };
            let mended = matches!(
                note.kind,
                NoteKind::Repair | NoteKind::DrawnRepair | NoteKind::StopRepair | NoteKind::Content
            );
            if omit.is_none() && mended {
                self.mending(operator, "image_dict", |run| run.dict_note(note, at.from));
            } else {
                self.omitting(omit, |run| run.dict_note(note, at.from));
            }
        }
        if image.skip == Skip::All {
            return Ok(());
        }
        // In a `d1` glyph (§9.6.4) and in a cell of an uncoloured tiling pattern, and in the
        // streams they invoke (the mode is inherited), "unless painting an image mask, all
        // image painting operators shall be ignored" (ISO 32000-2 §8.6.8). gs draws the image
        // of a `d1` glyph (the table cell `img.where.glyph_d1_image`).
        if let Some(mode) = self.frame().map(|frame| frame.mode)
            && (mode.d1 || mode.uncolored)
            && !image.masks.stencil
        {
            let site = if image.inline() { "BI" } else { "Do: image" };
            let place = if mode.d1 {
                "a d1 glyph (ISO 32000-2 §8.6.8, §9.6.4)"
            } else {
                "a cell of an uncoloured pattern (ISO 32000-2 §8.6.8)"
            };
            let clause = if mode.d1 {
                "ISO 32000-2 9.6.4"
            } else {
                "ISO 32000-2 8.6.8"
            };
            let omit = Omit::whole(kind, "place").object(object).clause(clause);
            self.omitting(Some(omit), |run| {
                run.content(
                    format!(
                        "{site}: an image that is not an image mask in {place}: ignored, not drawn"
                    ),
                    at.from,
                );
            });
            return Ok(());
        }
        // ISO 32000-2 §8.6.5.6: the Device space of an image (itself, the base of Indexed, the
        // alternate) is the `/Default*` of the stream where `Do` or `BI` is; a JPX without
        // `/ColorSpace`: the render takes the replacement by `colr` 18 (`/DefaultRGB`, measurement
        // Sh0.6) and 12 (`/DefaultCMYK`), the count of the divergence from gs is an upper bound.
        //
        let owned;
        let mut differs = false;
        let image = if image.masks.stencil {
            differs = self
                .frame()
                .is_some_and(|frame| frame.state.fill.gs_differs);
            image
        } else if let Some(space) = &image.space {
            let selected = self.select_image(space, image.shared_space, at.from)?;
            differs = selected.differs;
            if Arc::ptr_eq(&selected.space, space) {
                image
            } else {
                let mut changed = image.clone();
                changed.space = Some(selected.space);
                changed.default_in_mask = selected.default_in_mask;
                changed.declared_device = matches!(
                    **space,
                    ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
                )
                .then(|| (**space).clone());
                owned = changed;
                &owned
            }
        } else if image.filter_features.contains(&Feature::ImageJpx) {
            // DeviceRGB takes `/DefaultRGB`, `colr` 12 `/DefaultCMYK`; `colr` 17 and 16 gs does
            // not replace. The DeviceGray of 1 channel without a supported `colr` box takes
            // `/DefaultGray` (ISO 32000-2 §7.4.9, §8.6.5.6). Which `colr` it is, the render knows:
            // it also remembers the applied `/DefaultCMYK` and `/DefaultGray` for the note. gs
            // draws no such gray image, so its `/DefaultGray` chain adds no count.
            //
            let (context, top) = self.top_context();
            let rgb = Arc::new(ColorSpace::DeviceRGB);
            let rgb = self.select_in(&rgb, false, at.from, context, top, Taker::Image)?;
            let cmyk = Arc::new(ColorSpace::DeviceCMYK);
            let cmyk = self.select_in(&cmyk, false, at.from, context, top, Taker::Image)?;
            let gray = Arc::new(ColorSpace::DeviceGray);
            let gray = self.select_in(&gray, false, at.from, context, top, Taker::Image)?;
            differs = rgb.differs || cmyk.differs;
            let default_in_mask =
                rgb.default_in_mask || cmyk.default_in_mask || gray.default_in_mask;
            let default_rgb = rgb.applied.map(|(_, _)| rgb.space);
            let default_cmyk = cmyk.applied.map(|(_, _)| cmyk.space);
            let gray_default_space = gray.applied.map(|(_, _)| gray.space);
            if default_rgb.is_none() && default_cmyk.is_none() && gray_default_space.is_none() {
                image
            } else {
                let mut changed = image.clone();
                changed.default_rgb = default_rgb;
                changed.default_cmyk = default_cmyk;
                changed.gray_default_space = gray_default_space;
                changed.default_in_mask = default_in_mask;
                owned = changed;
                &owned
            }
        } else {
            image
        };
        // An image in an `/Indexed` with a short table where the space registers: gs reads
        // the missing bytes as 0; under `-dPDFSTOPONERROR` it does not draw the image, never
        // a stop.
        let marked;
        let image = match &image.space {
            Some(space)
                if !image.masks.stencil
                    && self
                        .frame()
                        .is_some_and(|frame| !frame.mode.mask && !frame.mode.d1)
                    && short_table(&mut self.memo, space) =>
            {
                let site = if image.inline() { "BI" } else { "Do: image" };
                // Under the stop variant the image is not drawn: its record with the note.
                let note = |run: &mut Self| {
                    run.drawn_repair(format!("{site}: {SHORT_TABLE}"), at.from);
                };
                if self.it.gs_stop {
                    let omit = Omit::whole(kind, "colour").object(object);
                    self.omitting(Some(omit), note);
                    return Ok(());
                }
                self.mending(operator, "image_dict", note);
                let mut changed = image.clone();
                changed.short_table = true;
                marked = changed;
                &marked
            }
            _ => image,
        };
        let visible = self.visible();
        if visible && let Some(space) = &image.space {
            // A space parsed from the dictionary of an inline image at this `BI` is not remembered:
            // the memory would hold every one.
            self.register_image(space, at.from, image.shared_space, image.written_space)?;
        }
        if image.skip == Skip::Paint {
            return Ok(());
        }
        if image.width == 0.0 || image.height == 0.0 {
            let omit = Omit::whole(kind, "image_dict").object(object);
            self.omitting(Some(omit), |run| {
                run.repair("image /Width 0 or /Height 0: nothing is drawn", at.from);
            });
            return Ok(());
        }
        // A space the converter refuses (a Cal fault, Table 63): the stencil's fill colour, the
        // image's own space.
        let left = if image.masks.stencil {
            let bounds = self.unit_box();
            self.cal_record(kind, true, false, (|| bounds, object), at.from)?
        } else if let Some(space) = &image.space {
            let omit = Omit::whole(kind, "colour").object(object);
            self.cal_space_record(omit, space, at.from)?
        } else {
            false
        };
        if visible {
            if differs {
                self.default_gs_differs += 1;
            }
            self.image_features(image)?;
            // An image with `/SMask` or `SMaskInData` under a state mask: in gs the rejection is
            // wider than §8.6; it is drawn by the standard (step 5a).
            if image.masks.soft
                && self
                    .frame()
                    .is_some_and(|frame| frame.state.soft_mask.is_some())
            {
                self.memo.feature(Feature::ImageSmaskInMask);
            }
        }
        let spans: Vec<_> = self.span(at).into_iter().collect();
        let painted = self.paint(PaintKind::Image(image), &spans);
        // A stencil with a tiling pattern: the cells after drawing.
        let outer =
            (visible && painted && image.masks.stencil && has_tiling(self, false)).then(|| {
                let bounds = self.unit_box();
                self.outer(kind, bounds, at.from)
            });
        if visible && painted && !left {
            let paint = if image.masks.stencil {
                Use::Stencil
            } else {
                Use::Image
            };
            self.mend_colours(paint);
            if let Some(space) = image.space.as_ref().filter(|_| !image.masks.stencil) {
                self.mend_space(space);
            }
            let omit = Omit::part(kind, "")
                .bounds(Bounds::Page(self.unit_box()))
                .object(object);
            let seen = outer.as_ref().map(|outer| outer.occurrence);
            self.state_repairs(&omit, paint, seen, at.from);
        }
        if let Some(outer) = outer
            && let Some(cell) = fill_cell(self, &outer)
            && let Some(frame) = self.frame_mut()
        {
            frame.cont = Some(Cont::Cells(vec![cell]));
        }
        Ok(())
    }

    fn image_features(&mut self, image: &Image) -> Result<(), Error> {
        self.memo.feature(if image.inline() {
            Feature::InlineImage
        } else {
            Feature::Image
        });
        if image.filters.is_empty() {
            self.memo.feature(Feature::ImageRaw);
        }
        // The filter features are counted at the image parse (`filter_features`): per `Do` at most
        // nine, not a list walk (B1).
        for feature in image.filter_features.iter() {
            self.memo.feature(*feature);
        }
        let bits = if image.masks.stencil {
            Some(1)
        } else {
            image.bits
        };
        match bits {
            Some(1) => self.memo.feature(Feature::ImageBits1),
            Some(2) => self.memo.feature(Feature::ImageBits2),
            Some(4) => self.memo.feature(Feature::ImageBits4),
            Some(8) => self.memo.feature(Feature::ImageBits8),
            Some(16) => self.memo.feature(Feature::ImageBits16),
            _ => {}
        }
        let masks = &image.masks;
        if masks.soft {
            self.composes();
        }
        for (flag, feature) in [
            (masks.stencil, Feature::ImageStencil),
            (masks.color_key, Feature::ImageColorKey),
            (masks.explicit, Feature::ImageExplicitMask),
            (masks.soft, Feature::ImageSoftMask),
            (image.decode, Feature::ImageDecode),
            (image.interpolate, Feature::ImageInterpolate),
            (masks.soft_interpolate, Feature::ImageSmaskInterpolate),
        ] {
            if flag {
                self.memo.feature(feature);
            }
        }
        if masks.stencil {
            let space = self.frame().map(|frame| frame.state.fill.space.clone());
            if let Some(space) = space {
                self.space_features(&space)?;
            }
        } else if let Some(space) = &image.space {
            self.space_features(space)?;
        }
        Ok(())
    }

    // ---- marked content ----

    fn marked(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        match name {
            b"EMC" => {
                self.args(name, ops, &[], at);
                if self
                    .mark_floor
                    .is_some_and(|floor| self.marks.len() <= floor)
                {
                    // The open level is not the comment's. The outcome of the frame depends on
                    // it: a form run here is run again for another annotation.
                    self.content("EMC without BMC (class 2)", at.from);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.borrowed = true;
                    }
                    return Ok(());
                }
                if self.marks.len() > self.gs_marks {
                    self.note(
                        "pdf.gs_limit",
                        "EMC deeper than 100 levels of marked content: read by the standard",
                        at.from,
                    );
                }
                let entry = self.frame().map_or(0, |frame| frame.marks_at.0);
                let outer = self.marks.len() <= entry;
                match self.marks.pop() {
                    Some(mark) => {
                        if self.form_events {
                            self.sink.oc_unmark();
                        }
                        self.relayer()?;
                        if mark.hides {
                            self.hidden = self.hidden.saturating_sub(1);
                        }
                        if outer {
                            let level = self.frame().map_or(Level::Page, |frame| frame.level);
                            if crate::run::cached(level, crate::run::frame_d1(&self.frames)) {
                                self.repair(
                                    "EMC in a pattern cell, a d1 glyph or a soft mask group closes the level of the caller",
                                    at.from,
                                );
                            }
                            self.content(
                                "EMC closes the BMC/BDC of the calling stream (§14.6: a pair lies in one stream, class 2)",
                                at.from,
                            );
                        }
                    }
                    None => self.content("EMC without BMC (class 2)", at.from),
                }
                self.emit(name, ops, at);
                Ok(())
            }
            b"MP" => {
                self.args(name, ops, &[Arg::Name], at);
                self.emit(name, ops, at);
                Ok(())
            }
            b"DP" => {
                if let Some(text) = self.gs_mark(name, ops, at) {
                    self.pdfwrite_stop(text, at.from);
                } else if self.args(name, ops, &[Arg::Name, Arg::Prop], at).is_some() {
                    self.nul_property(ops, at);
                }
                self.emit(name, ops, at);
                Ok(())
            }
            b"BMC" => {
                if self.args(name, ops, &[Arg::Name], at).is_none() {
                    return Ok(());
                }
                self.push_mark(false, 0, None, at)?;
                self.emit(name, ops, at);
                Ok(())
            }
            _ => {
                if let Some(text) = self.gs_mark(name, ops, at) {
                    self.pdfwrite_stop(text, at.from);
                    self.push_mark(false, 0, None, at)?;
                    self.emit(name, ops, at);
                    return Ok(());
                }
                let Some(args) = self.args(name, ops, &[Arg::Name, Arg::Prop], at) else {
                    return Ok(());
                };
                let nul = self.nul_property(args, at);
                let tag = args
                    .first()
                    .map(name_of)
                    .unwrap_or_else(|| Name::new(Vec::new()));
                let property = args.get(1).cloned().unwrap_or(Object::Null);
                if self.it.marked_properties
                    && tag.as_bytes() != b"OC"
                    && !nul
                    && let Object::Name(resource) = &property
                {
                    self.marked_search(&tag, resource, at.from)?;
                }
                let mut hides = false;
                let mut own = 0;
                // The evaluated property for the form region events: the value, the reference it
                // was evaluated by, held without copying the value, and its kind.
                let mut evaluated: Option<(Value, Option<Object>, Option<OcKind>)> = None;
                if tag.as_bytes() == b"OC" {
                    self.memo.feature(Feature::OptionalContent);
                    match &property {
                        Object::Dict(_) => self.content(
                            "BDC /OC with a direct property dictionary: visible (class 2)",
                            at.from,
                        ),
                        Object::Name(_) if nul => {}
                        Object::Name(resource) => {
                            match self.resolve(Category::Properties, resource, Dangling::Stops)? {
                                None => self.missing(
                                    "BDC",
                                    Category::Properties,
                                    resource,
                                    format!(
                                        "BDC /OC: property /{} not found: visible",
                                        quoted(resource.as_bytes())
                                    ),
                                    at.from,
                                )?,
                                Some((value, _, _))
                                    if value.stream().is_some() || value.dict().is_none() =>
                                {
                                    // gs: visible, silently (measurement Z1 `bdc_prop_*`): rule
                                    // (2).
                                    self.content(
                                        format!(
                                            "BDC /OC: property /{} is not a dictionary (§14.6.2): visible (class 2)",
                                            quoted(resource.as_bytes())
                                        ),
                                        at.from,
                                    );
                                }
                                Some((value, place, context)) => {
                                    // Without copying the value: a direct entry may be big, and
                                    // `BDC` may repeat.
                                    let reference;
                                    let raw = match value.id() {
                                        Some(id) => {
                                            // An entry by a reference chain goes to `visible`
                                            // as written, for its note.
                                            let written = self.written_entry(
                                                context,
                                                Category::Properties,
                                                resource,
                                            )?;
                                            reference = match written {
                                                Some(Object::Ref(first)) => Object::Ref(first),
                                                _ => Object::Ref(id),
                                            };
                                            &reference
                                        }
                                        None => value.object().unwrap_or(&Object::Null),
                                    };
                                    let place = OcPlace::Resource(place);
                                    let layers = &self.it.layers;
                                    let seen = self.memo.visible(
                                        layers,
                                        raw,
                                        Some(&value),
                                        place,
                                        self.layers,
                                    )?;
                                    hides = !seen.visible;
                                    own = seen.set;
                                    if self.form_events {
                                        let written = matches!(raw, Object::Ref(_));
                                        evaluated = Some((
                                            value.clone(),
                                            written.then(|| raw.clone()),
                                            seen.kind,
                                        ));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                let oc = evaluated.as_ref().and_then(|(value, written, kind)| {
                    let raw = written.as_ref().or_else(|| value.object())?;
                    OcValue::of(raw, Some(value), *kind)
                });
                self.push_mark(hides, own, oc, at)?;
                self.emit(name, ops, at);
                Ok(())
            }
        }
    }

    /// A dictionary whose reading gave `pdf.name_nul` ([`Frame::nul_dict`]): the `pdfwrite` stop
    /// mark without a second note (D5 (b); gs `pdfwrite` exits 1 under `-dPDFSTOPONERROR`, the
    /// rasters 0; `s1153_more`, `n_bdc_plain`). A name holding the byte 0x00, which would be
    /// looked up in `/Properties` (D5 (c), not measured): refused; `true`, and `BDC /OC` does not
    /// look it up.
    ///
    ///
    /// [`Frame::nul_dict`]: crate::run::Frame::nul_dict
    fn nul_property(&mut self, ops: &[Object], at: At) -> bool {
        let nul = self.nul_args.take();
        match ops.last() {
            Some(Object::Dict(_)) => {
                if let Some(text) = nul {
                    self.pdfwrite_mark(&text);
                }
                false
            }
            Some(Object::Name(name)) if name.as_bytes().contains(&0) => {
                self.repair(
                    format!(
                        "name /{} holding #00 in /Properties: not measured",
                        quoted(name.as_bytes())
                    ),
                    at.from,
                );
                true
            }
            _ => false,
        }
    }

    /// Under the gs reading, on the page and in the form XObjects it calls, the text of the note
    /// of `BDC` (tag other than `/OC`) or `DP` whose property operand is an array, a number or a
    /// string, or of `BDC` whose tag is an array and whose property operand is a number; gs runs
    /// the operator silently, `BDC` opening a level without properties. Extra operands get the
    /// class-2 note of [`Run::args`]. `None`: any other shape, as before.
    ///
    ///
    fn gs_mark(&mut self, name: &[u8], ops: &[Object], at: At) -> Option<&'static str> {
        if !self.it.gs_reading
            || !self
                .frames
                .iter()
                .all(|frame| matches!(frame.level, Level::Page | Level::Form))
        {
            return None;
        }
        let [.., tag, property] = ops else {
            return None;
        };
        let number = matches!(property, Object::Int(_) | Object::Real(_));
        let odd = number || matches!(property, Object::Array(_) | Object::Str(_));
        let text = match (name, tag) {
            (b"BDC", Object::Name(tag)) if odd && tag.as_bytes() != b"OC" => {
                "BDC with a property list that is neither a name nor a dictionary (§14.6.2): \
                 opened without properties (class 2)"
            }
            (b"DP", Object::Name(_)) if odd => {
                "DP with a property list that is neither a name nor a dictionary (§14.6.2): \
                 marked (class 2)"
            }
            (b"BDC", Object::Array(_)) if number => {
                "BDC with a tag that is not a name (§14.6.1, Table 352): opened without \
                 properties (class 2)"
            }
            _ => return None,
        };
        if ops.len() > 2 {
            self.extra(name, |run| {
                run.content(
                    format!(
                        "extra operands for {}: the last 2 are taken (class 2)",
                        quoted(name)
                    ),
                    at.from,
                );
            });
        }
        Some(text)
    }

    /// Open a marked content level; `own` is the layer set of its `BDC /OC`. `oc` is the evaluated
    /// `BDC /OC` property, for [`crate::Sink::oc_mark`].
    fn push_mark(
        &mut self,
        hides: bool,
        own: u32,
        oc: Option<OcValue<'_>>,
        at: At,
    ) -> Result<(), Error> {
        if self.marks.len() >= self.it.options.limits.marks {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(at.from).stream.id());
            return Err(crate::memo::limit(
                "page BMC/BDC depth limit exceeded",
                place,
            ));
        }
        self.serial += 1;
        let below = self.marks.last().map_or(0, |mark| mark.layers);
        let layers = self.memo.layer_union(below, own)?;
        self.marks.push(Mark {
            hides,
            serial: self.serial,
            layers,
        });
        if self.form_events {
            self.sink.oc_mark(oc);
        }
        self.relayer()?;
        if hides {
            self.hidden += 1;
            if self.marks.len() > self.gs_marks {
                self.gs_marks += 100;
                if self.marks.len() > self.gs_marks {
                    self.note(
                        "pdf.gs_limit",
                        "a hidden BDC nested deeper than the marks of its level allow: read by the standard",
                        at.from,
                    );
                }
            }
        }
        Ok(())
    }

    // ---- Type 3 ----

    fn glyph_metrics(&mut self, name: &[u8], ops: &[Object], at: At) -> Result<(), Error> {
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        if frame.level != Level::Glyph {
            let text = format!("{} outside a glyph procedure: skipped", quoted(name));
            // gs skips `d0` and stops on it under `-dPDFSTOPONERROR`; `d1` keeps the refusal
            // (unmeasured).
            if name == b"d0" {
                self.stop_repair(text, at.from);
            } else {
                self.repair(text, at.from);
            }
            return Ok(());
        }
        let kinds: &[Arg] = if name == b"d0" {
            &[Arg::Num; 2]
        } else {
            &[Arg::Num; 6]
        };
        if self.args(name, ops, kinds, at).is_none() {
            return Ok(());
        }
        if name == b"d1"
            && let Some(frame) = self.frame_mut()
        {
            frame.mode.d1 = true;
        }
        self.emit(name, ops, at);
        Ok(())
    }
}

/// The intents of Table 70.
fn intent_known(name: &[u8]) -> bool {
    matches!(
        name,
        b"AbsoluteColorimetric" | b"RelativeColorimetric" | b"Saturation" | b"Perceptual"
    )
}

/// The `pdf.content` text of an unknown `/RI` name (the `gs` operator's reading).
pub const INTENT_UNKNOWN: &str =
    "unknown rendering intent /RI: RelativeColorimetric (§8.6.5.8, class A)";

/// The `pdf.content` text of an unknown `/UseBlackPtComp` value (the `gs` operator's reading).
pub const BLACK_POINT_UNKNOWN: &str =
    "unknown /UseBlackPtComp value: Default (ISO 32000-2 §8.6.5.9, class 2)";

/// The `/RI` name of an ExtGState as the `gs` operator reads it: an intent of Table 70 as is,
/// another name `RelativeColorimetric`; `true` for the other name ([`INTENT_UNKNOWN`]).
pub fn intent_read(name: &Name) -> (Name, bool) {
    if intent_known(name.as_bytes()) {
        (name.clone(), false)
    } else {
        (Name::new(&b"RelativeColorimetric"[..]), true)
    }
}

/// The `/UseBlackPtComp` value of an ExtGState as the `gs` operator reads it (`None`: not a
/// name): `ON`, `OFF`, `Default`, any other value `Default`; `true` for the other value
/// ([`BLACK_POINT_UNKNOWN`]).
pub fn black_point_read(name: Option<&[u8]>) -> (BlackPoint, bool) {
    match name {
        Some(b"ON") => (BlackPoint::On, false),
        Some(b"OFF") => (BlackPoint::Off, false),
        Some(b"Default") => (BlackPoint::Default, false),
        _ => (BlackPoint::Default, true),
    }
}

/// The pattern cells after drawing, one by one; for a cell with the sink's tiles, tile by
/// tile.
pub(crate) fn cells<'d>(run: &mut Run<'_, 'd>, mut cells: Vec<Cell<'d>>) -> Result<(), Error> {
    if cells.is_empty() {
        return Ok(());
    }
    let mut cell = cells.remove(0);
    let mut ready = match cell.ready.clone() {
        Some(ready) => ready,
        None => match ready_cell(run, &cell)? {
            Some(ready) => Arc::new(ready),
            None => return cells_then(run, cells, cell.then.take()),
        },
    };
    let mut index = cell.next;
    // After the last tile of an answer: a new sink answer ([`crate::Sink::tiles_again`]: the
    // acceleration sample did not fit, the tiles go one by one).
    if let Some(count) = ready.tiles
        && index >= count
    {
        match run.sink.tiles_again() {
            Some(more) if more > 0 => {
                run.tiles = run.tiles.saturating_add(more as u64);
                if run.tiles > run.it.options.limits.tiles {
                    return Err(limit(
                        "page limit on the number of pattern tiles exceeded",
                        Some(ready.id),
                    ));
                }
                let mut again = (*ready).clone();
                again.tiles = Some(more);
                ready = Arc::new(again);
                index = 0;
            }
            _ => {
                let then = cell.then.take();
                if !cell.ran && run.sink.takes_records() {
                    // The records run: the paint whose cell no tile ran runs it once more,
                    // nothing drawn, so its set does not follow the tiles
                    // (`docs/guide/omitted.md`, "The contract").
                    let entry = Entry {
                        ctm: ready.ctm,
                        bbox_clip: true,
                        tile: None,
                        alpha: None,
                        records_only: true,
                        layers: cell.layers,
                    };
                    return enter_cell(run, cells, then, &ready, cell.outer, entry);
                }
                return cells_then(run, cells, then);
            }
        }
    }
    let (ctm, bbox_clip, tile, alpha) = match ready.tiles {
        Some(count) => match (index < count).then(|| run.sink.tile(index)).flatten() {
            Some(t) => (
                t.ctm,
                t.bbox_clip,
                Some(crate::events::TileAt {
                    index,
                    count,
                    offset: t.offset,
                }),
                t.alpha,
            ),
            None => (ready.ctm, false, None, None),
        },
        None => (ready.ctm, true, None, None),
    };
    // For a cell with tiles, after the last one too: the answer [`crate::Sink::tiles_again`].
    let more = ready.tiles.is_some();
    let skip = ready.tiles.is_some() && tile.is_none();
    let outer = cell.outer.clone();
    let layers = cell.layers;
    let then = if more {
        cell.ready = Some(Arc::clone(&ready));
        cell.next = index + 1;
        cell.ran |= !skip;
        cells.insert(0, cell);
        None
    } else {
        cell.then.take()
    };
    if skip {
        return cells_then(run, cells, then);
    }
    let entry = Entry {
        ctm,
        bbox_clip,
        tile,
        alpha,
        records_only: false,
        layers,
    };
    enter_cell(run, cells, then, &ready, outer, entry)
}

/// One entry of a cell: a tile, the one execution without tiles or the records run.
struct Entry {
    ctm: Matrix,
    bbox_clip: bool,
    tile: Option<crate::events::TileAt>,
    alpha: Option<(f64, f64)>,
    /// The records run, or any cell around it is one: nothing is drawn.
    records_only: bool,
    /// [`Cell::layers`].
    layers: u32,
}

/// Enters the cell `ready` with the rest of the cells or `then` as the continuation.
fn enter_cell<'d>(
    run: &mut Run<'_, 'd>,
    cells: Vec<Cell<'d>>,
    then: Option<Then>,
    ready: &Ready<'d>,
    outer: Outer,
    entry: Entry,
) -> Result<(), Error> {
    let Entry {
        ctm,
        bbox_clip,
        tile,
        alpha,
        records_only,
        layers,
    } = entry;
    let records_only = records_only
        || run.frames.iter().any(|frame| {
            matches!(
                frame.scope,
                ScopeData::Pattern {
                    records_only: true,
                    ..
                }
            )
        });
    if !cells.is_empty()
        && let Some(frame) = run.frame_mut()
    {
        frame.cont = Some(Cont::Cells(cells));
    } else if let Some(then) = then
        && let Some(frame) = run.frame_mut()
    {
        frame.cont = Some(then.cont());
    }
    let mut state = ready.start.clone();
    state.ctm = ctm;
    state.base = ctm;
    if let Some((fill, stroke)) = alpha {
        state.alpha.fill = fill;
        state.alpha.stroke = stroke;
    }
    if bbox_clip {
        run.bbox_clip(&mut state, &ready.bbox, ctm);
    }
    run.cell_oc = layers;
    run.enter(NewFrame {
        scope: ScopeData::Pattern {
            pattern: ready.value.clone(),
            matrix: ctm,
            tile,
            outer,
            records_only,
        },
        level: Level::Pattern,
        content: Arc::clone(&ready.content),
        context: ready.context,
        inherited: ready.inherited,
        void: ready.void,
        state,
        mode: ready.mode,
        object: Some(ready.id),
        key: ready.key.clone(),
    })?;
    run.segments()?;
    Ok(())
}

/// The rest of the cells as a continuation of the frame; with no cells, the stroke `then` at once,
/// the text show as a continuation.
fn cells_then<'d>(
    run: &mut Run<'_, 'd>,
    cells: Vec<Cell<'d>>,
    then: Option<Then>,
) -> Result<(), Error> {
    if !cells.is_empty() {
        if let Some(frame) = run.frame_mut() {
            frame.cont = Some(Cont::Cells(cells));
        }
        return Ok(());
    }
    match then {
        Some(Then::Late(late)) => late_stroke(run, *late),
        Some(Then::Show(show)) => {
            if let Some(frame) = run.frame_mut() {
                frame.cont = Some(Cont::Show(show));
            }
            Ok(())
        }
        None => Ok(()),
    }
}

/// The cell of a fill with a tiling pattern after drawing text or a stencil: `None` means the
/// fill is not a tiling pattern.
pub(crate) fn fill_cell<'d>(run: &Run<'_, 'd>, outer: &Outer) -> Option<Cell<'d>> {
    let frame = run.frame()?;
    let color = &frame.state.fill;
    if !tiling_color(color) {
        return None;
    }
    color.pattern.clone().map(|pattern| Cell {
        outer: with_object(outer, &pattern),
        pattern,
        color: color.clone(),
        stroke: false,
        ready: None,
        next: 0,
        ran: false,
        then: None,
        layers: run.context,
    })
}

/// The cell of a stroke with a tiling pattern after drawing a stroke `B`, `b` or text `Tr` 1, 2, 5,
/// 6: `None` means the stroke is not a tiling pattern.
pub(crate) fn stroke_cell<'d>(run: &Run<'_, 'd>, outer: &Outer) -> Option<Cell<'d>> {
    let frame = run.frame()?;
    let color = &frame.state.stroke;
    if !tiling_color(color) {
        return None;
    }
    color.pattern.clone().map(|pattern| Cell {
        outer: with_object(outer, &pattern),
        pattern,
        color: color.clone(),
        stroke: true,
        ready: None,
        next: 0,
        ran: false,
        then: None,
        layers: run.context,
    })
}

/// The fill (or with `stroke` the stroke) colour is a tiling pattern: the paint runs its cell.
pub(crate) fn has_tiling(run: &Run<'_, '_>, stroke: bool) -> bool {
    run.frame().is_some_and(|frame| {
        let color = if stroke {
            &frame.state.stroke
        } else {
            &frame.state.fill
        };
        tiling_color(color) && color.pattern.is_some()
    })
}

/// `outer` for the cell of `pattern`: the pattern its object, unless the paint is itself inside
/// a cell or a glyph (the outermost keeps its own).
fn with_object(outer: &Outer, pattern: &PatternRef<'_>) -> Outer {
    Outer {
        object: outer.object.or_else(|| pattern.pattern.id()),
        ..outer.clone()
    }
}

/// The record of the paint whose cell `cell` is refused for `reason`: the paint's kind and
/// bounds ([`Cell::outer`]), whole unless another part of the paint is drawn (the fill of `B`,
/// `b` or of a fill-and-stroke show beside a stroke cell, the stroke beside a fill cell).
fn cell_omit(run: &Run<'_, '_>, cell: &Cell<'_>, reason: &'static str) -> Option<Omit> {
    let render = run.frame().map_or(0, |frame| frame.state.text.render);
    let whole = match cell.outer.kind {
        Painted::FillStroke => false,
        Painted::Text => !matches!(render, 2 | 6),
        _ => true,
    };
    Some(Omit {
        whole,
        ..Omit::part(cell.outer.kind, reason).bounds(Bounds::Page(cell.outer.bounds))
    })
}

/// The parse of a cell for drawing: the steps, `BBox`, the matrix, the resources, the stream, the
/// sink's tiles and their count within the limit `tiles`. `None` means the cell is not executed
/// (the complaint is already recorded).
fn ready_cell<'d>(run: &mut Run<'_, 'd>, cell: &Cell<'d>) -> Result<Option<Ready<'d>>, Error> {
    let pattern = &cell.pattern;
    let value = pattern.pattern.clone();
    let at = run.frame().map_or(0, |frame| frame.current);
    // A refusal leaves the paint with the pattern out, its side of it.
    let Some(id) = value.id() else {
        let omit = cell_omit(run, cell, "pattern");
        run.omitting(omit, |run| {
            run.repair("pattern without an object number", at)
        });
        return Ok(None);
    };
    let xstep = run
        .key(&value, b"XStep")?
        .and_then(|found| found.object().and_then(number));
    let ystep = run
        .key(&value, b"YStep")?
        .and_then(|found| found.object().and_then(number));
    let (xstep, ystep) = match (xstep, ystep) {
        (Some(x), Some(y)) if x != 0.0 && y != 0.0 => (x, y),
        _ => {
            let omit = cell_omit(run, cell, "pattern");
            run.omitting(omit, |run| {
                run.repair(
                    "pattern with /XStep or /YStep 0: the cell is not executed",
                    at,
                );
            });
            return Ok(None);
        }
    };
    // A cycle: a cell of the same object among the frames that lay at `scn` of this pattern: the
    // pattern is set in its own cell, directly or through a form, a glyph, another pattern. A cell
    // of the same object only above them is a nesting with a different start (a pattern colour at
    // the start of a cell, §8.7.3.1 b): finite, executed by the standard; gs leaves such a cell
    // empty without a message (measurement t6s), in gs mode a cycle is by object number.
    //
    let below = run.frames.get(..pattern.depth).unwrap_or(&run.frames);
    let cycle = below.iter().any(|frame| frame.object == Some(id));
    if cycle || (run.active(id) && run.it.gs_mode) {
        let omit = cell_omit(run, cell, "form_loop");
        run.omitting(omit, |run| {
            run.repair("pattern loop: the cell paints with its own pattern", at);
        });
        return Ok(None);
    }
    if run.active(id) {
        run.pattern_nested += 1;
    }
    let (bbox, bbox_beyond) = match run.numbers_key(&value, b"BBox", 4)? {
        Ok(Some(numbers)) => match rect_from(&numbers.gs) {
            Some(bbox) => (bbox, numbers.beyond),
            None => {
                let omit = cell_omit(run, cell, "pattern");
                run.omitting(omit, |run| run.repair("pattern /BBox is not 4 numbers", at));
                return Ok(None);
            }
        },
        _ => {
            let omit = cell_omit(run, cell, "pattern");
            run.omitting(omit, |run| run.repair("pattern /BBox is not 4 numbers", at));
            return Ok(None);
        }
    };
    let (matrix, matrix_gs, matrix_beyond) = match run.numbers_key(&value, b"Matrix", 6)? {
        Ok(Some(numbers)) => (
            <[f64; 6]>::try_from(numbers.exact).unwrap_or(IDENTITY),
            <[f64; 6]>::try_from(numbers.gs).unwrap_or(IDENTITY),
            numbers.beyond,
        ),
        Ok(None) => (IDENTITY, IDENTITY, false),
        Err(()) => {
            let omit = cell_omit(run, cell, "pattern");
            run.omitting(omit, |run| {
                run.repair("pattern /Matrix is not 6 numbers", at)
            });
            return Ok(None);
        }
    };
    if bbox_beyond || matrix_beyond {
        run.gs_limit_number("/BBox or /Matrix of the pattern", at);
    }
    let tiling_type = match run
        .key(&value, b"TilingType")?
        .and_then(|found| found.object().and_then(number))
    {
        Some(2.0) => 2,
        Some(3.0) => 3,
        _ => 1,
    };
    let ctm = Matrix::read(matrix, matrix_gs).then(&pattern.base);
    let (context, inherited, void) = run.bound_resources(Owner::Object(id), &value)?;
    let bytes = run.memo.decode(&value)?;
    run.ended_early(&value, Some(&cell.outer), at);
    let Some(frame) = run.frame() else {
        return Ok(None);
    };
    let mut mode = frame.mode;
    let render = frame.state.text.render;
    let mut start = cell_start(&pattern.start, ctm);
    if pattern.uncolored {
        mode.uncolored = true;
        if let ColorSpace::Pattern { base: Some(base) } = &*cell.color.space {
            let base: Arc<ColorSpace> = Arc::new((**base).clone());
            let color = Color {
                space: base,
                components: cell.color.components.clone(),
                pattern: None,
                set_by: cell.color.set_by,
                gs_differs: false,
                short_table: false,
                default_in_mask: cell.color.default_in_mask,
                default_outside: cell.color.default_outside,
                size_skip: None,
                noted: false,
            };
            start.fill = color.clone();
            start.stroke = color;
            // Both colours are the pattern's now, no longer the state's (8.7.3.3).
            unmark(&mut start.repairs, |param| {
                matches!(param, Param::Space(_) | Param::Colour(_))
            });
        }
        run.memo.feature(Feature::TilingUncolored);
    } else {
        run.memo.feature(Feature::TilingColored);
    }
    let transparency = cell_transparency(run, context)?;
    let key = run.key_with(Level::Pattern, id, 0, inherited.map(|_| context), &start);
    let tiles = run.sink.tiles(&crate::events::Tiling {
        pattern: &value,
        matrix: ctm,
        bbox,
        xstep,
        ystep,
        tiling_type,
        uncolored: pattern.uncolored,
        stroke: cell.stroke,
        transparency,
        then_stroke: !cell.stroke
            && match &cell.then {
                Some(Then::Late(_)) => true,
                Some(Then::Show(_)) => matches!(render, 2 | 6),
                None => false,
            },
    });
    if let Some(count) = tiles {
        run.tiles = run.tiles.saturating_add(count as u64);
        if run.tiles > run.it.options.limits.tiles {
            return Err(limit(
                "page limit on the number of pattern tiles exceeded",
                Some(id),
            ));
        }
    }
    Ok(Some(Ready {
        value,
        id,
        bbox,
        ctm,
        context,
        inherited,
        void,
        content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
        mode,
        start,
        key,
        tiles,
    }))
}

/// The start of a tiling pattern cell (ISO 32000-2 §8.7.3.1 b, §11.6.7): the whole start state of
/// the parent stream `parent`, except the CTM, which is the cell matrix `ctm`; transparency: `/BM`
/// Normal, no soft mask, `ca` and `CA` 1 (`AIS` from the start); clip: only the page (`BBox` is put
/// by [`cells`]); the `q` stack is empty (the frame has its own).
fn cell_start<'d>(parent: &GState<'d>, ctm: Matrix) -> GState<'d> {
    let initial = GState::new(ctm);
    let mut state = parent.clone();
    state.ctm = ctm;
    state.base = ctm;
    state.clip = initial.clip;
    state.clip_bounds = initial.clip_bounds;
    state.clip_segments = initial.clip_segments;
    state.clip_nodes = initial.clip_nodes;
    state.blend = initial.blend;
    state.soft_mask = None;
    state.mask_no_g = false;
    state.mask_omit = None;
    state.alpha.fill = initial.alpha.fill;
    state.alpha.stroke = initial.alpha.stroke;
    unmark(&mut state.repairs, |param| {
        group_resets(param) || param == Param::Clip
    });
    state.saved_dash = 0;
    state.saved_bytes = 0;
    state
}

/// Transparency in the resources of the pattern `context`: class B is an ExtGState with `ca` or
/// `CA` < 1 or `/SMask` not `/None`, an image with `/SMask`, a form with `/Group`; class C is only
/// `/BM` not `/Normal` (and not `/Compatible`). Broken entries are not counted; a limit is an
/// error. The class is kept by the context, and by the sub-dictionaries, which many cells can
/// share.
fn cell_transparency(run: &mut Run<'_, '_>, context: usize) -> Result<CellTransparency, Error> {
    // `Force::opaque`: nothing of the cell's resources makes it transparent.
    if run.force.opaque {
        return Ok(CellTransparency::None);
    }
    if let Some(class) = run.memo.cell(context) {
        return Ok(class);
    }
    let states = cell_part(run, context, Category::ExtGState)?;
    let class = if states != CellTransparency::Alpha
        && cell_part(run, context, Category::XObject)? == CellTransparency::Alpha
    {
        CellTransparency::Alpha
    } else {
        states
    };
    run.memo.keep_cell(context, class);
    Ok(class)
}

/// The class that the resources of `category` give a cell of the `context`
/// ([`cell_transparency`]), read once for a sub-dictionary that is an object.
fn cell_part(
    run: &mut Run<'_, '_>,
    context: usize,
    category: Category,
) -> Result<CellTransparency, Error> {
    let sub = match run.memo.sub_end(context, category) {
        Ok(sub) => sub,
        Err(error) if error.kind == ErrorKind::Limit => return Err(error),
        Err(_) => return Ok(CellTransparency::None),
    };
    if let Some(class) = sub.and_then(|sub| run.memo.cell_part(sub, category)) {
        return Ok(class);
    }
    let class = cell_part_read(run, context, category)?;
    if let Some(sub) = sub {
        run.memo.keep_cell_part(sub, category, class)?;
    }
    Ok(class)
}

/// [`cell_part`], read.
fn cell_part_read(
    run: &mut Run<'_, '_>,
    context: usize,
    category: Category,
) -> Result<CellTransparency, Error> {
    fn tolerant(found: Result<Option<Value>, Error>) -> Result<Option<Value>, Error> {
        match found {
            Ok(found) => Ok(found),
            Err(error) if error.kind == ErrorKind::Limit => Err(error),
            Err(_) => Ok(None),
        }
    }
    let entries = match run.memo.entries(context, category) {
        Ok(found) => found,
        Err(error) if error.kind == ErrorKind::Limit => return Err(error),
        Err(_) => Vec::new(),
    };
    let mut blend = false;
    for (_, value, _) in entries {
        if category == Category::XObject {
            let subtype = tolerant(run.key(&value, b"Subtype"))?;
            let key: &[u8] = match subtype
                .as_ref()
                .and_then(|found| found.object().and_then(Object::as_name))
            {
                Some(b"Image") => b"SMask",
                Some(b"Form") => b"Group",
                _ => continue,
            };
            if tolerant(run.key(&value, key))?.is_some() {
                return Ok(CellTransparency::Alpha);
            }
            continue;
        }
        for key in [b"ca".as_slice(), b"CA"] {
            let alpha =
                tolerant(run.key(&value, key))?.and_then(|found| found.object().and_then(number));
            if alpha.is_some_and(|alpha| alpha < 1.0) {
                return Ok(CellTransparency::Alpha);
            }
        }
        if let Some(mask) = tolerant(run.key(&value, b"SMask"))?
            && mask.object().and_then(Object::as_name) != Some(b"None".as_slice())
        {
            return Ok(CellTransparency::Alpha);
        }
        if let Some(mode) = tolerant(run.key(&value, b"BM"))? {
            let first = match mode.object() {
                Some(Object::Array(items)) => items.first().and_then(Object::as_name),
                other => other.and_then(Object::as_name),
            };
            blend |= !matches!(first, Some(b"Normal" | b"Compatible"));
        }
    }
    Ok(if blend {
        CellTransparency::Blend
    } else {
        CellTransparency::None
    })
}

/// Bit 3 of `/F` of an annotation (ISO 32000-2 Table 167).
const PRINT: u32 = 1 << 2;

/// The `pdf.by_standard` note of a `Link` with an appearance stream and `/C []`.
pub const LINK_C_EMPTY: &str = "Link with /C []: the border is transparent, the appearance alone is \
     drawn (ISO 32000-2 Table 166)";

/// The `pdf.by_standard` note of an annotation that `Invisible` hides.
pub const INVISIBLE_HIDES: &str = "annotation of a type the standard does not define with the flag \
     Invisible is not drawn (ISO 32000-2 Table 167)";

/// The annotation number `index` in the page `/Annots`, if the run draws it (§12.5.5): the
/// appearance is executed with the matrix `AA = Matrix × A`.
pub(crate) fn annotation(
    run: &mut Run<'_, '_>,
    annotation: Annotation,
    index: usize,
) -> Result<(), Error> {
    // The `/OC` sets of this annotation and its appearance hold its frames.
    run.annotation_oc = 0;
    run.annotation_mended.clear();
    // An entry the stop variant marks stops where the run reaches the annotation, whatever its
    // flags, reading mode and `/OC`, as the list read refused; after a cut in an earlier
    // appearance the run reaches none. The run of one annotation raises none: the `pdfwrite`
    // check decides.
    if run.pick.is_none()
        && let Some((_, error)) = annotation.entry_stop()
    {
        return Err(error.clone());
    }
    // The run of one annotation takes it as visible in the reading mode of its list: under
    // `-dPrinted=false` the plan flattens a shown annotation without `Print`. The page run draws what
    // its choice shows; under `Print` it asks `printed()`: the flattening census runs by the default
    // options over a list read for the screen. One that `Invisible` alone hides goes on to its note,
    // in the gs mode to its appearance.
    //
    let unseen = annotation.hidden_by_invisible();
    let drawn = match (run.pick, run.it.options.annotations) {
        (None, AnnotationChoice::Print) => {
            annotation.printed() || unseen && annotation.flags & PRINT != 0
        }
        _ => annotation.shown() || unseen,
    };
    if !drawn {
        return Ok(());
    }
    let place = annotation.id.unwrap_or_else(|| annotation.value.holder());
    let note = |run: &mut Run<'_, '_>, code: &'static str, text: &str| {
        run.memo.notes.push(ifpdf_model::Warning {
            code,
            text: text.into(),
            object: Some(place),
            offset: None,
        });
    };
    // The annotation left out whole, its record with the note (bounds: `/Rect`,
    // normalised, Table 166).
    let rect = annotation.rect.map(|rect| Rect {
        left: rect.left.min(rect.right),
        bottom: rect.bottom.min(rect.top),
        right: rect.left.max(rect.right),
        top: rect.bottom.max(rect.top),
    });
    let born = |run: &mut Run<'_, '_>, reason: &'static str, text: &str| {
        let omit = Omit::whole(Painted::Annotation, reason)
            .bounds(Bounds::Page(rect))
            .object(Some(place));
        run.birth(omit, "pdf.gs_repair", text, 0);
    };
    // The annotation drawn with a repair: its record waits for [`Run::annotation_drawn`].
    let mended = |run: &mut Run<'_, '_>, code: &'static str, text: &str| {
        let omit = Omit::part(Painted::Annotation, "annotation")
            .bounds(Bounds::Page(rect))
            .object(Some(place));
        run.annotation_repaired(omit, code, text);
    };
    let left_out = |run: &mut Run<'_, '_>, reason: &'static str, text: &str| {
        born(run, reason, text);
        note(run, "pdf.gs_repair", text);
    };
    // The annotation drawn, then an error of gs on it: a stop under `-dPDFSTOPONERROR` (P2
    // E1).
    let ended = |run: &mut Run<'_, '_>, text: &str| {
        if run.stops_here() {
            let text = format!("{text}{}", ifpdf_model::GS_STOP);
            note(run, "pdf.gs_repair", &text);
            run.memo.feature(Feature::GsRepair);
            run.memo.notes.refused(&text);
            run.memo.notes.strict(&text);
        } else {
            note(run, "pdf.gs_repair", text);
            run.memo.notes.drawn(text);
            mended(run, "pdf.gs_repair", text);
        }
    };
    // The notes of `/CA`, `/ca`, `/BM` (`appearance_opacity`, `annotation_blend`): a
    // `pdf.gs_repair` one is a chain that loops.
    let opacity_notes = |run: &mut Run<'_, '_>, notes: Vec<(&'static str, String)>| {
        for (code, text) in notes {
            if code == "pdf.gs_repair" {
                ended(run, &text);
            } else {
                note(run, code, &text);
            }
        }
    };
    // A kind the engine has no model for leaves the annotation out whole, its record and note
    // `render.unmodelled` (the run of one annotation keeps today's reading).
    let unmodelled = |run: &mut Run<'_, '_>, kind: &str| {
        let text = format!("not drawn yet: {kind}");
        let omit = Omit::whole(Painted::Annotation, "unmodelled")
            .bounds(Bounds::Page(rect))
            .object(Some(place));
        run.birth(omit, "render.unmodelled", &text, 0);
        note(run, "render.unmodelled", &text);
    };
    // A `pdf.gs_repair` kind of the annotation sets the census flag and refuses only under the
    // stop variant, as `Run::note` does; elsewhere it is drawn. The run of one annotation keeps
    // today's flag. `true`: the kind refuses here.
    let gs_repair = |run: &mut Run<'_, '_>, text: &str| -> bool {
        if run.pick.is_some() {
            run.memo.feature(Feature::GsRepair);
            true
        } else if run.it.gs_stop {
            run.memo.feature(Feature::GsRepair);
            run.memo.notes.refused(text);
            true
        } else {
            run.memo.notes.drawn(text);
            false
        }
    };
    // A widget with no field gs draws nothing of, with a message, and goes on; drawn as
    // `Run::drawn_repair` marks a note, so it never stops. An annotation the gs reading leaves
    // out whole: its note, and its record where `/OC` does not hide it.
    //
    let mut left_by_gs = None;
    if annotation.no_field() {
        // An entry without a usable `/Subtype` gs skips, its own note; a `pdf.gs_repair` one is
        // drawn and never stops (`p0_ns_none_noap`). The default reading leaves it out alike
        // (Table 166): with an appearance stream a `pdf.content` note, without one the drawn
        // `pdf.gs_repair` (R7, measure `table_p2_1`).
        match annotation.subtype_note() {
            Some(builder) => {
                note(run, builder.code, builder.text);
                if annotation.no_field_stream() {
                    // With an appearance stream: left out, as gs skips it.
                    left_by_gs = Some((builder.code, builder.text));
                } else if builder.code == "pdf.gs_repair" {
                    // Without one there is nothing to draw: the note only.
                    run.memo.notes.drawn(builder.text);
                    run.memo.notes.lenient(builder.text);
                }
            }
            None => {
                note(run, "pdf.gs_repair", ifpdf_model::WIDGET_NO_FIELD);
                run.memo.notes.drawn(ifpdf_model::WIDGET_NO_FIELD);
                // With an appearance stream: left out, as gs skips it. Without one there is
                // nothing to draw (D1).
                if annotation.no_field_stream() {
                    left_by_gs = Some(("pdf.gs_repair", ifpdf_model::WIDGET_NO_FIELD));
                }
            }
        }
        if left_by_gs.is_none() {
            return Ok(());
        }
    }
    // The `/OC` of an annotation is by §8.11.3.3: a switched-off layer hides the annotation, as a
    // non-printable one; gs does not read the `/OC` of annotations. The spot colourant count of
    // §1.11 is unchanged (`inks.rs`). The evaluated annotation `/OC` for the form region event.
    //
    let mut evaluated_oc = None;
    if let Some(raw) = annotation.oc() {
        let resolved = match annotation.value.key(b"OC") {
            Some(child) => resolve(&mut run.memo, child)?,
            None => None,
        };
        let layers = &run.it.layers;
        let seen = run.memo.visible(
            layers,
            raw,
            resolved.as_ref(),
            OcPlace::Annotation(index),
            run.layers,
        )?;
        let visible = seen.visible;
        run.annotation_oc = seen.set;
        if run.form_events {
            evaluated_oc =
                OcValue::of(raw, resolved.as_ref(), seen.kind).map(|oc| (oc.object, oc.membership));
        }
        if !visible && left_by_gs.is_some() {
            return Ok(());
        }
        if !visible {
            // Once per page per appearance (R10): without an object number, a repeat merges. An
            // empty appearance and an empty own appearance (R3) gs does not draw either: there is
            // no divergence (of part 2, N1).
            let drawn = match annotation.appearance() {
                // A `/Border` gs stops on counts as `OwnView::Stop` below. Nor of a `Link` with
                // `/C []`.
                Appearance::Stream(_) => {
                    annotation.link_ap_border() != Some(ifpdf_model::LinkApBorder::Stop)
                        && !annotation.link_c_empty()
                }
                // A shape gs stops on is not processed when hidden either (§8.11.3.3);
                // gs reads no annotation `/OC` and stops (`s1145_polyoc`).
                Appearance::Own => !matches!(
                    own_view(run, &annotation)?,
                    OwnView::Empty
                        | OwnView::Warn(_)
                        | OwnView::Stop(_)
                        | OwnView::Noted(_)
                        | OwnView::Drawing(_, Some(_))
                ),
                Appearance::Empty => false,
            };
            if drawn {
                run.memo.notes.push(ifpdf_model::Warning {
                    code: "pdf.by_standard",
                    text: "annotation: by the standard a switched-off layer /OC hides the annotation (§8.11.3.3)"
                        .into(),
                    object: None,
                    offset: None,
                });
            }
            return Ok(());
        }
    }
    // By the standard `Invisible` hides it; gs draws it.
    if unseen && !run.it.gs_mode {
        note(run, crate::BY_STANDARD, INVISIBLE_HIDES);
        return Ok(());
    }
    // What the reader left out of the annotation: a record where it is drawn.
    if run.pick.is_none() {
        run.read_omitted(annotation.omitted());
    }
    if let Some((code, text)) = left_by_gs {
        let omit = Omit::whole(Painted::Annotation, "resource_kind")
            .bounds(Bounds::Page(rect))
            .object(Some(place));
        run.birth(omit, code, text, 0);
        return Ok(());
    }
    // After a cut of the page content gs stops on an annotation drawn in the reading mode
    // whose appearance stream it runs; one hidden by its `/OC` is not drawn here (§8.11.3.3),
    // so it does not stop.
    if crate::stops_after_cut(&annotation) {
        run.cut_stop(place);
    }
    // Not ready, 'R11+', and gs repairs.
    let pending = annotation.pending();
    // The fixed print dictionary of a printed `Watermark`, read once. A valid one is placed on the
    // target media by the standard (§12.5.6.22); a run given none places it on the page's
    // `MediaBox` (Table 193). A broken one gs ignores silently, and so does the run, with a note.
    //
    let placing = if pending.fixed_print {
        match fixed_print_entry(run, &annotation)? {
            FixedEntry::Valid(print) => {
                run.device_read = true;
                let device = run.it.options.device;
                let media = run
                    .it
                    .target_media
                    .unwrap_or_else(|| media_box_media(run.page, device));
                Some((print, usable_media(Some(media), device)))
            }
            FixedEntry::Broken(defect) => {
                let text =
                    format!("Watermark /FixedPrint {defect} (ISO 32000-2 Table 194): ignored");
                note(run, "pdf.content", &text);
                None
            }
            FixedEntry::Absent => None,
        }
    } else {
        None
    };
    if placing.is_some()
        && let Some(answer) = run.kept.as_mut().and_then(|answers| answers.last_mut())
    {
        answer.media = true;
    }
    // A print `Link` with an appearance stream that gs draws its own border over (`/Border` corner
    // not a number, a fourth item that is a string) or nothing at all, with an error (a third item a
    // boolean, a stream `/Border`, a `/BS` that is not a dictionary, a `/C` that is not an array of
    // numbers): by §12.5.5 the appearance only, as a `Link` whose border gs strokes before it. By
    // the standard the border of a `Link` with `/C []` is transparent and its stream is drawn; gs
    // draws nothing.
    //
    if annotation.link_c_empty() {
        if run.it.gs_mode {
            return Ok(());
        }
        note(run, crate::BY_STANDARD, LINK_C_EMPTY);
    }
    if pending.synth {
        // Once per page, as the model gives it (without an object number).
        run.memo.notes.push(ifpdf_model::Warning {
            code: crate::BY_STANDARD,
            text: ifpdf_model::ANNOT_LINK_AP.into(),
            object: None,
            offset: None,
        });
    }
    // A `/BM` whose chain loops is no mode (its note is of the drawing): `ifpdf info` calls the page
    // opaque, as the flattening leaves the key.
    let blended = pending.blend
        && match annotation.value.key(b"BM") {
            Some(raw) => loop_at(&mut run.memo, &raw)?.is_none(),
            None => false,
        };
    for (on, feature) in [
        (
            matches!(placing, Some((_, None))),
            Feature::AnnotationFixedPrint,
        ),
        // `/BM` alone: `/CA` and `/ca` are not used with an appearance stream (ISO 32000-2 Table
        // 166), and an own drawing gives `ConstantAlpha` for them itself. `Force::opaque`: `/BM`
        // of the annotation is not applied.
        (blended && !run.force.opaque, Feature::AnnotationOpacity),
    ] {
        if on {
            run.memo.feature(feature);
        }
    }
    // An absent `/AP /N` and an `/AP /N` state dictionary without `/AS` take only their
    // annotation. gs draws the `/R`, then `/D` appearance, else its own, with a warning, and
    // never stops; the engine draws the same, with the `pdf.content` note naming the clause (R7).
    //
    let drawn_repair = annotation.repair().and_then(|repair| {
        if repair == ifpdf_model::ANNOT_NO_N {
            Some(ANNOT_NO_N_DRAWN)
        } else if repair == ifpdf_model::ANNOT_NO_AS {
            Some(ANNOT_NO_AS_DRAWN)
        } else {
            None
        }
    });
    if let Some(text) = drawn_repair {
        note(run, "pdf.content", text);
        run.memo.notes.drawn(text);
        mended(run, "pdf.content", text);
    } else if let Some(repair) = annotation.repair()
        && repair == ifpdf_model::ANNOT_LINK_C_COUNT
    {
        // A Link with `/AP` and `/C` of 2 or ≥ 5 numbers, `/N` or not: gs draws nothing of it,
        // reports an error and stops under `-dPDFSTOPONERROR`; the shape of the
        // `LinkApBorder::Stop` arm below.
        if run.stops_here() && run.cut.is_none() {
            let text = format!("{repair}{}", ifpdf_model::GS_STOP);
            born(run, "annotation_appearance", &text);
            note(run, "pdf.gs_repair", &text);
            run.memo.feature(Feature::GsRepair);
            run.memo.notes.refused(&text);
            run.memo.notes.strict(&text);
        } else {
            born(run, "annotation_appearance", repair);
            note(run, "pdf.gs_repair", repair);
            run.memo.notes.drawn(repair);
        }
    } else if let Some(repair) = annotation.repair() {
        // An appearance the repair leaves empty: nothing of the annotation is drawn. No measure
        // names this arm, so outside the stop variant the annotation is left out.
        let refuses = gs_repair(run, repair);
        if !refuses || matches!(annotation.appearance(), Appearance::Empty) {
            born(run, "annotation_appearance", repair);
        }
        note(run, "pdf.gs_repair", repair);
        if run.pick.is_some() {
            run.memo.notes.refused(repair);
        }
        // The absent `/AP /N` and `/AS` never stop `pdfwrite`.
        if [ifpdf_model::ANNOT_NO_N, ifpdf_model::ANNOT_NO_AS].contains(&repair) {
            run.memo.notes.lenient(repair);
        } else {
            run.memo.notes.strict(repair);
        }
        if !refuses {
            return Ok(());
        }
    }
    // The `/Border` of a `Link` with an appearance stream that gs reads with a message. (d)
    // `k_b_short`: the appearance, the note marked as the `Noted` branch of `own_view` marks a
    // `pdf.gs_repair` one, never stopping; (e): nothing drawn, noted as the `OwnView::Stop` arm.
    //
    if let Appearance::Stream(_) = annotation.appearance() {
        match annotation.link_ap_border() {
            Some(ifpdf_model::LinkApBorder::Short) => {
                let text = ifpdf_model::LinkApBorder::Short.text();
                note(run, "pdf.gs_repair", text);
                run.memo.notes.drawn(text);
                run.memo.notes.lenient(text);
                mended(run, "pdf.gs_repair", text);
            }
            Some(ifpdf_model::LinkApBorder::Stop) => {
                let text = ifpdf_model::LinkApBorder::Stop.text();
                // After a cut of the page content gs draws nothing for it and does not stop.
                //
                if run.stops_here() && run.cut.is_none() {
                    let text = format!("{text}{}", ifpdf_model::GS_STOP);
                    born(run, "annotation_appearance", &text);
                    note(run, "pdf.gs_repair", &text);
                    run.memo.feature(Feature::GsRepair);
                    run.memo.notes.refused(&text);
                    run.memo.notes.strict(&text);
                } else {
                    born(run, "annotation_appearance", text);
                    note(run, "pdf.gs_repair", text);
                    run.memo.notes.drawn(text);
                }
                keep(run, crate::own_run::Kept::Nothing);
                return Ok(());
            }
            None => {}
        }
    }
    let appearance = match annotation.appearance() {
        Appearance::Stream(stream) => stream.clone(),
        Appearance::Empty => return Ok(()),
        // The own appearance of gs is not repeated (R3): only the one empty by data is ready.
        Appearance::Own => {
            let view = own_view(run, &annotation)?;
            // The flattening census keeps the answer; a drawing's below.
            match &view {
                OwnView::Synth => keep(run, crate::own_run::Kept::Synth),
                OwnView::Drawing(..) | OwnView::Border(..) => {}
                _ => keep(run, crate::own_run::Kept::Nothing),
            }
            match view {
                OwnView::Empty => {}
                OwnView::Warn(text) => note(run, "pdf.content", text),
                // Marked as `Run::repair` marks a note under the switch, else as
                // `Run::drawn_repair`; the note is at the annotation, not on the top frame's
                // stream, so not `Run::stop_repair`.
                OwnView::Stop(text) => {
                    if run.stops_here() {
                        let text = format!("{text}{}", ifpdf_model::GS_STOP);
                        born(run, "annotation_appearance", &text);
                        note(run, "pdf.gs_repair", &text);
                        run.memo.feature(Feature::GsRepair);
                        run.memo.notes.refused(&text);
                        run.memo.notes.strict(&text);
                    } else {
                        born(run, "annotation_appearance", text);
                        note(run, "pdf.gs_repair", text);
                        run.memo.notes.drawn(text);
                    }
                }
                OwnView::Synth => {
                    run.memo.feature(Feature::AnnotationSynth);
                    if run.pick.is_none() {
                        unmodelled(run, ANNOT_SYNTH);
                    }
                }
                OwnView::Noted(builder) => {
                    note(run, builder.code, builder.text);
                    // The short `/Border` of a `Link`, nothing drawn, never stops.
                    if builder.code == "pdf.gs_repair" {
                        run.memo.notes.drawn(builder.text);
                        run.memo.notes.lenient(builder.text);
                    }
                }
                OwnView::Border(border, builder) => {
                    if let Some(builder) = builder {
                        note(run, builder.code, builder.text);
                    }
                    // With a mode or an opacity, as the other kinds.
                    let mut notes = Vec::new();
                    let look = crate::own_run::Look {
                        turn: None,
                        blend: look_blend(run, &annotation, &mut notes)?,
                    };
                    opacity_notes(run, notes);
                    let opacity =
                        annotation.stroke_opacity(&mut crate::own_run::Charged(&mut run.memo))?;
                    run.annotation_drawn();
                    let piece = crate::own_run::Ready {
                        text: border.content(),
                        opacity,
                        color: None,
                        kind: crate::own_run::ReadyKind::Plain,
                    };
                    if run.kept.is_some() {
                        let kept = crate::own_run::Kept::Drawing {
                            pieces: vec![piece.clone()],
                            fonts: Vec::new(),
                            direct: 0,
                            look: look.clone(),
                        };
                        keep(run, kept);
                    }
                    if look.blend.is_some() || opacity.is_some() {
                        return crate::own_run::start(run, annotation, vec![piece], place, look);
                    }
                    return border_run(run, annotation, &border, place);
                }
                // The own appearance, its note marked as the `Noted` branch marks a
                // `pdf.gs_repair` one: the page is drawn and never stops on it. P2 E1: a drawing
                // that ends in a stop is drawn, then noted as `OwnView::Stop`. P2 E2: a font that
                // cannot be shown is *not drawn here*, decided by the run.
                OwnView::Drawing(own, stop) => {
                    let Some(pieces) = crate::own_run::ready(run, &own)? else {
                        keep(run, crate::own_run::Kept::Synth);
                        run.memo.feature(Feature::AnnotationSynth);
                        if run.pick.is_none() {
                            unmodelled(run, ANNOT_SYNTH);
                        }
                        return Ok(());
                    };
                    // `NoRotate` on a rotated page keeps the drawing's orientation (§12.5.3,
                    // Table 167), as the appearance stream above; a `/BM` paints the drawing in
                    // its mode (Table 166). gs applies neither to its own appearances (measure
                    // `m5_other2`, `tx_norot`, `sq_bm`).
                    let mut look = crate::own_run::Look::default();
                    if pending.no_rotate && run.page.rotate() != 0 {
                        note(run, "pdf.by_standard", NO_ROTATE_KEPT);
                        look.turn =
                            rect.map(|rect| counter_turn(run.page.rotate(), rect.left, rect.top));
                    }
                    let mut notes = Vec::new();
                    look.blend = look_blend(run, &annotation, &mut notes)?;
                    opacity_notes(run, notes);
                    // The value of the field is not in the drawing: the record of the arm
                    // `Synth` in every run, and no flattening.
                    if own.lost {
                        run.memo.feature(Feature::AnnotationSynth);
                        if run.pick.is_none() {
                            unmodelled(run, ANNOT_SYNTH);
                        }
                    }
                    if run.kept.is_some() {
                        let kept = if own.lost || own.of_the_page() {
                            crate::own_run::Kept::Synth
                        } else if pieces.is_empty() && stop.is_none() {
                            // A text dropped after a hidden sequence, the value of a password field.
                            crate::own_run::Kept::Nothing
                        } else {
                            let text = pieces.iter().map(|piece| piece.text.len()).sum();
                            run.memo.retain(text, Some(place))?;
                            let fonts: Vec<_> =
                                own.fonts.iter().map(crate::own_run::Source::kept).collect();
                            let direct =
                                crate::own_run::kept_weight(&mut run.memo, &pieces, &fonts)?;
                            run.memo.retain(direct, Some(place))?;
                            crate::own_run::Kept::Drawing {
                                pieces: pieces.clone(),
                                fonts,
                                direct,
                                look: look.clone(),
                            }
                        };
                        keep(run, kept);
                    }
                    if let Some(builder) = own.drawing.note {
                        // In a PDF 2.0 file Table 166 requires `/AP` for the subtype (the builder
                        // gives no such note for a `Popup` or a `/Rect` of zero width and
                        // height): broken input, drawn as gs draws it.
                        let code = if builder.code == "pdf.gs_reading"
                            && run.memo.doc.version().major >= 2
                            && OWN_REQUIRED.contains(&builder.text)
                        {
                            "pdf.gs_repair"
                        } else {
                            builder.code
                        };
                        note(run, code, builder.text);
                        if code == "pdf.gs_repair" {
                            run.memo.notes.drawn(builder.text);
                            run.memo.notes.lenient(builder.text);
                            mended(run, code, builder.text);
                        }
                    }
                    for BorderNote { code, text } in &own.notes {
                        note(run, code, text);
                        if *code == "pdf.gs_repair" {
                            run.memo.notes.drawn(text);
                            run.memo.notes.lenient(text);
                            mended(run, code, text);
                        }
                    }
                    crate::own_run::start(run, annotation, pieces, place, look)?;
                    if let Some(text) = stop {
                        ended(run, text);
                    }
                    run.annotation_drawn();
                    return Ok(());
                }
            }
            return Ok(());
        }
    };
    let Some(id) = appearance.id() else {
        note(
            run,
            "pdf.content",
            "annotation appearance without an object number is not executed",
        );
        return Ok(());
    };
    // `/OC` of an appearance stream is as for a form: a switched-off one means the annotation is
    // not drawn; a non-dictionary is a gs repair, as for `Do` (Z1 `do_oc_*`). No copy of `/OC`: a
    // direct OCMD may be big, and there are many annotations.
    //
    let holder = appearance.clone();
    // The evaluated `/OC` of the stream for the form region event.
    let mut stream_oc = None;
    if let Some(raw) = holder.dict().and_then(|dict| dict.get(b"OC")) {
        let resolved = match appearance.key(b"OC") {
            Some(child) => resolve(&mut run.memo, child)?,
            None => None,
        };
        // Null and a missing object, as for `Do`.
        let null = is_null(resolved.as_ref());
        if !null {
            run.memo.feature(Feature::XObjectOc);
        }
        let not_dict = !null
            && resolved
                .as_ref()
                .is_some_and(|found| found.stream().is_some() || found.dict().is_none());
        if not_dict {
            let text = "/OC of the annotation appearance is not a dictionary: drawn";
            note(run, "pdf.gs_repair", text);
            gs_repair(run, text);
            mended(run, "pdf.gs_repair", text);
        } else {
            let layers = &run.it.layers;
            let seen = run.memo.visible(
                layers,
                raw,
                resolved.as_ref(),
                OcPlace::Object(appearance.holder()),
                run.layers,
            )?;
            if !seen.visible {
                return Ok(());
            }
            run.annotation_oc = run.memo.layer_union(run.annotation_oc, seen.set)?;
            if run.form_events {
                stream_oc = OcValue::of(raw, resolved.as_ref(), seen.kind)
                    .map(|oc| (oc.object, oc.membership));
            }
        }
    }
    // R4. `/Rect`: none means [0 0 1 1] (the model has already warned). A null `/Rect`, after
    // dereferencing, is the absent key (ISO 32000-2 §7.3.7), as a reference to an undefined object
    // already is (§7.3.10).
    let null_rect = matches!(
        run.key(&annotation.value, b"Rect")?
            .as_ref()
            .and_then(Value::object),
        Some(Object::Null)
    );
    let numbers = if null_rect {
        Ok(None)
    } else {
        run.numbers_key(&annotation.value, b"Rect", 4)?
    };
    // The bounds of the annotation's own record, before `rect` is the placed rectangle.
    let bounds = Bounds::Page(rect);
    let (rect, rect_gs, rect_beyond) = match numbers {
        Ok(Some(numbers)) => match (
            rect_from(&numbers.exact),
            rect_from(&f32s(&numbers.gs, numbers.beyond)),
        ) {
            (Some(rect), Some(gs)) => (rect, gs, numbers.beyond),
            _ => (UNIT, UNIT, false),
        },
        Ok(None) => (UNIT, UNIT, false),
        Err(()) => {
            // The model does not let such a `/Rect` through; for another path, as gs does.
            let text = "annotation /Rect is not 4 numbers: the annotation is not drawn";
            left_out(run, "annotation_rect", text);
            gs_repair(run, text);
            return Ok(());
        }
    };
    // The appearance: `/BBox` and `/Matrix`. No `/BBox`: a gs message and an appearance without
    // scaling with the clip [0 0 1 1] (measurement A5b, Z2 `no_bbox`).
    let (bbox, bbox_gs, matrix, matrix_gs, view_beyond, has_bbox) = match run
        .form_info(&appearance)?
    {
        Ok(info) => {
            //
            if let Some(text) = chain_note(info.chain, "an annotation appearance's")
                && run.chains_said.insert(text.clone())
            {
                note(run, crate::BY_STANDARD, &text);
            }
            (
                info.bbox,
                info.bbox_gs,
                info.matrix,
                info.matrix_gs,
                info.beyond,
                true,
            )
        }
        Err(refusal) => {
            // A null value is an absent key (ISO 32000-2, 7.3.7).
            let missing = run
                .key(&appearance, b"BBox")?
                .is_none_or(|value| matches!(value.object(), Some(Object::Null)));
            let matrix = if missing {
                match run.numbers_key(&appearance, b"Matrix", 6)? {
                    Ok(Some(numbers)) => match (
                        <[f64; 6]>::try_from(numbers.exact),
                        <[f64; 6]>::try_from(numbers.gs),
                    ) {
                        (Ok(exact), Ok(gs)) => Some((exact, gs, numbers.beyond)),
                        _ => None,
                    },
                    Ok(None) => Some((IDENTITY, IDENTITY, false)),
                    Err(()) => None,
                }
            } else {
                None
            };
            let Some((exact, gs, matrix_beyond)) = matrix else {
                let text = format!("annotation appearance: {refusal}: not drawn");
                left_out(run, "annotation_appearance", &text);
                gs_repair(run, &text);
                return Ok(());
            };
            let text = "annotation appearance has no /BBox: the appearance drawn without scaling, clipped to [0 0 1 1]";
            note(run, "pdf.gs_repair", text);
            gs_repair(run, text);
            mended(run, "pdf.gs_repair", text);
            (UNIT, UNIT, exact, gs, matrix_beyond, false)
        }
    };
    // B′ is the box of the `BBox` corners after `/Matrix`: exact and by the gs numbers in float32.
    let framed = |bbox: &Rect, m: &[f64; 6]| {
        let corners = [
            (bbox.left, bbox.bottom),
            (bbox.right, bbox.bottom),
            (bbox.left, bbox.top),
            (bbox.right, bbox.top),
        ]
        .map(|(x, y)| apply(m, x, y));
        let xs = corners.map(|p| p.0);
        let ys = corners.map(|p| p.1);
        Rect {
            left: xs.iter().copied().fold(f64::INFINITY, f64::min),
            bottom: ys.iter().copied().fold(f64::INFINITY, f64::min),
            right: xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            top: ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        }
    };
    let matrix_f32 = <[f64; 6]>::try_from(f32s(&matrix_gs, view_beyond)).unwrap_or(IDENTITY);
    let bbox_f32 = rect_from(&f32s(
        &[bbox_gs.left, bbox_gs.bottom, bbox_gs.right, bbox_gs.top],
        view_beyond,
    ))
    .unwrap_or(UNIT);
    let (b_exact, b_gs) = (framed(&bbox, &matrix), framed(&bbox_f32, &matrix_f32));
    let flat = |r: &Rect| {
        let (w, h) = (r.right - r.left, r.top - r.bottom);
        w == 0.0 || h == 0.0 || !w.is_finite() || !h.is_finite()
    };
    if has_bbox && (flat(&b_exact) || flat(&b_gs)) {
        let text = "annotation appearance with a BBox of zero width or height after /Matrix is not drawn (class A)";
        // Flat by the gs numbers only: the appearance has area and is left out.
        if !flat(&b_exact) {
            let omit = Omit::whole(Painted::Annotation, "annotation_appearance")
                .bounds(bounds)
                .object(Some(place));
            run.birth(omit, "pdf.content", text, 0);
        }
        note(run, "pdf.content", text);
        keep(run, crate::own_run::Kept::Nothing);
        return Ok(());
    }
    // A `Watermark` placed on the target media tests its transformed rectangle R′ for area
    // instead of `/Rect`.
    let fixed = match &placing {
        Some((print, Some(media))) => Some((print, media)),
        _ => None,
    };
    // A `/Rect` of zero width or height: a gs message, the appearance by translation only (A4).
    let zero = rect_gs.right == rect_gs.left || rect_gs.top == rect_gs.bottom;
    if has_bbox && zero && fixed.is_none() {
        let text = ZERO_RECT;
        note(run, "pdf.gs_repair", text);
        // Drawn: no census flag.
        run.memo.notes.drawn(text);
        mended(run, "pdf.gs_repair", text);
    }
    if rect_beyond || view_beyond {
        note(
            run,
            "pdf.gs_limit",
            "a number of the annotation appearance /Rect, /BBox or /Matrix: |integer part| ≥ 2^31 (real) or above 2^32 − 1 (integer); the value is taken by the standard",
        );
    }
    let placed = if let Some((print, media)) = fixed {
        // By the standard, gs differs (D10b): A maps B′ onto R′ and the result goes to the media.
        let framed = has_bbox.then_some([&b_exact, &b_gs]);
        let device = run.it.options.device;
        match crate::matrix::fixed_print([&rect, &rect_gs], framed, print, media, device) {
            Some(placed) => {
                note(run, "pdf.by_standard", FIXED_PLACED);
                placed
            }
            None => {
                note(run, "pdf.by_standard", FIXED_NO_AREA);
                keep(run, crate::own_run::Kept::Nothing);
                return Ok(());
            }
        }
    } else {
        //
        //
        //
        let start = Matrix::start(run.it.options.device);
        // NoRotate on a rotated page keeps the appearance's orientation: A is followed by the
        // inverse of the page rotation about the upper-left corner of `/Rect` in default user
        // space. gs reads no flag (`pb_norot`): a note per annotation.
        //
        let turn = if pending.no_rotate && run.page.rotate() != 0 {
            note(run, "pdf.by_standard", NO_ROTATE_KEPT);
            Some(counter_turn(run.page.rotate(), rect.left, rect.top))
        } else {
            None
        };
        let start_gs = turn.as_ref().map_or(start.gs, |turn| turn.then(&start).gs);
        let mut gs = translate32(start_gs, rect_gs.left, rect_gs.bottom);
        let mut exact = [1.0, 0.0, 0.0, 1.0, rect.left, rect.bottom];
        if has_bbox && !zero {
            let sx = (rect_gs.right - rect_gs.left) / (b_gs.right - b_gs.left);
            let sy = (rect_gs.top - rect_gs.bottom) / (b_gs.top - b_gs.bottom);
            gs = scale32(gs, sx, sy);
            gs = translate32(gs, -b_gs.left, -b_gs.bottom);
            let ex = (rect.right - rect.left) / (b_exact.right - b_exact.left);
            let ey = (rect.top - rect.bottom) / (b_exact.top - b_exact.bottom);
            exact = [
                ex,
                0.0,
                0.0,
                ey,
                rect.left - b_exact.left * ex,
                rect.bottom - b_exact.bottom * ey,
            ];
        }
        let exact = turn
            .as_ref()
            .map_or(exact, |turn| Matrix::new(exact).then(turn).exact);
        Matrix { exact, gs }
    };
    // The appearance is executed as a form: `/Matrix` by the `cm` rule, the `BBox` clip, the
    // group; the state is the initial page state (§1.1).
    let ctm = Matrix::read(matrix, matrix_gs).then(&placed);
    let (context, inherited, void) = run.bound_resources(Owner::Object(id), &appearance)?;
    let (mut group, _) = run.form_group(id, &appearance, GroupSite::Plain)?;
    if let Some(group) = &mut group {
        run.group_select(group, false, 0)?;
    }
    if let Some(group) = &group
        && group.transparency
    {
        run.group_features(group, false);
        if run.visible() {
            run.memo.feature(Feature::FormGroup);
            // Another own group is painted directly, as gs does: an equal picture.
            if (group.isolated || group.knockout) && run.announces() {
                run.memo.feature(Feature::AnnotationComposes);
            }
        }
    }
    // Not `/Transparency`: no group (Table 94), as for a form.
    let group = group.filter(|group| group.transparency);
    let bytes = run.memo.decode(&appearance)?;
    let mode = run.frame().map(|frame| frame.mode).unwrap_or_default();
    let mut state = GState::new(ctm);
    run.bbox_clip(&mut state, &bbox_gs, ctm);
    // The appearance is painted onto the page with the annotation's `/BM`; `/CA`, `/ca` are
    // not used with an appearance stream.
    let mut notes = Vec::new();
    if pending.opacity && !run.force.opaque {
        opacity_ignored(run, &annotation.value, &mut notes)?;
    }
    let blend = if pending.blend && !run.force.opaque {
        annotation_blend(run, &annotation.value, &mut notes)?
    } else {
        None
    };
    opacity_notes(run, notes);
    // §12.5.5: an appearance without a transparency group is one, non-isolated, non-knockout, and
    // the mode is of the group. Without a mode the group would change nothing (11.4): the
    // appearance is painted directly.
    let grouped = blend.is_some() && group.is_none();
    let group = if grouped {
        Some(crate::own_run::plain_group(&annotation.value))
    } else {
        group
    };
    // The flattening writes this placement; a print dictionary without a usable media
    // (`annotation_fixed_print`) is not known.
    let answer = match &placing {
        Some((_, None)) => crate::own_run::Kept::Synth,
        _ => crate::own_run::Kept::Placed {
            matrix: placed.exact,
            blend: blend.clone(),
            grouped,
        },
    };
    let caller = Box::new(Caller {
        alpha: state.alpha,
        blend: blend.unwrap_or_else(|| state.blend.clone()),
        soft_mask: state.soft_mask.clone(),
        overprint: state.overprint,
    });
    if run.visible() {
        run.memo.feature(Feature::Annotation);
    }
    // The annotation's evaluated `/OC` for the form region event, read again from its dictionary
    // without a copy.
    //
    //
    //
    let annotation_value = run.form_events.then(|| annotation.value.clone());
    let annotation_oc = annotation_value
        .as_ref()
        .and_then(|value| value.dict())
        .and_then(|dict| dict.get(b"OC"))
        .zip(evaluated_oc)
        .map(|(raw, (object, membership))| OcValue {
            object,
            raw,
            membership,
        });
    let stream_oc = holder
        .dict()
        .and_then(|dict| dict.get(b"OC"))
        .zip(stream_oc)
        .map(|(raw, (object, membership))| OcValue {
            object,
            raw,
            membership,
        });
    let own: Vec<OcValue<'_>> = annotation_oc.into_iter().chain(stream_oc).collect();
    let entered = run.enter(NewFrame {
        scope: ScopeData::Annotation {
            annotation: Box::new(annotation),
            matrix: placed,
            _page: std::marker::PhantomData,
        },
        level: Level::Annotation,
        content: Arc::new(Content::single(Arc::from(&b""[..]), StreamRef::Object(id))),
        context,
        inherited,
        void,
        state: GState::new(placed),
        mode,
        object: Some(id),
        key: None,
    })?;
    if !entered {
        return Ok(());
    }
    // In the annotation's own region: the record names the appearance, not the page's content.
    run.ended_early(&appearance, None, 0);
    let entered = run.enter(NewFrame {
        scope: ScopeData::Form {
            form: appearance,
            matrix: ctm,
            bbox,
            group,
            caller,
        },
        level: Level::Annotation,
        content: Arc::new(Content::single(bytes, StreamRef::Object(id))),
        context,
        inherited,
        void,
        state,
        mode,
        object: Some(id),
        key: None,
    })?;
    if entered {
        run.annotation_drawn();
        keep(run, answer);
        if run.form_events {
            run.form_entered(&own);
        }
    }
    run.segments()?;
    Ok(())
}

/// The kind of an annotation gs draws by its own means.
const ANNOT_SYNTH: &str = "an annotation appearance a reader draws by its own means";
/// The note of `/CA`, `/ca` of an annotation with an appearance stream.
pub(crate) const ANNOT_CA_IGNORED: &str =
    "annotation /CA, /ca with an appearance stream are not used (ISO 32000-2 Table 166): ignored";

/// The note of [`ANNOT_CA_IGNORED`] where `/CA` or `/ca` of an annotation with an appearance stream
/// is not 1 (ISO 32000-2 Table 166), and that of a key whose chain loops ([`key_past_loop`]); the
/// twin with `/CA` equals gs (measure `table_p5_5`).
fn opacity_ignored(
    run: &mut Run<'_, '_>,
    annotation: &Value,
    notes: &mut Vec<(&'static str, String)>,
) -> Result<(), Error> {
    for key in [b"CA".as_slice(), b"ca"] {
        let value = key_past_loop(run, annotation, key, notes)?;
        let alpha = value.as_ref().and_then(Value::object).and_then(number);
        if value.is_some() && alpha != Some(1.0) {
            notes.push(("pdf.content", ANNOT_CA_IGNORED.to_string()));
            break;
        }
    }
    Ok(())
}

/// The mode an own appearance is painted in ([`annotation_blend`]), marked for the compositor as the
/// `gs` operator marks a blend mode.
fn look_blend(
    run: &mut Run<'_, '_>,
    annotation: &Annotation,
    notes: &mut Vec<(&'static str, String)>,
) -> Result<Option<Arc<Object>>, Error> {
    if !annotation.pending().blend || run.force.opaque {
        return Ok(None);
    }
    let blend = annotation_blend(run, &annotation.value, notes)?;
    if let Some(blend) = &blend
        && run.visible()
    {
        run.memo.feature(Feature::BlendMode);
        if blend_effective(blend) == b"SoftLight" {
            run.memo.feature(Feature::SoftLight);
        }
    }
    Ok(blend)
}

/// The value of `key` of an annotation; a reference chain that loops gives no value (measure
/// `s308_loop`: gs draws the annotation as without the key and exits 1 under `-dPDFSTOPONERROR`):
/// absent, with the `pdf.gs_repair` text in `notes`. Another broken object is the error of the
/// read.
fn key_past_loop(
    run: &mut Run<'_, '_>,
    annotation: &Value,
    key: &[u8],
    notes: &mut Vec<(&'static str, String)>,
) -> Result<Option<Value>, Error> {
    let error = match run.key(annotation, key) {
        Err(error) if error.kind == ErrorKind::Malformed => error,
        read => return read,
    };
    let Some(raw) = annotation.key(key) else {
        return Err(error);
    };
    let Some(at) = loop_at(&mut run.memo, &raw)? else {
        return Err(error);
    };
    let key = quoted(key);
    notes.push((
        "pdf.gs_repair",
        format!(
            "annotation /{key} refers to a reference chain that loops at object {} {}: read as no /{key}",
            at.num, at.r#gen
        ),
    ));
    Ok(None)
}

/// The notes of a drawn own appearance whose subtype requires `/AP` (ISO 32000-2 Table 166): in a
/// PDF 2.0 file `pdf.gs_repair`, else `pdf.gs_reading`.
const OWN_REQUIRED: [&str; 13] = [
    ifpdf_model::ANNOT_OWN_SQUARE,
    ifpdf_model::ANNOT_OWN_CIRCLE,
    ifpdf_model::ANNOT_OWN_POLYGON,
    ifpdf_model::ANNOT_OWN_POLYLINE,
    ifpdf_model::ANNOT_OWN_LINE,
    ifpdf_model::ANNOT_OWN_INK,
    ifpdf_model::ANNOT_OWN_UNDERLINE,
    ifpdf_model::ANNOT_OWN_STRIKEOUT,
    ifpdf_model::ANNOT_OWN_SQUIGGLY,
    ifpdf_model::ANNOT_OWN_TEXT,
    ifpdf_model::ANNOT_OWN_WIDGET,
    ifpdf_model::ANNOT_OWN_FREETEXT,
    ifpdf_model::ANNOT_OWN_HIGHLIGHT,
];

/// The annotation's `/BM` (ISO 32000-2 Table 166; in every version): a known blend mode as is,
/// with a `pdf.by_standard` note in `notes`, for gs paints the appearance as without it (measure
/// `table_p5_5`, `ann.v2.bm` against its twin). `None`, as without the key: `/Normal` and
/// `/Compatible`; another value, with a `pdf.content` note naming 11.6.3; no key, or a chain that
/// loops ([`key_past_loop`]); in the gs mode every mode (D4).
fn annotation_blend(
    run: &mut Run<'_, '_>,
    annotation: &Value,
    notes: &mut Vec<(&'static str, String)>,
) -> Result<Option<Arc<Object>>, Error> {
    let Some(found) = key_past_loop(run, annotation, b"BM", notes)? else {
        return Ok(None);
    };
    let what = match found.object() {
        Some(Object::Name(name)) if blend_known(name.as_bytes()) => {
            if run.it.gs_mode || matches!(name.as_bytes(), b"Normal" | b"Compatible") {
                return Ok(None);
            }
            notes.push((
                crate::BY_STANDARD,
                format!(
                    "{}{}: the appearance painted onto the page in this blend mode (ISO 32000-2 Table 166)",
                    crate::ANNOT_BLEND_START,
                    quoted(name.as_bytes())
                ),
            ));
            return Ok(Some(Arc::new(Object::Name(name.clone()))));
        }
        Some(Object::Name(name)) => format!("/{}", quoted(name.as_bytes())),
        _ => "not a name".into(),
    };
    notes.push((
        "pdf.content",
        format!("annotation /BM {what} is not a blend mode (ISO 32000-2 11.6.3): Normal"),
    ));
    Ok(None)
}

/// [0 0 1 1]: `/Rect` and the appearance clip without `/BBox` in gs.
const UNIT: Rect = Rect {
    left: 0.0,
    bottom: 0.0,
    right: 1.0,
    top: 1.0,
};

/// Numbers in float32 and back to double (the numbers of the annotation's `/Rect`, `/BBox`,
/// `/Matrix`). `beyond` means some of the numbers were beyond the gs read limit: then the values
/// are by the standard, without float32 (as `pdf.gs_limit` promises).
fn f32s(values: &[f64], beyond: bool) -> Vec<f64> {
    values
        .iter()
        .map(|&value| {
            if beyond {
                value
            } else {
                f64::from(value as f32)
            }
        })
        .collect()
}

/// The own gs appearance of a printable annotation without `/AP` (Z3).
enum OwnView {
    /// Empty by data, gs is silent: the page is ready.
    Empty,
    /// Empty both by the standard and in gs, but gs writes a message: not drawn, `pdf.content` with
    /// the text (class 'outside the structure').
    ///
    Warn(&'static str),
    /// Nothing is drawn, as gs draws it, and gs stops on it under `-dPDFSTOPONERROR`: a
    /// note at the annotation, refusing with the stop tail where [`Run::stops_here`], else
    /// drawn; never a cut.
    Stop(&'static str),
    /// The own gs appearance is 'R11+'.
    Synth,
    /// The border of a `Link`, drawn with [`crate::Interpreter::set_viewer_appearances`], and
    /// the builder's note at the annotation.
    Border(LinkBorder, Option<BorderNote>),
    /// Empty by data as [`OwnView::Empty`], with the builder's note at the annotation; a
    /// `pdf.gs_repair` one is drawn and never stops.
    Noted(BorderNote),
    /// The own appearance of [`Annotation::own_appearance`] with the viewer appearances
    /// on, its `/DA` font already looked up (P2: the fonts of its text pieces,
    /// `crate::own_run::prepare`); with the text of the stop after it of
    /// [`OwnAppearance::Halted`] (P2 E1).
    Drawing(Box<crate::own_run::OwnRun>, Option<&'static str>),
}

/// The border of a `Link` executed as page content: the seven operators in the initial graphics
/// state, with the resources of the page, so that its `/Default` spaces apply as to those
/// operators in the content.
fn border_run(
    run: &mut Run<'_, '_>,
    annotation: Annotation,
    border: &LinkBorder,
    place: ObjId,
) -> Result<(), Error> {
    let piece = OwnPiece {
        text: border.content(),
        opacity: None,
        kind: OwnKind::Plain,
    };
    pieces_run(run, annotation, std::slice::from_ref(&piece), place)
}

/// The pieces of an own appearance run as the border of a `Link`: each in the initial graphics
/// state with the page resources, its opacity set on that state for fill and stroke (not under
/// `Force::opaque`, as the annotation's `/CA` elsewhere). Adjacent pieces of one opacity share a
/// frame (each text is inside `q … Q`); the frames go on in reverse, so the first piece runs
/// first.
fn pieces_run(
    run: &mut Run<'_, '_>,
    annotation: Annotation,
    pieces: &[OwnPiece],
    place: ObjId,
) -> Result<(), Error> {
    let start = Matrix::start(run.it.options.device);
    let mode = run.frame().map(|frame| frame.mode).unwrap_or_default();
    if run.visible() {
        run.memo.feature(Feature::Annotation);
    }
    let mut frames: Vec<(String, Option<f64>)> = Vec::new();
    for piece in pieces {
        let opacity = piece.opacity.filter(|_| !run.force.opaque);
        match frames.last_mut() {
            Some((text, last)) if *last == opacity => {
                text.push(' ');
                text.push_str(&piece.text);
            }
            _ => frames.push((piece.text.clone(), opacity)),
        }
    }
    for (text, opacity) in frames.into_iter().rev() {
        let mut state = GState::new(start);
        if let Some(alpha) = opacity {
            state.alpha.fill = alpha;
            state.alpha.stroke = alpha;
            if alpha < 1.0 {
                run.memo.feature(Feature::ConstantAlpha);
            }
        }
        run.enter(NewFrame {
            scope: ScopeData::Annotation {
                annotation: Box::new(annotation.clone()),
                matrix: start,
                _page: std::marker::PhantomData,
            },
            level: Level::Annotation,
            content: Arc::new(Content::single(
                Arc::from(text.as_bytes()),
                StreamRef::Object(place),
            )),
            context: run.page_context,
            inherited: None,
            void: false,
            state,
            mode,
            object: Some(place),
            key: None,
        })?;
        run.segments()?;
    }
    Ok(())
}

/// The `/DA` font of a drawn own appearance, looked up as [`widget_view`] looks up a widget's:
/// not found, the drawn `pdf.gs_repair` note of the drawing replaces its note. A `Widget` field
/// without a `/DA` (its own or inherited), or with one that names no font, has no font to look
/// up; `None`: its `/DA` is not readable, *not drawn here* (D6).
///
fn own_font(
    run: &mut Run<'_, '_>,
    annotation: &Annotation,
    mut drawing: OwnDrawing,
) -> Result<Option<OwnDrawing>, Error> {
    let Some(font) = drawing.font.take() else {
        return Ok(Some(drawing));
    };
    let name = match font.name {
        Some(name) => name,
        None => match field_da(run, &annotation.value)? {
            Inherited::Found(da) => match da_font(&da) {
                Some(name) => name,
                None => return Ok(Some(drawing)),
            },
            Inherited::Absent => return Ok(Some(drawing)),
            Inherited::Unreadable => return Ok(None),
        },
    };
    if !widget_font(run, &annotation.value, &name)? {
        drawing.note = Some(BorderNote {
            code: "pdf.gs_repair",
            text: font.missing,
        });
    }
    Ok(Some(drawing))
}

/// The `pdf.content` note of a CIE-based colour space written in an inline image.
///
const INLINE_CIE: &str = "BI: a CIE-based colour space written in the inline image (ISO 32000-2 8.9.7: a device space, an Indexed over one or a /ColorSpace resource name): drawn as that space";

/// Whether a space written in an inline image is CIE-based, or an Indexed over one (outside ISO
/// 32000-2 8.9.7).
fn written_cie(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::CalGray(_)
        | ColorSpace::CalRGB(_)
        | ColorSpace::CalCMYK(_)
        | ColorSpace::Lab(_)
        | ColorSpace::IccBased { .. } => true,
        ColorSpace::Indexed { base, .. } => written_cie(base),
        _ => false,
    }
}

/// The `pdf.content` note of a special colour space written in an inline image. A lost plate has
/// the capacity note of its own beside it.
const INLINE_SPECIAL: &str = "BI: a Separation or DeviceN colour space, or an Indexed over one, written in the inline image (ISO 32000-2 8.9.7: a device space, an Indexed over one or a /ColorSpace resource name): drawn as that space";

/// Whether a space written in an inline image is a Separation, a DeviceN or an Indexed over one
/// (outside ISO 32000-2 8.9.7).
fn written_special(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => true,
        ColorSpace::Indexed { base, .. } => written_special(base),
        _ => false,
    }
}

/// The note of an image or inline image with `/ImageMask true` and `/ColorSpace` (ISO 32000-2
/// Table 87: not permitted for an image mask). gs draws it with an error: a mask with one bit and
/// no `/Mask`, else an ordinary image; the engine draws the same (measure `p3d`, `img.*`: gs
/// equals the twin on both devices). Under `-dPDFSTOPONERROR` (`gs_stop`, the stop variant) gs
/// draws otherwise (the same measure, variant `gs_stop`): the page refuses, as before.
///
fn image_mask_space(gs_stop: bool) -> DictNote {
    if gs_stop {
        DictNote {
            omit: None,
            kind: NoteKind::Repair,
            text: "ImageMask together with /ColorSpace".into(),
        }
    } else {
        DictNote {
            omit: None,
            kind: NoteKind::DrawnRepair,
            text: "ImageMask together with /ColorSpace (ISO 32000-2 Table 87: not permitted for an image mask): drawn".into(),
        }
    }
}

/// The `pdf.content` note of an annotation with `/AP` and no `/N` (ISO 32000-2 Table 170), drawn
/// as gs draws it (measure `p3d`, `non.*`; the table rows `ann.non.*`).
const ANNOT_NO_N_DRAWN: &str = "annotation /AP without /N (ISO 32000-2 Table 170: required): the /R appearance, else /D, else the own appearance is drawn";

/// The `pdf.content` note of an annotation whose `/AP /N` is a state dictionary and that has no
/// `/AS` (ISO 32000-2 Table 166), drawn as gs draws it (measure `p3d`, `noas.*`; the table row
/// `ann.nstate.noas`).
const ANNOT_NO_AS_DRAWN: &str = "annotation /AP /N state dictionary without /AS (ISO 32000-2 Table 166: required): the own appearance is drawn";

/// The answer to the annotation the run is at, for the flattening census ([`Run::kept`]).
fn keep(run: &mut Run<'_, '_>, kept: crate::own_run::Kept) {
    if let Some(answer) = run.kept.as_mut().and_then(|answers| answers.last_mut()) {
        answer.kept = Some(kept);
    }
}

/// The gs message for a drawn `Widget` without `/AP` with its own `/FT` `/Tx` or `/Ch` and
/// `/Parent` (gs writes the message, exits 0 under `-dPDFSTOPONERROR`).
///
///
const CIRCULAR_DRAWN: &str = "Widget without /AP with its own /FT /Tx or /Ch and /Parent: a circular reference to an indirect object; drawn";

/// The note of [`CIRCULAR_DRAWN`] for an own appearance the builder draws, where gs writes its
/// message: a `Widget` with its own `/FT` `/Tx` or `/Ch`, `/Parent` and a `/DA`, its own or
/// inherited, that names a font, found or not.
fn kid_circular(
    run: &mut Run<'_, '_>,
    annotation: &Annotation,
) -> Result<Option<BorderNote>, Error> {
    if annotation.subtype.as_bytes() != b"Widget" {
        return Ok(None);
    }
    let value = &annotation.value;
    let field = matches!(own_ft(run, value)?.as_deref(), Some(b"Tx" | b"Ch"));
    if !field || !present(run, value, b"Parent")? {
        return Ok(None);
    }
    let named = match field_da(run, value)? {
        Inherited::Found(da) => da_font(&da).is_some(),
        Inherited::Absent | Inherited::Unreadable => false,
    };
    Ok(named.then_some(BorderNote {
        code: "pdf.gs_repair",
        text: CIRCULAR_DRAWN,
    }))
}

/// The `pdf.by_standard` note of a field value that gs leaves out ([`unshown`]).
const OWN_FIELD_VALUE: &str = "Widget without /AP: the field value drawn, /V or /FT of the field \
     inherited (ISO 32000-2 Table 226)";

/// The `pdf.by_standard` note of the value of a password field, which is not drawn; it never
/// holds the value.
const OWN_PASSWORD: &str = "Widget without /AP: the value of a password field is not drawn (ISO \
     32000-2 Table 231, Password)";

/// Whether the widget `value` is of a text field with the Password flag (ISO 32000-2 Table 231, bit
/// 14 of `/Ff`), both its own or inherited; the bit has no meaning for another field type.
fn password(run: &mut Run<'_, '_>, value: &Value) -> Result<bool, Error> {
    use crate::own_run::{inherited, integer, name};
    let flags = inherited(run, value, b"Ff", true, integer)?;
    if !matches!(flags, Inherited::Found(flags) if flags & (1 << 13) != 0) {
        return Ok(false);
    }
    let kind = inherited(run, value, b"FT", false, name)?;
    Ok(matches!(kind, Inherited::Found(kind) if kind == b"Tx"))
}

/// The run's part of a drawing of the builder: whether it lacks the field `value`, before any
/// font is looked up, then its fonts and notes. `None`: *not drawn here*.
fn own_drawn(
    run: &mut Run<'_, '_>,
    annotation: &Annotation,
    mut drawing: OwnDrawing,
    looped: bool,
    mut value: Option<&Unshown>,
) -> Result<Option<Box<crate::own_run::OwnRun>>, Error> {
    // Of a widget that ends at a key that loops the value is not asked again.
    let widget = annotation.subtype.as_bytes() == b"Widget" && !looped;
    let field = |piece: &OwnPiece| matches!(piece.kind, OwnKind::Field(_));
    let valued = matches!(value, Some(Unshown::Text(_) | Unshown::Lost));
    let secret = (valued || drawing.pieces.iter().any(field)) && password(run, &annotation.value)?;
    if secret {
        drawing.pieces.retain(|piece| !field(piece));
        // The note of a `/Q` 2 is of the text.
        drawing.note =
            (drawing.note.take()).filter(|note| note.text != ifpdf_model::ANNOT_OWN_WIDGET_Q2);
        value = Some(&Unshown::Not);
    }
    let drawn = drawing.pieces.iter().any(field);
    let (lost, departs) = match value {
        _ if !widget => (false, false),
        None => return Ok(None),
        Some(Unshown::Not) => (false, false),
        Some(Unshown::Text(_)) => (!drawn, drawn),
        Some(Unshown::Lost) => (true, false),
    };
    let plain = |drawing: &OwnDrawing| {
        (drawing.pieces.iter()).all(|piece| matches!(piece.kind, OwnKind::Plain))
    };
    let textless = (drawing.pieces.iter())
        .all(|piece| matches!(piece.kind, OwnKind::Plain | OwnKind::Stroked(_)));
    // P2: the run's decisions on grouped and text pieces (`crate::own_run::prepare`).
    let drawing = if textless {
        own_font(run, annotation, drawing)?
    } else {
        Some(drawing)
    };
    let own = match drawing {
        Some(drawing) if plain(&drawing) => Some(crate::own_run::OwnRun::plain(drawing)),
        Some(drawing) => crate::own_run::prepare(run, annotation, drawing)?,
        None => None,
    };
    let Some(mut own) = own else {
        return Ok(None);
    };
    let circular = kid_circular(run, annotation);
    own.notes.extend(if looped {
        unless_broken(circular)?
    } else {
        circular?
    });
    // gs shows no text there, so none is missing.
    own.lost |= lost && run.visible();
    if departs && run.visible() {
        own.notes.push(BorderNote {
            code: "pdf.by_standard",
            text: OWN_FIELD_VALUE,
        });
    }
    if secret && run.visible() {
        own.notes.push(BorderNote {
            code: "pdf.by_standard",
            text: OWN_PASSWORD,
        });
    }
    Ok(Some(own))
}

/// The 'empty' branches are only those the corpus needs (Z3): `Link` with a border width ≤ 0 and
/// `Widget` with nothing to draw ([`widget_view`]), as in gs.
///
/// The shapes of the rows N1–N6 for which gs draws nothing and prints nothing are empty too; ISO
/// 32000-2 Table 166 and §12.5.5 give nothing to draw for an annotation without an appearance. A
/// shape outside the rows stays 'R11+'.
///
/// A broken object on the `/Parent` chain of a `Widget` (one whose reference loops) costs the
/// annotation, not the page. So does a key of any annotation that loops.
///
fn own_view(run: &mut Run<'_, '_>, annotation: &Annotation) -> Result<OwnView, Error> {
    match own_view_read(run, annotation) {
        Err(error)
            if error.kind == ErrorKind::Malformed
                && (annotation.subtype.as_bytes() == b"Widget"
                    || key_loops(run, &annotation.value)?) =>
        {
            Ok(OwnView::Synth)
        }
        view => view,
    }
}

/// Whether the value of a key of `value` is a reference chain that loops.
fn key_loops(run: &mut Run<'_, '_>, value: &Value) -> Result<bool, Error> {
    run.memo
        .charge(value.dict().map_or(0, ifpdf_model::Dict::len), value.id())?;
    let keys: Vec<Value> = value
        .dict()
        .into_iter()
        .flat_map(|dict| dict.iter())
        .filter_map(|(key, _)| value.key(key.as_bytes()))
        .collect();
    for raw in &keys {
        if ifpdf_model::Resolve::loops(&mut Bridge(&mut run.memo), raw)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The answer of [`own_view`].
fn own_view_read(run: &mut Run<'_, '_>, annotation: &Annotation) -> Result<OwnView, Error> {
    // With the viewer appearances on, outside flattening's view, the builder answers first;
    // where it answers *not drawn here*, the answer below, as before it.
    if run.it.viewer_appearances && !run.it.link_border_only {
        // The `Link` styles by the reading of the mode.
        let gs = run.it.gs_mode;
        // A broken value of the annotation (a chain that loops) is *not drawn here*: it costs the
        // annotation, not the page.
        // The text of the field, found before the builder lays it out.
        let field = if annotation.subtype.as_bytes() == b"Widget" {
            let value = &annotation.value;
            unless_broken(own_ft(run, value).and_then(|ft| unshown(run, value, ft.as_deref())))?
        } else {
            None
        };
        let text = match &field {
            Some(Unshown::Text(text)) => Some(text.as_slice()),
            _ => None,
        };
        let mut reads = crate::own_run::Charged(&mut run.memo);
        let read = annotation.own_appearance_field(&mut reads, gs, text);
        let (read, beside) =
            unless_broken(read.map(Some))?.unwrap_or((OwnAppearance::Other, Vec::new()));
        // *Not drawn here* by the run, the answer below.
        let drawn = match read {
            OwnAppearance::Other => None,
            OwnAppearance::Halted(drawing, text) => Some((drawing, Some(text))),
            OwnAppearance::Drawn(drawing) => Some((drawing, None)),
            OwnAppearance::Empty(None) => return Ok(OwnView::Empty),
            OwnAppearance::Empty(Some(note)) => return Ok(OwnView::Noted(note)),
            OwnAppearance::Stop(text) => return Ok(OwnView::Stop(text)),
        };
        if let Some((drawing, stop)) = drawn
            && let Some(mut own) = own_drawn(
                run,
                annotation,
                drawing,
                ifpdf_model::ANNOT_OWN_LOOP
                    .iter()
                    .any(|(_, text)| stop == Some(*text)),
                field.as_ref(),
            )?
            // Two stops are not measured.
            && (stop.is_none() || own.stop.is_none())
        {
            own.notes.extend(beside);
            let stop = stop.or(own.stop);
            return Ok(OwnView::Drawing(own, stop));
        }
    }
    let value = &annotation.value;
    let empty = |empty: bool| {
        if empty {
            OwnView::Empty
        } else {
            OwnView::Synth
        }
    };
    match annotation.subtype.as_bytes() {
        // Off, the builder is not called: it reads `/BS`, `/Border` and `/C` objects, which
        // would change what a run that keeps the default spends.
        b"Link" if !run.it.viewer_appearances => Ok(match border_width(run, value)? {
            Some(width) if width <= 0.0 => OwnView::Empty,
            _ => OwnView::Synth,
        }),
        // On, the builder answers for every `Link`: its *empty* replaces the width test above,
        // its *stop* comes before a width ≤ 0.
        b"Link" => Ok(
            match annotation.link_view_text(&mut Bridge(&mut run.memo), false)? {
                (LinkView::Empty(None), _) => OwnView::Empty,
                (LinkView::Empty(Some(note)), _) => OwnView::Noted(note),
                (LinkView::Border(border, note), _) => OwnView::Border(border, note),
                (LinkView::Stop, text) => OwnView::Stop(text),
                (LinkView::Other, _) => OwnView::Synth,
            },
        ),
        b"Widget" => widget_view(run, annotation),
        // Not touched: gs draws them or they are not measured.
        b"Text" | b"FreeText" | b"Popup" => Ok(OwnView::Synth),
        // N2: no `/Name`, no stamp to draw.
        b"Stamp" => Ok(empty(!present(run, value, b"Name")?)),
        // A `PolyLine` or `Polygon` without `/Path` by the shape of `/Vertices`; any other
        // shape as below.
        //
        subtype @ (b"PolyLine" | b"Polygon") if !present(run, value, b"Path")? => {
            match (subtype, vertices(run, value)?) {
                (b"PolyLine", Vertices::Absent | Vertices::Unusable) => {
                    Ok(OwnView::Stop(crate::ANNOT_NO_VERTICES))
                }
                (b"Polygon", Vertices::Unusable) => {
                    Ok(OwnView::Stop(crate::ANNOT_NO_POLYGON_VERTICES))
                }
                (b"PolyLine", Vertices::Short)
                | (b"Polygon", Vertices::Absent | Vertices::Short) => Ok(OwnView::Empty),
                _ => plain_view(run, annotation),
            }
        }
        _ => plain_view(run, annotation),
    }
}

/// The shape of `/Vertices` of a `PolyLine` or `Polygon`.
enum Vertices {
    /// No key, or a null one.
    Absent,
    /// A number, a name, a string or a dictionary, an array of numbers of an odd length, or one
    /// with an item that is no number (measure `s316_shapes`, `sh_vx_*`).
    Unusable,
    /// An array of 0 or 2 numbers.
    Short,
    /// Anything else: not measured.
    Other,
}

/// The shape of `/Vertices` of `value`.
fn vertices(run: &mut Run<'_, '_>, value: &Value) -> Result<Vertices, Error> {
    let Some(found) = run.key(value, b"Vertices")? else {
        return Ok(Vertices::Absent);
    };
    let count = match found.object() {
        Some(Object::Null) => return Ok(Vertices::Absent),
        Some(Object::Name(_) | Object::Str(_) | Object::Dict(_)) => {
            return Ok(Vertices::Unusable);
        }
        Some(object) if number(object).is_some() => return Ok(Vertices::Unusable),
        Some(Object::Array(items)) => items.len(),
        _ => return Ok(Vertices::Other),
    };
    run.memo.charge(count, Some(found.holder()))?;
    // The items in order, for every count.
    for index in 0..count {
        let item = match found.item(index) {
            Some(item) => resolve(&mut run.memo, item)?,
            None => None,
        };
        if item
            .as_ref()
            .and_then(Value::object)
            .and_then(number)
            .is_none()
        {
            return Ok(Vertices::Unusable);
        }
    }
    Ok(match count {
        0 | 2 => Vertices::Short,
        _ if count % 2 == 1 => Vertices::Unusable,
        _ => Vertices::Other,
    })
}

//
fn plain_view(run: &mut Run<'_, '_>, annotation: &Annotation) -> Result<OwnView, Error> {
    let value = &annotation.value;
    let empty = |empty: bool| {
        if empty {
            OwnView::Empty
        } else {
            OwnView::Synth
        }
    };
    match annotation.subtype.as_bytes() {
        // N3: no interior colour, and no border colour or a border of zero width.
        subtype @ (b"Square" | b"Circle" | b"Polygon") => {
            let geometry = subtype != b"Polygon" || array_or_absent(run, value, b"Vertices")?;
            let drawn = match color_key(run, value, b"C")? {
                KeyShape::Absent => false,
                KeyShape::Listed => !zero_width(run, value)?,
                KeyShape::Other => true,
            };
            Ok(empty(!present(run, value, b"IC")? && geometry && !drawn))
        }
        // N4: a line of zero width without an interior colour.
        //
        subtype @ (b"Line" | b"PolyLine") => {
            let geometry = if subtype == b"Line" {
                array_or_absent(run, value, b"L")?
            } else {
                present(run, value, b"Vertices")? && array_or_absent(run, value, b"Vertices")?
            };
            let color = !matches!(color_key(run, value, b"C")?, KeyShape::Other);
            Ok(empty(
                !present(run, value, b"IC")? && geometry && color && zero_width(run, value)?,
            ))
        }
        // N5, N6: no colour; the border keys do not matter.
        subtype @ (b"Ink" | b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly") => {
            let key: &[u8] = if subtype == b"Ink" {
                b"InkList"
            } else {
                b"QuadPoints"
            };
            Ok(empty(
                !present(run, value, b"C")? && array_or_absent(run, value, key)?,
            ))
        }
        // N1: gs has no own appearance for any other subtype.
        _ => Ok(OwnView::Empty),
    }
}

/// How a colour key of an annotation reads.
enum KeyShape {
    /// The key is not in the dictionary, or null.
    Absent,
    /// An array of 1, 3 or 4 numbers.
    Listed,
    /// Any other value: not measured.
    Other,
}

/// The shape of the colour key `key` (`/C`, `/IC`) of an annotation.
fn color_key(run: &mut Run<'_, '_>, value: &Value, key: &[u8]) -> Result<KeyShape, Error> {
    let found = run.key(value, key)?;
    let Some(found) = found.filter(|found| !matches!(found.object(), Some(Object::Null))) else {
        return Ok(KeyShape::Absent);
    };
    let Some(Object::Array(items)) = found.object() else {
        return Ok(KeyShape::Other);
    };
    if !matches!(items.len(), 1 | 3 | 4) {
        return Ok(KeyShape::Other);
    }
    for index in 0..items.len() {
        let item = match found.item(index) {
            Some(item) => resolve(&mut run.memo, item)?,
            None => None,
        };
        if item
            .and_then(|item| item.object().and_then(number))
            .is_none()
        {
            return Ok(KeyShape::Other);
        }
    }
    Ok(KeyShape::Listed)
}

/// The geometry key of an annotation is absent or an array.
fn array_or_absent(run: &mut Run<'_, '_>, value: &Value, key: &[u8]) -> Result<bool, Error> {
    Ok(run
        .key(value, key)?
        .is_none_or(|found| matches!(found.object(), Some(Object::Array(_) | Object::Null))))
}

/// A border of zero width: no `/BS` key, and `/Border` an array of three or four items whose third
/// is the number 0.
fn zero_width(run: &mut Run<'_, '_>, value: &Value) -> Result<bool, Error> {
    if present(run, value, b"BS")? {
        return Ok(false);
    }
    let Some(border) = run.key(value, b"Border")? else {
        return Ok(false);
    };
    let Some(Object::Array(items)) = border.object() else {
        return Ok(false);
    };
    if !matches!(items.len(), 3 | 4) {
        return Ok(false);
    }
    let width = match border.item(2) {
        Some(width) => resolve(&mut run.memo, width)?,
        None => None,
    };
    Ok(width.and_then(|width| width.object().and_then(number)) == Some(0.0))
}

/// The border width of a `Link`: with a `/BS` dictionary, `/BS /W` (none means 1), otherwise the
/// third element of `/Border` (no `/Border` means 1). `None` means not a number or a `/Border`
/// shorter than three.
fn border_width(run: &mut Run<'_, '_>, value: &Value) -> Result<Option<f64>, Error> {
    if let Some(style) = value.key(b"BS")
        && let Some(style) = resolve(&mut run.memo, style)?
        && style.stream().is_none()
        && style.dict().is_some()
    {
        return Ok(match style.key(b"W") {
            Some(width) => {
                resolve(&mut run.memo, width)?.and_then(|width| width.object().and_then(number))
            }
            None => Some(1.0),
        });
    }
    let Some(border) = value.key(b"Border") else {
        return Ok(Some(1.0));
    };
    let Some(border) = resolve(&mut run.memo, border)? else {
        return Ok(None);
    };
    match border.object() {
        Some(Object::Array(items)) if items.len() >= 3 => match border.item(2) {
            Some(width) => Ok(
                resolve(&mut run.memo, width)?.and_then(|width| width.object().and_then(number))
            ),
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

/// A `Widget` without `/AP` the builder does not draw (Z3): empty where it has no `/MK` colours
/// and no field value with a text, else *not drawn here*. gs draws nothing for a `/FT /Sig` or
/// `/Btn` of its own without `/MK` colours too (measurement Sh0.4), with `/Parent` and `/V` as
/// well: a button and a signature have no text. Where `/DA` names a font gs may write a message, a
/// note at the annotation: with `/Parent` the circular reference, without it only for a font not
/// found.
fn widget_view(run: &mut Run<'_, '_>, annotation: &Annotation) -> Result<OwnView, Error> {
    let value = &annotation.value;
    let ft = own_ft(run, value)?;
    let parent = present(run, value, b"Parent")?;
    // `/FT` or `/T` that refers to a missing object is absent; the reader's gate answers for
    // the keys not written.
    if !parent && !(present(run, value, b"FT")? && present(run, value, b"T")?) {
        return Ok(OwnView::Noted(BorderNote {
            code: "pdf.gs_repair",
            text: ifpdf_model::WIDGET_NO_FIELD,
        }));
    }
    let field = match ft.as_deref() {
        Some(b"Tx" | b"Ch") => true,
        Some(b"Btn" | b"Sig") => false,
        None if parent && !present(run, value, b"FT")? => false,
        _ => return Ok(OwnView::Synth),
    };
    if !plain_mk(run, value)? || (field && present(run, value, b"V")?) {
        return Ok(OwnView::Synth);
    }
    if !matches!(unshown(run, value, ft.as_deref())?, Some(Unshown::Not)) {
        return Ok(OwnView::Synth);
    }
    if !field {
        return Ok(OwnView::Empty);
    }
    let font = match field_da(run, value)? {
        Inherited::Found(da) => da_font(&da),
        Inherited::Absent => None,
        Inherited::Unreadable => return Ok(OwnView::Synth),
    };
    let Some(font) = font else {
        return Ok(OwnView::Empty);
    };
    // Empty both by the standard (§12.7.3.3: an empty value, `/MK` without colours) and in gs.
    Ok(if parent {
        OwnView::Warn(
            "Widget without /AP with its own /FT /Tx or /Ch, /Parent and /DA, without /V and /MK colours: a circular reference to an indirect object; by the standard the appearance is empty (§12.7.3.3), not drawn",
        )
    } else if widget_font(run, value, &font)? {
        OwnView::Empty
    } else {
        OwnView::Warn("Widget without /AP: font of /DA not found; nothing to draw")
    })
}

/// The `/FT` of the widget itself, a name.
fn own_ft(run: &mut Run<'_, '_>, value: &Value) -> Result<Option<Vec<u8>>, Error> {
    Ok(match value.key(b"FT") {
        Some(ft) => resolve(&mut run.memo, ft)?
            .as_ref()
            .and_then(crate::own_run::name),
        None => None,
    })
}

/// The value of a field as gs leaves it out of a `Widget` ([`unshown`]).
enum Unshown {
    /// No value, one without a text, or one gs shows too.
    Not,
    /// A text of a `/Tx` or `/Ch` field: drawn.
    Text(Vec<u8>),
    /// Any other value: the record.
    Lost,
}

/// The value of the field of a `Widget` with the own `/FT` `ft` that gs does not show (ISO 32000-2
/// Table 226, 12.7.4.2; measure `s308_wd`, `*_v_parent*`, `*_noft_*v`): a `/V` on the `/Parent`
/// chain alone, or, without an own `/FT`, any `/V`, unless the `/FT` of the chain is `/Btn` or
/// `/Sig`. A string without a character is no text, any other object is one. `None`: the chain is
/// not readable up to the value.
fn unshown(
    run: &mut Run<'_, '_>,
    value: &Value,
    ft: Option<&[u8]>,
) -> Result<Option<Unshown>, Error> {
    match ft {
        Some(b"Btn" | b"Sig") => return Ok(Some(Unshown::Not)),
        Some(_) if present(run, value, b"V")? => return Ok(Some(Unshown::Not)),
        _ => {}
    }
    let read = crate::own_run::inherited(run, value, b"V", false, |found| Some(found.clone()))?;
    let found = match read {
        Inherited::Found(found) => found,
        Inherited::Absent => return Ok(Some(Unshown::Not)),
        Inherited::Unreadable => return Ok(None),
    };
    let text = crate::own_run::string(&found);
    run.memo
        .charge(text.as_ref().map_or(0, Vec::len), Some(found.holder()))?;
    if (text.as_ref()).is_some_and(|text| ifpdf_model::text(text).is_empty()) {
        return Ok(Some(Unshown::Not));
    }
    let kind = match ft {
        Some(ft) => Some(ft.to_vec()),
        None => match crate::own_run::inherited(run, value, b"FT", false, crate::own_run::name)? {
            Inherited::Found(kind) => Some(kind),
            Inherited::Absent | Inherited::Unreadable => None,
        },
    };
    Ok(Some(match (kind.as_deref(), text) {
        (Some(b"Btn" | b"Sig"), _) => Unshown::Not,
        (Some(b"Tx" | b"Ch"), Some(text)) => Unshown::Text(text),
        _ => Unshown::Lost,
    }))
}

/// No `/MK`, or a dictionary without `/BG` and `/BC`: gs has no `/MK` border (§1.6.16).
fn plain_mk(run: &mut Run<'_, '_>, value: &Value) -> Result<bool, Error> {
    let found = run.key(value, b"MK")?;
    let Some(mk) = found.filter(|found| !matches!(found.object(), Some(Object::Null))) else {
        return Ok(true);
    };
    if mk.stream().is_some() || mk.dict().is_none() {
        return Ok(false);
    }
    Ok(!present(run, &mk, b"BG")? && !present(run, &mk, b"BC")?)
}

/// The key is present and not `null` (a reference goes through the run memory).
fn present(run: &mut Run<'_, '_>, value: &Value, key: &[u8]) -> Result<bool, Error> {
    Ok(match value.key(key) {
        Some(child) => resolve(&mut run.memo, child)?
            .is_some_and(|found| !matches!(found.object(), Some(Object::Null))),
        None => false,
    })
}

/// The `/DA` of a widget, its own or inherited.
fn field_da(run: &mut Run<'_, '_>, value: &Value) -> Result<Inherited<Vec<u8>>, Error> {
    let da = crate::own_run::inherited(run, value, b"DA", true, crate::own_run::string)?;
    if let Inherited::Found(da) = &da {
        run.memo.charge(da.len(), None)?;
    }
    Ok(da)
}

/// The dictionary of the value `object`: a direct one is itself, a reference goes through the run
/// memory (the value is held by `keep`).
fn dict_of<'a>(
    run: &mut Run<'_, '_>,
    object: Option<&'a Object>,
    keep: &'a mut Option<Value>,
) -> Result<Option<&'a ifpdf_model::Dict>, Error> {
    match object {
        Some(Object::Ref(id)) => {
            *keep = run.memo.fetch(*id)?;
            let keep: &'a Option<Value> = keep;
            Ok(keep.as_ref().and_then(Value::dict))
        }
        Some(other) => Ok(other.as_dict()),
        None => Ok(None),
    }
}

/// The font name of `/DA`: the string is split only by spaces, the font is the token two before the
/// first `Tf`, if it is a name.
fn da_font(da: &[u8]) -> Option<Vec<u8>> {
    let tokens: Vec<&[u8]> = da.split(|&b| b == b' ').filter(|t| !t.is_empty()).collect();
    let at = tokens.iter().position(|t| *t == b"Tf")?;
    let name = tokens.get(at.checked_sub(2)?)?;
    name.strip_prefix(b"/").map(<[u8]>::to_vec)
}

/// Whether gs finds the `/DA` font: at the field and further along the `/Parent` chain,
/// `/Resources`, then the owner's `/DR` (the node itself, and if it has no `/DR` and `/Parent`,
/// `/AcroForm`); then the page resources. A reference to a missing object is not found.
///
fn widget_font(run: &mut Run<'_, '_>, value: &Value, font: &[u8]) -> Result<bool, Error> {
    let doc = run.it.doc;
    let mut nodes = vec![value.clone()];
    nodes.extend(crate::own_run::parents(run, value)?);
    for node in &nodes {
        let own = node
            .dict()
            .is_some_and(|dict| dict.get(b"DR").is_some() || dict.get(b"Parent").is_some());
        let mut keep = None;
        let host = if own {
            node.dict()
        } else {
            dict_of(run, doc.catalog().get(b"AcroForm"), &mut keep)?
        };
        let Some(host) = host else {
            continue;
        };
        for key in [b"Resources".as_slice(), b"DR"] {
            let mut keep_resources = None;
            let Some(resources) = dict_of(run, host.get(key), &mut keep_resources)? else {
                continue;
            };
            let mut keep_fonts = None;
            let Some(fonts) = dict_of(run, resources.get(b"Font"), &mut keep_fonts)? else {
                continue;
            };
            let found = match fonts.get(font) {
                Some(Object::Ref(id)) => run
                    .memo
                    .fetch(*id)?
                    .is_some_and(|found| !matches!(found.object(), Some(Object::Null))),
                Some(found) => !matches!(found, Object::Null),
                None => false,
            };
            if found {
                return Ok(true);
            }
        }
    }
    let context = run.page_context;
    Ok(run.resolve_in(context, 0, Category::Font, font)?.is_some())
}

/// An inline image `BI … ID … EI` (§8.9.7).
pub(crate) fn inline_image(
    run: &mut Run<'_, '_>,
    content: &Arc<Content>,
    bi: usize,
    step: usize,
) -> Result<(), Error> {
    let limits = run.it.options.limits;
    run.count_operator("page operator limit exceeded", |_| {
        Some(content.pos(bi).stream.id())
    })?;
    run.mended.clear();
    run.tokens = false;
    let bytes: &[u8] = &content.bytes;
    let Some(frame) = run.frame_mut() else {
        return Ok(());
    };
    let leftover = !frame.operands.is_empty();
    frame.clear_operands();
    frame.poisoned = false;
    frame.gs_skip = false;
    frame.unpaired = false;
    let dict_start = frame.pos;
    let in_path = frame.path.open();
    let in_text = frame.text.is_some();
    if leftover {
        run.extra(b"BI", |run| {
            run.content("extra operands before BI (class 2)", bi);
        });
    }
    // The dictionary up to `ID`.
    let Some((id_token, refuses)) = inline_id(content, dict_start) else {
        run.unparsed_work(bytes.len().saturating_sub(dict_start))?;
        if let Some(frame) = run.frame_mut() {
            frame.pos = bytes.len();
        }
        run.past(step, bytes.len());
        run.omitting(
            Some(Omit::whole(Painted::InlineImage, "image_dict")),
            |run| {
                run.repair("inline image without ID (ISO 32000-2 8.9.7)", bi);
            },
        );
        return Ok(());
    };
    let region = bytes
        .get(dict_start..id_token.span.start)
        .unwrap_or_default();
    // Under the gs reading a hexadecimal string with an invalid character in the dictionary is
    // read on as in an operand; a white space before the `>>`, so that the `>` of such a string
    // glued to `ID` reads as in the stream.
    let gs = run.it.gs_reading;
    let mut synthetic = Vec::with_capacity(region.len() + 5);
    synthetic.extend_from_slice(b"<<");
    synthetic.extend_from_slice(region);
    synthetic.extend_from_slice(if gs { b" >>" } else { b">>" });
    let mut dict_lexer = Lexer::new(&synthetic, 0);
    // The dictionary does not pair, read up to the end of the buffer.
    let mut unpaired = false;
    let parsed = match dict_lexer.next() {
        Ok(Some(token)) if token.kind == TokenKind::DictOpen => {
            let read = if gs {
                ifpdf_cos::Object::inline_dict_gs(&mut dict_lexer, token, &limits.operands)
            } else {
                ifpdf_cos::operand(&mut dict_lexer, token, &limits.operands)
            };
            match read {
                Ok((object, warnings)) if dict_lexer.position() == synthetic.len() => {
                    for warning in warnings {
                        let at = warning.offset.unwrap_or(2) + dict_start - 2;
                        if warning.code == "pdf.gs_repair"
                            && warning.text == ifpdf_cos::lexer::DICT_UNPAIRED_ITEM
                        {
                            run.mending(b"BI", "image_dict", |run| {
                                run.unpaired_repair(warning.text, at);
                            });
                        } else if warning.code == "pdf.gs_repair"
                            && warning.text == ifpdf_cos::lexer::DICT_CLOSED_BY_ARRAY_CLOSE
                        {
                            // Class 2.
                            run.content(warning.text, at);
                        } else if warning.code == "pdf.gs_repair"
                            && warning.text == ifpdf_cos::lexer::STRAY_ARRAY_CLOSE
                        {
                            // The class of a stray closer.
                            //
                            run.mending(b"BI", "image_dict", |run| {
                                run.stray_closer(warning.text.to_owned(), at, in_text, false);
                            });
                        } else if warning.code == "pdf.gs_repair" && in_text {
                            //
                            //
                            run.mending(b"BI", "image_dict", |run| {
                                run.unpaired_repair_uncut(warning.text, at);
                            });
                        } else if warning.code == "pdf.gs_repair" {
                            run.mending(b"BI", "image_dict", |run| {
                                run.stop_repair_everywhere(warning.text, at);
                            });
                        } else {
                            run.note(warning.code, warning.text, at);
                        }
                    }
                    Some(object)
                }
                Ok(_) => None,
                Err(error) if error.kind == ifpdf_model::ErrorKind::Limit => {
                    let pos = content.pos(bi);
                    return Err(Error {
                        object: Some(pos.stream.id()),
                        offset: Some(pos.offset as usize),
                        ..error
                    });
                }
                Err(error)
                    if gs
                        && error.message == ifpdf_cos::lexer::DICT_UNPAIRED
                        && dict_lexer.position() == synthetic.len() =>
                {
                    unpaired = true;
                    None
                }
                Err(_) => None,
            }
        }
        _ => None,
    };
    run.charge(crate::run::INLINE_WORK)?;
    // Its elements are work as those of an operand are.
    match &parsed {
        Some(object) => run.charge(crate::read::measure(object).0.saturating_sub(1) as u64)?,
        None => run.unparsed_work(region.len())?,
    }
    let id_end = id_token.span.end;
    let data_start = if bytes.get(id_end).copied().is_some_and(whitespace) {
        id_end + 1
    } else {
        id_end
    };
    let parsed = match parsed {
        Some(Object::Dict(dict)) => Some(without_nulls(dict)),
        _ => None,
    };
    // The end of the image is found by the dictionary the editor reads (`content::inline_dict`):
    // where the one above is another one or refused, by its own count of the data.
    let other = (!gs)
        .then(|| inline_dict(region, &limits.operands))
        .filter(|read| *read != parsed);
    let other_expected = match &other {
        Some(Some(dict)) => run.inline_expected(dict)?,
        _ => None,
    };
    let Some(dict) = parsed else {
        let (dict, expected) = (other.as_ref().and_then(Option::as_ref), other_expected);
        let end = image_end(run, content, refuses, data_start, dict, expected)?.next;
        if let Some(frame) = run.frame_mut() {
            frame.pos = end;
        }
        run.past(step, end);
        if unpaired && !in_path {
            // gs does not draw the image and reads on after its `EI`. In a path not measured.
            // Likewise in a text object, where gs exits 1 under `-dPDFSTOPONERROR` (not a
            // cut).
            //
            let text = "inline image dictionary whose items do not pair: not drawn";
            run.omitting(
                Some(Omit::whole(Painted::InlineImage, "image_dict")),
                |run| {
                    if in_text {
                        run.unpaired_repair_uncut(text, bi);
                    } else {
                        run.unpaired_repair(text, bi);
                    }
                },
            );
        } else {
            run.omitting(
                Some(Omit::whole(Painted::InlineImage, "image_dict")),
                |run| {
                    run.repair("inline image dictionary not parsed", bi);
                },
            );
        }
        return Ok(());
    };
    let filtered = inline_get(&dict, b"F", b"Filter").is_some();
    let filters = match inline_get(&dict, b"F", b"Filter") {
        Some(Object::Name(name)) => vec![name.clone()],
        Some(Object::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Object::Name(name) => Some(name.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let jpx = filters
        .last()
        .is_some_and(|name| name.as_bytes() == b"JPXDecode");
    let image_mask = matches!(
        inline_get(&dict, b"IM", b"ImageMask"),
        Some(Object::Bool(true))
    );
    let width = inline_get(&dict, b"W", b"Width");
    let height = inline_get(&dict, b"H", b"Height");
    let bits = inline_get(&dict, b"BPC", b"BitsPerComponent");
    let mask = inline_get(&dict, b"Mask", b"Mask");
    // E8, E9: as for an XObject.
    let both = image_mask && inline_get(&dict, b"CS", b"ColorSpace").is_some();
    let bpc_one = bits.is_none_or(|found| number(found) == Some(1.0));
    let stencil = image_mask && (!both || (bpc_one && mask.is_none()));
    // The space: a family name, a /ColorSpace resource or an array. A resource is a shared `Arc` of
    // the memory by place, its registration can be remembered; a family and an array are parsed for
    // every `BI`. The refusal and whether the image is not drawn as gs does (a space that does not
    // parse, not a kept kind); a missing resource and `/CS /I` keep refusing (not measured).
    //
    let mut refusal: Option<(String, bool)> = None;
    let mut reading = None;
    let mut shared_space = false;
    // The value parsed itself (an array), apart from `shared_space`, whose meaning is the memory
    // identity.
    let mut written_space = false;
    let mut space: Option<Arc<ColorSpace>> = match inline_get(&dict, b"CS", b"ColorSpace") {
        Some(_) if stencil => None,
        Some(Object::Name(name)) => match name.as_bytes() {
            b"I" | b"Indexed" => {
                refusal = Some(("/CS /I without a base".into(), false));
                None
            }
            other => match device(other, true) {
                Some(space) => Some(Arc::new(space)),
                None => match run.space_named(name, Dangling::Passes)? {
                    Some(Ok((_, Some(read)))) if read.inner => {
                        refusal = Some((ALTERNATE_SEPARATION_IMAGE.into(), true));
                        None
                    }
                    Some(Ok((space, read))) => {
                        shared_space = true;
                        reading = read;
                        Some(space)
                    }
                    Some(Err(text)) => {
                        let drawn = !kept(&text);
                        refusal = Some((text, drawn));
                        None
                    }
                    // gs draws the page without the image.
                    //
                    None => {
                        let text = not_found(Category::ColorSpace, name);
                        refusal = Some((format!("{text}: the image not drawn"), true));
                        None
                    }
                },
            },
        },
        Some(other) => match run
            .parse_looking(Node::Inline(other.clone()), run.it.gs_reading)?
            .0
        {
            Ok((_, Some(read))) if read.inner => {
                refusal = Some((ALTERNATE_SEPARATION_IMAGE.into(), true));
                None
            }
            Ok((space, read)) => {
                written_space = true;
                reading = read;
                Some(space)
            }
            Err(text) => {
                let drawn = !kept(&text);
                refusal = Some((text, drawn));
                None
            }
        },
        None => None,
    };
    let mut extra = Vec::new();
    if let Some(reading) = reading {
        extra.extend(reading.notes.iter().cloned());
        let named = reading.named.iter();
        extra.extend(named.map(|note| named_note("BI", note)));
    }
    if both {
        extra.push(image_mask_space(run.it.gs_stop));
    }
    // A CIE-based space written in the inline image, or an Indexed over one, is outside 8.9.7;
    // drawn, with a `pdf.content` note (R7). A Separation, a DeviceN or an Indexed over one
    // likewise.
    //
    //
    let written = space.as_deref().filter(|_| written_space);
    for (outside, text) in [
        (written.is_some_and(written_cie), INLINE_CIE),
        (written.is_some_and(written_special), INLINE_SPECIAL),
    ] {
        if outside {
            extra.push(DictNote {
                omit: None,
                kind: NoteKind::Content,
                text: text.into(),
            });
        }
    }
    if !stencil && space.is_none() && refusal.is_none() && !jpx {
        // E12: gs draws an inline image without `/ColorSpace` as DeviceRGB.
        space = device(b"DeviceRGB", false).map(Arc::new);
        extra.push(DictNote {
            omit: None,
            kind: NoteKind::Repair,
            text: "inline image without /ColorSpace: DeviceRGB".into(),
        });
    }
    let components = if stencil {
        Some(1usize)
    } else {
        space.as_ref().map(|space| space.components())
    };
    let items = |object: &Object| -> Vec<Option<f64>> {
        match object {
            Object::Array(items) => items.iter().map(number).collect(),
            _ => vec![None],
        }
    };
    let keys = DictKeys {
        width,
        height,
        bits,
        decode: inline_get(&dict, b"D", b"Decode").map(items),
        key: mask.filter(|m| matches!(m, Object::Array(_))).map(items),
        intent: inline_get(&dict, b"Intent", b"Intent"),
        interpolate: inline_get(&dict, b"I", b"Interpolate"),
        abbreviated: Vec::new(),
        beside: Vec::new(),
    };
    let mut checked = check_dict(
        &keys,
        &Shape {
            stencil,
            components,
            jpx,
        },
    );
    checked.notes.extend(extra);
    let width = width.and_then(number).map(|_| checked.width);
    let height = height.and_then(number).map(|_| checked.height);
    let bpc = if stencil {
        Some(1.0)
    } else {
        checked.bits.map(|b| b as f64)
    };
    let components = components.map(|c| c as u128);
    let expected = match (filtered, width, height, bpc, components) {
        _ if other.is_some() => other_expected,
        (false, Some(w), Some(h), Some(b), Some(c))
            if w >= 0.0 && h >= 0.0 && b > 0.0 && w < 1e15 && h < 1e15 =>
        {
            let row = (w as u128 * c * b as u128).div_ceil(8);
            Some(row * h as u128)
        }
        _ => None,
    };
    // The edit scanner goes on at the same place (`content::inline_end`), in every reading.
    let InlineEnd {
        data_end,
        next,
        row,
        cut,
    } = image_end(
        run,
        content,
        refuses,
        data_start,
        other.as_ref().map_or(Some(&dict), Option::as_ref),
        expected,
    )?;
    if let Some(frame) = run.frame_mut() {
        frame.pos = next;
    }
    if row == Row::Unsized {
        run.past(step, next);
    } else {
        let drawn = match row {
            // The operator runs after the image.
            Row::Glued { from, to, skipped } => {
                let operator = quoted(bytes.get(from..to).unwrap_or_default());
                let mut text = format!("inline image ended by EI{operator}: read as EI {operator}");
                if skipped > 0 {
                    text.push_str(&format!(
                        "; {skipped} bytes after the end of its coded data skipped"
                    ));
                }
                Some(text)
            }
            _ if cut => None,
            Row::PastEi => {
                Some("inline image without a filter: W·H bytes taken past EI".to_string())
            }
            Row::Excess(count) if filtered => Some(format!(
                "inline image with a filter: {count} bytes after the end of its coded data skipped"
            )),
            Row::Excess(count) => Some(format!(
                "inline image without a filter: {count} bytes after its W·H bytes skipped"
            )),
            Row::NoEi => {
                Some("inline image without EI: content read on after its W·H bytes".to_string())
            }
            // Short data (`Row::Short`) have the note of the image reader.
            Row::Whole | Row::Short | Row::Missing | Row::Unsized => None,
        };
        if let Some(text) = drawn {
            // An `EI` before the end of the W·H bytes: the operators after it are read as samples,
            // the `EMC` of a hidden section too (ISO 32000-2 8.9.7).
            let lost = (row == Row::PastEi).then(|| {
                Omit::part(Painted::InlineImage, "image_data")
                    .clause("ISO 32000-2 8.9.7")
                    .past_hidden()
            });
            run.omitting(lost, |run| {
                run.mending(b"BI", "image_data", |run| run.drawn_repair(text, bi));
            });
        }
        if row == Row::Missing {
            let omit = Omit::part(Painted::InlineImage, "truncated")
                .clause("ISO 32000-2 8.9.7")
                .past_hidden();
            run.omitting(Some(omit), |run| {
                run.content(
                    "inline image without EI at the end of the stream (class 2)",
                    bi,
                );
            });
        }
        // Inside the rest of a bad hexadecimal string the image shall end at or before the `>` of
        // the string; an image that runs past it is not executed, but one whose `BI` is before
        // the `>` is read whole under the gs reading.
        if run.past_image(step, bi, next) {
            return Ok(());
        }
    }
    if cut || row == Row::Unsized {
        run.omitting(
            Some(Omit::whole(Painted::InlineImage, "image_data")),
            |run| {
                run.repair(
                    if cut {
                        "inline image is cut by a boundary of the /Contents parts"
                    } else {
                        "length of the data of an inline image without a filter is not W·H"
                    },
                    bi,
                );
            },
        );
        return Ok(());
    }
    if let Some((text, drawn)) = refusal {
        run.omitting(Some(Omit::whole(Painted::InlineImage, "colour")), |run| {
            if above_size(&text) {
                // Not drawn, never a stop.
                run.note(
                    crate::BY_STANDARD,
                    format!("BI: colour space: {text}: not drawn"),
                    bi,
                );
            } else if drawn {
                run.drawn_repair(format!("BI: {text}"), bi);
            } else {
                run.repair(format!("BI: {text}"), bi);
            }
        });
        return Ok(());
    }
    if in_path {
        // ISO 32000-2 8.2, Figure 9 allows no inline image here; gs draws it in place silently and
        // keeps the path and a pending `W`.
        run.misplaced(b"BI", |run| {
            run.content(
                "BI inside path construction (Figure 9, class 2): executed, the path stays",
                bi,
            );
        });
    } else if in_text {
        //
        //
        run.misplaced(b"BI", |run| {
            run.content("BI inside a text object: executed (class 2)", bi);
        });
    }
    let at = At { from: bi, to: next };
    run.leave_out(at);
    let filters: Arc<[Name]> = filters.into();
    let filter_features = filter_features(&filters);
    let image = Image {
        dict: Src::Inline(Object::Dict(dict.clone())),
        space,
        width: width.unwrap_or(0.0),
        height: height.unwrap_or(0.0),
        bits: checked.bits,
        masks: Masks {
            stencil,
            color_key: matches!(mask, Some(Object::Array(_))),
            explicit: false,
            soft: false,
            soft_interpolate: false,
        },
        filters,
        filter_features,
        decode: inline_get(&dict, b"D", b"Decode").is_some(),
        interpolate: matches!(
            inline_get(&dict, b"I", b"Interpolate"),
            Some(Object::Bool(true))
        ),
        data: Some(content.span(data_start, data_end)),
        shared_space,
        written_space,
        inline_bytes: Some((content.bytes.clone(), data_start..data_end)),
        notes: checked.notes.into(),
        skip: checked.skip,
        short_table: false,
        default_in_mask: false,
        default_rgb: None,
        default_cmyk: None,
        gray_default_space: None,
        declared_device: None,
        past_ei: match row {
            Row::Glued { skipped, .. } => skipped > 0,
            row => matches!(row, Row::Excess(_) | Row::PastEi | Row::NoEi),
        },
        short_data: row == Row::Short,
    };
    if !run.visible() {
        run.content("inline image in hidden content (class A): not drawn", bi);
        let spans: Vec<_> = run.span(at).into_iter().collect();
        run.paint(PaintKind::Image(&image), &spans);
    } else {
        run.draw_image(&image, at)?;
    }
    run.emit(b"BI", &[Object::Dict(dict)], at);
    run.left();
    Ok(())
}

/// [`inline_end`] with the search state of the current frame; the walk over coded data is work.
fn image_end(
    run: &mut Run<'_, '_>,
    content: &Content,
    refuses: usize,
    data_start: usize,
    dict: Option<&ifpdf_model::Dict>,
    expected: Option<u128>,
) -> Result<InlineEnd, Error> {
    let mut none = EndSearch::default();
    let search = run.frame_mut().map_or(&mut none, |frame| &mut frame.ends);
    let before = search.walked();
    let end = inline_end(content, search, refuses, data_start, dict, expected);
    let walked = search.walked() - before;
    run.charge(walked as u64 / WALKED_PER_WORK)?;
    Ok(end)
}

/// The image filters and the census features for them.
type Filters = (Arc<[Name]>, Arc<[Feature]>);

/// The census features by image filter: without repeats, in order of first appearance; there are at
/// most nine.
fn filter_features(filters: &[Name]) -> Arc<[Feature]> {
    let mut out: Vec<Feature> = Vec::new();
    for filter in filters {
        let feature = match filter.as_bytes() {
            b"FlateDecode" | b"Fl" => Feature::ImageFlate,
            b"LZWDecode" | b"LZW" => Feature::ImageLzw,
            b"DCTDecode" | b"DCT" => Feature::ImageDct,
            b"JPXDecode" => Feature::ImageJpx,
            b"JBIG2Decode" => Feature::ImageJbig2,
            b"CCITTFaxDecode" | b"CCF" => Feature::ImageCcitt,
            b"RunLengthDecode" | b"RL" => Feature::ImageRunLength,
            b"ASCIIHexDecode" | b"AHx" | b"ASCII85Decode" | b"A85" => Feature::ImageAscii,
            _ => continue,
        };
        if !out.contains(&feature) {
            out.push(feature);
        }
    }
    out.into()
}

/// CalRGB or CalGray in the space that the render prepares: the space itself and the alternate
/// Separation and DeviceN. The base of Indexed and of a pattern is walked by `space_features`
/// itself.
fn cal_inside(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::CalGray(_) | ColorSpace::CalRGB(_) => true,
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            cal_inside(alternate)
        }
        _ => false,
    }
}

/// The note of a drawn form whose `/Group` `/S` is not `/Transparency`: gs composites such a
/// form as a group (`table_p3_4`).
const GROUP_IN_D1: &str =
    "by the standard (ISO 32000-2 9.6.4): a transparency group in a d1 glyph is drawn as its shape";
const GROUP_NOT_TRANSPARENCY: &str = "by the standard (ISO 32000-2 Table 94): a /Group whose /S is not /Transparency defines no transparency group, the form's objects are composited directly";

/// The note of an annotation with NoRotate on a rotated page.
const NO_ROTATE_KEPT: &str = "by the standard (ISO 32000-2 12.5.3, Table 167): NoRotate: the appearance keeps its orientation on the rotated page";

/// The inverse of the page rotation `rotate` (0, 90, 180, 270 degrees clockwise, ISO 32000-2
/// Table 31) about the point (`x`, `y`) of default user space: a counterclockwise turn by the same
/// angle (§12.5.3).
fn counter_turn(rotate: u16, x: f64, y: f64) -> Matrix {
    let [a, b, c, d] = match rotate {
        90 => [0.0, 1.0, -1.0, 0.0],
        180 => [-1.0, 0.0, 0.0, -1.0],
        270 => [0.0, -1.0, 1.0, 0.0],
        _ => [1.0, 0.0, 0.0, 1.0],
    };
    Matrix::new([a, b, c, d, x - (a * x + c * y), y - (b * x + d * y)])
}

/// The note of a `Watermark` placed on the target media.
const FIXED_PLACED: &str =
    "by the standard (ISO 32000-2 §12.5.6.22): Watermark /FixedPrint placed on the target media";

/// The note of a `Watermark` whose transformed rectangle R′ has no area.
const FIXED_NO_AREA: &str = "by the standard (ISO 32000-2 §12.5.6.22): Watermark /FixedPrint: the transformed rectangle has no area: not drawn";

/// The `/FixedPrint` entry of a printed `Watermark` (ISO 32000-2 §12.5.6.22, Tables 193 and
/// 194).
enum FixedEntry {
    /// Absent, null, or a reference to an undefined object (§7.3.7, §7.3.10).
    Absent,
    /// The standard is violated: the defect for the note. gs ignores the key silently.
    Broken(&'static str),
    Valid(crate::matrix::FixedPrint),
}

/// Reads the `/FixedPrint` entry of `annotation`. Table 193 makes it a dictionary; Table 194
/// requires `/Type /FixedPrint`, makes `/Matrix` six numbers (the identity by default) and `/H`,
/// `/V` numbers (0 by default). A null entry inside is the absent one (§7.3.7): a null `/Type` is
/// missing, a null `/Matrix`, `/H` or `/V` takes its default.
fn fixed_print_entry(run: &mut Run<'_, '_>, annotation: &Annotation) -> Result<FixedEntry, Error> {
    let not_null =
        |found: Option<Value>| found.filter(|found| !matches!(found.object(), Some(Object::Null)));
    let Some(entry) = not_null(run.key(&annotation.value, b"FixedPrint")?) else {
        return Ok(FixedEntry::Absent);
    };
    if entry.stream().is_some() || entry.dict().is_none() {
        return Ok(FixedEntry::Broken("is not a dictionary"));
    }
    let kind = not_null(run.key(&entry, b"Type")?);
    if !matches!(
        kind.as_ref()
            .and_then(|found| found.object().and_then(Object::as_name)),
        Some(b"FixedPrint")
    ) {
        return Ok(FixedEntry::Broken("has no /Type /FixedPrint"));
    }
    let matrix = if not_null(run.key(&entry, b"Matrix")?).is_none() {
        IDENTITY
    } else {
        match run.numbers_key(&entry, b"Matrix", 6)? {
            Ok(Some(numbers)) => match <[f64; 6]>::try_from(numbers.exact) {
                Ok(matrix) => matrix,
                Err(_) => return Ok(FixedEntry::Broken("/Matrix is not 6 numbers")),
            },
            Ok(None) => IDENTITY,
            Err(()) => return Ok(FixedEntry::Broken("/Matrix is not 6 numbers")),
        }
    };
    let mut offsets = [0.0; 2];
    for (offset, (key, defect)) in offsets.iter_mut().zip([
        (&b"H"[..], "/H is not a number"),
        (&b"V"[..], "/V is not a number"),
    ]) {
        if let Some(found) = not_null(run.key(&entry, key)?) {
            match found.object().and_then(number) {
                Some(value) if value.is_finite() => *offset = value,
                _ => return Ok(FixedEntry::Broken(defect)),
            }
        }
    }
    let [h, v] = offsets;
    Ok(FixedEntry::Valid(crate::matrix::FixedPrint {
        matrix,
        h,
        v,
    }))
}

/// The media of a `Watermark` with `/FixedPrint` whose target media is not known (ISO 32000-2
/// Table 193: relative to the page's `MediaBox`). Media space is pt with its origin at the box's
/// lower left corner: a media point p is the user-space point (llx, lly) + p / `UserUnit`, then
/// `device` ([`crate::Options::device`], which holds the rotation, the box shift and `/UserUnit`
/// once); the sides are the box's times `UserUnit`.
fn media_box_media(page: &ifpdf_model::Page<'_>, device: [f64; 6]) -> crate::TargetMedia {
    let b = page.media_box();
    let unit = page.user_unit();
    let to_user = Matrix::new([1.0 / unit, 0.0, 0.0, 1.0 / unit, b.left, b.bottom]);
    crate::TargetMedia {
        size: [(b.right - b.left) * unit, (b.top - b.bottom) * unit],
        device: to_user.then(&Matrix::new(device)).exact,
    }
}

/// The target media a `Watermark` with `/FixedPrint` is placed on: its sides positive and finite,
/// its matrix and the page device matrix `device` invertible; else none.
fn usable_media(media: Option<crate::TargetMedia>, device: [f64; 6]) -> Option<crate::TargetMedia> {
    let invertible = |m: [f64; 6]| {
        let m = Matrix::new(m);
        m.finite() && m.inverse().is_some()
    };
    media.filter(|media| {
        media
            .size
            .iter()
            .all(|side| side.is_finite() && *side > 0.0)
            && invertible(media.device)
            && invertible(device)
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ifpdf_model::{Category, Document, Name, ObjId, Object, Omitted, Repaired};

    use crate::events::{CellTransparency, Tiling};
    use crate::memo::LOOKS;
    use crate::run::folds::file;
    use crate::{CalFault, Flow, Interpreter, Options, Outcome, Paint, Sink};

    /// The `/BM` of the state at each paint.
    struct Blends(Vec<Object>);

    impl Sink for Blends {
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            self.0.push((*paint.state.blend).clone());
            Flow::Continue
        }

        fn omitted(&mut self, _: Omitted) {}
    }

    /// The state holds the first item of a `/BM` array, null where it is no name, then the
    /// known names, each once, in the order of the file.
    #[test]
    fn blend_array_keeps_its_first_item_and_the_known_names() {
        let content = "/A gs 0 0 9 9 re f /B gs 0 0 9 9 re f";
        let doc = file(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Resources << /ExtGState << /A << /BM [/Foo /CompatibleOverprint /Multiply /Foo /Multiply /Screen] >> /B << /BM [5 /Foo /Multiply] >> >> >> >>".to_owned(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        ]);
        let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
        let page = doc.page(1).unwrap().unwrap();
        let mut blends = Blends(Vec::new());
        interpreter.run(&page, &mut blends).unwrap();
        let name = |name: &str| Object::Name(Name::new(name.as_bytes()));
        assert_eq!(
            blends.0,
            [
                Object::Array(vec![
                    name("Foo"),
                    name("CompatibleOverprint"),
                    name("Multiply"),
                    name("Screen"),
                ]),
                Object::Array(vec![Object::Null, name("Multiply")]),
            ]
        );
    }

    /// One page: the content, the resources, the objects from 5 on.
    fn page(content: &str, resources: &str, objects: &[String]) -> Document {
        let mut bodies = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R /Resources << {resources} >> >>"
            ),
            stream("", content),
        ];
        bodies.extend_from_slice(objects);
        file(&bodies)
    }

    fn stream(keys: &str, data: &str) -> String {
        let length = data.len();
        format!("<< {keys} /Length {length} >>\nstream\n{data}\nendstream")
    }

    /// The events of a run: the paints, the numbers among them of those left out and of those
    /// repaired, the texts of both, the classes of the cells.
    #[derive(Default)]
    struct Seen {
        paints: usize,
        left: Vec<usize>,
        mended: Vec<usize>,
        texts: BTreeSet<String>,
        cells: Vec<CellTransparency>,
    }

    impl Sink for Seen {
        fn paint(&mut self, _: &Paint<'_>) -> Flow {
            self.paints += 1;
            Flow::Continue
        }

        // The record of a paint follows its event.
        fn omitted(&mut self, record: Omitted) {
            self.left.push(self.paints);
            self.texts.insert(record.text);
        }

        fn takes_repairs(&self) -> bool {
            true
        }

        fn repaired(&mut self, record: Repaired) {
            self.mended.push(self.paints);
            self.texts.insert(record.text.to_string());
        }

        fn tiles(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
            self.cells.push(tiling.transparency);
            Some(0)
        }
    }

    /// A run of the page of `doc` under the gs reading; [`LOOKS`] holds its looks.
    fn run(doc: &Document) -> (Outcome, Seen) {
        let mut interpreter = Interpreter::new(doc, Options::default()).unwrap().value;
        interpreter.set_gs_reading(true);
        let page = doc.page(1).unwrap().unwrap();
        let mut seen = Seen::default();
        LOOKS.with(|looks| looks.borrow_mut().clear());
        let outcome = interpreter.run(&page, &mut seen).unwrap();
        (outcome, seen)
    }

    /// The looks of `kind` at the object `number` in the last run.
    fn looks(kind: &str, number: u32, category: Option<Category>) -> usize {
        let look = (kind, ObjId::new(number, 0), category);
        LOOKS.with(|looks| {
            looks
                .borrow()
                .iter()
                .filter(|found| **found == look)
                .count()
        })
    }

    /// A Cal dictionary is read once for all its paints, and its answer serves neither another
    /// dictionary of the object nor the other family.
    #[test]
    fn a_cal_dictionary_is_read_once_a_run() {
        let fill = "0 0 1 1 re f ";
        let content = format!("/A cs {}", fill.repeat(50));
        let doc = page(
            &content,
            "/ColorSpace << /A [/CalRGB 5 0 R] >>",
            &["<< /WhitePoint [1 1 1] >>".to_owned()],
        );
        let (_, seen) = run(&doc);
        assert_eq!((seen.paints, seen.left), (50, vec![]));
        assert_eq!(looks("cal", 5, None), 1);

        let turns =
            |first: char, second: char| format!("/{first} cs {fill} /{second} cs {fill}").repeat(2);
        let spaces =
            "<< /A [/CalRGB << /WhitePoint [1 1 1] >>] /B [/CalRGB << /WhitePoint [1 1] >>] >>";
        let doc = page(&turns('A', 'B'), "/ColorSpace 5 0 R", &[spaces.to_owned()]);
        let (_, seen) = run(&doc);
        assert_eq!((seen.paints, seen.left), (4, vec![2, 4]));

        // Without `/WhitePoint` a CalRGB is left out (Table 63) and a CalGray is drawn (Table 62).
        let texts = BTreeSet::from([
            CalFault::NoWhite.note().to_owned(),
            crate::space::CALGRAY_NO_WHITE.to_owned(),
        ]);
        for (content, rgb, gray) in [
            (turns('A', 'B'), vec![1, 3], vec![2, 4]),
            (turns('B', 'A'), vec![2, 4], vec![1, 3]),
        ] {
            let spaces = "/ColorSpace << /A [/CalRGB 5 0 R] /B [/CalGray 5 0 R] >>";
            let doc = page(&content, spaces, &["<< /BlackPoint [0 0 0] >>".to_owned()]);
            let (_, seen) = run(&doc);
            assert_eq!((seen.left, seen.mended), (rgb, gray));
            assert_eq!(seen.texts, texts);
        }
    }

    /// A tiling cell with `resources`.
    fn cell(resources: &str) -> String {
        let keys = "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9";
        stream(
            &format!("{keys} /Resources << {resources} >>"),
            "0 0 5 5 re f",
        )
    }

    /// The class of a cell is read once for all its paints, and a shared sub-dictionary once
    /// for all its cells; each cell keeps its own class.
    #[test]
    fn the_class_of_a_cell_is_read_once_a_run() {
        let fill = "0 0 1 1 re f ";
        let own = cell("/ExtGState << /G << /ca 1 >> >> /XObject << /X 6 0 R >>");
        let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray";
        let doc = page(
            &format!("/Pattern cs /P scn {}", fill.repeat(50)),
            "/Pattern << /P 5 0 R >>",
            &[own, stream(image, "a")],
        );
        let (_, seen) = run(&doc);
        assert_eq!(seen.cells, [CellTransparency::None; 50]);
        for category in [Category::ExtGState, Category::XObject] {
            assert_eq!(looks("entries", 5, Some(category)), 1, "{category:?}");
        }

        let paint = |count: usize| {
            let content: String = (0..count).map(|at| format!("/P{at} scn {fill}")).collect();
            let listed: String = (0..count)
                .map(|at| format!("/P{at} {} 0 R ", 6 + at))
                .collect();
            (
                format!("/Pattern cs {content}"),
                format!("/Pattern << {listed} >>"),
            )
        };
        let (content, resources) = paint(20);
        let mut objects = vec!["<< /G << /ca 0.5 >> >>".to_owned()];
        objects.extend(vec![cell("/ExtGState 5 0 R"); 20]);
        let (_, seen) = run(&page(&content, &resources, &objects));
        assert_eq!(seen.cells, [CellTransparency::Alpha; 20]);
        assert_eq!(looks("entries", 5, Some(Category::ExtGState)), 1);

        let (content, resources) = paint(3);
        let objects = [
            "<< /G << /BM /Multiply >> >>".to_owned(),
            cell("/ExtGState 5 0 R"),
            cell("/ExtGState << /G << /ca 0.5 >> >>"),
            cell("/XObject 5 0 R"),
        ];
        let twice = content.repeat(2);
        let classes = [
            CellTransparency::Blend,
            CellTransparency::Alpha,
            CellTransparency::None,
        ];
        let (_, seen) = run(&page(&twice, &resources, &objects));
        assert_eq!(seen.cells, [classes, classes].concat());
    }

    /// The filters of a form that is not drawn are gone through once.
    #[test]
    fn the_filters_of_an_undrawn_form_are_read_once() {
        let form = "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Filter [/AHx /Foo]";
        let doc = page(
            &"/F Do ".repeat(20),
            "/XObject << /F 5 0 R >>",
            &[stream(form, "00>")],
        );
        let (outcome, seen) = run(&doc);
        assert_eq!((seen.paints, seen.left), (0, vec![0; 20]));
        assert_eq!(looks("filter", 5, None), 1);
        // One for each place, up to the cap of equal texts.
        assert!(outcome.repairs.len() > 1);
        for note in &outcome.repairs {
            let text = "Do: form with filter /Foo: the form is not drawn";
            assert!(note.text.starts_with(text), "{}", note.text);
        }
    }
}
