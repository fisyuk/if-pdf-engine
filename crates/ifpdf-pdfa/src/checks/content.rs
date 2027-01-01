//! The P3a-1a content pass.
//!
//! 1. A census of every page of the tree (`ifpdf_content::Interpreter::census_measured`, printed
//!    annotations) with a sink: the set of used — the found names of the categories XObject,
//!    Pattern, Font, ExtGState (T3) — and the annotations entered.
//! 2. The list of lexing streams with owners (T46, T47): the page's `/Contents`; forms and pattern
//!    cells from the set; all `/CharProcs` of a used Type 3; the `/G` form of the soft mask of a
//!    used `ExtGState`; the appearance of every annotation of `/Annots`, printed or not (`/AP /N`,
//!    all states; ISO 19005-2, 6.3.3: "without regard to any other keys and values in the
//!    annotation dictionary").
//! 3. Lexing — once per stream of the list: decompression `unpack`, the records
//!    `ifpdf_content::edit::each_operator` (operators, `q` depth, resource names, filters of inline
//!    images) and the T27 lexer over the same bytes.
//!
//! 4. The operand names of `gs`, `Do`, `Tf`, `scn`/`SCN` from the records of every stream of the
//!    list are resolved in the owner's `/Resources` (without the key — the page's) and go into the
//!    set and the list as found by the census; new streams are lexed in the same pass, each once. A
//!    pattern fill: its `/ExtGState` — into the set, the `/G` of its soft mask — into the list
//!    (T46, T50); the font `/Font` of a used `ExtGState` sets — into the set. The names and the
//!    Device operators of a stream are judged once per resource dictionary it is read with, also
//!    one met on a later page or through another font; a used resource met again leads to the
//!    streams read with that page's.
//!
//! 5. The P3a-2 colour facts (`facts`): the Device colour of streams by lexing and drawing, uses of
//!    colour objects with the stream masks, the `/CS` of groups, OPM, page transparency.
//!
//! 6. Font facts of P3b (`fonts`): shows of every font object, any visibility. A page where the
//!    census passed over hidden content gets a second one without optional content, for the fonts
//!    alone (ISO 19005-2, 6.9, NOTE 4).
//!
//! The result is [`Pass`]: it is taken by the rules P3a-1a, P3a-1b and P3a-2.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ifpdf_conform::{Cause, Limits, Place};
use ifpdf_content::edit::{OpRecord, OpTarget, each_operator};
use ifpdf_content::{
    Flow, Interpreter, Lookup, NoSink, Options, Paint, PaintKind, Pos, Scope, Sink, Span, StreamRef,
};
use ifpdf_cos::filter::Work;
use ifpdf_cos::{Body, Dict, ErrorKind, ObjId, Object};
use ifpdf_font::embed::UnshownStates;
use ifpdf_host::Cancel;
use ifpdf_model::{Category, Document, Page, Resources, Step, Value};

use super::fonts::{First, FontFacts, Show};
use super::marked::{Marked, Stack};
use super::objects::text;
use super::{Ctx, Found, Got, Shape, Silent, Stop, lex, unpack};
use crate::chain;
use crate::parts::Conformance;

mod facts;

pub(crate) use facts::{Colors, DEFAULTS, Defaults, Family, Spread, device_family};
use facts::{
    Families, Kept, Painter, Pending, Pendings, ResKey, SpaceKey, Watch, res_key, same_as,
    target_of,
};

/// The resource key of the used set: an indirect object; a direct value — the holder, the name and
/// the whole way inside the holder, the name its last step. One holder can have many values of one
/// name (the `/ExtGState` of each shading pattern, the resources of each Type 3 font): the way tells
/// them apart, and the name stands before it for the order of the findings.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Key {
    Object(ObjId),
    Direct(ObjId, Arc<[u8]>, Arc<[Step]>),
}

impl Key {
    /// The key of `value`: nothing but the value itself decides it.
    pub(crate) fn of(value: &Value) -> Key {
        if let Some(id) = value.id() {
            return Key::Object(id);
        }
        let way = value.path();
        let name = match way.last() {
            Some(Step::Key(key)) => key.name().shared(),
            _ => Arc::default(),
        };
        Key::Direct(value.holder(), name, way.into())
    }

    /// The place of the value: an indirect object — its number; a direct value — the holder and the
    /// whole way inside it.
    pub(crate) fn place(&self, page: Option<usize>) -> Place {
        let (object, key) = match self {
            Key::Object(id) => (*id, None),
            Key::Direct(holder, _, way) => (*holder, Some(crate::way::write(way))),
        };
        Place {
            page: page.and_then(|page| u32::try_from(page).ok()),
            object: Some(object),
            span: None,
            key,
        }
    }
}

/// Where a rule looks: what a [`Place`] is made of. The place itself is written only for a finding: a
/// way is as long as the file likes, and a check looks at many more values than it finds faults in.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Site<'k> {
    key: Option<&'k Key>,
    /// The object instead of that of `key`.
    object: Option<ObjId>,
    page: Option<usize>,
    /// Keys after the way of `key`.
    below: [Option<&'k [u8]>; 2],
}

impl<'k> Site<'k> {
    pub(crate) fn of(key: &'k Key, page: Option<usize>) -> Self {
        Self {
            key: Some(key),
            object: None,
            page,
            below: [None; 2],
        }
    }

    /// The object `id` itself.
    pub(crate) fn object(id: ObjId, page: Option<usize>) -> Self {
        Self {
            key: None,
            object: Some(id),
            page,
            below: [None; 2],
        }
    }

    /// The object `id` itself, on the same page.
    pub(crate) fn at(self, id: ObjId) -> Self {
        Self::object(id, self.page)
    }

    /// The same way with the number `id`, if there is one.
    pub(crate) fn numbered(self, id: Option<ObjId>) -> Self {
        Self {
            object: id.or(self.object),
            ..self
        }
    }

    /// The direct value at `name` of this one.
    pub(crate) fn below(self, name: &'k [u8]) -> Self {
        let below = match self.below {
            [None, _] => [Some(name), None],
            [first, _] => [first, Some(name)],
        };
        Self { below, ..self }
    }

    pub(crate) fn place(&self) -> Place {
        let mut place = self.key.map(|key| key.place(self.page)).unwrap_or_default();
        place.page = self.page.and_then(|page| u32::try_from(page).ok());
        place.object = self.object.or(place.object);
        for name in self.below.into_iter().flatten() {
            place.key = Some(crate::way::below(place.key.as_deref(), name));
        }
        place
    }
}

/// The stream owner for T47: a page (number from 1); a form, cell or appearance stream; the Type 3
/// font dictionary of `/CharProcs`.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Owner {
    Page(usize),
    Stream(ObjId),
    Font(Key),
}

/// A stream of the list: the page's `/Contents` (number from 1) or an object's stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Target {
    Contents(usize),
    Object(ObjId),
}

/// The kinds of a stream of the list — flags: by them the form rules select forms (T50).
///
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Kinds(u8);

impl Kinds {
    /// The page's `/Contents`.
    pub const CONTENTS: Kinds = Kinds(1);
    /// A form XObject.
    pub const FORM: Kinds = Kinds(2);
    /// A pattern cell.
    pub const CELL: Kinds = Kinds(4);
    /// A Type 3 `/CharProcs` glyph.
    pub const GLYPH: Kinds = Kinds(8);
    /// The `/G` of a soft mask.
    pub const MASK: Kinds = Kinds(16);
    /// An annotation appearance.
    pub const APPEARANCE: Kinds = Kinds(32);

    /// Whether the flags include at least one of `other`.
    pub fn any(self, other: Kinds) -> bool {
        self.0 & other.0 != 0
    }

    fn insert(&mut self, other: Kinds) {
        self.0 |= other.0;
    }
}

impl std::ops::BitOr for Kinds {
    type Output = Kinds;

    fn bitor(self, other: Kinds) -> Kinds {
        Kinds(self.0 | other.0)
    }
}

/// A stream of the list: the page where it was met first, the owners — whether each has its own
/// `/Resources` key — and the kinds.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Listed {
    pub page: usize,
    pub owners: BTreeMap<Owner, bool>,
    pub kinds: Kinds,
}

/// A resource of the used set: the value and the first page where the census or the lexing found it
/// (T53).
#[derive(Clone, Debug)]
pub(crate) struct Used {
    pub value: Value,
    pub page: usize,
}

/// What a used resource leads to: a stream of the list with its owner, whether that has its own
/// `/Resources`, and the kind; the glyph streams of a Type 3 font, its key and the same of its
/// `/Resources`; a further resource (the `/ExtGState` of a shading pattern, the font of a state).
#[derive(Clone, Debug)]
enum Lead {
    Stream(Target, Owner, bool, Kinds),
    Glyphs(Arc<[ObjId]>, Key, bool),
    Resource(Category, Value),
}

/// The steps of following `leads`: one, and one for each stream or resource.
fn steps(leads: &[Lead]) -> u64 {
    let each = leads.iter().map(|lead| match lead {
        Lead::Glyphs(glyphs, ..) => glyphs.len(),
        _ => 1,
    });
    1 + u64::try_from(each.sum::<usize>()).unwrap_or(u64::MAX - 1)
}

/// A stream and the resource dictionary it is read with; `None` — the owner's own could not be
/// read.
type Pair = (Target, Option<ResKey>);

/// An item of the walk of used resources met again: a used resource, whose leads are
/// followed; a judged pair and the list of the resources its names gave, by its number.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Visit {
    Resource(Category, Key),
    Pair(Pair),
    List(usize),
    /// An annotation listed on an earlier page too ([`Pass::known`]).
    Annotation(ObjId),
}

/// The used resources that lead somewhere, by the names of a stream, in order.
type Children = Arc<Vec<(Category, Key)>>;

/// The lists of judged pairs, an equal one kept once under its number: k streams that draw the same
/// m resources cost a page `k + 2m` steps, not `k * m`. The number is what the walk remembers:
/// comparing the lists themselves would be work outside the budget.
#[derive(Debug, Default)]
struct Lists {
    numbers: BTreeMap<Children, usize>,
    lists: Vec<Children>,
}

impl Lists {
    fn number(&mut self, children: Vec<(Category, Key)>) -> usize {
        let children = Arc::new(children);
        let next = self.lists.len();
        let number = *self.numbers.entry(children.clone()).or_insert(next);
        if number == next {
            self.lists.push(children);
        }
        number
    }
}

/// The appearances of an annotation dictionary, read once per object.
#[derive(Clone, Debug, Default)]
struct Appearances {
    leads: Arc<[Lead]>,
    /// `/F` has Print and no Hidden, and the dictionary or an appearance stream has `/OC`: the census
    /// may pass over it by optional content.
    layered: bool,
    /// The same `/F`, and `/AP /N` is a dictionary of states that leads to a stream.
    states: bool,
}

/// What one dictionary of appearance states leads to, kept once for all the annotations that name it.
#[derive(Clone, Debug)]
struct States {
    leads: Arc<[Lead]>,
    /// `/N` is a dictionary, not a stream.
    dictionary: bool,
    /// An appearance stream has `/OC`.
    layered: bool,
}

/// The annotations met, by the number of the object.
#[derive(Debug, Default)]
struct Known {
    annotations: BTreeMap<ObjId, Appearances>,
    /// The dictionaries of states: `/N` with a number (`false`), a direct `/N` of an `/AP` with one
    /// (`true`).
    states: BTreeMap<(ObjId, bool), States>,
    /// The states not shown that went through a second census.
    unshown: UnshownStates,
}

/// An annotation dictionary of the `/Annots` of one page.
struct Listing {
    /// The index in `/Annots`.
    index: usize,
    id: Option<ObjId>,
    layered: bool,
    /// [`Appearances::states`].
    states: bool,
    /// The leads of a dictionary met for the first time; `None` — [`Pass::known`] has them from an
    /// earlier page.
    leads: Option<Arc<[Lead]>>,
}

/// The `/Annots` of one page.
#[derive(Default)]
struct Annots {
    listed: Vec<Listing>,
    /// Items that are null or refer to a null or undefined object (ISO 32000-1, 7.3.10).
    nulls: usize,
    /// The page is not read to the end: the reason.
    cut: Option<Stop>,
}

/// A stream to judge with one resource dictionary; `Err` — the owner's own could not be read.
///
struct Read<'r> {
    target: Target,
    resources: Result<Resources<'r>, Stop>,
}

/// The first place and the number of places of one lexing fact.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Hit {
    pub first: Option<Span>,
    pub count: u64,
    /// The page whose resource dictionary made the first place a fault; `None` — a fault of the
    /// stream itself, on whatever page ([`Listed::page`]).
    pub page: Option<usize>,
}

impl Hit {
    fn add(&mut self, span: Span) {
        if self.first.is_none() {
            self.first = Some(span);
        }
        self.count += 1;
    }
}

/// Why the lexing rules of a stream were not decided.
#[derive(Debug)]
pub(crate) enum Halt {
    /// Decompression failed: all the stream's lexing rules.
    Unpack(Stop),
    /// The step budget is exhausted: all the stream's lexing rules (`Engine`).
    Budget,
    /// A cut-off token or an operand parse error (`Unsupported`): the records before it are
    /// checked; the rules other than T27 — `File`.
    Broken,
    /// Other `each_operator` errors: `Limit` (and the name search step limit) — `Engine`, otherwise
    /// — `File`; all the stream's lexing rules.
    Failed(Stop),
}

/// The lexing result of a stream.
#[derive(Debug, Default)]
pub(crate) struct Lexis {
    /// `each_operator` records.
    pub records: u64,
    /// An operator outside Table A.1 of ISO 32000-1 (`BX`/`EX` do not exempt).
    pub unknown: Hit,
    /// `q` deeper than 28 (T43).
    pub deep: Hit,
    /// A resource name operand (T47).
    pub refs: Hit,
    /// An inline image filter not among those allowed for the part (T45).
    pub filters: Hit,
    /// The intent — an `ri` operand or the `/Intent` of an inline image — outside the four names.
    pub intent: Hit,
    /// The `/I` (`/Interpolate`) of an inline image is not `false` (T45).
    pub interpolate: Hit,
    /// The `/BPC` of a non-mask inline image outside the part's list.
    pub bits: Hit,
    /// The `/BPC` of an inline mask (`/IM true`) is not 1.
    pub mask_bits: Hit,
    /// Part 1: the `/F` of an inline image names JPXDecode (T52).
    pub jpx: Hit,
    /// Device operators and `cs`/`CS`/`BI` with a Device name — by the families Gray, RGB,
    /// CMYK.
    pub device: Families<Hit>,
    /// T53: the resource names of a stream (category, name) — before resolution; empty after it.
    pub names: BTreeSet<(Category, Vec<u8>)>,
    /// T53: the name resolution refused — the P3a-1b dictionary rules are not decided.
    pub unresolved: Option<Stop>,
    /// T27: the lexer result over the joined bytes; the starts of the `/Contents` parts in them.
    pub scan: lex::Scan,
    pub bases: Vec<usize>,
    pub halt: Option<Halt>,
}

/// The pass result.
#[derive(Debug, Default)]
pub(crate) struct Pass {
    /// The used set (T3, T53): the value and the first page.
    pub used: BTreeMap<(Category, Key), Used>,
    /// The list of lexing streams (T46).
    pub streams: BTreeMap<Target, Listed>,
    /// The lexing of the streams of the list.
    pub lexis: BTreeMap<Target, Lexis>,
    /// A page census refusal: the number, the reason, the kind.
    pub cut: Vec<(usize, String, Cause)>,
    /// Streams that went through lexing.
    pub lexed: usize,
    /// The appearances of the annotation objects met: an `/Annots` array of N references to one
    /// annotation is parsed once, a later page walks what it leads to.
    known: Known,
    /// Pages with null items in `/Annots`: the number and the count (`conform.null_item`).
    pub nulls: Vec<(usize, usize)>,
    /// The resource names of each lexed stream (T53), kept for the dictionaries it is read with
    /// later.
    named: BTreeMap<Target, BTreeSet<(Category, Vec<u8>)>>,
    /// The pairs of a stream and the dictionary it is read with: queued — `None`, judged — the
    /// number in `lists` of the used resources its names gave.
    pairs: BTreeMap<Pair, Option<usize>>,
    lists: Lists,
    /// What each used resource leads to.
    leads: BTreeMap<(Category, Key), Arc<[Lead]>>,
    /// The glyph streams of each indirect `/CharProcs`, by its number: many fonts can name one.
    glyphs: BTreeMap<ObjId, Arc<[ObjId]>>,
    /// The owners of the streams of the list beyond the first of each.
    shared: Kept,
    /// Some stream other than a `/Contents` is read with the resources of a page: a used resource
    /// met again is walked for the streams read with the page's.
    borrowed: bool,
    /// The used resources walked, or first found, with the page resources `walk_key`: the walk
    /// from one resource with one page dictionary gives the same pairs.
    walked: BTreeSet<Visit>,
    walk_key: Option<ResKey>,
    /// Lexed streams without names and Device operators: no dictionary gives them a fact, so a new
    /// one is not queued.
    inert: BTreeSet<Target>,
    /// The P3a-2 colour facts.
    pub colors: Colors,
    /// Font facts of P3b.
    pub fonts: FontFacts,
    /// Marked content of a level A part.
    pub marked: Marked,
    /// The marked content of the second censuses: only whether text is covered is taken from it.
    shadow: Marked,
}

/// The P3a-1a rules of part `number` (without T27).
pub(crate) fn own_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &["6.2.10-1", "6.1.12-8", "6.1.10-2"]
    } else {
        &["6.2.2-1", "6.1.13-8", "6.2.2-2", "6.1.10-1"]
    }
}

/// The T27 rules of part `number`: hexadecimal strings and the token limits of line 10, except the
/// number of objects.
pub(crate) fn t27_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.1.6-1", "6.1.6-2", "6.1.12-1", "6.1.12-2", "6.1.12-3", "6.1.12-4", "6.1.12-5",
            "6.1.12-6",
        ]
    } else {
        &[
            "6.1.6-1", "6.1.6-2", "6.1.13-1", "6.1.13-2", "6.1.13-3", "6.1.13-4", "6.1.13-5",
        ]
    }
}

/// The P3a-1b rules of part `number`: graphics dictionaries, intents, inline image keys.
///
pub(crate) fn graphics_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.2.8-1", "6.2.8-2", "6.2.9-1", "6.2.4-1", "6.2.4-2", "6.2.4-3", "6.2.4-4", "6.2.4-5",
            "6.2.5-1", "6.2.6-1", "6.2.7-1", "6.4-1", "6.4-2", "6.4-3", "6.4-4", "6.4-5", "6.4-6",
            "5.1-1",
        ]
    } else {
        &[
            "6.2.5-1", "6.2.5-2", "6.2.5-3", "6.2.5-4", "6.2.5-5", "6.2.5-6", "6.2.6-1", "6.2.8-1",
            "6.2.8-2", "6.2.8-3", "6.2.8-4", "6.2.8-5", "6.2.9-1", "6.2.9-2", "6.2.9-3",
            "6.2.10-1",
        ]
    }
}

/// The P3a-2 rules of part `number`: colour.
pub(crate) fn color_rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.1.12-9",
            "6.2.3.2-1",
            "6.2.3.2-2",
            "6.2.3.3-1",
            "6.2.3.3-2",
            "6.2.3.3-3",
        ]
    } else {
        &[
            "6.1.13-9",
            "6.2.4.2-1",
            "6.2.4.2-2",
            "6.2.4.3-2",
            "6.2.4.3-3",
            "6.2.4.3-4",
            "6.2.4.4-1",
            "6.2.4.4-2",
            "6.2.8.3-1",
            "6.2.8.3-2",
            "6.2.8.3-3",
            "6.2.8.3-4",
            "6.2.8.3-5",
            "6.2.10-2",
        ]
    }
}

/// The pass gate: the check has a P3a-1a, P3a-1b or P3a-2 rule of part `number` (`wants` — by the
/// id tail). T27 does not start the pass.
pub(crate) fn gated(number: u8, wants: impl Fn(&str) -> bool) -> bool {
    own_rules(number)
        .iter()
        .chain(graphics_rules(number))
        .chain(color_rules(number))
        .chain(super::fonts::rules(number))
        .any(|tail| wants(tail))
}

/// The pass over document `cx` and the P3a-1a rules by its result. No P3a-1a or P3a-1b rule runs in
/// this check — there is no pass.
pub(crate) fn run(cx: &mut Ctx<'_>, limits: &Limits) {
    let wants = |cx: &Ctx<'_>, tail: &str| cx.id(tail).is_some_and(|id| cx.out.wants(id));
    if !gated(cx.number, |tail| wants(cx, tail))
        && !super::unicode::rules(cx.number, cx.level)
            .iter()
            .any(|tail| wants(cx, tail))
    {
        return;
    }
    let mut meter = Meter {
        budget: &mut cx.budget,
        work: &mut cx.work,
        cancel: &cx.cancel,
    };
    let pass = timed(
        cx.doc,
        cx.number,
        cx.level,
        limits,
        Caps::of(limits),
        &mut meter,
        None,
    );
    let judges: [&dyn Fn(&mut Ctx<'_>); 5] = [
        &|cx| judge(cx, &pass, limits),
        &|cx| super::graphics::run(cx, &pass),
        &|cx| {
            super::color::run(cx, &pass);
        },
        &|cx| {
            super::fonts::run(cx, &pass);
        },
        &|cx| super::unicode::run(cx, &pass),
    ];
    for judge in judges {
        if cx.stopped() {
            return;
        }
        judge(cx);
    }
}

/// The pass's 'unchecked': one entry per pair 'rule, reason' — the first reason and the number of
/// refusals: the report does not grow with the number of streams.
#[derive(Default)]
pub(crate) struct Skipped(BTreeMap<(&'static str, Cause), (String, usize)>);

impl Skipped {
    pub(crate) fn add(
        &mut self,
        rule: &'static str,
        reason: impl FnOnce() -> String,
        cause: Cause,
    ) {
        self.0
            .entry((rule, cause))
            .or_insert_with(|| (reason(), 0))
            .1 += 1;
    }

    pub(crate) fn emit(self, cx: &mut Ctx<'_>) {
        for ((rule, cause), (reason, count)) in self.0 {
            let reason = if count > 1 {
                format!("{reason}; such refusals: {count}")
            } else {
                reason
            };
            cx.unchecked(rule, reason, cause);
        }
    }
}

/// The limit of open arrays and dictionaries of the T27 lexer in a content stream: the call's
/// operand nesting limit, not more than that of the document, plus one — not shorter than
/// `each_operator`.
fn content_depth(limits: &Limits, document: usize) -> usize {
    let operands = limits.content.operands.depth;
    operands.min(document).saturating_add(1)
}

/// Findings and 'unchecked' by the result of the pass.
fn judge(cx: &mut Ctx<'_>, pass: &Pass, limits: &Limits) {
    let number = cx.number;
    let lexical: Vec<&str> = own_rules(number)
        .iter()
        .chain(t27_rules(number))
        .copied()
        .collect();
    for (page, count) in &pass.nulls {
        if cx.stopped() {
            return;
        }
        cx.out.note(
            ifpdf_conform::NULL_ITEM,
            format!("page {page}: null items of /Annots passed over: {count}"),
        );
    }
    let mut skipped = Skipped::default();
    for (page, reason, cause) in &pass.cut {
        for rule in &lexical {
            skipped.add(rule, || format!("{reason} (page {page})"), *cause);
        }
    }
    let doc = cx.doc;
    let one = number == 1;
    let (op_rule, q_rule, inline_rule) = if one {
        ("6.2.10-1", "6.1.12-8", "6.1.10-2")
    } else {
        ("6.2.2-1", "6.1.13-8", "6.1.10-1")
    };
    // T47: an owner without its own `/Resources` — the first stream with references.
    let mut owners: BTreeMap<&Owner, (Target, Span, usize)> = BTreeMap::new();
    for (target, lexis) in &pass.lexis {
        if cx.stopped() {
            return;
        }
        let Some(listed) = pass.streams.get(target) else {
            continue;
        };
        let at = |span: Span| place(doc, *target, listed.page, &lexis.bases, span);
        for (rule, hit, what) in [
            (
                op_rule,
                lexis.unknown,
                "operator outside Table A.1 of ISO 32000-1",
            ),
            (q_rule, lexis.deep, "q nested deeper than 28"),
            (
                inline_rule,
                lexis.filters,
                "inline image filter is not allowed",
            ),
        ] {
            if let Some(span) = hit.first {
                cx.fail(
                    rule,
                    at(span),
                    format!("{what}; places in the stream: {}", hit.count),
                );
            }
        }
        if let Some(span) = lexis.refs.first {
            for (owner, own) in &listed.owners {
                if !own {
                    owners.entry(owner).or_insert((*target, span, listed.page));
                }
            }
        }
        t27(cx, *target, listed.page, lexis);
        if let Some(at) = lexis.scan.deep {
            for rule in t27_rules(number) {
                skipped.add(
                    rule,
                    || {
                        format!(
                            "content stream {}: nesting of arrays and dictionaries over the limit {} (byte {at})",
                            describe(*target),
                            content_depth(limits, doc.store().limits().depth)
                        )
                    },
                    Cause::Engine,
                );
            }
        }
        match &lexis.halt {
            None => {}
            Some(Halt::Unpack(stop) | Halt::Failed(stop)) => {
                for rule in &lexical {
                    skipped.add(rule, || stop.reason.clone(), stop.cause);
                }
            }
            Some(Halt::Budget) => {
                for rule in &lexical {
                    skipped.add(
                        rule,
                        || "lexis of content streams: over the step cap".to_owned(),
                        Cause::Engine,
                    );
                }
            }
            Some(Halt::Broken) => {
                for rule in own_rules(number) {
                    skipped.add(
                        rule,
                        || {
                            format!(
                                "content stream {}: truncated token or operand",
                                describe(*target)
                            )
                        },
                        Cause::File,
                    );
                }
            }
        }
    }
    skipped.emit(cx);
    if !one {
        for (owner, (target, span, page)) in owners {
            let bases = pass
                .lexis
                .get(&target)
                .map(|lexis| lexis.bases.as_slice())
                .unwrap_or_default();
            let what = match owner {
                Owner::Page(_) => "page",
                Owner::Stream(_) => "stream",
                Owner::Font(_) => "Type 3 font",
            };
            cx.fail(
                "6.2.2-2",
                place(doc, target, page, bases, span),
                format!("{what} has no /Resources of its own, but the stream refers to resources"),
            );
        }
    }
}

/// The place of a finding: the page; the stream (`ObjId`, for `/Contents` — the page); `span` —
/// offsets in the joined bytes of the stream (the `/Contents` parts joined by LF).
pub(crate) fn place(
    doc: &Document,
    target: Target,
    page: usize,
    bases: &[usize],
    span: Span,
) -> Place {
    let object = match target {
        Target::Contents(number) => doc
            .page(number)
            .and_then(Result::ok)
            .and_then(|page| page.id()),
        Target::Object(id) => Some(id),
    };
    Place {
        page: u32::try_from(page).ok(),
        object,
        span: Some(flat(bases, span.from)..flat(bases, span.to)),
        key: None,
    }
}

pub(crate) fn describe(target: Target) -> String {
    match target {
        Target::Contents(page) => format!("/Contents of page {page}"),
        Target::Object(id) => format!("{} {} R", id.num, id.r#gen),
    }
}

/// T27 by the result of the stream lexer: one finding per rule and stream, the first place and the
/// number of places (`file::values` — the same thresholds for object bodies).
fn t27(cx: &mut Ctx<'_>, target: Target, page: usize, lexis: &Lexis) {
    let one = cx.number == 1;
    let scan = &lexis.scan;
    let (ints, reals, strings, names) = if one {
        ("6.1.12-1", "6.1.12-2", "6.1.12-3", "6.1.12-4")
    } else {
        ("6.1.13-1", "6.1.13-2", "6.1.13-3", "6.1.13-4")
    };
    let max_string = if one { 65_535 } else { 32_767 };
    let big = |value: f64| {
        if one {
            value.abs() > 32_767.0
        } else {
            value.abs() > 3.403e38
        }
    };
    let small = |value: f64| !one && value != 0.0 && value.abs() < 1.175e-38;
    let mut found: Vec<(&str, Vec<usize>, &str)> = vec![
        (
            "6.1.6-1",
            scan.hex_odd.clone(),
            "odd number of digits in a hexadecimal string",
        ),
        (
            "6.1.6-2",
            scan.hex_bad.clone(),
            "character outside 0–9, A–F in a hexadecimal string",
        ),
        (
            ints,
            scan.int_bad.clone(),
            "integer outside [-2³¹, 2³¹ − 1]",
        ),
        (
            reals,
            scan.reals
                .iter()
                .filter(|(_, value)| big(*value))
                .map(|(at, _)| *at)
                .collect(),
            "real outside the limit",
        ),
        (
            strings,
            scan.strings
                .iter()
                .filter(|(_, length)| *length > max_string)
                .map(|(at, _)| *at)
                .collect(),
            "string longer than the limit",
        ),
        (
            names,
            scan.names.iter().map(|(at, _)| *at).collect(),
            "name longer than 127 bytes",
        ),
    ];
    if one {
        found.push((
            "6.1.12-5",
            scan.arrays.iter().map(|(at, _)| *at).collect(),
            "array longer than 8 191 elements",
        ));
        found.push((
            "6.1.12-6",
            scan.dicts.iter().map(|(at, _)| *at).collect(),
            "dictionary larger than 4 095 pairs",
        ));
    } else {
        found.push((
            "6.1.13-5",
            scan.reals
                .iter()
                .filter(|(_, value)| small(*value))
                .map(|(at, _)| *at)
                .collect(),
            "real closer to 0 than 1.175·10⁻³⁸",
        ));
    }
    let object = match target {
        Target::Contents(number) => cx
            .doc
            .page(number)
            .and_then(Result::ok)
            .and_then(|page| page.id()),
        Target::Object(id) => Some(id),
    };
    for (rule, offsets, what) in found {
        let Some(&first) = offsets.first() else {
            continue;
        };
        cx.fail(
            rule,
            Place {
                page: u32::try_from(page).ok(),
                object,
                span: Some(first..first + 1),
                key: None,
            },
            format!(
                "{what} in content stream {}; places: {}",
                describe(target),
                offsets.len()
            ),
        );
    }
}

/// The work accounting of a call: the remaining steps and the decompression budget (`Ctx::budget`,
/// `Ctx::work`).
pub(crate) struct Meter<'m> {
    pub budget: &'m mut u64,
    pub work: &'m mut Work,
    /// The cancel flag of the check (`Ctx::cancel`).
    pub cancel: &'m Cancel,
}

impl Meter<'_> {
    /// As [`Ctx::spend`]: once the check is cancelled both budgets are empty.
    fn spend(&mut self, steps: u64) -> bool {
        if self.cancel.is_cancelled() {
            *self.budget = 0;
            *self.work = Work::new(0);
            return false;
        }
        match self.budget.checked_sub(steps) {
            Some(left) => {
                *self.budget = left;
                true
            }
            None => {
                *self.budget = 0;
                false
            }
        }
    }

    /// Write off `bytes` of decompressed data from the budget.
    fn charge(&mut self, bytes: usize) {
        *self.work = Work::new(self.work.left().saturating_sub(bytes));
    }
}

/// The census of pages, the list of streams and their lexing (of part `number`).
#[cfg(test)]
pub(crate) fn pass(doc: &Document, number: u8, limits: &Limits, meter: &mut Meter<'_>) -> Pass {
    timed(
        doc,
        number,
        Conformance::B,
        limits,
        Caps::of(limits),
        meter,
        None,
    )
}

/// [`pass`] of part 2 with the bounds `caps`.
#[cfg(test)]
pub(crate) fn capped(doc: &Document, limits: &Limits, meter: &mut Meter<'_>, caps: Caps) -> Pass {
    timed(doc, 2, Conformance::B, limits, caps, meter, None)
}

/// The most of what a pass holds in memory, parts of the items a page may read. Past one of them
/// the page is cut.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Caps {
    /// The records of colours selected in another stream ([`Pendings`]), of one census of a page.
    pub paints: usize,
    /// The owners of the streams of the list beyond the first of each, of a document: fonts that
    /// share a `/CharProcs` make the product of fonts and glyphs.
    pub owners: usize,
    /// The pairs of a stream or a used object and a resource dictionary, of a document
    /// ([`Colors::kept`]).
    pub pairs: usize,
}

impl Caps {
    fn of(limits: &Limits) -> Self {
        let items = limits.content.items;
        Self {
            paints: items / 16,
            owners: items / 4,
            pairs: items,
        }
    }
}

/// The time of one page: the pass — the census with a sink, list replenishment, decompression,
/// records with facts, the T27 lexer; the base — the census without a sink and the `each_operator`
/// records without facts over the same streams.
#[derive(Clone, Copy, Debug, Default)]
pub struct PageTime {
    /// Page number from 1.
    pub page: usize,
    /// Streams that entered the list for the first time on the page.
    pub streams: usize,
    pub census: Duration,
    pub list: Duration,
    pub unpack: Duration,
    pub lex: Duration,
    pub t27: Duration,
    /// T53 name resolution.
    pub names: Duration,
    pub base_census: Duration,
    pub base_ops: Duration,
}

impl PageTime {
    /// The page pass.
    pub fn ours(&self) -> Duration {
        self.census + self.list + self.unpack + self.lex + self.t27 + self.names
    }

    /// The page base.
    pub fn base(&self) -> Duration {
        self.base_census + self.base_ops
    }

    fn keep_min(&mut self, other: &PageTime) {
        for (mine, theirs) in [
            (&mut self.census, other.census),
            (&mut self.list, other.list),
            (&mut self.unpack, other.unpack),
            (&mut self.lex, other.lex),
            (&mut self.t27, other.t27),
            (&mut self.names, other.names),
            (&mut self.base_census, other.base_census),
            (&mut self.base_ops, other.base_ops),
        ] {
            *mine = (*mine).min(theirs);
        }
    }
}

/// Document pass time: the pages of the pass and of the base, the P3a-1b rules by the result of
/// the pass.
#[derive(Clone, Debug, Default)]
pub struct ContentTimes {
    pub pages: Vec<PageTime>,
    /// The P3a-1b rules (`graphics`) by the result of the pass, per file.
    pub graphics: Duration,
    /// The P3a-2 rules (`color`) by the result of the pass, per file.
    pub color: Duration,
    /// Font judges of P3b (`fonts`) after the pass, per file.
    pub fonts: Duration,
}

/// Pass time over the pages of a document of part `part`, of the base and of the rules of P3a-1b
/// and P3a-2: the best of three for each share. Limits are the defaults, as in `check`; rule
/// findings are dropped ([`Silent`]).
///
pub fn times(doc: &Document, part: &ifpdf_conform::Part) -> ContentTimes {
    let number = crate::parts::number(part).unwrap_or(2);
    let level = crate::parts::conformance(part);
    let limits = Limits::default();
    let mut best = ContentTimes::default();
    for round in 0..3 {
        let mut silent = Silent;
        let mut cx = Ctx {
            doc,
            number,
            level,
            cancel: Cancel::new(),
            out: &mut silent,
            budget: limits.ceiling.items,
            work: Work::new(usize::try_from(limits.ceiling.decoded).unwrap_or(usize::MAX)),
            catalog: None,
            found: Found::default(),
            shape: Shape::default(),
            intent: None,
            nest: crate::checks::Nest::outer(&limits),
            ends: crate::chain::Ends::default(),
        };
        let mut meter = Meter {
            budget: &mut cx.budget,
            work: &mut cx.work,
            cancel: &cx.cancel,
        };
        let mut pages = Vec::new();
        let pass = timed(
            doc,
            number,
            level,
            &limits,
            Caps::of(&limits),
            &mut meter,
            Some(&mut pages),
        );
        base(doc, &limits, &mut pages);
        let start = Instant::now();
        super::graphics::run(&mut cx, &pass);
        let graphics = start.elapsed();
        let start = Instant::now();
        super::color::run(&mut cx, &pass);
        let color = start.elapsed();
        let start = Instant::now();
        super::fonts::run(&mut cx, &pass);
        let fonts = start.elapsed();
        if round == 0 {
            best.pages = pages.into_iter().map(|(time, _)| time).collect();
            best.graphics = graphics;
            best.color = color;
            best.fonts = fonts;
        } else {
            for (kept, (time, _)) in best.pages.iter_mut().zip(&pages) {
                kept.keep_min(time);
            }
            best.graphics = best.graphics.min(graphics);
            best.color = best.color.min(color);
            best.fonts = best.fonts.min(fonts);
        }
    }
    best
}

/// The comparison base: the census without a sink and the records without facts over the streams of
/// the page.
fn base(doc: &Document, limits: &Limits, pages: &mut [(PageTime, Vec<Target>)]) {
    let options = Options {
        limits: limits.content,
        annotations: ifpdf_model::AnnotationChoice::Print,
        ..Options::default()
    };
    let Ok(read) = Interpreter::new(doc, options) else {
        return;
    };
    let interpreter = read.value;
    for (time, targets) in pages.iter_mut() {
        let Some(Ok(page)) = doc.page(time.page) else {
            continue;
        };
        let start = Instant::now();
        let _census = interpreter.census_measured(&page, &mut NoSink);
        time.base_census = start.elapsed();
        let start = Instant::now();
        for target in targets.iter() {
            let op_target = match target {
                Target::Contents(_) => OpTarget::Page(&page),
                Target::Object(id) => OpTarget::Stream(*id),
            };
            let _records = each_operator(doc, op_target, &mut |_| true);
        }
        time.base_ops = start.elapsed();
    }
}

/// The pass; `times` — the time of the pages and their new streams (check 5).
fn timed(
    doc: &Document,
    number: u8,
    level: Conformance,
    limits: &Limits,
    caps: Caps,
    meter: &mut Meter<'_>,
    mut times: Option<&mut Vec<(PageTime, Vec<Target>)>>,
) -> Pass {
    let mut pass = Pass {
        shared: Kept::up_to(caps.owners),
        ..Pass::default()
    };
    pass.colors.kept = Kept::up_to(caps.pairs);
    // Level facts: a level B pass keeps none of them.
    pass.fonts.keep_raw = level != Conformance::B;
    pass.fonts.keep_bare = level == Conformance::A;
    pass.marked.on = level == Conformance::A;
    pass.shadow.on = pass.marked.on;
    let mut interpreter: Option<Interpreter<'_>> = None;
    for page_number in 1..=doc.page_count() {
        if meter.cancel.is_cancelled() {
            break;
        }
        let page = match doc.page(page_number) {
            Some(Ok(page)) => page,
            Some(Err(error)) => {
                pass.cut.push((
                    page_number,
                    format!("page {page_number}: {}", error.kind.code()),
                    Cause::File,
                ));
                continue;
            }
            None => break,
        };
        let options = Options {
            limits: ifpdf_content::Limits {
                items: limits
                    .content
                    .items
                    .min(usize::try_from(*meter.budget).unwrap_or(usize::MAX)),
                decoded: limits.content.decoded.min(meter.work.left()),
                ..limits.content
            },
            annotations: ifpdf_model::AnnotationChoice::Print,
            ..Options::default()
        };
        if interpreter
            .as_ref()
            .is_none_or(|current| *current.options() != options)
        {
            interpreter = match Interpreter::new(doc, options) {
                Ok(mut read) => {
                    read.value.set_cancel(meter.cancel.clone());
                    Some(read.value)
                }
                Err(error) => {
                    pass.cut.push((
                        page_number,
                        format!("document layers: {}", error.kind.code()),
                        Cause::File,
                    ));
                    None
                }
            };
        }
        pass.marked.allowance = *meter.budget;
        pass.marked.steps = 0;
        let parents = pass.marked.on.then(|| {
            let parents = page.dict().get(b"StructParents");
            parents.and_then(|key| chain::read(doc, key)?.int())
        });
        let mut annots = annotations(doc, &page, &mut pass.known, meter);
        // The interpreter's own list, but for a page with null items, which it refuses; the list
        // without them refuses more itself (an annotation without a usable `/Subtype`).
        let mut given = None;
        if annots.nulls > 0 && !meter.cancel.is_cancelled() {
            pass.nulls.push((page_number, annots.nulls));
            let read = page.annotations_without_nulls(ifpdf_model::Purpose::Print);
            let list = match read {
                Ok(read) => {
                    if read.value.iter().any(|annotation| annotation.no_field()) {
                        annots.cut.get_or_insert(Stop {
                            reason: "annotations: a widget without a field is not drawn".to_owned(),
                            cause: Cause::File,
                        });
                    }
                    read.value
                }
                Err(error) => {
                    annots.cut.get_or_insert(Stop {
                        reason: format!("annotations: {} ({error})", error.kind.code()),
                        cause: Cause::File,
                    });
                    Vec::new()
                }
            };
            given = Some(Arc::new(list));
        }
        if let Some(stop) = annots.cut.take() {
            pass.cut.push((page_number, stop.reason, stop.cause));
        }
        let marks = parents
            .map(|parents| Stack::new(doc, number, page.resources(), parents, &mut pass.marked));
        let mut sink = Collect {
            text: Text {
                marks,
                used: &mut pass.used,
                page: page_number,
                fresh: Vec::new(),
                fonts: &mut pass.fonts,
                again: false,
            },
            hidden: false,
            entered: BTreeSet::new(),
            painter: Painter {
                doc,
                number,
                page: page_number,
                page_resources: page.resources(),
                colors: &mut pass.colors,
                pending: Pendings::up_to(caps.paints),
                unselected: BTreeMap::new(),
                mask_depth: 0,
                watch: Watch::Shown,
            },
        };
        let mut time = PageTime {
            page: page_number,
            ..PageTime::default()
        };
        let start = Instant::now();
        let mut whole = false;
        if let Some(interpreter) = &interpreter {
            let result = match &given {
                Some(list) => interpreter.census_measured_with(&page, list.clone(), &mut sink),
                None => interpreter.census_measured(&page, &mut sink),
            };
            let marked = sink.text.steps();
            match census_paid(page_number, result, marked, meter) {
                Ok(()) => whole = true,
                Err(cut) => pass.cut.push(cut),
            }
        }
        let Collect {
            text: Text { mut fresh, .. },
            hidden,
            entered,
            painter:
                Painter {
                    pending,
                    unselected,
                    ..
                },
        } = sink;
        // Content that is not shown is judged as shown content: what is hidden by layers — part 1
        // forbids optional content — and the states of the printed annotations that are not in
        // effect. The glyphs and the initial colour come from execution alone.
        //
        let passed = annots
            .listed
            .iter()
            .any(|item| item.layered && !entered.contains(&item.index));
        let layers = number != 1 && (hidden || passed);
        let mut unshown = Unshown::default();
        if whole {
            let list = states(doc, &page, &annots, given.as_ref(), &mut pass.known, meter);
            match list {
                Ok(Some(list)) => given = Some(list),
                Ok(None) if !layers => whole = false,
                Ok(None) => {}
                Err(stop) => {
                    pass.cut.push((page_number, stop.reason, stop.cause));
                    whole = layers;
                }
            }
        }
        if whole {
            pass.shadow.allowance = *meter.budget;
            pass.shadow.steps = 0;
            let options = Options {
                limits: ifpdf_content::Limits {
                    items: options
                        .limits
                        .items
                        .min(usize::try_from(*meter.budget).unwrap_or(usize::MAX)),
                    decoded: options.limits.decoded.min(meter.work.left()),
                    ..options.limits
                },
                ..options
            };
            let marks = parents.map(|parents| {
                Stack::new(doc, number, page.resources(), parents, &mut pass.shadow)
            });
            // The colours apart from those of the shown content, the `/Default*` parsed once.
            pass.colors.lend(&mut unshown.colors);
            let mut sink = Collect {
                text: Text {
                    marks,
                    used: &mut pass.used,
                    page: page_number,
                    fresh: Vec::new(),
                    fonts: &mut pass.fonts,
                    again: true,
                },
                hidden: false,
                entered: BTreeSet::new(),
                painter: Painter {
                    doc,
                    number,
                    page: page_number,
                    page_resources: page.resources(),
                    colors: &mut unshown.colors,
                    pending: Pendings::up_to(caps.paints),
                    unselected: BTreeMap::new(),
                    mask_depth: 0,
                    watch: Watch::Nothing,
                },
            };
            let shown = unlayered(doc, options, meter.cancel);
            let result = match &given {
                Some(list) => shown.census_measured_with(&page, list.clone(), &mut sink),
                None => shown.census_measured(&page, &mut sink),
            };
            let marked = sink.text.steps();
            fresh.append(&mut sink.text.fresh);
            unshown.pending = sink.painter.pending;
            unshown.unselected = sink.painter.unselected;
            unshown.colors.lend(&mut pass.colors);
            if let Err(cut) = census_paid(page_number, result, marked, meter) {
                pass.cut.push(cut);
            }
            // Text of an unknown cover: the rules by the cover are not decided.
            if let Some(cut) = &pass.shadow.cut {
                pass.marked.cut.get_or_insert_with(|| cut.clone());
            }
        }
        time.census = start.elapsed();
        let start = Instant::now();
        // The walk from one used resource depends on the page dictionary alone.
        let walk_key = Some(res_key(page.resources()));
        if pass.walk_key != walk_key {
            pass.walked.clear();
            pass.walk_key = walk_key;
        }
        let paid = unshown_transparency(page_number, &annots, &pass.known, &mut pass.colors, meter);
        let mut list = List {
            doc,
            number,
            page: page_number,
            page_resources: page.resources().clone(),
            streams: &mut pass.streams,
            used: &mut pass.used,
            colors: &mut pass.colors,
            pairs: &mut pass.pairs,
            lists: &mut pass.lists,
            leads: &mut pass.leads,
            glyphs: &mut pass.glyphs,
            shared: &mut pass.shared,
            annotations: &pass.known.annotations,
            borrowed: &mut pass.borrowed,
            walked: &mut pass.walked,
            inert: &mut pass.inert,
            walk: Vec::new(),
            over: false,
            fresh: Vec::new(),
        };
        let own = has_resources(page.dict());
        list.add(
            Target::Contents(page_number),
            Owner::Page(page_number),
            own,
            Kinds::CONTENTS,
        );
        for (category, key, value) in fresh {
            list.resource(category, key, &value, meter);
        }
        for item in annots.listed {
            if meter.cancel.is_cancelled() {
                break;
            }
            list.annotation(item, meter);
        }
        list.settle(meter);
        time.list = start.elapsed();
        // T53: the names of a stream add to the set and the list; new pairs of a stream and the
        // dictionary it is read with go to the queue of the same page, each pair once; a stream is
        // lexed once.
        let mut queue: VecDeque<Read<'_>> = list.fresh.drain(..).collect();
        let mut lexed = Vec::new();
        let mut names = BTreeMap::new();
        while let Some(read) = queue.pop_front() {
            if meter.cancel.is_cancelled() {
                break;
            }
            let target = read.target;
            let mut lexis = match pass.lexis.remove(&target) {
                Some(lexis) => lexis,
                None => {
                    let mut lexis =
                        lex_stream(doc, number, &page, target, limits, meter, &mut time);
                    if lexis.names.is_empty()
                        && Family::ALL
                            .iter()
                            .all(|family| lexis.device.get(*family).count == 0)
                    {
                        list.inert.insert(target);
                    }
                    names.insert(target, std::mem::take(&mut lexis.names));
                    pass.lexed += 1;
                    lexed.push(target);
                    lexis
                }
            };
            let start = Instant::now();
            let empty = BTreeSet::new();
            let named = names
                .get(&target)
                .or_else(|| pass.named.get(&target))
                .unwrap_or(&empty);
            list.names(&read, named, &mut lexis, meter);
            list.devices(&read, &mut lexis);
            list.settle(meter);
            queue.extend(list.fresh.drain(..));
            time.names += start.elapsed();
            pass.lexis.insert(target, lexis);
        }
        list.restore(&page, pending, &pass.lexis);
        list.unselected(unselected, &pass.lexis);
        list.unshown(&page, unshown, &pass.lexis);
        // What the censuses and the names left out of [`Colors::kept`] shows here.
        if !paid || std::mem::take(&mut list.colors.kept.over) {
            list.over = true;
        }
        if list.over {
            pass.cut.push((
                page_number,
                format!("page {page_number}: over the step cap"),
                Cause::Engine,
            ));
        }
        // A `/Contents` is read with its page's dictionary alone: its names are not kept.
        pass.named.extend(
            names
                .into_iter()
                .filter(|(target, names)| matches!(target, Target::Object(_)) && !names.is_empty()),
        );
        time.streams = lexed.len();
        if let Some(times) = times.as_deref_mut() {
            times.push((time, lexed));
        }
    }
    pass
}

/// The colour facts of the second census of a page.
#[derive(Default)]
struct Unshown {
    colors: Colors,
    pending: Pendings,
    unselected: BTreeMap<(Target, ResKey, Family), Hit>,
}

/// The annotations of `page` for the second census: its own list, `given` if it was read already,
/// then one annotation for each state a printed one does not show and no census has judged yet.
/// `Ok(None)` — nothing to judge. The budget pays the search ([`UnshownStates::next`]).
fn states(
    doc: &Document,
    page: &Page<'_>,
    annots: &Annots,
    given: Option<&Arc<Vec<ifpdf_model::Annotation>>>,
    known: &mut Known,
    meter: &mut Meter<'_>,
) -> Result<Option<Arc<Vec<ifpdf_model::Annotation>>>, Stop> {
    let with: BTreeSet<usize> = annots
        .listed
        .iter()
        .filter(|item| item.states)
        .map(|item| item.index)
        .collect();
    if with.is_empty() {
        return Ok(None);
    }
    let refused = |error: ifpdf_cos::Error| Stop {
        reason: format!("annotations: {} ({error})", error.kind.code()),
        cause: if error.kind == ErrorKind::Limit {
            Cause::Engine
        } else {
            Cause::File
        },
    };
    let own = match given {
        Some(list) => list.clone(),
        None => Arc::new(page.annotations_omitted().map_err(refused)?.0.value),
    };
    let mut more = Vec::new();
    for annotation in own.iter().filter(|item| with.contains(&item.index)) {
        let mut spend = |steps| meter.spend(steps);
        let states = &mut known.unshown;
        let new = states.next(doc, page.resources(), annotation, &mut spend);
        let Some(mut new) = new.map_err(refused)? else {
            return Err(Stop {
                reason: "annotations: over the step cap".to_owned(),
                cause: Cause::Engine,
            });
        };
        more.append(&mut new);
    }
    if more.is_empty() {
        return Ok(None);
    }
    let mut list = Vec::with_capacity(own.len() + more.len());
    list.extend(own.iter().cloned());
    list.append(&mut more);
    Ok(Some(Arc::new(list)))
}

/// Marks `page` in `colors` when a printed annotation names a state known to be transparent (T87): a
/// state goes through a second census once in the document, this rule judges each page. A dictionary of
/// states that many annotations of the page name is looked through once. `false`: the budget is spent.
fn unshown_transparency(
    page: usize,
    annots: &Annots,
    known: &Known,
    colors: &mut Colors,
    meter: &mut Meter<'_>,
) -> bool {
    if colors.appearances.is_empty() || colors.transparent.contains(&page) {
        return true;
    }
    let mut met = BTreeSet::new();
    for item in annots.listed.iter().filter(|item| item.states) {
        let earlier = || Some(&known.annotations.get(&item.id?)?.leads);
        let Some(leads) = item.leads.as_ref().or_else(earlier) else {
            continue;
        };
        if !met.insert(leads.as_ptr()) {
            continue;
        }
        if !meter.spend(u64::try_from(leads.len()).unwrap_or(u64::MAX)) {
            return false;
        }
        let transparent = |lead: &Lead| match lead {
            Lead::Stream(Target::Object(id), ..) => colors.appearances.contains(id),
            _ => false,
        };
        if leads.iter().any(transparent) {
            colors.transparent.insert(page);
            return true;
        }
    }
    true
}

/// The interpreter of the second census: no optional content, so all of it is shown. The flag
/// `cancel` of the check stops its runs as those of the first one.
fn unlayered<'d>(doc: &'d Document, options: Options, cancel: &Cancel) -> Interpreter<'d> {
    let mut shown = Interpreter::with_layers(doc, doc.layers_absent(), options);
    shown.set_cancel(cancel.clone());
    shown
}

/// The object that cannot be read.
type Unread = (ObjId, ifpdf_cos::Error);

/// The work of a census paid by `meter`, `marked` steps of the marked content too; `Err` — the entry
/// of [`Pass::cut`].
fn census_paid(
    page: usize,
    (outcome, spent): (
        Result<ifpdf_content::Outcome, ifpdf_cos::Error>,
        ifpdf_content::Spent,
    ),
    marked: u64,
    meter: &mut Meter<'_>,
) -> Result<(), (usize, String, Cause)> {
    let steps = spent
        .operators
        .saturating_add(u64::try_from(spent.items).unwrap_or(u64::MAX));
    let paid = meter.spend(steps);
    meter.charge(spent.decoded);
    let _ = meter.spend(marked);
    match outcome {
        Err(error) => {
            let cause = if error.kind == ErrorKind::Limit {
                Cause::Engine
            } else {
                Cause::File
            };
            let reason = format!("census of page {page}: {} ({error})", error.kind.code());
            Err((page, reason, cause))
        }
        Ok(_) if !paid => Err((
            page,
            format!("page {page}: over the step cap"),
            Cause::Engine,
        )),
        Ok(_) => Ok(()),
    }
}

/// The annotation dictionaries of the `/Annots` of `page`: a budget step an item, and one per
/// appearance state of a dictionary met first. `known` keeps what an indirect one leads to.
fn annotations(
    doc: &Document,
    page: &Page<'_>,
    known: &mut Known,
    meter: &mut Meter<'_>,
) -> Annots {
    let mut out = Annots::default();
    let unreadable = |(id, error): Unread| Stop {
        reason: format!(
            "annotations: object {} {}: {}",
            id.num,
            id.r#gen,
            error.kind.code()
        ),
        cause: Cause::File,
    };
    let array = match page.dict().get(b"Annots").map(|array| end(doc, array)) {
        Some(Ok(Some((_, array)))) => array,
        Some(Err(error)) => {
            out.cut = Some(unreadable(error));
            return out;
        }
        Some(Ok(None)) | None => return out,
    };
    // The interpreter refuses a page whose `/Annots` or an item is of another type.
    let Some(items) = array.array() else {
        return out;
    };
    let over = || Stop {
        reason: "annotations: over the step cap".to_owned(),
        cause: Cause::Engine,
    };
    let mut seen = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        if !meter.spend(1) {
            out.cut.get_or_insert_with(over);
            break;
        }
        let (id, annotation) = match end(doc, item) {
            Ok(Some(found)) => found,
            Ok(None) => {
                out.nulls += 1;
                continue;
            }
            Err(error) => {
                out.cut.get_or_insert(unreadable(error));
                continue;
            }
        };
        if id.is_some_and(|id| !seen.insert(id)) {
            continue;
        }
        if let Some(met) = id.and_then(|id| known.annotations.get(&id)) {
            out.listed.push(Listing {
                index,
                id,
                layered: met.layered,
                states: met.states,
                leads: None,
            });
            continue;
        }
        let read = match appearances(doc, &annotation, &mut known.states, meter) {
            Ok(Some(read)) => read,
            Ok(None) => {
                out.cut.get_or_insert_with(over);
                break;
            }
            Err(error) => {
                out.cut.get_or_insert(unreadable(error));
                Appearances::default()
            }
        };
        out.listed.push(Listing {
            index,
            id,
            layered: read.layered,
            states: read.states,
            leads: Some(read.leads.clone()),
        });
        if let Some(id) = id {
            known.annotations.insert(id, read);
        }
    }
    out
}

/// The value `object` stands for with its number, never a copy: many annotations can name one large
/// value. `Ok(None)` — null or no object (ISO 32000-1, 7.3.10); `Err` — the object that cannot be read.
fn end<'o>(doc: &Document, object: &'o Object) -> Result<Option<(Option<ObjId>, Got<'o>)>, Unread> {
    let found = match object {
        Object::Ref(id) => chain::get(doc, *id)?.map(|(id, parsed)| (Some(id), Got::Held(parsed))),
        object => Some((None, Got::Direct(object))),
    };
    Ok(found.filter(|(_, got)| got.is_set()))
}

/// The appearances of an annotation: `/AP /N` — a stream or a dictionary of states (all of them; ISO
/// 19005-2, 6.3.3). A budget step a state, paid before it is read: many annotations can name one
/// dictionary whose states lead to no stream. `known` keeps what a dictionary of states leads to;
/// an annotation that names one again pays the same steps. `Ok(None)` — no steps left; `Err` — the object that
/// cannot be read.
fn appearances(
    doc: &Document,
    annotation: &Got<'_>,
    known: &mut BTreeMap<(ObjId, bool), States>,
    meter: &mut Meter<'_>,
) -> Result<Option<Appearances>, Unread> {
    let Some(dict) = annotation.dict() else {
        return Ok(Some(Appearances::default()));
    };
    let set = |dict: &Dict, key: &[u8]| {
        dict.get(key)
            .is_some_and(|object| !matches!(object, Object::Null))
    };
    let flags = dict.get(b"F").and_then(|flags| end(doc, flags).ok()?);
    let flags = flags.and_then(|(_, flags)| flags.object()?.as_int());
    let printed = flags.unwrap_or(0) & 6 == 4;
    let mut leads = Vec::new();
    let mut layered = false;
    let mut lead = |id: Option<ObjId>, got: &Got<'_>| {
        // A stream is an indirect object (ISO 32000-1, 7.3.8.1): a direct value leads nowhere.
        let (Some(id), Some(stream)) = (id, got.stream()) else {
            return;
        };
        layered |= set(&stream.dict, b"OC");
        leads.push(Lead::Stream(
            Target::Object(id),
            Owner::Stream(id),
            has_resources(&stream.dict),
            Kinds::APPEARANCE,
        ));
    };
    let mut shared = None;
    let mut met = None;
    let mut dictionary = false;
    if let Some(ap) = dict.get(b"AP")
        && let Some((holder, ap)) = end(doc, ap)?
        && let Some(normal) = ap.dict().and_then(|ap| ap.get(b"N"))
        && let Some((id, normal)) = end(doc, normal)?
    {
        if let Some(states) = normal.dict() {
            dictionary = true;
            shared = id
                .map(|id| (id, false))
                .or(holder.map(|holder| (holder, true)));
            met = shared.and_then(|shared| known.get(&shared)).cloned();
            if met.is_some() {
                if !meter.spend(u64::try_from(states.len()).unwrap_or(u64::MAX)) {
                    return Ok(None);
                }
            } else {
                for (_, state) in states.iter() {
                    if !meter.spend(1) {
                        return Ok(None);
                    }
                    if let Some((id, state)) = end(doc, state)? {
                        lead(id, &state);
                    }
                }
            }
        } else {
            if !meter.spend(1) {
                return Ok(None);
            }
            lead(id, &normal);
        }
    }
    let read = met.unwrap_or_else(|| {
        let read = States {
            leads: leads.into(),
            dictionary,
            layered,
        };
        if let Some(shared) = shared {
            known.insert(shared, read.clone());
        }
        read
    });
    Ok(Some(Appearances {
        layered: printed && (read.layered || set(dict, b"OC")),
        states: printed && read.dictionary && !read.leads.is_empty(),
        leads: read.leads,
    }))
}

/// The census sink of the names and the text: the found names of the T3 categories, the fonts shown
/// and the marked content over them.
struct Text<'s> {
    used: &'s mut BTreeMap<(Category, Key), Used>,
    page: usize,
    /// New in the set on this page: category, key, value.
    fresh: Vec<(Category, Key, Value)>,
    /// Font facts of P3b.
    fonts: &'s mut FontFacts,
    /// Marked-content stack of a level A part.
    marks: Option<Stack<'s>>,
    /// The second census of the page: it meets the visible text again and does not count it.
    again: bool,
}

/// The census sink: also the annotations entered and the colour.
struct Collect<'s> {
    text: Text<'s>,
    /// An operator of hidden content was met.
    hidden: bool,
    /// The annotations entered, by the index in `/Annots`.
    entered: BTreeSet<usize>,
    /// The P3a-2 colour facts.
    painter: Painter<'s>,
}

impl Text<'_> {
    /// Steps of the marked content.
    fn steps(&self) -> u64 {
        self.marks.as_ref().map_or(0, |marks| marks.facts.steps)
    }
}

impl Sink for Text<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &ifpdf_content::Operator<'_>) -> Flow {
        if let Some(marks) = &mut self.marks
            && matches!(op.name, b"BMC" | b"BDC" | b"DP" | b"EMC")
        {
            let first = First {
                page: self.page,
                target: target_of(op.span.from.stream, self.page),
                span: op.span,
            };
            marks.operator(op.name, op.operands, first);
        }
        Flow::Continue
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        let Some((value, _)) = lookup.found else {
            return;
        };
        if !matches!(
            lookup.category,
            Category::XObject
                | Category::Pattern
                | Category::Font
                | Category::ExtGState
                | Category::ColorSpace
                | Category::Shading
        ) {
            return;
        }
        // A `/Default*` lookup at substitution is not a use by name (T61): the entry that
        // substituted is used only if it substituted a Device colour (`facts`).
        if lookup.category == Category::ColorSpace && DEFAULTS.contains(&lookup.name) {
            return;
        }
        let key = Key::of(value);
        if !self.used.contains_key(&(lookup.category, key.clone())) {
            self.used.insert(
                (lookup.category, key.clone()),
                Used {
                    value: value.clone(),
                    page: self.page,
                },
            );
            self.fresh.push((lookup.category, key, value.clone()));
        }
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Some(marks) = &mut self.marks {
            match scope {
                Scope::Page { .. } => {}
                Scope::Form { form, .. } => marks.enter(Some(form)),
                Scope::Pattern { pattern, .. } => marks.enter(Some(pattern)),
                Scope::Glyph { font, .. } => marks.enter(Some(font)),
                Scope::SoftMask { mask, .. } => marks.enter(Some(&mask.group)),
                Scope::Annotation { .. } => marks.annotation(),
            }
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if let Some(marks) = &mut self.marks
            && !matches!(scope, Scope::Page { .. })
        {
            marks.leave();
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, glyphs } = &paint.kind
            && let Some(span) = paint.spans.first().copied()
        {
            let first = First {
                page: self.page,
                target: target_of(span.from.stream, self.page),
                span,
            };
            let covered = self.marks.as_ref().is_some_and(Stack::covered);
            let show = Show {
                render: paint.state.text.render,
                covered,
                counted: !self.again,
            };
            self.fonts.show(font, glyphs, first, show);
        }
        Flow::Continue
    }
}

impl Sink for Collect<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}

    fn operator(&mut self, op: &ifpdf_content::Operator<'_>) -> Flow {
        self.hidden |= !op.visible;
        self.text.operator(op)
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        self.text.lookup(lookup);
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let _ = self.text.enter(scope);
        let used = &mut *self.text.used;
        match scope {
            Scope::Annotation { annotation, .. } => {
                self.entered.insert(annotation.index);
                self.painter.annotation(match annotation.appearance() {
                    ifpdf_model::Appearance::Stream(stream) => stream.id(),
                    _ => None,
                });
            }
            Scope::Page { group: Some(group) } => {
                let resources = self.painter.page_resources;
                let target = Target::Contents(self.painter.page);
                self.painter.group(&group.value, target, resources, used);
            }
            Scope::Form { form, group, .. } => self.painter.form(form, *group, used),
            Scope::SoftMask { mask, .. } => {
                self.painter.mask_depth += 1;
                if let Some(group) = mask.group.key(b"Group") {
                    let group = match group.object() {
                        Some(Object::Ref(id)) => chain::value(self.painter.doc, *id),
                        _ => Some(group),
                    };
                    if let Some(group) = group {
                        self.painter.form_group(&mask.group, &group, used);
                    }
                }
            }
            _ => {}
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        self.text.leave(scope);
        match scope {
            Scope::SoftMask { .. } => {
                self.painter.mask_depth = self.painter.mask_depth.saturating_sub(1);
            }
            Scope::Annotation { .. } => self.painter.annotation_over(),
            _ => {}
        }
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let _ = self.text.paint(paint);
        self.painter.paint(paint, self.text.used);
        Flow::Continue
    }
}

/// Adding to the list of streams of one page.
struct List<'l> {
    doc: &'l Document,
    number: u8,
    page: usize,
    /// The resources of the page: those of a stream whose owner has none of its own.
    page_resources: Resources<'l>,
    streams: &'l mut BTreeMap<Target, Listed>,
    /// The set of used: T53 and a shading pattern add to it.
    used: &'l mut BTreeMap<(Category, Key), Used>,
    /// P3a-2 colour facts: the uses of objects by the names of the stream.
    colors: &'l mut Colors,
    /// [`Pass::pairs`].
    pairs: &'l mut BTreeMap<Pair, Option<usize>>,
    /// [`Pass::lists`].
    lists: &'l mut Lists,
    /// [`Pass::leads`].
    leads: &'l mut BTreeMap<(Category, Key), Arc<[Lead]>>,
    /// [`Pass::glyphs`].
    glyphs: &'l mut BTreeMap<ObjId, Arc<[ObjId]>>,
    /// [`Pass::shared`].
    shared: &'l mut Kept,
    /// [`Pass::annotations`].
    annotations: &'l BTreeMap<ObjId, Appearances>,
    /// [`Pass::borrowed`].
    borrowed: &'l mut bool,
    /// [`Pass::walked`].
    walked: &'l mut BTreeSet<Visit>,
    /// [`Pass::inert`].
    inert: &'l mut BTreeSet<Target>,
    /// Used resources and judged pairs met again on this page, to walk ([`List::settle`]); each is
    /// put in [`List::walked`] when pushed, so the walk holds an item at most once.
    walk: Vec<Visit>,
    /// The walk ran out of the step budget, or something did not fit in [`Caps`].
    over: bool,
    /// Pairs of a stream and a dictionary new on this page, in order.
    fresh: Vec<Read<'l>>,
}

impl<'l> List<'l> {
    /// Stream `target` of owner `owner` (`own` — with its own `/Resources`): into the list; the pair
    /// of the stream and the dictionary it is read with on this page — into the queue the first
    /// time, its resources to walk after.
    fn add(&mut self, target: Target, owner: Owner, own: bool, kind: Kinds) {
        let page = self.page;
        let listed = self.streams.entry(target).or_insert_with(|| Listed {
            page,
            owners: BTreeMap::new(),
            kinds: Kinds::default(),
        });
        if !listed.owners.is_empty() && !listed.owners.contains_key(&owner) && !self.shared.take() {
            self.over = true;
            return;
        }
        listed.owners.insert(owner.clone(), own);
        listed.kinds.insert(kind);
        if self.inert.contains(&target) {
            return;
        }
        let resources = self.reading(target, &owner, own);
        let pair = (target, resources.as_ref().ok().map(res_key));
        if pair.1 == Some(res_key(&self.page_resources)) && !matches!(target, Target::Contents(_)) {
            *self.borrowed = true;
        }
        match self.pairs.get(&pair) {
            None => {
                if !self.colors.kept.take() {
                    self.over = true;
                    return;
                }
                self.pairs.insert(pair, None);
                self.fresh.push(Read { target, resources });
            }
            Some(Some(_)) if *self.borrowed => self.push(Visit::Pair(pair)),
            Some(_) => {}
        }
    }

    /// The dictionary stream `target` of owner `owner` is read with on this page: the owner's own
    /// `/Resources`, without them — the page's (ISO 32000-2, 7.8.3).
    fn reading(&self, target: Target, owner: &Owner, own: bool) -> Result<Resources<'l>, Stop> {
        let holder = match (owner, own) {
            (Owner::Stream(id), true) => self.doc.value(*id).ok().flatten(),
            (Owner::Font(key), true) => self
                .used
                .get(&(Category::Font, key.clone()))
                .map(|used| used.value.clone()),
            _ => None,
        };
        let Some(holder) = holder else {
            return Ok(self.page_resources.clone());
        };
        match Resources::of(self.doc, &holder) {
            Ok(read) => Ok(read.value.unwrap_or_else(|| self.page_resources.clone())),
            Err(error) => Err(Stop {
                reason: format!(
                    "resources of stream {}: {}",
                    describe(target),
                    error.kind.code()
                ),
                cause: Cause::File,
            }),
        }
    }

    /// The resource `value` of category `category` is found (the census — through `Collect`, here —
    /// T53 and a shading pattern): the first time — into the set and the list; again — to walk.
    fn found(&mut self, category: Category, value: Value, meter: &mut Meter<'_>) {
        let key = Key::of(&value);
        if self.used.contains_key(&(category, key.clone())) {
            if *self.borrowed {
                self.push(Visit::Resource(category, key));
            }
            return;
        }
        self.used.insert(
            (category, key.clone()),
            Used {
                value: value.clone(),
                page: self.page,
            },
        );
        self.resource(category, key, &value, meter);
    }

    /// `visit` to the walk, the first time on this page dictionary.
    fn push(&mut self, visit: Visit) {
        if self.walked.insert(visit.clone()) {
            self.walk.push(visit);
        }
    }

    /// The used resources and judged pairs met again on this page: what a resource leads to is
    /// followed and the resources of a pair walked, each once per page dictionary, so a stream
    /// read with the page's resources gets the pair of this page. A budget step per item, per
    /// lead and per resource of a pair, paid before they are looked at; the budget ran out —
    /// `over`, the walk stops.
    fn settle(&mut self, meter: &mut Meter<'_>) {
        while !self.over {
            let Some(visit) = self.walk.pop() else {
                return;
            };
            match visit {
                Visit::Resource(category, key) => {
                    let leads = self
                        .leads
                        .get(&(category, key))
                        .cloned()
                        .unwrap_or_default();
                    if !meter.spend(steps(&leads)) {
                        self.over = true;
                        break;
                    }
                    for lead in leads.iter() {
                        self.follow(lead, meter);
                    }
                }
                Visit::Annotation(id) => {
                    let known = self.annotations;
                    let leads = known.get(&id).map_or(&[][..], |known| &*known.leads);
                    if !meter.spend(1 + u64::try_from(leads.len()).unwrap_or(u64::MAX)) {
                        self.over = true;
                        break;
                    }
                    for lead in leads {
                        if meter.cancel.is_cancelled() {
                            break;
                        }
                        self.follow(lead, meter);
                    }
                }
                Visit::Pair(pair) => {
                    let number = self.pairs.get(&pair).copied().flatten();
                    if !meter.spend(1) {
                        self.over = true;
                        break;
                    }
                    if let Some(number) = number {
                        self.push(Visit::List(number));
                    }
                }
                Visit::List(number) => {
                    let children = self.lists.lists.get(number).cloned().unwrap_or_default();
                    if !meter.spend(1 + u64::try_from(children.len()).unwrap_or(u64::MAX)) {
                        self.over = true;
                        break;
                    }
                    for (category, key) in children.iter() {
                        if meter.cancel.is_cancelled() {
                            break;
                        }
                        self.push(Visit::Resource(*category, key.clone()));
                    }
                }
            }
        }
        self.walk.clear();
    }

    fn follow(&mut self, lead: &Lead, meter: &mut Meter<'_>) {
        match lead {
            Lead::Stream(target, owner, own, kind) => {
                self.add(*target, owner.clone(), *own, *kind);
            }
            Lead::Glyphs(glyphs, font, own) => {
                for glyph in glyphs.iter() {
                    if meter.cancel.is_cancelled() {
                        break;
                    }
                    let owner = Owner::Font(font.clone());
                    self.add(Target::Object(*glyph), owner, *own, Kinds::GLYPH);
                }
            }
            Lead::Resource(category, value) => self.found(*category, value.clone(), meter),
        }
    }

    /// T53: the names `names` of stream `read.target` in the dictionary it is read with (the own
    /// `/Resources` of an owner, without them — the page's, ISO 32000-2, 7.8.3); a budget step per
    /// name. The budget ran out — `Halt::Budget`; a refusal to read resources —
    /// `Lexis::unresolved`. The used resources found are the pair's.
    fn names(
        &mut self,
        read: &Read<'l>,
        names: &BTreeSet<(Category, Vec<u8>)>,
        lexis: &mut Lexis,
        meter: &mut Meter<'_>,
    ) {
        let target = read.target;
        let pair = (target, read.resources.as_ref().ok().map(res_key));
        let resources = match &read.resources {
            Ok(resources) => resources,
            Err(stop) => {
                if !names.is_empty() {
                    refused(lexis, stop);
                }
                let number = self.lists.number(Vec::new());
                self.pairs.insert(pair, Some(number));
                return;
            }
        };
        let mut children = Vec::new();
        for (category, name) in names {
            if !meter.spend(1) {
                lexis.halt.get_or_insert(Halt::Budget);
                break;
            }
            match resources.lookup(*category, name) {
                Ok(read) => {
                    if let Some(value) = read.value {
                        let key = Key::of(&value);
                        if matches!(
                            category,
                            Category::ColorSpace
                                | Category::Shading
                                | Category::XObject
                                | Category::Pattern
                        ) {
                            self.colors.use_object(
                                self.doc,
                                self.number,
                                resources,
                                (*category, key.clone()),
                                (target, self.page),
                            );
                        }
                        self.found(*category, value, meter);
                        // Only a resource that leads somewhere is walked again.
                        if self
                            .leads
                            .get(&(*category, key.clone()))
                            .is_some_and(|leads| !leads.is_empty())
                        {
                            children.push((*category, key));
                        }
                    }
                }
                Err(error) => {
                    lexis.unresolved.get_or_insert(Stop {
                        reason: format!(
                            "name /{} of stream {}: {}",
                            text(name),
                            describe(target),
                            error.kind.code()
                        ),
                        cause: if error.kind == ErrorKind::Limit {
                            Cause::Engine
                        } else {
                            Cause::File
                        },
                    });
                }
            }
        }
        let number = self.lists.number(children);
        self.pairs.insert(pair, Some(number));
    }

    /// The resource dictionaries of stream `target` (T61, like the T53 names): the own `/Resources`
    /// of each owner, without a key — of the page; identical ones — once. A refusal to read — into
    /// `Lexis::unresolved`, if the lexis is passed.
    fn resources_of(
        &self,
        page: &Page<'l>,
        target: Target,
        mut lexis: Option<&mut Lexis>,
    ) -> Vec<Resources<'l>> {
        let Some(listed) = self.streams.get(&target) else {
            return Vec::new();
        };
        let mut out: Vec<Resources<'l>> = Vec::new();
        let mut seen = BTreeSet::new();
        for (owner, own) in &listed.owners {
            let holder = match (owner, *own) {
                (Owner::Stream(id), true) => self.doc.value(*id).ok().flatten(),
                (Owner::Font(key), true) => self
                    .used
                    .get(&(Category::Font, key.clone()))
                    .map(|used| used.value.clone()),
                _ => None,
            };
            let resources = match &holder {
                Some(holder) => match Resources::of(self.doc, holder) {
                    Ok(read) => read.value.unwrap_or_else(|| page.resources().clone()),
                    Err(error) => {
                        if let Some(lexis) = lexis.as_deref_mut() {
                            lexis.unresolved.get_or_insert(Stop {
                                reason: format!(
                                    "resources of stream {}: {}",
                                    describe(target),
                                    error.kind.code()
                                ),
                                cause: Cause::File,
                            });
                        }
                        continue;
                    }
                },
                None => page.resources().clone(),
            };
            if seen.insert(res_key(&resources)) {
                out.push(resources);
            }
        }
        out
    }

    /// T60 (a): the Device operators of the lexis of stream `read.target` read with its dictionary
    /// — a Device colour of the stream or a used `/Default*` entry of the dictionary (T61).
    fn devices(&mut self, read: &Read<'l>, lexis: &mut Lexis) {
        let resources = match &read.resources {
            Ok(resources) => resources,
            Err(stop) => {
                if Family::ALL
                    .iter()
                    .any(|family| lexis.device.get(*family).count > 0)
                {
                    refused(lexis, stop);
                }
                return;
            }
        };
        for family in Family::ALL {
            let hit = lexis.device.get(family);
            if hit.count > 0 {
                self.colors.lexis_color(
                    self.doc,
                    self.number,
                    self.used,
                    self.page,
                    read.target,
                    resources,
                    family,
                    *hit,
                );
            }
        }
    }

    /// Restoring a colour selected in another stream: the lexis of the selecting stream has a
    /// Device operator of the family, and the node equals the `/Default*` entry of the painting
    /// stream or of the selecting stream. The selecting stream is asked once for its dictionaries,
    /// and once for each space.
    fn restore(&mut self, page: &Page<'l>, pending: Pendings, lexes: &BTreeMap<Target, Lexis>) {
        self.over |= pending.kept.over;
        let mut dictionaries = BTreeMap::new();
        let mut answers: BTreeMap<(Target, Family, SpaceKey), bool> = BTreeMap::new();
        for Pending {
            painted,
            space,
            hit,
        } in pending.list
        {
            let (chosen, family) = (painted.chosen, painted.family);
            if !lexes
                .get(&chosen)
                .is_some_and(|lexis| lexis.device.get(family).count > 0)
            {
                continue;
            }
            let doc = self.doc;
            let matches = |defaults: &Defaults| {
                let entry = defaults.entries.get(family).as_ref();
                entry.is_some_and(|(_, entry)| same_as(doc, &space, entry))
            };
            let own = self.colors.defaults.get(&painted.resources);
            let equal = own.is_some_and(matches) || {
                let question = (chosen, family, painted.space.clone());
                match answers.get(&question) {
                    Some(answer) => *answer,
                    None => {
                        let dictionaries = dictionaries
                            .entry(chosen)
                            .or_insert_with(|| self.resources_of(page, chosen, None));
                        let answer = dictionaries.iter().any(|resources| {
                            matches(self.colors.defaults_of(doc, self.number, resources))
                        });
                        answers.insert(question, answer);
                        answer
                    }
                }
            };
            if equal {
                let resources = painted.resources.clone();
                self.colors
                    .restored(self.used, self.page, painted.target, resources, family, hit);
            }
        }
    }

    /// Device colour set in the painting stream (`Painter::unselected`): a place of T60 (b) unless
    /// the lexis of the stream has a Device operator of the family, which then counted the
    /// selection (T60 (a), T85).
    fn unselected(
        &mut self,
        unselected: BTreeMap<(Target, ResKey, Family), Hit>,
        lexes: &BTreeMap<Target, Lexis>,
    ) {
        for ((target, resources, family), hit) in unselected {
            if lexes
                .get(&target)
                .is_some_and(|lexis| lexis.device.get(family).count > 0)
            {
                continue;
            }
            self.colors
                .restored(self.used, self.page, target, resources, family, hit);
        }
    }

    /// The colours of the second census: judged as those of the first, apart from them, then only
    /// what the shown content lacks is added.
    fn unshown(&mut self, page: &Page<'l>, mut unshown: Unshown, lexes: &BTreeMap<Target, Lexis>) {
        self.colors.lend(&mut unshown.colors);
        std::mem::swap(self.colors, &mut unshown.colors);
        self.restore(page, unshown.pending, lexes);
        self.unselected(unshown.unselected, lexes);
        std::mem::swap(self.colors, &mut unshown.colors);
        unshown.colors.lend(self.colors);
        self.colors.fill(unshown.colors);
    }

    /// A stream object `object` (a reference to a stream) of kind `kind` as a lead, its owner is
    /// itself.
    fn stream_lead(&self, object: Option<&Object>, kind: Kinds) -> Option<Lead> {
        let Some(Object::Ref(id)) = object else {
            return None;
        };
        let Ok(Some((id, parsed))) = chain::get(self.doc, *id) else {
            return None;
        };
        let Body::Stream(stream) = &parsed.body else {
            return None;
        };
        let own = has_resources(&stream.dict);
        Some(Lead::Stream(
            Target::Object(id),
            Owner::Stream(id),
            own,
            kind,
        ))
    }

    /// The value of `value` at `key` through a reference; `null` — none.
    fn entry(&self, value: Option<Value>) -> Option<Value> {
        let value = value?;
        match value.object() {
            Some(Object::Ref(id)) => chain::value(self.doc, *id),
            Some(Object::Null) | None => None,
            Some(_) => Some(value),
        }
    }

    /// A shading pattern (`/PatternType 2`, ISO 32000-1, Table 76): its `/ExtGState` — into the
    /// set, the `/G` of the soft mask of that — into the list (T46, T50).
    fn shading_pattern(&self, value: &Value, leads: &mut Vec<Lead>) {
        let Some(dict) = value.dict() else {
            return;
        };
        if self.int(dict.get(b"PatternType")) != Some(2) {
            return;
        }
        if let Some(state) = self.entry(value.key(b"ExtGState")) {
            leads.push(Lead::Resource(Category::ExtGState, state));
        }
    }

    /// A resource from the set of used: a form, a pattern cell, Type 3 `/CharProcs`, the `/G` of an
    /// `ExtGState` soft mask and the font its `/Font` sets (ISO 32000-1, Table 58). What it leads
    /// to is kept for the pages that meet it again. The steps are those of [`List::settle`], paid
    /// before anything is followed.
    fn resource(&mut self, category: Category, key: Key, value: &Value, meter: &mut Meter<'_>) {
        let leads: Arc<[Lead]> = self.leads_of(category, &key, value).into();
        crate::tally::add("leads", leads.len());
        self.walked.insert(Visit::Resource(category, key.clone()));
        self.leads.insert((category, key), leads.clone());
        if !meter.spend(steps(&leads)) {
            self.over = true;
            return;
        }
        for lead in leads.iter() {
            self.follow(lead, meter);
        }
    }

    /// What resource `value` leads to ([`List::resource`]).
    fn leads_of(&mut self, category: Category, key: &Key, value: &Value) -> Vec<Lead> {
        let mut leads = Vec::new();
        match category {
            Category::Pattern if value.stream().is_none() => {
                self.shading_pattern(value, &mut leads);
            }
            Category::XObject | Category::Pattern => {
                let (Some(id), Some(stream)) = (value.id(), value.stream()) else {
                    return leads;
                };
                let dict = &stream.dict;
                let kind = match category {
                    Category::XObject => self
                        .named(dict.get(b"Subtype"), b"Form")
                        .then_some(Kinds::FORM),
                    _ => (self.int(dict.get(b"PatternType")) == Some(1)).then_some(Kinds::CELL),
                };
                if let Some(kind) = kind {
                    let own = has_resources(dict);
                    leads.push(Lead::Stream(
                        Target::Object(id),
                        Owner::Stream(id),
                        own,
                        kind,
                    ));
                }
            }
            Category::Font => {
                let Some(dict) = value.dict() else {
                    return leads;
                };
                if !self.named(dict.get(b"Subtype"), b"Type3") {
                    return leads;
                }
                let own = has_resources(dict);
                let glyphs = self.glyphs_of(dict.get(b"CharProcs"));
                if !glyphs.is_empty() {
                    leads.push(Lead::Glyphs(glyphs, key.clone(), own));
                }
            }
            Category::ExtGState => {
                let Some(dict) = value.dict() else {
                    return leads;
                };
                let mask = self.read(dict.get(b"SMask"));
                if let Some(mask) = mask.as_ref().and_then(Got::dict) {
                    leads.extend(self.stream_lead(mask.get(b"G"), Kinds::MASK));
                }
                // The font the state sets is selected as by `Tf` (ISO 32000-1, Table 58): item 0 of
                // `/Font`.
                let fonts = self.entry(value.key(b"Font"));
                if let Some(font) = self.entry(fonts.and_then(|fonts| fonts.item(0))) {
                    leads.push(Lead::Resource(Category::Font, font));
                }
            }
            _ => {}
        }
        leads
    }

    /// The glyph streams of the `/CharProcs` `procs`, each once, however many codes name it; found
    /// once for an indirect dictionary.
    fn glyphs_of(&mut self, procs: Option<&Object>) -> Arc<[ObjId]> {
        let Some(Ok(Some((id, procs)))) = procs.map(|procs| end(self.doc, procs)) else {
            return Arc::default();
        };
        if let Some(known) = id.and_then(|id| self.glyphs.get(&id)) {
            return known.clone();
        }
        let mut met = BTreeSet::new();
        let mut glyphs = Vec::new();
        for (_, glyph) in procs.dict().into_iter().flat_map(Dict::iter) {
            crate::tally::add("glyphs", 1);
            let Object::Ref(id) = glyph else {
                continue;
            };
            if let Ok(Some((id, parsed))) = chain::get(self.doc, *id)
                && matches!(parsed.body, Body::Stream(_))
                && met.insert(id)
            {
                glyphs.push(id);
            }
        }
        let glyphs: Arc<[ObjId]> = glyphs.into();
        if let Some(id) = id {
            self.glyphs.insert(id, glyphs.clone());
        }
        glyphs
    }

    /// An annotation of the page: the first time what it leads to goes into the list; again — to walk
    /// for the streams read with the page's resources. Its states are as many as the file likes, so
    /// the cancel flag is read at each lead.
    fn annotation(&mut self, item: Listing, meter: &mut Meter<'_>) {
        match (item.leads, item.id) {
            (Some(leads), id) => {
                if let Some(id) = id {
                    self.walked.insert(Visit::Annotation(id));
                }
                for lead in leads.iter() {
                    if meter.cancel.is_cancelled() {
                        return;
                    }
                    self.follow(lead, meter);
                }
            }
            (None, Some(id)) if *self.borrowed => self.push(Visit::Annotation(id)),
            (None, _) => {}
        }
    }

    /// A dereferenced value (not a stream), where it lies.
    fn read<'o>(&self, object: Option<&'o Object>) -> Option<Got<'o>> {
        chain::read(self.doc, object?)
    }

    fn named(&self, object: Option<&Object>, name: &[u8]) -> bool {
        self.read(object)
            .is_some_and(|got| got.name() == Some(name))
    }

    fn int(&self, object: Option<&Object>) -> Option<i64> {
        self.read(object)?.int()
    }
}

/// The own `/Resources` of a stream with names or Device operators could not be read: its
/// dictionary rules are not decided (`Lexis::unresolved`).
fn refused(lexis: &mut Lexis, stop: &Stop) {
    lexis.unresolved.get_or_insert(Stop {
        reason: stop.reason.clone(),
        cause: stop.cause,
    });
}

/// The own `/Resources` key (`null` — as absent, ISO 32000-1 §7.3.9).
fn has_resources(dict: &Dict) -> bool {
    dict.get(b"Resources")
        .is_some_and(|object| !matches!(object, Object::Null))
}

/// Content operators: ISO 32000-1, Annex A, Table A.1 (73).
const OPERATORS: [&[u8]; 73] = [
    b"b", b"B", b"b*", b"B*", b"BDC", b"BI", b"BMC", b"BT", b"BX", b"c", b"cm", b"CS", b"cs", b"d",
    b"d0", b"d1", b"Do", b"DP", b"EI", b"EMC", b"ET", b"EX", b"f", b"F", b"f*", b"G", b"g", b"gs",
    b"h", b"i", b"ID", b"j", b"J", b"K", b"k", b"l", b"m", b"M", b"MP", b"n", b"q", b"Q", b"re",
    b"RG", b"rg", b"ri", b"s", b"S", b"SC", b"sc", b"SCN", b"scn", b"sh", b"T*", b"Tc", b"Td",
    b"TD", b"Tf", b"Tj", b"TJ", b"TL", b"Tm", b"Tr", b"Ts", b"Tw", b"Tz", b"v", b"w", b"W", b"W*",
    b"y", b"'", b"\"",
];

/// `q` nesting (ISO 32000-1, Annex C, Table C.1; T43).
const SAVES: u64 = 28;

/// Space names that are not resources (T47): Device names and `Pattern` for `cs`/`CS`.
const DEVICE: [&[u8]; 4] = [b"DeviceGray", b"DeviceRGB", b"DeviceCMYK", b"Pattern"];

/// Names of the `/CS` of an inline image that are not resources: Device names and the abbreviations
/// of Table 94 of ISO 32000-1 (T45, T47).
const INLINE_SPACES: [&[u8]; 8] = [
    b"DeviceGray",
    b"DeviceRGB",
    b"DeviceCMYK",
    b"Indexed",
    b"G",
    b"RGB",
    b"CMYK",
    b"I",
];

/// The filters of Table 6 of ISO 32000-1 and the abbreviations of Table 94 allowed in an inline
/// image of parts 2/3 (ISO 19005-2, 6.1.10; T45): all except LZW and Crypt.
const INLINE_FILTERS: [&[u8]; 14] = [
    b"ASCIIHexDecode",
    b"AHx",
    b"ASCII85Decode",
    b"A85",
    b"FlateDecode",
    b"Fl",
    b"RunLengthDecode",
    b"RL",
    b"CCITTFaxDecode",
    b"CCF",
    b"DCTDecode",
    b"DCT",
    b"JBIG2Decode",
    b"JPXDecode",
];

/// The decompression and the lexis of one stream of the list.
fn lex_stream(
    doc: &Document,
    number: u8,
    page: &Page<'_>,
    target: Target,
    limits: &Limits,
    meter: &mut Meter<'_>,
    time: &mut PageTime,
) -> Lexis {
    let start = Instant::now();
    let mut lexis = Lexis::default();
    let ceiling = limits
        .content
        .decoded
        .min(ifpdf_content::Limits::default().decoded);
    let mut bytes = Vec::new();
    let mut decoded = 0usize;
    match target {
        Target::Contents(_) => {
            let parts = match page.contents() {
                Ok(read) => read.value,
                Err(error) => {
                    lexis.halt = Some(Halt::Failed(Stop {
                        reason: format!("/Contents: {}", error.kind.code()),
                        cause: Cause::File,
                    }));
                    return lexis;
                }
            };
            for (index, part) in parts.iter().enumerate() {
                if meter.cancel.is_cancelled() {
                    lexis.halt = Some(Halt::Budget);
                    return lexis;
                }
                let (Some(id), Some(stream)) = (part.id(), part.stream()) else {
                    continue;
                };
                if index > 0 {
                    bytes.push(b'\n');
                }
                lexis.bases.push(bytes.len());
                match unpack(doc, meter.work, id, stream, ceiling - decoded) {
                    Ok(data) => {
                        decoded += data.len();
                        bytes.extend_from_slice(&data);
                    }
                    Err(stop) => {
                        lexis.halt = Some(Halt::Unpack(stop));
                        return lexis;
                    }
                }
            }
        }
        Target::Object(id) => {
            let parsed = match doc.get(id) {
                Ok(Some(parsed)) => parsed,
                Ok(None) => return lexis,
                Err(error) => {
                    lexis.halt = Some(Halt::Failed(Stop {
                        reason: format!("object {} {}: {}", id.num, id.r#gen, error.kind.code()),
                        cause: Cause::File,
                    }));
                    return lexis;
                }
            };
            let Body::Stream(stream) = &parsed.body else {
                return lexis;
            };
            lexis.bases.push(0);
            match unpack(doc, meter.work, id, stream, ceiling) {
                Ok(data) => {
                    decoded = data.len();
                    bytes = data;
                }
                Err(stop) => {
                    lexis.halt = Some(Halt::Unpack(stop));
                    return lexis;
                }
            }
        }
    }
    time.unpack += start.elapsed();
    let start = Instant::now();
    // The decompression of `each_operator` is the same volume once more; its budget is its own, so
    // the rest of the call is checked before it.
    if meter.work.left() < decoded {
        lexis.halt = Some(Halt::Unpack(Stop {
            reason: format!(
                "content stream {}: repeated decompression over the call budget",
                describe(target)
            ),
            cause: Cause::Engine,
        }));
        return lexis;
    }
    meter.charge(decoded);
    let op_target = match target {
        Target::Contents(_) => OpTarget::Page(page),
        Target::Object(id) => OpTarget::Stream(id),
    };
    let mut walk = Walk {
        number,
        depth: 0,
        skips: Vec::new(),
        last_end: 0,
        image_end: None,
        out_of_budget: false,
    };
    let result = each_operator(doc, op_target, &mut |record| {
        if !meter.spend(1) {
            walk.out_of_budget = true;
            return false;
        }
        walk.record(&mut lexis, &record);
        true
    });
    let mut bi_after = None;
    match result {
        Ok(()) if walk.out_of_budget => lexis.halt = Some(Halt::Budget),
        Ok(()) => {}
        Err(error) if error.kind == ErrorKind::Unsupported => {
            lexis.halt = Some(Halt::Broken);
            bi_after = Some(walk.last_end);
        }
        Err(error) => {
            let cause = if error.kind == ErrorKind::Limit {
                Cause::Engine
            } else {
                Cause::File
            };
            lexis.halt = Some(Halt::Failed(Stop {
                reason: format!("stream operators: {}", error.kind.code()),
                cause,
            }));
        }
    }
    time.lex += start.elapsed();
    if matches!(lexis.halt, None | Some(Halt::Broken)) {
        let start = Instant::now();
        lexis.scan = lex::content(
            &bytes,
            &walk.skips,
            bi_after,
            content_depth(limits, doc.store().limits().depth),
            meter.cancel,
        );
        time.t27 += start.elapsed();
    }
    lexis
}

/// The state of the traversal of the records of one stream.
struct Walk {
    number: u8,
    /// The `q` depth (T43): an extra `Q` does not take it below 0.
    depth: u64,
    /// The `ID…EI` tails in the joined bytes — for the T27 lexer.
    skips: Vec<Range<usize>>,
    /// The end of the last record in the joined bytes.
    last_end: usize,
    /// The end of the last record where it is an inline image.
    image_end: Option<Pos>,
    out_of_budget: bool,
}

impl Walk {
    fn record(&mut self, lexis: &mut Lexis, record: &OpRecord) {
        lexis.records += 1;
        let span = record.span;
        let name = record.name.as_slice();
        let end = flat(&lexis.bases, span.to);
        self.last_end = end;
        // An operator read apart from the `EI` it is glued to (`EIQ`) is one token of the file,
        // outside Table A.1. An operand there starts a token of its own (`EI/G0 gs`).
        let glued = self.image_end == Some(span.from) && record.operands.is_empty();
        self.image_end = record.inline.is_some().then_some(span.to);
        if glued || !OPERATORS.contains(&name) {
            lexis.unknown.add(span);
        }
        match name {
            b"q" => {
                self.depth += 1;
                if self.depth > SAVES {
                    lexis.deep.add(span);
                }
            }
            b"Q" => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
        if references(name, &record.operands) {
            lexis.refs.add(span);
        }
        if let Some((category, resource)) = resource_name(name, &record.operands) {
            lexis.names.insert((category, resource.to_vec()));
        }
        if let Some(family) = device_operator(name, &record.operands) {
            lexis.device.get_mut(family).add(span);
        }
        if name == b"ri"
            && let Some(intent) = record.operands.first()
            && !intent.as_name().is_some_and(|name| INTENTS.contains(&name))
        {
            lexis.intent.add(span);
        }
        if let Some(inline) = &record.inline {
            self.skips.push(end.saturating_sub(inline.tail.len())..end);
            if let Some(dict) = &inline.dict {
                if inline_space(dict) {
                    lexis.refs.add(span);
                }
                if !filters_allowed(dict, self.number) {
                    lexis.filters.add(span);
                }
                inline_color(dict, lexis, span);
                inline_keys(dict, self.number, lexis, span);
            }
        }
    }
}

/// The offset of a place in the joined bytes of the stream.
fn flat(bases: &[usize], pos: Pos) -> usize {
    let offset = usize::try_from(pos.offset).unwrap_or(usize::MAX);
    match pos.stream {
        StreamRef::Contents { part, .. } => usize::try_from(part)
            .ok()
            .and_then(|part| bases.get(part))
            .copied()
            .unwrap_or(0)
            .saturating_add(offset),
        StreamRef::Object(_) => offset,
    }
}

/// The resource-name operand of an operator (T47).
fn references(name: &[u8], operands: &[Object]) -> bool {
    let named = |index: usize| operands.get(index).and_then(Object::as_name);
    match name {
        b"Tf" | b"Do" | b"gs" | b"sh" => named(0).is_some(),
        b"cs" | b"CS" => named(0).is_some_and(|space| !DEVICE.contains(&space)),
        b"scn" | b"SCN" => operands.last().and_then(Object::as_name).is_some(),
        b"BDC" | b"DP" => named(1).is_some(),
        _ => false,
    }
}

/// T53: the category and the resource name of an operator — `gs`, `Do`, `Tf` (the first operand),
/// `scn`/`SCN` (the last name operand — a pattern); P3a-2 — `cs`/`CS` with a resource name of
/// `/ColorSpace`, `sh` (T60 (a)).
fn resource_name<'o>(name: &[u8], operands: &'o [Object]) -> Option<(Category, &'o [u8])> {
    let (category, operand) = match name {
        b"gs" => (Category::ExtGState, operands.first()),
        b"Do" => (Category::XObject, operands.first()),
        b"Tf" => (Category::Font, operands.first()),
        b"scn" | b"SCN" => (Category::Pattern, operands.last()),
        b"sh" => (Category::Shading, operands.first()),
        b"cs" | b"CS" => {
            let space = operands.first()?.as_name()?;
            return (!DEVICE.contains(&space)).then_some((Category::ColorSpace, space));
        }
        _ => return None,
    };
    Some((category, operand?.as_name()?))
}

/// T60 (a): the family of a Device operator — `G`/`g`, `RG`/`rg`, `K`/`k`, `CS`/`cs` with a Device
/// name.
fn device_operator(name: &[u8], operands: &[Object]) -> Option<Family> {
    match name {
        b"G" | b"g" => Some(Family::Gray),
        b"RG" | b"rg" => Some(Family::Rgb),
        b"K" | b"k" => Some(Family::Cmyk),
        b"CS" | b"cs" => device_family(operands.first()?.as_name()?, false),
        _ => None,
    }
}

/// T60 (a): the `/CS` of an inline image — a Device name or an abbreviation (and the base of an
/// inline Indexed) — a Device colour of the stream; a resource name — into the T53 names.
fn inline_color(dict: &Dict, lexis: &mut Lexis, span: Span) {
    for space in inline_values(dict, b"CS", b"ColorSpace") {
        let name = match space {
            Object::Array(items)
                if items
                    .first()
                    .and_then(Object::as_name)
                    .is_some_and(|family| family == b"I" || family == b"Indexed") =>
            {
                items.get(1).and_then(Object::as_name)
            }
            space => space.as_name(),
        };
        let Some(name) = name else {
            continue;
        };
        match device_family(name, true) {
            Some(family) => lexis.device.get_mut(family).add(span),
            None if !INLINE_SPACES.contains(&name) => {
                lexis.names.insert((Category::ColorSpace, name.to_vec()));
            }
            None => {}
        }
    }
}

/// The intents of Table 70 of ISO 32000-1 (ISO 19005-2, 6.2.6; part 1 — 6.2.9).
pub(crate) const INTENTS: [&[u8]; 4] = [
    b"RelativeColorimetric",
    b"AbsoluteColorimetric",
    b"Perceptual",
    b"Saturation",
];

/// The bits per component of an image of part `number` (ISO 19005-2, 6.2.8; part 1 — 6.2.4, without
/// 16).
pub(crate) fn bits_allowed(number: u8, bits: i64) -> bool {
    matches!(bits, 1 | 2 | 4 | 8) || (number != 1 && bits == 16)
}

/// The values of an inline image key: the abbreviation and the full name (T45), without `null`.
fn inline_values<'d>(dict: &'d Dict, short: &[u8], long: &[u8]) -> Vec<&'d Object> {
    [short, long]
        .into_iter()
        .filter_map(|key| dict.get(key))
        .filter(|object| !matches!(object, Object::Null))
        .collect()
}

/// The inline image keys of P3a-1b: `/Intent`, `/I`, `/BPC` with `/IM`, part 1 — `/F` with
/// JPXDecode.
fn inline_keys(dict: &Dict, number: u8, lexis: &mut Lexis, span: Span) {
    if inline_values(dict, b"Intent", b"Intent")
        .into_iter()
        .any(|intent| !intent.as_name().is_some_and(|name| INTENTS.contains(&name)))
    {
        lexis.intent.add(span);
    }
    if inline_values(dict, b"I", b"Interpolate")
        .into_iter()
        .any(|value| !matches!(value, Object::Bool(false)))
    {
        lexis.interpolate.add(span);
    }
    let mask = inline_values(dict, b"IM", b"ImageMask")
        .into_iter()
        .any(|value| matches!(value, Object::Bool(true)));
    let bits = inline_values(dict, b"BPC", b"BitsPerComponent");
    if mask {
        if bits.into_iter().any(|value| value.as_int() != Some(1)) {
            lexis.mask_bits.add(span);
        }
    } else if bits.into_iter().any(|value| {
        !value
            .as_int()
            .is_some_and(|bits| bits_allowed(number, bits))
    }) {
        lexis.bits.add(span);
    }
    if number == 1
        && inline_values(dict, b"F", b"Filter")
            .into_iter()
            .any(|filter| match filter {
                Object::Array(items) => items
                    .iter()
                    .any(|item| item.as_name() == Some(b"JPXDecode")),
                filter => filter.as_name() == Some(b"JPXDecode"),
            })
    {
        lexis.jpx.add(span);
    }
}

/// The `/CS` (`/ColorSpace`) of an inline image is a resource name (T45, T47).
fn inline_space(dict: &Dict) -> bool {
    [b"CS".as_slice(), b"ColorSpace"].iter().any(|key| {
        dict.get(key)
            .and_then(Object::as_name)
            .is_some_and(|space| !INLINE_SPACES.contains(&space))
    })
}

/// The filters of an inline image are allowed in part `number` (T45): part 1 — all except LZW;
/// parts 2/3 — only the filters of Table 6 of ISO 32000-1, except LZW and Crypt.
fn filters_allowed(dict: &Dict, number: u8) -> bool {
    let allowed = |name: &[u8]| {
        if number == 1 {
            name != b"LZW" && name != b"LZWDecode"
        } else {
            INLINE_FILTERS.contains(&name)
        }
    };
    let one = |object: &Object| match object {
        Object::Name(_) => object.as_name().is_some_and(allowed),
        _ => number == 1,
    };
    [b"F".as_slice(), b"Filter"]
        .iter()
        .all(|key| match dict.get(key) {
            None | Some(Object::Null) => true,
            Some(Object::Array(items)) => items.iter().all(one),
            Some(object) => one(object),
        })
}

#[cfg(test)]
mod tests;
