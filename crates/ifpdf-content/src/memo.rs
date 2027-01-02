//! The run memory and the work accounting.
//!
//! Everything that the run has read it holds to the end of the run: the `Arc` of the parsed objects
//! by `ObjId`, the resource categories and the found `lookup` results, the unpacked streams, the
//! `visible` results. No object is parsed by the run twice. The elements of an object read as a
//! whole are counted at the first touch. A direct value of a page in a foreign holder (a direct
//! page dictionary in `/Kids` or an inherited direct `/Resources`) is counted as its own subtree.
//! The holder is the nearest indirect object where the value lies: a `/Pages` node or an indirect
//! `/Kids` array. The run does not charge it until it comes to it by a reference: the parse of the
//! holder is the model's work.
//!
//! The general memory rule: everything that the run holds from the file data is either shared per
//! object (the key is [`Place`] or `ObjId`, no copy of a value per call) or goes into the run-wide
//! count of what is held (`Spent::held`, limit `Limits::held`, beyond it `Limit`).
//!
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::Entry;
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Annotation, Category, Chain, Dict, Document, Error, ErrorKind, Evaluation, Layers, Name, ObjId,
    Object, OcKind, Page, Parsed, Read, ResourceCategory, Resources, Step, Stream, Value, Warning,
};

use crate::IccHeader;
use crate::census::Feature;
use crate::cie::{CalFault, ProfileHeaders};
use crate::color::ink_name;
use crate::events::CellTransparency;
use crate::read::Reads;
use crate::space::{Node, cal_dict_fault, dict_numbers};
use crate::{Limits, Spent};

/// Where a value lies: its holder and the path in it. A direct value has no number of its own, and
/// two values of one holder differ by the path alone.
type Spot = (ObjId, Box<[Step]>);

/// The [`Spot`] of `value`.
fn spot(value: &Value) -> Spot {
    (value.holder(), value.path().into())
}

/// An estimate of the bytes of a memory entry by `spot`.
fn spot_bytes(spot: &Spot) -> usize {
    ENTRY + std::mem::size_of_val(&*spot.1)
}

/// What the run keeps of a CalRGB or CalGray dictionary read under one family; `None`: not asked
/// yet.
#[derive(Clone, Copy, Debug, Default)]
struct CalKept {
    /// The answer of [`Memo::cal_fault`].
    fault: Option<Option<CalFault>>,
    /// The answer of [`Memo::no_white`], asked as a CalGray alone.
    no_white: Option<bool>,
}

#[cfg(test)]
thread_local! {
    /// What was gone through where the run keeps the answer: the kind, the object, the category
    /// of a resource sub-dictionary.
    pub(crate) static LOOKS: std::cell::RefCell<Vec<(&'static str, ObjId, Option<Category>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Add to [`LOOKS`].
#[cfg(test)]
pub(crate) fn look(kind: &'static str, object: ObjId, category: Option<Category>) {
    LOOKS.with(|looks| looks.borrow_mut().push((kind, object, category)));
}

/// What [`Memo::decode_content`] read otherwise than [`Memo::decode`].
#[derive(Clone, Debug)]
pub(crate) enum GsDecode {
    /// The incomplete last PNG row passed: the text of its warning.
    Tail(String),
    /// The bytes decoded before a fault: the text of the error.
    Fault(String),
}
/// How an entry that defines nothing reads (ISO 32000-2 §7.3.10): a direct `null` (or a reference
/// to a null object), a reference to an undefined object, or another value. A reference whose
/// chain ends at a number with an in-use entry above `/Size` is `AboveSize` with that number:
/// missing by ISO 32000-2 Table 15, where gs reads the object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Null {
    Direct,
    Undefined,
    AboveSize(ObjId),
    Other,
}

/// The level of a dangling entry of a resource dictionary ([`Memo::dangling`]) and its reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Dangle {
    /// The category entry (`/XObject`, `/Pattern`, …).
    Category(Null),
    /// The entry for the name in the category.
    Item(Null),
}
/// The warning code of FlateDecode data without its last block (RFC 1951, 3.2.3).
const FLATE_TRUNCATED: &str = "pdf.flate_truncated";
/// The bytes of the header of zlib data (RFC 1950, 2.2: CMF and FLG).
const ZLIB_HEADER: usize = 2;

/// The largest number of warnings of one code and text; beyond that, one summary.
const SAME: usize = 16;

/// An estimate of the bytes of a memory entry: a tree node, a key and a value without their own
/// data.
pub(crate) const ENTRY: usize = 64;

/// An estimate of bytes per element of an array the model reads on a `visible` miss (`/OCGs`,
/// `/VE`): an element of its temporary list with headroom for doubling on growth, and the element
/// itself, which the file cache keeps parsed.
const TARGET: usize =
    2 * std::mem::size_of::<Result<ObjId, &'static str>>() + std::mem::size_of::<Object>();

/// An estimate of the bytes of a found resource in the context memory: an entry, a `Value` and a
/// place.
const LOOKUP: usize = 3 * ENTRY;

/// An estimate of the bytes of a resource context: the resource dictionary and its subdictionaries.
const CONTEXT: usize = 4 * ENTRY;

/// The warnings and repairs of the run: without repeats, in order of appearance.
///
/// Different entries in both lists are at most `Limits::warnings`: the text carries names from the
/// file (through `ifpdf_cos::quote`, up to 64 bytes), and without a shared limit N different names
/// would give N entries. Beyond the limit, only a count by code, and at the end one summary entry
/// per code.
#[derive(Default)]
pub(crate) struct Notes {
    pub(crate) warnings: Vec<Warning>,
    pub(crate) repairs: Vec<Warning>,
    /// The base texts of the drawn gs repair kinds met in the run ([`Notes::drawn`]).
    pub(crate) drawn: Vec<String>,
    /// The base texts of the refused gs repair kinds met in the run ([`Notes::refused`]): a drawn
    /// and a refused shape of one kind write the same text, and the refusal keeps it as its kind.
    pub(crate) refused: Vec<String>,
    /// The base texts of the refused gs repair kinds that gs `pdfwrite` never stops on
    /// ([`Notes::lenient`]).
    pub(crate) lenient: Vec<String>,
    /// The base texts of the other refused gs repair kinds ([`Notes::strict`]): a text in both
    /// stops.
    pub(crate) strict: Vec<String>,
    cap: usize,
    exact: BTreeSet<(&'static str, String, Option<ObjId>, Option<usize>)>,
    /// Code and text → how many there were and where the summary is.
    kinds: BTreeMap<(&'static str, String), (usize, Option<usize>)>,
    /// Code → how many entries did not fit beyond the limit.
    over: BTreeMap<&'static str, u64>,
    /// The notes at one object, `None`: at any, as given, before repeats merge ([`Notes::listen`],
    /// [`Notes::listen_all`]).
    heard: Option<(Option<ObjId>, Vec<Warning>)>,
}

impl Notes {
    pub(crate) fn new(cap: usize) -> Notes {
        Notes {
            cap,
            ..Notes::default()
        }
    }

    fn full(&self) -> bool {
        self.warnings.len() + self.repairs.len() >= self.cap
    }

    /// Collect the notes at `object` from now on, for the answers of the flattening census: two
    /// direct annotations share an object, and the note of one may repeat the other's. Gives those
    /// collected since the last call.
    pub(crate) fn listen(&mut self, object: Option<ObjId>) -> Vec<Warning> {
        let next = object.map(|object| (Some(object), Vec::new()));
        std::mem::replace(&mut self.heard, next).map_or_else(Vec::new, |(_, notes)| notes)
    }

    /// As [`Notes::listen`], at any object: for the end of the page content.
    pub(crate) fn listen_all(&mut self) {
        self.heard = Some((None, Vec::new()));
    }

    pub(crate) fn push(&mut self, warning: Warning) {
        if let Some((object, notes)) = &mut self.heard
            && (object.is_none() || warning.object == *object)
            && notes.len() < self.cap
            && !notes.contains(&warning)
        {
            notes.push(warning.clone());
        }
        let exact = (
            warning.code,
            warning.text.clone(),
            warning.object,
            warning.offset,
        );
        if self.exact.contains(&exact) {
            return;
        }
        let key = (warning.code, warning.text.clone());
        let seen = self.kinds.get(&key).copied();
        let count = seen.map_or(0, |(count, _)| count) + 1;
        let summary = seen.and_then(|(_, summary)| summary);
        // A new entry: the first of its kind, one of the first SAME, or the first summary.
        let adds = count <= SAME || summary.is_none();
        if adds && self.full() {
            *self.over.entry(warning.code).or_insert(0) += 1;
            return;
        }
        let repair = warning.code == "pdf.gs_repair";
        let list = if repair {
            &mut self.repairs
        } else {
            &mut self.warnings
        };
        let kind = self.kinds.entry(key).or_insert((0, None));
        kind.0 = count;
        if count <= SAME {
            self.exact.insert(exact);
            list.push(warning);
            return;
        }
        let text = format!("{} (more such cases: {})", warning.text, count - SAME);
        match kind.1.and_then(|index| list.get_mut(index)) {
            Some(summary) => summary.text = text,
            None => {
                kind.1 = Some(list.len());
                list.push(Warning { text, ..warning });
            }
        }
    }

    /// The base text of a drawn gs repair kind (a measured gs repair kind is drawn as gs): without
    /// repeats and with the limit of the distinct entries, as for `repairs`.
    pub(crate) fn drawn(&mut self, text: &str) {
        if self.drawn.len() < self.cap && !self.drawn.iter().any(|t| t == text) {
            self.drawn.push(text.to_owned());
        }
    }

    /// The base text of a refused gs repair kind: without repeats and with the limit of the
    /// distinct entries, as for [`Notes::drawn`].
    pub(crate) fn refused(&mut self, text: &str) {
        if self.refused.len() < self.cap && !self.refused.iter().any(|t| t == text) {
            self.refused.push(text.to_owned());
        }
    }

    /// The base text of a refused gs repair kind gs `pdfwrite` never stops on, as for
    /// [`Notes::refused`].
    pub(crate) fn lenient(&mut self, text: &str) {
        if self.lenient.len() < self.cap && !self.lenient.iter().any(|t| t == text) {
            self.lenient.push(text.to_owned());
        }
    }

    /// The base text of any other refused gs repair kind, as for [`Notes::refused`].
    pub(crate) fn strict(&mut self, text: &str) {
        if self.strict.len() < self.cap && !self.strict.iter().any(|t| t == text) {
            self.strict.push(text.to_owned());
        }
    }

    /// The summary entries beyond the limit: one per code, in code order.
    pub(crate) fn finish(&mut self) {
        let cap = self.cap;
        for (code, count) in std::mem::take(&mut self.over) {
            let warning = Warning {
                code,
                text: format!(
                    "limit of {cap} distinct warnings of the run: more entries with this code: {count}"
                ),
                object: None,
                offset: None,
            };
            if code == "pdf.gs_repair" {
                self.repairs.push(warning);
            } else {
                self.warnings.push(warning);
            }
        }
    }
}

/// The place of a resource value is the memory key of the parsed one: one object, one entry,
/// however many contexts and names refer to it. The name enters the key only for a direct entry,
/// where the value depends on it.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Place {
    /// An indirect object (a reference in the file).
    Object(ObjId),
    /// A direct entry of a category subdictionary that is itself an indirect object.
    Entry(ObjId, Name),
    /// A direct entry of a direct subdictionary: the context (one per resource dictionary), the
    /// category, the name.
    Local(usize, Category, Name),
    /// A direct font dictionary in the `/Font` of an ExtGState, by the place of the ExtGState.
    ExtFont(Box<Place>),
    /// A direct value by its holder and the path in it, where no resource lookup keys it: a font of
    /// a direct `/DR`.
    Direct(ObjId, Box<[ifpdf_model::Step]>),
    /// The font of a `Tf` whose name is not found: a Helvetica with
    /// `/WinAnsiEncoding` of no dictionary of the document, one per run.
    Substitute,
}

impl Place {
    /// The place of the value `value` found by the place `parent`: its own number or a nesting.
    pub(crate) fn within(value: &Value, parent: &Place) -> Place {
        match value.id() {
            Some(id) => Place::Object(id),
            None => Place::ExtFont(Box::new(parent.clone())),
        }
    }
}

/// A simple value of a memory key without copying bytes: a name is a clone of the `Arc`.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Atom {
    Name(Name),
    Ref(ObjId),
    Int(i64),
    Bool(bool),
    Other,
}

impl Atom {
    fn of(object: &Object) -> Atom {
        match object {
            Object::Name(name) => Atom::Name(name.clone()),
            Object::Ref(id) => Atom::Ref(*id),
            Object::Int(value) => Atom::Int(*value),
            Object::Bool(flag) => Atom::Bool(*flag),
            _ => Atom::Other,
        }
    }
}

/// Where `/OC` is written: an object, a page annotation by its number in `/Annots`, or a
/// `/Properties` entry by place.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum OcPlace {
    Object(ObjId),
    Annotation(usize),
    Resource(Place),
}

/// The memory key of `visible`. The name bytes are not copied.
///
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum VisibleKey {
    /// An OCG by number.
    Group(ObjId),
    /// An OCMD without `/VE` with `/OCGs` by reference: the target, `/P`, whether `/Type` is OCMD.
    Membership {
        target: ObjId,
        policy: Option<Atom>,
        typed: Option<Atom>,
    },
    /// A direct `/OCGs`, a `/VE` (the answer is by the whole of it) or something else: the place
    /// of the entry is an object or the place of `/OC`.
    Place(OcPlace),
}

impl VisibleKey {
    /// The key of the value `raw` as written; `dict`: the dictionary it is or leads to. `None`: a
    /// direct value known by its place alone.
    pub(crate) fn of(raw: &Object, dict: Option<&Dict>) -> Option<VisibleKey> {
        let at = match raw {
            Object::Ref(id) => Some(VisibleKey::Place(OcPlace::Object(*id))),
            _ => None,
        };
        let Some(dict) = dict else {
            return at;
        };
        let typed = dict.get(b"Type");
        let ocmd = typed.and_then(Object::as_name) == Some(b"OCMD".as_slice());
        let expression = !matches!(dict.get(b"VE"), None | Some(Object::Null));
        match (raw, ocmd, dict.get(b"OCGs")) {
            (Object::Ref(id), false, _) => Some(VisibleKey::Group(*id)),
            (_, true, Some(Object::Ref(target))) if !expression => Some(VisibleKey::Membership {
                target: *target,
                policy: dict.get(b"P").map(Atom::of),
                typed: typed.map(Atom::of),
            }),
            _ => at,
        }
    }
}

/// What [`Memo::visible`] found.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OcSeen {
    pub(crate) visible: bool,
    /// The layer set of the groups the value names; 0 when they were not asked for.
    pub(crate) set: u32,
    /// `None`: the value is no dictionary.
    pub(crate) kind: Option<OcKind>,
}

/// The owner of a resource dictionary: the context is read once by it.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Owner {
    Page,
    /// The stream of a form, pattern, `/AP`, or a Type 3 font, by number.
    Object(ObjId),
    /// A direct Type 3 font dictionary by place.
    Font(Place),
}

/// A resource dictionary shared by owners: an object by the `/Resources` reference or the owner's
/// own. One dictionary is one context.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Shared {
    Object(ObjId),
    Owner(Owner),
}

/// A category subdictionary and its number, if it is an indirect object.
type Sub<'d> = Option<(ResourceCategory<'d>, Option<ObjId>)>;

/// The resource context of a stream.
pub(crate) struct Context<'d> {
    pub(crate) resources: Resources<'d>,
    /// The category subdictionary and the flag 'the key is present while the model reads no
    /// subdictionary': null or a reference to an undefined object.
    categories: BTreeMap<Category, (Sub<'d>, bool)>,
    /// Only the found names: a miss is not remembered.
    lookups: BTreeMap<(Category, Name), (Value, Place)>,
    /// Empty resources, `<< >>`: a form's own `/Resources` that gs reads as no value. `resources`
    /// is then the page's, only for the paints; no category is read from it.
    empty: bool,
    /// The class of a pattern cell with these resources, once asked ([`Memo::cell`]).
    cell: Option<CellTransparency>,
}

/// The run memory.
pub(crate) struct Memo<'d> {
    pub(crate) doc: &'d Document,
    pub(crate) limits: Limits,
    pub(crate) notes: Notes,
    pub(crate) features: BTreeSet<Feature>,
    pub(crate) spent: Spent,
    /// The objects read as a whole: `Parsed::items` is charged, the `Arc` stays until the end of
    /// the run.
    parsed: BTreeMap<ObjId, Arc<Parsed>>,
    /// Foreign holders: from them the run took only the direct values of the page and charged
    /// their subtrees. At most two entries, they do not go into `held` (R4).
    foreign: BTreeSet<ObjId>,
    values: BTreeMap<ObjId, Option<Value>>,
    decoded: BTreeMap<ObjId, Arc<[u8]>>,
    /// The content streams decoded by [`Memo::decode_content`], apart from `decoded`: their bytes
    /// differ by the incomplete last row and the prefix before a fault.
    gs_decoded: BTreeMap<ObjId, (Arc<[u8]>, Option<GsDecode>)>,
    /// The failures of the two but `Limit`, answered again as they were.
    failed: BTreeMap<(ObjId, Way), Error>,
    /// The streams of both whose compressed data end before their last block, with the code and
    /// the text of the note the decode gave ([`Memo::ended_early`]).
    early: BTreeMap<ObjId, (&'static str, Arc<str>)>,
    pub(crate) contexts: Vec<Context<'d>>,
    owners: BTreeMap<Owner, Option<usize>>,
    shared: BTreeMap<Shared, usize>,
    visible: BTreeMap<VisibleKey, Evaluation>,
    /// Whether an answer of [`Memo::visible`] was hidden, a cached one included
    /// ([`crate::Outcome::hidden_oc`]).
    pub(crate) hid: bool,
    /// The groups each `/OC` names ([`Memo::visible_in`]), as an index of `layer_sets`, by the key
    /// of `visible`.
    members: BTreeMap<VisibleKey, u32>,
    /// The layer context sets of the run.
    layer_sets: LayerSets,
    annotations: Option<Arc<Vec<Annotation>>>,
    /// The records of the annotations the reader of [`Memo::annotations`] left undrawn, until the
    /// run takes them ([`Memo::annotations_omitted`]).
    annotations_omitted: ifpdf_model::Omissions,
    /// An estimate of the memory of the read objects and their values, in bytes (`Spent::memory`).
    pub(crate) objects: usize,
    /// The parse of `/Differences` of shared Type 3 encodings by object number.
    pub(crate) differences: BTreeMap<ObjId, crate::font::Differences>,
    /// The parsed CMap streams by stream object: once per run, the weight goes into `held` once;
    /// `Err` is the font refusal.
    pub(crate) cmaps: BTreeMap<ObjId, Result<Arc<crate::cmap::CMap>, crate::cmap::CMapFault>>,
    /// How an ICCBased profile's header is read ([`Reads::profile_header`]).
    icc: IccRead,
    /// The headers of the ICCBased profiles read in this run, by profile object.
    headers: BTreeMap<ObjId, IccHeader>,
    /// Those read in any run of the interpreter.
    profiles: Arc<ProfileHeaders>,
    /// The decoded length of the `/Indexed` lookup streams read in this run, by stream object
    /// ([`Reads::table_len`]).
    tables: BTreeMap<ObjId, Option<usize>>,
    /// The inks of the cut colorant names read in this run ([`Reads::ink`]).
    inks: InkNames,
    /// The long lists gone through once ([`Reads::again`]).
    walks: BTreeSet<Spot>,
    /// What was read of the Cal dictionaries, by the family too, `true` for CalRGB: over one
    /// dictionary without `/WhitePoint` a CalRGB is left out (ISO 32000-2 Table 63) and a CalGray
    /// drawn (Table 62).
    cal: BTreeMap<(Spot, bool), CalKept>,
    /// The class that the resources of one category give a pattern cell, by the object at the end
    /// of the reference to their sub-dictionary ([`Memo::cell_part`]).
    cells: BTreeMap<(ObjId, Category), CellTransparency>,
    /// The filters gs draws a page without, by form, `None`: the form has none
    /// ([`crate::ops`], `undrawn_filter`).
    pub(crate) undrawn: BTreeMap<ObjId, Option<String>>,
}

/// How the run reads an ICCBased space whose `/N` disagrees with its profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IccRead {
    /// By `/N`, the header not read: an interpreter without the gs reading.
    Off,
    /// With the profile's count: the gs reading ([`crate::Interpreter::set_gs_reading`]).
    Count,
    /// As the device space of `/N`: the gs reading of a document with the stop variant.
    Device,
}

impl IccRead {
    /// The reading of an interpreter: its gs reading flag and the stop variant.
    pub(crate) fn of(gs_reading: bool, gs_stop: bool) -> IccRead {
        match (gs_reading, gs_stop) {
            (false, _) => IccRead::Off,
            (true, false) => IccRead::Count,
            (true, true) => IccRead::Device,
        }
    }
}

/// The inks of the written colorant names that byte 0 cuts ([`ink_name`]): one copy for one name
/// object, by the address of its shared bytes. A name without byte 0 shares its bytes with its
/// ink and is not kept.
#[derive(Default)]
pub(crate) struct InkNames {
    /// The written name is held beside its ink: freed, as the name of an inline image is, its
    /// address could come again with other bytes.
    by: BTreeMap<usize, (Name, Name)>,
    #[cfg(test)]
    made: usize,
}

impl InkNames {
    /// The ink of `written`. Before a copy is made and kept, `charge` takes its bytes.
    pub(crate) fn ink(
        &mut self,
        written: &Name,
        charge: impl FnOnce(usize) -> Result<(), Error>,
    ) -> Result<Name, Error> {
        let bytes = written.as_bytes();
        let address = bytes.as_ptr() as usize;
        if let Some((_, ink)) = self.by.get(&address) {
            return Ok(ink.clone());
        }
        let Some(cut) = bytes.iter().position(|&byte| byte == 0) else {
            return Ok(written.clone());
        };
        charge(ENTRY.saturating_add(bytes.len()).saturating_add(cut))?;
        #[cfg(test)]
        {
            self.made += 1;
        }
        let ink = ink_name(written);
        self.by.insert(address, (written.clone(), ink.clone()));
        Ok(ink)
    }
}

/// Add `bytes` to what a run holds: [`Memo::retain`].
fn retained(
    spent: &mut Spent,
    limits: &Limits,
    bytes: usize,
    object: Option<ObjId>,
) -> Result<(), Error> {
    spent.held = spent.held.saturating_add(bytes);
    if spent.held > limits.held {
        return Err(limit("run retained-memory limit exceeded", object));
    }
    Ok(())
}

/// What a decode adds to [`Spent::decoded`]: `used`, what it took from its [`Work`], `out`, the
/// bytes that came out, `external`, those read from an external file. `whole`: the stream gave its
/// data, also the data before a fault that the gs reading passes; not a failure and not a chain
/// that ends in an image filter. A whole stream costs its bytes, and more only where the middle of
/// its chain is larger than its end. The budget of an edit and `ifpdf_geometry::TreeLimits::data`
/// charge by it too.
#[doc(hidden)]
pub fn decode_charge(used: usize, out: usize, external: usize, whole: bool) -> usize {
    match whole {
        true => out.saturating_add(external).max(used.saturating_sub(out)),
        false => used.max(out),
    }
}

/// The two ways a run reads a content stream, whose failures differ: [`Memo::decode`] refuses a
/// fault that [`Memo::decode_content`] passes with the bytes before it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Way {
    Plain,
    Content,
}

/// A `Limit` refusal in the object `object`.
pub(crate) fn limit(message: impl Into<String>, object: Option<ObjId>) -> Error {
    Error {
        kind: ErrorKind::Limit,
        message: message.into(),
        object,
        offset: None,
    }
}

impl<'d> Memo<'d> {
    /// `profiles`: the profile headers of the interpreter, shared by its runs.
    pub(crate) fn new(
        doc: &'d Document,
        limits: Limits,
        icc: IccRead,
        profiles: Arc<ProfileHeaders>,
    ) -> Memo<'d> {
        Memo {
            doc,
            limits,
            notes: Notes::new(limits.warnings),
            features: BTreeSet::new(),
            spent: Spent::default(),
            parsed: BTreeMap::new(),
            foreign: BTreeSet::new(),
            values: BTreeMap::new(),
            decoded: BTreeMap::new(),
            gs_decoded: BTreeMap::new(),
            failed: BTreeMap::new(),
            early: BTreeMap::new(),
            contexts: Vec::new(),
            owners: BTreeMap::new(),
            shared: BTreeMap::new(),
            visible: BTreeMap::new(),
            hid: false,
            members: BTreeMap::new(),
            layer_sets: LayerSets::default(),
            annotations: None,
            annotations_omitted: ifpdf_model::Omissions::default(),
            objects: 0,
            differences: BTreeMap::new(),
            cmaps: BTreeMap::new(),
            icc,
            headers: BTreeMap::new(),
            profiles,
            tables: BTreeMap::new(),
            inks: InkNames::default(),
            walks: BTreeSet::new(),
            cal: BTreeMap::new(),
            cells: BTreeMap::new(),
            undrawn: BTreeMap::new(),
        }
    }

    /// The fault of the dictionary `dict` of a CalRGB (`rgb`) or CalGray space that is painted in
    /// ([`cal_dict_fault`]), read once a run. A dictionary of an inline image is read each time:
    /// its bytes are counted with the content.
    pub(crate) fn cal_fault(&mut self, dict: &Node, rgb: bool) -> Result<Option<CalFault>, Error> {
        let Node::File(value) = dict else {
            return cal_dict_fault(self, dict, rgb);
        };
        let key = (spot(value), rgb);
        if let Some(fault) = self.cal.get(&key).and_then(|kept| kept.fault) {
            return Ok(fault);
        }
        let fault = cal_dict_fault(self, dict, rgb)?;
        self.cal_kept(key)?.fault = Some(fault);
        Ok(fault)
    }

    /// Whether the CalGray dictionary `dict` lacks `/WhitePoint` and has no fault; kept as
    /// [`Memo::cal_fault`].
    pub(crate) fn no_white(&mut self, dict: &Node) -> Result<bool, Error> {
        let key = match dict {
            Node::File(value) => Some((spot(value), false)),
            Node::Inline(_) => None,
        };
        let kept = key.as_ref().and_then(|key| self.cal.get(key)?.no_white);
        if let Some(kept) = kept {
            return Ok(kept);
        }
        let found = dict_numbers(self, dict, b"WhitePoint")?.is_none()
            && self.cal_fault(dict, false)?.is_none();
        if let Some(key) = key {
            self.cal_kept(key)?.no_white = Some(found);
        }
        Ok(found)
    }

    /// The entry of `key` in `cal`, a new one counted.
    fn cal_kept(&mut self, key: (Spot, bool)) -> Result<&mut CalKept, Error> {
        if !self.cal.contains_key(&key) {
            self.retain(spot_bytes(&key.0), Some(key.0.0))?;
        }
        Ok(self.cal.entry(key).or_default())
    }

    /// The object at the end of the reference to the subdictionary of `category` in the context;
    /// `None`: a direct one, or none.
    pub(crate) fn sub_end(
        &mut self,
        context: usize,
        category: Category,
    ) -> Result<Option<ObjId>, Error> {
        let Some((_, Some(reference))) = self.category(context, category)? else {
            return Ok(None);
        };
        Ok(match self.doc.follow(reference)? {
            Chain::End(end) => Some(end),
            Chain::Loop(_) => None,
        })
    }

    /// The kept class of a pattern cell with the resources of the context.
    pub(crate) fn cell(&self, context: usize) -> Option<CellTransparency> {
        self.contexts.get(context).and_then(|found| found.cell)
    }

    /// Keep the class for [`Memo::cell`].
    pub(crate) fn keep_cell(&mut self, context: usize, class: CellTransparency) {
        if let Some(found) = self.contexts.get_mut(context) {
            found.cell = Some(class);
        }
    }

    /// The kept class that the subdictionary `sub` ([`Memo::sub_end`]), read as `category`, gives a
    /// cell: many cells can share one.
    pub(crate) fn cell_part(&self, sub: ObjId, category: Category) -> Option<CellTransparency> {
        self.cells.get(&(sub, category)).copied()
    }

    /// Keep the class for [`Memo::cell_part`].
    pub(crate) fn keep_cell_part(
        &mut self,
        sub: ObjId,
        category: Category,
        class: CellTransparency,
    ) -> Result<(), Error> {
        self.retain(ENTRY, Some(sub))?;
        self.cells.insert((sub, category), class);
        Ok(())
    }

    /// The header of an ICCBased profile stream ([`crate::icc_header`]): a whole decode within the
    /// run's remaining budget; the decoded length is spent, also on an error and where another run
    /// of the interpreter read it.
    fn header(&mut self, id: ObjId, value: &Value) -> IccHeader {
        let budget = self.limits.decoded.saturating_sub(self.spent.decoded);
        let (header, spent) = self.profiles.header(self.doc, id, value, budget);
        self.spent.decoded = self.spent.decoded.saturating_add(spent);
        header
    }

    /// The decoded length of a stream within the run's budget (`Spent::decoded`); `None` on a
    /// decode error, a spent budget or an image filter.
    fn decoded_len(&mut self, value: &Value) -> Option<usize> {
        let stream = value.stream()?;
        let budget = self.limits.decoded.saturating_sub(self.spent.decoded);
        let mut work = Work::new(budget);
        let mut total = 0usize;
        let decoded = self.doc.decode(stream, budget, &mut work, |block| {
            total = total.saturating_add(block.len());
        });
        let whole = decoded.ok().filter(|decoded| decoded.image.is_none());
        let external = whole.as_ref().map_or(0, |decoded| decoded.external);
        let used = budget - work.left();
        let charge = decode_charge(used, total, external, whole.is_some());
        self.spent.decoded = self.spent.decoded.saturating_add(charge);
        whole.map(|_| total)
    }

    pub(crate) fn feature(&mut self, feature: Feature) {
        self.features.insert(feature);
    }

    /// The warnings of the model result. A reader's `pdf.gs_repair` is a drawn kind: the model
    /// writes that code only for the kinds it reads, so its text is registered as drawn and the
    /// page does not refuse for it.
    pub(crate) fn absorb<T>(&mut self, read: Read<T>) -> T {
        for warning in read.warnings {
            if warning.code == "pdf.gs_repair" {
                self.notes.drawn(&warning.text);
            }
            self.notes.push(warning);
        }
        read.value
    }

    /// Add to the work the elements `items`.
    pub(crate) fn charge(&mut self, items: usize, object: Option<ObjId>) -> Result<(), Error> {
        self.spent.items = self.spent.items.saturating_add(items);
        if self.spent.items > self.limits.items {
            return Err(limit(
                "page limit on the elements of read objects exceeded",
                object,
            ));
        }
        Ok(())
    }

    /// Add `bytes` (an estimate) to what the run holds: the memory entries, the caches, the
    /// repeat-skip keys, the colourant registration. Beyond `Limits::held`, `Limit`.
    pub(crate) fn retain(&mut self, bytes: usize, object: Option<ObjId>) -> Result<(), Error> {
        retained(&mut self.spent, &self.limits, bytes, object)
    }

    /// Touch an object: at the first touch per run its weight goes into the work, and the `Arc`
    /// stays in memory until the end of the run. Private: the holder of a direct value is touched
    /// from outside only through [`Memo::hold`] and [`Memo::page`].
    fn touch(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        if let Some(parsed) = self.parsed.get(&id) {
            return Ok(Some(parsed.clone()));
        }
        let Some(parsed) = self.doc.get(id)? else {
            return Ok(None);
        };
        self.charge(parsed.items, Some(id))?;
        for warning in &parsed.warnings {
            self.notes.push(warning.clone());
        }
        self.objects += crate::read::parsed_bytes(&parsed) + ENTRY;
        self.parsed.insert(id, parsed.clone());
        Ok(Some(parsed))
    }

    /// The indirect page object of the run of one annotation: its elements are charged as at
    /// [`Memo::touch`], its bytes not, as the page's own run measured them before; that measure,
    /// a walk of `/Annots` too, made the check of a page grow as the square of its annotations.
    ///
    pub(crate) fn page_measured(&mut self, page: &Page<'d>) -> Result<(), Error> {
        let Some(id) = page.id() else {
            return Ok(());
        };
        if self.parsed.contains_key(&id) {
            return Ok(());
        }
        let Some(parsed) = self.doc.get(id)? else {
            return Ok(());
        };
        self.charge(parsed.items, Some(id))?;
        for warning in &parsed.warnings {
            self.notes.push(warning.clone());
        }
        self.parsed.insert(id, parsed);
        Ok(())
    }

    /// Touch a value: an indirect object as a whole, a direct one by the holder rule
    /// ([`Memo::within`]).
    pub(crate) fn hold(&mut self, value: &Value) -> Result<(), Error> {
        match value.id() {
            Some(id) => self.touch(id).map(|_| ()),
            None => self.within(value.holder()),
        }
    }

    /// The start of a page run: an indirect page is its own object as a whole; a direct page in
    /// `/Kids` is the subtree of its dictionary in the holder [`Page::holder`]. An inherited
    /// direct `/Resources` (the page dictionary has no key of its own, the dictionary is not an
    /// object) is also a subtree in its own holder. Empty resources charge nothing. A page
    /// dictionary value that is a reference to a foreign holder reads it as a whole (R1 (v)).
    ///
    pub(crate) fn page(&mut self, page: &Page<'d>) -> Result<(), Error> {
        match page.id() {
            Some(id) => {
                self.touch(id)?;
            }
            None => self.subtree(page.holder(), page.dict())?,
        }
        let resources = page.resources();
        // Inheritance is by the absence of an own key (ISO 32000-1, Table 30): the holders of the
        // resources and of a direct page may coincide even without inheritance (R3).
        if !page.dict().contains_key(b"Resources")
            && resources.id().is_none()
            && let Some(holder) = resources.holder()
        {
            self.subtree(holder, resources.dict())?;
        }
        // A reference from a page dictionary to a foreign holder (`/Annots 7 0 R`, where 7 is an
        // indirect `/Kids` array with this page) is dereferenced by the model itself, which hands
        // to the run only the direct values of the holder, and `within` does not charge them. So
        // such a holder is read as a whole here, by any key. Except `/Parent`: the run reads
        // nothing through it, since the model resolved inheritance at opening and the inherited
        // part is already charged by the subtree above.
        for (name, value) in page.dict().iter() {
            if let Object::Ref(id) = value
                && name.as_bytes() != b"Parent"
                && self.foreign.contains(id)
            {
                self.touch(*id)?;
            }
        }
        Ok(())
    }

    /// The subtree of the direct dictionary `dict` of a page in a foreign holder `holder` (R1 (b)):
    /// the elements and the memory estimate of the subtree, the holder goes into the set of foreign
    /// ones. Two subtrees of one holder do not intersect and both are charged.
    fn subtree(&mut self, holder: ObjId, dict: &Dict) -> Result<(), Error> {
        // Defensive: [`Memo::page`] is the first call of the run, and before this place only the
        // indirect page itself can be in `parsed`, while the holder of a direct page value is an
        // ancestor or the `/Kids` array, not the page.
        debug_assert!(
            !self.parsed.contains_key(&holder),
            "foreign holder {holder:?} is already read in full"
        );
        let (items, bytes) = crate::read::subtree(dict);
        self.charge(items, Some(holder))?;
        self.objects = self.objects.saturating_add(bytes + ENTRY);
        self.foreign.insert(holder);
        Ok(())
    }

    /// The resource dictionary: an object by reference as a whole, a direct one by the holder rule
    /// ([`Memo::within`]); empty resources charge nothing.
    fn dict_of(&mut self, resources: &Resources<'d>) -> Result<(), Error> {
        match (resources.id(), resources.holder()) {
            (Some(id), _) => self.touch(id).map(|_| ()),
            (None, Some(holder)) => self.within(holder),
            (None, None) => Ok(()),
        }
    }

    /// A direct value in the holder `holder`: a holder read as a whole or a foreign one charges
    /// nothing, the value is already counted; otherwise it is read as a whole, as before (a form, a
    /// font, an `/Annots` array by reference).
    fn within(&mut self, holder: ObjId) -> Result<(), Error> {
        if self.parsed.contains_key(&holder) || self.foreign.contains(&holder) {
            return Ok(());
        }
        self.touch(holder).map(|_| ())
    }

    /// The failure `error` of a decode of the object `id` that cost `charge`: kept for the run but
    /// for a `Limit`, which depends on what was left. What was unpacked before a refusal is also
    /// work: on a refusal the run hands out `Spent` (`Interpreter::run_measured`).
    fn failure(&mut self, id: ObjId, way: Way, error: Error, charge: usize) -> Error {
        self.spent.decoded = self.spent.decoded.saturating_add(charge);
        if error.kind == ErrorKind::Limit {
            return Error {
                message: "page decompression limit exceeded".into(),
                ..error
            };
        }
        self.objects += ENTRY + error.message.len();
        self.failed.insert((id, way), error.clone());
        error
    }

    /// The refusal of a content stream whose chain ends in an image filter.
    fn image_content(id: ObjId) -> Error {
        Error {
            kind: ErrorKind::Unsupported,
            message: "image filter in a content stream".into(),
            object: Some(id),
            offset: None,
        }
    }

    /// An unpacked stream, once per run; a failure once too ([`Memo::failure`]).
    pub(crate) fn decode(&mut self, value: &Value) -> Result<Arc<[u8]>, Error> {
        let id = value.id().unwrap_or_else(|| value.holder());
        if let Some(bytes) = self.decoded.get(&id) {
            return Ok(bytes.clone());
        }
        if let Some(error) = self.failed.get(&(id, Way::Plain)) {
            return Err(error.clone());
        }
        self.hold(value)?;
        let Some(stream) = value.stream() else {
            return Err(Error {
                kind: ErrorKind::Malformed,
                message: "content stream is not a stream".into(),
                object: Some(id),
                offset: None,
            });
        };
        let budget = self.limits.decoded.saturating_sub(self.spent.decoded);
        let mut work = Work::new(budget);
        let mut bytes = Vec::new();
        let result = self.doc.decode(stream, budget, &mut work, |block| {
            bytes.extend_from_slice(block)
        });
        let used = budget - work.left();
        let charge = |external, whole| decode_charge(used, bytes.len(), external, whole);
        let decoded = match result {
            Ok(decoded) if decoded.image.is_none() => decoded,
            Ok(_) => {
                let error = Memo::image_content(id);
                return Err(self.failure(id, Way::Plain, error, charge(0, false)));
            }
            Err(error) => return Err(self.failure(id, Way::Plain, error, charge(0, false))),
        };
        for warning in decoded.warnings {
            self.early(id, stream, decoded.external, &warning);
            self.notes.push(warning);
        }
        let charge = charge(decoded.external, true);
        self.spent.decoded = self.spent.decoded.saturating_add(charge);
        self.objects += ENTRY;
        let bytes: Arc<[u8]> = bytes.into();
        self.decoded.insert(id, bytes.clone());
        Ok(bytes)
    }

    /// A page `/Contents` part or a form XObject under the gs reading, as [`Memo::decode`] with the
    /// switches [`Work::set_tail`] and [`Work::set_partial`] on. The incomplete last PNG row is
    /// passed, its warning returned as [`GsDecode::Tail`] for the run's note; a fault of
    /// [`Work::fault`] gives the bytes decoded before it with [`GsDecode::Fault`]. Cached with the
    /// kind apart from [`Memo::decode`] and charged once; the run gives the note at every entry.
    ///
    ///
    pub(crate) fn decode_content(
        &mut self,
        value: &Value,
    ) -> Result<(Arc<[u8]>, Option<GsDecode>), Error> {
        let id = value.id().unwrap_or_else(|| value.holder());
        if let Some((bytes, kind)) = self.gs_decoded.get(&id) {
            return Ok((bytes.clone(), kind.clone()));
        }
        if let Some(error) = self.failed.get(&(id, Way::Content)) {
            return Err(error.clone());
        }
        self.hold(value)?;
        let Some(stream) = value.stream() else {
            return self.decode(value).map(|bytes| (bytes, None));
        };
        let budget = self.limits.decoded.saturating_sub(self.spent.decoded);
        let mut work = Work::new(budget);
        work.set_tail(true);
        work.set_partial(true);
        let mut bytes = Vec::new();
        let result = self.doc.decode(stream, budget, &mut work, |block| {
            bytes.extend_from_slice(block)
        });
        let used = budget - work.left();
        let charge = |external, whole| decode_charge(used, bytes.len(), external, whole);
        // The bytes read from an external file, charged as [`Memo::decode`] charges them.
        //
        let mut external = 0;
        let kind = match result {
            Ok(decoded) if decoded.image.is_none() => {
                external = decoded.external;
                let mut tail = None;
                for warning in decoded.warnings {
                    if warning.code == "pdf.gs_repair" {
                        tail = Some(GsDecode::Tail(warning.text));
                    } else {
                        self.early(id, stream, external, &warning);
                        self.notes.push(warning);
                    }
                }
                tail
            }
            Err(error) if work.fault().is_some() => Some(GsDecode::Fault(error.message)),
            // Not a D5 case: the refusals of [`Memo::decode`], its charge included, without a
            // second decode (with one). Off the fault, the switches change no error.
            //
            Ok(_) => {
                let error = Memo::image_content(id);
                return Err(self.failure(id, Way::Content, error, charge(0, false)));
            }
            Err(error) => return Err(self.failure(id, Way::Content, error, charge(0, false))),
        };
        let charge = charge(external, true);
        self.spent.decoded = self.spent.decoded.saturating_add(charge);
        self.objects += ENTRY;
        let bytes: Arc<[u8]> = bytes.into();
        self.gs_decoded.insert(id, (bytes.clone(), kind.clone()));
        Ok((bytes, kind))
    }

    /// Keeps the note `warning` of the decode of the stream `id` if it says that the data ended
    /// early. `external`: the bytes read from an external file. Data shorter than the header of
    /// RFC 1950, 2.2 hold no block, so nothing was cut out of them: no early end. Under two codings
    /// whose outer one holds nothing the inner data are empty too, but the stored ones are not: they
    /// count as cut.
    fn early(&mut self, id: ObjId, stream: &Stream, external: usize, warning: &Warning) {
        if warning.code != FLATE_TRUNCATED {
            return;
        }
        let stored = match external {
            0 if (self.doc.external_file(&stream.dict, usize::MAX)).is_none() => stream.data.len(),
            external => external,
        };
        if stored < ZLIB_HEADER {
            return;
        }
        self.objects += ENTRY + warning.text.len();
        let told = (warning.code, Arc::from(warning.text.as_str()));
        self.early.entry(id).or_insert(told);
    }

    /// The code and the text of the note that the compressed data of the content stream `value`,
    /// decoded before, end before their last block; at every entry, the cached ones too.
    pub(crate) fn ended_early(&self, value: &Value) -> Option<(&'static str, Arc<str>)> {
        let id = value.id().unwrap_or_else(|| value.holder());
        self.early.get(&id).cloned()
    }

    /// The page context is the first.
    pub(crate) fn page_context(&mut self, page: &Page<'d>) -> Result<usize, Error> {
        let resources = page.resources().clone();
        self.context(Owner::Page, Shared::Owner(Owner::Page), resources)
            .map(|index| index.unwrap_or(0))
    }

    fn context(
        &mut self,
        owner: Owner,
        shared: Shared,
        resources: Resources<'d>,
    ) -> Result<Option<usize>, Error> {
        self.dict_of(&resources)?;
        let index = self.contexts.len();
        self.retain(CONTEXT + 2 * ENTRY, resources.holder())?;
        self.contexts.push(Context {
            resources,
            categories: BTreeMap::new(),
            lookups: BTreeMap::new(),
            empty: false,
            cell: None,
        });
        self.owners.insert(owner, Some(index));
        self.shared.insert(shared, index);
        Ok(Some(index))
    }

    /// The holder's own `/Resources` (`Resources::of`), once per run; none gives `None`. Owners
    /// with one `/Resources` dictionary by reference share the context.
    pub(crate) fn resources_of(
        &mut self,
        owner: Owner,
        holder: &Value,
    ) -> Result<Option<usize>, Error> {
        if let Some(found) = self.owners.get(&owner) {
            return Ok(*found);
        }
        let read = Resources::of(self.doc, holder)?;
        match self.absorb(read) {
            Some(resources) => {
                let shared = match holder.dict().and_then(|dict| dict.get(b"Resources")) {
                    // Shared by the object at the end of a reference chain.
                    Some(Object::Ref(id)) => match self.doc.follow(*id)? {
                        Chain::End(end) => Shared::Object(end),
                        Chain::Loop(_) => Shared::Object(*id),
                    },
                    _ => Shared::Owner(owner.clone()),
                };
                if let Some(index) = self.shared.get(&shared).copied() {
                    self.retain(ENTRY, Some(holder.holder()))?;
                    self.owners.insert(owner, Some(index));
                    return Ok(Some(index));
                }
                self.context(owner, shared, resources)
            }
            None => {
                self.retain(ENTRY, Some(holder.holder()))?;
                self.owners.insert(owner, None);
                Ok(None)
            }
        }
    }

    /// [`Memo::resources_of`] for a form: under the gs reading an own `/Resources` that refers to
    /// a compressed object that is a single reference, or to a chain that loops, is empty
    /// resources, `<< >>`, as gs reads it (as the page's own); with it the start of its note. Any
    /// other failure is the error.
    pub(crate) fn form_resources_of(
        &mut self,
        owner: Owner,
        holder: &Value,
    ) -> Result<(Option<usize>, Option<String>), Error> {
        let error = match self.resources_of(owner.clone(), holder) {
            Ok(found) => return Ok((found, None)),
            Err(error) => error,
        };
        let raw = holder.dict().and_then(|dict| dict.get(b"Resources"));
        let text = match raw {
            Some(Object::Ref(id)) if self.doc.gs_reading() => {
                self.unusable_text(*id, &error, "a form's /Resources")
            }
            _ => None,
        };
        let (Some(text), Some(page)) = (text, self.contexts.first()) else {
            return Err(error);
        };
        let resources = page.resources.clone();
        let index = self.contexts.len();
        self.retain(CONTEXT + ENTRY, Some(holder.holder()))?;
        self.contexts.push(Context {
            resources,
            categories: BTreeMap::new(),
            lookups: BTreeMap::new(),
            empty: true,
            cell: None,
        });
        self.owners.insert(owner, Some(index));
        Ok((Some(index), Some(text)))
    }

    /// Whether the context is empty resources ([`Memo::form_resources_of`]).
    pub(crate) fn empty(&self, context: usize) -> bool {
        self.contexts.get(context).is_some_and(|found| found.empty)
    }

    /// The start of the note of the reference `id` under `what` whose read failed with `error`
    /// because gs reads it as no value: `id` names a compressed object that is a single
    /// reference, or its chain loops. `None` for any other failure.
    pub(crate) fn unusable_text(&self, id: ObjId, error: &Error, what: &str) -> Option<String> {
        let (member, text) = self.unusable_ref(id, what)?;
        (member.is_some() == error.is_single_reference()).then_some(text)
    }

    /// [`Memo::unusable_text`] without the failure: the reference held by the member, `None` for a
    /// loop, and the start of the note.
    pub(crate) fn unusable_ref(&self, id: ObjId, what: &str) -> Option<(Option<ObjId>, String)> {
        if let Some(reference) = self.doc.store().single_reference(id) {
            let text = format!(
                "{what} refers to object {} {}, a compressed object that is a single reference \
                 to {} {}",
                id.num, id.r#gen, reference.num, reference.r#gen
            );
            return Some((Some(reference), text));
        }
        match self.doc.follow(id) {
            Ok(Chain::Loop(at)) => Some((
                None,
                format!(
                    "{what} refers to a reference chain that loops at object {} {}",
                    at.num, at.r#gen
                ),
            )),
            _ => None,
        }
    }

    /// A subdictionary of a context category and its number, if it is indirect.
    fn category(&mut self, context: usize, category: Category) -> Result<Sub<'d>, Error> {
        Ok(self.category_entry(context, category)?.0)
    }

    /// The dangling entry by which the resource dictionary of the context defines no `name` of
    /// `category`, after a lookup miss: the category entry present and null or a reference to an
    /// undefined object (the flag held with the subdictionary), or the entry for the name present
    /// in the subdictionary (a raw get; on a miss the model read it as null or undefined). A truly
    /// absent entry is `None`. The item is not remembered: a miss is not. The level and the
    /// reading of the entry are its shape.
    pub(crate) fn dangling(
        &mut self,
        context: usize,
        category: Category,
        name: &Name,
    ) -> Result<Option<Dangle>, Error> {
        // The entry is read by reference where the lookup before has cached it: this runs at every
        // miss of a search step.
        let cached = self
            .contexts
            .get(context)
            .and_then(|found| found.categories.get(&category))
            .map(|(sub, dangling)| (sub.as_ref().map(|(_, reference)| *reference), *dangling));
        let (sub, dangling) = match cached {
            Some(cached) => cached,
            None => {
                let (sub, dangling) = self.category_entry(context, category)?;
                (sub.map(|(_, reference)| reference), dangling)
            }
        };
        if dangling {
            let raw = self
                .contexts
                .get(context)
                .filter(|found| !found.empty)
                .and_then(|found| found.resources.dict().get(category_key(category)))
                .map(shape);
            return Ok(self.null_by(raw)?.map(Dangle::Category));
        }
        let Some(reference) = sub else {
            return Ok(None);
        };
        let raw = match reference {
            // Past a reference chain.
            Some(id) => self
                .end_value(id)?
                .and_then(|sub| Some(shape(sub.dict()?.get(name.as_bytes())?))),
            None => self
                .contexts
                .get(context)
                .filter(|found| !found.empty)
                .and_then(
                    |found| match found.resources.dict().get(category_key(category)) {
                        Some(Object::Dict(dict)) => dict.get(name.as_bytes()).map(shape),
                        _ => None,
                    },
                ),
        };
        Ok(self.null_by(raw)?.map(Dangle::Item))
    }

    /// How a raw entry that defines nothing reads: `None` for an absent one.
    pub(crate) fn null_of(&mut self, raw: Option<&Object>) -> Result<Option<Null>, Error> {
        self.null_by(raw.map(shape))
    }

    /// [`Memo::null_of`] by the [`shape`] of the entry, where the entry itself is borrowed from
    /// this memo.
    fn null_by(&mut self, raw: Option<Result<ObjId, Null>>) -> Result<Option<Null>, Error> {
        Ok(match raw {
            None => None,
            Some(Err(own)) => Some(own),
            // Past a reference chain. Under the gs reading a member that is a single reference
            // or a loop reads as a value that defines nothing (D5 (c)), as `<< >>`.
            Some(Ok(id)) => Some(match self.end_value(id) {
                Ok(None) => self
                    .above_size(Some(&Object::Ref(id)))
                    .map_or(Null::Undefined, Null::AboveSize),
                Ok(Some(value)) if matches!(value.object(), Some(Object::Null)) => Null::Direct,
                Ok(Some(_)) => Null::Other,
                Err(error) if self.doc.gs_reading() && self.unusable(id, &error)? => Null::Other,
                Err(error) => return Err(error),
            }),
        })
    }

    /// The number above `/Size` that the reference `raw` leads to past a reference chain: an
    /// in-use entry there and no object, missing by ISO 32000-2 Table 15. `None` for any other
    /// value, a loop and a chain whose read fails included: such a reference is no number above
    /// `/Size`, and its error is met where its value is read.
    pub(crate) fn above_size(&self, raw: Option<&Object>) -> Option<ObjId> {
        let Some(Object::Ref(id)) = raw else {
            return None;
        };
        match self.doc.follow(*id) {
            Ok(Chain::End(end)) if self.doc.above_size(end) => Some(end),
            _ => None,
        }
    }

    /// Whether the number of `id` is a compressed object of an object stream.
    pub(crate) fn packed(&self, id: ObjId) -> bool {
        let entry = self.doc.store().file().map(|file| file.index());
        entry.is_some_and(|index| matches!(index.entries.get(&id.num), Some(Entry::Packed { .. })))
    }

    /// Whether gs stops reading the ExtGState `dict` at `key`, whose value is null or refers to an
    /// undefined object: at every key of its order, but at `/SMask` only where the reference leads
    /// to a number the cross-reference table does not hold, and at `/HT` only where the reference
    /// itself names one.
    pub(crate) fn stops_at_absent(&self, key: &[u8], dict: &Dict) -> bool {
        let named = dict.get(key).and_then(Object::as_ref_id);
        let at = match key {
            b"HT" => named,
            b"SMask" => named.and_then(|id| match self.doc.follow(id) {
                Ok(Chain::End(end)) => Some(end),
                _ => None,
            }),
            _ => return true,
        };
        let file = self.doc.store().file();
        at.is_some_and(|id| file.is_some_and(|file| !file.index().entries.contains_key(&id.num)))
    }

    /// The object at the end of the reference chain of `id` as a value; a loop refuses
    /// (D4).
    pub(crate) fn end_value(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        match self.doc.follow(id)? {
            Chain::End(end) => self.doc.value(end),
            Chain::Loop(at) => Err(crate::read::looped(id, at)),
        }
    }

    /// Whether the read of the reference `id` failed with `error` because gs reads it as no value:
    /// `id` names a compressed object that is a single reference, or its chain loops.
    pub(crate) fn unusable(&mut self, id: ObjId, error: &Error) -> Result<bool, Error> {
        if error.is_single_reference() {
            return Ok(self.doc.store().single_reference(id).is_some());
        }
        Ok(matches!(self.doc.follow(id), Ok(Chain::Loop(_))))
    }

    /// The reading of the own `/Resources` entry of the stream object `id`.
    pub(crate) fn resources_null(&mut self, id: ObjId) -> Result<Option<Null>, Error> {
        let value = self.doc.value(id)?;
        let dict = value.as_ref().and_then(Value::dict);
        self.null_of(dict.and_then(|dict| dict.get(b"Resources")))
    }

    /// [`Memo::category`] with the dangling flag of the category entry, read once per context and
    /// category.
    fn category_entry(
        &mut self,
        context: usize,
        category: Category,
    ) -> Result<(Sub<'d>, bool), Error> {
        let Some(found) = self.contexts.get(context) else {
            return Ok((None, false));
        };
        if let Some(entry) = found.categories.get(&category) {
            return Ok(entry.clone());
        }
        if found.empty {
            return Ok((None, false));
        }
        let resources = found.resources.clone();
        // The holder of a subdictionary: an object by reference or the holder of the resource
        // dictionary.
        let key = category_key(category);
        let present = resources.dict().get(key).is_some();
        let reference = match resources.dict().get(key) {
            Some(Object::Ref(id)) => {
                self.touch(*id)?;
                Some(*id)
            }
            Some(_) => {
                self.dict_of(&resources)?;
                None
            }
            None => None,
        };
        let read = resources.category(category)?;
        let sub = self.absorb(read).map(|sub| (sub, reference));
        let entry = (sub.clone(), present && sub.is_none());
        self.retain(2 * ENTRY, resources.holder())?;
        if let Some(found) = self.contexts.get_mut(context) {
            found.categories.insert(category, entry.clone());
        }
        Ok(entry)
    }

    /// The place of the direct entry `name` of the subdictionary `reference` (or of a direct
    /// subdictionary of the context) or the number of the value itself.
    fn place(
        value: &Value,
        context: usize,
        category: Category,
        reference: Option<ObjId>,
        name: &Name,
    ) -> Place {
        match (value.id(), reference) {
            (Some(id), _) => Place::Object(id),
            (None, Some(sub)) => Place::Entry(sub, name.clone()),
            (None, None) => Place::Local(context, category, name.clone()),
        }
    }

    /// A resource by name and its place; none gives `None`. Only for a lookup with an event
    /// (`ops::search`, [`crate::ops::search::Probe`]). A found one is remembered, a miss is not: N
    /// different missing names would otherwise grow the memory without a limit.
    ///
    pub(crate) fn lookup(
        &mut self,
        _: crate::ops::search::Probe,
        context: usize,
        category: Category,
        name: &Name,
    ) -> Result<Option<(Value, Place)>, Error> {
        if let Some(found) = self
            .contexts
            .get(context)
            .and_then(|found| found.lookups.get(&(category, name.clone())))
        {
            return Ok(Some(found.clone()));
        }
        let Some((sub, reference)) = self.category(context, category)? else {
            return Ok(None);
        };
        let read = sub.lookup(name.as_bytes())?;
        let Some(value) = self.absorb(read) else {
            return Ok(None);
        };
        self.hold(&value)?;
        let place = Self::place(&value, context, category, reference, name);
        self.retain(LOOKUP, Some(value.holder()))?;
        if let Some(entry) = self.contexts.get_mut(context) {
            entry
                .lookups
                .insert((category, name.clone()), (value.clone(), place.clone()));
        }
        Ok(Some((value, place)))
    }

    /// All resources of a category with their places (the capacity look-through).
    pub(crate) fn entries(
        &mut self,
        context: usize,
        category: Category,
    ) -> Result<Vec<(Name, Value, Place)>, Error> {
        let Some((sub, reference)) = self.category(context, category)? else {
            return Ok(Vec::new());
        };
        #[cfg(test)]
        {
            let object = match reference {
                Some(_) => self.sub_end(context, category)?,
                None => self.resources(context).and_then(Resources::holder),
            };
            if let Some(object) = object {
                look("entries", object, Some(category));
            }
        }
        let read = sub.entries()?;
        let entries = self.absorb(read);
        let mut out = Vec::with_capacity(entries.len());
        for (name, value) in entries {
            self.hold(&value)?;
            let place = Self::place(&value, context, category, reference, &name);
            out.push((name, value, place));
        }
        Ok(out)
    }

    pub(crate) fn resources(&self, context: usize) -> Option<&Resources<'d>> {
        self.contexts.get(context).map(|found| &found.resources)
    }

    /// The page annotations read with the `choice` of the run, once per run.
    pub(crate) fn annotations(
        &mut self,
        page: &Page<'d>,
        choice: crate::AnnotationChoice,
    ) -> Result<Arc<Vec<Annotation>>, Error> {
        if let Some(found) = &self.annotations {
            return Ok(found.clone());
        }
        let (read, omitted) = page.annotations_chosen(choice)?;
        self.annotations_omitted = omitted;
        self.keep_annotations(read)
    }

    /// The records of [`Memo::annotations`]'s reader, taken once.
    pub(crate) fn annotations_omitted(&mut self) -> ifpdf_model::Omissions {
        std::mem::take(&mut self.annotations_omitted)
    }

    /// The list of [`Memo::annotations`] read by the caller of the run of its annotation `index`
    /// alone, or of the flattening census (`None`): every later call of the run takes it; only
    /// that annotation is held, all of them in the census; the notes of the read are the
    /// caller's.
    pub(crate) fn given_annotations(
        &mut self,
        list: Arc<Vec<Annotation>>,
        index: Option<usize>,
    ) -> Result<(), Error> {
        let held = match index {
            Some(index) => list.get(index..=index).unwrap_or_default(),
            None => list.as_slice(),
        };
        for annotation in held {
            self.hold(&annotation.value)?;
            if let Some(appearance) = &annotation.appearance {
                self.hold(appearance)?;
            }
        }
        self.annotations = Some(list);
        Ok(())
    }

    /// The read list held and kept for the run.
    fn keep_annotations(
        &mut self,
        read: ifpdf_model::Read<Vec<Annotation>>,
    ) -> Result<Arc<Vec<Annotation>>, Error> {
        let list = self.absorb(read);
        for annotation in &list {
            self.hold(&annotation.value)?;
            if let Some(appearance) = &annotation.appearance {
                self.hold(appearance)?;
            }
        }
        let list = Arc::new(list);
        self.annotations = Some(list.clone());
        Ok(list)
    }

    /// The `/OC` visibility for printing with memory by key; on a miss each array the model reads
    /// goes into the work by its length, before its elements are read. `raw` is the value as in
    /// the file; `value` is the dereferenced one; `place` is where the direct `/OC` is written.
    /// The key is built without copying the file bytes. A hidden answer, a cached one included,
    /// sets [`Memo::hid`].
    ///
    /// With `groups`, also the layer set of the groups the value names ([`Layers::members`]),
    /// cached with the visibility by the same key; on a miss what the model reads again goes into
    /// the work again. Without `groups` the set is 0, the empty one.
    pub(crate) fn visible(
        &mut self,
        layers: &Layers<'d>,
        raw: &Object,
        value: Option<&Value>,
        place: OcPlace,
        groups: bool,
    ) -> Result<OcSeen, Error> {
        let key =
            VisibleKey::of(raw, value.and_then(Value::dict)).unwrap_or(VisibleKey::Place(place));
        let Evaluation { visible, kind, .. } = match self.visible.get(&key) {
            Some(found) => *found,
            None => {
                if let Object::Ref(id) = raw {
                    self.touch(*id)?;
                }
                let read = layers.visible_metered(raw, &mut |items| self.charge_oc(items))?;
                let found = self.absorb(read);
                self.retain(2 * ENTRY, None)?;
                self.visible.insert(key.clone(), found);
                found
            }
        };
        self.hid |= !visible;
        let seen = |set| OcSeen { visible, set, kind };
        if !groups {
            return Ok(seen(0));
        }
        if let Some(found) = self.members.get(&key) {
            return Ok(seen(*found));
        }
        let mut ids = layers.members_metered(raw, &mut |items| self.charge_oc(items))?;
        // The sort and the lookup below go over every group the value names: charged by the length
        // as a union's copy is.
        self.charge(ids.len(), None)?;
        ids.sort_unstable();
        ids.dedup();
        let set = self.layer_set(ids)?;
        self.retain(ENTRY, None)?;
        self.members.insert(key, set);
        Ok(seen(set))
    }

    /// The elements `items` of an array the model is about to read for an `/OC`: into the work and
    /// the memory estimate.
    fn charge_oc(&mut self, items: usize) -> Result<(), Error> {
        self.charge(items, None)?;
        self.objects = self.objects.saturating_add(items.saturating_mul(TARGET));
        Ok(())
    }

    /// The index of the layer set `ids` (sorted, without repeats); a new set is charged to `held`
    /// by its length.
    fn layer_set(&mut self, ids: Vec<ObjId>) -> Result<u32, Error> {
        if ids.is_empty() {
            return Ok(0);
        }
        if let Some(found) = self.layer_sets.index.get(ids.as_slice()) {
            return Ok(*found);
        }
        self.retain(
            ids.len().saturating_mul(std::mem::size_of::<ObjId>()) + 2 * ENTRY,
            None,
        )?;
        let set: Arc<[ObjId]> = ids.into();
        let index = u32::try_from(self.layer_sets.sets.len()).unwrap_or(u32::MAX);
        self.layer_sets.sets.push(set.clone());
        self.layer_sets.index.insert(set, index);
        Ok(index)
    }

    /// The union of the layer sets `a` and `b`, by index; a new pair is charged to the page's
    /// elements by the length of both sets.
    pub(crate) fn layer_union(&mut self, a: u32, b: u32) -> Result<u32, Error> {
        if a == b || b == 0 {
            return Ok(a);
        }
        if a == 0 {
            return Ok(b);
        }
        let pair = (a.min(b), a.max(b));
        if let Some(found) = self.layer_sets.unions.get(&pair) {
            return Ok(*found);
        }
        // The copy, the sort and the lookup of a new pair go over both sets, also when the union
        // is a set that exists: charged to the page's elements by their length, or a nesting of
        // contexts with `BDC /OC` of earlier groups inside later ones gives quadratically many
        // pairs of linear work outside the page limits.
        let both = self.layer_groups(a).len() + self.layer_groups(b).len();
        self.charge(both, None)?;
        let mut ids: Vec<ObjId> = self.layer_groups(a).to_vec();
        ids.extend_from_slice(self.layer_groups(b));
        ids.sort_unstable();
        ids.dedup();
        let set = self.layer_set(ids)?;
        self.retain(ENTRY, None)?;
        self.layer_sets.unions.insert(pair, set);
        Ok(set)
    }

    /// The groups of the layer set `index`, sorted, without repeats; an unknown index is empty.
    pub(crate) fn layer_groups(&self, index: u32) -> &Arc<[ObjId]> {
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        self.layer_sets
            .sets
            .get(index)
            .unwrap_or(&self.layer_sets.empty)
    }
}

/// The layer context sets of a run: every distinct set of groups once, as one shared `Arc`, by
/// index; index 0 is the empty set.
struct LayerSets {
    empty: Arc<[ObjId]>,
    sets: Vec<Arc<[ObjId]>>,
    index: BTreeMap<Arc<[ObjId]>, u32>,
    /// The union of two sets by their indexes, the smaller first.
    unions: BTreeMap<(u32, u32), u32>,
}

impl Default for LayerSets {
    fn default() -> LayerSets {
        let empty: Arc<[ObjId]> = Arc::from(Vec::new());
        LayerSets {
            sets: vec![empty.clone()],
            empty,
            index: BTreeMap::new(),
            unions: BTreeMap::new(),
        }
    }
}

impl Reads for Memo<'_> {
    fn fetch(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        if let Some(found) = self.values.get(&id) {
            return Ok(found.clone());
        }
        let value = match self.touch(id)? {
            Some(_) => self.doc.value(id)?,
            None => None,
        };
        self.values.insert(id, value.clone());
        Ok(value)
    }

    fn follow(&mut self, id: ObjId) -> Result<Chain, Error> {
        self.doc.follow(id)
    }

    fn profile_header(&mut self, profile: &Value) -> IccHeader {
        if self.icc == IccRead::Off {
            return IccHeader::Unknown;
        }
        let id = profile.id().unwrap_or_else(|| profile.holder());
        if let Some(found) = self.headers.get(&id) {
            return *found;
        }
        let found = self.header(id, profile);
        self.headers.insert(id, found);
        found
    }

    fn ink(&mut self, written: &Name) -> Result<Name, Error> {
        let (spent, limits) = (&mut self.spent, &self.limits);
        self.inks
            .ink(written, |bytes| retained(spent, limits, bytes, None))
    }

    fn walked(&mut self, elements: usize) -> Result<(), Error> {
        self.charge(elements, None)
    }

    fn again(&mut self, list: &Value, elements: usize, free: usize) -> Result<(), Error> {
        if elements <= free {
            return Ok(());
        }
        let place = spot(list);
        if self.walks.contains(&place) {
            return self.charge(elements, Some(place.0));
        }
        self.retain(spot_bytes(&place), Some(place.0))?;
        self.walks.insert(place);
        Ok(())
    }

    fn table_len(&mut self, lookup: &Value) -> Option<usize> {
        let id = lookup.id().unwrap_or_else(|| lookup.holder());
        if let Some(found) = self.tables.get(&id) {
            return *found;
        }
        let found = self.decoded_len(lookup);
        self.tables.insert(id, found);
        found
    }

    fn device_by_n(&self) -> bool {
        self.icc == IccRead::Device
    }

    fn size_miss(&self, raw: &Object) -> Option<ObjId> {
        self.above_size(Some(raw))
    }
}

/// What [`Memo::null_of`] reads of a raw entry without a copy of it: the reference it is, or the
/// reading of a direct value. A miss asks this at every use, and the entry may be the page's whole
/// `/Resources`.
fn shape(raw: &Object) -> Result<ObjId, Null> {
    match raw {
        Object::Ref(id) => Ok(*id),
        Object::Null => Err(Null::Direct),
        _ => Err(Null::Other),
    }
}

/// A category key in a resource dictionary (Table 33).
pub(crate) fn category_key(category: Category) -> &'static [u8] {
    match category {
        Category::ExtGState => b"ExtGState",
        Category::ColorSpace => b"ColorSpace",
        Category::Pattern => b"Pattern",
        Category::Shading => b"Shading",
        Category::XObject => b"XObject",
        Category::Font => b"Font",
        Category::Properties => b"Properties",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The store of the inks holds the written name, so the address of a freed name does not
    /// come back with the ink of another; a refused charge makes no copy.
    #[test]
    fn cut_names_keep_their_ink() {
        let written = |index: usize| Name::new(format!("{index:04}\0x").into_bytes());
        let mut inks = InkNames::default();
        for index in 0..1000 {
            let ink = inks.ink(&written(index), |_| Ok(())).expect("ink");
            assert_eq!(ink.as_bytes(), format!("{index:04}").as_bytes());
        }
        assert_eq!(inks.made, 1000);
        let mut inks = InkNames::default();
        let refused = inks.ink(&written(0), |bytes| {
            assert_eq!(bytes, ENTRY + 6 + 4);
            Err(limit("refused", None))
        });
        assert_eq!(refused.expect_err("a refusal").kind, ErrorKind::Limit);
        assert_eq!(inks.made, 0);
    }

    fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
        let mut object = format!("<<{dict} /Length {}>>stream\n", data.len()).into_bytes();
        object.extend_from_slice(data);
        object.extend_from_slice(b"\nendstream");
        object
    }

    /// A document of the catalog, an empty page tree and `streams`, from object 3 on: the
    /// dictionary without `/Length`, the data.
    fn streams(streams: &[(&str, Vec<u8>)]) -> Document {
        let mut objects = vec![
            b"<</Type /Catalog /Pages 2 0 R>>".to_vec(),
            b"<</Type /Pages /Kids [] /Count 0>>".to_vec(),
        ];
        for (dict, data) in streams {
            objects.push(stream(dict, data));
        }
        let bytes = ifpdf_model::Bytes::from(ifpdf_cos::testing::document(&objects));
        Document::open(bytes, &ifpdf_model::Limits::default()).expect("file")
    }

    /// A decode is charged what its filters did, a failure too, and a failure is kept for its way
    /// of reading; a chain whose middle is not larger than its end costs its data.
    ///
    #[test]
    fn a_decode_costs_what_its_filters_did() {
        use ifpdf_cos::testing::{ascii85, zlib, zlib_unfinished};
        const MIB: usize = 1 << 20;
        const TWO: &str = "/Filter [/FlateDecode /FlateDecode]";
        // A zlib stream of empty stored blocks: 1 MiB that gives nothing.
        let mut empty = vec![0x78, 0x01];
        while empty.len() < MIB {
            empty.extend_from_slice(&[0, 0, 0, 0xff, 0xff]);
        }
        empty.extend_from_slice(&[1, 0, 0, 0xff, 0xff, 0, 0, 0, 1]);
        let data = b"0 g ".repeat(1000);
        // A block of the reserved type after the data (RFC 1951, 3.2.3).
        let mut fault = zlib_unfinished(&data);
        fault.push(0x07);
        let doc = streams(&[
            (TWO, zlib(&vec![0; MIB])),
            (TWO, zlib(&empty)),
            (
                "/Filter [/ASCII85Decode /FlateDecode]",
                ascii85(&zlib(&data)),
            ),
            ("/Filter [/FlateDecode /DCTDecode]", zlib(&data)),
            ("/Filter /FlateDecode", fault),
        ]);
        let value = |number: u32| {
            let value = doc.value(ObjId::new(number, 0)).expect("read");
            value.expect("a stream")
        };
        let memo = || Memo::new(&doc, Limits::default(), IccRead::Count, Arc::default());

        let mut run = memo();
        let broken = run.decode(&value(3)).expect_err("a broken end");
        let spent = run.spent.decoded;
        assert!(spent >= MIB, "{spent}");
        assert_eq!(run.decode(&value(3)).expect_err("kept"), broken);
        assert_eq!(run.spent.decoded, spent, "a kept failure costs nothing");

        let mut run = memo();
        assert_eq!(run.decode(&value(4)).expect("whole").len(), 0);
        assert!(run.spent.decoded >= MIB, "{}", run.spent.decoded);

        let mut run = memo();
        assert_eq!(run.decode(&value(5)).expect("whole")[..], data);
        assert_eq!(run.spent.decoded, data.len());

        let mut run = memo();
        let image = run.decode(&value(6)).expect_err("an image");
        assert_eq!(image.kind, ErrorKind::Unsupported);
        assert_ne!(run.spent.decoded, 0);

        let mut run = memo();
        run.decode(&value(7)).expect_err("a data error");
        let spent = run.spent.decoded;
        let (bytes, kind) = run.decode_content(&value(7)).expect("the bytes before");
        assert!(matches!(kind, Some(GsDecode::Fault(_))), "{kind:?}");
        assert_eq!(bytes[..], data);
        assert_eq!(run.spent.decoded - spent, data.len());
    }

    /// The runs of one interpreter read a profile once, and each page has the notes and the
    /// charge it has alone, whatever the pages before it had left. The profile has no header and
    /// the `/Alternate /Pattern`, so its answer is a note of the page.
    #[test]
    fn a_profile_is_read_once_an_interpreter() {
        use crate::{Interpreter, NoSink, Options};
        use ifpdf_cos::testing::{ascii_hex, zlib};
        use std::sync::atomic::Ordering;
        const DECODED: usize = 100_000;
        // The data of the profile, what each page leaves of the budget, the profiles decoded.
        let mut hex = ascii_hex(&[b'0'; 128]);
        hex.push(b'>');
        hex.resize(DECODED, b' ');
        let rows: [(&str, Vec<u8>, &[usize], usize); 4] = [
            ("", vec![b'0'; 10_000], &[90_000, 80_000, 5_000], 2),
            (
                "/Filter /FlateDecode",
                zlib(&[b'0'; 10_000]),
                &[90_000, 80_000, 5_000],
                2,
            ),
            (
                "/Filter /FlateDecode /DecodeParms <</Predictor 12 /Columns 20000>>",
                zlib(&[0; 1_000]),
                &[80_000, 90_000, 5_000],
                2,
            ),
            ("/Filter /ASCIIHexDecode", hex, &[30_000, 90_000], 2),
        ];
        for (filter, data, left, decodes) in rows {
            let mut objects = vec![
                b"<</Type /Catalog /Pages 2 0 R>>".to_vec(),
                Vec::new(),
                stream(&format!("{filter} /N 3 /Alternate /Pattern"), &data),
            ];
            let mut kids = String::new();
            for left in left {
                let mut content = b"/C cs".to_vec();
                content.resize(DECODED - left, b' ');
                let page = objects.len() + 1;
                kids.push_str(&format!("{page} 0 R "));
                objects.push(
                    format!(
                        "<</Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents {} 0 R \
                         /Resources <</ColorSpace <</C [/ICCBased 3 0 R]>>>>>>",
                        page + 1
                    )
                    .into_bytes(),
                );
                objects.push(stream("", &content));
            }
            objects[1] =
                format!("<</Type /Pages /Kids [{kids}] /Count {}>>", left.len()).into_bytes();
            let bytes = ifpdf_model::Bytes::from(ifpdf_cos::testing::document(&objects));
            let doc = Document::open(bytes, &ifpdf_model::Limits::default()).expect("file");
            let interpreter = || {
                let options = Options {
                    limits: Limits {
                        decoded: DECODED,
                        ..Limits::default()
                    },
                    ..Options::default()
                };
                let mut it = Interpreter::new(&doc, options).expect("interpreter").value;
                it.set_gs_reading(true);
                it
            };
            let answer = |it: &Interpreter<'_>, page: usize| {
                let page = doc.page(page).expect("read").expect("a page");
                let outcome = it.run(&page, &mut NoSink).expect("run");
                (outcome.warnings, outcome.spent.decoded)
            };
            let shared = interpreter();
            for (index, left) in left.iter().enumerate() {
                let found = answer(&shared, index + 1);
                assert_eq!(found, answer(&interpreter(), index + 1), "{filter} {left}");
                let whole = *left > 5_000;
                assert_eq!(found.0.is_empty(), !whole, "{filter} {left}: {:?}", found.0);
            }
            let read = shared.profiles.decodes.load(Ordering::Relaxed);
            assert_eq!(read, decodes, "{filter}");
        }
    }
}
