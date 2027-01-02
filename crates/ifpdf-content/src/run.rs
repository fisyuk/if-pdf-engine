//! A page run: its own stack of regions instead of Rust recursion, tokens, the operand stack,
//! inline images, entering and leaving regions.
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::sync::Arc;

use ifpdf_cos::lexer::{
    BEYOND_F64, DICT_CLOSED_BY_ARRAY_CLOSE, DICT_UNPAIRED, DICT_UNPAIRED_ITEM, GsNumber, GsWord,
    HEX_ITEM, INTEGER_AS_REAL, LONG_NUMBER, Lexer, NUMBER_DROPPED, REFERENCE_BEYOND, Token,
    TokenKind, UNCLOSED,
};
use ifpdf_model::{
    Annotation, AnnotationChoice, Error, ErrorKind, ObjId, Object, Omitted, Page, Painted, Rect,
    Value, Warning,
};

use crate::census::Feature;
use crate::color::{ColorSpace, Src};
use crate::content::{Content, EndSearch};
use crate::events::{
    Caller, Flow, Operator, Outer, Paint, PaintKind, PaintLayers, Scope, Sink, Span,
};
use crate::font::{Font, Glyph};
use crate::force::Dropped;
use crate::inks::Registrar;
use crate::left_out::LeftOut;
use crate::matrix::Matrix;
use crate::memo::{IccRead, Memo, limit};
use crate::read::{FREE, Reads};
use crate::repairs::Cause;
use crate::state::{Clip, FillRule, GState, Group, Path, Segment, SoftMask};
use crate::{Inks, Interpreter, Outcome, Spent};

/// The largest number of operands on the stack: enough for `scn` with 64 colourants and a name.
pub(crate) const OPERANDS: usize = 128;

/// The nesting of forms at which gs refuses (P1): 511 draws, 512 does not.
const GS_FORMS: usize = 512;

/// A byte segment of the frame's stream.
#[derive(Clone, Copy, Debug)]
pub(crate) struct At {
    pub(crate) from: usize,
    pub(crate) to: usize,
}

/// The region level.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Level {
    Page,
    Form,
    Pattern,
    Glyph,
    Mask,
    Annotation,
}

/// The execution mode, inherited by nested regions.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Mode {
    /// Inside a soft mask group: spot colourants are not registered (§11.6.5.2).
    pub(crate) mask: bool,
    /// A `d1` glyph: the colour does not apply (§9.6.5).
    pub(crate) d1: bool,
    /// A cell of an uncoloured pattern: the colour does not apply (§8.6.8).
    pub(crate) uncolored: bool,
    /// There is no drawing (G: SG9).
    pub(crate) paint_off: bool,
}

/// The region data for `enter` and `leave`.
pub(crate) enum ScopeData<'d> {
    Page {
        group: Option<Group>,
    },
    Form {
        form: Value,
        matrix: Matrix,
        bbox: Rect,
        group: Option<Group>,
        caller: Box<Caller>,
    },
    Pattern {
        pattern: Value,
        matrix: Matrix,
        tile: Option<crate::events::TileAt>,
        outer: Outer,
        records_only: bool,
    },
    Glyph {
        font: Value,
        code: u32,
        render: u8,
        outer: Outer,
    },
    SoftMask {
        mask: Arc<SoftMask>,
        matrix: Matrix,
        bbox: Rect,
        clip: Arc<Clip>,
        group: Option<Group>,
    },
    Annotation {
        annotation: Box<Annotation>,
        matrix: Matrix,
        _page: std::marker::PhantomData<&'d ()>,
    },
}

impl ScopeData<'_> {
    pub(crate) fn view(&self) -> Scope<'_> {
        match self {
            ScopeData::Page { group } => Scope::Page {
                group: group.as_ref(),
            },
            ScopeData::Form {
                form,
                matrix,
                bbox,
                group,
                caller,
            } => Scope::Form {
                form,
                matrix: *matrix,
                bbox: *bbox,
                group: group.as_ref(),
                caller,
            },
            ScopeData::Pattern {
                pattern,
                matrix,
                tile,
                outer,
                records_only,
            } => Scope::Pattern {
                pattern,
                matrix: *matrix,
                tile: *tile,
                outer,
                records_only: *records_only,
            },
            ScopeData::Glyph {
                font,
                code,
                render,
                outer,
            } => Scope::Glyph {
                font,
                code: *code,
                render: *render,
                outer,
            },
            ScopeData::SoftMask {
                mask,
                matrix,
                bbox,
                clip,
                group,
            } => Scope::SoftMask {
                mask,
                matrix: *matrix,
                bbox: *bbox,
                clip,
                group: group.as_ref(),
            },
            ScopeData::Annotation {
                annotation, matrix, ..
            } => Scope::Annotation {
                annotation,
                matrix: *matrix,
            },
        }
    }
}

/// The current path: the operand numbers, the spans of its own operators (decision 5).
#[derive(Default)]
pub(crate) struct PathBuild {
    pub(crate) path: Path,
    pub(crate) current: Option<(f64, f64)>,
    pub(crate) start: Option<(f64, f64)>,
    pub(crate) clip: Option<FillRule>,
    pub(crate) spans: Vec<Span>,
    /// The repeats of `W`/`W*` in this path: each is a segment, otherwise the spans grow without a
    /// limit.
    pub(crate) repeats: usize,
    /// The first construction operator of this path that was skipped: the paint that consumes
    /// the path births its record.
    pub(crate) skipped: Option<PathSkip>,
    /// The first operand of this path's operators that was read another way.
    pub(crate) repaired: Option<Arc<crate::repairs::Mark>>,
}

/// A path construction operator skipped: its reason and the note born at it.
pub(crate) struct PathSkip {
    pub(crate) reason: &'static str,
    /// [`Omit::family`].
    pub(crate) family: Option<&'static str>,
    pub(crate) code: &'static str,
    pub(crate) text: String,
    pub(crate) at: usize,
}

impl PathBuild {
    /// Whether a construction is going on: there are segments or a clip is waiting.
    pub(crate) fn open(&self) -> bool {
        !self.path.segments.is_empty() || self.clip.is_some()
    }

    /// Whether a painting operator would have something to paint: a segment besides `m` and `h`,
    /// and no `W` or `W*` waiting.
    fn unpainted(&self) -> bool {
        self.clip.is_none()
            && self
                .path
                .segments
                .iter()
                .any(|segment| !matches!(segment, Segment::Move(..) | Segment::Close))
    }
}

/// The glyphs of a text clip up to `ET`: in pieces of at most `CHUNK`, without doubling the whole
/// list; the `Clip::Text` node is assembled from the pieces without a second full copy (bombs A6:
/// 2^22 glyphs is 470 MB, the peak is not twice that). A piece grows by an ordinary `push`: a
/// preallocated capacity cost about 7 MB per text object with a clip glyph.
///
#[derive(Default)]
pub(crate) struct ClipGlyphs {
    chunks: Vec<Vec<(Arc<Font>, Glyph)>>,
    len: usize,
}

/// Glyphs in a piece.
const CHUNK: usize = 65_536;

impl ClipGlyphs {
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn push(&mut self, entry: (Arc<Font>, Glyph)) {
        match self.chunks.last_mut() {
            Some(chunk) if chunk.len() < CHUNK => chunk.push(entry),
            _ => self.chunks.push(vec![entry]),
        }
        self.len += 1;
    }

    /// The clip node: an `Arc` of the needed length is filled one element at a time, and the pieces
    /// already read are released on the way (an exact-length iterator).
    pub(crate) fn into_arc(self) -> Arc<[(Arc<Font>, Glyph)]> {
        let len = self.len;
        let mut source = self.chunks.into_iter().flatten();
        let filler = source.next();
        let Some(first) = filler else {
            return Arc::from(Vec::new());
        };
        let spare = first.clone();
        let mut first = Some(first);
        (0..len)
            .map(|_| {
                first
                    .take()
                    .or_else(|| source.next())
                    .unwrap_or_else(|| spare.clone())
            })
            .collect()
    }
}

/// A text object `BT … ET`.
#[derive(Default)]
pub(crate) struct TextObject {
    /// The glyphs of a text clip up to `ET`.
    pub(crate) clip: ClipGlyphs,
    /// Whether a clip mode `Tr` 4–7 was set in this object.
    pub(crate) clipping: bool,
    /// A visible glyph of a font that is not Type 3 was shown: a change `Tr` 4–7 → 0–3 after it is
    /// a gs complaint.
    pub(crate) shown: bool,
    /// The items of the standard by which the text position departed from the gs position since the
    /// last setting of Tm from Tlm: the next visible glyph stands not where it does in gs (all
    /// items).
    pub(crate) moved: crate::text::Clauses,
    /// A `BT` was met inside this object and its `ET` is pending: that `ET` clears the mark and
    /// ends nothing, the next one ends the object.
    ///
    pub(crate) nested: bool,
}

/// The continuation after a nested region.
pub(crate) enum Cont<'d> {
    /// A text show: the elements, the position, the operator for the event at the end.
    Show(Box<crate::text::Show>),
    /// The pattern cells after drawing.
    Cells(Vec<crate::ops::Cell<'d>>),
    /// The stroke `B`, `b` after the tiles of a fill with a tiling pattern.
    Late(Box<crate::ops::LateStroke>),
    /// The printable annotations after the page content.
    Annotations(usize),
    /// The pieces of an own appearance left to run, each after the previous one leaves.
    ///
    Pieces(Box<crate::own_run::OwnPieces<'d>>),
}

/// The key of skipping a repeat in `inks` (decision 9). It is opened opaque: the event sink builds
/// it with [`ScopeKey::call`]; the print pass of `ifpdf-inks` takes the same key as the census.
///
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ScopeKey {
    pub(crate) level: Level,
    pub(crate) object: ObjId,
    pub(crate) code: u32,
    /// A frame without its own `/Resources`: the context of the frame and the gs context if it is
    /// not the page: F2 from F1 and from F1′ with different resources are different keys,
    /// otherwise the skip would carry away the Ts6 count and the finds at the callers.
    ///
    pub(crate) inherited: Option<(usize, Option<usize>)>,
    pub(crate) visible: bool,
    pub(crate) mode: Mode,
    pub(crate) fill: Option<(Option<ObjId>, usize)>,
    pub(crate) stroke: Option<(Option<ObjId>, usize)>,
    pub(crate) font: Option<usize>,
    pub(crate) size: bool,
    pub(crate) scale: bool,
    /// `Tc` or `Tw` is not 0: a show at size 0 or `Tz 0` then moves the position, and its
    /// `pdf.by_standard` note depends on it.
    pub(crate) spacing: bool,
    /// Beyond decision 9, what the features and the warnings of a repeat depend on: the colour
    /// families, the `Tr` mode, the degeneracy of the CTM.
    pub(crate) spaces: (&'static str, &'static str),
    pub(crate) render: u8,
    pub(crate) singular: bool,
    /// Only for the census ([`Repeats::Census`]): what else the facts of the repeat events depend
    /// on. For `inks` and `run` it is `None`: the `inks` key by content stays as before. On the
    /// heap: for `inks` and `separate` the field takes one pointer.
    ///
    pub(crate) census: Option<Box<CensusKey>>,
    /// The starts of the patterns of the fill and stroke colour, recursively ([`starts`]): the cell
    /// of such a colour is built from the start of the pattern, not from the drawing state. `None`
    /// means there are no patterns with a start in the colour.
    pub(crate) starts: Option<Box<[StartKey]>>,
    /// For the fill and the stroke of the state and of each of its [`starts`], the index in them of
    /// the start of its pattern, [`NO_START`] for a colour without one: two states with equal starts
    /// can hold their patterns from different ones, whose cells begin with other colours. `None` as
    /// in `starts`.
    pub(crate) links: Option<Box<[usize]>>,
}

/// The units of [`crate::Limits::work`] for each of the [`starts`] of a region's key: the key goes
/// through them before it is known that the region repeats. Measured (M3): 57 to 68 ns a start, and
/// a unit is about 25 ns ([`CANCEL_POLL`]).
const START_WORK: u64 = 3;

/// The link of a colour without a pattern.
const NO_START: usize = usize::MAX;

/// [`ScopeKey::links`] of `state`, whose [`starts`] are `starts`.
fn links(state: &GState<'_>, starts: &[&GState<'_>]) -> Box<[usize]> {
    // By address: with deep patterns a search for each colour would grow as their square.
    let places: BTreeMap<usize, usize> = (starts.iter().enumerate())
        .map(|(index, start)| (std::ptr::from_ref(*start) as usize, index))
        .collect();
    let link = |color: &crate::color::Color<'_>| {
        let start = std::ptr::from_ref(&*color.pattern.as_ref()?.start) as usize;
        places.get(&start).copied()
    };
    std::iter::once(state)
        .chain(starts.iter().copied())
        .flat_map(|state| [link(&state.fill), link(&state.stroke)])
        .map(|link| link.unwrap_or(NO_START))
        .collect()
}

/// The repeat key fields that [`ScopeKey::of`] reads from the state, for the start of a colour
/// pattern: the number and context of the patterns, the space families, the font address, `size`,
/// `scale`, `spacing`, `Tr`, the degeneracy of the CTM. There are no colour values, as in
/// [`ScopeKey`].
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct StartKey {
    fill: Option<(Option<ObjId>, usize)>,
    stroke: Option<(Option<ObjId>, usize)>,
    font: Option<usize>,
    size: bool,
    scale: bool,
    spacing: bool,
    spaces: (&'static str, &'static str),
    render: u8,
    singular: bool,
}

/// The repeat key field `spacing`: `Tc` or `Tw` is not 0.
fn spacing(state: &GState<'_>) -> bool {
    state.text.char_spacing != 0.0 || state.text.word_spacing != 0.0
}

/// The number and context of a colour pattern: a repeat key field.
fn pattern_field(color: &crate::color::Color<'_>) -> Option<(Option<ObjId>, usize)> {
    color
        .pattern
        .as_ref()
        .map(|pattern| (pattern.id, pattern.context))
}

impl StartKey {
    fn of(state: &GState<'_>) -> StartKey {
        StartKey {
            fill: pattern_field(&state.fill),
            stroke: pattern_field(&state.stroke),
            font: state
                .text
                .font
                .as_ref()
                .map(|font| Arc::as_ptr(font) as usize),
            size: state.text.size != 0.0,
            scale: state.text.scale != 0.0,
            spacing: spacing(state),
            spaces: (state.fill.space.family(), state.stroke.space.family()),
            render: state.text.render,
            singular: state.ctm.singular(),
        }
    }
}

/// The starts of the fill and stroke colour patterns of `state` and, recursively, of the colour
/// patterns in those starts, without repeats by address, in walk order. A pattern start is the
/// start of a frame that is still on the run stack: there are at most as many as the run depth.
///
pub(crate) fn starts<'a, 'd>(state: &'a GState<'d>) -> Vec<&'a GState<'d>> {
    let mut out: Vec<&'a GState<'d>> = Vec::new();
    // The common case is a colour without a pattern: no allocation.
    if state.fill.pattern.is_none() && state.stroke.pattern.is_none() {
        return out;
    }
    let mut seen = BTreeSet::new();
    let mut stack = vec![state];
    while let Some(current) = stack.pop() {
        for color in [&current.fill, &current.stroke] {
            if let Some(pattern) = &color.pattern {
                let start: &'a GState<'d> = &pattern.start;
                if seen.insert(std::ptr::from_ref(start) as usize) {
                    out.push(start);
                    stack.push(start);
                }
            }
        }
    }
    out
}

impl ScopeKey {
    /// The fields of the key by the state `state` of the calling frame (decision 9 and beyond it),
    /// without the census field: one place for the key of the run ([`Run::key_for`], a mask group)
    /// and the key of the sink ([`ScopeKey::call`]).
    pub(crate) fn of(
        level: Level,
        object: ObjId,
        code: u32,
        inherited: Option<usize>,
        visible: bool,
        mode: Mode,
        state: &GState<'_>,
    ) -> ScopeKey {
        let pattern = pattern_field;
        let starts = starts(state);
        ScopeKey {
            level,
            object,
            code,
            inherited: inherited.map(|context| (context, None)),
            visible,
            mode,
            fill: pattern(&state.fill),
            stroke: pattern(&state.stroke),
            font: state
                .text
                .font
                .as_ref()
                .map(|font| Arc::as_ptr(font) as usize),
            size: state.text.size != 0.0,
            scale: state.text.scale != 0.0,
            spacing: spacing(state),
            spaces: (state.fill.space.family(), state.stroke.space.family()),
            render: state.text.render,
            singular: state.ctm.singular(),
            census: None,
            links: (!starts.is_empty()).then(|| links(state, &starts)),
            starts: (!starts.is_empty()).then(|| starts.into_iter().map(StartKey::of).collect()),
        }
    }

    /// The key of the repeat of a form for the event sink by the `Do` operator: `state` and
    /// `visible` of the event, `mask` is a call inside a soft mask group (`Mode::mask`). The fields
    /// are the same as in the key of the run of the form ([`ScopeKey::of`]); the form object and
    /// the chain of the caller are not yet known at `Do`: the sink holds them (here object 0, no
    /// chain). The numbers of the colour patterns and the address of the font are within the run of
    /// one page.
    pub fn call(state: &GState<'_>, visible: bool, mask: bool) -> ScopeKey {
        let mode = Mode {
            mask,
            ..Mode::default()
        };
        ScopeKey::of(Level::Form, ObjId::new(0, 0), 0, None, visible, mode, state)
    }

    /// An estimate of the bytes of the key in `never` and `done` for `held`: the entry of the set
    /// (`3 × ENTRY`), but not less than the key itself and its [`CensusKey`] on the heap. For
    /// `inks` the key is smaller than the entry, the estimate is as before.
    ///
    fn held(&self) -> usize {
        let census = self.census.as_ref().map_or(0, |census| {
            // Without the values the estimate is that of a key without the field.
            let values = census.values.as_ref().map_or(0, |values| {
                std::mem::size_of::<Option<Box<ValuesKey>>>()
                    + std::mem::size_of::<ValuesKey>()
                    + 2 * std::mem::size_of_val(values.words())
            });
            std::mem::size_of::<CensusKey>() - std::mem::size_of::<Option<Box<ValuesKey>>>()
                + values
                + census.starts.len() * std::mem::size_of::<CensusStart>()
        });
        let starts = self
            .starts
            .as_ref()
            .map_or(0, |starts| starts.len() * std::mem::size_of::<StartKey>())
            + (self.links.as_ref()).map_or(0, |links| std::mem::size_of_val(&**links));
        (std::mem::size_of::<ScopeKey>() + census + starts).max(3 * crate::memo::ENTRY)
    }
}

impl ValuesKey {
    fn words(&self) -> &[u128] {
        self.words.0.as_deref().unwrap_or_default()
    }
}

impl ScopeKey {
    /// The words of the key ([`Words`]); none without them.
    fn words(&self) -> &[u128] {
        let values = self.census.as_ref().and_then(|key| key.values.as_ref());
        values.map_or(&[], |values| values.words())
    }
}

/// The repeat skip mode of a run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Repeats {
    /// A full run: the repeats are executed.
    Run,
    /// Colourants: a skip by the key of decision 9.
    Inks,
    /// Census: a skip by the key of decision 9 and [`CensusKey`].
    Census,
}

/// The census key fields: the signature of the fill and stroke space, the root of the region,
/// 'inside a Type 3 glyph shown in `Tr 3`/`Tr 7`'.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct CensusKey {
    pub(crate) fill: Signature,
    pub(crate) stroke: Signature,
    /// The region root is an annotation, not a page.
    pub(crate) annotation: bool,
    /// The calling frame is inside a Type 3 glyph shown in `Tr 3`/`Tr 7`.
    pub(crate) glyph_hidden: bool,
    /// The fill and stroke patterns without an object number: [`ScopeKey`] has only `(id,
    /// context)` of a pattern, one for all direct patterns of a resource dictionary.
    pub(crate) direct: [Option<DirectPattern>; 2],
    /// The same facts of the colour pattern starts, in the order of [`starts`].
    ///
    pub(crate) starts: Vec<CensusStart>,
    /// The halftone in effect at the region's entry, under [`crate::CensusDetail::Halftone`] and
    /// [`crate::CensusDetail::Placement`]; `None` under `Base`.
    pub(crate) halftone: Option<HalftoneKey>,
    /// The layer context at the region's entry, an index of the run's layer sets, under
    /// [`crate::Interpreter::set_census_layers`]; 0 without it.
    pub(crate) layers: u32,
    /// Under [`crate::Interpreter::set_census_values`]; `None` without it.
    pub(crate) values: Option<Box<ValuesKey>>,
}

/// What the census key has under [`crate::Interpreter::set_census_values`].
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct ValuesKey {
    words: Words,
}

/// The answers of [`crate::Sink::inherited`] for the state of a key and each of its [`starts`],
/// `None` until they are asked. The key carries them and does not compare them: a region is
/// skipped when they are within the union of those it ran under ([`Done::words`]). Compared, they
/// would multiply the runs at every level of nested forms.
#[derive(Clone, Debug)]
struct Words(Option<Box<[u128]>>);

impl PartialEq for Words {
    fn eq(&self, _: &Words) -> bool {
        true
    }
}

impl Eq for Words {}

impl PartialOrd for Words {
    fn partial_cmp(&self, other: &Words) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Words {
    fn cmp(&self, _: &Words) -> std::cmp::Ordering {
        std::cmp::Ordering::Equal
    }
}

/// What the runs of a region under one key left for its repeats.
#[derive(Clone, Debug)]
pub(crate) struct Done {
    /// The [`Frame::id`] of the frame whose `leave` inserted it.
    number: u64,
    /// The union of the words the region ran under, one per state; empty without them.
    words: Box<[u128]>,
}

impl Done {
    /// Every bit of `words` was in a run.
    fn covers(&self, words: &[u128]) -> bool {
        let mut pairs = words.iter().zip(&self.words);
        words.len() == self.words.len() && pairs.all(|(word, union)| word & !union == 0)
    }

    fn grow(&mut self, words: &[u128]) {
        for (union, word) in self.words.iter_mut().zip(words) {
            *union |= word;
        }
    }
}

/// The census key fields of the start of a colour pattern.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct CensusStart {
    fill: Signature,
    stroke: Signature,
    direct: [Option<DirectPattern>; 2],
    /// As [`CensusKey::halftone`], of the start: a shading pattern without its own `/HT` takes it
    /// (ISO 32000-2 Table 75).
    halftone: Option<HalftoneKey>,
}

/// A pattern without an object number, compared by the address of its object; the value is held so
/// the address is not reused.
#[derive(Clone, Debug)]
pub(crate) struct DirectPattern(Value);

impl DirectPattern {
    /// Those of the fill and the stroke of `state`.
    fn of(state: &GState<'_>) -> [Option<DirectPattern>; 2] {
        [&state.fill, &state.stroke].map(|color| {
            let pattern = color.pattern.as_ref()?;
            (pattern.id.is_none()).then(|| DirectPattern(pattern.pattern.clone()))
        })
    }

    fn address(&self) -> usize {
        address(&self.0)
    }
}

impl PartialEq for DirectPattern {
    fn eq(&self, other: &DirectPattern) -> bool {
        self.address() == other.address()
    }
}

impl Eq for DirectPattern {}

impl PartialOrd for DirectPattern {
    fn partial_cmp(&self, other: &DirectPattern) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DirectPattern {
    fn cmp(&self, other: &DirectPattern) -> std::cmp::Ordering {
        self.address().cmp(&other.address())
    }
}

/// The address of the object of a value.
fn address(value: &Value) -> usize {
    value
        .object()
        .map_or(0, |object| std::ptr::from_ref(object) as usize)
}

/// The identity of the halftone in effect: not the `Arc` of the device parameters, of
/// which every `gs` with a device key builds a new one.
#[derive(Clone, Debug)]
pub(crate) enum HalftoneKey {
    /// No `/HT` set, or the name `/Default`.
    Default,
    /// An indirect halftone: its object.
    Object(ObjId),
    /// A direct halftone: compared by the address of its object; the value is held so the address
    /// is not reused.
    Direct(Value),
}

impl HalftoneKey {
    pub(crate) fn of(halftone: Option<&Value>) -> HalftoneKey {
        let Some(value) = halftone else {
            return HalftoneKey::Default;
        };
        // The name first: an indirect `/Default` is the default too.
        match (value.object(), value.id()) {
            (Some(Object::Name(name)), _) if name.as_bytes() == b"Default" => HalftoneKey::Default,
            (_, Some(id)) => HalftoneKey::Object(id),
            _ => HalftoneKey::Direct(value.clone()),
        }
    }

    fn rank(&self) -> (u8, u32, u16, usize) {
        match self {
            HalftoneKey::Default => (0, 0, 0, 0),
            HalftoneKey::Object(id) => (1, id.num, id.r#gen, 0),
            HalftoneKey::Direct(value) => (2, 0, 0, address(value)),
        }
    }
}

impl PartialEq for HalftoneKey {
    fn eq(&self, other: &HalftoneKey) -> bool {
        self.rank() == other.rank()
    }
}

impl Eq for HalftoneKey {}

impl PartialOrd for HalftoneKey {
    fn partial_cmp(&self, other: &HalftoneKey) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HalftoneKey {
    fn cmp(&self, other: &HalftoneKey) -> std::cmp::Ordering {
        self.rank().cmp(&other.rank())
    }
}

/// The colour space signature for the census key: the comparison is O(1), without a walk over
/// names.
#[derive(Clone, Debug)]
pub(crate) enum Signature {
    /// A space without colourant names: the family and the number of components (`/N` of ICCBased),
    /// for Indexed and Pattern also the family and the number of components of the final base; and
    /// the profile object of an ICCBased one, of the final base too: whether a colour is of the
    /// output intent's profile decides the inks it marks.
    Fields {
        family: &'static str,
        components: usize,
        base: Option<(&'static str, usize)>,
        profile: Option<ObjId>,
    },
    /// Separation, DeviceN and Indexed or Pattern with such a base: the address of the space's
    /// `Arc`: the memory by place gives one `Arc` per object per run, and the key holds the `Arc`,
    /// so the address is not reused.
    Named(Arc<ColorSpace>),
}

impl Signature {
    pub(crate) fn of(space: &Arc<ColorSpace>) -> Signature {
        let mut leaf: &ColorSpace = space;
        loop {
            match leaf {
                ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => {
                    return Signature::Named(space.clone());
                }
                ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                    leaf = base;
                }
                _ => break,
            }
        }
        let base = (!std::ptr::eq(leaf, &**space)).then(|| (leaf.family(), leaf.components()));
        let profile = match leaf {
            ColorSpace::IccBased {
                profile: Src::Value(value),
                ..
            } => value.id(),
            _ => None,
        };
        Signature::Fields {
            family: space.family(),
            components: space.components(),
            base,
            profile,
        }
    }

    fn rank(&self) -> Rank {
        match self {
            Signature::Fields {
                family,
                components,
                base,
                profile,
            } => (0, family, *components, *base, *profile, 0),
            Signature::Named(space) => (1, "", 0, None, None, Arc::as_ptr(space) as usize),
        }
    }
}

/// The signature order: the kind, the fields, the profile, the `Arc` address.
type Rank = (
    u8,
    &'static str,
    usize,
    Option<(&'static str, usize)>,
    Option<ObjId>,
    usize,
);

impl PartialEq for Signature {
    fn eq(&self, other: &Signature) -> bool {
        self.rank() == other.rank()
    }
}

impl Eq for Signature {}

impl PartialOrd for Signature {
    fn partial_cmp(&self, other: &Signature) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Signature {
    fn cmp(&self, other: &Signature) -> std::cmp::Ordering {
        self.rank().cmp(&other.rank())
    }
}

/// The execution frame of one stream.
pub(crate) struct Frame<'d> {
    pub(crate) scope: ScopeData<'d>,
    pub(crate) level: Level,
    pub(crate) content: Arc<Content>,
    /// The searches for the end of the inline images of `content`.
    pub(crate) ends: EndSearch,
    pub(crate) pos: usize,
    pub(crate) context: usize,
    /// The context by the gs rule: its own dictionary; for a form without its own `/Resources`,
    /// the gs context of the calling frame; for a bound frame without its own, the page. It is
    /// read by the gs model (the `/Default*` chain) and the Ts6 count.
    pub(crate) gs_context: usize,
    /// The resources are inherited: `Some(true)` means from the page.
    pub(crate) inherited: Option<bool>,
    /// The own `/Resources` is null or refers to an undefined object: the context is the
    /// page's, and the search ends after the own step, which a form under the gs rule and a
    /// pattern cell do not take; the frame is no Ts6 frame (its gs context is its context).
    ///
    pub(crate) void: bool,
    pub(crate) state: GState<'d>,
    pub(crate) saved: Vec<GState<'d>>,
    pub(crate) path: PathBuild,
    pub(crate) text: Option<TextObject>,
    /// The operands before the next operator, the last [`OPERANDS`]: a queue, since each one more
    /// drops the earliest.
    pub(crate) operands: VecDeque<Object>,
    pub(crate) first: Option<usize>,
    pub(crate) dropped: bool,
    pub(crate) poisoned: bool,
    /// The frame is poisoned by `>>` at the `>` of a hexadecimal string with an invalid
    /// character inside an array that is itself the operand, which gs reports and skips the
    /// operator for: the operator's skip note is drawn. Cleared with `poisoned`.
    ///
    pub(crate) gs_skip: bool,
    /// A dictionary whose items do not pair was dropped with an operand on the stack since the
    /// last operator: `BDC` or `DP` left without its property list is skipped by a drawn note.
    /// Cleared at every operator and at `BI`.
    ///
    pub(crate) unpaired: bool,
    /// Every operand that poisoned the frame since the last operator is a hexadecimal string
    /// with an invalid character the gs reading refuses at once.
    pub(crate) poisoned_hex: bool,
    /// The operand last pushed is a dictionary whose reading gave `pdf.name_nul`, with the text of
    /// that warning; `BDC` and `DP` taking it as their property list mark the `pdfwrite` stop.
    /// Cleared at every operator.
    pub(crate) nul_dict: Option<String>,
    /// The `pdf.gs_limit` note of a long number token was given for the operands now on
    /// the stack (one per operator).
    pub(crate) long_number: bool,
    /// The openings `[` and `<<` of this stream read as a mark and not yet closed ([`Run::mark`],
    /// [`Run::close_mark`]); dropped at an operator gs reports (an unknown one, an operand fault:
    /// [`Frame::drop_marks`]) and, still open, silently at the end of the stream.
    ///
    pub(crate) marks: usize,
    /// A `{` token was met in this stream; never cleared (`s1112_open`, `br_rc*`; the two
    /// pair only within one stream).
    ///
    ///
    pub(crate) brace: bool,
    /// The note of an operand that was not parsed, held until the next operator names its
    /// kind (`Run::operator`); at most one, only in a page content stream and only without
    /// the gs reading.
    pub(crate) held: Option<(String, usize)>,
    /// The first operand of the operator to come that was read another way, and whether it is
    /// after two others (the string of `"`): spent by the operator ([`Run::spend`]).
    pub(crate) token_repair: Option<(Arc<crate::repairs::Mark>, bool)>,
    /// The run reads the rest of a hexadecimal string with an invalid character that the
    /// reading does not close: the position of the `>` of the string and the place of its
    /// note. Forgotten when a token starts at the `>` or a step runs past it ([`Run::past`]).
    ///
    pub(crate) rest: Option<(usize, usize)>,
    pub(crate) compat: usize,
    pub(crate) mode: Mode,
    pub(crate) cont: Option<Cont<'d>>,
    pub(crate) object: Option<ObjId>,
    pub(crate) key: Option<ScopeKey>,
    pub(crate) marks_at: (usize, u64),
    /// The operators in the frame: `d0`/`d1` first in a glyph.
    pub(crate) executed: u64,
    /// The frame number in the run: the step recognizes its frame after execution by it.
    pub(crate) id: u64,
    /// The segments and nodes of the clip chain with which the frame began: its own are beyond
    /// them.
    pub(crate) clip_base: (usize, usize),
    /// The weight of the operands on the stack (`items` of `ifpdf-cos` values): beyond
    /// `operands.value_items` and 128 the senior ones are discarded (re-check, N8).
    ///
    pub(crate) weight: usize,
    /// An estimate of the bytes of the operands on the stack (`Spent::memory`).
    pub(crate) bytes: usize,
    /// Operands beyond the weight were discarded.
    pub(crate) heavy: bool,
    /// The frame start state: the first `q` copy is compared with it; a pattern set as a colour in
    /// this frame takes it too ([`crate::PatternRef::start`]).
    pub(crate) origin: Arc<GState<'d>>,
    /// The own parts of the calling frame's state at the entry into this one (`GState::own`: the
    /// dash numbers and bytes): while this frame is executing, they are in `Run::saved_dash` and
    /// `Run::below_state`.
    pub(crate) caller_state: (usize, usize),
    /// The start of the operator being executed (the first operand): the place of its warnings.
    pub(crate) current: usize,
    /// The spaces `cs`/`CS` in a cell of an uncoloured pattern: the colour does not apply, but
    /// `scn` of a shading pattern registers its space, as gs does (R: V1).
    pub(crate) shadow: [Option<Arc<crate::color::ColorSpace>>; 2],
    /// 'Took from the callers': the name lookup of this frame or of a frame above it went to the
    /// calling streams: the result of the frame depends on the callers, and `ScopeKey` does not
    /// know them. On leaving, the frame key goes to `Run::never`, the feature to the calling frame,
    /// if it is not a page: one step per leave, without a walk over the frames at every lookup.
    /// Also set where the frame ignored a `}`: a repeat of the frame is run and judged again
    /// ([`Frame::brace`]).
    pub(crate) borrowed: bool,
    /// The frame is a Type 3 glyph shown in `Tr 3`/`Tr 7`, or inside one: set in [`Run::enter`],
    /// inherited downwards; a census key field.
    pub(crate) glyph_hidden: bool,
    /// `/Default*` by the gs chain for this frame, by key (`DefaultKey::index`): `None` means not
    /// read yet; it is computed at the first choice of a Device space in the frame or above it
    /// and held until leaving (`Run::gs_default`).
    pub(crate) gs_default: [Option<crate::space::GsDefault>; 3],
}

impl Frame<'_> {
    /// The segments that the frame holds beyond the start: the open path, the `W` repeats, the
    /// glyphs of a text clip and its own part of the clip chain.
    fn segments(&self) -> usize {
        let text = self.text.as_ref().map_or(0, |text| text.clip.len());
        self.path.path.segments.len()
            + self.path.repeats
            + text
            + self.state.clip_segments.saturating_sub(self.clip_base.0)
    }

    /// The nodes of its own part of the clip chain.
    fn nodes(&self) -> usize {
        self.state.clip_nodes.saturating_sub(self.clip_base.1)
    }

    /// Clear the operand stack.
    pub(crate) fn clear_operands(&mut self) {
        self.operands.clear();
        self.weight = 0;
        self.bytes = 0;
        self.first = None;
        self.nul_dict = None;
        self.long_number = false;
        self.token_repair = None;
    }

    /// gs drops the open marks at an operator it reports.
    ///
    pub(crate) fn drop_marks(&mut self) {
        self.marks = 0;
    }

    /// The dash and the colour components of the frame start: the first `q` copy is compared with
    /// them.
    pub(crate) fn origin(&self) -> &GState<'_> {
        self.saved.last().unwrap_or(&*self.origin)
    }
}

/// An entry of the marked content stack.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    pub(crate) hides: bool,
    pub(crate) serial: u64,
    /// The layer set of the `BDC /OC` entries of this mark and the marks below it; 0 without the
    /// layers switch.
    pub(crate) layers: u32,
}

/// A new frame.
pub(crate) struct NewFrame<'d> {
    pub(crate) scope: ScopeData<'d>,
    pub(crate) level: Level,
    pub(crate) content: Arc<Content>,
    pub(crate) context: usize,
    pub(crate) inherited: Option<bool>,
    /// [`Frame::void`].
    pub(crate) void: bool,
    pub(crate) state: GState<'d>,
    pub(crate) mode: Mode,
    pub(crate) object: Option<ObjId>,
    pub(crate) key: Option<ScopeKey>,
}

/// The cancel flag is polled at every `CANCEL_POLL`th unit of work crossed ([`Run::charge`]): about
/// 0.1 ms apart, at a stream of operators as at one of numbers.
pub(crate) const CANCEL_POLL: u64 = 4096;

/// The work of an operator beside its token ([`crate::Limits::work`]).
const OPERATOR_WORK: u64 = 3;

/// The work of a region entered ([`Run::enter`]): the frame, the copies of the state, the events.
const REGION_WORK: u64 = 32;

/// The work of a note beside the token it is about ([`Run::push_note`]): its text, its place, the
/// search for the same one. Most shapes that no operator counts pay by it: a closing delimiter with
/// nothing open, an opening read as a mark.
const NOTE_WORK: u64 = 4;

/// The work of an inline image beside its operator and its entries: the search for `EI`, the image.
pub(crate) const INLINE_WORK: u64 = 32;

/// The elements a closing `]` of a mark walks for one unit of work ([`Run::close_mark`]).
const WALKED: usize = 8;

/// The text of the error a cancelled run stops with.
pub(crate) const CANCELLED: &str = "the run is cancelled";

pub(crate) struct Run<'i, 'd> {
    pub(crate) it: &'i Interpreter<'d>,
    /// The cancel flag this run polls: the interpreter's, or that of [`Run::with_cancel`].
    pub(crate) cancel: &'i ifpdf_host::Cancel,
    pub(crate) page: &'i Page<'d>,
    pub(crate) sink: &'i mut dyn Sink,
    /// The executions of cells by the sink's tiles on a page (the limit `tiles`).
    pub(crate) tiles: u64,
    pub(crate) skip_repeats: bool,
    /// The forced painting rules of this run ([`crate::Force`]); the counting passes
    /// drop nothing.
    pub(crate) force: crate::Force,
    /// Census: the repeat key with [`CensusKey`].
    pub(crate) census: bool,
    pub(crate) memo: Memo<'d>,
    pub(crate) inks: Registrar,
    pub(crate) frames: Vec<Frame<'d>>,
    pub(crate) marks: Vec<Mark>,
    /// The capacity of the level marks in gs (measurement Z1 `nest_*`, `bmc*`): 100, grows by 100
    /// when a hidden `BDC` goes deeper; an `EMC` deeper than it is a gs complaint, a hidden `BDC`
    /// deeper, even after growth, makes gs crash. A gs implementation limit: we draw by the
    /// standard with `pdf.gs_limit` (decision 2026-11-27 on the gs limits).
    pub(crate) gs_marks: usize,
    pub(crate) serial: u64,
    pub(crate) hidden: usize,
    pub(crate) saves: usize,
    pub(crate) stopped: bool,
    /// The base text of the first cut of the page content ([`Run::cut`]).
    pub(crate) cut: Option<String>,
    /// The texts of [`Run::pdfwrite_stop`] with [`ifpdf_model::GS_STOP`], without repeats
    /// ([`crate::Outcome::pdfwrite_stops`]).
    pub(crate) pdfwrite_stops: Vec<String>,
    /// A cut is ending the frames of the page content ([`Run::step`]), until the page frame ends.
    pub(crate) cutting: bool,
    /// The place in the frame stack of the soft mask group whose run a kind gs stops on
    /// ended ([`Run::drop_mask`]); its frame and those above it end as at a cut.
    pub(crate) mask_drop: Option<usize>,
    /// A cut was made with an annotation appearance in the stack: the page frame, ended by
    /// it, reads no further annotation ([`Run::finish`]).
    pub(crate) cut_appearance: bool,
    /// The depth of `marks` where the markup annotation now drawn began, under
    /// [`AnnotationChoice::MarkupOnScreen`]: it closes no level below it, and the levels it leaves
    /// open end with it, so a comment hides nothing drawn after it (ISO 32000-2 §14.6.1). `None`
    /// everywhere else: gs keeps one stack per page.
    pub(crate) mark_floor: Option<usize>,
    /// The annotation stop after a cut was raised in this run ([`Run::cut_stop`]).
    pub(crate) cut_stopped: bool,
    pub(crate) forms: usize,
    /// The keys of the regions run, each with what its runs left.
    pub(crate) done: BTreeMap<ScopeKey, Done>,
    pub(crate) never: BTreeSet<ScopeKey>,
    pub(crate) page_context: usize,
    pub(crate) cache: crate::ops::Caches<'d>,
    /// How many frames were created in the run.
    pub(crate) made: u64,
    /// The segments of the frames below the top one: the segment limit is per run, not per frame.
    /// A frame below the top one does not change until it becomes the top one.
    ///
    pub(crate) below: usize,
    /// The clip nodes of the frames below the top one (`Spent::memory`).
    pub(crate) below_nodes: usize,
    /// The weight and the byte estimate of the operands of the deferred shows (`Cont::Show`) of the
    /// frames below the top one: within the limit of one operand stack.
    ///
    pub(crate) deferred: (usize, usize),
    /// The dash numbers and the byte estimate of the copies in the `q` stacks of all frames: the
    /// dashes are within the limit of one operand stack.
    pub(crate) saved_dash: usize,
    pub(crate) saved_bytes: usize,
    /// The bytes of joining the `/Contents` parts (`Spent::memory`).
    pub(crate) joined: usize,
    /// The temporary memory of the last refused operand parse (an estimate [`crate::read::bound`]);
    /// it enters one memory check and is zeroed.
    pub(crate) transient: usize,
    /// The own parts of the current states of the frames below the top one (a memory estimate).
    pub(crate) below_state: usize,
    /// The `pdf.by_standard` items of text reading that have already been said on the page.
    pub(crate) said: crate::text::Clauses,
    //
    //
    pub(crate) chains_said: BTreeSet<String>,
    //
    //
    pub(crate) void_said: [bool; 2],
    /// The shape of the entry that made the last name search miss and whether a stream below
    /// holds the name, read by `Run::missing`.
    pub(crate) miss: (crate::ops::search::Miss, bool),
    /// The object above `/Size` that a reference on the search path of the last name search
    /// points to, if that search missed: read by `Run::missing`, with and without the stop
    /// variant.
    pub(crate) above: Option<ObjId>,
    /// The quiet search of a `BDC` property name runs: [`Run::note`],
    /// [`Run::drawn_repair`] and the void note give nothing, and raise no held note.
    pub(crate) quiet: bool,
    /// An empty operand buffer with the capacity from the previous operator: the frame's operand
    /// stack is not allocated anew for every operator. It is not in the memory estimate, as
    /// before: that counts the operands, not the capacity.
    pub(crate) spare: Vec<Object>,
    /// The work of the notes given since the last [`Run::charge`], which takes it.
    owed: u64,
    /// The paintings where the space by `/Default*` in gs is different.
    ///
    pub(crate) default_gs_differs: u64,
    /// The pattern cells inside a cell of the same object with a different start
    /// ([`Outcome::pattern_nested`]).
    pub(crate) pattern_nested: u64,
    /// `gs` inside a text object whose `TK` differs from the current value and is ignored
    /// ([`crate::Outcome::tk_in_text`]).
    pub(crate) tk_in_text: u64,
    /// The Ts6 count: the lookups in a form without its own `/Resources` or in a stream above it
    /// where the gs chain gives not what the standard gives
    /// ([`crate::Outcome::form_resources_differs`]).
    pub(crate) form_resources_differs: u64,
    /// A valid `/FixedPrint` was placed ([`crate::Outcome::device_read`]).
    pub(crate) device_read: bool,
    /// The frames in the stack whose gs context is not their own context: the Ts6 probe runs only
    /// if there are more than zero of them.
    pub(crate) gs_split: usize,
    /// The replaced `/DefaultGray` and `/DefaultCMYK` with a profile (ICCBased, CalGray), once per
    /// space: the note `render.default_applied`.
    pub(crate) default_applied: Vec<(crate::space::DefaultKey, Arc<ColorSpace>)>,
    /// The ICCBased check of the census ([`crate::Interpreter::inks_measured_icc`]): `true` —
    /// the profile is not processed, its `/Alternate` registers plates.
    pub(crate) icc: Option<&'i mut dyn FnMut(&ColorSpace) -> bool>,
    /// The answers of the flattening census, one per annotation the run reached, in the order of
    /// `/Annots` ([`crate::Interpreter::census_kept`]).
    pub(crate) kept: Option<&'i mut Vec<crate::own_run::Answer>>,
    /// The notes of the flattening census on what the page content left open at its end: the
    /// flattening closes it, so a later run no longer gives them.
    pub(crate) ended: Option<&'i mut Vec<Warning>>,
    /// The page group colour space ([`crate::Outcome::page_cs`]).
    pub(crate) page_cs: Option<Arc<ColorSpace>>,
    /// The one annotation of the run ([`crate::Interpreter::annotation_inks`]): no page
    /// content.
    pub(crate) pick: Option<usize>,
    /// The markup annotations of the run alone ([`crate::Interpreter::markup`]): no page content.
    pub(crate) markup_alone: bool,
    /// The annotation of [`Run::pick`] stays an annotation in the output; `false` — it is
    /// flattened.
    pub(crate) kept_form: bool,
    /// The page annotations of [`Run::pick`], of the flattening census ([`Run::kept`]) or of
    /// [`crate::Interpreter::census_measured_with`], read by the caller ([`Memo::given_annotations`]).
    pub(crate) given: Option<Arc<Vec<ifpdf_model::Annotation>>>,
    /// [`Frame::unpaired`] as the operator now executing found it.
    pub(crate) unpaired_args: bool,
    /// [`Frame::nul_dict`] as the operator now executing found it.
    pub(crate) nul_args: Option<String>,
    /// The work of the page this run shares with its other runs ([`crate::PageWork`]): taken at
    /// the start, given back at the end.
    pub(crate) work: Option<&'i mut crate::PageWork<'d>>,
    /// The record the next note births ([`Run::omitting`]).
    pub(crate) omitting: Option<Omit>,
    /// The outer paints of cells and Type 3 glyphs so far ([`Outer::occurrence`]).
    pub(crate) occurrences: u64,
    /// The records born inside cells and glyphs of the outer paint that can still paint
    /// ([`Folds`]): a repeat adds nothing.
    pub(crate) folded: Folds,
    /// The record a note just made for [`Run::mask_omitting`].
    pub(crate) mask_pending: Option<Omitted>,
    /// [`Sink::takes_repairs`], asked once: without it the run marks and births nothing.
    pub(crate) takes_repairs: bool,
    /// What the next note marks ([`Run::marking`]).
    pub(crate) mending: Option<crate::repairs::Mending>,
    /// The repairs of the painting operator that runs, of its operands and of the object it
    /// names: born when the object is drawn, dropped when the next operator starts.
    pub(crate) mended: Vec<Arc<crate::repairs::Mark>>,
    /// The repairs of the annotation in hand, until it is drawn ([`Run::annotation_drawn`]).
    pub(crate) annotation_mended: Vec<(Omit, &'static str, Arc<str>)>,
    /// The last space with a CalGray in it and whether that lacks `/WhitePoint`
    /// ([`Run::mend_space`]).
    pub(crate) white: Option<(Arc<ColorSpace>, bool)>,
    /// The last mark of each side for a colour set by `sc` or `SC` in a space only `scn` and `SCN`
    /// take ([`Color::noted`](crate::Color)), and the family of that space.
    pub(crate) noted: [Option<(&'static str, Arc<crate::repairs::Mark>)>; 2],
    /// A token is being read and no operator runs: a repair is of an operand. Written only around
    /// what is not one ([`Run::apart`], [`Run::closer`], [`Run::operator`]), so that a token costs
    /// nothing.
    pub(crate) tokens: bool,
    /// The parameters the operator now executing marked ([`Run::settle`]).
    pub(crate) raised: Vec<crate::repairs::Param>,
    /// Whether the operator now executing gave its event ([`Run::emit`]): it ran.
    pub(crate) emitted: bool,
    /// A repair was told in this run ([`Run::wait`], [`Run::raise`], [`Run::token_mend`]): before
    /// the first one no mark is held and none waits, so an operator and a paint have nothing to
    /// look for ([`Run::open_repairs`], [`Run::under_mark`]).
    pub(crate) told: bool,
    /// The repair of an operand of the operator that runs ([`Run::close_repairs`]).
    pub(crate) token: Option<Arc<crate::repairs::Mark>>,
    /// The layer context of each paint ([`crate::Interpreter::set_census_layers`]).
    ///
    pub(crate) layers: bool,
    /// The form region and marked content events
    /// ([`crate::Interpreter::set_census_forms`]).
    pub(crate) form_events: bool,
    /// The words of the inherited state ([`crate::Interpreter::set_census_values`]).
    pub(crate) values: bool,
    /// The layer set in effect: the marks', the frames' and `xobject_oc` ([`Run::relayer`]).
    pub(crate) context: u32,
    /// Beside each frame under the layers switch, the layer set of the `/OC` entries of that frame
    /// and the frames below it: a form's own `/OC`, an annotation's and its appearance's. A stack
    /// of its own, so the frame does not grow without the switch.
    pub(crate) frame_layers: Vec<u32>,
    /// The own `/OC` set of the XObject `Do` runs: the frame of a form takes it, and an image's
    /// paint is under it.
    pub(crate) xobject_oc: u32,
    /// The own `/OC` set of the annotation being run and of its appearance stream: its frames
    /// take it.
    pub(crate) annotation_oc: u32,
    /// The layer set of the cell being entered ([`crate::ops::Cell::layers`]): its frame takes it.
    pub(crate) cell_oc: u32,
    /// The paints left out by name ([`crate::Interpreter::set_left_out`]), only with a set that is
    /// not empty; the counting passes take none.
    pub(crate) left_out: Option<LeftOut>,
}

/// The records born inside the cells and glyphs of one outer paint, by inner stream, inner
/// offset and reason: tiles and glyph repeats add nothing. Only the outer paint that can still
/// paint is kept: its cells and glyphs all run before the next outer paint opens (a paint's
/// cells are the continuation of its frame, run before the frame's next operator), so a new
/// occurrence drops the keys of the one before, and the set holds at most the inner sites of
/// one paint.
#[derive(Debug, Default)]
pub(crate) struct Folds {
    occurrence: u64,
    keys: HashSet<(Option<ObjId>, Option<usize>, &'static str)>,
    /// The causes of the paint's repair records, its own included.
    causes: HashSet<Cause>,
}

impl Folds {
    /// Whether the record of the outer paint `occurrence` at the inner place and reason is its
    /// first.
    pub(crate) fn first(
        &mut self,
        occurrence: u64,
        stream: Option<ObjId>,
        offset: Option<usize>,
        reason: &'static str,
    ) -> bool {
        self.open(occurrence);
        let first = self.keys.insert((stream, offset, reason));
        #[cfg(test)]
        FOLD_PEAK.with(|peak| peak.set(peak.get().max(self.keys.len())));
        first
    }

    /// Whether the repair record of the outer paint `occurrence` for `cause` is its first.
    pub(crate) fn first_repair(&mut self, occurrence: u64, cause: Cause) -> bool {
        self.open(occurrence);
        self.causes.insert(cause)
    }

    /// Drops the keys of the paint before `occurrence`.
    fn open(&mut self, occurrence: u64) {
        if occurrence != self.occurrence {
            self.keys.clear();
            self.causes.clear();
            self.occurrence = occurrence;
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The largest [`Folds`] of the runs on this thread.
    pub(crate) static FOLD_PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A soft mask occurrence the run does not apply (`mask_dropped`): its record, born once, at the
/// first paint drawn under it; `said` is shared by every copy of the state that holds the mark.
#[derive(Debug)]
pub(crate) struct MaskOmit {
    pub(crate) said: std::sync::atomic::AtomicBool,
    pub(crate) record: Omitted,
}

/// The note of a `scn`/`SCN` that left its side without a pattern ([`GState::pattern_gone`]).
#[derive(Debug)]
pub(crate) struct PatternGone {
    /// The reason of the records of its paints (a missing pattern's, or `colour` for a shading
    /// pattern whose space is a Pattern space).
    pub(crate) reason: &'static str,
    /// The clause of those records.
    pub(crate) clause: Option<&'static str>,
    pub(crate) code: &'static str,
    pub(crate) text: String,
}

/// A colour space set with a fault that makes it paint nothing ([`GState::space_fault`]): the
/// space as the colour holds it, and the `pdf.content` note of the fault.
#[derive(Debug)]
pub(crate) struct SpaceFault {
    pub(crate) space: Arc<ColorSpace>,
    pub(crate) text: String,
}

/// The text of `pdf.by_standard` for `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK`.
///
pub const DEFAULT_RGB_BY_STANDARD: &str = "by the standard (ISO 32000-2 §8.6.5.6: /DefaultGray, /DefaultRGB, /DefaultCMYK are taken from the resources of the current stream)";

/// The bytes of a name for texts: up to 64 bytes, a control character as `#` and its digits.
pub(crate) fn quoted(bytes: &[u8]) -> String {
    ifpdf_cos::quote(bytes)
}

impl<'i, 'd> Run<'i, 'd> {
    pub(crate) fn new(
        it: &'i Interpreter<'d>,
        page: &'i Page<'d>,
        sink: &'i mut dyn Sink,
        repeats: Repeats,
    ) -> Self {
        let takes_repairs = sink.takes_repairs();
        Run {
            it,
            cancel: &it.cancel,
            page,
            sink,
            tiles: 0,
            // The gs mode: the `/Default*` of a form depends on the callers (the gs chain): a
            // repeat is not skipped. Under `CensusDetail::Placement` every event keeps its
            // placement.
            skip_repeats: repeats != Repeats::Run
                && !it.gs_mode
                && !(repeats == Repeats::Census
                    && it.census_detail == crate::CensusDetail::Placement),
            force: if repeats == Repeats::Run {
                it.force
            } else {
                it.force.counting()
            },
            census: repeats == Repeats::Census,
            memo: Memo::new(
                it.doc,
                it.options.limits,
                IccRead::of(it.gs_reading, it.gs_stop),
                it.profiles.clone(),
            ),
            inks: Registrar::default(),
            frames: Vec::new(),
            marks: Vec::new(),
            gs_marks: 100,
            serial: 0,
            hidden: 0,
            saves: 0,
            stopped: false,
            cut: None,
            pdfwrite_stops: Vec::new(),
            cutting: false,
            mask_drop: None,
            cut_appearance: false,
            mark_floor: None,
            cut_stopped: false,
            forms: 0,
            done: BTreeMap::new(),
            never: BTreeSet::new(),
            page_context: 0,
            cache: crate::ops::Caches::default(),
            made: 0,
            below: 0,
            below_nodes: 0,
            deferred: (0, 0),
            saved_dash: 0,
            saved_bytes: 0,
            joined: 0,
            transient: 0,
            below_state: 0,
            said: crate::text::Clauses::default(),
            chains_said: BTreeSet::new(),
            void_said: [false; 2],
            miss: Default::default(),
            above: None,
            quiet: false,
            spare: Vec::new(),
            owed: 0,
            default_gs_differs: 0,
            pattern_nested: 0,
            tk_in_text: 0,
            form_resources_differs: 0,
            device_read: false,
            gs_split: 0,
            default_applied: Vec::new(),
            icc: None,
            kept: None,
            ended: None,
            page_cs: None,
            pick: None,
            markup_alone: false,
            kept_form: false,
            given: None,
            unpaired_args: false,
            nul_args: None,
            work: None,
            omitting: None,
            occurrences: 0,
            folded: Folds::default(),
            mask_pending: None,
            takes_repairs,
            mending: None,
            mended: Vec::new(),
            annotation_mended: Vec::new(),
            white: None,
            noted: [None, None],
            tokens: false,
            raised: Vec::new(),
            emitted: false,
            told: false,
            token: None,
            layers: false,
            form_events: false,
            values: false,
            context: 0,
            frame_layers: Vec::new(),
            xobject_oc: 0,
            annotation_oc: 0,
            cell_oc: 0,
            left_out: (repeats == Repeats::Run)
                .then(|| LeftOut::new(&it.left_out))
                .flatten(),
        }
    }

    /// The run of a page that shares `work` with its other runs ([`crate::PageWork`]): the memory
    /// of the objects read and the work spent go on from the runs before it; the run caches and
    /// the repeat skip keys go on from those of the same kind (kept, or not). Call it after
    /// [`Run::with_pick`].
    pub(crate) fn with_work(mut self, work: &'i mut crate::PageWork<'d>) -> Self {
        if let Some(mut memo) = work.memo.take() {
            memo.notes = crate::memo::Notes::new(self.it.options.limits.warnings);
            memo.features = BTreeSet::new();
            memo.hid = false;
            self.memo = memo;
        }
        let kind = work.kind(self.kept());
        self.cache = std::mem::take(&mut kind.cache);
        self.done = std::mem::take(&mut kind.done);
        self.never = std::mem::take(&mut kind.never);
        self.tiles = work.tiles;
        self.work = Some(work);
        self
    }

    /// Give the shared page work back ([`Run::with_work`]): the notes, features, work and `hid`
    /// stay with this run's outcome.
    fn give_back(&mut self) {
        let Some(work) = self.work.take() else {
            return;
        };
        let fresh = Memo::new(
            self.it.doc,
            self.it.options.limits,
            IccRead::of(self.it.gs_reading, self.it.gs_stop),
            self.it.profiles.clone(),
        );
        let mut memo = std::mem::replace(&mut self.memo, fresh);
        self.memo.notes = std::mem::replace(
            &mut memo.notes,
            crate::memo::Notes::new(self.it.options.limits.warnings),
        );
        self.memo.features = std::mem::take(&mut memo.features);
        self.memo.spent = memo.spent;
        self.memo.hid = memo.hid;
        work.memo = Some(memo);
        let kind = work.kind(self.kept());
        kind.cache = std::mem::take(&mut self.cache);
        kind.done = std::mem::take(&mut self.done);
        kind.never = std::mem::take(&mut self.never);
        work.tiles = self.tiles;
    }

    /// The run of the markup annotations alone ([`Run::markup_alone`]).
    pub(crate) fn with_markup_alone(mut self) -> Self {
        self.markup_alone = true;
        self
    }

    /// The run of the annotation `index` of `list` alone ([`Run::pick`]), kept if `kept`
    /// ([`Run::kept_form`]).
    pub(crate) fn with_pick(
        mut self,
        index: usize,
        list: Arc<Vec<ifpdf_model::Annotation>>,
        kept: bool,
    ) -> Self {
        self.pick = Some(index);
        self.given = Some(list);
        self.kept_form = kept;
        self
    }

    /// Whether the run is the appearance of a kept annotation ([`Run::kept_form`]).
    pub(crate) fn kept(&self) -> bool {
        self.pick.is_some() && self.kept_form
    }

    /// The run polls `cancel`, not the interpreter's flag.
    pub(crate) fn with_cancel(mut self, cancel: &'i ifpdf_host::Cancel) -> Self {
        self.cancel = cancel;
        self
    }

    /// The ICCBased check of the census ([`Run::icc`]).
    pub(crate) fn with_icc(mut self, icc: &'i mut dyn FnMut(&ColorSpace) -> bool) -> Self {
        self.icc = Some(icc);
        self
    }

    /// The answer to [`crate::Sink::draws_broken_cmaps`]: the sink's, and `true` in the census of
    /// the renderer, the only run with [`Run::icc`], which has no sink of its own: it counts what
    /// the renderer draws, the fonts of an own appearance included. The other colourant runs keep
    /// the sink's: they count a refused CMap ([`crate::Feature::TextType0CMapRefused`]).
    pub(crate) fn draws_broken_cmaps(&self) -> bool {
        self.icc.is_some() || self.sink.draws_broken_cmaps()
    }

    /// The flattening census of the page annotations `list`: its answers in `kept`
    /// ([`Run::kept`]), its notes on the end of the page content in `ended` ([`Run::ended`]).
    pub(crate) fn with_kept(
        mut self,
        list: Arc<Vec<ifpdf_model::Annotation>>,
        kept: &'i mut Vec<crate::own_run::Answer>,
        ended: &'i mut Vec<Warning>,
    ) -> Self {
        self.given = Some(list);
        self.kept = Some(kept);
        self.ended = Some(ended);
        self
    }

    /// The run goes on to the annotation `next`, `None`: past the last one. The answer before it
    /// takes its notes, `next` gets an open one.
    fn answers(&mut self, next: Option<&ifpdf_model::Annotation>) {
        let Some(kept) = self.kept.as_mut() else {
            return;
        };
        let object = next.map(|next| next.id.unwrap_or_else(|| next.value.holder()));
        let notes = self.memo.notes.listen(object);
        if let Some(last) = kept.last_mut() {
            last.notes.extend(notes);
        }
        if let Some(next) = next {
            kept.push(crate::own_run::Answer {
                index: next.index,
                kept: None,
                notes: Vec::new(),
                media: false,
                omits: false,
            });
        }
    }

    /// The census of the page with the annotations `list` of the caller
    /// ([`crate::Interpreter::census_measured_with`]).
    pub(crate) fn with_annotations(mut self, list: Arc<Vec<ifpdf_model::Annotation>>) -> Self {
        self.given = Some(list);
        self
    }

    /// The census with the layer context of each paint.
    pub(crate) fn with_layers(mut self, on: bool) -> Self {
        self.layers = on;
        self
    }

    /// The census with the form region events.
    pub(crate) fn with_forms(mut self, on: bool) -> Self {
        self.form_events = on;
        self
    }

    /// The census with the words of the inherited state.
    pub(crate) fn with_values(mut self, on: bool) -> Self {
        self.values = on;
        self
    }

    /// Asks the sink for the words of the region `new`, once ([`crate::Sink::inherited`]): for the
    /// state its key is built from, a form's being the caller's on top of the frames, then for each
    /// start of the patterns it inherits.
    pub(crate) fn ask_inherited(&mut self, new: &mut NewFrame<'d>) {
        if !self.values {
            return;
        }
        let Some(values) = (new.key.as_mut())
            .and_then(|key| key.census.as_mut())
            .and_then(|census| census.values.as_mut())
        else {
            return;
        };
        if values.words.0.is_some() {
            return;
        }
        let state = match new.level {
            Level::Form => self.frames.last().map_or(&new.state, |frame| &frame.state),
            _ => &new.state,
        };
        let scope = new.scope.view();
        let words = std::iter::once(state)
            .chain(starts(state))
            .map(|state| self.sink.inherited(&scope, state))
            .collect();
        values.words.0 = Some(words);
    }

    /// The number of the entry a region of `key` repeats, when the run skips it as a repeat (the
    /// internal skip of [`Run::enter`]).
    pub(crate) fn repeat_of(&self, key: Option<&ScopeKey>) -> Option<u64> {
        if !self.skip_repeats {
            return None;
        }
        let key = key?;
        if self.never.contains(key) {
            return None;
        }
        let done = self.done.get(key)?;
        done.covers(key.words()).then_some(done.number)
    }

    /// The form region event of the frame just entered, with the region's own optional content
    /// entries `own`.
    pub(crate) fn form_entered(&mut self, own: &[crate::events::OcValue<'_>]) {
        let visible = self.visible();
        if let Some(frame) = self.frames.last() {
            self.sink.form_region(&crate::events::FormRegion {
                scope: &frame.scope.view(),
                number: frame.id,
                skipped: false,
                visible,
                oc: own,
            });
        }
    }

    /// The layer set in effect again, after a change of the marks, the frames or `xobject_oc`.
    pub(crate) fn relayer(&mut self) -> Result<(), Error> {
        if !self.layers {
            return Ok(());
        }
        let marks = self.marks.last().map_or(0, |mark| mark.layers);
        let frames = self.frame_layers.last().copied().unwrap_or(0);
        let both = self.memo.layer_union(marks, frames)?;
        self.context = self.memo.layer_union(both, self.xobject_oc)?;
        Ok(())
    }

    /// The dash numbers that a saved state holds (a `q` copy or the state of the calling stream)
    /// are within the limit `operands.value_items` and 128 per run: otherwise `[N numbers] 0 d q` ×
    /// K holds K dashes.
    pub(crate) fn hold_dash(&mut self, dash: usize, place: Option<ObjId>) -> Result<(), Error> {
        self.saved_dash += dash;
        let cap = self.it.options.limits.operands.value_items + OPERANDS;
        if self.saved_dash > cap {
            return Err(limit(
                format!(
                    "page limit on dashes in saved states exceeded (q stacks and calling streams): more than {cap} numbers"
                ),
                place,
            ));
        }
        Ok(())
    }

    /// The run and the work, also on a refusal.
    pub(crate) fn execute(mut self) -> (Result<Outcome, Error>, Spent) {
        let result = self.drive();
        self.answers(None);
        self.measure();
        self.give_back();
        let spent = self.memo.spent;
        match result {
            Ok(()) => (Ok(self.outcome()), spent),
            Err(error) => (Err(error), spent),
        }
    }

    fn drive(&mut self) -> Result<(), Error> {
        self.start()?;
        self.tokens = self.takes_repairs;
        while !self.stopped && !self.frames.is_empty() {
            self.step()?;
        }
        if !self.stopped {
            // The notes of the last step.
            self.charge(0)?;
        }
        Ok(())
    }

    /// The run memory estimate now: what is held, the objects read, the join and the live
    /// structures; the largest is in `Spent::memory`.
    pub(crate) fn measure(&mut self) {
        let segment = 2 * (std::mem::size_of::<Segment>() + std::mem::size_of::<Span>());
        let node =
            2 * crate::memo::ENTRY + std::mem::size_of::<Clip>() + std::mem::size_of::<Path>();
        let frame = std::mem::size_of::<Frame<'_>>() + 2 * crate::memo::ENTRY;
        let (segments, nodes, operands, state) = match self.frames.last() {
            Some(top) => (
                top.segments(),
                top.nodes(),
                top.bytes,
                top.state.own(top.origin()).1,
            ),
            None => (0, 0, 0, 0),
        };
        let live = (self.below + segments) * segment
            + (self.below_nodes + nodes) * node
            + self.frames.len() * frame
            + self.marks.len() * std::mem::size_of::<Mark>()
            + self.saved_bytes
            + self.deferred.1
            + operands
            + self.joined
            + state
            + self.below_state
            + std::mem::take(&mut self.transient);
        let memory = self.memo.spent.held + self.memo.objects + live;
        if memory > self.memo.spent.memory {
            self.memo.spent.memory = memory;
        }
    }

    fn outcome(self) -> Outcome {
        let mut memo = self.memo;
        if self.default_gs_differs > 0 {
            // Once per page: by the standard `/Default*` comes from the resources of the
            // current stream; gs looks it up along the chain of streams to the page
            // (measurement Sh0.6).
            memo.notes.push(Warning {
                code: crate::BY_STANDARD,
                text: DEFAULT_RGB_BY_STANDARD.into(),
                object: self.page.id(),
                offset: None,
            });
        }
        memo.notes.finish();
        Outcome {
            warnings: memo.notes.warnings,
            repairs: memo.notes.repairs,
            // A text also written by a refused shape names that refusal's kind.
            //
            drawn: memo
                .notes
                .drawn
                .into_iter()
                .filter(|t| !memo.notes.refused.contains(t))
                .collect(),
            refused: memo.notes.refused.clone(),
            // A text also written by a refusal that is not one of these keeps that refusal.
            lenient: memo
                .notes
                .lenient
                .into_iter()
                .filter(|t| !memo.notes.strict.contains(t))
                .collect(),
            features: memo.features,
            hidden_oc: memo.hid,
            spent: memo.spent,
            cut: self.cut,
            pdfwrite_stops: self.pdfwrite_stops,
            default_gs_differs: self.default_gs_differs,
            pattern_nested: self.pattern_nested,
            tk_in_text: self.tk_in_text,
            form_resources_differs: self.form_resources_differs,
            device_read: self.device_read,
            default_applied: self.default_applied,
            page_cs: self.page_cs,
            inks: Inks {
                spots: self.inks.spots,
                dropped: self.inks.dropped,
                all: self.inks.all,
                capacity: self.inks.capacity,
                first: self.inks.first,
                further: self.inks.recorder.further,
                further_cut: self.inks.recorder.cut,
            },
        }
    }

    /// The page frame: the `/Contents` parts as one stream.
    fn start(&mut self) -> Result<(), Error> {
        let page = self.page;
        // The run of one annotation takes the page object as measured by the page's own run
        // before it ([`Memo::page_measured`]).
        if self.pick.is_some() {
            self.memo.page_measured(page)?;
        }
        self.memo.page(page)?;
        for warning in page.warnings() {
            self.memo.notes.push(warning.clone());
        }
        self.page_context = self.memo.page_context(page)?;
        // The run of one annotation takes the list its caller read once per page (a read per
        // annotation grew as the square of their number); so does the flattening census,
        // whose answers are for the annotations of that list.
        if let Some(list) = self.given.take() {
            self.memo.given_annotations(list, self.pick)?;
        }
        // The run of one annotation or of the markup annotations reads no page content.
        let parts = match self.pick {
            Some(_) => Vec::new(),
            None if self.markup_alone => Vec::new(),
            None => {
                let (read, omitted) = page.contents_omitted()?;
                self.read_omitted_set(omitted);
                self.memo.absorb(read)
            }
        };
        let page_id = page.id().unwrap_or(ObjId::new(0, 0));
        let mut decoded = Vec::with_capacity(parts.len());
        // The join of the parts is a copy: repeats of one part in `/Contents` do not spend the
        // unpacking memory, but the join grows. Its length with the repeats is within `decoded`.
        //
        let mut joined = 0usize;
        for (index, part) in parts.iter().enumerate() {
            // A part whose external file gives no data (ISO 32000-2, 7.3.8.2) is skipped with
            // `pdf.external_file`, in every reading; the stop variant refuses. The page model keeps
            // listing it, so Transfer and the content edits still see the part. A file over what
            // the run left of its decode budget gives no data either: that check follows a failed
            // decode only, as a part the run decoded already is answered from the cache and reads
            // and charges nothing. A Limit from decoding an external part (the bytes read plus
            // decoded overflow the remainder, or `/FFilter` unpacks past it) skips it too: the page
            // is never refused with `pdf.limit` because of an external stream alone.
            //
            //
            let left = self
                .memo
                .limits
                .decoded
                .saturating_sub(self.memo.spent.decoded);
            let read = match part
                .stream()
                .and_then(|stream| self.memo.doc.external_file(&stream.dict, usize::MAX))
            {
                Some(Err(text)) => Err(text),
                // Under the gs reading the part is read by `decode_content`.
                _ => match if self.it.gs_reading {
                    self.memo.decode_content(part)
                } else {
                    self.memo.decode(part).map(|bytes| (bytes, None))
                } {
                    Ok(decoded) => Ok(decoded),
                    Err(error) => match part
                        .stream()
                        .and_then(|stream| self.memo.doc.external_file(&stream.dict, left))
                    {
                        Some(Err(text)) => Err(text),
                        Some(Ok(path)) if error.kind == ErrorKind::Limit => {
                            Err(format!("{}: {}", path.display(), error.message))
                        }
                        _ => return Err(error),
                    },
                },
            };
            let bytes = match read {
                Ok((bytes, kind)) => {
                    if let Some(kind) = kind {
                        let omit = Omit::part(Painted::Stream, "stream_data")
                            .bounds(Bounds::None)
                            .object(part.id());
                        self.decode_note(kind, omit, 0);
                    }
                    self.ended_early(part, None, 0);
                    bytes
                }
                Err(text) => {
                    let text = format!("/Contents: external stream file {text}");
                    if self.it.gs_stop {
                        return Err(Error {
                            kind: ErrorKind::Malformed,
                            message: format!("{text}{}", ifpdf_model::GS_STOP),
                            object: page.id(),
                            offset: None,
                        });
                    }
                    let text = format!("{text}: the stream is skipped");
                    // The part's record, with the note.
                    let omit = Omit::whole(Painted::Stream, "external_file")
                        .bounds(Bounds::None)
                        .object(part.id());
                    self.birth(omit, "pdf.external_file", &text, 0);
                    self.memo.notes.push(Warning {
                        code: "pdf.external_file",
                        text,
                        object: page.id(),
                        offset: None,
                    });
                    continue;
                }
            };
            if parts.len() > 1 {
                joined = joined.saturating_add(bytes.len()).saturating_add(1);
                if joined > self.it.options.limits.decoded {
                    return Err(limit(
                        "decompression limit exceeded: joining the /Contents parts with repeats",
                        page.id(),
                    ));
                }
            }
            let id = part.id().unwrap_or_else(|| part.holder());
            decoded.push((
                bytes,
                crate::events::StreamRef::Contents {
                    part: index as u32,
                    id,
                },
            ));
        }
        if parts.len() > 1 {
            self.joined = joined;
        }
        let content = Arc::new(Content::joined(
            decoded,
            crate::events::StreamRef::Object(page_id),
        ));
        let read = page.group()?;
        let mut inks = None;
        let mut ignored = None;
        // `Force::opaque`: the page group is not announced.
        let group = match self.memo.absorb(read) {
            Some(value) if !self.force.opaque => {
                self.memo.hold(&value)?;
                // The page resources are looked up, a name not found keeps its reading (absent,
                // no note).
                //
                let nested = self.group_cs_nested(&value, crate::ops::NameLookup::Page)?;
                // The page run only (the run of one annotation keeps its reading).
                let unresolved = match (self.pick, &nested) {
                    (None, Some(crate::ops::Nested::Unknown(name))) => Some(name.clone()),
                    (None, Some(crate::ops::Nested::Resource(name, found, _)))
                        if crate::space::unknown_family_array(&mut self.memo, found)? =>
                    {
                        Some(name.clone())
                    }
                    _ => None,
                };
                let (mut group, name) = self.group(&value, nested)?;
                // A held value that does not parse is not read as that resource.
                let parsed = group.as_ref().is_some_and(|group| group.space.is_some());
                if let Some(crate::ops::GroupName::Note(note)) = &name
                    && (parsed || !matches!(note, crate::ops::NestedNote::Resource(_)))
                {
                    self.nested_note("page group", note, 0);
                }
                // On a page whose resources hold a transparency sign gs ignores the whole page
                // group whose `/CS` gives no space, `/K` and `/I` included, and stops on it
                // under `-dPDFSTOPONERROR`.
                //
                if let Some(name) = unresolved
                    && self.page_sign()?
                {
                    ignored = Some(name);
                    group = None;
                }
                if let Some(group) = &mut group {
                    inks = self.group_select(group, true, 0)?;
                }
                if let Some(group) = &group
                    && group.transparency
                {
                    self.memo.feature(Feature::PageGroup);
                    self.group_features(group, true);
                }
                // After the census features (`group_space` shows where), before the space reaches
                // the render. Any `/Group`: the render composes every page group dictionary (the
                // gs rule of its `page_group`), so an excluded space of one that is not a
                // transparency group would refuse the page there.
                //
                if let Some(group) = &mut group {
                    self.page_group_forbidden(group);
                    if group.transparency {
                        self.page_cs = group.space.clone().or_else(|| group.color_space.clone());
                    }
                }
                group
            }
            _ => None,
        };
        let start = Matrix::start(self.it.options.device);
        let frame = NewFrame {
            scope: ScopeData::Page { group },
            level: Level::Page,
            content,
            context: self.page_context,
            inherited: None,
            void: false,
            state: GState::new(start),
            mode: Mode::default(),
            object: None,
            key: None,
        };
        self.enter(frame)?;
        if let Some(name) = ignored {
            self.stop_repair(
                format!(
                    "page group: /CS /{} gives no colour space on a page with transparency: the \
                     page group is ignored",
                    quoted(name.as_bytes())
                ),
                0,
            );
        }
        if let Some(inks) = inks {
            self.register(&inks, 0)?;
        }
        Ok(())
    }

    /// Whether the page resources hold a transparency sign ([`crate::compositor::signs`]) as the
    /// render asks it: with the interpreter's annotations, `/BM` as an array no sign. A walk over a
    /// limit is the run's `pdf.limit` error.
    fn page_sign(&mut self) -> Result<bool, Error> {
        let options = &self.it.options;
        let page = self.page;
        crate::compositor::signs(
            self.memo.doc,
            page,
            options.annotations,
            false,
            &options.limits,
        )
        .map(|walked| walked.found)
        .map_err(|exceeded| {
            limit(
                format!(
                    "{} limit exceeded: the transparency sign walk of the page needs {}, the limit \
                     is {}",
                    exceeded.what, exceeded.need, exceeded.limit
                ),
                page.id(),
            )
        })
    }

    /// The `/Group` dictionary: a group for any dictionary, the `/S /Transparency` feature and
    /// the spaces from `/CS` and `/ColorSpace` separately. The census features are set by the
    /// caller ([`Run::group_features`]). `nested` is the reading of a `/CS` name under the gs
    /// reading at the caller's site, with what it gives beside the group.
    ///
    pub(crate) fn group(
        &mut self,
        value: &Value,
        nested: Option<crate::ops::Nested>,
    ) -> Result<crate::ops::GroupRead, Error> {
        use crate::ops::{GroupName, Nested, NestedNote};
        if value.dict().is_none() {
            return Ok((None, None));
        }
        let get = |memo: &mut Memo<'d>, key: &[u8]| -> Result<Option<Value>, Error> {
            match value.key(key) {
                Some(child) => crate::read::resolve(memo, child),
                None => Ok(None),
            }
        };
        let subtype = get(&mut self.memo, b"S")?;
        let transparency = subtype
            .as_ref()
            .and_then(Value::object)
            .and_then(Object::as_name)
            == Some(b"Transparency".as_slice());
        let flag = |found: Option<Value>| {
            found
                .as_ref()
                .and_then(Value::object)
                .is_some_and(|object| matches!(object, Object::Bool(true)))
        };
        let isolated = flag(get(&mut self.memo, b"I")?);
        let knockout = flag(get(&mut self.memo, b"K")?);
        let note = nested
            .as_ref()
            .and_then(|nested| NestedNote::of("/CS", nested))
            .map(GroupName::Note);
        let (space, name) = match (get(&mut self.memo, b"CS")?, nested) {
            (Some(_), Some(Nested::Device(_, device))) => (Some(Arc::new(device)), note),
            (Some(_), Some(Nested::Resource(_, found, _))) => (
                crate::space::as_before(self.space_of(found, false)?.0).ok(),
                note,
            ),
            (Some(found), Some(Nested::Unknown(name))) => (
                crate::space::as_before(self.space_of(found, false)?.0).ok(),
                Some(GroupName::Unfound(name)),
            ),
            (Some(found), None) => (
                crate::space::as_before(self.space_of(found, false)?.0).ok(),
                None,
            ),
            (None, _) => (None, None),
        };
        let color_space = match get(&mut self.memo, b"ColorSpace")? {
            Some(found) => crate::space::as_before(self.space_of(found, false)?.0).ok(),
            None => None,
        };
        Ok((
            Some(Group {
                value: value.clone(),
                transparency,
                isolated,
                knockout,
                space,
                color_space,
            }),
            name,
        ))
    }

    /// The family of a group colour space that ISO 32000-2 §11.6.6, Table 145 (`CS`) excludes:
    /// Lab, an ICCBased whose profile header says `Lab `, Pattern, Indexed, Separation and DeviceN
    /// (NChannel included); `None` for a device or CIE-based space, and for an ICCBased whose
    /// header is not read (the render's converter decides it then).
    fn group_space_forbidden(&mut self, space: &ColorSpace) -> Option<&'static str> {
        match space {
            ColorSpace::Lab(_) => Some("Lab"),
            ColorSpace::IccBased { profile, .. } => profile
                .value()
                .filter(|value| crate::read::Reads::profile_header(&mut self.memo, value).lab())
                .map(|_| "ICCBased Lab"),
            ColorSpace::Indexed { .. }
            | ColorSpace::Pattern { .. }
            | ColorSpace::Separation { .. }
            | ColorSpace::DeviceN { .. } => Some(space.family()),
            _ => None,
        }
    }

    /// The space of a page group that §11.6.6 excludes (D6) is ignored with a
    /// `pdf.content` note naming the clause: the page is composed as without it, as gs draws it.
    /// Only the key that gives the space is checked: `/CS`, or `/ColorSpace` without it (as the
    /// page space takes them); an excluded one clears both, so a `/ColorSpace` beside an excluded
    /// `/CS` is not taken in its place.
    ///
    fn page_group_forbidden(&mut self, group: &mut Group) {
        let (key, space) = match (&group.space, &group.color_space) {
            (Some(space), _) => ("CS", space.clone()),
            (None, Some(space)) => ("ColorSpace", space.clone()),
            (None, None) => return,
        };
        if let Some(family) = self.group_space_forbidden(&space) {
            self.content(
                format!(
                    "page group: /{key} {family} is not a group colour space (ISO 32000-2 \
                     §11.6.6, Table 145: a device or CIE-based space): ignored, the page is \
                     composed as without it"
                ),
                0,
            );
            group.space = None;
            group.color_space = None;
        }
    }

    /// The features of the transparency group of a page or form: `/I`, `/K`, and for an isolated
    /// one (a page group is always isolated, §11.4.7) a space without a model (CalRGB, CalGray,
    /// Lab, DeviceN and others except DeviceGray, DeviceRGB, DeviceCMYK and ICCBased).
    ///
    ///
    pub(crate) fn group_features(&mut self, group: &Group, page: bool) {
        if group.isolated {
            self.memo.feature(Feature::GroupIsolated);
        }
        if group.knockout {
            self.memo.feature(Feature::GroupKnockout);
        }
        if page || group.isolated {
            let modeled = |space: &Option<Arc<ColorSpace>>| {
                space.as_deref().is_none_or(|space| {
                    matches!(
                        space,
                        ColorSpace::DeviceGray
                            | ColorSpace::DeviceRGB
                            | ColorSpace::DeviceCMYK
                            | ColorSpace::IccBased { .. }
                    )
                })
            };
            if !modeled(&group.space) || !modeled(&group.color_space) {
                self.memo.feature(Feature::GroupSpace);
            }
        }
    }

    pub(crate) fn frame(&self) -> Option<&Frame<'d>> {
        self.frames.last()
    }

    pub(crate) fn frame_mut(&mut self) -> Option<&mut Frame<'d>> {
        self.frames.last_mut()
    }

    /// Whether it is visible now: the marked content stack without hiding entries.
    pub(crate) fn visible(&self) -> bool {
        self.hidden == 0
    }

    /// Whether the features that compose the page where gs finds no sign are given: not under
    /// `Force::opaque` and not in the gs mode. `Force::opaque` is a second guard: no group, state
    /// or mask is read under it, so no test tells this condition alone.
    pub(crate) fn announces(&self) -> bool {
        !(self.force.opaque || self.it.gs_mode)
    }

    /// Beside the feature of a transparent paint or state: the features that compose the page where
    /// gs finds no sign, where [`Run::announces`] them: one for an annotation's appearance, one for
    /// the rest of the content. An annotation frame above the page is always second from the
    /// bottom, whatever the levels over it.
    pub(crate) fn composes(&mut self) {
        if !self.announces() {
            return;
        }
        let root = self.frames.get(1);
        let feature = if root.is_some_and(|frame| frame.level == Level::Annotation) {
            Feature::AnnotationComposes
        } else {
            Feature::ContentComposes
        };
        self.memo.feature(feature);
    }

    /// Enter a region. A repeat skip in `inks` and the sink reply `Skip`: the region is not
    /// executed, `leave` comes at once. `Ok(true)`: the frame is pushed.
    pub(crate) fn enter(&mut self, mut new: NewFrame<'d>) -> Result<bool, Error> {
        if new.level != Level::Page && self.frames.len() > self.it.options.limits.depth {
            return Err(limit("page region nesting limit exceeded", new.object));
        }
        // `inks` executes mask groups as forms, with repeat skipping: their features are in the
        // census; they give no spot colourants (`Mode::mask`).
        self.ask_inherited(&mut new);
        let starts = new.key.as_ref().and_then(|key| key.starts.as_ref());
        if let Some(starts) = starts {
            self.charge(START_WORK.saturating_mul(starts.len() as u64))?;
        }
        let internal_skip = self.repeat_of(new.key.as_ref()).is_some();
        if internal_skip {
            return Ok(false);
        }

        match self.sink.enter(&new.scope.view()) {
            Flow::Continue => {}
            Flow::Skip => {
                self.sink.leave(&new.scope.view());
                self.charge(REGION_WORK)?;
                return Ok(false);
            }
            Flow::Stop => {
                self.stopped = true;
                return Ok(false);
            }
        }
        self.charge(REGION_WORK)?;
        // Neither the annotation region nor its appearance counts as a form nesting level in gs: an
        // appearance with a chain of 511 forms is drawn, with 512 it is not, like a chain in the
        // page content (`z2_forms.py`).
        if new.level == Level::Form {
            self.forms += 1;
            if self.forms >= GS_FORMS {
                let at = self.place_of(new.object);
                self.memo.notes.push(Warning {
                    code: "pdf.gs_limit",
                    text: format!("form nesting of {GS_FORMS} and more: executed by the standard"),
                    object: at.0,
                    offset: at.1,
                });
            }
        }
        let top = self.marks.last().map_or(0, |mark| mark.serial);
        // Its own part of the clip chain is on top of the part shared with the calling frame; a
        // frame with a new state (a soft mask group, a cell) has no shared part except the initial
        // one.
        let (clip_base, caller_state) = match self.frames.last() {
            Some(parent) => {
                self.below += parent.segments();
                self.below_nodes += parent.nodes();
                (
                    (
                        new.state.clip_segments.min(parent.state.clip_segments),
                        new.state.clip_nodes.min(parent.state.clip_nodes),
                    ),
                    parent.state.own(parent.origin()),
                )
            }
            None => ((0, 0), (0, 0)),
        };
        // The state of the calling frame waits for the return, as a copy of `q` does: its dash is
        // within the same limit.
        self.below_state += caller_state.1;
        let place = self.place_of(new.object).0;
        self.hold_dash(caller_state.0, place)?;
        let glyph_hidden = self.frames.last().is_some_and(|parent| parent.glyph_hidden)
            || matches!(new.scope, ScopeData::Glyph { render: 3 | 7, .. });
        let origin = Arc::new(new.state.clone());
        if self.layers {
            let below = self.frame_layers.last().copied().unwrap_or(0);
            let own = match new.level {
                Level::Annotation => self.annotation_oc,
                Level::Pattern => self.cell_oc,
                _ => self.xobject_oc,
            };
            let layers = self.memo.layer_union(below, own)?;
            self.frame_layers.push(layers);
        }
        if let Some(left) = &mut self.left_out {
            left.enter(&new.scope, new.level);
        }
        // `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` of the stream are parsed on entry, as gs
        // does (measurement Sh0.9): not for a Type 3 glyph and a pattern cell.
        //
        let entered = (!matches!(new.level, Level::Glyph | Level::Pattern)).then_some(new.context);
        // The gs context: a form without its own `/Resources` has the gs context of the caller,
        // the others have the context of their own frame; so does a form whose `/Resources` is
        // null or refers to an undefined object.
        let gs_context = if new.level == Level::Form && new.inherited.is_some() && !new.void {
            self.caller_gs_context()
        } else {
            new.context
        };
        if gs_context != new.context {
            self.gs_split += 1;
        }
        self.frames.push(Frame {
            scope: new.scope,
            level: new.level,
            content: new.content,
            ends: EndSearch::default(),
            pos: 0,
            context: new.context,
            gs_context,
            inherited: new.inherited,
            void: new.void,
            state: new.state,
            saved: Vec::new(),
            path: PathBuild::default(),
            text: None,
            operands: VecDeque::new(),
            first: None,
            dropped: false,
            poisoned: false,
            gs_skip: false,
            unpaired: false,
            poisoned_hex: false,
            nul_dict: None,
            long_number: false,
            marks: 0,
            brace: false,
            held: None,
            token_repair: None,
            compat: 0,
            mode: new.mode,
            cont: None,
            object: new.object,
            key: new.key,
            marks_at: (self.marks.len(), top),
            executed: 0,
            id: self.made,
            clip_base,
            caller_state,
            weight: 0,
            bytes: 0,
            heavy: false,
            origin,
            current: 0,
            shadow: [None, None],
            borrowed: false,
            rest: None,
            glyph_hidden,
            gs_default: [None, None, None],
        });
        self.made += 1;
        self.measure();
        self.relayer()?;
        if let Some(context) = entered {
            self.entered_defaults(context)?;
        }
        Ok(true)
    }

    /// The fields of the census key by the `state` of the new region; the caller is the top frame.
    /// The root is the annotation if an annotation frame lies above the page frame: it is always
    /// second from the bottom (`Cont::Annotations`).
    pub(crate) fn census_key(&self, state: &GState<'d>) -> Option<Box<CensusKey>> {
        let halftone = |state: &GState<'d>| {
            (self.it.census_detail != crate::CensusDetail::Base)
                .then(|| HalftoneKey::of(state.device.halftone.as_ref()))
        };
        self.census.then(|| {
            Box::new(CensusKey {
                fill: Signature::of(&state.fill.space),
                stroke: Signature::of(&state.stroke.space),
                annotation: self
                    .frames
                    .get(1)
                    .is_some_and(|frame| frame.level == Level::Annotation),
                glyph_hidden: self.frame().is_some_and(|frame| frame.glyph_hidden),
                direct: DirectPattern::of(state),
                starts: starts(state)
                    .into_iter()
                    .map(|start| CensusStart {
                        fill: Signature::of(&start.fill.space),
                        stroke: Signature::of(&start.stroke.space),
                        direct: DirectPattern::of(start),
                        halftone: halftone(start),
                    })
                    .collect(),
                halftone: halftone(state),
                layers: self.context,
                values: self
                    .values
                    .then(|| Box::new(ValuesKey { words: Words(None) })),
            })
        })
    }

    fn place_of(&self, object: Option<ObjId>) -> (Option<ObjId>, Option<usize>) {
        match self.frame() {
            Some(frame) => {
                let pos = frame.content.pos(frame.current);
                (Some(pos.stream.id()), Some(pos.offset as usize))
            }
            None => (object, None),
        }
    }

    /// A warning at the place `at` of the current frame. A `pdf.gs_repair` note refuses (the
    /// census flag `gs_repair`, [`Outcome::refused`](crate::Outcome::refused)) only under the stop
    /// variant of the document, wherever it refused before (a soft mask group, the rest of a
    /// hexadecimal string, a kept annotation's appearance included: gs unmeasured there); without
    /// it the note is drawn, as [`Run::drawn_repair`] (the operator is skipped, a painting
    /// operator's record born by [`Run::omitting`]). The never-stops mark of the `pdfwrite` check
    /// is set in both.
    #[cold]
    #[inline(never)]
    pub(crate) fn note(&mut self, code: &'static str, text: impl Into<String>, at: usize) {
        if self.quiet {
            return;
        }
        self.flush_held();
        let text = text.into();
        if code == "pdf.gs_repair" {
            if self.it.gs_stop {
                self.memo.feature(Feature::GsRepair);
                self.memo.notes.refused(&text);
            } else {
                self.memo.notes.drawn(&text);
            }
            // `nullpage` does not stop in a pattern cell.
            let pattern = self.it.patterns_never_stop
                && self
                    .frames
                    .iter()
                    .any(|frame| frame.level == Level::Pattern);
            if pattern {
                self.memo.notes.lenient(&text);
            } else {
                self.memo.notes.strict(&text);
            }
        }
        self.push_note(code, text, at);
    }

    /// Class G that gs `pdfwrite` never stops on under `-dPDFSTOPONERROR`: [`Run::repair`] (the
    /// page refuses only under the stop variant, as [`Run::note`]), and the text goes to
    /// [`Outcome::lenient`](crate::Outcome::lenient), which only the `pdfwrite` check reads.
    ///
    #[cold]
    #[inline(never)]
    pub(crate) fn lenient_repair(&mut self, text: impl Into<String>, at: usize) {
        self.flush_held();
        let text = text.into();
        if self.it.gs_stop {
            self.memo.feature(Feature::GsRepair);
            self.memo.notes.refused(&text);
        } else {
            self.memo.notes.drawn(&text);
        }
        self.memo.notes.lenient(&text);
        self.push_note("pdf.gs_repair", text, at);
    }

    /// The entry of [`Run::note`] without the census flag.
    fn push_note(&mut self, code: &'static str, text: String, at: usize) {
        self.owed = self.owed.saturating_add(NOTE_WORK);
        let (object, offset) = match self.frame() {
            Some(frame) => {
                let pos = frame.content.pos(at);
                (Some(pos.stream.id()), Some(pos.offset as usize))
            }
            None => (self.page.id(), None),
        };
        if let Some(omit) = self.omitting.take() {
            if omit.path {
                if let Some(frame) = self.frames.last_mut() {
                    frame.path.skipped.get_or_insert(PathSkip {
                        reason: omit.reason,
                        family: omit.family,
                        code,
                        text: text.clone(),
                        at,
                    });
                }
            } else if omit.mask {
                let (stream, offset) = self.place_at(at);
                self.mask_pending = Some(Omitted {
                    kind: omit.kind,
                    reason: omit.reason,
                    clause: omit.clause_of(code, &text),
                    code,
                    text: text.clone(),
                    bounds: self.bounds(&omit),
                    object: omit.object,
                    stream,
                    offset,
                    whole: false,
                });
            } else {
                self.birth(omit, code, &text, at);
            }
        }
        self.mend(code, &text, object, offset);
        if self.tokens && code == "pdf.gs_repair" {
            self.token_mend(code, &text, object, offset);
        }
        self.memo.notes.push(Warning {
            code,
            text,
            object,
            offset,
        });
    }

    /// The `pdf.by_standard` note of a reference chain, once per page.
    pub(crate) fn chain_note(&mut self, text: String, at: usize) {
        if self.chains_said.insert(text.clone()) {
            self.note(crate::BY_STANDARD, text, at);
        }
    }

    /// Class 2 and A: `pdf.content`.
    pub(crate) fn content(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.content", text, at);
    }

    /// Class G: `pdf.gs_repair`, the operator is skipped; the page refuses only under the stop
    /// variant ([`Run::note`]).
    pub(crate) fn repair(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.gs_repair", text, at);
    }

    /// The note `note` gives births the record of `omit` (`None`: no record), with
    /// that note's code and text; the one way the interpreter births records
    /// ([`Run::push_note`] takes it). A note `note` does not give drops it.
    pub(crate) fn omitting(&mut self, omit: Option<Omit>, note: impl FnOnce(&mut Self)) {
        self.omitting = omit;
        note(self);
        self.omitting = None;
    }

    /// The note `note` gives says that the content stream being run ends early (`truncated`), by
    /// `clause`: what followed is lost.
    pub(crate) fn truncated(&mut self, clause: &'static str, note: impl FnOnce(&mut Self)) {
        self.omitting(Some(Omit::truncated(clause).past_hidden()), note);
    }

    /// The record of the content stream `value`, entered at `at`, whose compressed data end before
    /// their last block ([`crate::memo::Memo::ended_early`]): at every entry, the note is one per
    /// decode. A stream cut inside an operand gives two records, this one and that of the operand.
    /// `outer`: the paint that runs it as its cell or glyph.
    pub(crate) fn ended_early(&mut self, value: &Value, outer: Option<&Outer>, at: usize) {
        let Some((code, text)) = self.memo.ended_early(value) else {
            return;
        };
        let omit = Omit {
            outer: outer.cloned(),
            ..Omit::truncated("ISO 32000-2 7.4.4").object(value.id())
        };
        self.birth(omit, code, &text, at);
    }

    /// The note `note` gives marks the soft mask occurrence `omit` leaves out (`mask_dropped`) in
    /// the state of the frame `index` (the top one for None): the first paint
    /// drawn under it births the record, with that note's code, text and place and the bounds
    /// at this point. None while the options leave soft masks out.
    pub(crate) fn mask_omitting(
        &mut self,
        omit: Omit,
        index: Option<usize>,
        note: impl FnOnce(&mut Self),
    ) {
        self.omitting = (!self.force.opaque).then_some(Omit { mask: true, ..omit });
        note(self);
        self.omitting = None;
        let Some(record) = self.mask_pending.take() else {
            return;
        };
        let mark = Arc::new(MaskOmit {
            said: std::sync::atomic::AtomicBool::new(false),
            record,
        });
        let index = index.unwrap_or(self.frames.len().saturating_sub(1));
        if let Some(frame) = self.frames.get_mut(index) {
            frame.state.mask_omit = Some(mark);
        }
    }

    /// The note `note` gives marks the fill (`stroke` false) or stroke colour as left without
    /// its pattern ([`GState::pattern_gone`]): the paints with that colour birth its record, for
    /// `reason`. `clause`: the one of a record whose note's text names none.
    pub(crate) fn pattern_omitting(
        &mut self,
        stroke: bool,
        reason: &'static str,
        clause: Option<&'static str>,
        note: impl FnOnce(&mut Self),
    ) {
        self.omitting = Some(Omit {
            mask: true,
            ..Omit::whole(Painted::Fill, reason)
        });
        note(self);
        self.omitting = None;
        let Some(record) = self.mask_pending.take() else {
            return;
        };
        let clause = clause.filter(|_| !record.text.contains("ISO 32000"));
        if let Some(frame) = self.frames.last_mut() {
            let [fill, line] = &mut frame.state.pattern_gone;
            *(if stroke { line } else { fill }) = Some(Arc::new(PatternGone {
                reason,
                clause: record.clause.or(clause),
                code: record.code,
                text: record.text,
            }));
        }
    }

    /// The record of a soft mask occurrence left out, at the first paint drawn under it
    /// ([`GState::mask_omit`]); inside a cell or a glyph folded as every inner record.
    fn mask_birth(&mut self) {
        let Some(mark) = self.frame().and_then(|frame| frame.state.mask_omit.clone()) else {
            return;
        };
        if mark.said.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let record = &mark.record;
        if let Some(outer) = self.inner().cloned() {
            let first = self.folded.first(
                outer.occurrence,
                record.stream,
                record.offset,
                record.reason,
            );
            let folded = Omitted {
                kind: outer.kind,
                bounds: outer.bounds,
                object: outer.object,
                stream: outer.stream,
                offset: outer.offset,
                whole: false,
                ..record.clone()
            };
            if first {
                self.sink.omitted(folded);
            }
            return;
        }
        self.sink.omitted(record.clone());
    }

    /// The records of what the page reader left out: the parts of the content at the start of the
    /// page's run, `/Annots` and its items at the start of its annotations.
    fn read_omitted_set(&mut self, set: ifpdf_model::Omissions) {
        if self.cutting {
            return;
        }
        // The reader's list is full when it counts more: so is the sink's after it, which then
        // only counts what it is given; each count goes as a record of its reason (no text: it
        // is counted, not kept).
        let last = set.list.last().map(|record| Omitted {
            text: String::new(),
            ..record.clone()
        });
        for record in set.list {
            self.sink.omitted(record);
        }
        if let Some(last) = last {
            for (reason, count) in set.more {
                for _ in 0..count {
                    self.sink.omitted(Omitted {
                        reason,
                        ..last.clone()
                    });
                }
            }
        }
    }

    /// The records the reader left with an annotation ([`ifpdf_model::Annotation::omitted`]), at
    /// the annotation the run draws.
    pub(crate) fn read_omitted(&mut self, records: &[Omitted]) {
        if self.cutting {
            return;
        }
        if !records.is_empty() {
            self.annotation_omits();
        }
        for record in records {
            self.sink.omitted(record.clone());
        }
    }

    /// The annotation the flattening census is at has a record of its own.
    fn annotation_omits(&mut self) {
        if let Some(answer) = self.kept.as_mut().and_then(|answers| answers.last_mut()) {
            answer.omits = true;
        }
    }

    /// The content stream and the offset of a note at `at`, as [`Run::push_note`] gives them.
    pub(crate) fn place_at(&self, at: usize) -> (Option<ObjId>, Option<usize>) {
        match self.frame() {
            Some(frame) => {
                let pos = frame.content.pos(at);
                (Some(pos.stream.id()), Some(pos.offset as usize))
            }
            None => (self.page.id(), None),
        }
    }

    /// The record of `omit` with the note (`code`, `text`) at `at`: `stream`
    /// and `offset` as [`Run::push_note`] computes them, the bounds by §4 from the frame's state.
    /// None in hidden content (but [`Omit::past_hidden`] in the stream's own section), under a cut or a dropped soft mask
    /// group, in a region that paints nothing and for what the options leave out (§1).
    pub(crate) fn birth(&mut self, omit: Omit, code: &'static str, text: &str, at: usize) {
        let Some(spot) = self.spot(&omit, at) else {
            return;
        };
        if matches!(omit.kind, Painted::Annotation) {
            self.annotation_omits();
        }
        let (stream, offset) = spot.place;
        if let Some(occurrence) = spot.fold
            && !self.folded.first(occurrence, stream, offset, omit.reason)
        {
            return;
        }
        self.sink.omitted(Omitted {
            kind: spot.kind,
            reason: omit.reason,
            clause: omit.clause_of(code, text),
            code,
            text: text.to_string(),
            bounds: spot.bounds,
            object: spot.object,
            stream: spot.stream,
            offset: spot.offset,
            whole: spot.whole,
        });
    }

    /// Whether every section that hides now was opened by the stream being run: a marked-content
    /// sequence lies within one content stream (ISO 32000-2, 14.6.1), so an `EMC` lost with the end
    /// of this one can close none of the caller's.
    fn hidden_by_itself(&self) -> bool {
        let entry = self.frame().map_or(0, |frame| frame.marks_at.0);
        let own = self.marks.get(entry..).unwrap_or_default();
        own.iter().filter(|mark| mark.hides).count() == self.hidden
    }

    /// The object of a record of `omit` born at `at`, an omission's or a repair's: None where the
    /// conditions of [`Run::birth`] do not hold.
    pub(crate) fn spot(&self, omit: &Omit, at: usize) -> Option<Spot> {
        let visible = self.visible() || (omit.past_hidden && self.hidden_by_itself());
        if self.cutting || self.dropping() || !visible {
            return None;
        }
        if self.frame().is_some_and(|frame| frame.mode.paint_off) {
            return None;
        }
        let dropped = match omit.kind {
            Painted::Fill | Painted::Stroke | Painted::FillStroke | Painted::Shading => {
                self.drops(Dropped::Vector)
            }
            Painted::Image | Painted::InlineImage => self.drops(Dropped::Image),
            Painted::Text => self.drops(Dropped::Text { type3: false }),
            _ => false,
        };
        if dropped {
            return None;
        }
        // An annotation's own record: its note has no place in a stream.
        let place = match omit.kind {
            Painted::Annotation => (None, None),
            _ => self.place_at(at),
        };
        // Inside a cell or a glyph: the outer paint's record, once per inner place and reason;
        // a show's own glyph sites so too, whole as the site says.
        let inside = self.inner().is_some();
        if let Some(outer) = omit.outer.as_ref().or(self.inner()) {
            return Some(Spot {
                kind: outer.kind,
                bounds: outer.bounds,
                object: outer.object,
                stream: outer.stream,
                offset: outer.offset,
                whole: omit.whole && !inside,
                fold: Some(outer.occurrence),
                place,
            });
        }
        Some(Spot {
            kind: omit.kind,
            bounds: self.bounds(omit),
            object: omit.object,
            stream: place.0,
            offset: place.1,
            whole: omit.whole,
            fold: None,
            place,
        })
    }

    /// The outer paint of the innermost cell or glyph being run (each keeps the outermost).
    pub(crate) fn inner(&self) -> Option<&Outer> {
        self.frames
            .iter()
            .rev()
            .find_map(|frame| match &frame.scope {
                ScopeData::Pattern { outer, .. } | ScopeData::Glyph { outer, .. } => Some(outer),
                _ => None,
            })
    }

    /// The outer context of a cell or a glyph the paint `kind` at `at` runs:
    /// inside a cell or a glyph the outermost; else a new occurrence with `bounds` and the
    /// operator's place, `object` set by [`Outer::object`]'s caller.
    pub(crate) fn outer(&mut self, kind: Painted, bounds: Option<Rect>, at: usize) -> Outer {
        if let Some(outer) = self.inner() {
            return outer.clone();
        }
        self.occurrences += 1;
        let (stream, offset) = match self.frame() {
            Some(frame) => {
                let pos = frame.content.pos(at);
                (Some(pos.stream.id()), Some(pos.offset as usize))
            }
            None => (self.page.id(), None),
        };
        Outer {
            kind,
            bounds,
            stream,
            offset,
            object: None,
            occurrence: self.occurrences,
        }
    }

    /// The bounds of a record in the page's default user space, from
    /// `ctm.exact` only.
    fn bounds(&self, omit: &Omit) -> Option<Rect> {
        if let Bounds::Page(rect) = &omit.bounds {
            return *rect;
        }
        let frame = self.frame()?;
        let ctm = &frame.state.ctm.exact;
        match &omit.bounds {
            Bounds::None => None,
            Bounds::Page(rect) => *rect,
            Bounds::Form { bbox, matrix } => {
                let inner = corners(bbox).map(|(x, y)| apply(matrix, x, y));
                box_of(inner.iter().map(|&(x, y)| apply(ctm, x, y)))
            }
            Bounds::Kind => match omit.kind {
                Painted::Fill | Painted::Stroke | Painted::FillStroke => {
                    self.path_box(&frame.path.path, omit.kind)
                }
                Painted::Image | Painted::InlineImage => self.unit_box(),
                Painted::Shading => frame.state.clip_bounds.within(self.page.media_box()),
                _ => None,
            },
            Bounds::Shading(bbox) => {
                let clip = frame.state.clip_bounds.within(self.page.media_box())?;
                match bbox {
                    Some(bbox) => {
                        let own = box_of(corners(bbox).iter().map(|&(x, y)| apply(ctm, x, y)))?;
                        meet(clip, own)
                    }
                    None => Some(clip),
                }
            }
        }
    }

    /// The unit square through `ctm.exact`: an image's box.
    pub(crate) fn unit_box(&self) -> Option<Rect> {
        let ctm = &self.frame()?.state.ctm.exact;
        box_of(corners(&UNIT).iter().map(|&(x, y)| apply(ctm, x, y)))
    }

    /// The box of `path` through `ctm.exact`: a stroke's widened by half the
    /// line width through the linear part of the matrix.
    pub(crate) fn path_box(&self, path: &Path, kind: Painted) -> Option<Rect> {
        let frame = self.frame()?;
        let ctm = &frame.state.ctm.exact;
        let inner = box_of(path_points(path).map(|(x, y)| apply(ctm, x, y)))?;
        match kind {
            Painted::Stroke | Painted::FillStroke => widened(inner, frame.state.line.width, ctm),
            _ => Some(inner),
        }
    }

    /// Class G drawn (a measured gs repair kind is drawn as gs): a gs
    /// repair kind measured equal to gs on synthetics is drawn as gs draws it, by default. The note
    /// `pdf.gs_repair` goes to [`Outcome::repairs`](crate::Outcome::repairs) as for
    /// [`Run::repair`], without the census flag `gs_repair` (the page does not refuse for it); its
    /// base text goes to [`Outcome::drawn`](crate::Outcome::drawn).
    ///
    #[cold]
    #[inline(never)]
    pub(crate) fn drawn_repair(&mut self, text: impl Into<String>, at: usize) {
        if self.quiet {
            return;
        }
        self.flush_held();
        let text = text.into();
        self.memo.notes.drawn(&text);
        self.push_note("pdf.gs_repair", text, at);
    }

    /// A drawn gs repair kind that gs stops on under `-dPDFSTOPONERROR`: [`Run::drawn_repair`], but
    /// with the stop variant of the document at a cut site ([`Run::cuts_here`]) the page content
    /// ends there ([`Run::cut`]), and in a soft mask group of [`Run::mask_drop_here`] the soft mask
    /// is dropped, and elsewhere where [`Run::stops_here`] the note refuses, with
    /// [`ifpdf_model::GS_STOP`] after the text. [`Run::drawn_repair`] is the class gs never stops
    /// on.
    pub(crate) fn stop_repair(&mut self, text: impl Into<String>, at: usize) {
        if self.cuts_here() {
            self.cut(text.into(), at);
        } else if let Some(index) = self.mask_drop_here() {
            self.drop_mask(index, text.into(), at);
        } else if self.stops_here() {
            self.repair(format!("{}{}", text.into(), ifpdf_model::GS_STOP), at);
        } else {
            self.drawn_repair(text, at);
        }
    }

    /// The fault of the tint function of `space` by the check of the target
    /// ([`crate::TintCheck::fault`]); an array of the function that an earlier one went through
    /// counts again ([`crate::Limits::items`]).
    pub(crate) fn tint_fault(&mut self, space: &ColorSpace) -> Result<Option<String>, Error> {
        let it = self.it;
        let Some(check) = &it.tint_check else {
            return Ok(None);
        };
        let memo = &mut self.memo;
        check.fault_telling(it.doc, space, &mut |list, elements| {
            memo.again(list, elements, FREE)
        })
    }

    /// With the stop variant of the document, a paint `name` of the fill or the stroke colour whose
    /// Separation or DeviceN space the target paints through a tint function that leaves fewer
    /// results than outputs ([`crate::TintCheck`]) goes to [`Run::stop_repair`], once per paint,
    /// the fill first. Not a Pattern, not in a cell of an uncoloured pattern or a `d1` glyph;
    /// without the stop variant or a check, never asked. Inside a soft mask group ([`Mode::mask`])
    /// the check is told so: there every colourant is painted through the tint function.
    ///
    pub(crate) fn tint_stop(
        &mut self,
        name: &[u8],
        fill: bool,
        stroke: bool,
        at: usize,
    ) -> Result<(), Error> {
        let it = self.it;
        if !it.gs_stop {
            return Ok(());
        }
        let Some(check) = &it.tint_check else {
            return Ok(());
        };
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        if frame.mode.uncolored || frame.mode.d1 {
            return Ok(());
        }
        let mask = frame.mode.mask;
        let colors = [
            (fill, "fill", &frame.state.fill),
            (stroke, "stroke", &frame.state.stroke),
        ];
        let colors = colors.map(|(asked, which, color)| {
            let space = &*color.space;
            let tinted = matches!(
                space,
                ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. }
            );
            (asked && tinted).then(|| {
                (
                    which,
                    Arc::clone(&color.space),
                    Arc::clone(&color.components),
                )
            })
        });
        let memo = &mut self.memo;
        let mut which = None;
        for (of, space, components) in colors.into_iter().flatten() {
            let walk = &mut |list: &Value, elements| memo.again(list, elements, FREE);
            if check.fewer_telling(it.doc, &space, &components, mask, walk)? {
                which = Some(of);
                break;
            }
        }
        let Some(which) = which else {
            return Ok(());
        };
        self.stop_repair(
            format!(
                "{}: the tint function of the {which} colour leaves fewer results than outputs",
                quoted(name)
            ),
            at,
        );
        Ok(())
    }

    /// A drawn gs repair kind that gs stops on under `-dPDFSTOPONERROR` in every stream kind, also
    /// the read-on note of a hexadecimal string with an invalid character inside an array or a
    /// dictionary operand. With the stop variant of the document: at a cut site the page content
    /// ends there ([`Run::cut`]); in a soft mask group of [`Run::mask_drop_at`] the soft mask is
    /// dropped; in any other soft mask group the note refuses with the never-stops mark of
    /// [`Run::lenient_repair`]; elsewhere it refuses, with [`ifpdf_model::GS_STOP`] after the text.
    /// Without it, and in the appearance of a kept annotation ([`Run::kept`]; gs `pdfwrite` keeping
    /// exits 0 on the hexadecimal kind at every appearance site), [`Run::drawn_repair`]. Not
    /// [`Run::stop_repair`]: its mask exception does not hold for these kinds.
    ///
    ///
    ///
    pub(crate) fn stop_repair_everywhere(&mut self, text: impl Into<String>, at: usize) {
        if !self.it.gs_stop || self.kept() {
            self.drawn_repair(text, at);
        } else {
            self.stop_or_cut(text.into(), at);
        }
    }

    /// The note of a dictionary whose items do not pair, dropped as an operand, inside an
    /// operand or as the dictionary of an inline image. Without the stop variant, and in the
    /// appearance of a kept annotation as in [`Run::stops_here`] (`l_p_annot`, `l_i_annot`: gs
    /// `pdfwrite` exits 0), [`Run::drawn_repair`]; with it as [`Run::stop_repair_everywhere`].
    ///
    pub(crate) fn unpaired_repair(&mut self, text: impl Into<String>, at: usize) {
        if !self.it.gs_stop || self.kept() {
            self.drawn_repair(text, at);
        } else {
            self.stop_or_cut(text.into(), at);
        }
    }

    /// Class 2 ([`Run::content`]), and the text with [`ifpdf_model::GS_STOP`] goes to
    /// [`Outcome::pdfwrite_stops`](crate::Outcome::pdfwrite_stops), which only the `pdfwrite` check
    /// reads.
    ///
    pub(crate) fn pdfwrite_stop(&mut self, text: &str, at: usize) {
        self.content(text, at);
        self.pdfwrite_mark(text);
    }

    /// The `pdfwrite` stop of [`Run::pdfwrite_stop`] without a note: the text with
    /// [`ifpdf_model::GS_STOP`] in [`Outcome::pdfwrite_stops`](crate::Outcome::pdfwrite_stops), the
    /// first of the run alone: gs stops there, and a page can hold any number of texts. (the note
    /// of a `#00` name in a property list is the reader's.)
    ///
    pub(crate) fn pdfwrite_mark(&mut self, text: &str) {
        if self.pdfwrite_stops.is_empty() {
            self.pdfwrite_stops
                .push(format!("{text}{}", ifpdf_model::GS_STOP));
        }
    }

    /// The note of a content stream read by [`crate::memo::Memo::decode_content`] otherwise than
    /// by the standard, at the place it is entered (`at`: the `Do` of a form). The incomplete last
    /// PNG row passed is drawn (gs is silent under `-dPDFSTOPONERROR`); the bytes decoded before a
    /// fault are [`Run::stop_repair`]. `part`: the record of the stream left out in part at a
    /// fault.
    ///
    pub(crate) fn decode_note(&mut self, kind: crate::memo::GsDecode, part: Omit, at: usize) {
        match kind {
            crate::memo::GsDecode::Tail(text) => self.drawn_repair(text, at),
            crate::memo::GsDecode::Fault(fault) => self.omitting(Some(part), |run| {
                run.stop_repair(
                    format!("content stream: {fault}: the bytes decoded before it read"),
                    at,
                );
            }),
        }
    }

    /// The note of an inline image dictionary inside a text object, as [`Run::unpaired_repair`]
    /// but with no cut at a cut site: with the stop variant it refuses there too.
    ///
    ///
    pub(crate) fn unpaired_repair_uncut(&mut self, text: impl Into<String>, at: usize) {
        if !self.it.gs_stop || self.kept() {
            self.drawn_repair(text, at);
        } else {
            self.stop_uncut(text.into(), at);
        }
    }

    /// The stop variant of [`Run::stop_repair_everywhere`] and [`Run::unpaired_repair`].
    fn stop_or_cut(&mut self, text: String, at: usize) {
        if self.cuts_here() {
            self.cut(text, at);
            return;
        }
        self.stop_uncut(text, at);
    }

    /// [`Run::stop_or_cut`] without its cut.
    fn stop_uncut(&mut self, text: String, at: usize) {
        if let Some(index) = self.mask_drop_at() {
            self.drop_mask(index, text, at);
            return;
        }
        let text = format!("{text}{}", ifpdf_model::GS_STOP);
        if self.frames.iter().any(|frame| frame.level == Level::Mask) {
            self.lenient_repair(text, at);
        } else {
            self.repair(text, at);
        }
    }

    /// Whether a kind gs stops on refuses here: the stop variant of the document, no soft mask
    /// group anywhere in the stack (gs does not stop inside one, nor in a form it calls), and not
    /// while the top frame reads the rest of a hexadecimal string with an invalid character
    /// ([`Frame::rest`]; gs does not stop on `<GG> Tj`, whose read-on gives `G` without its
    /// operand). A cut site ([`Run::cuts_here`]) comes first. The appearance of a kept annotation
    /// never stops here ([`Run::kept`]).
    ///
    pub(crate) fn stops_here(&self) -> bool {
        self.it.gs_stop
            && !self.kept()
            && self.frame().is_none_or(|frame| frame.rest.is_none())
            && !self.frames.iter().any(|frame| frame.level == Level::Mask)
    }

    /// Whether gs ends the page content at a kind it stops on here, under `-dPDFSTOPONERROR`. The
    /// stop variant of the document, not the appearance of a kept annotation, the top frame not
    /// reading the rest of a hexadecimal string ([`Frame::rest`]), and either the top frame inside
    /// a text object with only the page, form XObjects and annotation appearances in the stack, or
    /// a Type 3 glyph procedure in the stack with only the page, form XObjects, annotation
    /// appearances and glyphs besides (`c_rg_fglyph`). An annotation appearance counts with the
    /// page (gs ends that appearance), not at its top level (`k_`: gs stops). A pattern cell
    /// (`c_rg_ptext`, `p_`: gs stops) or a soft mask group anywhere in the stack: no cut.
    ///
    ///
    pub(crate) fn cuts_here(&self) -> bool {
        if !self.it.gs_stop || self.kept() {
            return false;
        }
        let Some(top) = self.frame() else {
            return false;
        };
        if top.rest.is_some() {
            return false;
        }
        let plain = |frame: &Frame<'_>| {
            matches!(frame.level, Level::Page | Level::Form | Level::Annotation)
        };
        let glyph = self.frames.iter().any(|frame| frame.level == Level::Glyph);
        if glyph {
            self.frames
                .iter()
                .all(|frame| plain(frame) || frame.level == Level::Glyph)
        } else {
            top.text.is_some() && self.frames.iter().all(plain)
        }
    }

    /// The place of the soft mask group where a kind gs stops on drops its soft mask. The stop
    /// variant, not the appearance of a kept annotation, exactly one soft mask group in the stack,
    /// only form XObjects above it and only the page and form XObjects below it; `None` elsewhere
    /// (two groups, a glyph, a pattern cell or an annotation appearance: not measured).
    ///
    ///
    fn mask_drop_at(&self) -> Option<usize> {
        if !self.it.gs_stop || self.kept() {
            return None;
        }
        let mut masks = (0..self.frames.len()).filter(|&index| {
            self.frames
                .get(index)
                .is_some_and(|f| f.level == Level::Mask)
        });
        let index = masks.next()?;
        if masks.next().is_some() {
            return None;
        }
        let (below, above) = self.frames.split_at(index);
        let below = below
            .iter()
            .all(|frame| matches!(frame.level, Level::Page | Level::Form));
        let above = above.iter().skip(1).all(|frame| frame.level == Level::Form);
        (below && above).then_some(index)
    }

    /// [`Run::mask_drop_at`] for a kind that stops where [`Run::stops_here`] would hold without its
    /// soft mask clause: not while the top frame reads the rest of a hexadecimal string.
    pub(crate) fn mask_drop_here(&self) -> Option<usize> {
        let rest = self.frame().is_some_and(|frame| frame.rest.is_some());
        self.mask_drop_at().filter(|_| !rest)
    }

    /// The drop. The note is drawn ([`Run::drawn_repair`]); the run of the soft mask group at
    /// `index` ends there, with the forms it calls, as at a cut ([`Run::step`]); after it the
    /// state of its caller has no soft mask ([`Run::dropped_mask`]), as `/SMask /None` would make
    /// it. A `gs` that sets the soft mask again runs the group again.
    pub(crate) fn drop_mask(&mut self, index: usize, text: String, at: usize) {
        // The object at the drop is not the record; the mask is, in its caller's state.
        self.omitting = None;
        self.mending = None;
        let (bounds, object) = match self.frames.get(index) {
            Some(Frame {
                scope: ScopeData::SoftMask { matrix, bbox, .. },
                object,
                ..
            }) => (
                box_of(
                    corners(bbox)
                        .iter()
                        .map(|&(x, y)| apply(&matrix.exact, x, y)),
                ),
                *object,
            ),
            _ => (None, None),
        };
        let omit = Omit::part(Painted::Form, "mask_dropped")
            .bounds(Bounds::Page(bounds))
            .object(object);
        let caller = (self.mask_drop.is_none() && index > 0).then(|| index - 1);
        let note = |run: &mut Self| {
            run.drawn_repair(
                format!("{text}: the soft mask dropped under -dPDFSTOPONERROR"),
                at,
            );
        };
        match caller {
            Some(caller) => self.mask_omitting(omit, Some(caller), note),
            None => note(self),
        }
        self.mask_drop.get_or_insert(index);
    }

    /// Whether the run is ending a soft mask group by [`Run::drop_mask`]: nothing of it paints.
    pub(crate) fn dropping(&self) -> bool {
        self.mask_drop
            .is_some_and(|index| self.frames.len() > index)
    }

    /// After the frame of the dropped soft mask group left: its caller's soft mask is none.
    fn dropped_mask(&mut self) {
        if let Some(index) = self.mask_drop
            && self.frames.len() <= index
        {
            self.mask_drop = None;
            if let Some(frame) = self.frames.last_mut() {
                frame.state.soft_mask = None;
            }
        }
    }

    /// After a cut of the page content gs stops on an annotation whose appearance stream it runs
    /// ([`crate::stops_after_cut`], the caller's choice): the note at the annotation `place`, the
    /// cut's base text with [`ifpdf_model::GS_STOP`], refuses; once per run.
    ///
    pub(crate) fn cut_stop(&mut self, place: ObjId) {
        let Some(base) = self.cut.as_ref().filter(|_| !self.cut_stopped) else {
            return;
        };
        let text = format!("{base}{}", ifpdf_model::GS_STOP);
        self.cut_stopped = true;
        self.memo.feature(Feature::GsRepair);
        self.memo.notes.refused(&text);
        self.memo.notes.strict(&text);
        self.memo.notes.push(Warning {
            code: "pdf.gs_repair",
            text,
            object: Some(place),
            offset: None,
        });
    }

    /// The cut. The note is drawn ([`Run::drawn_repair`]: no refusal) with the kind's text and
    /// [`ifpdf_model::GS_CUT`]; the first cut's text goes to
    /// [`Outcome::cut`](crate::Outcome::cut); then no further operator of the page content runs:
    /// every frame on the stack ends as at the end of its stream ([`Run::step`]), what was painted
    /// stays. With an annotation appearance in the stack the run then reads no further annotation
    /// of the page ([`Run::cut_appearance`]).
    pub(crate) fn cut(&mut self, text: String, at: usize) {
        // The record is the stream's, in part: the object at the cut and what
        // follows it are left out.
        let omit = Omit::part(Painted::Stream, "cut").bounds(Bounds::None);
        self.mending = None;
        self.omitting(Some(omit), |run| {
            run.drawn_repair(format!("{text}{}", ifpdf_model::GS_CUT), at);
        });
        if self.cut.is_none() {
            self.cut = Some(text);
        }
        self.cutting = true;
        if self
            .frames
            .iter()
            .any(|frame| frame.level == Level::Annotation)
        {
            self.cut_appearance = true;
        }
    }

    /// Whether the top frame is a content stream of the page (`/Contents`), not a form XObject, a
    /// pattern, a Type 3 glyph procedure, a soft mask group or an annotation appearance.
    pub(crate) fn page_level(&self) -> bool {
        self.frame().is_some_and(|frame| frame.level == Level::Page)
    }

    /// The held note of the top frame raised as refusing, in its place before any later note.
    fn flush_held(&mut self) {
        if let Some((text, at)) = self.frames.last_mut().and_then(|frame| frame.held.take()) {
            // The held note births no record and marks nothing: the note after it does.
            let (omit, mending) = (self.omitting.take(), self.mending.take());
            self.repair(text, at);
            (self.omitting, self.mending) = (omit, mending);
        }
    }

    /// Class 1≠: `pdf.gs_reading`.
    pub(crate) fn reading(&mut self, text: impl Into<String>, at: usize) {
        self.note("pdf.gs_reading", text, at);
    }

    /// One step: a continuation or a token of the top frame.
    ///
    /// The bytes that the step passed through the lexer (spaces, comments, the token, the operand
    /// value, the data of an inline image) go to `spent.bytes`: a repeat of a form costs in
    /// proportion to its size.
    fn step(&mut self) -> Result<(), Error> {
        let dropping = self.dropping();
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        if self.cutting || dropping {
            // After a cut no further operator of the page content runs; each frame ends as at
            // the end of its stream, its continuation dropped. So the frames of a dropped soft
            // mask group.
            if let Some(Cont::Show(show)) = frame.cont.take() {
                let (items, bytes) = show.weight();
                self.deferred.0 = self.deferred.0.saturating_sub(items);
                self.deferred.1 = self.deferred.1.saturating_sub(bytes);
            }
            let result = self.apart(Self::finish);
            self.dropped_mask();
            return result;
        }
        if let Some(cont) = frame.cont.take() {
            return self.apart(|run| run.resume(cont));
        }
        let (id, from, len) = (frame.id, frame.pos, frame.content.len());
        let index = self.frames.len() - 1;
        self.token()?;
        // The step frame is taken off only at the end of its stream; new ones go on top.
        let to = match self.frames.get(index) {
            Some(frame) if frame.id == id => frame.pos,
            _ => len,
        };
        self.lexed(to.saturating_sub(from))
    }

    /// A step that reads no operand: the notes of `step` are of none ([`Run::tokens`]).
    fn apart(&mut self, step: impl FnOnce(&mut Self) -> Result<(), Error>) -> Result<(), Error> {
        self.tokens = false;
        let result = step(self);
        self.tokens = self.takes_repairs;
        result
    }

    /// The lexer byte count.
    pub(crate) fn lexed(&mut self, bytes: usize) -> Result<(), Error> {
        let spent = &mut self.memo.spent;
        spent.bytes = spent.bytes.saturating_add(bytes as u64);
        if spent.bytes > self.it.options.limits.bytes {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(frame.pos).stream.id());
            return Err(limit("page lexer byte limit exceeded", place));
        }
        Ok(())
    }

    /// `units` of [`crate::Limits::work`] more: the count against its limit, and a poll of the
    /// cancel flag ([`Run::cancel`]) at each multiple of [`CANCEL_POLL`] crossed: once it is set, an
    /// error of kind `Limit`, which every recovery passes through. The only place that grows
    /// `spent.work`; the notes since the last charge go into it.
    pub(crate) fn charge(&mut self, units: u64) -> Result<(), Error> {
        let units = units.saturating_add(std::mem::take(&mut self.owed));
        let before = self.memo.spent.work;
        let work = before.saturating_add(units);
        self.memo.spent.work = work;
        if work > self.it.options.limits.work {
            return Err(self.stopped_work("page work limit exceeded"));
        }
        if before / CANCEL_POLL != work / CANCEL_POLL && self.cancel.is_cancelled() {
            return Err(self.stopped_work(CANCELLED));
        }
        Ok(())
    }

    #[cold]
    fn stopped_work(&self, message: &'static str) -> Error {
        let place = self
            .frame()
            .map(|frame| frame.content.pos(frame.pos).stream.id());
        limit(message, place)
    }

    /// The work of an operand that does not parse: half the `bytes` the parser read, since an
    /// element takes two at least. The position may move on by less (an opening read as a mark), so
    /// the same bytes may be read, and are charged, again.
    pub(crate) fn unparsed_work(&mut self, bytes: usize) -> Result<(), Error> {
        self.charge(bytes as u64 / 2)
    }

    /// The count of a shown glyph.
    pub(crate) fn glyph(&mut self) -> Result<(), Error> {
        let spent = &mut self.memo.spent;
        spent.glyphs += 1;
        if spent.glyphs > self.it.options.limits.glyphs {
            let place = self
                .frame()
                .map(|frame| frame.content.pos(frame.pos).stream.id());
            return Err(limit("page glyph limit exceeded", place));
        }
        Ok(())
    }

    /// A token of the top frame.
    fn token(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let content = frame.content.clone();
        let bytes: &[u8] = &content.bytes;
        // The start of the step: the white space and the comments before the token are its part.
        let step = frame.pos;
        let mut lexer = Lexer::new(bytes, frame.pos);
        let next = lexer.next();
        if !matches!(next, Ok(None)) {
            self.charge(1)?;
        }
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let token = match next {
            Ok(Some(token)) => token,
            Ok(None) => {
                frame.pos = bytes.len();
                // A comment that swallows the `>` of the rest ends the stream.
                //
                self.past_step(step, bytes.len(), bytes.len(), None);
                return self.apart(Self::finish);
            }
            Err(error) => {
                // An unclosed string: up to the end of the stream.
                let at = error.offset.unwrap_or(frame.pos);
                frame.pos = bytes.len();
                frame.clear_operands();
                // A literal string of the rest left open at the end of the stream is the rest of
                // the stream.
                let literal = bytes.get(at) == Some(&b'(') && content.in_last_part(at);
                if literal
                    && self.rest_after(at).is_some()
                    && self.read_past(step, "an unclosed literal string")
                {
                    return Ok(());
                }
                self.past(step, bytes.len());
                if content.in_last_part(at) {
                    self.truncated("ISO 32000-2 7.3.4", |run| {
                        run.content(
                            "unclosed string at the end of the stream dropped (class 2)",
                            at,
                        );
                    });
                } else {
                    // The reading goes on at the end of the last part: all after the string is
                    // lost.
                    self.truncated("ISO 32000-2 7.7.3.3", |run| {
                        run.repair("string cut by a boundary of the /Contents parts", at);
                    });
                }
                return Ok(());
            }
        };
        // The `>` that ends the rest of a hexadecimal string is read with the rest.
        let rest_end = frame
            .rest
            .is_some_and(|(close, _)| close == token.span.start);
        if rest_end {
            frame.rest = None;
        }
        match token.kind {
            TokenKind::Word => {
                let word = token.bytes(bytes);
                match word {
                    b"true" | b"false" | b"null" => self.operand(&content, lexer, token, step),
                    _ if self.gs_number(word, &lexer, &token) => {
                        self.operand(&content, lexer, token, step)
                    }
                    b"BI" => {
                        self.flush_held();
                        if let Some(frame) = self.frames.last_mut() {
                            frame.pos = token.span.end;
                            frame.current = token.span.start;
                        }
                        self.inline_image(&content, token.span.start, step)
                    }
                    _ if self.past_token(step, token.span.end) => Ok(()),
                    b")" | b">" if self.it.gs_reading => {
                        self.closer(word, token.span.start, token.span.end, rest_end);
                        Ok(())
                    }
                    _ => {
                        if let Some(frame) = self.frames.last_mut() {
                            frame.pos = token.span.end;
                        }
                        if let Some(read) = self.number_word(word) {
                            return self.read_word(word, read, token.span.start, token.span.end);
                        }
                        self.operator(word, token.span.start, token.span.end)
                    }
                }
            }
            TokenKind::Number
            | TokenKind::Name
            | TokenKind::LiteralString
            | TokenKind::HexString
            | TokenKind::ArrayOpen
            | TokenKind::DictOpen => self.operand(&content, lexer, token, step),
            TokenKind::ArrayClose
            | TokenKind::DictClose
            | TokenKind::BraceOpen
            | TokenKind::BraceClose => {
                if self.past_token(step, token.span.end) {
                    return Ok(());
                }
                let name = token.bytes(bytes);
                // A `]` or `>>` closes an opening read as a mark.
                let marked = self.it.gs_reading
                    && matches!(token.kind, TokenKind::ArrayClose | TokenKind::DictClose)
                    && self
                        .frame()
                        .is_some_and(|frame| frame.marks > 0 && frame.compat == 0);
                if marked {
                    return self.close_mark(name, token.span.start, token.span.end);
                }
                // `}` is ignored only with no `{` met before it in its stream (gs then drops the
                // operands between them). Also inside `BX`…`EX`, where by ISO 32000-2 7.8.2, Table
                // 33 it is an unrecognised operator skipped with its operands; gs keeps them.
                //
                let brace = self.frame().is_some_and(|frame| frame.brace);
                let ignored = self.it.gs_reading
                    && match token.kind {
                        TokenKind::ArrayClose | TokenKind::DictClose => true,
                        TokenKind::BraceClose => !brace,
                        _ => false,
                    };
                if token.kind == TokenKind::BraceOpen
                    && let Some(frame) = self.frames.last_mut()
                {
                    frame.brace = true;
                }
                if ignored {
                    self.closer(name, token.span.start, token.span.end, false);
                    return Ok(());
                }
                if let Some(frame) = self.frames.last_mut() {
                    frame.pos = token.span.end;
                }
                self.operator(name, token.span.start, token.span.end)
            }
        }
    }

    /// A closing delimiter (`]`, `>>`, `}`, `)`, `>`) with nothing open is neither an operand nor
    /// an operator; under the gs reading it is ignored as gs ignores it, in every stream kind: the
    /// operands before it, the place of the first one, the poisoned state and the operator count
    /// stay. `rest_end`: the `>` that ends the rest of a hexadecimal string ([`Frame::rest`]),
    /// which never cuts the page.
    ///
    fn closer(&mut self, token: &[u8], from: usize, to: usize, rest_end: bool) {
        let mut in_text = false;
        if let Some(frame) = self.frames.last_mut() {
            frame.pos = to;
            if token == b"}" {
                frame.borrowed = true;
            }
            in_text = frame.text.is_some();
        }
        let text = format!(
            "closing delimiter {} without an opening one: ignored",
            quoted(token)
        );
        // The note is of no operand ([`Run::tokens`]).
        let tokens = std::mem::replace(&mut self.tokens, false);
        if token == b"}" {
            self.drawn_repair(text, from);
        } else {
            self.stray_closer(text, from, in_text, rest_end);
        }
        self.tokens = tokens;
    }

    /// Under the gs reading, outside `BX`…`EX`, an opening `[` or `<<` (`token`, from `from` to
    /// `to`) whose value fails at a word that is no value is a mark, as gs reads it (ISO 32000-2
    /// 7.3.6, 7.3.7 bound arrays and dictionaries by their delimiters; the shape violates them):
    /// the operands on the stack are dropped, the operators after it see only the operands after
    /// it, and the reading goes on right after the token. gs is silent and never stops: a class 2
    /// note. A mark beyond the depth of operand values (`Options::limits.operands.depth`) is not
    /// kept: refused as an operand not parsed ([`Run::too_deep`]), since its `]` would nest a value
    /// deeper than the reader allows.
    ///
    fn mark(&mut self, token: &[u8], from: usize, to: usize) {
        let depth = self.it.options.limits.operands.depth;
        if self.frame().is_some_and(|frame| frame.marks >= depth) {
            if let Some(frame) = self.frames.last_mut() {
                frame.pos = to;
            }
            self.too_deep(from);
            return;
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.clear_operands();
            frame.marks += 1;
            frame.pos = to;
        }
        self.content(
            format!(
                "opening {} before an operator: read as a mark (class 2)",
                quoted(token)
            ),
            from,
        );
    }

    /// A `]` or `>>` (`token`, from `from` to `to`) outside an operand while a mark of the frame
    /// is open closes it, whichever opener made it: for `]` the operands on the stack become one
    /// array of them in order (`[]` with none), for `>>` with none an empty dictionary, with a
    /// class 2 note. `>>` with operands is not measured: refused, the operands dropped. An array
    /// nested deeper than the depth of operand values (`Options::limits.operands.depth`) is not
    /// built: refused as an operand not parsed ([`Run::too_deep`]), the operands dropped. The
    /// whole value is walked, for its depth and for its weight, at each of the closings around it:
    /// work by its elements.
    ///
    fn close_mark(&mut self, token: &[u8], from: usize, to: usize) -> Result<(), Error> {
        let depth = self.it.options.limits.operands.depth;
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        frame.marks -= 1;
        frame.pos = to;
        if token == b"]" && frame.operands.iter().any(|operand| nested(operand, depth)) {
            frame.clear_operands();
            self.too_deep(from);
            return Ok(());
        }
        let value = if token == b"]" {
            Object::Array(std::mem::take(&mut frame.operands).into())
        } else if frame.operands.is_empty() {
            match ifpdf_model::Dict::from_pairs(Vec::new()) {
                Ok(dict) => Object::Dict(dict),
                Err(_) => return Ok(()),
            }
        } else {
            frame.clear_operands();
            self.repair(
                "closing delimiter >> after an opening read as a mark, with operands: not measured",
                from,
            );
            return Ok(());
        };
        let what = if token == b"]" {
            "an array of the operands on the stack"
        } else {
            "an empty dictionary"
        };
        let first = frame.first.unwrap_or(from);
        frame.clear_operands();
        let (items, bytes) = crate::read::measure(&value);
        frame.weight = items;
        frame.bytes = bytes;
        frame.first = Some(first);
        frame.operands.push_back(value);
        self.content(
            format!(
                "closing delimiter {} closes the opening read as a mark: {what} \
                 (class 2)",
                quoted(token)
            ),
            from,
        );
        self.charge((items / WALKED) as u64)
    }

    /// A mark that would nest an operand value deeper than the reader allows (`[ 0 0 m` repeated,
    /// then as many `]`, nested arrays without bound): the note of an operand not parsed,
    /// refusing, with [`ifpdf_model::GS_STOP`] where [`Run::stops_here`]; the operator after it
    /// is skipped, as after any operand not parsed.
    fn too_deep(&mut self, at: usize) {
        let mut text = format!("operand not parsed: {TOO_DEEP}");
        if self.stops_here() {
            text.push_str(ifpdf_model::GS_STOP);
        }
        self.repair(text, at);
        if let Some(frame) = self.frames.last_mut() {
            frame.poisoned = true;
            frame.poisoned_hex = false;
        }
    }

    /// The class of a closing delimiter other than `}` with nothing open, `in_text`: inside a text
    /// object. gs stops on `]`, `>>`, `)`, `>` outside a text object, not on `}`; inside one it
    /// ends the page content at a cut site and elsewhere draws, as at the end of the rest of a
    /// hexadecimal string (`s109-rp_hex_only`). Also the `]` of an inline image dictionary.
    ///
    ///
    pub(crate) fn stray_closer(&mut self, text: String, at: usize, in_text: bool, rest_end: bool) {
        if in_text && (rest_end || !self.cuts_here()) {
            self.drawn_repair(text, at);
        } else {
            self.stop_repair(text, at);
        }
    }

    /// While the run reads the rest of a hexadecimal string with an invalid character
    /// ([`Frame::rest`]), a step (one token, with the white space and the comments before it and
    /// everything it reads) that starts before the `>` of the string shall end at or before it;
    /// only such rests are measured (`s1112_hexmodel`, `s1112_hexrest`). Whether the step
    /// `start..end` ran past the `>`: then the string gets the refusing note it has outside the
    /// reading, the frame is poisoned and the `>` forgotten; the caller drops the step (no
    /// operand pushed, no operator executed) and goes on at `end`.
    ///
    pub(crate) fn past(&mut self, start: usize, end: usize) -> bool {
        let Some(frame) = self.frames.last_mut() else {
            return false;
        };
        let Some((close, at)) = frame.rest else {
            return false;
        };
        if start >= close || end <= close {
            return false;
        }
        frame.rest = None;
        frame.poisoned = true;
        frame.poisoned_hex = false;
        self.repair(format!("operand not parsed: {HEX_CHARACTER}"), at);
        true
    }

    /// [`Run::past_step`] for a token that reads nothing after itself (an operator, a delimiter),
    /// ending at `end`: only a comment before it can have swallowed the `>`. A dropped token's
    /// frame goes on at `end`.
    fn past_token(&mut self, step: usize, end: usize) -> bool {
        let past = self.past_step(step, end, end, None);
        if past && let Some(frame) = self.frames.last_mut() {
            frame.pos = end;
        }
        past
    }

    /// [`Run::past`] for the step `start..end` whose token starts at `token`, of the kind `kind`
    /// (`None`: an operator or a delimiter). gs reads a step past the `>` of the rest whole when
    /// its token is a literal string or an array that starts before the `>`, or when a comment
    /// before the token swallowed the `>` and the token is no dictionary and no hexadecimal
    /// string: the rest ends there (the `>` forgotten), with the note [`Run::stop_repair`] at the
    /// step, and the token is read as usual. A cut or a dropped soft mask at that note drops the
    /// step. Any other step past the `>` refuses by [`Run::past`]. Whether the caller drops the
    /// step.
    fn past_step(
        &mut self,
        start: usize,
        token: usize,
        end: usize,
        kind: Option<TokenKind>,
    ) -> bool {
        let Some((close, _)) = self.frame().and_then(|frame| frame.rest) else {
            return false;
        };
        if start >= close || end <= close {
            return false;
        }
        // A dictionary, and a dictionary or a hexadecimal string after the comment,
        // likewise.
        let what = if token > close {
            Some("a comment")
        } else {
            match kind {
                Some(TokenKind::LiteralString) => Some("a literal string"),
                Some(TokenKind::ArrayOpen) => Some("an array"),
                Some(TokenKind::DictOpen) => Some("a dictionary"),
                _ => None,
            }
        };
        let Some(what) = what else {
            return self.past(start, end);
        };
        self.read_past(start, what)
    }

    /// The rest of a hexadecimal string read past its `>` by `what` at the step `start`: the
    /// rest ends there (the `>` forgotten), with the note [`Run::stop_repair`]. Whether a cut
    /// or a dropped soft mask at that note drops the step.
    fn read_past(&mut self, start: usize, what: &str) -> bool {
        if let Some(frame) = self.frames.last_mut() {
            frame.rest = None;
        }
        self.stop_repair(
            format!("rest of a hexadecimal string: {what} read past its >"),
            start,
        );
        self.cutting || self.dropping()
    }

    /// The `>` of the rest of a hexadecimal string ([`Frame::rest`]) when it lies after `from`.
    fn rest_after(&self, from: usize) -> Option<usize> {
        self.frame()
            .and_then(|frame| frame.rest)
            .map(|(close, _)| close)
            .filter(|close| from < *close)
    }

    /// An inline image whose `BI` at `bi` starts before the `>` of the rest and whose data,
    /// ending at `end`, runs past it is read whole, the rest ending there ([`Run::read_past`]).
    /// Any other step past the `>` refuses by [`Run::past`]. Whether the caller drops the image.
    ///
    pub(crate) fn past_image(&mut self, step: usize, bi: usize, end: usize) -> bool {
        match self.rest_after(bi) {
            Some(close) if step < close && end > close => self.read_past(step, "an inline image"),
            _ => self.past(step, end),
        }
    }

    /// Under the gs reading a word in exponent form is an operand, read by the gs operand read
    /// of `ifpdf-cos` (the word is its oracle: `5e` and radix numbers are no operands here).
    /// Only a word that starts with a digit, a sign or a dot is tried; no operator does.
    ///
    ///
    fn gs_number(&self, word: &[u8], lexer: &Lexer<'_>, token: &Token) -> bool {
        self.it.gs_reading
            && word
                .first()
                .is_some_and(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-'))
            && ifpdf_cos::Object::operand_gs(
                &mut lexer.clone(),
                token.clone(),
                &self.it.options.limits.operands,
            )
            .is_ok()
    }

    /// The gs reading of a word in operator position that [`Run::gs_number`] rejects and that
    /// starts like a number, by [`ifpdf_cos::lexer::gs_word`]. Only under the gs reading, outside
    /// `BX`…`EX` and with no open mark on the frame ([`Frame::marks`]); elsewhere such a word
    /// stays an unknown operator, refused (`skipped_whole`).
    ///
    fn number_word(&self, word: &[u8]) -> Option<GsWord> {
        let first = word.first()?;
        if !self.it.gs_reading || !(first.is_ascii_digit() || matches!(first, b'.' | b'+' | b'-')) {
            return None;
        }
        let frame = self.frame()?;
        if frame.compat > 0 || frame.marks > 0 {
            return None;
        }
        ifpdf_cos::lexer::gs_word(word)
    }

    /// The word `word` from `from` to `to` read as `read` says. ISO 32000-2 7.3.3 and 7.2.3 make
    /// it no number and 7.8.2 an unrecognised operator; gs reads it as a number, then the word
    /// after the number prefix as an operator word (an operator, glued operators, an unknown
    /// operator skipped with its operands). The note comes first, at the word: class 2 where gs
    /// is silent under `-dPDFSTOPONERROR`, [`Run::stop_repair`] where it stops (a cut or a
    /// dropped soft mask there: neither the number nor the word act).
    fn read_word(
        &mut self,
        word: &[u8],
        read: GsWord,
        from: usize,
        to: usize,
    ) -> Result<(), Error> {
        let (number, value) = match read.number {
            GsNumber::Int(value) => (Object::Int(value), value.to_string()),
            GsNumber::Real(value) => match ifpdf_cos::Real::new(value) {
                Ok(real) => (Object::Real(real), value.to_string()),
                Err(_) => return self.operator(word, from, to),
            },
        };
        let rest = word.get(read.rest..).unwrap_or_default();
        if !rest.is_empty() {
            self.stop_repair(
                format!(
                    "word {} read as the number {value} and the word {}",
                    quoted(word),
                    quoted(rest)
                ),
                from,
            );
        } else if read.silent {
            self.content(
                format!("word {} read as {value} (class 2)", quoted(word)),
                from,
            );
        } else {
            self.stop_repair(
                format!("word {} read as the number {value}", quoted(word)),
                from,
            );
        }
        if self.cutting || self.dropping() {
            return Ok(());
        }
        let size = crate::read::measure(&number);
        self.push(number, size, from, to, None);
        if rest.is_empty() {
            return Ok(());
        }
        self.operator(rest, from + read.rest, to)
    }

    /// An operand onto the stack: the value rules of `ifpdf-cos`, the last 128; under the gs reading
    /// a number in exponent form is read as its value (K5), an integer beyond 64 bits as a real, and
    /// an operand holding a reference beyond 4294967299 is dropped with the operands before it; a
    /// step of the rest of a bad hexadecimal string that runs past its `>` is read whole or refused
    /// by [`Run::past_step`].
    fn operand(
        &mut self,
        content: &Arc<Content>,
        mut lexer: Lexer<'_>,
        token: Token,
        step: usize,
    ) -> Result<(), Error> {
        let start = token.span.start;
        let kind = token.kind;
        let opener = matches!(token.kind, TokenKind::ArrayOpen | TokenKind::DictOpen);
        let string = matches!(token.kind, TokenKind::LiteralString | TokenKind::HexString);
        let hex = token.kind == TokenKind::HexString;
        let token_end = token.span.end;
        // A hexadecimal string left open at the end of a `/Contents` part is dropped, and the
        // next part is read from its first byte; gs does not join the parts (ISO 32000-2
        // 7.7.3.3, Table 31, is violated).
        if self.it.gs_reading && hex && content.crosses(start, token_end) {
            self.unparsed_work(token_end.saturating_sub(start))?;
            let next = next_part(content, start, token_end);
            if let Some(frame) = self.frames.last_mut() {
                frame.pos = next;
            }
            self.stop_repair(
                "hexadecimal string cut by the end of a /Contents part: dropped",
                start,
            );
            return Ok(());
        }
        let limits = self.it.options.limits.operands;
        let result = if self.it.gs_reading {
            ifpdf_cos::Object::operand_gs(&mut lexer, token, &limits)
        } else {
            ifpdf_cos::operand(&mut lexer, token, &limits)
        };
        let end = lexer.position();
        // The elements of the value and its memory, one walk for all that need them.
        let mut size = (0, 0);
        match &result {
            Ok((object, _)) => {
                size = crate::read::measure(object);
                match object {
                    // It takes memory of its own, which a number does not.
                    Object::Name(_) | Object::Str(_) => self.charge(1)?,
                    _ if opener => self.charge(size.0.saturating_sub(1) as u64)?,
                    _ => {}
                }
            }
            Err(_) => self.unparsed_work(end.saturating_sub(start))?,
        }
        if result.is_err() {
            // A failed parse managed to build part of the value: the elements are not more than the
            // limit and not more than the bytes read.
            let items = limits.value_items.min(end.saturating_sub(start) + 1);
            self.transient = self.transient.max(crate::read::bound(items));
        }
        // The end of what the step read, not of its token (an array ends after its `[`); for a
        // hexadecimal string that is its token end, so a bad string inside the rest of another
        // is never read on.
        let hard = matches!(&result, Err(error) if error.kind == ErrorKind::Limit);
        // An operand whose reading met a hexadecimal string with an invalid character (the
        // reader's own rest, `Values::gs_hex`) is never read whole past the `>`.
        let nested = match &result {
            Ok((_, warnings)) => warnings.iter().any(|warning| warning.text == HEX_ITEM),
            Err(error) => {
                error.message == HEX_CHARACTER
                    || error.message == ifpdf_cos::lexer::HEX_CLOSED_BY_DICT_CLOSE
            }
        };
        // A bad hexadecimal string that is itself the operand inside the rest of another: its
        // own rest is read, and the first `>` met ends both.
        //
        let inner = hex
            && matches!(&result, Err(error) if error.message == HEX_CHARACTER)
            && self.rest_after(start).is_some();
        let past = !hard
            && if inner {
                self.read_past(step, "a nested bad string")
            } else if nested {
                self.past(step, end.max(token_end))
            } else {
                self.past_step(step, start, end.max(token_end), Some(kind))
            };
        if past {
            if let Some(frame) = self.frames.last_mut() {
                frame.pos = end.max(token_end);
            }
            return Ok(());
        }
        match result {
            Ok((object, warnings)) => {
                // gs drops the operand that holds the reference together with every operand
                // before it and the open marks, reads on after it, and runs the next operator on
                // the operands after it; it stops under `-dPDFSTOPONERROR`.
                //
                if let Some(warning) = warnings.iter().find(|warning| {
                    warning.code == GS_REPAIR && warning.text.ends_with(REFERENCE_BEYOND)
                }) {
                    let (text, at) = (warning.text.clone(), warning.offset.unwrap_or(start));
                    if let Some(frame) = self.frames.last_mut() {
                        frame.clear_operands();
                        frame.drop_marks();
                        frame.pos = end;
                    }
                    self.stop_repair(text, at);
                    return Ok(());
                }
                // A number token whose characters gs drops all is no operand; gs stops on
                // it under `-dPDFSTOPONERROR`.
                //
                if let Some(warning) = warnings.iter().find(|warning| {
                    warning.code == GS_REPAIR && warning.text.ends_with(NUMBER_DROPPED)
                }) {
                    let (text, at) = (warning.text.clone(), warning.offset.unwrap_or(start));
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pos = end;
                    }
                    self.stop_repair(text, at);
                    return Ok(());
                }
                // A hexadecimal string with an invalid character inside an array or a dictionary
                // read on by `ifpdf-cos` (its D1). A boundary of the `/Contents` parts inside
                // the operand is not measured (for one inside the string ISO 32000-2 7.7.3.3,
                // Table 31, `/Contents`: the parts split only between lexical tokens): the
                // refusal of the string, nothing pushed. A dictionary whose items do not pair
                // dropped inside the operand likewise (not measured).
                let unpaired = |warning: &Warning| warning.text == DICT_UNPAIRED_ITEM;
                let closed = |warning: &Warning| warning.text == DICT_CLOSED_BY_ARRAY_CLOSE;
                let first = |dict: bool| {
                    warnings
                        .iter()
                        .filter(|warning| !closed(warning))
                        .find(|warning| warning.code == GS_REPAIR && unpaired(warning) == dict)
                        .map(|warning| warning.offset.unwrap_or(start))
                };
                let read_on = first(false)
                    .map(|at| (HEX_CHARACTER, at))
                    .or_else(|| first(true).map(|at| (DICT_UNPAIRED, at)));
                if let Some((message, at)) = read_on
                    && content.crosses(start, end)
                {
                    // The value was built: its bytes go to the memory check as a parsed one.
                    self.transient = self.transient.max(size.1);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pos = end;
                    }
                    self.repair(format!("operand not parsed: {message}"), at);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.poisoned = true;
                        frame.poisoned_hex = false;
                    }
                    return Ok(());
                }
                // The `#00` warning of the value, for [`Frame::nul_dict`].
                let nul = warnings
                    .iter()
                    .find(|warning| warning.code == NAME_NUL)
                    .map(|warning| warning.text.clone());
                for warning in warnings {
                    let at = warning.offset.unwrap_or(start);
                    if warning.code == GS_LIMIT && warning.text.ends_with(LONG_NUMBER) {
                        // The value by the standard, one note per operator, no stop.
                        //
                        let given = self
                            .frames
                            .last_mut()
                            .map(|frame| std::mem::replace(&mut frame.long_number, true));
                        if given == Some(false) {
                            self.note(GS_LIMIT, warning.text, at);
                        }
                    } else if warning.code == GS_REPAIR && warning.text.contains(BEYOND_F64) {
                        // gs reads what follows the dropped characters and stops on it under
                        // `-dPDFSTOPONERROR`.
                        //
                        self.stop_repair(warning.text, at);
                    } else if warning.code == GS_REPAIR && warning.text == INTEGER_AS_REAL {
                        // gs reads the integer and stops on it under `-dPDFSTOPONERROR`.
                        //
                        self.stop_repair(warning.text, at);
                    } else if warning.code == ifpdf_cos::RepairKind::Number.code() {
                        // Only under the gs reading; the object-level warning is dropped.
                        //
                        //
                        self.drawn_repair(EXPONENT, at);
                    } else if warning.code == GS_REPAIR && closed(&warning) {
                        // Class 2.
                        //
                        self.content(warning.text, at);
                    } else if warning.code == GS_REPAIR && unpaired(&warning) {
                        // No item, drawn.
                        self.unpaired_repair(warning.text, at);
                    } else if warning.code == GS_REPAIR {
                        // Drawn in every stream kind; gs stops on it under `-dPDFSTOPONERROR`,
                        // and ends the page content at a cut site.
                        //
                        self.stop_repair_everywhere(warning.text, at);
                    } else {
                        self.note(warning.code, warning.text, at);
                    }
                }
                if string && content.crosses(start, token_end) {
                    self.repair("string cut by a boundary of the /Contents parts", start);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.poisoned = true;
                        frame.poisoned_hex = false;
                    }
                }
                self.push(object, size, start, end, nul);
                Ok(())
            }
            Err(error) if error.kind == ErrorKind::Limit => {
                let pos = content.pos(error.offset.unwrap_or(start));
                Err(Error {
                    object: Some(pos.stream.id()),
                    offset: Some(pos.offset as usize),
                    ..error
                })
            }
            // An opening before a word that is no value is a mark.
            Err(error)
                if self.it.gs_reading
                    && opener
                    && unknown_word(&error.message)
                    && self.frame().is_some_and(|frame| frame.compat == 0) =>
            {
                self.mark(
                    content.bytes.get(start..token_end).unwrap_or_default(),
                    start,
                    token_end,
                );
                Ok(())
            }
            Err(error) => {
                let at = error.offset.unwrap_or(start);
                let at_end = end >= content.len();
                // The hexadecimal string that is itself the operand has an invalid character.
                let bad = hex && error.message == HEX_CHARACTER;
                // ISO 32000-2 7.7.3.3, Table 31, `/Contents`: the parts split only between
                // lexical tokens; a bad string cut by a boundary is not measured.
                let cut = content.crosses(start, token_end);
                let go_on = bad
                    .then(|| content.bytes.get(start + 1..token_end.saturating_sub(1)))
                    .flatten()
                    .and_then(ifpdf_cos::lexer::hex_go_on);
                // Under the gs reading the string is no operand and the content is read on
                // after its bad pair, in every stream kind; nothing is pushed and the frame is
                // not poisoned.
                //
                if self.it.gs_reading && bad && !cut {
                    if let Some(frame) = self.frames.last_mut() {
                        match go_on {
                            None => frame.pos = token_end,
                            Some(offset) => {
                                frame.pos = start + 1 + offset;
                                frame.rest = Some((token_end.saturating_sub(1), at));
                            }
                        }
                    }
                    self.drawn_repair(HEX_READ_ON, start);
                    return Ok(());
                }
                // `>>` at the `>` of a bad string inside an array that is itself the operand; gs
                // reports an error and skips the operator, in a text object and outside it.
                // Nothing is pushed, the reading goes on after the `>>`, the operator is skipped
                // by a drawn note. An operand that a boundary of the `/Contents` parts cuts is
                // not measured.
                if self.it.gs_reading
                    && error.message == ifpdf_cos::lexer::HEX_CLOSED_BY_DICT_CLOSE
                    && !content.crosses(start, end)
                {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pos = end;
                        frame.poisoned = true;
                        frame.poisoned_hex = false;
                        frame.gs_skip = true;
                    }
                    //
                    //
                    self.stop_repair_everywhere(
                        format!(
                            "operand not parsed: {}: the operator is skipped",
                            error.message
                        ),
                        at,
                    );
                    return Ok(());
                }
                // A dictionary whose items do not pair is no operand; gs reads on after its `>>`,
                // also when no operator follows (`e_twin`, `e_hex`). Nothing pushed, the frame
                // not poisoned; with an operand on the stack `BDC` and `DP` left without their
                // property list are skipped ([`Frame::unpaired`]). An operand that a boundary of
                // the `/Contents` parts cuts is not measured.
                //
                if self.it.gs_reading
                    && error.message == DICT_UNPAIRED
                    && !content.crosses(start, end)
                {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.pos = end;
                        frame.unpaired |= !frame.operands.is_empty();
                    }
                    self.unpaired_repair(UNPAIRED_DROPPED, start);
                    return Ok(());
                }
                if let Some(frame) = self.frames.last_mut() {
                    frame.pos = end.max(token_end);
                }
                if at_end && content.in_last_part(start) {
                    if let Some(frame) = self.frames.last_mut() {
                        frame.clear_operands();
                    }
                    // The drop stays for every failure, the text names it.
                    //
                    let text = if error.message == UNCLOSED {
                        "unclosed array or dictionary at the end of the stream dropped (class 2)"
                            .to_owned()
                    } else {
                        format!(
                            "operand not parsed at the end of the stream: {}: dropped (class 2)",
                            error.message
                        )
                    };
                    let clause = match kind {
                        TokenKind::ArrayOpen => "ISO 32000-2 7.3.6",
                        TokenKind::DictOpen => "ISO 32000-2 7.3.7",
                        _ => "ISO 32000-2 7.3",
                    };
                    self.truncated(clause, |run| run.content(text, start));
                } else {
                    let text = format!("operand not parsed: {}", error.message);
                    // The first such note of an operator, for a hexadecimal string that is itself
                    // the operand, in a page content stream, waits for the operator, which draws
                    // it only as the only operand of `Tj`. Any other note, a second one included,
                    // raises it as refusing first. Not under the gs reading (the string is read
                    // on above, or refuses at once), and only for a string the reading closes
                    // (`w_only_lit`: gs shows a literal string of the rest) that no boundary of
                    // the `/Contents` parts cuts (not measured).
                    //
                    let hold = !self.it.gs_reading
                        && bad
                        && go_on.is_none()
                        && !cut
                        && self.page_level()
                        && self
                            .frame()
                            .is_some_and(|frame| !frame.poisoned && frame.held.is_none());
                    // gs `pdfwrite` never stops on a hexadecimal string with an invalid
                    // character, nor on the operator skipped for it.
                    //
                    let hex_kind = error.message == HEX_CHARACTER;
                    if hold {
                        if let Some(frame) = self.frames.last_mut() {
                            frame.held = Some((text, at));
                        }
                    } else if hex_kind {
                        self.lenient_repair(text, at);
                    } else {
                        self.repair(text, at);
                    }
                    if let Some(frame) = self.frames.last_mut() {
                        frame.poisoned_hex = hex_kind && (!frame.poisoned || frame.poisoned_hex);
                        frame.poisoned = true;
                    }
                }
                Ok(())
            }
        }
    }

    /// The operand `object` that starts at `start` onto the stack of the top frame, read up to
    /// `end`: the last 128, their weight within one operand and 128 scalars; its elements and
    /// bytes as [`crate::read::measure`] gives them; `nul`: the `#00` warning of a dictionary
    /// ([`Frame::nul_dict`]).
    fn push(
        &mut self,
        object: Object,
        (items, bytes): (usize, usize),
        start: usize,
        end: usize,
        nul: Option<String>,
    ) {
        let limits = self.it.options.limits.operands;
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        frame.pos = end;
        frame.nul_dict = nul.filter(|_| matches!(object, Object::Dict(_)));
        if frame.first.is_none() {
            frame.first = Some(start);
        }
        // The new operand is parsed while the old ones are still on the stack: the largest
        // one before discarding goes to the memory check, even if the operator will not see
        // what was discarded.
        let peak = frame.bytes + bytes;
        if frame.operands.len() >= OPERANDS
            && let Some(old) = frame.operands.pop_front()
        {
            let (items, bytes) = crate::read::measure(&old);
            frame.weight = frame.weight.saturating_sub(items);
            frame.bytes = frame.bytes.saturating_sub(bytes);
            frame.dropped = true;
        }
        // The stack weight is within one operand and 128 scalars: K operands by
        // `value_items` would otherwise hold K × the limit, and an operand after the
        // largest allowed array does not reset it (re-check, N8).
        frame.weight += items;
        frame.bytes += bytes;
        frame.operands.push_back(object);
        while frame.weight > limits.value_items + OPERANDS && frame.operands.len() > 1 {
            let Some(old) = frame.operands.pop_front() else {
                break;
            };
            let (items, bytes) = crate::read::measure(&old);
            frame.weight = frame.weight.saturating_sub(items);
            frame.bytes = frame.bytes.saturating_sub(bytes);
            frame.heavy = true;
        }
        self.transient = self.transient.max(peak);
    }

    /// One counted operator: the count against the page operator limit (`message`, the place by
    /// `place`), and its work with the poll of the cancel flag ([`Run::charge`]). The only place
    /// that grows `spent.operators`.
    pub(crate) fn count_operator(
        &mut self,
        message: &'static str,
        place: impl FnOnce(&Self) -> Option<ObjId>,
    ) -> Result<(), Error> {
        self.memo.spent.operators += 1;
        let spent = self.memo.spent.operators;
        if spent > self.it.options.limits.operators {
            return Err(limit(message, place(self)));
        }
        self.charge(OPERATOR_WORK)
    }

    /// An operator: the count, the operands, the execution.
    fn operator(&mut self, name: &[u8], from: usize, to: usize) -> Result<(), Error> {
        self.count_operator("page operator limit exceeded", |run| {
            run.frame().map(|frame| frame.content.pos(from).stream.id())
        })?;
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        // Neither conversion allocates: the queue takes the spare buffer, the operator the filled one.
        let spare = VecDeque::from(std::mem::take(&mut self.spare));
        let mut operands = Vec::from(std::mem::replace(&mut frame.operands, spare));
        let operand_bytes = frame.bytes;
        frame.weight = 0;
        frame.bytes = 0;
        let first = frame.first.take().unwrap_or(from);
        let dropped = std::mem::replace(&mut frame.dropped, false);
        let heavy = std::mem::replace(&mut frame.heavy, false);
        let poisoned = std::mem::replace(&mut frame.poisoned, false);
        let gs_skip = std::mem::replace(&mut frame.gs_skip, false);
        self.unpaired_args = std::mem::replace(&mut frame.unpaired, false);
        self.nul_args = frame.nul_dict.take();
        let poisoned_hex = std::mem::replace(&mut frame.poisoned_hex, false);
        let held = frame.held.take();
        frame.executed += 1;
        frame.current = first;
        let at = At { from: first, to };
        // The notes to come are of no operand.
        self.tokens = false;
        if self.told {
            self.open_repairs(name, poisoned);
        }
        if poisoned {
            self.unparsed(
                name,
                from,
                held,
                (gs_skip, poisoned_hex, operands.is_empty()),
            );
            self.close_repairs(name, from);
            self.tokens = self.takes_repairs;
            return Ok(());
        }
        if dropped {
            self.content(
                format!(
                    "more than {OPERANDS} operands before {}: the earliest dropped (class 2)",
                    quoted(name)
                ),
                from,
            );
        }
        if heavy {
            // What is left can be the right count, so no other note tells of the loss.
            self.extra(name, |run| {
                run.content(
                    format!(
                        "operands before {} exceed {} elements together: the earliest dropped (class 2)",
                        quoted(name),
                        run.it.options.limits.operands.value_items + OPERANDS
                    ),
                    from,
                );
            });
        }
        // The operands live while the operator executes: the check after it sees them.
        self.transient = self.transient.max(operand_bytes);
        self.leave_out(at);
        let result = self.dispatch(name, &mut operands, at);
        self.left();
        if self.told {
            self.close_repairs(name, from);
        }
        self.tokens = self.takes_repairs;
        operands.clear();
        self.spare = operands;
        self.measure();
        result
    }

    /// The notes of the operator `name` at `from` skipped because an operand was not parsed;
    /// `how`: gs skips it, its hexadecimal string was invalid, no other operand was before it.
    #[cold]
    #[inline(never)]
    fn unparsed(
        &mut self,
        name: &[u8],
        from: usize,
        held: Option<(String, usize)>,
        (gs_skip, poisoned_hex, alone): (bool, bool, bool),
    ) {
        let text = format!("operator {} skipped: operand not parsed", quoted(name));
        // The operator's record (`unparsed`) comes with the skip note.
        let skip = "unparsed";
        match held {
            // gs shows nothing for a `Tj` whose hexadecimal string has an invalid character
            // and goes on, as the engine does; both notes are drawn ones. Only when the
            // string is the only operand: every operand parsed before or after it is on the
            // stack here, and with another string gs differs.
            //
            Some((first, first_at)) if name == b"Tj" && alone => {
                self.drawn_repair(first, first_at);
                self.skip(name, skip, |run| run.drawn_repair(text, from));
            }
            Some((first, first_at)) => {
                self.repair(first, first_at);
                self.skip(name, skip, |run| run.repair(text, from));
            }
            // gs skips the operator; any other poisoning of the frame comes with a
            // refusing note of its own.
            None if gs_skip => self.skip(name, skip, |run| run.drawn_repair(text, from)),
            None if poisoned_hex => {
                self.skip(name, skip, |run| run.lenient_repair(text, from));
            }
            None => self.skip(name, skip, |run| run.repair(text, from)),
        }
    }

    /// An operator event with the state of the top frame.
    pub(crate) fn emit(&mut self, name: &[u8], operands: &[Object], at: At) {
        self.emitted = true;
        if self.cutting || self.dropping() {
            return;
        }
        let visible = self.visible();
        let Some(frame) = self.frames.last() else {
            return;
        };
        let span = frame.content.span(at.from, at.to);
        let flow = self.sink.operator(&Operator {
            name,
            operands,
            span,
            state: &frame.state,
            visible,
            compat: frame.compat > 0,
        });
        if flow == Flow::Stop {
            self.stopped = true;
        }
    }

    /// The operator at `at` of the top frame begins: whether its name is in the set holds until
    /// [`Run::left`].
    #[inline]
    pub(crate) fn leave_out(&mut self, at: At) {
        if self.left_out.is_none() {
            return;
        }
        let span = self.span(at);
        if let (Some(left), Some(span)) = (&mut self.left_out, span) {
            left.ask(&span);
        }
    }

    /// The operator of [`Run::leave_out`] ends.
    #[inline]
    pub(crate) fn left(&mut self) {
        if let Some(left) = &mut self.left_out {
            left.now = false;
        }
    }

    /// The form the `Do` at `at` of the top frame enters has the names under that `Do`.
    pub(crate) fn names_under(&mut self, at: At) {
        if self.left_out.is_none() {
            return;
        }
        let span = self.span(at);
        if let (Some(left), Some(span)) = (&mut self.left_out, span) {
            left.narrow(&span);
        }
    }

    /// Whether the operator being run is left out by name ([`crate::Interpreter::set_left_out`]).
    pub(crate) fn leaving(&self) -> bool {
        self.left_out.as_ref().is_some_and(|left| left.now)
    }

    /// Whether the operator `what` of the top frame is left out: by its name, or by the drop rules
    /// of [`crate::Force`]. Inside a tiling pattern cell nothing is dropped by either. A name takes
    /// no text clip: that is state, and goes by the rules alone.
    pub(crate) fn drops(&self, what: Dropped) -> bool {
        if self.leaving() && what != Dropped::TextClip {
            return true;
        }
        let force = self.force;
        if !(force.drop_vector || force.drop_image || force.drop_text) {
            return false;
        }
        if self
            .frames
            .iter()
            .any(|frame| frame.level == Level::Pattern)
        {
            return false;
        }
        match what {
            Dropped::Vector => force.drop_vector,
            Dropped::Image => force.drop_image,
            Dropped::TextClip => force.drop_text,
            Dropped::Text { type3 } => {
                force.drop_text
                    || (force.drop_vector
                        && !type3
                        && self
                            .frame()
                            .is_some_and(|frame| matches!(frame.state.text.render, 1 | 2 | 5 | 6)))
            }
        }
    }

    /// A drawing event. `false`: the operator is dropped ([`Run::drops`]): it
    /// paints nothing and no tiling cell runs for it; a dropped path with a clip still
    /// reaches the sink, as a path that paints nothing.
    pub(crate) fn paint(&mut self, kind: PaintKind<'_>, spans: &[Span]) -> bool {
        self.paint_marked(kind, spans, false)
    }

    /// [`Run::paint`] with [`Paint::default_in_mask`] of a shading.
    pub(crate) fn paint_marked(
        &mut self,
        kind: PaintKind<'_>,
        spans: &[Span],
        default_in_mask: bool,
    ) -> bool {
        if self.cutting || self.dropping() {
            //
            //
            return false;
        }
        let (kind, painted) = match kind {
            PaintKind::Path {
                path,
                fill,
                stroke,
                clip,
            } if (fill.is_some() || stroke) && self.drops(Dropped::Vector) => {
                if clip.is_none() {
                    return false;
                }
                let kept = PaintKind::Path {
                    path,
                    fill: None,
                    stroke: false,
                    clip,
                };
                (kept, false)
            }
            PaintKind::Shading { .. } if self.drops(Dropped::Vector) => return false,
            PaintKind::Image(_) if self.drops(Dropped::Image) => return false,
            PaintKind::Text { font, .. }
                if self.drops(Dropped::Text {
                    type3: font.type3.is_some(),
                }) =>
            {
                return false;
            }
            kind => (kind, true),
        };
        let visible = self.visible() && !self.frame().is_some_and(|frame| frame.mode.paint_off);
        let Some(frame) = self.frames.last() else {
            return painted;
        };
        let Some(resources) = self.memo.resources(frame.context) else {
            return painted;
        };
        let draws = match &kind {
            PaintKind::Path { fill, stroke, .. } => fill.is_some() || *stroke,
            _ => true,
        };
        let layers = self.layers.then(|| PaintLayers {
            groups: self.memo.layer_groups(self.context),
            drawn: !frame.mode.paint_off,
        });
        let flow = self.sink.paint(&Paint {
            kind,
            state: &frame.state,
            visible,
            spans,
            resources,
            layers,
            default_in_mask,
        });
        if flow == Flow::Stop {
            self.stopped = true;
        }
        if painted && visible && draws {
            self.mask_birth();
        }
        painted
    }

    /// The span of a segment of the top frame.
    pub(crate) fn span(&self, at: At) -> Option<Span> {
        self.frame().map(|frame| frame.content.span(at.from, at.to))
    }

    /// The end of the stream of the top frame.
    fn finish(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        let end = frame.content.len();
        let level = frame.level;
        let page = level == Level::Page;
        let held = frame.held.take();
        let open_path = frame.path.open();
        let open_text = frame.text.is_some();
        let unbalanced = !frame.saved.is_empty();
        let leftover = !frame.operands.is_empty();
        frame.clear_operands();
        let compat = frame.compat;
        let open_marks = self.marks.len() > frame.marks_at.0;
        let entry_marks = frame.marks_at.0;
        let comment = level == Level::Annotation && self.mark_floor.is_some();
        let restore = open_marks && (comment || cached(level, frame.mode.d1));
        // The page frame ends once more after its annotations: those notes repeat.
        let ending =
            page && self.ended.is_some() && !matches!(frame.cont, Some(Cont::Annotations(_)));
        if ending {
            self.memo.notes.listen_all();
        }
        if let Some((text, at)) = held {
            self.repair(text, at);
        }
        //
        //
        let cutting = self.cutting || self.dropping();
        if page {
            self.cutting = false;
        }
        if cutting {
            if open_text {
                crate::text::close_text(self, end)?;
            }
        } else {
            self.notes_at_end(level, end, (leftover, open_path, compat, open_marks));
            if open_text {
                if page {
                    self.content(
                        "BT without ET at the end of the page content (class A): as with ET",
                        end,
                    );
                } else {
                    self.repair("BT without ET at the end of the region stream", end);
                }
                crate::text::close_text(self, end)?;
            }
            if unbalanced {
                if page {
                    self.content(
                        "q without Q at the end of the page content (class A): the picture does not depend on the repair",
                        end,
                    );
                } else {
                    self.repair("q without Q at the end of the region stream", end);
                }
            }
        }
        if ending {
            let notes = self.memo.notes.listen(None);
            if let Some(ended) = self.ended.as_mut() {
                ended.extend(notes);
            }
        }
        if restore {
            // The sinks that keep their stack by the operators see a comment's levels closed too.
            self.close_marks(entry_marks, comment.then_some(At { from: end, to: end }))?;
        }
        // After a cut in an annotation appearance the page frame leaves, in a full run and in
        // the run of one annotation alike; re-armed, the faulting appearance would run and cut
        // again.
        let annotated = self.it.options.annotations != AnnotationChoice::None;
        if page && (annotated || self.pick.is_some()) && !self.cut_appearance {
            // The drawn annotations come after the page content, in the same frame; the run of
            // one annotation starts at it.
            let first = self.pick.unwrap_or(0);
            if let Some(frame) = self.frames.last_mut()
                && frame.level == Level::Page
                && !matches!(frame.cont, Some(Cont::Annotations(_)))
            {
                frame.cont = Some(Cont::Annotations(first));
                frame.path = PathBuild::default();
                frame.text = None;
                return Ok(());
            }
        }
        self.leave()
    }

    /// The marks above `depth` closed as by `EMC`: the end of a stream whose open sequences end
    /// with it (ISO 32000-2 §14.6.1; [`cached`], [`Run::mark_floor`]). With `emit` each closed level
    /// is an `EMC` for the sink at that place.
    fn close_marks(&mut self, depth: usize, emit: Option<At>) -> Result<(), Error> {
        while self.marks.len() > depth {
            let Some(mark) = self.marks.pop() else {
                break;
            };
            if self.form_events {
                self.sink.oc_unmark();
            }
            if mark.hides {
                self.hidden = self.hidden.saturating_sub(1);
            }
            if let Some(at) = emit {
                self.relayer()?;
                self.emit(b"EMC", &[], at);
            }
        }
        self.relayer()
    }

    /// The notes of [`Run::finish`] on what the stream left open: operands, a path, `BX`, marked
    /// content.
    fn notes_at_end(
        &mut self,
        level: Level,
        end: usize,
        (leftover, open_path, compat, open_marks): (bool, bool, usize, bool),
    ) {
        let page = level == Level::Page;
        if leftover {
            self.truncated("ISO 32000-2 7.8.2", |run| {
                run.content(
                    "operands without an operator at the end of the stream (class 2)",
                    end,
                );
            });
        }
        if open_path {
            // ISO 32000-2 8.2: a path object ends with a painting operator. A lone `m` paints
            // nothing under any of them, and a path with `W` waits for its `n`.
            let unpainted = self.frame().is_some_and(|frame| frame.path.unpainted());
            let omit = unpainted.then(|| Omit::truncated("ISO 32000-2 8.2").past_hidden());
            self.omitting(omit, |run| {
                run.content(
                    "unclosed path at the end of the stream is not drawn (class 2)",
                    end,
                );
            });
        }
        if compat > 0 {
            self.content("BX without EX (class 2)", end);
        }
        // ISO 32000-2 §14.6.1 holds each sequence in one content stream, so one that a pattern
        // cell, a `d1` glyph or a soft mask group opens ends with that stream ([`Run::finish`]
        // restores the depth).
        if open_marks && cached(level, frame_d1(&self.frames)) {
            self.note(
                crate::BY_STANDARD,
                "BMC/BDC without EMC in a pattern cell, a d1 glyph or a soft mask group: the sequence ends with that stream (ISO 32000-2 §14.6.1: a sequence lies in one content stream)",
                end,
            );
        } else if open_marks && level == Level::Annotation && self.mark_floor.is_some() {
            self.note(
                crate::BY_STANDARD,
                "BMC/BDC without EMC in the appearance of a markup annotation: the sequence ends with that stream (ISO 32000-2 §14.6.1: a sequence lies in one content stream)",
                end,
            );
        } else if open_marks {
            if page {
                self.content(
                    "BMC/BDC without EMC at the end of the page content: in effect to the end of the page, and on annotations (§14.6, class 2)",
                    end,
                );
            } else {
                self.content(
                    "BMC/BDC without EMC at the end of the region stream: in effect further in the calling stream (§14.6, class 2)",
                    end,
                );
            }
        }
    }

    /// Leave the top region.
    pub(crate) fn leave(&mut self) -> Result<(), Error> {
        let Some(frame) = self.frames.pop() else {
            return Ok(());
        };
        if self.layers {
            self.frame_layers.pop();
        }
        if let Some(left) = &mut self.left_out {
            left.leave();
        }
        self.relayer()?;
        if let Some(top) = self.frames.last() {
            self.below = self.below.saturating_sub(top.segments());
            self.below_nodes = self.below_nodes.saturating_sub(top.nodes());
        }
        self.saved_dash = self.saved_dash.saturating_sub(frame.caller_state.0);
        self.below_state = self.below_state.saturating_sub(frame.caller_state.1);
        for state in &frame.saved {
            self.saved_dash = self.saved_dash.saturating_sub(state.saved_dash);
            self.saved_bytes = self.saved_bytes.saturating_sub(state.saved_bytes);
        }
        self.saves = self.saves.saturating_sub(frame.saved.len());
        if frame.level == Level::Form {
            self.forms = self.forms.saturating_sub(1);
        }
        if frame.gs_context != frame.context {
            self.gs_split = self.gs_split.saturating_sub(1);
        }
        let top = self.marks.last().map_or(0, |mark| mark.serial);
        self.sink.leave(&frame.scope.view());
        // The frame outcome depends on the callers, and so does the outcome of the calling
        // frame.
        if frame.borrowed
            && let Some(caller) = self.frames.last_mut()
            && caller.level != Level::Page
        {
            caller.borrowed = true;
        }
        // The repeat skip keys count into what is held: there are as many as there are different
        // entries into regions, and that is limited only by the operators.
        if let Some(key) = frame.key {
            let marks = (self.marks.len(), top) != frame.marks_at;
            let held = key.held();
            if (marks || frame.borrowed) && self.never.insert(key.clone()) {
                self.memo.retain(held, frame.object)?;
            }
            match self.done.get_mut(&key) {
                Some(done) => done.grow(key.words()),
                None => {
                    let done = Done {
                        number: frame.id,
                        words: key.words().into(),
                    };
                    self.done.insert(key, done);
                    self.memo.retain(held, frame.object)?;
                }
            }
        }
        Ok(())
    }

    /// The continuation of the top frame.
    fn resume(&mut self, cont: Cont<'d>) -> Result<(), Error> {
        match cont {
            Cont::Show(show) => {
                let (items, bytes) = show.weight();
                self.deferred.0 = self.deferred.0.saturating_sub(items);
                self.deferred.1 = self.deferred.1.saturating_sub(bytes);
                crate::text::resume(self, *show)
            }
            Cont::Cells(cells) => crate::ops::cells(self, cells),
            Cont::Late(late) => crate::ops::late_stroke(self, *late),
            Cont::Annotations(next) => self.annotation(next),
            Cont::Pieces(pieces) => crate::own_run::resume(self, *pieces),
        }
    }

    /// The annotation `next` and the continuation with the next one.
    fn annotation(&mut self, next: usize) -> Result<(), Error> {
        let choice = self.it.options.annotations;
        let list = self.memo.annotations(self.page, choice)?;
        let comment = choice == AnnotationChoice::MarkupOnScreen
            && list.get(next).is_some_and(Annotation::is_markup);
        self.mark_floor = comment.then_some(self.marks.len());
        if self.pick.is_none() {
            let omitted = self.memo.annotations_omitted();
            self.read_omitted_set(omitted);
        }
        let past = self.pick.is_some_and(|index| next != index);
        self.answers(list.get(next));
        let Some(annotation) = list.get(next).filter(|_| !past) else {
            return self.leave();
        };
        if let Some(frame) = self.frames.last_mut() {
            frame.cont = Some(Cont::Annotations(next + 1));
        }
        if self.markup_alone && !annotation.is_markup() {
            return Ok(());
        }
        crate::ops::annotation(self, annotation.clone(), next)
    }

    /// An inline image `BI … ID … EI` (§8.9.7).
    fn inline_image(
        &mut self,
        content: &Arc<Content>,
        bi: usize,
        step: usize,
    ) -> Result<(), Error> {
        self.apart(|run| crate::ops::inline_image(run, content, bi, step))
    }

    /// The segment count: the path, the clip chain and the glyphs of a text clip.
    pub(crate) fn segments(&mut self) -> Result<(), Error> {
        self.segments_with(0)
    }

    /// The segment count with `extra` not yet added: all frames of the run together.
    pub(crate) fn segments_with(&mut self, extra: usize) -> Result<(), Error> {
        let Some(frame) = self.frames.last() else {
            return Ok(());
        };
        let count = self
            .below
            .saturating_add(frame.segments())
            .saturating_add(extra);
        if count > self.memo.spent.segments {
            self.memo.spent.segments = count;
        }
        if count > self.it.options.limits.segments {
            let place = frame.content.pos(frame.pos).stream.id();
            return Err(limit("page segment limit exceeded", Some(place)));
        }
        Ok(())
    }

    /// Add a clip node to the state of the top frame.
    pub(crate) fn push_clip(&mut self, clip: Clip, segments: usize) -> Result<(), Error> {
        let mut nodes = 0;
        let mut place = None;
        if let Some(frame) = self.frames.last_mut() {
            frame.state.clip_bounds = frame.state.clip_bounds.narrowed(&clip);
            frame.state.clip = Arc::new(clip);
            frame.state.clip_segments += segments;
            frame.state.clip_nodes += 1;
            nodes = frame.nodes();
            place = Some(frame.content.pos(frame.pos).stream.id());
        }
        self.memo.feature(Feature::ClipPath);
        // A node without segments (a text clip without glyphs) does not hold the segment limit: `BT
        // 7 Tr ET` × N makes N nodes. The nodes of all frames are within the same limit, as a
        // separate count.
        if self.below_nodes.saturating_add(nodes) > self.it.options.limits.segments {
            return Err(limit("page clip node limit exceeded", place));
        }
        self.segments()
    }

    /// The BBox rectangle as a path.
    pub(crate) fn rect_path(rect: &Rect) -> Path {
        Path {
            segments: vec![Segment::Rect(
                rect.left,
                rect.bottom,
                rect.right - rect.left,
                rect.top - rect.bottom,
            )],
        }
    }
}

/// A frame whose content gs does not execute in place: a pattern cell and a `d1` glyph are taken
/// from the cache on a repeat (measurement Z1 item 14, `pattern_leak`, `type3_leak_d1`), a soft
/// mask group is executed at `gs` (in gs the first drawing after `gs` is visible). A sequence it
/// opens ends with its stream (ISO 32000-2 §14.6.1); an `EMC` in it that closes the caller's level
/// is a gs repair.
pub(crate) fn cached(level: Level, d1: bool) -> bool {
    matches!(level, Level::Pattern | Level::Mask) || (level == Level::Glyph && d1)
}

/// A `d1` glyph in the top frame.
pub(crate) fn frame_d1(frames: &[Frame<'_>]) -> bool {
    frames.last().is_some_and(|frame| frame.mode.d1)
}

/// The K5 note. The message of `ifpdf-cos` for a hexadecimal string with a byte that is not a
/// digit.
///
const HEX_CHARACTER: &str = "invalid character in a hexadecimal string";
const EXPONENT: &str = "number in exponent form: read as its value";
/// The code of the gs repairs; the reader gives it only for a hexadecimal string with an invalid
/// character inside an array or a dictionary.
pub(crate) const GS_REPAIR: &str = "pdf.gs_repair";
/// The first byte of the `/Contents` part after the part of `from`, for a token `from..to` that
/// [`Content::crosses`] a boundary: the least `next` with `from..next + 1` crossing.
fn next_part(content: &Content, from: usize, to: usize) -> usize {
    let (mut low, mut high) = (from + 1, to.saturating_sub(1));
    while low < high {
        let middle = low + (high - low) / 2;
        if content.crosses(from, middle + 1) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    high
}

/// The code of a value beyond a gs read limit, taken by the standard.
const GS_LIMIT: &str = "pdf.gs_limit";
/// The code of a `#00` name, read under the gs reading of content.
const NAME_NUL: &str = "pdf.name_nul";

/// The reader's message for a value nested beyond `ifpdf_model::Limits::depth`.
const TOO_DEEP: &str = "PDF value is nested too deeply";

/// Whether `object`, as an item of a new array, would make it hold more than `depth` levels of
/// arrays and dictionaries: `object` itself holds `depth` levels or more. The walk stops at
/// `depth`, so its recursion is bounded whatever the value.
fn nested(object: &Object, depth: usize) -> bool {
    match object {
        Object::Array(items) => depth <= 1 || items.iter().any(|item| nested(item, depth - 1)),
        Object::Dict(dict) => depth <= 1 || dict.iter().any(|(_, value)| nested(value, depth - 1)),
        _ => depth == 0,
    }
}

/// Whether `message` is the error of `ifpdf-cos` for a word that is no value (`Values::item`).
fn unknown_word(message: &str) -> bool {
    message.starts_with("unknown word '") && message.ends_with("' in the value")
}

/// The note of a dictionary whose items do not pair dropped as an operand.
const UNPAIRED_DROPPED: &str = "dictionary whose items do not pair: dropped";
const HEX_READ_ON: &str =
    "hexadecimal string with an invalid character: no operand, read on after its bad pair";

/// The object of a record ([`Run::spot`]): the paint's own, or the outer paint of its cell or
/// glyph.
pub(crate) struct Spot {
    pub(crate) kind: Painted,
    pub(crate) bounds: Option<Rect>,
    pub(crate) object: Option<ObjId>,
    pub(crate) stream: Option<ObjId>,
    pub(crate) offset: Option<usize>,
    pub(crate) whole: bool,
    /// The occurrence of the outer paint the record is folded by.
    pub(crate) fold: Option<u64>,
    /// The site's own place.
    pub(crate) place: (Option<ObjId>, Option<usize>),
}

/// What a site leaves out: the record's own part; its `code` and
/// `text` are those of the note born with it ([`Run::omitting`]).
#[derive(Clone, Debug)]
pub(crate) struct Omit {
    pub(crate) kind: Painted,
    pub(crate) reason: &'static str,
    /// None: the clause the note's text names ([`clause_in`]).
    pub(crate) clause: Option<&'static str>,
    /// The clause of the skipped operator's family ([`family_of`]): a `pdf.gs_repair` note that
    /// names no clause gives its record this one.
    pub(crate) family: Option<&'static str>,
    pub(crate) bounds: Bounds,
    pub(crate) object: Option<ObjId>,
    pub(crate) whole: bool,
    /// A path construction operator: the note marks the current path, and the paint that
    /// consumes it births the record ([`PathSkip`]).
    pub(crate) path: bool,
    /// A soft mask occurrence: the note marks the state ([`Run::mask_omitting`]).
    pub(crate) mask: bool,
    /// What is lost may hold the `EMC` of the hidden section the site stands in: the record is born
    /// there too, where the stream being run opened every section that hides
    /// ([`Run::hidden_by_itself`]).
    pub(crate) past_hidden: bool,
    /// The outer paint the record is folded by, where the site is not inside its cell or glyph
    /// (a Type 3 show's own glyph sites: one record per show, place and reason).
    pub(crate) outer: Option<Outer>,
}

impl Omit {
    /// The object `kind` left out wholly for `reason`, bounds by its kind.
    pub(crate) fn whole(kind: Painted, reason: &'static str) -> Omit {
        Omit {
            kind,
            reason,
            clause: None,
            family: None,
            bounds: Bounds::Kind,
            object: None,
            whole: true,
            path: false,
            mask: false,
            past_hidden: false,
            outer: None,
        }
    }

    /// A path construction operator skipped for `reason`.
    pub(crate) fn path(reason: &'static str) -> Omit {
        Omit {
            path: true,
            ..Omit::part(Painted::Fill, reason)
        }
    }

    /// With the family clause `family` ([`Omit::family`]).
    pub(crate) fn family(self, family: Option<&'static str>) -> Omit {
        Omit { family, ..self }
    }

    /// The clause the record of a note with `code` and `text` names: the set one, the one the
    /// text names, then for a `pdf.gs_repair` or `pdf.content` note the operator's family
    /// ([`family_of`]).
    pub(crate) fn clause_of(&self, code: &str, text: &str) -> Option<&'static str> {
        let repair = code == "pdf.gs_repair";
        self.clause
            .or_else(|| clause_in(text))
            .or_else(|| (repair && text.contains("not parsed")).then_some("ISO 32000-2 7.3"))
            .or_else(|| {
                (repair || code == "pdf.content")
                    .then_some(self.family)
                    .flatten()
            })
    }

    /// The object `kind` left out in part for `reason`.
    pub(crate) fn part(kind: Painted, reason: &'static str) -> Omit {
        Omit {
            whole: false,
            ..Omit::whole(kind, reason)
        }
    }

    /// A content stream that ends early, by `clause`.
    fn truncated(clause: &'static str) -> Omit {
        Omit::part(Painted::Stream, "truncated")
            .bounds(Bounds::None)
            .clause(clause)
    }

    /// With [`Omit::past_hidden`].
    pub(crate) fn past_hidden(self) -> Omit {
        Omit {
            past_hidden: true,
            ..self
        }
    }

    pub(crate) fn object(self, object: Option<ObjId>) -> Omit {
        Omit { object, ..self }
    }

    pub(crate) fn bounds(self, bounds: Bounds) -> Omit {
        Omit { bounds, ..self }
    }

    /// Folded by the outer paint `outer` ([`Omit::outer`]).
    pub(crate) fn within(self, outer: Outer) -> Omit {
        Omit {
            outer: Some(outer),
            ..self
        }
    }

    pub(crate) fn clause(self, clause: &'static str) -> Omit {
        Omit {
            clause: Some(clause),
            ..self
        }
    }

    /// The record of the operator `name` skipped for `reason`: a
    /// painting operator, a show, `Do`, `BI`, `sh`; None for a state operator. A path
    /// construction operator marks the path instead (§6.3, [`Run::path_part`]).
    pub(crate) fn operator(name: &[u8], reason: &'static str) -> Option<Omit> {
        let kind = match name {
            b"f" | b"F" | b"f*" => Painted::Fill,
            b"S" | b"s" => Painted::Stroke,
            b"B" | b"B*" | b"b" | b"b*" => Painted::FillStroke,
            b"Tj" | b"TJ" | b"'" | b"\"" => Painted::Text,
            b"Do" => Painted::XObject,
            b"BI" => Painted::InlineImage,
            b"sh" => Painted::Shading,
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => {
                return Some(Omit::path(reason).family(Some(family_of(name, reason))));
            }
            _ => return None,
        };
        let omit = Omit::whole(kind, reason).family(Some(family_of(name, reason)));
        Some(match kind {
            Painted::Text | Painted::XObject => omit.bounds(Bounds::None),
            Painted::Shading => omit.bounds(Bounds::Shading(None)),
            _ => omit,
        })
    }
}

/// Where a record's bounds come from.
#[derive(Clone, Debug)]
pub(crate) enum Bounds {
    /// By the kind, from the frame's state: the current path (a stroke's box widened by half
    /// the line width), the unit square of an image, the clip of `sh`.
    Kind,
    /// A form's `/BBox` through its `/Matrix` and `ctm.exact`.
    Form {
        bbox: Rect,
        matrix: [f64; 6],
    },
    /// `sh`: the box of the current clip and of its `/BBox` through `ctm.exact`.
    Shading(Option<Rect>),
    /// A box already in default user space (an annotation's `/Rect`).
    Page(Option<Rect>),
    None,
}

/// The unit square of image space (ISO 32000-2 8.9.4).
pub(crate) const UNIT: Rect = Rect {
    left: 0.0,
    bottom: 0.0,
    right: 1.0,
    top: 1.0,
};

/// The point `(x, y)` through `m`.
pub(crate) fn apply(m: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// The four corners of `rect`.
pub(crate) fn corners(rect: &Rect) -> [(f64, f64); 4] {
    [
        (rect.left, rect.bottom),
        (rect.right, rect.bottom),
        (rect.right, rect.top),
        (rect.left, rect.top),
    ]
}

/// The points of `path`, control points included.
pub(crate) fn path_points(path: &Path) -> impl Iterator<Item = (f64, f64)> + '_ {
    path.segments.iter().flat_map(|segment| {
        // An array and a count: no allocation per segment.
        let none = (0.0, 0.0);
        let (points, count) = match *segment {
            Segment::Move(x, y) | Segment::Line(x, y) => ([(x, y), none, none, none], 1),
            Segment::Curve(x1, y1, x2, y2, x3, y3) => ([(x1, y1), (x2, y2), (x3, y3), none], 3),
            Segment::Rect(x, y, w, h) => ([(x, y), (x + w, y), (x + w, y + h), (x, y + h)], 4),
            Segment::Close => ([none; 4], 0),
        };
        points.into_iter().take(count)
    })
}

/// The box of `points`; None for no point or a non-finite result.
pub(crate) fn box_of(points: impl IntoIterator<Item = (f64, f64)>) -> Option<Rect> {
    let mut out: Option<Rect> = None;
    for (x, y) in points {
        let rect = out.get_or_insert(Rect {
            left: x,
            bottom: y,
            right: x,
            top: y,
        });
        rect.left = rect.left.min(x);
        rect.bottom = rect.bottom.min(y);
        rect.right = rect.right.max(x);
        rect.top = rect.top.max(y);
    }
    out.filter(|rect| {
        [rect.left, rect.bottom, rect.right, rect.top]
            .iter()
            .all(|value| value.is_finite())
    })
}

/// `inner` widened on each side by half the line width `width` through the linear part of `m`:
/// `w/2·√(a²+c²)` in x, `w/2·√(b²+d²)` in y.
pub(crate) fn widened(inner: Rect, width: f64, m: &[f64; 6]) -> Option<Rect> {
    let half = width.abs() / 2.0;
    let dx = half * (m[0] * m[0] + m[2] * m[2]).sqrt();
    let dy = half * (m[1] * m[1] + m[3] * m[3]).sqrt();
    box_of([
        (inner.left - dx, inner.bottom - dy),
        (inner.right + dx, inner.top + dy),
    ])
}

/// The box of a clip chain, kept in the state beside the chain: each clip path through its
/// own exact matrix, intersected; a text clip adds no bound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ClipBounds {
    /// No clip path: the whole page.
    Page,
    Within(Rect),
    /// A clip path without a box, or boxes that do not meet.
    Empty,
}

impl ClipBounds {
    /// The box of the chain whose new last node is `node`, `self` that of its parent.
    pub(crate) fn narrowed(self, node: &Clip) -> ClipBounds {
        let (path, ctm) = match (self, node) {
            (ClipBounds::Empty, _) | (_, Clip::Text { .. }) => return self,
            (_, Clip::Page) => return ClipBounds::Page,
            (_, Clip::Path { path, ctm, .. }) => (path, ctm),
        };
        let own = box_of(path_points(path).map(|(x, y)| apply(&ctm.exact, x, y)));
        let met = match self {
            ClipBounds::Within(rect) => own.and_then(|own| meet(rect, own)),
            _ => own,
        };
        met.map_or(ClipBounds::Empty, ClipBounds::Within)
    }

    /// The box within `media`, the page's media box.
    pub(crate) fn within(self, media: Rect) -> Option<Rect> {
        match self {
            ClipBounds::Page => Some(media),
            ClipBounds::Within(rect) => meet(media, rect),
            ClipBounds::Empty => None,
        }
    }
}

/// The intersection of two boxes; None where they do not meet.
fn meet(a: Rect, b: Rect) -> Option<Rect> {
    let rect = Rect {
        left: a.left.max(b.left),
        bottom: a.bottom.max(b.bottom),
        right: a.right.min(b.right),
        top: a.top.min(b.top),
    };
    (rect.left <= rect.right && rect.bottom <= rect.top).then_some(rect)
}

/// The clause a note's text names after `ISO 32000-2` (a section or a table), as one of
/// [`CLAUSES`]; None where the text names none of them.
pub(crate) fn clause_in(text: &str) -> Option<&'static str> {
    let start = text.find("ISO 32000-2")? + "ISO 32000-2".len();
    let rest = text[start..].trim_start_matches([',', ' ', '§']);
    let end = if let Some(table) = rest.strip_prefix("Table ") {
        "Table ".len()
            + table
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(table.len())
    } else {
        rest.find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len())
    };
    let token = rest[..end].trim_end_matches('.');
    CLAUSES.iter().copied().find(|clause| {
        clause
            .strip_prefix("ISO 32000-2 ")
            .is_some_and(|own| own == token)
    })
}

/// The clause of ISO 32000-2 of the family of a skipped operator `name`, skipped for `reason`: its
/// operands (7.8.2), a misplaced operator (8.2), a resource it does not find (7.8.3), an image
/// dictionary at `Do` (8.9.5), else by the operator: `Do` 8.8, `BI` 8.9.7, `sh` 8.7.4.3, a text
/// show 9.4.3, a path operator 8.5. An operand that does not parse names 7.3
/// ([`Omit::clause_of`]).
pub(crate) fn family_of(name: &[u8], reason: &str) -> &'static str {
    match (reason, name) {
        ("operands", _) => "ISO 32000-2 7.8.2",
        ("misplaced", _) => "ISO 32000-2 8.2",
        ("resource_missing", _) => "ISO 32000-2 7.8.3",
        ("image_dict", b"Do") => "ISO 32000-2 8.9.5",
        (_, b"Do") => "ISO 32000-2 8.8",
        (_, b"BI") => "ISO 32000-2 8.9.7",
        (_, b"sh") => "ISO 32000-2 8.7.4.3",
        (_, b"Tj" | b"TJ" | b"'" | b"\"") => "ISO 32000-2 9.4.3",
        _ => "ISO 32000-2 8.5",
    }
}

/// The clauses the notes of an object left out name: a record's `clause` is one
/// of these.
const CLAUSES: &[&str] = &[
    "ISO 32000-2 7.3",
    "ISO 32000-2 7.3.8.2",
    "ISO 32000-2 7.4",
    "ISO 32000-2 7.8.2",
    "ISO 32000-2 7.8.3",
    "ISO 32000-2 8.2",
    "ISO 32000-2 8.4.2",
    "ISO 32000-2 8.4.3.4",
    "ISO 32000-2 8.4.5",
    "ISO 32000-2 8.5",
    "ISO 32000-2 8.6.3",
    "ISO 32000-2 8.6.5.4",
    "ISO 32000-2 8.6.6.4",
    "ISO 32000-2 8.6.6.5",
    "ISO 32000-2 8.6.8",
    "ISO 32000-2 8.7.2",
    "ISO 32000-2 8.7.3.1",
    "ISO 32000-2 8.7.3.3",
    "ISO 32000-2 8.7.4.1",
    "ISO 32000-2 8.7.4.3",
    "ISO 32000-2 8.7.4.4",
    "ISO 32000-2 8.7.4.5.2",
    "ISO 32000-2 8.8",
    "ISO 32000-2 8.9.5",
    "ISO 32000-2 8.9.6.2",
    "ISO 32000-2 8.9.6.4",
    "ISO 32000-2 8.9.7",
    "ISO 32000-2 8.10.1",
    "ISO 32000-2 8.10.2",
    "ISO 32000-2 9.3.1",
    "ISO 32000-2 9.3.6",
    "ISO 32000-2 9.4.1",
    "ISO 32000-2 9.4.3",
    "ISO 32000-2 9.6.4",
    "ISO 32000-2 9.7.4.3",
    "ISO 32000-2 9.7.5.2",
    "ISO 32000-2 9.7.5.3",
    "ISO 32000-2 9.9",
    "ISO 32000-2 11.6.4.3",
    "ISO 32000-2 11.6.5.1",
    "ISO 32000-2 11.6.5.2",
    "ISO 32000-2 11.6.6",
    "ISO 32000-2 12.5.5",
    "ISO 32000-2 12.5.6.22",
    "ISO 32000-2 14.6",
    "ISO 32000-2 Table 5",
    "ISO 32000-2 Table 62",
    "ISO 32000-2 Table 63",
    "ISO 32000-2 Table 65",
    "ISO 32000-2 Table 71",
    "ISO 32000-2 Table 73",
    "ISO 32000-2 Table 74",
    "ISO 32000-2 Table 75",
    "ISO 32000-2 Table 77",
    "ISO 32000-2 Table 87",
    "ISO 32000-2 Table 92",
    "ISO 32000-2 Table 110",
    "ISO 32000-2 Table 143",
    "ISO 32000-2 Table 144",
    "ISO 32000-2 Table 145",
    "ISO 32000-2 Table 166",
];

#[cfg(test)]
pub(crate) mod folds {
    use super::*;
    use crate::Options;
    use ifpdf_model::{Bytes, Document};

    struct Records(Vec<Omitted>);

    impl Sink for Records {
        fn omitted(&mut self, record: Omitted) {
            self.0.push(record);
        }
    }

    pub(crate) fn file(objects: &[String]) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
        }
        let xref = out.len();
        let size = objects.len() + 1;
        out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f\r\n").as_bytes());
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        Document::open(Bytes::from(out), &ifpdf_model::Limits::default()).expect("file")
    }

    /// `n` fills with a tiling pattern whose cell holds one site that leaves an object out (a
    /// `Do` of a missing name): one record per fill, and the fold set never holds more than the
    /// cell's one inner site, whatever `n`.
    #[test]
    fn folds_hold_the_sites_of_one_paint() {
        let n = 300;
        let content = format!("/Pattern cs /P0 scn\n{}", "0 0 10 10 re f\n".repeat(n));
        let cell = "/Missing Do";
        let doc = file(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Pattern << /P0 5 0 R >> >> /Contents 4 0 R >>".to_owned(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
            format!(
                "<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length {} >>\nstream\n{cell}\nendstream",
                cell.len()
            ),
        ]);
        let page = doc.page(1).expect("page 1").expect("page 1");
        let interpreter = Interpreter::new(&doc, Options::default())
            .expect("interpreter")
            .value;
        FOLD_PEAK.with(|peak| peak.set(0));
        let mut sink = Records(Vec::new());
        interpreter.run(&page, &mut sink).expect("run");
        let inner: Vec<_> = sink
            .0
            .iter()
            .filter(|record| record.reason == "resource_missing")
            .collect();
        assert_eq!(inner.len(), n, "one record per fill: {:?}", sink.0.first());
        let peak = FOLD_PEAK.with(std::cell::Cell::get);
        assert!(
            (1..=1).contains(&peak),
            "the fold set held {peak} keys for one inner site"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{LONG_NUMBER, NUMBER_DROPPED, REFERENCE_BEYOND};
    use crate::ops::search::CALLER;

    /// Each key a branch matches by `ends_with` or `contains` occurs in exactly one literal of
    /// the non-test code of `ifpdf-cos` and `ifpdf-content`, its definition, so a reworded note
    /// never ends with or holds another note's key.
    #[test]
    fn keys_held_by_their_definition_only() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut all = Vec::new();
        literals(&crates.join("ifpdf-cos/src"), &mut all);
        literals(&crates.join("ifpdf-content/src"), &mut all);
        for key in [LONG_NUMBER, NUMBER_DROPPED, REFERENCE_BEYOND, CALLER] {
            let holders: Vec<&str> = all
                .iter()
                .map(String::as_str)
                .filter(|l| l.contains(key))
                .collect();
            assert_eq!(holders, [key], "{key:?}");
        }
    }

    /// The string literals of the non-test code of the `.rs` files under `dir`, as their values:
    /// comments skipped, each file cut at its `#[cfg(test)]` module, files named `tests.rs` and
    /// folders named `tests` left out, a `\` line continuation joined with the next line's leading
    /// whitespace removed.
    fn literals(dir: &Path, out: &mut Vec<String>) {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        paths.sort();
        for path in paths {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "tests" {
                    literals(&path, out);
                }
            } else if name.ends_with(".rs") && name != "tests.rs" {
                let text = std::fs::read_to_string(&path).unwrap();
                let cut = text
                    .match_indices("#[cfg(test)]")
                    .map(|(i, m)| (i, text[i + m.len()..].trim_start()))
                    .find(|(_, after)| {
                        after.starts_with("mod ")
                            && after.lines().next().is_some_and(|l| l.contains('{'))
                    })
                    .map_or(text.len(), |(i, _)| i);
                scan(&text[..cut].chars().collect::<Vec<char>>(), out);
            }
        }
    }

    fn scan(c: &[char], out: &mut Vec<String>) {
        let ident = |i: usize| i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_');
        let at = |i: usize| c.get(i).copied().unwrap_or('\0');
        let mut i = 0;
        while i < c.len() {
            match c[i] {
                '/' if at(i + 1) == '/' => {
                    while i < c.len() && c[i] != '\n' {
                        i += 1;
                    }
                }
                '/' if at(i + 1) == '*' => {
                    let mut depth = 0;
                    while i < c.len() {
                        if c[i] == '/' && at(i + 1) == '*' {
                            depth += 1;
                            i += 2;
                        } else if c[i] == '*' && at(i + 1) == '/' {
                            depth -= 1;
                            i += 2;
                            if depth == 0 {
                                break;
                            }
                        } else {
                            i += 1;
                        }
                    }
                }
                // A character literal (`'"'`, `'\''`) or a lifetime.
                '\'' if at(i + 1) == '\\' => {
                    i += 3;
                    while i < c.len() && c[i] != '\'' {
                        i += 1;
                    }
                    i += 1;
                }
                '\'' if at(i + 2) == '\'' => i += 3,
                'r' if !ident(i) || (c[i - 1] == 'b' && !ident(i - 1)) => {
                    let hashes = c[i + 1..].iter().take_while(|&&h| h == '#').count();
                    if at(i + 1 + hashes) != '"' {
                        i += 1;
                        continue;
                    }
                    let start = i + 2 + hashes;
                    let mut end = start;
                    while end < c.len()
                        && !(c[end] == '"'
                            && c[end + 1..].iter().take_while(|&&h| h == '#').count() >= hashes)
                    {
                        end += 1;
                    }
                    out.push(c[start..end].iter().collect());
                    i = end + 1 + hashes;
                }
                '"' => {
                    i += 1;
                    let mut s = String::new();
                    while i < c.len() && c[i] != '"' {
                        if c[i] != '\\' {
                            s.push(c[i]);
                            i += 1;
                            continue;
                        }
                        let e = at(i + 1);
                        i += 2;
                        match e {
                            '\n' => {
                                while i < c.len() && c[i].is_whitespace() {
                                    i += 1;
                                }
                            }
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            '0' => s.push('\0'),
                            'x' => {
                                let hex: String = c[i..i + 2].iter().collect();
                                s.push(char::from(u8::from_str_radix(&hex, 16).unwrap()));
                                i += 2;
                            }
                            'u' => {
                                let close = i + c[i..].iter().position(|&d| d == '}').unwrap();
                                let hex: String = c[i + 1..close].iter().collect();
                                let code = u32::from_str_radix(&hex, 16).unwrap();
                                s.push(char::from_u32(code).unwrap());
                                i = close + 1;
                            }
                            other => s.push(other),
                        }
                    }
                    out.push(s);
                    i += 1;
                }
                _ => i += 1,
            }
        }
    }
}
