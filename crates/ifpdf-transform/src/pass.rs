//! The context pass (T9): the interpreter over all calls of all pages; for each colour-setting
//! place — a set of written results (identical bytes are no conflict), resource entries,
//! `/Default*` uses, masks (T6), overprint (T5) and refusals.
//!
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_color::function::{Function, Node, Reader};
use ifpdf_color::{Converter, Intent, Reading, intent_of};
use ifpdf_content::{
    BlackPoint, Color, ColorSpace, Flow, GState, Lookup, Operator, Paint, PaintKind, PatternRef,
    Pos, Scope, Sink, Span, Src, StreamRef,
};
use ifpdf_model::filter::Work;
use ifpdf_model::{
    Body, Category, Chain, Dict, Document, ErrorKind, Name, ObjId, Object, Parsed, Put, Rect,
    Resources, Step, Value,
};

use crate::numbers;
use crate::plan::{ColorTarget, Model};
use crate::spaces::{ENTRY, weight, weight_of};

/// The profile unpacking limit when comparing with P.
pub(crate) const PROFILE: usize = 64 << 20;

/// A resource dictionary by its place: the object that holds it and the way to it there. Ordinary
/// ones come first, those written in the holder's `/Resources` before the objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ResDict {
    pub holder: ObjId,
    /// [`OWN`], [`WHOLE`], or from [`PATHS`] on the number of a path in [`Places`].
    at: u32,
}

/// The dictionary is written in the `/Resources` of its holder.
const OWN: u32 = 0;
/// The dictionary is the holder itself.
const WHOLE: u32 = 1;
/// The number of the first path in [`Places`].
const PATHS: u32 = 2;

impl ResDict {
    /// The `/Resources` written in `holder`.
    pub(crate) fn own(holder: ObjId) -> ResDict {
        ResDict { holder, at: OWN }
    }

    /// The object `holder` itself.
    pub(crate) fn object(holder: ObjId) -> ResDict {
        ResDict { holder, at: WHOLE }
    }

    /// The same place in `holder`, a copy of the object.
    pub(crate) fn moved(self, holder: ObjId) -> ResDict {
        ResDict { holder, ..self }
    }
}

/// The paths of the resource dictionaries that lie deeper than the `/Resources` of their holder, as
/// those of a Type 3 font written in a `/Font` dictionary. One table serves a whole run, with all its
/// rounds and tries: what is keyed by a [`ResDict`] outlives the [`Collected`] it was found in, so
/// a number stands for one path to the end. An ordinary dictionary never asks it.
#[derive(Clone, Default)]
pub(crate) struct Places(Rc<RefCell<Paths>>);

#[derive(Default)]
struct Paths {
    numbers: BTreeMap<Rc<[Step]>, u32>,
    paths: Vec<Rc<[Step]>>,
    /// The bytes of the table, and those of them that no [`Collected::stored`] counts yet.
    bytes: usize,
    fresh: usize,
    /// The look-ups since the last [`Places::take_work`].
    work: u64,
}

impl Paths {
    /// A look-up of `path`: its steps, and one for each 64 bytes of their names.
    fn count(&mut self, path: &[Step]) {
        let names = names_of(path) as u64 / 64;
        self.work = self.work.saturating_add(path.len() as u64 + names);
    }
}

/// The bytes of the names in `path`.
fn names_of(path: &[Step]) -> usize {
    let bytes = path.iter().map(|step| match step {
        Step::Key(key) => key.name().as_bytes().len(),
        Step::Index(_) => 0,
    });
    bytes.sum()
}

impl Places {
    pub(crate) fn of(&self, resources: &Resources<'_>) -> Option<ResDict> {
        Some(self.at(resources.holder()?, resources.path()))
    }

    /// The dictionary at `path` of `holder`.
    pub(crate) fn at(&self, holder: ObjId, path: &[Step]) -> ResDict {
        match path {
            [] => ResDict::object(holder),
            [Step::Key(key)] if key.name().as_bytes() == b"Resources" => ResDict::own(holder),
            _ => ResDict {
                holder,
                at: self.number(path),
            },
        }
    }

    fn number(&self, path: &[Step]) -> u32 {
        let mut table = self.0.borrow_mut();
        table.count(path);
        if let Some(number) = table.numbers.get(path) {
            return *number;
        }
        let number = u32::try_from(table.paths.len()).map_or(u32::MAX, |len| len + PATHS);
        let path: Rc<[Step]> = path.into();
        let bytes =
            2 * size_of::<Rc<[Step]>>() + size_of::<u32>() + size_of_val(&*path) + names_of(&path);
        table.bytes += bytes;
        table.fresh += bytes;
        table.paths.push(path.clone());
        table.numbers.insert(path, number);
        number
    }

    /// The path with a number.
    fn numbered(&self, dict: ResDict) -> Option<Rc<[Step]>> {
        let index = usize::try_from(dict.at.checked_sub(PATHS)?).ok()?;
        let mut table = self.0.borrow_mut();
        let path = table.paths.get(index)?.clone();
        table.count(&path);
        Some(path)
    }

    /// The way to `dict` in its holder.
    pub(crate) fn path(&self, dict: ResDict) -> Vec<Step> {
        match dict.at {
            OWN => vec![Step::Key(Name::new(&b"Resources"[..]).into())],
            WHOLE => Vec::new(),
            _ => self.numbered(dict).map_or(Vec::new(), |path| path.to_vec()),
        }
    }

    /// `dict` in its holder `body`.
    pub(crate) fn find<'p>(&self, dict: ResDict, body: &'p Body) -> Option<&'p Dict> {
        let holder = match body {
            Body::Object(object) => object.as_dict(),
            Body::Stream(stream) => Some(&stream.dict),
        };
        match dict.at {
            OWN => return holder?.get(b"Resources")?.as_dict(),
            WHOLE => return holder,
            _ => {}
        }
        let path = self.numbered(dict)?;
        let mut steps = path.iter();
        let mut at = match body {
            Body::Object(object) => object,
            Body::Stream(stream) => match steps.next()? {
                Step::Key(key) => stream.dict.get(key.name().as_bytes())?,
                Step::Index(_) => return None,
            },
        };
        for step in steps {
            at = match (step, at) {
                (Step::Key(key), Object::Dict(dict)) => dict.get(key.name().as_bytes())?,
                (Step::Index(index), Object::Array(items)) => items.get(*index)?,
                _ => return None,
            };
        }
        at.as_dict()
    }

    /// What `read` finds in `dict`, which is not copied.
    pub(crate) fn read<T>(
        &self,
        doc: &Document,
        dict: ResDict,
        read: impl FnOnce(&Dict) -> Option<T>,
    ) -> Option<T> {
        let parsed = doc.get(dict.holder).ok()??;
        read(self.find(dict, &parsed.body)?)
    }

    /// `dict` as a value of the file.
    pub(crate) fn value(&self, doc: &Document, dict: ResDict) -> Option<Value> {
        let mut at = doc.value(dict.holder).ok()??;
        for step in self.path(dict) {
            at = match step {
                Step::Key(key) => at.key(key.name().as_bytes())?,
                Step::Index(index) => at.item(index)?,
            };
        }
        Some(at)
    }

    /// Changes `dict` in its holder `put`, if it stands there.
    pub(crate) fn edit(&self, dict: ResDict, put: &mut Put, change: &dyn Fn(&mut Dict)) {
        let path = self.path(dict);
        match put {
            Put::Object(object) => edit_object(object, &path, change),
            Put::Stream { dict, .. } => edit_dict(dict, &path, change),
        }
    }

    /// The bytes of the whole table: a round begins with them.
    pub(crate) fn bytes(&self) -> usize {
        self.0.borrow().bytes
    }

    /// The bytes of the paths met since the last call.
    pub(crate) fn take_stored(&self) -> usize {
        std::mem::take(&mut self.0.borrow_mut().fresh)
    }

    /// The work of the look-ups since the last call.
    pub(crate) fn take_work(&self) -> u64 {
        std::mem::take(&mut self.0.borrow_mut().work)
    }
}

fn edit_object(object: &mut Object, path: &[Step], change: &dyn Fn(&mut Dict)) {
    match (object, path.split_first()) {
        (Object::Dict(dict), _) => edit_dict(dict, path, change),
        (Object::Array(items), Some((Step::Index(index), rest))) => {
            if let Some(item) = items.get_mut(*index) {
                edit_object(item, rest, change);
            }
        }
        _ => {}
    }
}

fn edit_dict(dict: &mut Dict, path: &[Step], change: &dyn Fn(&mut Dict)) {
    match path.split_first() {
        None => change(dict),
        Some((Step::Key(key), rest)) => {
            if !dict.contains_key(key.name().as_bytes()) {
                return;
            }
            // Taken out of its place and put back there: no copy of it.
            if let Some(mut child) = dict.insert(key.name().clone(), Object::Null) {
                edit_object(&mut child, rest, change);
                dict.insert(key.name().clone(), child);
            }
        }
        Some((Step::Index(_), _)) => {}
    }
}

/// What a kept value has on the heap beside its own size, by capacity.
pub(crate) trait Held {
    fn held(&self) -> usize {
        0
    }
}

macro_rules! flat {
    ($($kind:ty),* $(,)?) => {$(impl Held for $kind {})*};
}
flat!(
    u8,
    u64,
    Span,
    [bool; 3],
    [Option<Span>; 2],
    (),
    bool,
    usize,
    ObjId,
    ResDict,
    SetKey,
    PosKey,
    DnPath,
    DnUse,
    EntryDict,
    Kind,
    Paints,
    &'static str,
    crate::lexical::Caller,
);

impl Held for String {
    fn held(&self) -> usize {
        self.capacity()
    }
}

impl Held for Vec<u8> {
    fn held(&self) -> usize {
        self.capacity()
    }
}

impl Held for Vec<u64> {
    fn held(&self) -> usize {
        self.capacity() * size_of::<u64>()
    }
}

impl Held for Name {
    fn held(&self) -> usize {
        self.as_bytes().len()
    }
}

impl<T: Held> Held for Option<T> {
    fn held(&self) -> usize {
        self.as_ref().map_or(0, Held::held)
    }
}

macro_rules! held_together {
    ($($part:ident)*) => {
        impl<$($part: Held),*> Held for ($($part,)*) {
            fn held(&self) -> usize {
                #[allow(non_snake_case)]
                let ($($part,)*) = self;
                0usize$(.saturating_add($part.held()))*
            }
        }
    };
}
held_together!(A B);
held_together!(A B C);
held_together!(A B C D);
held_together!(A B C D E);
held_together!(A B C D E F);

impl Held for Unit {
    fn held(&self) -> usize {
        match self {
            Unit::Entry((_, name)) | Unit::ShadingEntry((_, name)) => name.held(),
            Unit::Stream(_) | Unit::Page(_) | Unit::Object(_) | Unit::None => 0,
        }
    }
}

impl Held for Edit {
    fn held(&self) -> usize {
        match self {
            Edit::Replace(text) | Edit::Insert(text) => text.capacity(),
        }
    }
}

/// Of a place just made: its lists count as they grow.
impl Held for Place {
    fn held(&self) -> usize {
        match &self.operands {
            Kept::Name(name) => name.capacity(),
            Kept::Numbers(_) | Kept::None => 0,
        }
    }
}

/// The lists and sets of these count as they grow.
impl<T> Held for BTreeSet<T> {}
impl Held for Vec<usize> {}
impl Held for ImageUse {}
impl Held for ShadingUse {}

/// A node of a set has room for so many members.
const NODE: usize = 11;

fn add(stored: &mut usize, bytes: usize) {
    *stored = stored.saturating_add(bytes);
}

/// The one way into a set that can grow with the operators, calls, pages or signatures: a new
/// member counts in `stored` ([`Collected::stored`]), twice its size, as a set filled in order
/// leaves its nodes half empty, with what it has on the heap.
pub(crate) trait KeepSet<T> {
    fn keep(&mut self, member: T, stored: &mut usize) -> bool;
    /// The same for a set inside a record, where most have a few members: a node with the first.
    fn keep_inside(&mut self, member: T, stored: &mut usize) -> bool;
}

impl<T: Ord + Held> KeepSet<T> for BTreeSet<T> {
    fn keep(&mut self, member: T, stored: &mut usize) -> bool {
        let bytes = 2 * size_of::<T>() + member.held();
        let new = self.insert(member);
        if new {
            add(stored, bytes);
        }
        new
    }

    fn keep_inside(&mut self, member: T, stored: &mut usize) -> bool {
        let room = match self.len() {
            0 => NODE * size_of::<T>(),
            1..NODE => 0,
            _ => 2 * size_of::<T>(),
        };
        let bytes = room + member.held();
        let new = self.insert(member);
        if new {
            add(stored, bytes);
        }
        new
    }
}

/// As [`KeepSet`], for a map: the value of `key`, made where there is none.
pub(crate) trait KeepMap<K, V> {
    fn keep_at(&mut self, key: K, stored: &mut usize, make: impl FnOnce() -> V) -> &mut V;
}

impl<K: Ord + Held, V: Held> KeepMap<K, V> for BTreeMap<K, V> {
    fn keep_at(&mut self, key: K, stored: &mut usize, make: impl FnOnce() -> V) -> &mut V {
        let bytes = 2 * (size_of::<K>() + size_of::<V>()) + key.held();
        self.entry(key).or_insert_with(|| {
            let value = make();
            add(stored, bytes.saturating_add(value.held()));
            value
        })
    }
}

/// As [`KeepSet`], for a list: what it grows by counts.
pub(crate) trait KeepList<T> {
    /// The member itself; what it has on the heap is the caller's to count.
    fn keep_bare(&mut self, member: T, stored: &mut usize);
    fn keep_last(&mut self, member: T, stored: &mut usize)
    where
        T: Held;
}

impl<T> KeepList<T> for Vec<T> {
    fn keep_bare(&mut self, member: T, stored: &mut usize) {
        let room = self.capacity();
        self.push(member);
        add(stored, (self.capacity() - room) * size_of::<T>());
    }

    fn keep_last(&mut self, member: T, stored: &mut usize)
    where
        T: Held,
    {
        add(stored, member.held());
        self.keep_bare(member, stored);
    }
}

/// The place of the operator at `span`, made where there is none, with its key.
pub(crate) fn place_at<'p>(
    places: &'p mut BTreeMap<SetKey, Place>,
    stored: &mut usize,
    span: Span,
    make: impl FnOnce() -> Place,
) -> (SetKey, &'p mut Place) {
    let first = SetKey(span);
    let key = places.get_key_value(&first).map_or(first, |(key, _)| *key);
    (key, places.keep_at(first, stored, make))
}

/// A `/ColorSpace` entry of a resource dictionary.
pub(crate) type ResEntry = (ResDict, Name);

/// The dictionary a direct `/Pattern` or `/Shading` entry is written in: the object the
/// edit goes to. An indirect subdictionary is one place whatever resource dictionaries name
/// it, so contexts, masks and writes meet at its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum EntryDict {
    /// The subdictionary is written in this resource dictionary.
    Res(ResDict),
    /// The subdictionary is the indirect object of this number.
    Sub(ObjId),
}

/// Entry of a direct `/Pattern` or `/Shading` value: its dictionary and name.
pub(crate) type ShadingEntry = (EntryDict, Name);

/// Where a shading edit goes (step 2.1).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ShadingAt {
    /// The shading object of this number.
    Object(ObjId),
    /// The pattern object of this number holds the shading directly.
    Pattern(ObjId),
    /// A direct entry of a `/Pattern` (`pattern`, holding the shading directly) or
    /// `/Shading` resource dictionary.
    Entry {
        dict: EntryDict,
        pattern: bool,
        name: Name,
    },
}

/// What a refusal lifted by `Plan::keep_unconverted` leaves as written (the design table
/// T1–T21): the unit that keeps the object's meaning. A unit is not converted, and everything
/// it reaches keeps its bytes (principle 1).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Unit {
    /// A content stream by number: a form, a pattern cell, a glyph, an appearance, a
    /// `/Contents` part.
    Stream(ObjId),
    /// A page by number from 1: all its `/Contents` parts, which read as one stream
    /// (ISO 32000-2 7.7.3.3, Table 31).
    Page(usize),
    /// An image (with its `/SMask` and `/Mask`), a shading or another object, in all its calls.
    Object(ObjId),
    /// A `/ColorSpace` resource entry: every stream that looks it up.
    Entry(ResEntry),
    /// A direct shading in a `/Pattern` or `/Shading` resource entry: that entry.
    ShadingEntry(ShadingEntry),
    /// Class N: not an object (the plan, profiles, step combinations, limits, encoder faults);
    /// a refusal with or without the key.
    None,
}

impl Unit {
    /// The unit of a place in a content stream: a place in a page's content keeps the page.
    pub(crate) fn at(span: &Span, page: usize) -> Unit {
        match span.from.stream {
            StreamRef::Contents { .. } => Unit::Page(page),
            StreamRef::Object(id) => Unit::Stream(id),
        }
    }
}

impl std::fmt::Display for Unit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = |name: &Name| String::from_utf8_lossy(name.as_bytes()).into_owned();
        match self {
            Unit::Stream(id) | Unit::Object(id) => write!(f, "obj {} {}", id.num, id.r#gen),
            Unit::Page(number) => write!(f, "page {number}"),
            Unit::Entry((dict, entry)) => write!(
                f,
                "obj {} {} /ColorSpace /{}",
                dict.holder.num,
                dict.holder.r#gen,
                name(entry)
            ),
            Unit::ShadingEntry((dict, entry)) => {
                let holder = match dict {
                    EntryDict::Res(dict) => dict.holder,
                    EntryDict::Sub(id) => *id,
                };
                write!(f, "obj {} {} /{}", holder.num, holder.r#gen, name(entry))
            }
            Unit::None => f.write_str("none"),
        }
    }
}

/// The unit of a shading edit (T1, T17): the shading or pattern object; a direct one: its entry.
pub(crate) fn shading_unit(at: &ShadingAt) -> Unit {
    match at {
        ShadingAt::Object(id) | ShadingAt::Pattern(id) => Unit::Object(*id),
        ShadingAt::Entry { dict, name, .. } => Unit::ShadingEntry((*dict, name.clone())),
    }
}

/// The codes of class N whatever their producer (the design table, T21).
const CLASS_N: [&str; 7] = [
    crate::code::LIMIT,
    crate::code::DESTINATION,
    crate::code::INTENT_MISMATCH,
    crate::code::IMAGE_ENCODE,
    crate::code::GROUP_SPACE,
    crate::code::CLAIM,
    crate::code::BLACK_THRESHOLD,
];

/// The units one repeat of the colour pass leaves as written; empty without
/// `Plan::keep_unconverted`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Unconverted {
    /// The key is on: page-tree nodes are region roots (`copies.rs` `plan`).
    pub on: bool,
    pub units: BTreeSet<Unit>,
}

impl Unconverted {
    pub(crate) fn has(&self, unit: &Unit) -> bool {
        self.units.contains(unit)
    }

    pub(crate) fn stream(&self, id: ObjId) -> bool {
        self.has(&Unit::Stream(id))
    }

    pub(crate) fn object(&self, id: ObjId) -> bool {
        self.has(&Unit::Object(id))
    }

    /// A page left as written: the page or one of its `/Contents` parts (T14 names a part).
    pub(crate) fn page(&self, number: usize, contents: &[ObjId]) -> bool {
        self.has(&Unit::Page(number)) || contents.iter().any(|id| self.stream(*id))
    }
}

/// A place edit: a replacement of a span or an insertion at its end.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Edit {
    Replace(Vec<u8>),
    Insert(Vec<u8>),
}

/// A colour-setting place: the operator and the written results per call.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    pub name: SetName,
    /// A result is of a call where the colour was painted with (the intent is the painting's);
    /// else of the state after the operator.
    painted: bool,
    pub operands: Kept,
    /// The results, sorted, each once; those without a painting go with the first painted one.
    results: Vec<Option<Edit>>,
    /// The operator where its stream is another part of `/Contents` than in the key: for a message.
    pub also: BTreeSet<Span>,
    /// The resource dictionaries in force where it runs, sorted (`None`: the stream has none of its
    /// own that is known): for a colour that may be written in DeviceN.
    pub dicts: Vec<Option<ResDict>>,
    /// `sc`, `scn`, `SC`, `SCN`: a call reached it in the target's own space, where the numbers
    /// stay.
    pub stays: bool,
    /// The same: in another space that stays and takes as many operands. Any other text of the
    /// operator is wrong for that call.
    pub foreign: bool,
}

/// A setting written whole: it sets the space too, whatever was in force before.
#[derive(Clone, Debug)]
pub(crate) struct Whole {
    pub text: Vec<u8>,
    /// In the DeviceN of the process inks, by its name in the resources; else `k`, `K`.
    pub named: bool,
}

pub(crate) type Wholes = BTreeMap<SetKey, Whole>;

/// The text of a setting in the written file.
pub(crate) enum Written<'a> {
    Whole(&'a Whole),
    Edit(&'a Edit),
    /// As it stands.
    Kept,
    /// Different results across calls: refused.
    Several,
}

// A page can set many colours, and each setting keeps one.
const _: () = assert!(size_of::<Place>() <= 120);

/// The name of a colour operator, or `BI`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SetName {
    length: u8,
    text: [u8; 3],
}

impl SetName {
    pub(crate) fn new(name: &[u8]) -> SetName {
        let mut text = [0; 3];
        for (to, from) in text.iter_mut().zip(name) {
            *to = *from;
        }
        SetName {
            length: name.len().min(text.len()) as u8,
            text,
        }
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        self.text.get(..self.length.into()).unwrap_or_default()
    }
}

/// What is read of the operands of a setting after its operator.
#[derive(Clone, Debug)]
pub(crate) enum Kept {
    /// [`named`].
    Name(Vec<u8>),
    /// The operator takes four numbers.
    Numbers([f64; 4]),
    None,
}

impl Kept {
    fn new(name: &[u8], operands: &[Object]) -> Kept {
        if let Some(found) = named(name, operands) {
            return Kept::Name(found.to_vec());
        }
        let numbers = last_numbers(name, operands, 4)
            .iter()
            .map(crate::entries::number);
        let numbers: Option<Vec<f64>> = numbers.collect();
        match numbers.and_then(|numbers| numbers.try_into().ok()) {
            Some(numbers) => Kept::Numbers(numbers),
            None => Kept::None,
        }
    }

    fn name(&self) -> Option<&[u8]> {
        match self {
            Kept::Name(name) => Some(name),
            Kept::Numbers(_) | Kept::None => None,
        }
    }
}

/// The operand of the operator `name` that is a name: the last one, of `Tf` the one before the size.
/// An operator takes its last operands, as the interpreter reads them: what stands before is passed
/// over.
pub(crate) fn named<'a>(name: &[u8], operands: &'a [Object]) -> Option<&'a [u8]> {
    let operand = match (name, operands) {
        (b"Tf", [.., font, _]) => Some(font),
        _ => operands.last(),
    };
    operand.and_then(Object::as_name)
}

/// How many numbers the operator `name` takes, where it says so itself.
fn takes(name: &[u8]) -> Option<usize> {
    match name {
        b"g" | b"G" | b"Tr" => Some(1),
        b"rg" | b"RG" => Some(3),
        b"k" | b"K" => Some(4),
        _ => None,
    }
}

/// The operands that the operator `name` takes as numbers, its last ones: all where there are
/// fewer, or where it is not known how many. `space`: the components of the space in force, for
/// `sc` and its like; 0 where that is not known.
pub(crate) fn last_numbers<'a>(name: &[u8], operands: &'a [Object], space: usize) -> &'a [Object] {
    let count = takes(name).or(Some(space)).filter(|count| *count > 0);
    let from = operands.len().saturating_sub(count.unwrap_or(usize::MAX));
    operands.get(from..).unwrap_or(operands)
}

/// Whether a setting with `given` numbers is one in a space of `count` components.
pub(crate) fn enough(given: usize, count: usize) -> bool {
    given == count || count > 0 && given > count
}

impl Place {
    pub(crate) fn new(name: &[u8], operands: &[Object]) -> Place {
        Place {
            name: SetName::new(name),
            painted: false,
            operands: Kept::new(name, operands),
            results: Vec::new(),
            also: BTreeSet::new(),
            dicts: Vec::new(),
            stays: false,
            foreign: false,
        }
    }

    /// The result of a call where the colour was painted with.
    pub(crate) fn paint(&mut self, result: Option<Edit>, stored: &mut usize) {
        if !self.painted {
            self.painted = true;
            let gone: usize = self.results.iter().map(Held::held).sum();
            *stored = stored.saturating_sub(gone);
            self.results.clear();
        }
        self.keep(result, stored);
    }

    /// The result by the state after the operator.
    pub(crate) fn set(&mut self, result: Option<Edit>, stored: &mut usize) {
        if !self.painted {
            self.keep(result, stored);
        }
    }

    fn keep(&mut self, mut result: Option<Edit>, stored: &mut usize) {
        let Err(at) = self.results.binary_search(&result) else {
            return;
        };
        if let Some(Edit::Replace(text) | Edit::Insert(text)) = &mut result {
            text.shrink_to_fit();
        }
        let room = self.results.capacity();
        // Most places have one.
        if self.results.is_empty() {
            self.results.reserve_exact(1);
        }
        add(stored, result.held());
        self.results.insert(at, result);
        add(
            stored,
            (self.results.capacity() - room) * size_of::<Option<Edit>>(),
        );
    }

    /// Some call painted with the colour.
    pub(crate) fn is_painted(&self) -> bool {
        self.painted
    }

    /// The operator ran under the names of `dict`.
    pub(crate) fn under(&mut self, dict: Option<ResDict>, stored: &mut usize) {
        if let Err(at) = self.dicts.binary_search(&dict) {
            let room = self.dicts.capacity();
            self.dicts.insert(at, dict);
            add(
                stored,
                (self.dicts.capacity() - room) * size_of::<Option<ResDict>>(),
            );
        }
    }

    /// The channel of the setting is the fill.
    pub(crate) fn fill(&self) -> bool {
        fill_operator(self.name.as_slice())
    }

    /// What stands for the operator `key` in the written file; `wholes`: those of the run.
    pub(crate) fn written<'a>(&'a self, key: &SetKey, wholes: Option<&'a Wholes>) -> Written<'a> {
        if let Some(whole) = wholes.and_then(|wholes| wholes.get(key)) {
            return Written::Whole(whole);
        }
        let mut results = self.results().iter();
        match (results.next(), results.next()) {
            (Some(Some(edit)), None) => Written::Edit(edit),
            (Some(None) | None, None) => Written::Kept,
            _ => Written::Several,
        }
    }

    /// The operator ran at `span`; its key is `key`.
    pub(crate) fn seen(&mut self, key: &SetKey, span: Span, stored: &mut usize) {
        if key.0 != span {
            self.also.keep_inside(span, stored);
        }
    }

    /// The written result: of painting, otherwise of the state after the operator.
    pub(crate) fn results(&self) -> &[Option<Edit>] {
        &self.results
    }
}

/// Paintings of a colour-setting place under the T5 rule at `Visible`: DeviceN wrappers — (an
/// insertion before, a return after, the dictionary of the painting's names).
#[derive(Clone, Debug, Default)]
pub(crate) struct DnUse {
    pub wraps: BTreeSet<(PosKey, PosKey, Option<ResDict>)>,
    /// The setting itself is written in DeviceN, without wrappers.
    pub whole: bool,
}

/// Paths of paintings up to the position of the DeviceN wrapper: the painting's colour setting
/// (`None` — the initial colour); more than one different — `Many`. The wrapper lies in the
/// painting's stream, while the numbers come from the setting: for a shared form (a glyph, a
/// stream) painting with the callers' colour, a second caller would paint with foreign numbers.
/// The same setting without the rule (`OPM 0`, `OP` false) agrees with the wrapper: DeviceN of
/// process colourants paints there as `k` (step 0a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DnPath {
    One(Option<SetKey>),
    Many,
}

/// The way a colour is converted: the intent and whether the black point is compensated
/// (ISO 32000-2 §8.6.5.9). Made by [`Colors::way`] alone, so that two states that convert
/// alike are equal: every result is kept by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Way {
    pub intent: Intent,
    pub bpc: bool,
}

/// `/UseBlackPtComp` of a state: `None` for no key, `Default` or an unknown value, where the plan
/// decides.
pub(crate) fn bpc_key(key: BlackPoint) -> Option<bool> {
    match key {
        BlackPoint::Default => None,
        BlackPoint::On => Some(true),
        BlackPoint::Off => Some(false),
    }
}

/// One context of an image XObject.
pub(crate) struct ImageContext {
    pub way: Way,
    pub kind: Kind,
    /// The space of the samples: that of `image`, or of its JPX data ([`Colors::jpx_own`]).
    pub space: Arc<ColorSpace>,
    /// The image as it was read: a JPX without `/ColorSpace` has no space here.
    pub image: ifpdf_content::Image,
}

/// The path under construction in a frame, for [`Collected::dn_nested`].
#[derive(Clone, Copy, Debug, Default)]
struct OpenPath {
    open: bool,
    /// Inside, a painting has a wrapper, or the colour is set or comes back with a `Q`: fill,
    /// stroke. ISO 32000-2, 8.2 allows neither there, and the paint takes the colour in force then.
    inner: [bool; 2],
}

impl OpenPath {
    fn operator(&mut self, name: &[u8]) {
        match name {
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" if !self.open => {
                *self = OpenPath {
                    open: true,
                    inner: [false; 2],
                };
            }
            // The paint of the path comes on either side of its operator: `inner` stays for it.
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                self.open = false;
            }
            b"Q" if self.open => self.inner = [true; 2],
            _ if self.open && fill_operator(name) => self.inner[0] = true,
            _ if self.open && stroke_operator(name) => self.inner[1] = true,
            _ => {}
        }
    }
}

/// The colour operators of the stroke.
fn stroke_operator(name: &[u8]) -> bool {
    matches!(name, b"RG" | b"G" | b"K" | b"CS" | b"SC" | b"SCN")
}

/// The colour operators of the fill.
pub(crate) fn fill_operator(name: &[u8]) -> bool {
    matches!(name, b"rg" | b"g" | b"k" | b"cs" | b"sc" | b"scn")
}

/// The colour operators that take the space in force.
pub(crate) fn takes_space(name: &[u8]) -> bool {
    matches!(name, b"sc" | b"scn" | b"SC" | b"SCN")
}

/// The use of a `/Default*` entry (T2).
#[derive(Clone, Debug, Default)]
pub(crate) struct DefaultUse {
    pub value: Option<Value>,
    /// A scope is seen by non-convertible places (masks): the entry stays.
    pub incomplete: bool,
    /// `gray: KOnly`: a `/DefaultGray` whose space is replaced (decision 3); `None`: no look-up yet.
    pub gray: Option<bool>,
    /// A frame other than a mask sees the entry.
    pub converted: bool,
}

/// The space kind for the conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Not converted.
    No,
    /// Converted through the `Converter`.
    Translate,
    /// ICCBased = P (T3): the target's Device space with the same numbers.
    Identity,
    /// The space object is edited (Indexed, `[/Pattern base]` with a convertible base), the
    /// tone and index operators are not.
    Object,
    /// A kind of the next part — `transform.not_ready`.
    Later(&'static str),
    /// `gray: KOnly`: an ICCBased N = 1 or CalGray space the render reads as DeviceGray
    /// ([`Converter::gray_replaced`]) is written as `/DeviceGray`, the numbers as they are;
    /// overprint as [`Kind::No`] (DeviceGray is not DeviceCMYK, §8.6.7).
    ///
    GrayDevice,
}

impl Kind {
    /// The kinds whose numbers stay as they are when the space is written by another name:
    /// ICC = P (the target's Device space, T3) and a replaced grey (`/DeviceGray`). Indexed tables and
    /// tint functions of such a base or alternate are kept.
    pub(crate) fn as_is(self) -> bool {
        matches!(self, Kind::Identity | Kind::GrayDevice)
    }

    /// The Device name a space of this kind is written as: `/DeviceGray` for a replaced
    /// grey, else the name of the model `device`.
    pub(crate) fn device_name(self, device: &'static [u8]) -> &'static [u8] {
        match self {
            Kind::GrayDevice => b"DeviceGray",
            Kind::No | Kind::Translate | Kind::Identity | Kind::Object | Kind::Later(_) => device,
        }
    }

    /// Whether the inks step's alternate of this kind is composed with its conversion. Not one
    /// the conversion leaves as it is; one equal to P not at CMYK, where `ifpdf-inks` writes
    /// its numbers as DeviceCMYK, while at gray and RGB every replaced definition leaves in
    /// the model's Device space. A grey replaced under `gray: KOnly` as a DeviceGray alternate
    /// converts, K alone at CMYK; not at RGB, where the composition would write DeviceRGB,
    /// four inks in print: there it stays off the target and is refused.
    ///
    pub(crate) fn inks_composed(self, model: Model) -> bool {
        match self {
            Kind::No => false,
            Kind::Identity => model != Model::Cmyk,
            Kind::GrayDevice => model != Model::Rgb,
            Kind::Translate | Kind::Object | Kind::Later(_) => true,
        }
    }
}

/// A resource entry already written `/DeviceGray`: a replaced `/DefaultGray` gives it
/// [`Kind::GrayDevice`], but there is nothing to rewrite (decision 2 counts replacements).
fn is_device_gray(value: &Object) -> bool {
    value.as_name() == Some(&b"DeviceGray"[..])
}

/// The kind of the pass scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    Plain,
    Mask,
    /// A `d1` glyph or a `PaintType 2` cell: the caller sets the colour.
    Uncolored,
    /// A unit left as written: the mask's region bookkeeping, none of its rules.
    Unconverted,
}

/// The effective group of the level: `device` — the space is the model's Device name; `cie` — CIE
/// with the model's N: `Some(profile P)` (T6 (a)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Grp {
    pub device: bool,
    pub cie: Option<bool>,
}

/// A group: the holder of the `/Group` value and the flag 'the group dictionary is itself an
/// indirect object' (otherwise the holder is a page or a form with a direct `/Group`).
pub(crate) type GroupAt = (ObjId, bool);

/// The intent and the [`bpc_key`] that an image or a stream without a state of its own takes.
pub(crate) type Drawn = (Name, Option<bool>);

/// What gives an image its way: the state of its paint, or the way alone.
#[derive(Clone, Copy)]
enum Painted<'a, 'r> {
    State(&'a GState<'r>),
    Drawn(&'a Drawn),
}

impl<'a> Painted<'a, '_> {
    fn way(self) -> (&'a Name, Option<bool>) {
        match self {
            Painted::State(state) => (&state.intent, bpc_key(state.black_point)),
            Painted::Drawn((intent, bpc)) => (intent, *bpc),
        }
    }
}

/// The object at the end of the references of a value (ISO 32000-2 §7.3.10); `None`: the value
/// is no reference, or its chain loops.
pub(crate) fn end_of(doc: &Document, value: &Object) -> Option<ObjId> {
    match doc.follow(value.as_ref_id()?) {
        Ok(Chain::End(end)) => Some(end),
        _ => None,
    }
}

/// The value itself or at the end of its references ([`end_of`]); `None` for a stream too.
pub(crate) fn last(doc: &Document, value: &Object) -> Option<Object> {
    at_end(doc, value, |object| Some(object.clone()))
}

/// What `read` finds in the object that [`last`] gives, which is not copied: many objects can lead
/// to one large value.
pub(crate) fn at_end<T>(
    doc: &Document,
    value: &Object,
    read: impl FnOnce(&Object) -> Option<T>,
) -> Option<T> {
    match value {
        Object::Ref(_) => match &doc.get(end_of(doc, value)?).ok()??.body {
            Body::Object(object) => read(object),
            Body::Stream(_) => None,
        },
        value => read(value),
    }
}

/// What `read` finds in the value that [`ifpdf_content::edit::resolve`] gives, which is not copied:
/// `None` for null, a stream, a chain that loops and an object that is not there.
pub(crate) fn found_at<T>(
    doc: &Document,
    value: &Object,
    read: impl FnOnce(&Object) -> Option<T>,
) -> Option<T> {
    at_end(doc, value, |object| match object {
        Object::Null => None,
        object => read(object),
    })
}

/// A dictionary that is not copied: the part of a value, or a whole object.
#[derive(Default)]
pub(crate) enum Lent<'a> {
    #[default]
    Nothing,
    Here(&'a Dict),
    There(Arc<Parsed>),
}

impl std::ops::Deref for Lent<'_> {
    type Target = Dict;

    fn deref(&self) -> &Dict {
        static EMPTY: std::sync::OnceLock<Dict> = std::sync::OnceLock::new();
        let dict = match self {
            Lent::Nothing => None,
            Lent::Here(dict) => Some(*dict),
            Lent::There(parsed) => match &parsed.body {
                Body::Stream(stream) => Some(&stream.dict),
                Body::Object(object) => object.as_dict(),
            },
        };
        dict.unwrap_or_else(|| EMPTY.get_or_init(Dict::default))
    }
}

/// The dictionary that `value` is or leads to, not that of a stream.
pub(crate) fn lent<'a>(doc: &Document, value: &'a Object) -> Option<Lent<'a>> {
    match value {
        Object::Dict(dict) => Some(Lent::Here(dict)),
        Object::Ref(_) => {
            let parsed = doc.get(end_of(doc, value)?).ok()??;
            matches!(parsed.body, Body::Object(Object::Dict(_))).then_some(Lent::There(parsed))
        }
        _ => None,
    }
}

/// The dictionary of the object `id`, as in [`dict_at`].
pub(crate) fn lent_at(doc: &Document, id: ObjId) -> Option<Lent<'static>> {
    let parsed = doc.get(id).ok()??;
    match &parsed.body {
        Body::Stream(_) | Body::Object(Object::Dict(_)) => Some(Lent::There(parsed)),
        Body::Object(next) => {
            let parsed = doc.get(end_of(doc, next)?).ok()??;
            matches!(parsed.body, Body::Object(Object::Dict(_))).then_some(Lent::There(parsed))
        }
    }
}

/// The value at the end of the references of `value`: its place is the same by whatever way it is
/// reached.
pub(crate) fn last_value(doc: &Document, value: &Value) -> Option<Value> {
    match value.object() {
        Some(named @ Object::Ref(_)) => doc.value(end_of(doc, named)?).ok().flatten(),
        _ => Some(value.clone()),
    }
}

/// What `read` finds in the dictionary of the object `id`: that of a stream or the dictionary itself.
pub(crate) fn dict_at<T>(
    doc: &Document,
    id: ObjId,
    read: impl FnOnce(&Dict) -> Option<T>,
) -> Option<T> {
    match &doc.get(id).ok()??.body {
        Body::Stream(stream) => read(&stream.dict),
        Body::Object(object) => found_at(doc, object, |object| read(object.as_dict()?)),
    }
}

/// What `read` finds in the entry `name` of a category of the resource dictionary `resources`, as it
/// is written there.
pub(crate) fn name_at<T>(
    doc: &Document,
    resources: &Dict,
    category: &[u8],
    name: &[u8],
    read: impl FnOnce(&Object) -> Option<T>,
) -> Option<T> {
    found_at(doc, resources.get(category)?, |entries| {
        read(entries.as_dict()?.get(name)?)
    })
}

/// The work of decoding the stream `id`, in units of 64 bytes: its encoded data, as a filter can
/// give nothing for it, and what its filters give, also before an error. Past `left` the decoding
/// stops, or does not start: the sum is over it then.
pub(crate) fn decode_cost(doc: &Document, id: ObjId, left: u64) -> u64 {
    let Ok(Some(parsed)) = doc.get(id) else {
        return 1;
    };
    let Body::Stream(stream) = &parsed.body else {
        return 1;
    };
    let encoded = 1 + stream.data.len() as u64 / 64;
    if encoded > left {
        return encoded;
    }
    let left = left - encoded;
    let cap = usize::try_from(left.saturating_add(1).saturating_mul(64))
        .unwrap_or(usize::MAX)
        .min(ifpdf_content::Limits::default().decoded);
    let (mut work, mut given) = (Work::new(cap), 0usize);
    // The error itself is the matter of the reading that follows.
    let spent = match doc.decode(stream, cap, &mut work, |chunk| given += chunk.len()) {
        Err(error) if error.kind == ErrorKind::Limit => cap,
        _ => (cap - work.left()).max(given),
    };
    encoded + spent as u64 / 64
}

/// The `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` entries of the content resources: the
/// dictionary and the values.
pub(crate) type ResDefaults = Arc<(ResDict, [Option<Value>; 3])>;

/// The `/Default*` entries of a resource dictionary (`None` — empty resources).
pub(crate) fn defaults_of(resources: &Resources<'_>, places: &Places) -> Option<ResDefaults> {
    let dict = places.of(resources)?;
    // Looked up by name: many streams can share one category.
    let spaces = resources.category(Category::ColorSpace);
    let spaces = spaces.ok().and_then(|read| read.value);
    let found = DEFAULT_NAMES.map(|name| spaces.as_ref()?.lookup(name).ok()?.value);
    Some(Arc::new((dict, found)))
}

/// The names of the `/Default*` entries by family: gray, RGB, CMYK.
pub(crate) const DEFAULT_NAMES: [&[u8]; 3] = [b"DefaultGray", b"DefaultRGB", b"DefaultCMYK"];

/// A form under `Do` that the interpreter did not enter: the form, the intent, the page, the caller's state.
pub(crate) type Hidden = (ObjId, Vec<u8>, usize, crate::lexical::Caller);

/// The written bytes of a composite space object: the object — by the `Src` of an Indexed table or
/// an alternate's function; the results (`None` — as before, T3) of paintings and of selections
/// without a painting, their places.
pub(crate) struct Uses<T> {
    pub src: Src,
    pub painted: BTreeSet<Option<T>>,
    pub unpainted: BTreeSet<Option<T>>,
    pub places: BTreeSet<String>,
    /// The units of the places (T14: the object kept in all its calls).
    pub units: BTreeSet<Unit>,
    /// Counted: the way, the space (after `/Default*`), the result.
    pub cache: Vec<(Way, Arc<ColorSpace>, Option<T>)>,
    /// The refusals by the way and the space, with their text: not tried again.
    pub refused: Vec<(Way, Arc<ColorSpace>, Arc<str>)>,
    /// The paintings by the `cs`/`CS` that set the space (`None`: an image, a shading, a space
    /// inside another one, no known setting): the index in `cache` → the places.
    pub painters: BTreeMap<Option<SetKey>, BTreeMap<usize, BTreeSet<String>>>,
    /// The indices in `cache` that `painters` has: a few where a page sets one space many times.
    pub shown: BTreeSet<usize>,
    /// The result written in place, when there are several ([`crate::spaces::Versions`]).
    pub base: Option<Option<T>>,
}

/// The key of an edit of an operator: its place compared by the streams and the offsets, without
/// the number of the `/Contents` part. One stream can be different parts of two pages, or stand
/// twice in the `/Contents` of one, and one edit reaches both. A map keeps the key it got first,
/// so the span inside is the first one seen: for the writing and for a message.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SetKey(pub Span);

impl SetKey {
    fn place(&self) -> (PosKey, PosKey) {
        (PosKey(self.0.from), PosKey(self.0.to))
    }

    /// The object of the stream it starts in.
    pub(crate) fn stream(&self) -> ObjId {
        self.0.from.stream.id()
    }
}

/// The key of an insertion: a position, as [`SetKey`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct PosKey(pub Pos);

impl PosKey {
    fn place(&self) -> (ObjId, u64) {
        (self.0.stream.id(), self.0.offset)
    }

    /// The empty span of the insertion.
    pub(crate) fn span(&self) -> Span {
        Span {
            from: self.0,
            to: self.0,
        }
    }
}

macro_rules! by_place {
    ($($key:ty),*) => {$(
        impl PartialEq for $key {
            fn eq(&self, other: &Self) -> bool {
                self.place() == other.place()
            }
        }
        impl Eq for $key {}
        impl Ord for $key {
            fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                self.place().cmp(&other.place())
            }
        }
        impl PartialOrd for $key {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(other))
            }
        }
        impl std::hash::Hash for $key {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                self.place().hash(state);
            }
        }
    )*};
}
by_place!(SetKey, PosKey);

/// What a `cs`/`CS` through a resource name found, over all calls.
pub(crate) struct Setting {
    pub span: Span,
    pub fill: bool,
    /// The entries it found; their values are in [`Collected::values`].
    pub entries: BTreeSet<ResEntry>,
}

impl<T> Uses<T> {
    /// The written result: of paintings, otherwise of selections without a painting.
    pub(crate) fn results(&self) -> &BTreeSet<Option<T>> {
        if self.painted.is_empty() {
            &self.unpainted
        } else {
            &self.painted
        }
    }

    /// The result written in place under the old number and name.
    pub(crate) fn written(&self) -> Option<&Option<T>> {
        self.base.as_ref().or_else(|| self.results().iter().next())
    }
}

/// Image XObject painted in a translatable space: its contexts (way, kind, the image
/// with its space after `/Default*`; T7, T9) and places.
pub(crate) struct ImageUse {
    pub contexts: Vec<ImageContext>,
    pub places: BTreeSet<String>,
}

/// Shading in a translatable space, painted by `sh` or as a type 2 pattern: its
/// contexts (way, kind, space; T7, T9), places and type. `entry`: the value of a
/// [`ShadingAt::Entry`].
pub(crate) struct ShadingUse {
    pub contexts: Vec<(Way, Kind, Arc<ColorSpace>)>,
    pub places: BTreeSet<String>,
    pub entry: Option<Value>,
    pub shading_type: i64,
}

/// The calls of an inline image `BI … EI` in a translatable space or a space object
/// (step 1.2) in one way and one space: one record with their places.
pub(crate) struct InlineUse {
    pub span: Span,
    pub image: ifpdf_content::Image,
    pub space: Arc<ColorSpace>,
    pub kind: Kind,
    pub way: Way,
    /// That of the first call.
    pub place: String,
    pub places: BTreeSet<String>,
}

/// Indexed tables.
pub(crate) type TableUse = Uses<Vec<u8>>;
/// Functions of the Separation and DeviceN alternates.
pub(crate) type FunctionUse = Uses<crate::spaces::Sampled>;

/// The numbers of values by their place; equal values of one holder have one number.
#[derive(Default)]
pub(crate) struct UseIndex(BTreeMap<(Option<ObjId>, ObjId), Numbered>);

#[derive(Default)]
struct Numbered {
    paths: BTreeMap<Vec<Step>, usize>,
    numbers: Vec<usize>,
}

impl UseIndex {
    /// The number of `src`: that of its place, else of an equal value of its holder, which `known`
    /// gives by the number. What is compared counts.
    pub(crate) fn find<'s>(
        &self,
        src: &Src,
        known: impl Fn(usize) -> Option<&'s Src>,
        compared: &mut Compared,
    ) -> Option<usize> {
        let value = src.value()?;
        let at = self.0.get(&(value.id(), value.holder()))?;
        if let Some(number) = at.paths.get(value.path()) {
            return Some(*number);
        }
        let units = value.object().map_or(1, units);
        for number in &at.numbers {
            if !compared.more(units) {
                return None;
            }
            if known(*number).is_some_and(|known| known.same(src)) {
                return Some(*number);
            }
        }
        None
    }

    /// The value `src` has the number `number`. The bytes this takes.
    fn keep(&mut self, src: &Src, number: usize) -> usize {
        let Some(value) = src.value() else {
            return 0;
        };
        let at = self.0.entry((value.id(), value.holder())).or_default();
        if at.paths.contains_key(value.path()) {
            return 0;
        }
        if !at.numbers.contains(&number) {
            at.numbers.push(number);
        }
        at.paths.insert(value.path().to_vec(), number);
        ENTRY.saturating_add(size_of_val(value.path()))
    }
}

/// What a comparison of `object` counts: its objects, and one for each 64 bytes of its strings.
fn units(object: &Object) -> u64 {
    let (mut objects, mut bytes) = (0u64, 0u64);
    let mut left = vec![object];
    while let Some(object) = left.pop() {
        objects += 1;
        match object {
            Object::Array(items) => left.extend(items),
            Object::Dict(dict) => left.extend(dict.iter().map(|(name, value)| {
                bytes += name.as_bytes().len() as u64;
                value
            })),
            Object::Str(text) => bytes += text.len() as u64,
            Object::Name(name) => bytes += name.as_bytes().len() as u64,
            _ => {}
        }
    }
    objects + bytes / 64
}

impl<T> Uses<T> {
    /// The number in `cache` of the result of `space` in `way`.
    fn result(&self, way: Way, space: &ColorSpace, compared: &mut Compared) -> Option<usize> {
        let results = self.cache.iter();
        compared.find(results.map(|(w, s, _)| (*w == way).then_some(&**s)), space)
    }

    /// The refusal of `space` in `way`, if it was tried.
    fn refusal(&self, way: Way, space: &ColorSpace, compared: &mut Compared) -> Option<Arc<str>> {
        let refused = self.refused.iter();
        let found = compared.find(refused.map(|(w, s, _)| (*w == way).then_some(&**s)), space)?;
        self.refused.get(found).map(|(_, _, text)| text.clone())
    }

    fn refuse(&mut self, way: Way, space: &Arc<ColorSpace>, text: &str, stored: &mut usize) {
        add(stored, text.len());
        self.refused
            .keep_bare((way, space.clone(), Arc::from(text)), stored);
    }
}

/// The place of `src` in `uses` (a new one — at the end); `None` — `Src::Inline` (an inline image,
/// a P2 refusal), or the comparisons are past the limit.
fn use_slot<T>(
    uses: &mut Vec<Uses<T>>,
    index: &mut UseIndex,
    src: &Src,
    compared: &mut Compared,
    stored: &mut usize,
) -> Option<usize> {
    src.value()?;
    let found = index.find(src, |i| uses.get(i).map(|used| &used.src), compared);
    if compared.past() {
        return None;
    }
    add(stored, index.keep(src, found.unwrap_or(uses.len())));
    if found.is_some() {
        return found;
    }
    uses.push(Uses {
        src: src.clone(),
        painted: BTreeSet::new(),
        unpainted: BTreeSet::new(),
        places: BTreeSet::new(),
        units: BTreeSet::new(),
        cache: Vec::new(),
        refused: Vec::new(),
        painters: BTreeMap::new(),
        shown: BTreeSet::new(),
        base: None,
    });
    let slot = uses.len() - 1;
    Some(slot)
}

/// A result into the object's set: a painting or a selection without one, a place.
fn note_result<T: Ord + Held>(
    use_: &mut Uses<T>,
    stored: &mut usize,
    result: Option<T>,
    painted: bool,
    place: String,
    unit: Unit,
) {
    use_.units.keep(unit, stored);
    if painted {
        use_.painted.keep(result, stored);
    } else {
        use_.unpainted.keep(result, stored);
    }
    use_.places.keep(place, stored);
}

/// A resource entry with a composite space object: the number (the entry is a reference), the file value,
/// the state space.
pub(crate) type SpaceEntry = (Option<ObjId>, Arc<Object>, Arc<ColorSpace>);

/// A lookup of a space pending a `cs`/`CS`: the name, the entry, the value with its weight, the
/// number.
type PendingCs = (Vec<u8>, ResEntry, (Arc<Object>, usize), Option<ObjId>);

/// What the look-ups of one value have brought in ([`Collected::looked`]): each goes through the
/// value once.
#[derive(Default)]
struct Looked {
    /// Its objects are in [`Collected::region_objs`].
    region: bool,
    /// Its objects are in [`Collected::mask_spaces`].
    kept: bool,
    /// The colour space with its [`weight`], one for all its names.
    space: Option<(Arc<Object>, usize)>,
}

/// The pass result.
#[derive(Default)]
pub(crate) struct Collected {
    /// By the category and the place of the value. Here and not in [`Pass`]: it speaks of the sets
    /// beside it, which several passes fill and from which nothing is taken away.
    looked: BTreeMap<(Category, Rc<ValueAt>), Looked>,
    pub places: BTreeMap<SetKey, Place>,
    /// Resource entries written as the target's Device space → the previous value.
    pub resources: BTreeMap<ResEntry, Arc<Object>>,
    /// `gray: KOnly`: entries of [`Collected::resources`] written `/DeviceGray`.
    pub gray_entries: BTreeSet<ResEntry>,
    /// `gray: KOnly`: groups kept by `Blend::Keep` whose replaced `/CS` is written
    /// `/DeviceGray` (decision 4).
    pub gray_groups: BTreeSet<GroupAt>,
    /// Resource entries with a composite space object (the object is edited).
    pub spaces: BTreeMap<ResEntry, SpaceEntry>,
    /// Indexed tables; the index is by number and the table value holder.
    pub tables: Vec<TableUse>,
    pub table_index: UseIndex,
    /// Alternates' functions; the index is as for tables.
    pub functions: Vec<FunctionUse>,
    pub function_index: UseIndex,
    /// Alternates of definitions the inks step replaces, converted in their
    /// contexts: g = conversion ∘ tint function, per tint function.
    pub inks_functions: Vec<FunctionUse>,
    /// The definition of each use of `inks_functions`: its map key → the use's index.
    pub inks_definitions: BTreeMap<Arc<ifpdf_inks::DefinitionKey>, usize>,
    /// Places of functions sampled at the node ceiling (`transform.sampled`).
    pub coarse: BTreeSet<String>,
    /// Device alternates of `/Colorants` entries and a kept Device `/Process`: the family and the
    /// place (the scope's `/Default*` are not substituted for them — a refusal if the document has
    /// one).
    pub colorant_devices: BTreeSet<(&'static str, String, Unit)>,
    /// Objects of the colour spaces a mask looks up or paints with, at any depth (T6;
    /// [`space_objects`]).
    pub mask_spaces: BTreeSet<ObjId>,
    pub defaults: BTreeMap<ResEntry, DefaultUse>,
    /// Resource dictionaries where a space was looked up in a mask.
    pub mask_dicts: BTreeSet<ResDict>,
    /// Streams executed in a mask.
    pub mask_streams: BTreeSet<ObjId>,
    /// `sc`, `scn`, `SC`, `SCN` under an alpha mask in an inherited space whose operand count the
    /// conversion changes: cut, as the mask ignores the colour.
    pub cuts: BTreeSet<SetKey>,
    /// The `cs`/`CS` settings of the region through resource names.
    pub settings: BTreeMap<SetKey, Setting>,
    /// The entries that the settings found, each once however many settings name it: the number
    /// (an entry that is a reference) and the value.
    pub values: BTreeMap<ResEntry, (Option<ObjId>, Arc<Object>)>,
    /// Streams that ran, outside the region, where the colour counts (a luminosity mask, a kept
    /// frame) or that a walk without calls read: no cut in them.
    pub foreign_streams: BTreeSet<ObjId>,
    /// Image XObjects in translatable spaces by number (step 1.1).
    pub images: BTreeMap<ObjId, ImageUse>,
    /// Image XObjects painted in a soft mask.
    pub mask_images: BTreeSet<ObjId>,
    /// Shadings in translatable spaces by the place edited.
    pub shadings: BTreeMap<ShadingAt, ShadingUse>,
    /// Shadings (or patterns holding them directly) painted in a soft mask.
    pub mask_shadings: BTreeSet<ShadingAt>,
    /// Inline images whose `BI … EI` span is rewritten (step 1.2), one entry per call.
    pub inline_images: Vec<InlineUse>,
    /// The records of [`Self::inline_images`] at each `BI`.
    inline_at: BTreeMap<SetKey, Vec<usize>>,
    /// Soft masks with `/Matte` (T12) → parent images and whether each is converted.
    pub matte: BTreeMap<ObjId, BTreeSet<(ObjId, bool)>>,
    /// Refusals: code → kind → places.
    pub refusals: BTreeMap<&'static str, BTreeMap<String, BTreeSet<String>>>,
    /// The units of the refusals: code → kind → units; [`Unit::None`] is class N.
    pub units: BTreeMap<&'static str, BTreeMap<String, BTreeSet<Unit>>>,
    /// The units left as written in this repeat.
    pub unconverted: Unconverted,
    /// Streams outside the kept frame that look up a kept `/ColorSpace` entry: kept in the next
    /// repeat (an entry keeps every stream that looks it up).
    pub pulled: BTreeSet<Unit>,
    pub opm_zero: usize,
    /// Forms entered in the pass, by pages.
    pub entered: BTreeSet<ObjId>,
    /// Forms under `Do` that the interpreter enters in no state of the layers (a `/BBox` of no
    /// width or height, a cycle, a limit): the form, the caller's intent, the page,
    /// the caller's spaces and overprint.
    pub hidden: BTreeSet<Hidden>,
    /// Forms and group dictionaries found in masks.
    pub mask_objs: BTreeSet<ObjId>,
    /// Groups whose `/CS` `Replace` writes → a place.
    pub group_edits: BTreeMap<GroupAt, String>,
    /// `/Default*` entries under the Device space of an effective group → places: a refusal if
    /// the entry is converted.
    pub group_defaults: BTreeMap<ResEntry, BTreeSet<String>>,
    /// Groups ≠ the target at `Keep`.
    pub groups_kept: BTreeSet<GroupAt>,
    /// The `grpopm` and `grpdev` places at `Replace`.
    pub group_opm: BTreeSet<String>,
    pub group_dev: BTreeSet<String>,
    /// Setting places with paintings under the T5 rule at `Visible`.
    pub dn: BTreeMap<SetKey, DnUse>,
    /// Of `sc`, `scn`, `SC`, `SCN` in the walks without calls: a call in the target's own space, a
    /// call in another space that stays, as [`Place::stays`] and [`Place::foreign`].
    pub taken: BTreeMap<SetKey, (bool, bool)>,
    /// Setting places that a walk without calls found under the rule: written in DeviceN in
    /// place.
    pub dn_marks: BTreeSet<SetKey>,
    /// `sc`, `scn`, `SC`, `SCN` that a call in the target's own space ran with a zero tone, in force
    /// under the rule: the zeros leave what lies beneath, in DeviceN they would cover it.
    pub dn_own: BTreeSet<SetKey>,
    /// Setting places that painted outside the rule (in any call): wrappers only.
    pub dn_plain: BTreeSet<SetKey>,
    /// Setting places after which, before the next setting of the channel's space (or the `Q` of
    /// its level), comes the channel's `sc`/`scn`, a form's `Do` or Type 3 text: wrappers only.
    pub dn_blocked: BTreeSet<SetKey>,
    /// Paths up to the wrapper position (before, the fill channel) at `Visible`.
    ///
    pub dn_paths: BTreeMap<(PosKey, bool), DnPath>,
    /// `sc`, `scn`, `SC`, `SCN` with the setting before it in the same space, across calls too, at
    /// `Visible`: the later one may not follow into DeviceN.
    pub dn_pairs: BTreeSet<(SetKey, SetKey)>,
    /// The streams that a walk without calls read: a wrapper there would show the colour of another
    /// caller. Not those of a mask or a kept frame, which get copies.
    pub walk_streams: BTreeSet<ObjId>,
    /// The wrappers of paths (by the position before and fill) with a wrapper of the same channel
    /// inside: a stencil or text painted inside path construction.
    pub dn_nested: BTreeSet<(PosKey, bool)>,
    /// `/ColorSpace` names that the interpreter looked up (a DeviceN name does not occupy them).
    pub cs_names: BTreeSet<Vec<u8>>,
    /// Copy on write: streams with operators outside masks, and objects found by name
    /// there (resource dictionaries of the lookup, values other than XObjects, the
    /// references of colour space arrays).
    pub region_streams: BTreeSet<ObjId>,
    pub region_objs: BTreeSet<ObjId>,
    //
    //
    //
    pub scopes: BTreeSet<(ObjId, bool, bool, usize)>,
    /// The holders of painted Type 3 fonts that are no objects → all of them stay as written.
    pub direct_fonts: BTreeMap<ObjId, bool>,
    /// Image XObjects that the pass got, in any frame.
    pub seen_images: BTreeSet<ObjId>,
    /// The intent and the black point key at the first `Do` of an image outside masks.
    pub do_ways: BTreeMap<ObjId, Drawn>,
    /// Streams that the lexical walk read, with the signature of the walk; images that a `Do` names
    /// there.
    pub walked: Vec<(ObjId, usize)>,
    pub lexical_images: BTreeSet<ObjId>,
    /// The images that a walk of a root draws and the page does not, with the state at the first
    /// `Do` and the signature of the walk: converted after the walks.
    pub drawn_images: BTreeMap<ObjId, (Drawn, usize)>,
    /// The signature of the running walk.
    pub signature: usize,
    /// Forms that the pass did not enter and that are walked: the page and the form.
    pub extra: Vec<(usize, ObjId)>,
    /// Entries of `/XObject` dictionaries that go, and the places of their objects.
    pub left: crate::calls::Left,
    pub left_places: Vec<String>,
    pub work: u64,
    /// The bytes of what the round keeps, under `Limits::memory`: the new tables, samples and
    /// profiles, and each member of a collection here or in [`crate::calls::Calls`] whose number can
    /// grow with the operators, calls, pages or signatures ([`KeepSet`]). What holds only objects
    /// or entries of the file is bounded by it and does not count.
    pub stored: usize,
    /// The walks try a stream that no page shows.
    pub strict: Option<crate::lexical::Strict>,
    /// Walked streams with a name that their resources do not hold.
    pub missing: BTreeSet<ObjId>,
    /// The streams, images and template pages that no page shows and that stay as written, and
    /// what they reach ([`crate::copies::plan_named`]).
    pub named: BTreeSet<ObjId>,
    pub originals: Originals,
    /// The originals were given up: an object that a named stream shares is edited in place.
    pub gave_up: bool,
    /// How many times something was refused, and whether the pages were, before the walks.
    pub refused: u64,
    pub page_refused: bool,
    /// A try was made ([`crate::calls`]).
    pub tried: bool,
    /// The roots of the walks of streams without calls and the images converted beside them, and
    /// those of them where something was refused.
    pub roots: BTreeSet<ObjId>,
    pub refused_roots: BTreeSet<ObjId>,
    /// What the pages call, noted before its data are read: the forms and images of a `Do` outside
    /// masks and kept units, with the signatures of the pages, and what such a form draws where the
    /// interpreter did not enter it. A refusal of one stands: no round holds it.
    pub shown: BTreeMap<ObjId, BTreeSet<usize>>,
    /// The patterns and Type 3 fonts of the paintings that the interpreter did not make with them.
    pub lost: BTreeSet<ValueAt>,
    /// The cells among them that a walk of what a page paints found, not tried yet, with the
    /// signatures of the pages.
    pub lost_cells: BTreeSet<(ObjId, usize)>,
    /// What each stream that a walk read paints with and draws, by the stream, whether a page shows
    /// it or not ([`Self::paint`]).
    pub paints: BTreeMap<ObjId, BTreeSet<(ObjId, Paints)>>,
    /// The signatures of the pages under which a stream was read: by a walk, or run as a form or a
    /// cell outside masks.
    pub read_on: BTreeMap<ObjId, BTreeSet<usize>>,
    /// Those that the interpreter ran: it found their names.
    pub ran: BTreeSet<ObjId>,
    /// The images of `shown` that a walk found under a `/Default*`.
    pub shown_defaults: BTreeSet<ObjId>,
    /// The streams that [`Self::paint`] went through, by signature, and the images it found.
    pub painted: BTreeSet<(ObjId, usize)>,
    pub painted_images: BTreeSet<ObjId>,
    /// The annotations whose printed appearance the interpreter left out for a fault, or what holds
    /// them, with their rectangles where they are known.
    pub lost_annotations: BTreeSet<(ObjId, Option<[u64; 4]>)>,
    /// The running walk is that of a form of `shown`, or of what is in `lost`.
    pub walk_shown: bool,
    /// The objects that the inks step writes: they are not copied for a named stream.
    pub ink_objects: std::rc::Rc<BTreeSet<ObjId>>,
}

/// What a stream paints with or draws ([`Collected::paints`]).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Paints {
    Cell,
    Form,
    /// Whether a `/Default*` is in force there.
    Image(bool),
}

/// What the named streams go on finding under their names: the parts of the `mask_*` sets of
/// [`Collected`].
#[derive(Clone, Default)]
pub(crate) struct Originals {
    pub streams: BTreeSet<ObjId>,
    pub objs: BTreeSet<ObjId>,
    pub dicts: BTreeSet<ResDict>,
    pub spaces: BTreeSet<ObjId>,
    pub images: BTreeSet<ObjId>,
    pub shadings: BTreeSet<ShadingAt>,
}

impl Collected {
    /// Counts `bytes` in [`Collected::stored`].
    pub(crate) fn store(&mut self, bytes: usize) {
        add(&mut self.stored, bytes);
    }

    /// A `/Default*` entry looked up in a frame other than a mask (T2).
    pub(crate) fn default_used(&mut self, colors: &mut Colors<'_>, entry: ResEntry, value: &Value) {
        self.default_use(colors, entry, value).converted = true;
    }

    fn default_use(
        &mut self,
        colors: &mut Colors<'_>,
        entry: ResEntry,
        value: &Value,
    ) -> &mut DefaultUse {
        let gray = entry.1.as_bytes() == b"DefaultGray";
        let usage = self.defaults.entry(entry).or_default();
        if usage.gray.is_none() {
            usage.value = Some(value.clone());
            usage.gray = Some(gray && colors.default_gray_replaced(value));
        }
        usage
    }

    /// What the look-ups of the value at `at` have brought in.
    fn looked(&mut self, category: Category, at: &Rc<ValueAt>) -> &mut Looked {
        let steps = at.1.len().saturating_mul(size_of::<Step>());
        let stored = &mut self.stored;
        (self.looked.entry((category, at.clone()))).or_insert_with(|| {
            add(stored, ENTRY.saturating_add(steps));
            Looked::default()
        })
    }

    /// `/Colorants` and `/Process` entries with a Device space, when the document has a
    /// `/Default*` of the same family: the scope's `/Default*` are not substituted for the entries
    /// (`ifpdf-content` does not parse the entries) — `transform.not_ready`.
    pub(crate) fn colorant_defaults(&mut self) {
        let found: BTreeSet<Vec<u8>> = self
            .defaults
            .keys()
            .map(|(_, name)| name.as_bytes().to_vec())
            .collect();
        for (family, place, unit) in std::mem::take(&mut self.colorant_devices) {
            if found.contains(format!("Default{family}").as_bytes()) {
                self.refuse(
                    crate::code::NOT_READY,
                    "DeviceN /Colorants or /Process Device space under /Default*",
                    place,
                    unit,
                );
            }
        }
    }

    /// A refusal: its code, kind and place, and the unit the key leaves as written
    /// ([`Unit::None`] for class N: refused with or without the key).
    pub(crate) fn refuse(&mut self, code: &'static str, kind: &str, place: String, unit: Unit) {
        // T21: these codes name the plan, the limits or an encoder, never an object.
        let unit = if CLASS_N.contains(&code) {
            Unit::None
        } else {
            unit
        };
        self.refused += 1;
        self.refusals
            .entry(code)
            .or_default()
            .keep_at(kind.to_string(), &mut self.stored, BTreeSet::new)
            .keep(place, &mut self.stored);
        self.units
            .entry(code)
            .or_default()
            .keep_at(kind.to_string(), &mut self.stored, BTreeSet::new)
            .keep(unit, &mut self.stored);
    }

    /// What the shading `at` has here: `None`: nothing; else whether it is the way, the kind and
    /// the space given. A shading is written once. The contexts compared count in `work`; past
    /// `limit` the rest is not read and the answer is `false`.
    pub(crate) fn shading_fits(
        &mut self,
        at: &ShadingAt,
        (way, kind): (Way, Kind),
        space: &ColorSpace,
        limit: u64,
    ) -> Option<bool> {
        let mut compared = Compared::new(self.work, limit);
        let used = self.shadings.get(at)?;
        let fits = used
            .contexts
            .iter()
            .all(|(w, k, known)| compared.one() && *w == way && *k == kind && like(known, space));
        self.work = compared.work;
        Some(fits)
    }

    /// Whether the tint function of `space` has no other way or alternate here: it is written once
    /// for all uses without a `cs` of their own. The functions looked at and the results compared
    /// count in `work`; past `limit` the rest is not read and the answer is `false`.
    pub(crate) fn tint_fits(&mut self, space: &ColorSpace, way: Way, limit: u64) -> bool {
        let mut compared = Compared::new(self.work, limit);
        let fits = self.tint_alike(space, way, &mut compared);
        self.work = compared.work;
        fits
    }

    /// [`Self::tint_fits`].
    fn tint_alike(&self, space: &ColorSpace, way: Way, compared: &mut Compared) -> bool {
        let Some((tint, alternate)) = tints(space) else {
            return true;
        };
        let known = |slot: usize| self.functions.get(slot).map(|used| &used.src);
        let slot = self.function_index.find(tint, known, compared);
        if compared.past() {
            return false;
        }
        slot.and_then(|slot| self.functions.get(slot))
            .is_none_or(|used| {
                let fits = |(w, known, _): &(Way, Arc<ColorSpace>, _)| {
                    compared.one()
                        && *w == way
                        && tints(known).is_some_and(|(_, other)| like(alternate, other))
                };
                // Without a painting the function is written for the selections.
                if used.shown.is_empty() {
                    return used.cache.iter().all(fits);
                }
                let mut shown = used.shown.iter().filter_map(|index| used.cache.get(*index));
                shown.all(fits)
            })
    }

    /// Whether the shadings and tint functions of the try `own` are used here in no other way. What
    /// is compared counts in `work`; past `limit` the rest is not read and the answer is `false`.
    pub(crate) fn fits(&mut self, own: &Collected, limit: u64) -> bool {
        let shadings = own.shadings.iter().all(|(at, used)| {
            let mut contexts = used.contexts.iter();
            contexts.all(|(way, kind, space)| {
                self.shading_fits(at, (*way, *kind), space, limit) != Some(false)
            })
        });
        shadings
            && (own.functions.iter().flat_map(|used| &used.cache))
                .all(|(way, space, _)| self.tint_fits(space, *way, limit))
    }

    /// The stream `id`, which the run has already, is painted by a page of the running signature
    /// too: so is what it paints with and draws, at any depth. The walk that read it told of none
    /// of that if no page was known to show it. One read only under other `/Default*`, or with a
    /// name that its resources do not hold where the interpreter did not run it, is refused.
    /// A stream is gone through once for a signature, and what it paints counts in `work`, up to
    /// `limit`.
    pub(crate) fn paint(&mut self, id: ObjId, limit: u64) {
        let signature = self.signature;
        let mut next = vec![id];
        while let Some(id) = next.pop() {
            self.work = self.work.saturating_add(1);
            if self.work > limit {
                return;
            }
            if !self.painted.keep((id, signature), &mut self.stored) {
                continue;
            }
            let read = self.read_on.get(&id);
            let missing = self.missing.contains(&id) && !self.ran.contains(&id);
            if missing || read.is_some_and(|read| !read.contains(&signature)) {
                self.refuse_lost(id, Unit::Stream);
                continue;
            }
            for (id, kind) in self.paints.get(&id).into_iter().flatten() {
                self.work = self.work.saturating_add(1);
                match kind {
                    Paints::Cell => {
                        self.lost.insert((*id, Vec::new()));
                        self.lost_cells.keep((*id, signature), &mut self.stored);
                    }
                    Paints::Form => next.push(*id),
                    Paints::Image(defaults) => {
                        self.painted_images.insert(*id);
                        if *defaults {
                            self.shown_defaults.insert(*id);
                        }
                        if !self.seen_images.contains(id) {
                            self.shown
                                .entry(*id)
                                .or_default()
                                .keep(signature, &mut self.stored);
                        }
                    }
                }
            }
        }
    }

    /// What a page paints and no walk converts, unless the key leaves its `unit` as written.
    pub(crate) fn refuse_lost(&mut self, id: ObjId, unit: fn(ObjId) -> Unit) {
        let unit = unit(id);
        if !self.unconverted.has(&unit) {
            let place = format!("obj {} {}", id.num, id.r#gen);
            let kind = crate::calls::LOST;
            self.refuse(crate::code::NOT_READY, kind, place, unit);
            self.page_refused = true;
        }
    }

    /// A page calls `id`, and the interpreter read no data of it ([`Self::keep_unread`]).
    pub(crate) fn unread(&self, id: ObjId) -> bool {
        self.shown.contains_key(&id)
    }

    /// After the pages: of [`Self::shown`] only what the interpreter did not read stays. A form
    /// whose `/BBox` has no width or height paints nothing.
    pub(crate) fn keep_unread(&mut self) {
        let hidden: BTreeSet<ObjId> = self.hidden.iter().map(|(id, ..)| *id).collect();
        self.shown.retain(|id, _| {
            !(self.seen_images.contains(id) || self.entered.contains(id) || hidden.contains(id))
        });
    }

    /// A root of the walks, or an image beside them, that was read since `before` refusals. One
    /// that a page calls is no root: its refusal is that of the page.
    pub(crate) fn root(&mut self, id: ObjId, before: u64, refused: bool) {
        if self.unread(id) {
            self.page_refused |= refused || self.refused != before;
            return;
        }
        self.roots.insert(id);
        if refused || self.refused != before {
            self.refused_roots.insert(id);
        }
    }

    /// One refusal at several places with several units (T14: an object kept in all its calls).
    pub(crate) fn refuse_all(
        &mut self,
        code: &'static str,
        kind: &str,
        places: impl IntoIterator<Item = String>,
        units: impl IntoIterator<Item = Unit>,
    ) {
        self.refused += 1;
        let stored = &mut self.stored;
        let by_kind = self.refusals.entry(code).or_default();
        let known = by_kind.keep_at(kind.to_string(), stored, BTreeSet::new);
        for place in places {
            known.keep(place, stored);
        }
        let by_kind = self.units.entry(code).or_default();
        let known = by_kind.keep_at(kind.to_string(), stored, BTreeSet::new);
        for unit in units {
            known.keep(unit, stored);
        }
    }
}

/// The refusal of a replaced ink with a composed alternate painted inside a soft-mask
/// group whose effective group space is not the target's own.
pub(crate) const INKS_KEPT_FRAME: &str =
    "replaced ink with an alternate off the target inside a kept non-target frame";

/// A span place in a refusal text.
pub(crate) fn place_of(span: &Span) -> String {
    match span.from.stream {
        StreamRef::Contents { part, id } => format!(
            "obj {} {} part {} offset {}",
            id.num, id.r#gen, part, span.from.offset
        ),
        StreamRef::Object(id) => format!("obj {} {} offset {}", id.num, id.r#gen, span.from.offset),
    }
}

/// What a colour converted by [`Colors::plates_with`] is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Use {
    /// [`Colors::plates`].
    Colour,
    /// [`Colors::plates_paint`].
    Paint,
    /// [`Colors::plates_sample`].
    Sample,
}

/// Colour conversion: the `Converter` and the comparison of profiles with P.
pub(crate) struct Colors<'d> {
    pub doc: &'d Document,
    /// Where the resource dictionaries lie, for all that is keyed by them here and in each round.
    pub places: Places,
    pub target: &'d ColorTarget,
    pub converter: Converter<'d>,
    same_p: BTreeMap<ObjId, bool>,
    /// The profile streams that are damaged, once for each.
    harm: BTreeMap<ObjId, Harm>,
    /// The damaged profiles of the file that the round converts by: the warning → its places.
    pub damaged: Damaged,
    /// The spaces of the walks without calls that convert, equal ones once, each with its kind:
    /// [`crate::lexical::Space::Named`] is an index here. They live through all rounds.
    named: Vec<(Arc<ColorSpace>, Kind)>,
    /// The entries of `/ColorSpace` that such a walk found; `None`: a space that it does not read.
    named_at: BTreeMap<ResEntry, Option<usize>>,
    /// `override_embedded` (§8.6.5.5): ICCBased N = 3 and 4 — as DeviceRGB and DeviceCMYK (the
    /// profiles `sources.rgb`, `sources.cmyk`), N = 1 — the link `sources.gray` → P into four
    /// colourants (T11): the DeviceGray leaf of the `Converter` writes only K. For gray and RGB the
    /// target model's N has its own link `sources` of the model → P (the model's slot in `Profiles`
    /// is P), other N — as Device.
    device_gray: Arc<ColorSpace>,
    device_rgb: Arc<ColorSpace>,
    device_cmyk: Arc<ColorSpace>,
    gray_links: BTreeMap<(u8, bool), Arc<ifpdf_icc::Transform>>,
    /// The limits for reading alternates' functions (as in `Converter`).
    pub color_limits: ifpdf_color::Limits,
    /// Parsed DeviceN attributes by number and the `Src` value holder.
    attributes: Vec<(Src, ReadAttributes)>,
    attributes_at: UseIndex,
    /// The keys of the definitions that the spot colourants step replaces.
    pub keys: crate::inks::Keys,
    /// The work that is left for what [`Self::take_scanned`] gives.
    pub left: u64,
    /// The `/Colorants` dictionaries read, by their place: a number in `colorants`.
    colorants_at: BTreeMap<Rc<ValueAt>, Result<usize, &'static str>>,
    colorants: Vec<SharedColorants>,
    /// Grows where `damaged` begins anew or is put back: what was told before is told again.
    told: u64,
    /// The definitions replaced by the spot colourants step; `None` — no step.
    pub inks: Option<InksIndex>,
    /// `gray: KOnly`: the answer of [`Converter::gray_replaced`] per ICC profile stream.
    gray_replaced: BTreeMap<ObjId, bool>,
    /// `gray: KOnly`: the first error of the predicate (a refusal before any edit).
    pub gray_error: Option<String>,
    /// Under `Plan::keep_unconverted`: image conversions of one repeat by number, with the
    /// places and the way they were made for; the next repeat reuses one whose places are the
    /// same (no caller of the image became kept).
    pub converted: crate::images::Reused,
    /// The ICCBased spaces of JPX images without `/ColorSpace`, one per profile and number of
    /// components, by the hash of the profile.
    held: std::collections::HashMap<(u64, u8), Vec<Arc<ColorSpace>>>,
    /// The bytes of their profiles, within `Limits::memory`.
    held_bytes: usize,
    /// The kind of each of these spaces by its address, which stands while `held` keeps it; `None`:
    /// not asked for yet. It depends on the plan and the profile alone.
    held_kinds: BTreeMap<usize, Option<Kind>>,
    /// What the codestream of a JPX image says of its colours, by the image: it is opened once.
    jpx: BTreeMap<ObjId, JpxOwn>,
    /// The functions read, by where they stand, and their size by [`Function::memory`].
    functions: (BTreeMap<ValueAt, FunctionRead>, usize),
    /// Whether the profile of an ICCBased alternate is a Lab one.
    lab_icc: BTreeMap<ObjId, bool>,
    /// What was read of held profiles, codestreams and functions since the last
    /// [`Self::take_scanned`], in units of 64 bytes.
    read: u64,
    /// Threads of the conversion ([`crate::Limits::threads`]).
    pub threads: usize,
}

/// The colours of a JPX image without `/ColorSpace`, without what depends on the stream that draws
/// it.
#[derive(Clone)]
enum JpxOwn {
    Unreadable,
    /// The family of a Device space, which gives way to the `/Default*` of the stream.
    Device(JpxFamily),
    Space {
        space: Arc<ColorSpace>,
        /// The warning of a damaged profile.
        harm: Option<String>,
        /// Y, Cb and Cr in the samples.
        sycc: bool,
    },
}

#[derive(Clone, Copy)]
enum JpxFamily {
    Gray,
    Rgb,
    Cmyk,
}

/// A function of the file as it was read.
#[derive(Clone)]
pub(crate) enum FunctionRead {
    Function(Arc<Function>),
    Broken,
    /// Past a limit of the reading, with its text.
    Limit(String),
}

/// What is wrong with a damaged profile stream.
#[derive(Clone)]
enum Harm {
    /// It is read without what is missing.
    Read(String),
    /// It does not open: `/Alternate` or the Device space of `/N` stands in.
    Closed,
}

impl Harm {
    /// That of the profile `bytes`; `None`: it is whole.
    fn of(bytes: &[u8]) -> Option<Harm> {
        let damage = ifpdf_icc::damage(bytes)?;
        let opened = ifpdf_icc::Profile::from_bytes(bytes, &ifpdf_icc::Limits::default());
        Some(match opened {
            Ok(_) => Harm::Read(damage_text(damage)),
            Err(_) => Harm::Closed,
        })
    }

    /// The warning, in the words of the drawing. `alternate`: whether an `/Alternate` stands in for
    /// a profile that does not open.
    fn text(&self, alternate: bool) -> String {
        let took = match (self, alternate) {
            (Harm::Read(text), _) => return text.clone(),
            (Harm::Closed, true) => ", /Alternate substituted (ISO 32000-2 §8.6.5.5, Table 65)",
            (Harm::Closed, false) => {
                " and no usable /Alternate, Device space by /N (ISO 32000-2 Table 65)"
            }
        };
        format!("ICCBased: profile not processed (the profile does not open){took}")
    }
}

/// Damaged profiles of the file: the text of the warning → the places.
pub(crate) type Damaged = BTreeMap<String, BTreeSet<String>>;

/// The warning of a damaged ICCBased profile that is read, in the words of the drawing.
fn damage_text(damage: ifpdf_icc::Damage) -> String {
    format!(
        "ICCBased: damaged profile, {damage} (ICC.1:2022, 7.2.2, 7.3.4, 7.3.5): read without what \
         is missing; colours may come from the table of another rendering intent"
    )
}

/// The refusal of a space whose `gray: KOnly` predicate failed (its text in
/// [`Colors::gray_error`]).
pub(crate) const GRAY_PREDICATE: &str = "keep_black gray: KOnly predicate failed";

/// The definitions replaced by the spot colourants step: `/ColorSpace` entries (holder and path),
/// images (number), shadings (holder and path) → the kind of output; the spaces set by `cs`/`CS`
/// through such entries and the spaces of replaced images and shadings — the colour rules do not
/// apply to them (T4, `/Colorants`, the base of Indexed and of a pattern, T5).
#[derive(Default)]
pub(crate) struct InksIndex {
    entries: BTreeMap<(ObjId, Vec<ifpdf_inks::walk::Step>), ifpdf_inks::Output>,
    images: BTreeMap<ObjId, ifpdf_inks::Output>,
    shadings: BTreeMap<(ObjId, Vec<ifpdf_inks::walk::Step>), ifpdf_inks::Output>,
    memo: BTreeMap<ResEntry, Option<ifpdf_inks::Output>>,
    spaces: Vec<Arc<ColorSpace>>,
    /// Comparisons of [`Colors::replaced`] not yet charged to the pass's work: the scan of
    /// `spaces` runs per colour space met, so many replaced definitions times many
    /// operators must count against `Limits::work`.
    scanned: std::cell::Cell<u64>,
}

impl InksIndex {
    pub(crate) fn new(plan: &ifpdf_inks::Plan) -> InksIndex {
        let mut index = InksIndex::default();
        for replaced in plan.replaced() {
            let Some(output) = replaced.output else {
                continue;
            };
            match replaced.place {
                ifpdf_inks::Place::Entry { holder, path } => {
                    index.entries.insert((holder, path), output);
                }
                ifpdf_inks::Place::Image(id) => {
                    index.images.insert(id, output);
                }
                ifpdf_inks::Place::Shading { holder, path } => {
                    index.shadings.insert((holder, path), output);
                }
            }
        }
        index
    }

    /// The kind of output of the image XObject `id`, if the spot colourants step replaces it.
    pub(crate) fn image(&self, id: ObjId) -> Option<ifpdf_inks::Output> {
        self.images.get(&id).copied()
    }

    /// The kind of output of the shading `value` (a shading dictionary or stream; a reference is
    /// its object), if the spot colourants step replaces it: an indirect one — by number, a direct
    /// one — by the holder and the `ifpdf-inks` path, else by an equal value of its holder. What is
    /// compared, up to `left`, goes to `scanned`.
    fn shading(&self, doc: &Document, value: &Value, left: u64) -> Option<ifpdf_inks::Output> {
        let whole = |id: ObjId| self.shadings.get(&(id, Vec::new())).copied();
        if let Some(Object::Ref(id)) = value.object() {
            return whole(*id);
        }
        if let Some(id) = value.id() {
            return whole(id);
        }
        let object = value.object()?;
        let at = (value.holder(), crate::inks::steps(value.path()));
        if let Some(output) = self.shadings.get(&at) {
            return Some(*output);
        }
        let mut of_holder = (self.shadings.range((at.0, Vec::new())..))
            .take_while(|((holder, _), _)| *holder == at.0)
            .filter(|((_, path), _)| !path.is_empty())
            .peekable();
        of_holder.peek()?;
        let holder = doc.value(at.0).ok().flatten()?;
        let units = units(object);
        let mut compared = Compared::new(0, left.saturating_sub(self.scanned.get()));
        let found = of_holder.find(|((_, path), _)| {
            if !compared.more(units.saturating_add(path.len() as u64)) {
                return false;
            }
            let mut at = Some(holder.clone());
            for step in path {
                at = at.and_then(|v| match step {
                    ifpdf_inks::walk::Step::Key(name) => v.key(name.as_bytes()),
                    ifpdf_inks::walk::Step::Index(index) => v.item(*index),
                });
            }
            at.is_some_and(|v| v.object() == Some(object))
        });
        self.scan(compared.work);
        found.map(|(_, output)| *output)
    }

    fn scan(&self, units: u64) {
        self.scanned.set(self.scanned.get().saturating_add(units));
    }

    /// The kind of output of the entry `entry`, if the spot colourants step replaces it.
    pub(crate) fn output(
        &mut self,
        doc: &Document,
        places: &Places,
        entry: &ResEntry,
    ) -> Option<ifpdf_inks::Output> {
        if let Some(found) = self.memo.get(entry) {
            return *found;
        }
        let found = crate::inks::entry_path(doc, places, entry)
            .and_then(|key| self.entries.get(&key).copied());
        self.memo.insert(entry.clone(), found);
        found
    }
}

/// A `/Colorants` dictionary, which many spaces can share.
struct SharedColorants {
    entries: Rc<[crate::attributes::Colorant]>,
    /// What the plan makes of it, and the [`Colors::told`] in which its profiles were told.
    verdict: Option<(Rc<Verdict>, u64)>,
}

/// What the plan makes of the entries of a `/Colorants` dictionary. The spot colourants step cannot
/// change it later: what it replaces may be no alternate (ISO 32000-2, 8.6.6.4).
#[derive(Default)]
struct Verdict {
    /// [`Kind::Object`] where an entry is converted, or the first [`Kind::Later`]; the rest but
    /// `cmyk` is not whole then.
    kind: Option<Kind>,
    /// An alternate is CMYK and converts ([`Colors::cmyk_inside`]).
    cmyk: bool,
    /// The entries whose function is converted.
    converted: Vec<usize>,
    /// The families of Device alternates, all of them and those of entries that change.
    devices: [BTreeSet<&'static str>; 2],
    /// The damaged profiles of the entries.
    damaged: Damaged,
}

/// Parsed DeviceN attributes (`Err` — a kind of refusal).
type ReadAttributes = Arc<Result<crate::attributes::Attributes, &'static str>>;

impl<'d> Colors<'d> {
    pub(crate) fn new(
        doc: &'d Document,
        target: &'d ColorTarget,
        converter: Converter<'d>,
    ) -> Colors<'d> {
        Colors {
            doc,
            places: Places::default(),
            target,
            converter,
            same_p: BTreeMap::new(),
            harm: BTreeMap::new(),
            damaged: Damaged::new(),
            named: Vec::new(),
            named_at: BTreeMap::new(),
            device_gray: Arc::new(ColorSpace::DeviceGray),
            device_rgb: Arc::new(ColorSpace::DeviceRGB),
            device_cmyk: Arc::new(ColorSpace::DeviceCMYK),
            gray_links: BTreeMap::new(),
            color_limits: ifpdf_color::Limits::default(),
            attributes: Vec::new(),
            attributes_at: UseIndex::default(),
            keys: crate::inks::Keys::default(),
            left: u64::MAX,
            colorants_at: BTreeMap::new(),
            colorants: Vec::new(),
            told: 0,
            inks: None,
            gray_replaced: BTreeMap::new(),
            gray_error: None,
            converted: BTreeMap::new(),
            held: std::collections::HashMap::new(),
            held_bytes: 0,
            held_kinds: BTreeMap::new(),
            jpx: BTreeMap::new(),
            functions: (BTreeMap::new(), 0),
            lab_icc: BTreeMap::new(),
            read: 0,
            threads: 1,
        }
    }

    /// `gray: KOnly`: the render reads `space` as DeviceGray — [`Converter::gray_replaced`]
    /// on the transform's converter (never a soft-mask target: the pass keeps mask frames
    /// itself). The answer for an ICC profile stream is kept by its number; an error is kept
    /// in [`Colors::gray_error`] and answers `Err`.
    pub(crate) fn gray_device(&mut self, space: &ColorSpace) -> Result<bool, ()> {
        if self.target.keep_black.gray != ifpdf_color::KeepGray::KOnly
            || !matches!(
                space,
                ColorSpace::CalGray(_) | ColorSpace::IccBased { n: 1, .. }
            )
        {
            return Ok(false);
        }
        let id = match space {
            ColorSpace::IccBased {
                profile: Src::Value(value),
                ..
            } => value.id(),
            _ => None,
        };
        if let Some(found) = id.and_then(|id| self.gray_replaced.get(&id)) {
            return Ok(*found);
        }
        if let ColorSpace::IccBased {
            profile: Src::Inline(Object::Str(held)),
            ..
        } = space
        {
            self.count_read(held.len());
        }
        match self.converter.gray_replaced(space) {
            Ok(replaced) => {
                if let Some(id) = id {
                    self.gray_replaced.insert(id, replaced);
                }
                Ok(replaced)
            }
            Err(e) => {
                self.gray_error
                    .get_or_insert_with(|| format!("keep_black gray: KOnly: {e:?}"));
                Err(())
            }
        }
    }

    /// `/DefaultGray` value `value` (a resource entry) is a space [`Colors::gray_device`]
    /// replaces: an ICCBased or CalGray array.
    pub(crate) fn default_gray_replaced(&mut self, value: &Value) -> bool {
        if self.target.keep_black.gray != ifpdf_color::KeepGray::KOnly {
            return false;
        }
        let Some(Object::Array(items)) = value.object() else {
            return false;
        };
        let item = match items.get(1) {
            Some(Object::Ref(id)) => self.doc.value(*id).ok().flatten(),
            Some(_) => value.item(1),
            None => None,
        };
        let Some(item) = item else {
            return false;
        };
        let space = match items.first().and_then(Object::as_name) {
            Some(b"ICCBased") => ColorSpace::IccBased {
                n: 1,
                p: None,
                alternate: None,
                alternate_dropped: false,
                profile: Src::Value(item),
            },
            Some(b"CalGray") => ColorSpace::CalGray(Src::Value(item)),
            _ => return false,
        };
        // `/N` of the stream decides an ICCBased: the predicate reads the profile's model.
        self.gray_device(&space).unwrap_or(false)
    }

    /// The space was set by an entry that the spot colourants step replaces.
    fn replaced(&self, space: &ColorSpace) -> bool {
        self.inks.as_ref().is_some_and(|inks| {
            let gone = self.read.saturating_add(inks.scanned.get());
            let mut compared = Compared::new(0, self.left.saturating_sub(gone));
            let found = compared.find(inks.spaces.iter().map(|s| Some(&**s)), space);
            inks.scan(compared.work);
            found.is_some()
        })
    }

    /// The comparisons of [`Self::replaced`], what was read of profiles and functions and the
    /// look-ups of [`Places`] since the last call, for the work charge.
    pub(crate) fn take_scanned(&mut self) -> u64 {
        let scanned = self.inks.as_ref().map_or(0, |inks| inks.scanned.take());
        scanned
            .saturating_add(std::mem::take(&mut self.read))
            .saturating_add(std::mem::take(&mut self.keys.work))
            .saturating_add(self.places.take_work())
    }

    /// Adds [`Self::take_scanned`] to the count `work` of the run, for what comes after the pass.
    pub(crate) fn charge(&mut self, work: &mut u64, limit: u64) -> Result<(), crate::Error> {
        *work = work.saturating_add(self.take_scanned());
        self.left = limit.saturating_sub(*work);
        match *work > limit {
            true => Err(crate::spaces::over("work")),
            false => Ok(()),
        }
    }

    fn count_read(&mut self, bytes: usize) {
        self.read = self.read.saturating_add(1 + bytes as u64 / 64);
    }

    /// The function at `node`, read with the limits of the run and once for each place in the file.
    /// What is held stays within `decoded` of the colour limits: past it all is let go, and read
    /// again where it is asked for.
    pub(crate) fn function(&mut self, node: Node) -> FunctionRead {
        let at = match &node {
            Node::Value(value) => match value.object() {
                Some(object @ Object::Ref(_)) => {
                    end_of(self.doc, object).map(|id| (id, Vec::new()))
                }
                _ => Some((value.holder(), value.path().to_vec())),
            },
            Node::Object(object) => end_of(self.doc, object).map(|id| (id, Vec::new())),
        };
        if let Some(known) = at.as_ref().and_then(|at| self.functions.0.get(at)) {
            return known.clone();
        }
        let limits = self.color_limits;
        let mut work = Work::new(limits.decoded);
        let read = Function::parse(
            &mut Reader {
                doc: self.doc,
                limits: &limits,
                work: &mut work,
                reading: Reading::Gs,
            },
            node,
        );
        self.count_read(limits.decoded.saturating_sub(work.left()));
        let (found, size) = match read {
            Ok(Ok(function)) => {
                let size = function.memory();
                (FunctionRead::Function(Arc::new(function)), size)
            }
            Ok(Err(_)) => (FunctionRead::Broken, 0),
            Err(e) => {
                let text = format!("{e:?}");
                let size = text.len();
                (FunctionRead::Limit(text), size)
            }
        };
        if let Some(at) = at {
            let size = size.saturating_add(ENTRY);
            if self.functions.1.saturating_add(size) > limits.decoded {
                self.functions = (BTreeMap::new(), 0);
            }
            self.functions.1 += size;
            self.functions.0.insert(at, found.clone());
        }
        found
    }

    /// Whether the decoded profile `id` is one of Lab.
    pub(crate) fn is_lab_profile(&mut self, id: ObjId) -> bool {
        if let Some(known) = self.lab_icc.get(&id) {
            return *known;
        }
        let bytes = decoded(self.doc, id).unwrap_or_default();
        self.count_read(bytes.len());
        let lab = bytes.get(16..20) == Some(&b"Lab "[..]);
        self.lab_icc.insert(id, lab);
        lab
    }

    /// The ICCBased of the stream `id` is written as identity (T3): the profile equals P, and with
    /// `override_embedded` — the model's N and the model's `sources` equals P. For gray and RGB,
    /// the N of the target model also without `override_embedded`.
    pub(crate) fn icc_is_p(&mut self, id: ObjId) -> bool {
        let model = self.target.model;
        if !self.target.override_embedded && model == Model::Cmyk {
            return self.is_p_id(id);
        }
        let n = self
            .doc
            .get(id)
            .ok()
            .flatten()
            .and_then(|parsed| match &parsed.body {
                Body::Stream(stream) => stream.dict.get(b"N").and_then(Object::as_int),
                _ => None,
            });
        if n != i64::try_from(model.components()).ok() {
            return false;
        }
        if self.target.override_embedded {
            self.override_is_p()
        } else {
            self.is_p_id(id)
        }
    }

    /// The `sources` profile of the target model equals P (identity with `override_embedded`).
    pub(crate) fn override_is_p(&self) -> bool {
        let sources = &self.target.sources;
        let source = match self.target.model {
            Model::Cmyk => &sources.cmyk,
            Model::Gray => &sources.gray,
            Model::Rgb => &sources.rgb,
        };
        source[..] == self.target.destination[..]
    }

    /// The unpacked profile stream `id` equals P.
    pub(crate) fn is_p_id(&mut self, id: ObjId) -> bool {
        if let Some(same) = self.same_p.get(&id) {
            return *same;
        }
        let bytes = decoded(self.doc, id);
        let same = bytes
            .as_ref()
            .is_some_and(|b| same_profile(&b[..], &self.target.destination[..]));
        self.same_p.insert(id, same);
        if let Some(harm) = bytes.and_then(|bytes| Harm::of(&bytes)) {
            self.harm.insert(id, harm);
        }
        same
    }

    /// Notes the damaged profile of the ICCBased space that a colour is converted by. The texts
    /// are those of the drawing.
    fn note_damage(&mut self, n: u8, alternate: Option<&ColorSpace>, profile: &Src) {
        let Src::Value(value) = profile else {
            // The profile of a JPX image: [`Colors::jpx_own`].
            return;
        };
        let Some(id) = value.id() else { return };
        let Some(harm) = self.harm.get(&id) else {
            return;
        };
        let usable = alternate.is_some_and(|space| {
            !matches!(space, ColorSpace::Pattern { .. }) && space.components() == usize::from(n)
        });
        let text = harm.text(usable);
        let place = format!("obj {} {}", id.num, id.r#gen);
        self.damaged.entry(text).or_default().insert(place);
    }

    /// Puts `with` in place of the damaged profiles told so far.
    pub(crate) fn swap_damaged(&mut self, with: Damaged) -> Damaged {
        self.told += 1;
        std::mem::replace(&mut self.damaged, with)
    }

    /// Whether the profile stream `id` does not open: its colours go through `/Alternate`.
    pub(crate) fn closed(&mut self, id: ObjId) -> bool {
        self.is_p_id(id);
        matches!(self.harm.get(&id), Some(Harm::Closed))
    }

    /// The number of `space` among those of the walks; the comparisons count in `work`.
    fn number(&mut self, space: Arc<ColorSpace>, kind: Kind, work: &mut u64) -> usize {
        let found = self.named.iter().position(|(known, _)| known.same(&space));
        *work = work.saturating_add(1 + found.unwrap_or(self.named.len()) as u64);
        found.unwrap_or_else(|| {
            self.named.push((space, kind));
            self.named.len() - 1
        })
    }

    /// The space `number` of a walk without calls, with its kind.
    pub(crate) fn named(&self, number: usize) -> Option<(Arc<ColorSpace>, Kind)> {
        self.named.get(number).cloned()
    }

    /// The number and the kind of the space `value` that a walk without calls finds at
    /// `entry`. `None`: one that [`crate::attributes::plain`] does not read.
    pub(crate) fn named_entry(
        &mut self,
        entry: &ResEntry,
        value: &Value,
        work: &mut u64,
    ) -> Option<usize> {
        let number = match self.named_at.get(entry) {
            Some(known) => (*known)?,
            None => {
                let number = self.plain(value).map(|(space, kind)| {
                    let work = &mut *work;
                    self.number(space, kind, work)
                });
                self.named_at.insert(entry.clone(), number);
                number?
            }
        };
        // Each round tells the profiles that it reads.
        let (space, _) = self.named(number)?;
        self.kind(&space);
        Some(number)
    }

    /// The space `value` for a walk without calls, with its kind, where the page pass would read
    /// it alike: not one whose profile gives way to an `/Alternate`, which is not parsed here.
    pub(crate) fn plain(&mut self, value: &Value) -> Option<(Arc<ColorSpace>, Kind)> {
        let space = crate::attributes::plain(self.doc, value)?;
        let inner = match &space {
            ColorSpace::Separation { alternate, .. } => alternate.as_ref(),
            space => space,
        };
        if let ColorSpace::IccBased { profile, .. } = inner
            && let Src::Value(profile) = profile
            && !self.target.override_embedded
            && profile.id().is_none_or(|id| self.closed(id))
        {
            return None;
        }
        let kind = self.kind(&space);
        Some((Arc::new(space), kind))
    }

    /// The space kind for the lexical path (a hidden form inherits it, T9). `work`: that of
    /// [`Colors::number`].
    pub(crate) fn lexical_space(
        &mut self,
        space: &Arc<ColorSpace>,
        work: &mut u64,
    ) -> crate::lexical::Space {
        if self.keeps_numbers(space) {
            return crate::lexical::Space::Stays(space.components());
        }
        let kind = self.kind(space);
        match kind {
            Kind::Identity if self.covers(space) => crate::lexical::Space::Held,
            Kind::No | Kind::Identity | Kind::GrayDevice => match self.stays(space, kind) {
                Some(Some(n)) => crate::lexical::Space::Stays(n),
                _ => crate::lexical::Space::Other,
            },
            Kind::Translate => match space.as_ref() {
                ColorSpace::DeviceRGB => crate::lexical::Space::Rgb,
                ColorSpace::DeviceCMYK => crate::lexical::Space::Cmyk,
                _ => crate::lexical::Space::Named(self.number(space.clone(), kind, work)),
            },
            Kind::Object if matches!(space.as_ref(), ColorSpace::Separation { .. }) => {
                crate::lexical::Space::Named(self.number(space.clone(), kind, work))
            }
            _ => crate::lexical::Space::Translated,
        }
    }

    /// Whether the zeros of a space of [`Kind::Identity`] cover under overprint mode 1: an
    /// ICC-based CMYK that is P only by `override_embedded`. One with the profile P itself has the
    /// zero rule in the source too (ISO 32000-2, 8.6.5.7).
    pub(crate) fn covers(&mut self, space: &ColorSpace) -> bool {
        self.target.model == Model::Cmyk
            && matches!(space, ColorSpace::IccBased { profile, .. } if !self.is_p(profile))
    }

    /// Of a space whose numbers no conversion changes: `None` for the target's own (its Device
    /// space, P), the number of components for any other. `None` for the whole: a space that
    /// converts. `kind`: that of `space`.
    pub(crate) fn stays(&mut self, space: &ColorSpace, kind: Kind) -> Option<Option<usize>> {
        let (space, kind) = match space {
            ColorSpace::Pattern { base: Some(base) } => (base.as_ref(), self.kind(base)),
            space => (space, kind),
        };
        let own = kind == Kind::Identity
            || self.own_family(space).is_some()
            || self.target.model == Model::Cmyk && matches!(space, ColorSpace::CalCMYK(_));
        match kind {
            Kind::Translate | Kind::Later(_) => None,
            _ if own => Some(None),
            _ => Some(Some(space.components())),
        }
    }

    fn is_p(&mut self, profile: &Src) -> bool {
        let id = match profile {
            Src::Value(value) => value.id(),
            // A profile that the file does not name ([`Colors::held_space`]).
            Src::Inline(Object::Str(held)) => {
                self.count_read(held.len());
                return same_profile(held, &self.target.destination[..]);
            }
            Src::Inline(object) => object.as_ref_id(),
        };
        id.is_some_and(|id| self.is_p_id(id))
    }

    /// The ICCBased profile `profile` with `n` components is written as identity (T3); for gray and
    /// RGB — only the target model's N.
    fn icc_space_is_p(&mut self, n: u8, profile: &Src) -> bool {
        let model = self.target.model;
        if self.target.override_embedded {
            return usize::from(n) == model.components() && self.override_is_p();
        }
        self.is_p(profile) && (model == Model::Cmyk || usize::from(n) == model.components())
    }

    /// The space of the samples of a JPX image without `/ColorSpace` whose codestream has the
    /// colour `own`, as the renderer takes it (`image_space` of `ifpdf-render`; ISO 32000-2
    /// 7.4.9): a Device space gives way to the `/Default*` of the stream, sRGB, sYCC (its samples
    /// come out as sRGB), the gray of the sRGB curve, ROMM RGB and an embedded profile do not.
    /// `room` as in [`Colors::held_space`].
    fn jpx_own(
        &mut self,
        own: &ifpdf_image::JpxColor,
        n: u8,
        room: (usize, usize),
    ) -> Option<JpxOwn> {
        use ifpdf_image::JpxColor;
        let mut harm = None;
        let space = match own {
            JpxColor::Cmyk => return Some(JpxOwn::Device(JpxFamily::Cmyk)),
            JpxColor::Rgb => return Some(JpxOwn::Device(JpxFamily::Rgb)),
            JpxColor::Gray => return Some(JpxOwn::Device(JpxFamily::Gray)),
            JpxColor::SRgb | JpxColor::SYcc => {
                self.held_space(ifpdf_color::builtin_rgb_profile(), 3, room)?
            }
            JpxColor::SGray => self.held_space(ifpdf_color::builtin_gray_profile(), 1, room)?,
            JpxColor::RommRgb => {
                self.held_space(ifpdf_color::builtin_romm_rgb_profile(), 3, room)?
            }
            JpxColor::Icc(profile) => {
                if !self.target.override_embedded
                    && !same_profile(profile, &self.target.destination[..])
                {
                    harm = Harm::of(profile).map(|harm| harm.text(false));
                }
                self.held_space(profile, n, room)?
            }
            JpxColor::Lab(range) => {
                let array = |numbers: &[f64]| {
                    let real = |v: &f64| ifpdf_model::Real::new(*v).ok().map(Object::Real);
                    Object::Array(numbers.iter().filter_map(real).collect())
                };
                let mut dict = Dict::default();
                dict.insert(Name::new("WhitePoint"), array(&[0.9642, 1.0, 0.8249]));
                dict.insert(Name::new("Range"), array(&range.get().map(f64::from)));
                Arc::new(ColorSpace::Lab(Src::Inline(Object::Dict(dict))))
            }
        };
        Some(JpxOwn::Space {
            space,
            harm,
            sycc: *own == JpxColor::SYcc,
        })
    }

    /// The ICCBased space of `n` components over a profile that the file does not name, kept to the
    /// end of the run. `room`: the bytes that the pass holds and the limit of the memory; `None`: a
    /// profile not held yet is past it, beside them or beside the profiles of all passes.
    fn held_space(&mut self, bytes: &[u8], n: u8, room: (usize, usize)) -> Option<Arc<ColorSpace>> {
        use std::hash::{Hash as _, Hasher as _};
        self.count_read(bytes.len());
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        let key = (hasher.finish(), n);
        let same = |space: &&Arc<ColorSpace>| {
            matches!(space.as_ref(), ColorSpace::IccBased {
                profile: Src::Inline(Object::Str(held)),
                ..
            } if held.as_slice() == bytes)
        };
        if let Some(space) = self.held.get(&key).and_then(|held| held.iter().find(same)) {
            return Some(space.clone());
        }
        let (used, limit) = room;
        if used.max(self.held_bytes).saturating_add(bytes.len()) > limit {
            return None;
        }
        let space = Arc::new(ColorSpace::IccBased {
            n,
            p: None,
            alternate: None,
            alternate_dropped: false,
            profile: ifpdf_color::held_profile(bytes),
        });
        self.held_bytes += bytes.len();
        self.held_kinds.insert(Arc::as_ptr(&space).addr(), None);
        self.held.entry(key).or_default().push(space.clone());
        Some(space)
    }

    /// The space kind (§8.6.5.6: the state space is already after `/Default*`). That of a space
    /// over a held profile is found once: each time would read the profile. No damage is noted for
    /// it, and the spot colourants step replaces none.
    pub(crate) fn kind(&mut self, space: &ColorSpace) -> Kind {
        let held = match space {
            ColorSpace::IccBased {
                profile: Src::Inline(_),
                ..
            } => Some(std::ptr::from_ref(space).addr()),
            _ => None,
        };
        let known = held.and_then(|at| self.held_kinds.get(&at));
        let asked = known.is_some();
        if let Some(Some(kind)) = known {
            return *kind;
        }
        let kind = self.kind_of(space);
        // A refusal of the predicate is told each time.
        if let Some(at) = held.filter(|_| asked && !matches!(kind, Kind::Later(_))) {
            self.held_kinds.insert(at, Some(kind));
        }
        kind
    }

    fn kind_of(&mut self, space: &ColorSpace) -> Kind {
        // The target model's Device space (without `/Default*`) and DeviceGray are not converted
        // (T2); CalCMYK — as DeviceCMYK (§8.6.5.1).
        let model = self.target.model;
        if self.replaced(space) {
            return Kind::No;
        }
        // `gray: KOnly` (decision 1): decided before the ICCBased and CalGray arms; what is
        // not replaced goes the `OFF` way.
        match self.gray_device(space) {
            Ok(true) => return Kind::GrayDevice,
            Ok(false) => {}
            Err(()) => return Kind::Later(GRAY_PREDICATE),
        }
        match space {
            ColorSpace::DeviceRGB if model == Model::Rgb => Kind::No,
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) if model != Model::Cmyk => {
                Kind::Translate
            }
            ColorSpace::DeviceRGB
            | ColorSpace::CalGray(_)
            | ColorSpace::CalRGB(_)
            | ColorSpace::Lab(_) => Kind::Translate,
            ColorSpace::DeviceGray | ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => Kind::No,
            ColorSpace::IccBased {
                n,
                profile,
                alternate,
                ..
            } => {
                if self.icc_space_is_p(*n, profile) {
                    Kind::Identity
                } else {
                    // The colours are converted by it; with the switch it is not read. The `/CS` of
                    // a group does not come here: no colour is converted by it.
                    if !self.target.override_embedded {
                        self.note_damage(*n, alternate.as_deref(), profile);
                    }
                    Kind::Translate
                }
            }
            ColorSpace::Indexed { base, .. } => {
                let base = self.kind(base);
                Self::object_kind(base)
            }
            ColorSpace::Pattern { base: Some(base) } => {
                let base = self.kind(base);
                Self::object_kind(base)
            }
            ColorSpace::Pattern { base: None } => Kind::No,
            ColorSpace::Separation { alternate, .. } => {
                let alternate = self.kind(alternate);
                self.alternate_kind(alternate, "Separation")
            }
            ColorSpace::DeviceN {
                alternate,
                nchannel,
                attributes,
                ..
            } => {
                let name = if *nchannel { "NChannel" } else { "DeviceN" };
                let alternate = self.kind(alternate);
                let own = self.alternate_kind(alternate, name);
                match attributes {
                    Some(src) => {
                        let parsed = self.attributes(src);
                        self.device_n_kind(own, &parsed)
                    }
                    None => own,
                }
            }
        }
    }

    /// Parsed DeviceN attributes of `src` (once per value).
    pub(crate) fn attributes(
        &mut self,
        src: &Src,
    ) -> Arc<Result<crate::attributes::Attributes, &'static str>> {
        if src.value().is_none() {
            return Arc::new(Err("DeviceN attributes inline"));
        }
        let gone = self.inks.as_ref().map_or(0, |inks| inks.scanned.get());
        let gone = gone.saturating_add(self.read);
        let mut compared = Compared::new(0, self.left.saturating_sub(gone));
        let known = |number: usize| self.attributes.get(number).map(|(src, _)| src);
        let found = self.attributes_at.find(src, known, &mut compared);
        self.read = self.read.saturating_add(compared.work);
        if compared.past() {
            return Arc::new(Err("work limit exceeded"));
        }
        let number = found.unwrap_or(self.attributes.len());
        self.attributes_at.keep(src, number);
        if let Some((_, found)) = self.attributes.get(number) {
            return found.clone();
        }
        let (doc, at, sets) = (self.doc, &mut self.colorants_at, &mut self.colorants);
        let shared = |value: &Value| {
            let known = at.entry(written_at(value));
            *known.or_insert_with(|| {
                let entries = crate::attributes::colorants(doc, value)?.into();
                let verdict = None;
                sets.push(SharedColorants { entries, verdict });
                Ok(sets.len() - 1)
            })
        };
        let parsed = Arc::new(crate::attributes::parse(doc, src, shared));
        self.attributes.push((src.clone(), parsed.clone()));
        parsed
    }

    /// What the plan makes of the `/Colorants` dictionary `number`, found once. Its damaged profiles
    /// are told once for each [`Self::told`], and count then.
    fn verdict(&mut self, number: usize) -> Rc<Verdict> {
        let Some(set) = self.colorants.get_mut(number) else {
            return Rc::default();
        };
        let found = match &mut set.verdict {
            Some((verdict, told)) if *told == self.told => return verdict.clone(),
            Some((verdict, told)) => {
                *told = self.told;
                verdict.clone()
            }
            None => {
                let entries = set.entries.clone();
                let verdict = Rc::new(self.judge(&entries));
                if let Some(set) = self.colorants.get_mut(number) {
                    set.verdict = Some((verdict.clone(), self.told));
                }
                verdict
            }
        };
        for (text, places) in &found.damaged {
            self.read = self.read.saturating_add(places.len() as u64);
            let told = self.damaged.entry(text.clone()).or_default();
            told.extend(places.iter().cloned());
        }
        found
    }

    fn judge(&mut self, entries: &[crate::attributes::Colorant]) -> Verdict {
        let mut verdict = Verdict::default();
        let others = std::mem::take(&mut self.damaged);
        for (at, colorant) in entries.iter().enumerate() {
            crate::rows::steps(1);
            let ColorSpace::Separation { alternate, .. } = colorant.space.as_ref() else {
                continue;
            };
            verdict.cmyk |= self.cmyk_inside(alternate);
            if matches!(verdict.kind, Some(Kind::Later(_))) {
                continue;
            }
            let own = self.kind(alternate);
            let [all, changed] = &mut verdict.devices;
            if let Some(family) = colorant.device {
                all.insert(family);
                if own != Kind::No {
                    changed.insert(family);
                }
            }
            if matches!(own, Kind::Translate | Kind::Identity | Kind::GrayDevice) {
                verdict.converted.push(at);
            }
            match self.alternate_kind(own, "DeviceN /Colorants entry") {
                Kind::Object => verdict.kind = Some(Kind::Object),
                Kind::Later(kind) => {
                    verdict.kind = Some(Kind::Later(kind));
                    verdict.damaged = self.damaged.clone();
                }
                // `alternate_kind` maps a replaced grey to `Object` or `Later`.
                _ => {}
            }
        }
        let damaged = std::mem::replace(&mut self.damaged, others);
        if !matches!(verdict.kind, Some(Kind::Later(_))) {
            verdict.damaged = damaged;
        }
        verdict
    }

    /// The `/Process` with the space `process` is removed from the written DeviceN — any but the
    /// target's Device space and P. Its values are the operands themselves (ISO 32000-2 Table 71),
    /// so another space cannot be put under them; without it the space paints through the
    /// alternate.
    pub(crate) fn drops_process(&mut self, process: &ColorSpace) -> bool {
        self.own_family(process).is_none() && self.kind(process) != Kind::Identity
    }

    /// The `/Default*` family of `space` when it is the target's Device space.
    fn own_family(&self, space: &ColorSpace) -> Option<&'static str> {
        match (self.target.model, space) {
            (Model::Cmyk, ColorSpace::DeviceCMYK) => Some("CMYK"),
            (Model::Gray, ColorSpace::DeviceGray) => Some("Gray"),
            (Model::Rgb, ColorSpace::DeviceRGB) => Some("RGB"),
            _ => None,
        }
    }

    /// A space of [`Kind::Object`] that paints as before with the same numbers — a DeviceN whose
    /// alternate is not converted (only its attributes are), and an Indexed or Pattern space over
    /// one. It meets no refusal that asks whether the numbers or the painted colour change.
    ///
    pub(crate) fn keeps_numbers(&mut self, space: &ColorSpace) -> bool {
        match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                self.keeps_numbers(base)
            }
            ColorSpace::DeviceN { alternate, .. } => {
                self.kind(space) == Kind::Object && self.kind(alternate) == Kind::No
            }
            _ => false,
        }
    }

    /// The space changes the numbers or the colour of what is painted with it: not
    /// [`Kind::No`] and not [`Self::keeps_numbers`].
    fn moves(&mut self, space: &ColorSpace) -> bool {
        self.kind(space) != Kind::No && !self.keeps_numbers(space)
    }

    /// The kind of DeviceN with attributes: a convertible alternate of a `/Colorants` entry,
    /// `/Process` ICC = P or one to remove ([`Self::drops_process`]) — [`Kind::Object`]; an
    /// entry with a special alternate — `transform.not_ready`.
    fn device_n_kind(
        &mut self,
        own: Kind,
        parsed: &Result<crate::attributes::Attributes, &'static str>,
    ) -> Kind {
        if let Kind::Later(_) = own {
            return own;
        }
        let parsed = match parsed {
            Ok(parsed) => parsed,
            Err(kind) if own == Kind::Object => return Kind::Later(kind),
            Err(_) => return own,
        };
        let mut object = own == Kind::Object;
        // The target's Device space stays; P gets its name and any other `/Process` is removed.
        if let Some(process) = &parsed.process {
            object |= self.own_family(process).is_none();
        }
        match parsed.colorants.and_then(|set| self.verdict(set).kind) {
            Some(Kind::Later(kind)) => return Kind::Later(kind),
            found => object |= found.is_some(),
        }
        if object { Kind::Object } else { own }
    }

    /// The kind of Indexed and `[/Pattern base]` by the kind of the base: a convertible one —
    /// [`Kind::Object`].
    fn object_kind(base: Kind) -> Kind {
        match base {
            Kind::Translate | Kind::Identity | Kind::Object | Kind::GrayDevice => Kind::Object,
            other => other,
        }
    }

    /// The kind of a Separation and DeviceN space by the kind of its alternate: a convertible one —
    /// [`Kind::Object`]; a special alternate (not allowed, §8.6.6.4) — as the kind of the next
    /// part.
    fn alternate_kind(&self, alternate: Kind, name: &'static str) -> Kind {
        match alternate {
            Kind::Translate | Kind::Identity | Kind::GrayDevice => Self::object_kind(alternate),
            Kind::Object => Kind::Later(name),
            other => other,
        }
    }

    /// CMYK plates of the colour `components` of the space `space` under the way `way`; for
    /// gray and RGB — the values of the target group (the first components of the model). Not a
    /// paint colour: alternates, Indexed tables, annotation entries (own keep-black modes do not
    /// act).
    pub(crate) fn plates(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f64],
        way: Way,
    ) -> Result<[u16; 4], String> {
        self.plates_with(space, components, way, Use::Colour)
    }

    /// [`Colors::plates`] for an image sample, or the `/Matte` of an image, in the space of the
    /// image: a `/Range` that is not the numbers' own does not clamp it
    /// (`Converter::convert_sample`).
    pub(crate) fn plates_sample(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f64],
        way: Way,
    ) -> Result<[u16; 4], String> {
        self.plates_with(space, components, way, Use::Sample)
    }

    /// What the samples of an image in `space` stand for, by the space the converter converts
    /// ([`Colors::leaf`]; `Converter::image_numbers`).
    pub(crate) fn image_numbers(
        &mut self,
        space: &Arc<ColorSpace>,
    ) -> Result<ifpdf_content::IccNumbers, String> {
        match self.leaf(space).cloned() {
            Some(leaf) => self
                .converter
                .image_numbers(&leaf)
                .map_err(|e| format!("{e:?}")),
            None => Ok(ifpdf_content::IccNumbers::Unit),
        }
    }

    /// [`Colors::plates`] for a paint colour (operands of colour operators): the own
    /// keep-black modes correct it (`Converter::convert_paint`, the rule in
    /// [`Colors::override_gray`]).
    pub(crate) fn plates_paint(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f64],
        way: Way,
    ) -> Result<[u16; 4], String> {
        self.plates_with(space, components, way, Use::Paint)
    }

    /// Plates of an operand of a colour operator. `kept`: the nearest effective group is kept by
    /// `Blend::Keep` and is not CMYK (`Pass::kept_non_cmyk`). The render in a mode converts a paint
    /// colour into such a group by the ordinary link: the own rule acts only on a CMYK destination,
    /// the lcms modes only on CMYK → CMYK links. So the operand is converted as at `OFF`
    /// ([`Colors::plates`]: no own correction). Under an lcms mode the converter holds no `OFF`
    /// link for a CMYK source: refused by name. Outside such a group — [`Colors::plates_paint`].
    ///
    pub(crate) fn plates_operand(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f64],
        way: Way,
        kept: bool,
    ) -> Result<[u16; 4], String> {
        if !kept || self.target.model != Model::Cmyk {
            return self.plates_paint(space, components, way);
        }
        let lcms = matches!(
            self.target.keep_black.cmyk,
            ifpdf_color::KeepCmyk::LcmsKOnly | ifpdf_color::KeepCmyk::LcmsKPlane
        );
        let cmyk_source = matches!(
            space.as_ref(),
            ColorSpace::DeviceCMYK | ColorSpace::IccBased { n: 4, .. }
        );
        if lcms && cmyk_source {
            return Err(KEPT_GROUP_LCMS.to_string());
        }
        self.plates(space, components, way)
    }

    /// A space under an lcms keep-black mode converts a CMYK source (the seam rulings of
    /// 2026-12-07): the space itself (the space of an image or a shading), the base of an Indexed
    /// space, or the alternate of a Separation or DeviceN space or of a `/Colorants` entry
    /// (themselves, as the base of Indexed or of a pattern), is CMYK and is translated. Its
    /// samples, table or tint function are then built through the black-preserving link
    /// ([`Colors::plates_operand`]).
    pub(crate) fn lcms_cmyk_inside(&mut self, space: &ColorSpace) -> bool {
        if self.target.model != Model::Cmyk
            || !matches!(
                self.target.keep_black.cmyk,
                ifpdf_color::KeepCmyk::LcmsKOnly | ifpdf_color::KeepCmyk::LcmsKPlane
            )
        {
            return false;
        }
        self.cmyk_inside(space)
    }

    fn cmyk_inside(&mut self, space: &ColorSpace) -> bool {
        match space {
            ColorSpace::DeviceCMYK | ColorSpace::IccBased { n: 4, .. } => {
                self.kind(space) == Kind::Translate
            }
            ColorSpace::Pattern { base: Some(base) } | ColorSpace::Indexed { base, .. } => {
                self.cmyk_inside(base)
            }
            ColorSpace::Separation { alternate, .. } => self.cmyk_inside(alternate),
            ColorSpace::DeviceN {
                alternate,
                attributes,
                ..
            } => {
                if self.cmyk_inside(alternate) {
                    return true;
                }
                let Some(src) = attributes else {
                    return false;
                };
                let parsed = self.attributes(src);
                let Ok(parsed) = parsed.as_ref() else {
                    return false;
                };
                (parsed.colorants).is_some_and(|set| self.verdict(set).cmyk)
            }
            _ => false,
        }
    }

    /// The space the converter converts for `space`: with `override_embedded` the Device space of
    /// an ICCBased one; `None` — a link of its own ([`Colors::link`]).
    fn leaf<'a>(&'a self, space: &'a Arc<ColorSpace>) -> Option<&'a Arc<ColorSpace>> {
        match space.as_ref() {
            ColorSpace::IccBased { n, .. } if self.target.override_embedded => {
                match (self.target.model, n) {
                    (Model::Cmyk | Model::Gray, 1) | (Model::Rgb, 3) => None,
                    (_, 1) => Some(&self.device_gray),
                    (_, 3) => Some(&self.device_rgb),
                    _ => Some(&self.device_cmyk),
                }
            }
            _ => Some(space),
        }
    }

    /// A converter of its own for a worker with the values of [`Colors::plates`] in `space`,
    /// with `sample` those of [`Colors::plates_sample`]; `None` — only the calling thread
    /// converts them.
    pub(crate) fn fork(
        &mut self,
        space: &Arc<ColorSpace>,
        way: Way,
        sample: bool,
    ) -> Option<ifpdf_color::ImageFork> {
        let leaf = self.leaf(space)?.clone();
        // The fork copies this setting with the rest.
        self.set_bpc(way);
        let probe = vec![0f32; leaf.components()];
        // A fork copies what the converter keeps of a space it has converted a colour of.
        self.converter
            .convert(&leaf, &probe, way.intent, &mut [0u16; 4])
            .ok()?;
        self.converter
            .image_fork(&leaf, &probe, way.intent, false, 0, false, false, sample)
    }

    fn plates_with(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f64],
        way: Way,
        of: Use,
    ) -> Result<[u16; 4], String> {
        let values: Vec<f32> = components.iter().map(|c| *c as f32).collect();
        let mut out = [0u16; 4];
        let model = self.target.model;
        let space = match space.as_ref() {
            ColorSpace::IccBased { n: 1, .. }
                if self.target.override_embedded && model == Model::Cmyk =>
            {
                return self.override_gray(&values, way, of == Use::Paint);
            }
            _ => match self.leaf(space) {
                Some(leaf) => leaf.clone(),
                None => return self.override_own(&values, way),
            },
        };
        self.set_bpc(way);
        let intent = way.intent;
        let converted = match of {
            Use::Paint => self
                .converter
                .convert_paint(&space, &values, intent, &mut out),
            Use::Sample => self
                .converter
                .convert_sample(&space, &values, intent, &mut out),
            Use::Colour => self.converter.convert(&space, &values, intent, &mut out),
        };
        converted.map_err(|e| format!("{e:?}"))?;
        Ok(out)
    }

    /// ICC gray under `override_embedded`: u = ⌊g·65535⌋ (`quant::unit`, as the input of a leaf of
    /// `Converter`), the link `sources.gray` → P with the link parameters of `ifpdf-color` (the
    /// intent and BPC of the place, exact precomputation), plates — by the K path (`path_k`).
    /// A paint colour (`paint`) takes the own keep-black rule of `ifpdf-color` after the link (its
    /// refusal stays as at `OFF`), not at Absolute — as the converter's grey leaf.
    fn override_gray(&mut self, values: &[f32], way: Way, paint: bool) -> Result<[u16; 4], String> {
        let link = self.link(way)?;
        let input = [ifpdf_color::quant::unit(
            values.first().copied().unwrap_or(0.0),
        )];
        let mut out = [0u16; 4];
        link.apply(&input, &mut out).map_err(|e| format!("{e:?}"))?;
        let fixed = (paint && way.intent != Intent::AbsoluteColorimetric)
            .then(|| {
                self.target
                    .keep_black
                    .paint_fix(ifpdf_icc::Model::Gray, &input)
            })
            .flatten();
        Ok(fixed.unwrap_or(out).map(ifpdf_color::quant::path_k))
    }

    /// ICCBased N of the target model under `override_embedded` for gray and RGB: the link
    /// `sources` of the model → P with the parameters of `override_gray`, input — `quant::unit`,
    /// output — the value of the target group with no K path (as a leaf of `Converter` in the
    /// target group).
    fn override_own(&mut self, values: &[f32], way: Way) -> Result<[u16; 4], String> {
        let link = self.link(way)?;
        let n = self.target.model.components();
        let input: Vec<u16> = (0..n)
            .map(|i| ifpdf_color::quant::unit(values.get(i).copied().unwrap_or(0.0)))
            .collect();
        let mut out = [0u16; 4];
        let Some(slot) = out.get_mut(..n) else {
            return Err("override link: components".to_string());
        };
        link.apply(&input, slot).map_err(|e| format!("{e:?}"))?;
        Ok(out)
    }

    /// The link `sources` of the ICCBased model under `override_embedded` → P at the way
    /// `way`: for CMYK — `sources.gray` → P (T11), for gray and RGB — `sources` of the model →
    /// P.
    fn link(&mut self, way: Way) -> Result<Arc<ifpdf_icc::Transform>, String> {
        let key = (way.intent as u8, way.bpc);
        let (source, from, to) = match self.target.model {
            Model::Cmyk => (
                &self.target.sources.gray,
                ifpdf_icc::Model::Gray,
                ifpdf_icc::Model::Cmyk,
            ),
            Model::Gray => (
                &self.target.sources.gray,
                ifpdf_icc::Model::Gray,
                ifpdf_icc::Model::Gray,
            ),
            Model::Rgb => (
                &self.target.sources.rgb,
                ifpdf_icc::Model::Rgb,
                ifpdf_icc::Model::Rgb,
            ),
        };
        let link = match self.gray_links.get(&key) {
            Some(link) => link.clone(),
            None => {
                let limits = ifpdf_icc::Limits::default();
                let gray = ifpdf_icc::Profile::from_bytes(source, &limits)
                    .map_err(|e| format!("{e:?}"))?;
                let p = ifpdf_icc::Profile::from_bytes(&self.target.destination, &limits)
                    .map_err(|e| format!("{e:?}"))?;
                let options = ifpdf_icc::Options {
                    intent: match way.intent {
                        Intent::Perceptual => ifpdf_icc::Intent::Perceptual,
                        Intent::RelativeColorimetric => ifpdf_icc::Intent::RelativeColorimetric,
                        Intent::Saturation => ifpdf_icc::Intent::Saturation,
                        Intent::AbsoluteColorimetric => ifpdf_icc::Intent::AbsoluteColorimetric,
                    },
                    black_point_compensation: way.bpc,
                    precalc: ifpdf_icc::Precalc::High,
                };
                // The same black point compensation mode as the links through
                // `ifpdf_color::Converter` with [`Way::bpc`] (ISO 18619 when on), so
                // one plan never mixes two modes.
                let mode = if way.bpc {
                    ifpdf_icc::BpcMode::Iso18619
                } else {
                    ifpdf_icc::BpcMode::None
                };
                let link = Arc::new(
                    ifpdf_icc::Transform::with_bpc(&gray, from, &p, to, &options, mode, &limits)
                        .map_err(|e| format!("{e:?}"))?,
                );
                self.gray_links.insert(key, link.clone());
                link
            }
        };
        Ok(link)
    }

    /// The way of a place: the plan's intent, else the object's (T7); the black point by the key
    /// `bpc` of its state, else the plan's. Under AbsoluteColorimetric the key "shall be treated
    /// as OFF" (ISO 32000-2, 8.6.5.9), and the converter compensates nothing there.
    pub(crate) fn way(&self, name: &Name, bpc: Option<bool>) -> Way {
        let intent = self.target.intent.unwrap_or_else(|| intent_of(name));
        Way {
            intent,
            bpc: intent != Intent::AbsoluteColorimetric && bpc.unwrap_or(self.target.bpc),
        }
    }

    /// [`Colors::way`] of a paint in `state`.
    pub(crate) fn way_of(&self, state: &GState<'_>) -> Way {
        self.way(&state.intent, bpc_key(state.black_point))
    }

    /// The black point of the next conversions of the converter; one before each of them.
    pub(crate) fn set_bpc(&mut self, way: Way) {
        self.converter.set_black_point(if way.bpc {
            BlackPoint::On
        } else {
            BlackPoint::Off
        });
    }

    /// The way of the shading of the type 2 pattern `pattern` painted in `state`: `/RI` and
    /// `/UseBlackPtComp` of its `/ExtGState` replace those of the state (ISO 32000-2 §11.6.7), read
    /// as the renderer reads them.
    pub(crate) fn pattern_way(&self, pattern: &PatternRef<'_>, state: &GState<'_>) -> Way {
        self.pattern_way_in(&pattern.pattern, &state.intent, bpc_key(state.black_point))
    }

    /// [`Colors::pattern_way`] of the pattern dictionary `pattern` over an intent and a black point
    /// key.
    pub(crate) fn pattern_way_in(&self, pattern: &Value, intent: &Name, bpc: Option<bool>) -> Way {
        let (mut intent, mut bpc) = (intent.clone(), bpc);
        if let Some(ext) = pattern.key(b"ExtGState")
            && let Some((ri, black)) = ext.object().and_then(|ext| {
                found_at(self.doc, ext, |ext| {
                    let ext = ext.as_dict()?;
                    Some((ext.get(b"RI").cloned(), ext.get(b"UseBlackPtComp").cloned()))
                })
            })
        {
            if let Some(Object::Name(name)) = ri.as_ref().and_then(|v| last(self.doc, v)) {
                intent = ifpdf_content::intent_read(&name).0;
            }
            // Null or an undefined object: an absent key (§7.3.7, §7.3.10).
            match black.map(|v| last(self.doc, &v)) {
                None | Some(None | Some(Object::Null)) => {}
                Some(Some(value)) => {
                    let name = value.as_name();
                    bpc = bpc_key(ifpdf_content::black_point_read(name).0);
                }
            }
        }
        self.way(&intent, bpc)
    }
}

/// Decoded bytes of the stream of object `id`.
/// Profiles are equal (T3): for v4 with a non-zero Profile ID in both — by ID (ICC.1 v4 §7.2.18:
/// MD5 of the profile with flags, intent and the ID itself zeroed), otherwise by bytes.
pub fn same_profile(a: &[u8], b: &[u8]) -> bool {
    fn id(p: &[u8]) -> Option<&[u8]> {
        (p.len() >= 128 && p.get(8) == Some(&4))
            .then(|| p.get(84..100))
            .flatten()
            .filter(|id| id.iter().any(|&x| x != 0))
    }
    match (id(a), id(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

pub(crate) fn decoded(doc: &Document, id: ObjId) -> Option<Vec<u8>> {
    let parsed = doc.get(id).ok()??;
    let Body::Stream(stream) = &parsed.body else {
        return None;
    };
    let mut bytes = Vec::new();
    let mut work = Work::new(PROFILE);
    doc.decode(stream, PROFILE, &mut work, |chunk| {
        bytes.extend_from_slice(chunk)
    })
    .ok()?;
    Some(bytes)
}

/// Text of the refusal `transform.not_ready`: a CMYK operand under an lcms keep-black mode
/// inside a group kept by `Blend::Keep` whose space is not CMYK ([`Colors::plates_operand`]).
const KEPT_GROUP_LCMS: &str = "keep_black inside a kept non-CMYK group";

/// Comparisons with what the run has: each counts one, up to a limit of the work.
pub(crate) struct Compared {
    pub work: u64,
    limit: u64,
}

impl Compared {
    pub(crate) fn new(work: u64, limit: u64) -> Compared {
        Compared { work, limit }
    }

    /// Counts one more; `false`: it is past the limit and is not made.
    fn one(&mut self) -> bool {
        self.more(1)
    }

    /// As [`Self::one`], for a comparison of `units`. The count stops one past the limit.
    fn more(&mut self, units: u64) -> bool {
        crate::rows::steps(units as usize);
        let most = self.work.max(self.limit.saturating_add(1));
        self.work = self.work.saturating_add(units).min(most);
        !self.past()
    }

    pub(crate) fn past(&self) -> bool {
        self.work > self.limit
    }

    /// The number of the first of `members` that is `space`; `None` among them: one of another way
    /// or kind. Each counts one and the steps of its comparison; past the limit nothing is found.
    fn find<'s>(
        &mut self,
        members: impl Iterator<Item = Option<&'s ColorSpace>>,
        space: &ColorSpace,
    ) -> Option<usize> {
        for (number, member) in members.enumerate() {
            if !self.one() {
                return None;
            }
            let Some(member) = member else {
                continue;
            };
            let most = usize::try_from(self.limit - self.work).unwrap_or(usize::MAX);
            let mut left = most;
            let same = member.same_within(space, &mut left);
            self.more((most - left) as u64);
            match same {
                Some(true) => return Some(number),
                Some(false) => {}
                None => {
                    self.more(u64::MAX);
                    return None;
                }
            }
        }
        None
    }
}

/// Whether two readings of a space are one: a walk without calls does not parse the `/Alternate` of
/// an ICCBased space.
fn like(a: &ColorSpace, b: &ColorSpace) -> bool {
    match (a, b) {
        (
            ColorSpace::IccBased { n, profile, .. },
            ColorSpace::IccBased {
                n: other_n,
                profile: other,
                ..
            },
        ) => n == other_n && profile.same(other),
        (
            ColorSpace::Separation {
                name,
                alternate,
                tint,
                ..
            },
            ColorSpace::Separation {
                name: other_name,
                alternate: other_alternate,
                tint: other,
                ..
            },
        ) => name == other_name && tint.same(other) && like(alternate, other_alternate),
        (a, b) => a.same(b),
    }
}

/// The tint functions of a space and their alternates, at any depth.
fn tints(space: &ColorSpace) -> Option<(&Src, &ColorSpace)> {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => tints(base),
        ColorSpace::Separation {
            tint, alternate, ..
        }
        | ColorSpace::DeviceN {
            tint, alternate, ..
        } => Some((tint, alternate)),
        _ => None,
    }
}

/// The colour operator rule: the converted record of the place or `None` — the place does not
/// change. `color` — the colour after the operator, `kind` — the kind of its space. Outside a
/// kept non-CMYK group ([`rule_in`] with `kept: false`): streams without calls (`lexical.rs`).
///
pub(crate) fn rule(
    colors: &mut Colors<'_>,
    name: &[u8],
    operands: &[Object],
    space: &Arc<ColorSpace>,
    components: &[f64],
    kind: Kind,
    way: Way,
) -> Result<Option<Edit>, String> {
    let operand = named(name, operands);
    rule_in(colors, name, operand, space, components, kind, way, false)
}

/// [`rule`] of the pass; `operand` — [`named`]; `kept` — the place is inside a kept non-CMYK group
/// (`Pass::kept_non_cmyk`, [`Colors::plates_operand`]).
#[allow(clippy::too_many_arguments)]
fn rule_in(
    colors: &mut Colors<'_>,
    name: &[u8],
    operand: Option<&[u8]>,
    space: &Arc<ColorSpace>,
    components: &[f64],
    kind: Kind,
    way: Way,
    kept: bool,
) -> Result<Option<Edit>, String> {
    let fill = matches!(name, b"rg" | b"g" | b"k" | b"cs" | b"sc" | b"scn");
    let model = colors.target.model;
    let translated = |colors: &mut Colors<'_>| -> Result<String, String> {
        let plates = colors.plates_operand(space, components, way, kept)?;
        Ok(numbers::values(model, &plates))
    };
    let set = model.set_op(fill);
    let sc = if fill { "sc" } else { "SC" };
    Ok(match name {
        b"rg" | b"RG" | b"g" | b"G" | b"k" | b"K" => match kind {
            Kind::Translate => Some(Edit::Replace(
                format!("{} {set}", translated(colors)?).into_bytes(),
            )),
            // `gray: KOnly`: the operator stays (DeviceGray under a replaced `/DefaultGray`).
            Kind::GrayDevice => None,
            _ => None,
        },
        b"sc" | b"scn" | b"SC" | b"SCN" => match kind {
            Kind::Translate => {
                let op = String::from_utf8_lossy(name).into_owned();
                Some(Edit::Replace(
                    format!("{} {op}", translated(colors)?).into_bytes(),
                ))
            }
            Kind::Object => pattern_operands(colors, name, operand, space, components, way, kept)?,
            Kind::GrayDevice => None,
            _ => None,
        },
        b"cs" | b"CS" => {
            let device =
                operand.is_some_and(|n| matches!(n, b"DeviceRGB" | b"DeviceGray" | b"DeviceCMYK"));
            let cs = if fill { "cs" } else { "CS" };
            let initial = match kind {
                Kind::Translate => translated(colors)?,
                Kind::Identity if !device => components
                    .iter()
                    .map(|c| numbers::operand(*c))
                    .collect::<Vec<_>>()
                    .join(" "),
                // `gray: KOnly`: no initial colour — DeviceGray, CalGray and ICCBased within
                // `/Range` [0 1] all start at 0.0 (§8.6.8, Table 73, `CS`).
                Kind::GrayDevice => return Ok(None),
                _ => return Ok(None),
            };
            let target_operand = operand.is_some_and(|n| n == model.device());
            if device && !target_operand {
                Some(Edit::Replace(
                    format!(
                        "/{} {cs} {initial} {sc}",
                        String::from_utf8_lossy(model.device())
                    )
                    .into_bytes(),
                ))
            } else {
                // The resource written in place, or the Device space of the target under
                // `/Default*`.
                Some(Edit::Insert(format!(" {initial} {sc}").into_bytes()))
            }
        }
        _ => None,
    })
}

/// `scn`/`SCN` of a pattern with a base: the components before the pattern name are the base in the
/// target's Device space (`numbers::values`), the name as is; an ICC base = P (T3) and Indexed —
/// numbers as is, `None`. Indexed (`sc`/`scn` of an index) — `None` (item 1).
fn pattern_operands(
    colors: &mut Colors<'_>,
    name: &[u8],
    operand: Option<&[u8]>,
    space: &Arc<ColorSpace>,
    components: &[f64],
    way: Way,
    kept: bool,
) -> Result<Option<Edit>, String> {
    let ColorSpace::Pattern { base: Some(base) } = space.as_ref() else {
        return Ok(None);
    };
    if !matches!(name, b"scn" | b"SCN") || components.is_empty() {
        return Ok(None);
    }
    let Some(pattern) = operand else {
        return Ok(None);
    };
    if colors.kind(base) != Kind::Translate {
        return Ok(None);
    }
    let base = Arc::new(base.as_ref().clone());
    let plates = colors.plates_operand(&base, components, way, kept)?;
    let op = String::from_utf8_lossy(name);
    Ok(Some(Edit::Replace(
        format!(
            "{} {} {op}",
            numbers::values(colors.target.model, &plates),
            name_token(pattern)
        )
        .into_bytes(),
    )))
}

/// A PDF name as a token (§7.3.5): bytes outside 0x21–0x7E, delimiters and `#` — `#xx`.
/// Device colour space name of an inline `/CS`, full or abbreviated (§8.9.7, Table 92).
pub(crate) fn inline_device(name: &[u8]) -> bool {
    matches!(
        name,
        b"G" | b"RGB" | b"CMYK" | b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK"
    )
}

/// Direct entries of one category of a resource dictionary, read once per pass: the place
/// each is edited at and its value. `scanned`: entries of the category; `nodes`: summed
/// size of the direct values, the bound of comparing a painted value with each of them.
///
#[derive(Default)]
struct DirectEntries {
    entries: Vec<(ShadingAt, Value)>,
    scanned: u64,
    nodes: u64,
}

fn read_direct(resources: &Resources<'_>, dict: ResDict, pattern: bool) -> DirectEntries {
    let (category, key): (Category, &[u8]) = if pattern {
        (Category::Pattern, b"Pattern")
    } else {
        (Category::Shading, b"Shading")
    };
    let Ok(read) = resources.entries(category) else {
        return DirectEntries::default();
    };
    let indirect = matches!(resources.dict().get(key), Some(Object::Ref(_)));
    let scanned = read.value.len() as u64;
    let mut nodes = 0u64;
    let entries = read
        .value
        .into_iter()
        .filter(|(_, entry)| entry.id().is_none())
        .map(|(name, entry)| {
            nodes = nodes.saturating_add(entry.object().map_or(1, size));
            let dict = if indirect {
                EntryDict::Sub(entry.holder())
            } else {
                EntryDict::Res(dict)
            };
            (
                ShadingAt::Entry {
                    dict,
                    pattern,
                    name,
                },
                entry,
            )
        })
        .collect();
    DirectEntries {
        entries,
        scanned,
        nodes,
    }
}

/// Size of a value in compare steps: one per value, and one per 8 bytes of a string, name
/// or key.
pub(crate) fn size(object: &Object) -> u64 {
    let bytes = |len: usize| (len / 8) as u64;
    let mut left = vec![object];
    let mut total = 0u64;
    while let Some(object) = left.pop() {
        total = total.saturating_add(1);
        match object {
            Object::Array(items) => left.extend(items),
            Object::Dict(dict) => {
                for (key, value) in dict.iter() {
                    total = total.saturating_add(bytes(key.as_bytes().len()));
                    left.push(value);
                }
            }
            Object::Str(text) => total = total.saturating_add(bytes(text.len())),
            Object::Name(name) => total = total.saturating_add(bytes(name.as_bytes().len())),
            _ => {}
        }
    }
    total
}

/// Image XObject filtered with `JPXDecode` (§8.9.5: the only image besides a stencil that
/// may lack `/ColorSpace`).
fn jpx(image: &ifpdf_content::Image) -> bool {
    matches!(image.dict, Src::Value(_))
        && image.filters.iter().any(|f| f.as_bytes() == b"JPXDecode")
}

pub(crate) fn name_token(name: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("/");
    for &b in name {
        if (0x21..=0x7e).contains(&b) && !b"()<>[]{}/%#".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "#{b:02X}");
        }
    }
    out
}

/// The paint colour holds a zero tint after the write (§8.6.7, T5).
pub(crate) fn zero_tone(edit: &Option<Edit>, components: &[f64], kind: Kind) -> bool {
    match kind {
        Kind::Identity => components.contains(&0.0),
        Kind::Translate => match edit {
            Some(Edit::Replace(bytes)) | Some(Edit::Insert(bytes)) => {
                let text = String::from_utf8_lossy(bytes);
                text.split_ascii_whitespace().any(|t| t == "0")
            }
            None => false,
        },
        // `gray: KOnly`: DeviceGray is not DeviceCMYK, `OPM` does not apply (§8.6.7).
        Kind::GrayDevice => false,
        _ => false,
    }
}

/// Per channel (fill, stroke): the last colour operator and whether the running stream starts with
/// its colour (a pattern cell and an appearance do not), the `cs`/`CS` in force.
type Last = [Option<(Span, bool)>; 2];
type Set = [Option<SetKey>; 2];

/// Receiver of the pass.
pub(crate) struct Pass<'c, 'd> {
    pub colors: &'c mut Colors<'d>,
    pub out: Collected,
    pub page: usize,
    pub work_limit: u64,
    /// The limit on [`Collected::stored`] (`Limits::memory`) — during the pass, not after it.
    ///
    pub memory_limit: usize,
    /// The pass was stopped by the memory limit (otherwise — by the work limit).
    pub memory_out: bool,
    frames: Vec<Frame>,
    /// The effective group of the frame (parallel to `frames`): the group of the page or of an
    /// isolated form with a space outside the masks.
    groups: Vec<Option<Grp>>,
    /// Per scope, the effective group of soft-mask frames: `Some(the
    /// group space is the target's own)`; `None` inherits (ruling 5 of 2026-12-07, replaced).
    kept: Vec<Option<bool>>,
    /// The page group: an annotation appearance is drawn in its space (Table 145).
    page_group: Option<Grp>,
    /// The render composes the page (`run.rs`, `composed`): only then it honours the page
    /// group. `true` wherever [`Pass::kept_non_cmyk`] does not ask.
    pub composed: bool,
    /// `/Default*` of the resources of the frame's content (for a form without its own — those of
    /// the caller; parallel to `frames`) and of the page.
    res: Vec<Option<ResDefaults>>,
    page_res: Option<ResDefaults>,
    /// The resource dictionary of each frame (parallel to `frames`), for a DeviceN name: its own,
    /// else that of the page (7.8.3); and of the page.
    dicts: Vec<Option<ResDict>>,
    page_dict: Option<ResDict>,
    /// A soft mask group inherits the colour of the caller at the moment of `gs` (the state of the
    /// mask is the state of the caller): (fill, stroke) are still inherited — by `q` and frames;
    /// `inherit_marks` — the start of the frame in `inherit`.
    inherit: Vec<(bool, bool)>,
    inherit_marks: Vec<usize>,
    /// Per frame (parallel to `frames`): the innermost soft mask is `/S /Alpha`, which ignores the
    /// colours of its objects (ISO 32000-2, 11.6.5.1).
    alpha: Vec<bool>,
    /// Per frame (parallel to `frames`): the unit that called it (`here` at the call) and whether
    /// it takes the caller's colour (a form or a glyph): the kept frame's inherited colour.
    callers: Vec<(Unit, bool)>,
    /// Lookup of the space before `cs`/`CS`: the name, the entry, the value (a reference is
    /// dereferenced) and the number, if the entry is a reference.
    pending_cs: Option<PendingCs>,
    /// Direct `/Pattern` (`true`) and `/Shading` entries of the resource dictionaries whose
    /// direct shadings were painted, read once.
    direct: BTreeMap<(ResDict, bool), Arc<DirectEntries>>,
    /// Objects of the colour spaces the region looks up or paints with ([`space_objects`]).
    held_spaces: BTreeSet<ObjId>,
    /// The name of the `/ColorSpace` entry that the inks step replaces, before `cs`/`CS` — in any
    /// frame except an uncoloured one.
    pending_inks: Option<(Vec<u8>, Option<Arc<ifpdf_inks::DefinitionKey>>)>,
    /// Lookup of an `XObject` before `Do`: the form and whether it was entered.
    pending_form: Option<(ObjId, bool)>,
    /// The image that the last lookup of an `XObject` found.
    pending_image: Option<ObjId>,
    /// The signature of the page's `/Default*`.
    pub signature: usize,
    /// The place of an image read without a paint ([`Pass::unpainted`]).
    unpainted: Option<String>,
    /// The form after the `Do` event: the event comes before entering the form, so 'not entered' is
    /// only when the next event is not entry into it (a `/BBox` of no width or height, a cycle, a limit).
    after_do: Option<Hidden>,
    /// The DeviceN wrapper of the current painting: before, after, the dictionary of
    /// names.
    wrap: Option<(Pos, Pos, Option<ResDict>)>,
    /// Per frame (parallel to `frames`): the path under construction.
    paths: Vec<OpenPath>,
    /// The painting is that of a path.
    path_paint: bool,
    /// The last colour operator of a channel (fill, stroke) — the candidate for editing the
    /// setting; the stack — by `q`/`Q` and frames.
    last: Last,
    /// The `cs`/`CS` in force per channel, through a resource name of the region.
    set: Set,
    last_stack: Vec<(Last, Set, Lost)>,
    /// The patterns and the font that the state should hold and does not.
    lost: Lost,
    /// A pattern, or a font (`true`), looked up by an operator whose event did not come yet: the
    /// event of another one says that the interpreter skipped it.
    pending_lost: Option<(bool, Rc<ValueAt>)>,
    /// The font that the graphics state of the last lookup sets.
    state_font: Option<ObjId>,
    /// The tiling patterns of the last painting, the fill and the stroke.
    cells: [Option<ObjId>; 2],
    last_marks: Vec<usize>,
    pub stopped: bool,
    /// The form nesting limit (`Limits::depth`, as in the lexical walk).
    pub depth_limit: usize,
    /// Regions on the stack: whether it is a form (form nesting — their number).
    forms: Vec<bool>,
    /// The unit of the current operator's stream.
    here: Unit,
    /// The page is left as written: its content runs in [`Frame::Unconverted`].
    page_kept: bool,
}

impl<'c, 'd> Pass<'c, 'd> {
    pub(crate) fn new(colors: &'c mut Colors<'d>, work_limit: u64, memory_limit: usize) -> Self {
        colors.left = work_limit;
        Pass {
            colors,
            out: Collected::default(),
            page: 0,
            depth_limit: usize::MAX,
            forms: Vec::new(),
            work_limit,
            memory_limit,
            memory_out: false,
            frames: Vec::new(),
            groups: Vec::new(),
            kept: Vec::new(),
            page_group: None,
            composed: true,
            res: Vec::new(),
            page_res: None,
            dicts: Vec::new(),
            page_dict: None,
            inherit: Vec::new(),
            inherit_marks: Vec::new(),
            alpha: Vec::new(),
            callers: Vec::new(),
            pending_cs: None,
            direct: BTreeMap::new(),
            held_spaces: BTreeSet::new(),
            pending_inks: None,
            pending_form: None,
            pending_image: None,
            signature: 0,
            unpainted: None,
            after_do: None,
            wrap: None,
            paths: Vec::new(),
            path_paint: false,
            last: [None, None],
            set: [None, None],
            last_stack: Vec::new(),
            lost: Lost::default(),
            pending_lost: None,
            state_font: None,
            cells: [None, None],
            last_marks: Vec::new(),
            stopped: false,
            here: Unit::None,
            page_kept: false,
        }
    }

    /// A new page; `kept`: the page is left as written.
    pub(crate) fn start(&mut self, page: usize, kept: bool) {
        self.settle();
        self.page = page;
        self.page_kept = kept;
        self.here = Unit::Page(page);
        self.frames.clear();
        self.paths.clear();
        self.alpha.clear();
        self.groups.clear();
        self.kept.clear();
        self.page_group = None;
        self.composed = true;
        self.res.clear();
        self.page_res = None;
        self.dicts.clear();
        self.page_dict = None;
        self.pending_cs = None;
        self.pending_inks = None;
        self.pending_form = None;
        self.pending_image = None;
        self.last = [None, None];
        self.set = [None, None];
        self.last_stack.clear();
        self.lost = Lost::default();
        self.pending_lost = None;
        self.cells = [None, None];
        self.last_marks.clear();
    }

    /// Settings of both channels — by wrappers only (`Do` of a form, Type 3 text).
    fn block_last(&mut self) {
        let last = self.last;
        for (span, _) in last.into_iter().flatten() {
            let stored = &mut self.out.stored;
            self.out.dn_blocked.keep(SetKey(span), stored);
        }
    }

    /// The `cs` or `CS` in force of the fill or the stroke.
    fn set_of(&mut self, fill: bool) -> &mut Option<SetKey> {
        let [fill_set, stroke_set] = &mut self.set;
        if fill { fill_set } else { stroke_set }
    }

    /// The order of colour operators for editing the setting. Returns the setting before an
    /// `sc`, `scn`, `SC`, `SCN` in its space.
    fn track_last(&mut self, op: &Operator<'_>) -> Option<SetKey> {
        let mut before = None;
        match op.name {
            b"q" => self
                .last_stack
                .push((self.last, self.set, self.lost.clone())),
            b"Q" => {
                let mark = self.last_marks.last().copied().unwrap_or(0);
                if self.last_stack.len() > mark
                    && let Some(last) = self.last_stack.pop()
                {
                    (self.last, self.set, self.lost) = last;
                }
            }
            b"sc" | b"scn" | b"SC" | b"SCN" | b"cs" | b"CS" | b"k" | b"K" | b"g" | b"G" | b"rg"
            | b"RG" => {
                let fill = matches!(op.name, b"rg" | b"g" | b"k" | b"cs" | b"sc" | b"scn");
                let [fill_last, stroke_last] = &mut self.last;
                let last = if fill { fill_last } else { stroke_last };
                if takes_space(op.name)
                    && let Some((prev, same)) = *last
                {
                    self.out.dn_blocked.keep(SetKey(prev), &mut self.out.stored);
                    before = same.then_some(SetKey(prev));
                }
                *last = Some((op.span, true));
                if !matches!(op.name, b"sc" | b"scn" | b"SC" | b"SCN") {
                    *self.set_of(fill) = None;
                }
            }
            _ => {}
        }
        before
    }

    /// The resource dictionary in force in `scope`, own or that of the page, as the interpreter
    /// takes it.
    fn scope_dict(&self, scope: &Scope<'_>) -> Option<ResDict> {
        let holder = match scope {
            Scope::Page { .. } => None,
            Scope::Form { form, .. } => Some(*form),
            Scope::Pattern { pattern, .. } => Some(*pattern),
            Scope::Glyph { font, .. } => Some(*font),
            Scope::SoftMask { mask, .. } => Some(&mask.group),
            Scope::Annotation { annotation, .. } => annotation.appearance.as_ref(),
        };
        let own = holder.and_then(|holder| {
            ifpdf_model::Resources::of(self.colors.doc, holder)
                .ok()
                .and_then(|read| read.value)
        });
        match own {
            Some(own) => self.colors.places.of(&own),
            None => self.page_dict,
        }
    }

    /// Whether a colour with a zero tone is written in DeviceN (T5 at `Visible`).
    fn visible(&self) -> bool {
        self.colors.target.model == Model::Cmyk
            && self.colors.target.overprint == crate::plan::Overprint::Visible
    }

    /// The stream or the Type 3 font whose resource dictionary is in force in `scope`; `kept`: it
    /// stays as written.
    fn note_scope(&mut self, scope: &Scope<'_>, kept: bool) {
        let id = match scope {
            Scope::Form { form, .. } => form.id(),
            Scope::Pattern { pattern, .. } => pattern.id(),
            Scope::SoftMask { mask, .. } => mask.group.id(),
            Scope::Glyph { font, .. } => {
                let Some(id) = font.id() else {
                    let all = self.out.direct_fonts.entry(font.holder()).or_insert(kept);
                    *all &= kept;
                    return;
                };
                self.out
                    .scopes
                    .keep((id, true, kept, self.signature), &mut self.out.stored);
                return;
            }
            Scope::Page { .. } | Scope::Annotation { .. } => return,
        };
        if let Some(id) = id {
            self.out
                .scopes
                .keep((id, false, kept, self.signature), &mut self.out.stored);
        }
    }

    /// An image XObject that the pass did not get, by the rules of a painted one: the intent
    /// of `drawn` holds without its own `/Intent`.
    pub(crate) fn unpainted(&mut self, image: &ifpdf_content::Image, drawn: &Drawn, place: String) {
        self.unpainted = Some(place);
        match &image.space {
            Some(space) => {
                let kind = self.colors.kind(space);
                self.note_image(image, space, kind, Painted::Drawn(drawn), None);
            }
            None if !image.masks.stencil && jpx(image) => {
                self.note_jpx(image, Painted::Drawn(drawn), None);
            }
            None => {}
        }
        self.unpainted = None;
    }

    fn image_place(&self, at: Option<&Span>) -> String {
        match (at, &self.unpainted) {
            (Some(at), _) => place_of(at),
            (None, Some(place)) => place.clone(),
            (None, None) => format!("page {}", self.page),
        }
    }

    /// The form of the last `Do` without entering it — was not executed (T9: the lexical path with
    /// the intent of the call). Page resources for the `/Default*` rule of groups; after
    /// [`Pass::start`].
    pub(crate) fn page_resources(&mut self, resources: &Resources<'_>) {
        self.page_res = defaults_of(resources, &self.colors.places);
        self.page_dict = self.colors.places.of(resources);
    }

    pub(crate) fn settle(&mut self) {
        if let Some(hidden) = self.after_do.take() {
            self.out.hidden.keep(hidden, &mut self.out.stored);
        }
    }

    pub(crate) fn frame(&self) -> Frame {
        match self.frames.last() {
            // Pushed only where it holds (`enter`): it takes the place of the mask too.
            Some(Frame::Unconverted) => Frame::Unconverted,
            _ if self.frames.contains(&Frame::Mask) => Frame::Mask,
            last => last.copied().unwrap_or(Frame::Plain),
        }
    }

    /// The unit of a place in this page's content; `None`: the current operator's stream.
    fn unit_at(&self, at: Option<&Span>) -> Unit {
        at.map_or_else(|| self.here.clone(), |span| Unit::at(span, self.page))
    }

    /// A kept image reads its Device space through the caller's `/Default*` entry of its family
    /// (8.6.5.6): the entry is kept as a mask keeps it (`incomplete`), not removed.
    fn kept_defaults(&mut self, image: &Value) {
        let slot = match image
            .dict()
            .and_then(|d| d.get(b"ColorSpace"))
            .and_then(Object::as_name)
        {
            Some(b"DeviceGray") => 0,
            Some(b"DeviceRGB") => 1,
            Some(b"DeviceCMYK") => 2,
            _ => return,
        };
        let top = self
            .res
            .last()
            .cloned()
            .unwrap_or_else(|| self.page_res.clone());
        let Some(res) = top else {
            return;
        };
        let (dict, found) = res.as_ref();
        if let (Some(Some(value)), Some(name)) = (found.get(slot), DEFAULT_NAMES.get(slot)) {
            let usage = self
                .out
                .defaults
                .entry((*dict, Name::new(*name)))
                .or_default();
            usage.value.get_or_insert_with(|| value.clone());
            usage.incomplete = true;
        }
    }

    /// A kept image refuses nothing in the pass: the masks' bookkeeping keeps its bytes.
    fn kept_image(&mut self, id: Option<ObjId>) -> bool {
        match id {
            Some(id) if self.out.unconverted.object(id) => {
                self.keep_image(id);
                true
            }
            _ => false,
        }
    }

    /// An operator in a mask or the kept frame: `q`/`Q` and its own colour setting remove
    /// inheritance.
    fn mask_operator(&mut self, op: &Operator<'_>) {
        let mark = self.inherit_marks.last().copied().unwrap_or(0);
        match op.name {
            b"q" => {
                if let Some(top) = self.inherit.last().copied() {
                    self.inherit.push(top);
                }
            }
            b"Q" => {
                if self.inherit.len() > mark + 1 {
                    self.inherit.pop();
                }
            }
            b"cs" | b"g" | b"rg" | b"k" => {
                if let Some(top) = self.inherit.last_mut() {
                    top.0 = false;
                }
            }
            b"CS" | b"G" | b"RG" | b"K" => {
                if let Some(top) = self.inherit.last_mut() {
                    top.1 = false;
                }
            }
            _ => {}
        }
    }

    /// Painting in a mask with a colour inherited from the caller, in a space that the
    /// conversion rewrites: the mask content stays as it was (T6), while the space of the caller
    /// becomes `/DeviceCMYK` — shared with the mask, `transform.not_ready`.
    ///
    /// Image in a translatable space `space` (decision 1, step 1.1): its context goes into
    /// [`Collected::images`], the space object of an Indexed, Separation or DeviceN image into the
    /// sets of composite spaces. Inline images wait for step 1.2, `/Matte` and colour keys of converted images for
    /// step 1.3.
    fn note_image(
        &mut self,
        image: &ifpdf_content::Image,
        space: &Arc<ColorSpace>,
        kind: Kind,
        painted: Painted<'_, '_>,
        at: Option<&Span>,
    ) {
        let place = self.image_place(at);
        // T1, T6: the unit is the image; a direct one: the stream that draws it.
        let image_id = match &image.dict {
            Src::Value(value) => value.id(),
            Src::Inline(_) => None,
        };
        let image_unit = image_id.map_or_else(|| self.unit_at(at), Unit::Object);
        if let (Src::Value(value), Some(id)) = (&image.dict, image_id)
            && self.out.unconverted.object(id)
        {
            self.kept_defaults(value);
        }
        if let Src::Value(value) = &image.dict
            && let Some(parent) = value.id()
            && let Some(mask) = value
                .dict()
                .and_then(|d| end_of(self.colors.doc, d.get(b"SMask")?))
            && self
                .colors
                .doc
                .value(mask)
                .ok()
                .flatten()
                .as_ref()
                .and_then(Value::dict)
                .and_then(|d| found_at(self.colors.doc, d.get(b"Matte")?, |_| Some(())))
                .is_some()
        {
            let converted = kind == Kind::Translate;
            self.out
                .matte
                .entry(mask)
                .or_default()
                .insert((parent, converted));
        }
        match kind {
            Kind::No => return,
            Kind::Later(name) => {
                if !self.kept_image(image_id) {
                    self.out
                        .refuse(crate::code::NOT_READY, name, place, image_unit);
                }
                return;
            }
            Kind::Translate | Kind::Identity | Kind::Object | Kind::GrayDevice => {}
        }
        if self.colors.target.blend == Some(crate::Blend::Keep)
            && self.chain() == Some(false)
            && !self.colors.keeps_numbers(space)
        {
            self.out.refuse(
                crate::code::GROUP_SPACE,
                "Keep: CIE group /CS ≠ destination",
                place,
                Unit::None,
            );
            return;
        }
        // D2-B on images and shadings: a CMYK source through the black-preserving link
        // inside a kept non-CMYK group.
        if self.kept_lcms(space) {
            if !self.kept_image(image_id) {
                self.out
                    .refuse(crate::code::NOT_READY, KEPT_GROUP_LCMS, place, image_unit);
            }
            return;
        }
        let Src::Value(value) = &image.dict else {
            if let Painted::State(state) = painted {
                self.note_inline(image, space, kind, state, at, place);
            }
            return;
        };
        let Some(id) = value.id() else {
            self.out.refuse(
                crate::code::NOT_READY,
                "direct image stream",
                place,
                self.unit_at(at),
            );
            return;
        };
        let dict = value.dict();
        let own = dict
            .and_then(|d| d.get(b"Intent"))
            .and_then(Object::as_name)
            .map(Name::new);
        let (intent, bpc) = painted.way();
        let way = self.colors.way(own.as_ref().unwrap_or(intent), bpc);
        // Read as the renderer reads it; an unreadable value may be an opacity.
        if kind == Kind::Translate && ifpdf_image::smask::in_data(self.colors.doc, image) != Ok(0) {
            if !self.kept_image(Some(id)) {
                self.out.refuse(
                    crate::code::NOT_READY,
                    "JPX with SMaskInData",
                    place,
                    Unit::Object(id),
                );
            }
            return;
        }
        if kind == Kind::Object {
            self.note_object(space, way, true, place.clone(), None);
        }
        if !self.out.images.contains_key(&id) {
            self.region_holder(&Object::Ref(id));
        }
        let mut compared = Compared::new(self.out.work, self.work_limit);
        let stored = &mut self.out.stored;
        let used = self.out.images.entry(id).or_insert_with(|| ImageUse {
            contexts: Vec::new(),
            places: BTreeSet::new(),
        });
        let contexts = used.contexts.iter().map(|used| {
            let fits = used.way == way && used.kind == kind;
            fits.then_some(&*used.space)
        });
        let seen = compared.find(contexts, space).is_some();
        self.out.work = compared.work;
        if compared.past() {
            self.stopped = true;
            return;
        }
        if !seen {
            let context = ImageContext {
                way,
                kind,
                space: space.clone(),
                image: image.clone(),
            };
            used.contexts.keep_bare(context, stored);
        }
        used.places.keep(place, stored);
    }

    /// `units` of work; `false` past the limit: the pass stops (`pdf.limit`).
    pub(crate) fn spend(&mut self, units: u64) -> bool {
        self.out.work = self.out.work.saturating_add(units);
        if self.out.work > self.work_limit {
            self.stopped = true;
            return false;
        }
        true
    }

    /// Places a shading edit goes to: the shading's own number, else the pattern object
    /// whose `/Shading` it is directly, else the direct resource entry holding the pattern
    /// (`pattern`) or, painted by `sh`, the shading in `resources`. Empty: a direct value
    /// found in no entry (`transform.not_ready` «direct shading»).
    fn shading_targets(
        &mut self,
        shading: &Value,
        pattern: Option<&PatternRef<'_>>,
        resources: &Resources<'_>,
    ) -> Vec<(ShadingAt, Option<Value>)> {
        // `Value::key` does not follow a reference: a pattern's `/Shading 7 0 R` is the
        // shading object 7, not a shading written in the pattern.
        if let Some(Object::Ref(id)) = shading.object() {
            return vec![(ShadingAt::Object(*id), None)];
        }
        if let Some(id) = shading.id() {
            return vec![(ShadingAt::Object(id), None)];
        }
        match pattern {
            Some(pattern) => match pattern.id {
                Some(id) => vec![(ShadingAt::Pattern(id), None)],
                None => self.direct_entries(&pattern.resources, true, &pattern.pattern),
            },
            None => self.direct_entries(resources, false, shading),
        }
    }

    /// Direct entries of the category in `resources` holding `value`. A paint names no
    /// resource, so an entry is matched by its holder object and content; equal entries of
    /// one dictionary are edited alike. The entries of a dictionary are read once per pass;
    /// the read and every compare with them count against the work limit.
    ///
    fn direct_entries(
        &mut self,
        resources: &Resources<'_>,
        pattern: bool,
        value: &Value,
    ) -> Vec<(ShadingAt, Option<Value>)> {
        let (Some(dict), Some(object)) = (self.colors.places.of(resources), value.object()) else {
            return Vec::new();
        };
        let read = match self.direct.get(&(dict, pattern)) {
            Some(read) => read.clone(),
            None => {
                let read = Arc::new(read_direct(resources, dict, pattern));
                self.spend(read.scanned.saturating_add(read.nodes));
                self.direct.insert((dict, pattern), read.clone());
                read
            }
        };
        if !self.spend((read.entries.len() as u64).saturating_add(read.nodes)) {
            return Vec::new();
        }
        read.entries
            .iter()
            .filter(|(_, entry)| entry.holder() == value.holder() && entry.object() == Some(object))
            .map(|(at, entry)| (at.clone(), Some(entry.clone())))
            .collect()
    }

    /// A pass over `out` for one stream or image that nothing calls: it counts on from there.
    pub(crate) fn over(
        colors: &'c mut Colors<'d>,
        out: &mut Collected,
        work_limit: u64,
        memory_limit: usize,
    ) -> Self {
        let mut pass = Pass::new(colors, work_limit, memory_limit);
        pass.out = std::mem::take(out);
        pass
    }

    /// An operator of a run with a list: the state of the frame, no note of a use.
    pub(crate) fn follow(&mut self, op: &Operator<'_>) -> Flow {
        if op.name == b"d1"
            && self.frame() == Frame::Plain
            && let Some(top) = self.frames.last_mut()
        {
            *top = Frame::Uncolored;
        }
        self.tick()
    }

    /// The same for a paint.
    pub(crate) fn follow_paint(&mut self) -> Flow {
        self.tick()
    }

    /// What a pass of [`Pass::over`] has collected.
    pub(crate) fn collected(&mut self) -> Collected {
        std::mem::take(&mut self.out)
    }

    /// What follows is of the stream `id`, which no paint of the pass reaches.
    pub(crate) fn within(&mut self, id: ObjId) {
        self.here = Unit::Stream(id);
    }

    /// Shadings a paint draws: `sh`, and type 2 patterns of the colours a path or text uses.
    fn shadings_of(&mut self, paint: &Paint<'_>) -> Vec<(ShadingAt, Option<Value>)> {
        let state = paint.state;
        let (fill, stroke) = match &paint.kind {
            PaintKind::Shading { shading, .. } => {
                return self.shading_targets(shading, None, paint.resources);
            }
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            PaintKind::Text { .. } => (true, true),
            PaintKind::Image(_) => return Vec::new(),
        };
        let mut found = Vec::new();
        for (used, color) in [(fill, &state.fill), (stroke, &state.stroke)] {
            if used
                && let Some(pattern) = color.pattern.as_ref()
                && pattern.shading.is_some()
                && let Some(shading) = pattern.pattern.key(b"Shading")
            {
                found.extend(self.shading_targets(&shading, Some(pattern), paint.resources));
            }
        }
        found
    }

    /// What of the group in force decides in [`Pass::refused_here`]: a space of one kind has one
    /// answer under it.
    pub(crate) fn group_state(&self) -> (bool, bool) {
        (self.chain() == Some(false), self.kept_non_cmyk())
    }

    /// Why an image or a shading in `space` of the kind `kind` cannot be converted in the group in
    /// force; `None`: it can.
    pub(crate) fn refused_here(
        &mut self,
        kind: Kind,
        space: &ColorSpace,
    ) -> Option<(&'static str, &'static str)> {
        if let Kind::Later(name) = kind {
            return Some((crate::code::NOT_READY, name));
        }
        if self.colors.target.blend == Some(crate::Blend::Keep)
            && self.chain() == Some(false)
            && !self.colors.keeps_numbers(space)
        {
            let text = "Keep: CIE group /CS ≠ destination";
            return Some((crate::code::GROUP_SPACE, text));
        }
        // D2-B on images and shadings: a CMYK source through the black-preserving link
        // inside a kept non-CMYK group.
        self.kept_lcms(space)
            .then_some((crate::code::NOT_READY, KEPT_GROUP_LCMS))
    }

    /// Shading in a translatable space, painted by `sh` or as a type 2 pattern: its context goes into
    /// [`Collected::shadings`], the space object of a Separation, DeviceN or Indexed shading into the
    /// sets of composite spaces. A direct value found in no resource entry (`targets` empty):
    /// `transform.not_ready`.
    pub(crate) fn note_shading(
        &mut self,
        targets: Vec<(ShadingAt, Option<Value>)>,
        shading_type: i64,
        space: &Arc<ColorSpace>,
        way: Way,
        at: Option<&Span>,
    ) {
        let kind = self.colors.kind(space);
        let place = at.map_or_else(|| format!("page {}", self.page), place_of);
        // T1, T17: the unit is the shading; a direct one in no entry: the stream that paints it.
        let unit = targets
            .first()
            .map_or_else(|| self.unit_at(at), |(at, _)| shading_unit(at));
        if self.out.unconverted.has(&unit) {
            for (at, value) in targets {
                self.keep_shading(at, value);
            }
            return;
        }
        if kind == Kind::No {
            return;
        }
        if let Some((code, text)) = self.refused_here(kind, space) {
            self.out.refuse(code, text, place, unit);
            return;
        }
        if targets.is_empty() {
            // No entry to rewrite: a space that paints as before stays as in the file.
            if self.colors.keeps_numbers(space) {
                return;
            }
            self.out.refuse(
                crate::code::NOT_READY,
                "direct shading",
                place,
                self.unit_at(at),
            );
            return;
        }
        if kind == Kind::Object {
            self.note_object(space, way, true, place.clone(), None);
        }
        for (at, entry) in targets {
            if !self.out.shadings.contains_key(&at)
                && let Some(holder) = shading_holder(&at, entry.as_ref())
            {
                self.region_holder(&holder);
            }
            let mut compared = Compared::new(self.out.work, self.work_limit);
            let stored = &mut self.out.stored;
            let used = self.out.shadings.entry(at).or_insert_with(|| ShadingUse {
                contexts: Vec::new(),
                places: BTreeSet::new(),
                entry,
                shading_type,
            });
            let contexts = used.contexts.iter();
            let contexts = contexts.map(|(w, k, s)| (*w == way && *k == kind).then_some(&**s));
            let seen = compared.find(contexts, space).is_some();
            self.out.work = compared.work;
            if compared.past() {
                self.stopped = true;
                return;
            }
            if !seen {
                used.contexts.keep_bare((way, kind, space.clone()), stored);
            }
            used.places.keep(place.clone(), stored);
        }
    }

    /// JPX image without `/ColorSpace` (decision 1): the space is that of the codestream
    /// ([`Colors::jpx_own`]), then as any image in that space, but where a kind rewrites the
    /// object of the space the samples are converted: the file names none. So are those of sYCC:
    /// beside a written `/ColorSpace` a reader ignores the `colr` box (Table 87) and would take
    /// Y, Cb and Cr for RGB. No space at all: refused as unreadable. A limit while opening the
    /// codestream stops the pass (`pdf.limit`).
    fn note_jpx(
        &mut self,
        image: &ifpdf_content::Image,
        painted: Painted<'_, '_>,
        at: Option<&Span>,
    ) {
        let id = match &image.dict {
            Src::Value(value) => value.id(),
            Src::Inline(_) => None,
        };
        let own = match id.and_then(|id| self.colors.jpx.get(&id)) {
            Some(known) => known.clone(),
            None => {
                let Some(own) = self.open_jpx(image) else {
                    self.memory_out = true;
                    self.stopped = true;
                    return;
                };
                if let Some(id) = id {
                    self.colors.jpx.insert(id, own.clone());
                }
                own
            }
        };
        let (space, sycc) = match own {
            JpxOwn::Unreadable => {
                if !self.kept_image(id) {
                    let place = self.image_place(at);
                    self.out.refuse(
                        crate::code::NOT_READY,
                        "image data unreadable",
                        place,
                        id.map_or_else(|| self.unit_at(at), Unit::Object),
                    );
                }
                return;
            }
            JpxOwn::Device(family) => {
                let (default, own) = match family {
                    JpxFamily::Cmyk => (&image.default_cmyk, ColorSpace::DeviceCMYK),
                    JpxFamily::Rgb => (&image.default_rgb, ColorSpace::DeviceRGB),
                    JpxFamily::Gray => (&image.gray_default_space, ColorSpace::DeviceGray),
                };
                (default.clone().unwrap_or_else(|| Arc::new(own)), false)
            }
            JpxOwn::Space { space, harm, sycc } => {
                // At each draw: a round and a try begin without the damage.
                if let Some(text) = harm {
                    let place = match id {
                        Some(id) => format!("obj {} {}", id.num, id.r#gen),
                        None => self.image_place(at),
                    };
                    self.colors.damaged.entry(text).or_default().insert(place);
                }
                (space, sycc)
            }
        };
        let mut kind = self.colors.kind(&space);
        if kind == Kind::Object || sycc {
            kind = Kind::Translate;
        }
        self.note_image(image, &space, kind, painted, at);
    }

    /// The colours of the codestream of the JPX `image`; `None`: past the memory.
    fn open_jpx(&mut self, image: &ifpdf_content::Image) -> Option<JpxOwn> {
        let limit = u64::try_from(self.memory_limit).unwrap_or(u64::MAX);
        let limits = ifpdf_image::Limits {
            image_bytes: limit,
            codec_memory: limit,
        };
        let mut work = Work::new(self.memory_limit);
        // The kinds the render skips keep their former error here (`undrawn`).
        let opened = ifpdf_image::open(self.colors.doc, image, None, &limits, &mut work)
            .map_err(ifpdf_image::Error::undrawn);
        let read = self.memory_limit.saturating_sub(work.left());
        self.colors.count_read(read);
        let (own, n) = match opened {
            Ok(opened) => {
                let layout = opened.layout();
                match &layout.jpx {
                    Some(own) => (own.clone(), layout.components),
                    None => return Some(JpxOwn::Unreadable),
                }
            }
            Err(ifpdf_image::Error::Limit { .. }) => return None,
            Err(_) => return Some(JpxOwn::Unreadable),
        };
        // A profile that is new counts against the memory before it is kept.
        let (held, room) = (self.colors.held_bytes, (self.out.stored, self.memory_limit));
        let own = self.colors.jpx_own(&own, n, room)?;
        self.charge(self.colors.held_bytes - held);
        Some(own)
    }

    /// Inline image (step 1.2): a resource-name `/CS` follows the resource: its entry joins the
    /// resource or space-object sets as a `cs` operand would. Every call goes into
    /// [`Collected::inline_images`], so calls with different results meet at the span. A colour key
    /// on converted data: `transform.color_key`.
    fn note_inline(
        &mut self,
        image: &ifpdf_content::Image,
        space: &Arc<ColorSpace>,
        kind: Kind,
        state: &GState<'_>,
        at: Option<&Span>,
        place: String,
    ) {
        let Src::Inline(Object::Dict(dict)) = &image.dict else {
            return;
        };
        let Some(span) = at.copied() else {
            self.out.refuse(
                crate::code::NOT_READY,
                "inline image without span",
                place,
                self.unit_at(at),
            );
            return;
        };
        let own = dict.get(b"Intent").and_then(Object::as_name).map(Name::new);
        let way = self.colors.way(
            own.as_ref().unwrap_or(&state.intent),
            bpc_key(state.black_point),
        );
        if kind == Kind::Translate && image.masks.color_key {
            self.out.refuse(
                crate::code::COLOR_KEY,
                "inline image with color key",
                place,
                self.unit_at(at),
            );
            return;
        }
        let cs = dict.get(b"CS").or_else(|| dict.get(b"ColorSpace"));
        let resource = match cs {
            Some(Object::Name(name)) => !inline_device(name.as_bytes()),
            _ => false,
        };
        if resource {
            let pending = self.pending_cs.take();
            let named = cs.and_then(Object::as_name);
            let Some((_, entry, (value, _), id)) =
                pending.filter(|(name, ..)| Some(name.as_slice()) == named)
            else {
                // No entry to rewrite: a space that paints as before stays as in the file.
                if self.colors.keeps_numbers(space) {
                    return;
                }
                self.out.refuse(
                    crate::code::NOT_READY,
                    "inline image color space resource not found",
                    place,
                    self.unit_at(at),
                );
                return;
            };
            match kind {
                Kind::Translate | Kind::Identity => {
                    self.out.resources.insert(entry, value);
                }
                // `gray: KOnly`: the entry is written `/DeviceGray` (decision 2); one that
                // is already `/DeviceGray` stays.
                Kind::GrayDevice => {
                    if !is_device_gray(&value) {
                        self.out.gray_entries.insert(entry.clone());
                        self.out.resources.insert(entry, value);
                    }
                }
                Kind::Object => {
                    self.out
                        .spaces
                        .entry(entry)
                        .or_insert_with(|| (id, value, space.clone()));
                }
                Kind::No | Kind::Later(_) => {}
            }
        }
        if kind == Kind::Object {
            self.note_object(space, way, true, place.clone(), None);
        }
        let stored = &mut self.out.stored;
        let uses = &mut self.out.inline_images;
        let slots = (self.out.inline_at).keep_at(SetKey(span), stored, Vec::new);
        let calls = slots.iter().map(|slot| {
            let used = uses.get(*slot);
            let used = used.filter(|used| used.way == way && used.kind == kind);
            used.map(|used| &*used.space)
        });
        let mut compared = Compared::new(self.out.work, self.work_limit);
        let known = compared.find(calls, space);
        let known = known.and_then(|number| slots.get(number)).copied();
        self.out.work = compared.work;
        if compared.past() {
            self.stopped = true;
            return;
        }
        let slot = known.unwrap_or_else(|| {
            let slot = uses.len();
            slots.keep_last(slot, stored);
            add(stored, place.held().saturating_add(weight_of(dict)));
            let inline = InlineUse {
                span,
                image: image.clone(),
                space: space.clone(),
                kind,
                way,
                place: place.clone(),
                places: BTreeSet::new(),
            };
            uses.keep_bare(inline, stored);
            slot
        });
        if let Some(used) = uses.get_mut(slot) {
            used.places.keep(place, stored);
        }
    }

    /// The image and shadings of a paint in a mask or a kept frame keep their bytes: the region
    /// gets copies.
    fn masked_objects(&mut self, paint: &Paint<'_>) {
        if let PaintKind::Image(image) = &paint.kind
            && let Src::Value(value) = &image.dict
            && let Some(id) = value.id()
        {
            self.keep_image(id);
        }
        for (at, value) in self.shadings_of(paint) {
            self.keep_shading(at, value);
        }
    }

    /// A painted image or shading holds its colour space itself, past the resources: a copy of a
    /// space shared with a mask is written into it.
    fn region_holder(&mut self, holder: &Object) {
        self.out.region_objs.extend(holder.as_ref_id());
        let doc = self.colors.doc;
        held_space(doc, holder, |space| self.region_space(space));
    }

    /// The objects of a colour space that the region paints with or finds by name.
    fn region_space(&mut self, space: &Object) {
        let found = space_objects(self.colors.doc, space, &mut self.held_spaces);
        self.out.region_objs.extend(found);
    }

    /// The objects of a colour space that keeps its bytes.
    fn keep_space(&mut self, space: &Object) {
        space_objects(self.colors.doc, space, &mut self.out.mask_spaces);
    }

    /// An image XObject that keeps its bytes, with the objects of its colour space.
    fn keep_image(&mut self, id: ObjId) {
        if self.out.mask_images.insert(id) {
            let doc = self.colors.doc;
            held_space(doc, &Object::Ref(id), |space| self.keep_space(space));
        }
    }

    /// A shading that keeps its bytes, with the objects of its colour space; `value`: the direct
    /// entry of `at`.
    fn keep_shading(&mut self, at: ShadingAt, value: Option<Value>) {
        if self.out.mask_shadings.contains(&at) {
            return;
        }
        let doc = self.colors.doc;
        if let Some(holder) = shading_holder(&at, value.as_ref()) {
            held_space(doc, &holder, |space| self.keep_space(space));
        }
        self.out.mask_shadings.insert(at);
    }

    fn mask_paint(&mut self, paint: &Paint<'_>) {
        self.masked_objects(paint);
        let Some((fill_inherited, stroke_inherited)) = self.inherit.last().copied() else {
            return;
        };
        let state = paint.state;
        let (fill, stroke) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            PaintKind::Text { .. } => {
                let render = state.text.render;
                (
                    matches!(render, 0 | 2 | 4 | 6),
                    matches!(render, 1 | 2 | 5 | 6),
                )
            }
            // An image with its own space and a shading do not paint with the current colour;
            // a stencil mask does.
            PaintKind::Image(image) => (image.space.is_none(), false),
            PaintKind::Shading { .. } => (false, false),
        };
        for (used, inherited, color) in [
            (fill, fill_inherited, &state.fill),
            (stroke, stroke_inherited, &state.stroke),
        ] {
            let counts = used && inherited && !self.in_alpha();
            if counts && self.moves_inherited(color) {
                let place = paint
                    .spans
                    .last()
                    .map_or_else(|| format!("page {}", self.page), place_of);
                self.out
                    .refuse(crate::code::NOT_READY, MASK_INHERITS, place, Unit::None);
            }
            // A replaced ink the caller set, painted here: the caller's composed numbers
            // would be painted in this frame's group.
            if used && inherited && self.inks_inherited_refused(color) {
                let place = paint
                    .spans
                    .last()
                    .map_or_else(|| format!("page {}", self.page), place_of);
                self.out
                    .refuse(crate::code::NOT_READY, INKS_KEPT_FRAME, place, Unit::None);
            }
        }
    }

    fn in_alpha(&self) -> bool {
        self.alpha.last() == Some(&true)
    }

    /// `sc`/`scn` in a mask in an inherited convertible space: the conversion rewrites the caller's
    /// space to the target's Device space, while the operand count here stays as it was (§8.6.8).
    /// Under an alpha mask, which ignores the colour, the operator is cut.
    fn mask_color(&mut self, op: &Operator<'_>) {
        let fill = match op.name {
            b"sc" | b"scn" => true,
            b"SC" | b"SCN" => false,
            _ => return,
        };
        let Some((fill_inherited, stroke_inherited)) = self.inherit.last().copied() else {
            return;
        };
        let inherited = if fill {
            fill_inherited
        } else {
            stroke_inherited
        };
        let color = if fill {
            &op.state.fill
        } else {
            &op.state.stroke
        };
        if inherited && self.moves_inherited(color) {
            let cut = matches!(
                self.colors.kind(&color.space),
                Kind::Translate | Kind::Identity | Kind::GrayDevice
            );
            // The pattern still decides the shape, so its operator cannot go, while the
            // conversion changes the operand count of the base.
            let pattern = matches!(color.space.as_ref(), ColorSpace::Pattern { base: Some(base) }
                if self.colors.kind(base) == Kind::Translate);
            if self.in_alpha() && cut {
                self.out.cuts.keep(SetKey(op.span), &mut self.out.stored);
            } else if !self.in_alpha() || pattern {
                self.out.refuse(
                    crate::code::NOT_READY,
                    MASK_INHERITS,
                    place_of(&op.span),
                    Unit::None,
                );
            }
        }
        // A tint set here in a replaced ink space of the caller: the inks step would write
        // the composed numbers into this frame's stream.
        if inherited && self.inks_inherited_refused(color) {
            self.out.refuse(
                crate::code::NOT_READY,
                INKS_KEPT_FRAME,
                place_of(&op.span),
                Unit::None,
            );
        }
    }

    /// `sc`/`scn` in the kept frame in a convertible space a converted caller set: the conversion
    /// rewrites the caller's space, the operands here stay as written (§8.6.8). The refusal's unit
    /// is that caller: the key keeps it too in the next repeat; under a mask the caller is not
    /// converted either, class N.
    fn kept_color(&mut self, op: &Operator<'_>) {
        let (fill, color) = match op.name {
            b"sc" | b"scn" => (true, &op.state.fill),
            b"SC" | b"SCN" => (false, &op.state.stroke),
            _ => return,
        };
        let Some((fill_inherited, stroke_inherited)) = self.inherit.last().copied() else {
            return;
        };
        let inherited = if fill {
            fill_inherited
        } else {
            stroke_inherited
        };
        if !inherited || !self.moves_inherited(color) {
            return;
        }
        // The outermost level of the kept frame and the frame that called it.
        let start = self
            .frames
            .iter()
            .rposition(|frame| *frame != Frame::Unconverted)
            .map_or(0, |at| at + 1);
        let under_mask = start > 0 && self.frames.get(start - 1) == Some(&Frame::Mask);
        let unit = match self.callers.get(start) {
            Some((unit, _)) if !under_mask => unit.clone(),
            _ => Unit::None,
        };
        self.out.refuse(
            crate::code::NOT_READY,
            KEPT_INHERITS,
            place_of(&op.span),
            unit,
        );
    }

    /// Whether the conversion rewrites the space or the numbers of the inherited `color`. Not of
    /// one under a default space of a soft mask: the content of a mask set it, which keeps its
    /// bytes.
    fn moves_inherited(&mut self, color: &Color<'_>) -> bool {
        !color.default_in_mask() && self.colors.moves(&color.space)
    }

    /// Whether the replaced ink `color`, inherited from the caller into a soft mask, is refused:
    /// [`Self::inks_kept_frame`] for the definition of its space. A space that carries no
    /// definition is left to the inks step's own refusal of an inherited colour.
    fn inks_inherited_refused(&mut self, color: &Color<'_>) -> bool {
        self.colors.replaced(&color.space)
            && self
                .inks_definition(&color.space, color.default_in_mask())
                .is_some_and(|definition| self.inks_kept_frame(&definition))
    }

    /// The definition of `space` as the inks step takes it. `marked`: the alternate is a default
    /// space that replaced a Device space in a soft mask. Where the conversion leaves that Device
    /// space as it is, the step writes its numbers, and the same default space of the mask reads
    /// them again (ISO 32000-2, 8.6.5.6): the alternate is that of the file. Else the numbers
    /// leave the Device space, and are converted from the default space.
    fn inks_definition<'s>(
        &mut self,
        space: &'s ColorSpace,
        marked: bool,
    ) -> Option<Cow<'s, ColorSpace>> {
        let definition = definition_of(space, 0)?;
        if marked {
            // Each paint copies the names of a DeviceN.
            if let ColorSpace::DeviceN { names, .. } = definition {
                self.spend(names.len() as u64);
            }
            if let Some(of_file) = device_definition(definition)
                && !self.inks_composed(&of_file)
            {
                return Some(Cow::Owned(of_file));
            }
        }
        Some(Cow::Borrowed(definition))
    }

    /// Whether a paint of the replaced `definition` here is refused (ruling 5 of
    /// 2026-12-07, replaced after the measurement): inside a soft mask the composed numbers
    /// are right only where the frame blends in the target's own space; elsewhere the reader
    /// converts them once more and the colour moves.
    fn inks_kept_frame(&mut self, definition: &ColorSpace) -> bool {
        self.frame() == Frame::Mask
            && self.kept.iter().rev().find_map(|k| *k) != Some(true)
            && self.inks_composed(definition)
    }

    /// The space of a definition replaced by the inks step at the use place: a Device alternate
    /// under a `/Default*` that the conversion changes — 'inks under /Default*'; colour rules are
    /// not applied to the space. `key`: the map key of the definition in the file (`None`: not
    /// read, not composed). `marked`: as in [`Self::inks_definition`].
    fn inks_space(
        &mut self,
        (space, marked): (&Arc<ColorSpace>, bool),
        key: Option<Arc<ifpdf_inks::DefinitionKey>>,
        way: Way,
        place: String,
    ) {
        // Decision 5: an alternate the conversion changes here (off P, or a Device space
        // under a translated `/Default*`) is converted in this context and composed with
        // the tint function; the inks step takes the composition as the alternate. A
        // context that leaves the alternate as it is notes «no composition», so a
        // definition with both kinds of contexts is `transform.context`.
        if let (Some(definition), Some(key)) = (self.inks_definition(space, marked), key) {
            // D2-B on the composition: a CMYK alternate composed through the
            // black-preserving link inside a kept non-CMYK group.
            //
            if self.kept_lcms(&definition) {
                self.out.refuse(
                    crate::code::NOT_READY,
                    KEPT_GROUP_LCMS,
                    place,
                    self.here.clone(),
                );
                return;
            }
            // A composed definition in a frame of another group space: a named refusal,
            // no composition.
            if self.inks_kept_frame(&definition) {
                self.out
                    .refuse(crate::code::NOT_READY, INKS_KEPT_FRAME, place, Unit::None);
                return;
            }
            // An inherited colour comes to the inks step with the alternate the interpreter gives
            // it, the default space: the composition goes under that key too.
            if marked && let Some(known) = parsed_key(&definition) {
                self.spend(crate::inks::units(&known));
                if known != *key {
                    let known = Some(Arc::new(known));
                    self.note_function_in(&definition, way, true, place.clone(), known, None);
                }
            }
            self.note_function_in(&definition, way, true, place.clone(), Some(key), None);
        }
        if !self.colors.replaced(space)
            && let Some(inks) = self.colors.inks.as_mut()
        {
            inks.spaces.push(space.clone());
        }
    }

    /// Whether the inks step's alternate of `definition` is composed with its conversion
    /// ([`Kind::inks_composed`]).
    fn inks_composed(&mut self, definition: &ColorSpace) -> bool {
        let Some(alternate) = alternate_of(definition) else {
            return false;
        };
        let model = self.colors.target.model;
        self.colors.kind(alternate).inks_composed(model)
    }

    /// Painting with an image or a shading replaced by the inks step (`sh` and a type 2 pattern) —
    /// in any frame, before the colour rules.
    fn inks_paint(&mut self, paint: &Paint<'_>) {
        let doc = self.colors.doc;
        let Some(inks) = self.colors.inks.as_ref() else {
            return;
        };
        let state = paint.state;
        let (fill, stroke) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke),
            PaintKind::Text { .. } => {
                let render = state.text.render;
                (
                    matches!(render, 0 | 2 | 4 | 6),
                    matches!(render, 1 | 2 | 5 | 6),
                )
            }
            _ => (false, false),
        };
        let drawn = self.colors.way_of(state);
        let left = self.colors.left;
        // A space and its mark, as in `inks_definition`.
        type Marked = (Arc<ColorSpace>, bool);
        let definition_of = |holder: &Value| crate::inks::definition_of(doc, holder);
        let mut found: Vec<(Marked, Option<crate::inks::Definition>, Way)> = Vec::new();
        match &paint.kind {
            PaintKind::Image(image) => {
                if let (Some(space), Src::Value(value)) = (&image.space, &image.dict)
                    && let Some(id) = value.id()
                    && inks.image(id).is_some()
                {
                    let space = (space.clone(), image.default_in_mask());
                    found.push((space, definition_of(value), drawn));
                }
            }
            PaintKind::Shading { shading, space } => {
                if inks.shading(doc, shading, left).is_some() {
                    let key = definition_of(shading);
                    found.push(((Arc::clone(space), paint.default_in_mask), key, drawn));
                }
            }
            PaintKind::Path { .. } | PaintKind::Text { .. } => {
                for (used, color) in [(fill, &state.fill), (stroke, &state.stroke)] {
                    if used
                        && let Some(pattern) = &color.pattern
                        && let Some((space, _)) = &pattern.shading
                        && let Some(value) = pattern.pattern.key(b"Shading")
                        && inks.shading(doc, &value, left).is_some()
                    {
                        let way = self.colors.pattern_way(pattern, state);
                        let space = (space.clone(), pattern.default_in_mask);
                        found.push((space, definition_of(&value), way));
                    }
                }
            }
        }
        let place = paint
            .spans
            .last()
            .map_or_else(|| format!("page {}", self.page), place_of);
        for ((space, marked), definition, way) in found {
            let keys = &mut self.colors.keys;
            let key = definition.and_then(|definition| keys.of(doc, &definition));
            self.inks_space((&space, marked), key, way, place.clone());
        }
    }

    fn tick(&mut self) -> Flow {
        // One unit per event, and the scans of replaced inks spaces since the last event.
        self.out.work = self
            .out
            .work
            .saturating_add(1)
            .saturating_add(self.colors.take_scanned());
        add(&mut self.out.stored, self.colors.places.take_stored());
        add(
            &mut self.out.stored,
            std::mem::take(&mut self.colors.keys.stored),
        );
        if self.out.stored > self.memory_limit {
            self.memory_out = true;
            self.stopped = true;
        }
        if self.stopped || self.out.work > self.work_limit {
            self.stopped = true;
            return Flow::Stop;
        }
        self.colors.left = self.work_limit - self.out.work;
        Flow::Continue
    }

    /// Painting with the colour `color` in the state `state` (fill — `fill`).
    /// `used` of the painting and the path to the position of its wrapper at `Visible`.
    ///
    fn use_color(&mut self, color: &Color<'_>, state: &GState<'_>, fill: bool, at: Option<&Span>) {
        self.used(color, state, fill, at);
        let (true, Some((before, _, _))) = (self.visible(), self.wrap) else {
            return;
        };
        let path = color.set_by.map(SetKey);
        let (key, stored) = ((PosKey(before), fill), &mut self.out.stored);
        let known = (self.out.dn_paths).keep_at(key, stored, || DnPath::One(path));
        if *known != DnPath::One(path) {
            *known = DnPath::Many;
        }
    }

    /// Notes a paint for [`Collected::dn_own`]. `kind`: that of the space of `color`.
    fn own_zero(&mut self, color: &Color<'_>, state: &GState<'_>, fill: bool, kind: Kind) {
        let overprint = state.overprint;
        let flag = if fill {
            overprint.fill
        } else {
            overprint.stroke
        };
        if self.visible()
            && flag
            && overprint.mode == 1
            && color.components.contains(&0.0)
            && let Some(key) = color.set_by.map(SetKey)
            && (self.out.places.get(&key)).is_some_and(|place| takes_space(place.name.as_slice()))
            && !self.colors.covers(&color.space)
            && self.colors.stays(&color.space, kind) == Some(None)
        {
            self.out.dn_own.keep(key, &mut self.out.stored);
        }
    }

    /// A paint in a colour that no conversion changes: its setting stays as written, which is a
    /// result as any other where another page or caller needs it changed.
    fn stayed(&mut self, color: &Color<'_>) {
        let place = color.set_by.map(SetKey);
        if let Some(place) = place.and_then(|key| self.out.places.get_mut(&key)) {
            place.paint(None, &mut self.out.stored);
        }
    }

    fn used(&mut self, color: &Color<'_>, state: &GState<'_>, fill: bool, at: Option<&Span>) {
        // A type 2 pattern (§8.7.4.2): its shading with a convertible space — as `sh` (P3).
        //
        if let Some(pattern) = color.pattern.as_ref()
            && let Some((space, shading_type)) = &pattern.shading
            && self.colors.kind(space) != Kind::No
        {
            let targets = match pattern.pattern.key(b"Shading") {
                Some(shading) => self.shading_targets(&shading, Some(pattern), &pattern.resources),
                None => Vec::new(),
            };
            let way = self.colors.pattern_way(pattern, state);
            self.note_shading(targets, i64::from(*shading_type), space, way, at);
            return;
        }
        if self.colors.target.blend == Some(crate::Blend::Replace) {
            self.replaced_device(color, state, fill, at);
        }
        let kind = self.colors.kind(&color.space);
        self.own_zero(color, state, fill, kind);
        match kind {
            Kind::No => return self.stayed(color),
            Kind::Later(name) => {
                let place = at.map_or_else(|| format!("page {}", self.page), place_of);
                self.out
                    .refuse(crate::code::NOT_READY, name, place, self.unit_at(at));
                return;
            }
            Kind::Translate | Kind::Identity | Kind::Object | Kind::GrayDevice => {}
        }
        // T6 (a): a conversion in a CIE group with N of the model ≠ P would be interpreted in its
        // space.
        if self.colors.target.blend == Some(crate::Blend::Keep)
            && self.chain() == Some(false)
            && !self.colors.keeps_numbers(&color.space)
        {
            let place = color
                .set_by
                .as_ref()
                .or(at)
                .map_or_else(|| format!("page {}", self.page), place_of);
            self.out.refuse(
                crate::code::GROUP_SPACE,
                "Keep: CIE group /CS ≠ destination",
                place,
                Unit::None,
            );
            return;
        }
        // `gray: KOnly` (decision 2): operands stay, no initial colour; overprint as
        // `Kind::No` — no T5 rule, no DeviceN wrap (DeviceGray is not DeviceCMYK, §8.6.7).
        if kind == Kind::GrayDevice {
            return self.stayed(color);
        }
        let way = self.colors.way_of(state);
        if kind == Kind::Object {
            let place = at.map_or_else(|| format!("page {}", self.page), place_of);
            // Ruling on D2-B: the table or the tint function of the object is built through
            // the converter, whose only CMYK → CMYK link under an lcms mode keeps black;
            // the render in the mode converts into the kept group by the ordinary link.
            if self.kept_lcms(&color.space) {
                self.out.refuse(
                    crate::code::NOT_READY,
                    KEPT_GROUP_LCMS,
                    place,
                    self.unit_at(at),
                );
                return;
            }
            let by = *self.set_of(fill);
            self.note_object(&color.space, way, true, place, by);
        }
        let Some(span) = color.set_by else {
            if kind == Kind::Translate {
                let place = at.map_or_else(|| format!("page {}", self.page), place_of);
                self.out.refuse(
                    crate::code::NOT_READY,
                    "initial color under /Default*",
                    place,
                    self.unit_at(at),
                );
            }
            return;
        };
        let Some(place) = self.out.places.get(&SetKey(span)) else {
            return;
        };
        let (name, operands) = (place.name, place.operands.clone());
        let kept = self.kept_non_cmyk();
        let edit = match rule_in(
            self.colors,
            name.as_slice(),
            operands.name(),
            &color.space,
            &color.components,
            kind,
            way,
            kept,
        ) {
            Ok(edit) => edit,
            Err(message) => {
                self.out.refuse(
                    crate::code::NOT_READY,
                    &message,
                    place_of(&span),
                    Unit::at(&span, self.page),
                );
                return;
            }
        };
        let flag = if fill {
            state.overprint.fill
        } else {
            state.overprint.stroke
        };
        // Identity for `k`/`K` and `cs /DeviceCMYK` — from `/DefaultCMYK` = P: the entry does not
        // change, rule T5 is not needed. Nor for an ICCBased with the profile P itself: the zero
        // rule holds for it in the source too ([`Colors::covers`]).
        let unchanged = kind == Kind::Identity
            && (!self.colors.covers(&color.space)
                || matches!(name.as_slice(), b"k" | b"K")
                || (matches!(name.as_slice(), b"cs" | b"CS")
                    && operands.name().is_some_and(|n| n == b"DeviceCMYK")));
        // T5 — for CMYK only: for gray and RGB all colourants are marked (§8.6.7).
        let cmyk = self.colors.target.model == Model::Cmyk;
        let visible = cmyk && self.colors.target.overprint == crate::plan::Overprint::Visible;
        let mut wrapped = false;
        if cmyk && flag && state.overprint.mode == 1 && !unchanged {
            // Not Indexed and the base of a pattern — as for a composite space (test
            // `overprint_mode_with_zero_tone`: the render's plates are equal; §8.6.7 — `OPM` only
            // for the current DeviceCMYK).
            let zero = matches!(kind, Kind::Translate | Kind::Identity)
                && zero_tone(&edit, &color.components, kind);
            match (zero, visible) {
                (false, _) => {}
                (true, false) => self.out.opm_zero += 1,
                (true, true) => match self.wrap {
                    Some(wrap) => {
                        let (before, after, dict) = wrap;
                        let stored = &mut self.out.stored;
                        let used = self.out.dn.keep_at(SetKey(span), stored, DnUse::default);
                        let wrap = (PosKey(before), PosKey(after), dict);
                        used.wraps.keep_inside(wrap, stored);
                        if let Some(path) = self.paths.last_mut()
                            && let Some(inner) = path.inner.get_mut(usize::from(!fill))
                        {
                            if self.path_paint && *inner {
                                self.out
                                    .dn_nested
                                    .keep((PosKey(before), fill), &mut self.out.stored);
                            } else if !self.path_paint && path.open {
                                *inner = true;
                            }
                        }
                        wrapped = true;
                    }
                    None => self.out.refuse(
                        crate::code::NOT_READY,
                        "overprint mode 1 with zero tone (DeviceN)",
                        place_of(&span),
                        Unit::at(&span, self.page),
                    ),
                },
            }
        }
        if visible && !wrapped {
            self.out.dn_plain.keep(SetKey(span), &mut self.out.stored);
        }
        if let Some(place) = self.out.places.get_mut(&SetKey(span)) {
            place.paint(edit, &mut self.out.stored);
        }
    }

    /// The composite space object `space` (itself or the base of a pattern) at the way `way` — into
    /// the set of the object: an Indexed table (the base is converted itself) or the function of
    /// the alternate (Separation, DeviceN, including as the base of Indexed). `by`: the operator
    /// that set the space painted with.
    pub(crate) fn note_object(
        &mut self,
        space: &ColorSpace,
        way: Way,
        painted: bool,
        place: String,
        by: Option<SetKey>,
    ) {
        let inner = match space {
            ColorSpace::Pattern { base: Some(base) } => base.as_ref(),
            _ => space,
        };
        match inner {
            ColorSpace::Indexed { base, .. } => {
                if self.colors.kind(base) == Kind::Object {
                    self.note_tints(base, way, painted, place, None);
                } else {
                    self.note_table(inner, way, painted, place);
                }
            }
            ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => {
                let by = by.filter(|_| !matches!(space, ColorSpace::Pattern { .. }));
                self.note_tints(inner, way, painted, place, by);
            }
            _ => {}
        }
    }

    /// Functions of a Separation or DeviceN `space`: its own — with a convertible alternate; for
    /// DeviceN — also of `/Colorants` entries with a convertible alternate (each as a Separation).
    /// Device alternates of entries and a `/Process` that stays in the target's Device space —
    /// places to check `/Default*` ([`Collected::colorant_defaults`]).
    fn note_tints(
        &mut self,
        space: &ColorSpace,
        way: Way,
        painted: bool,
        place: String,
        by: Option<SetKey>,
    ) {
        let ColorSpace::DeviceN {
            alternate,
            attributes,
            ..
        } = space
        else {
            self.note_function(space, way, painted, place, by);
            return;
        };
        if matches!(
            self.colors.kind(alternate),
            Kind::Translate | Kind::Identity | Kind::GrayDevice
        ) {
            self.note_function(space, way, painted, place.clone(), by);
        }
        let Some(src) = attributes else {
            return;
        };
        let parsed = self.colors.attributes(src);
        let Ok(parsed) = parsed.as_ref() else {
            return;
        };
        let process = parsed.process.as_deref();
        if let Some(family) = process.and_then(|process| self.colors.own_family(process)) {
            let unit = self.here.clone();
            let device = (family, place.clone(), unit);
            let stored = &mut self.out.stored;
            self.out.colorant_devices.keep(device, stored);
        }
        let Some(set) = parsed.colorants else {
            return;
        };
        let keeps = self.colors.keeps_numbers(space);
        let verdict = self.colors.verdict(set);
        // An entry that stays as in the file beside an alternate that stays has nothing to
        // protect from a `/Default*`.
        let [all, changed] = &verdict.devices;
        for family in if keeps { changed } else { all } {
            let device = (*family, place.clone(), self.here.clone());
            let stored = &mut self.out.stored;
            self.out.colorant_devices.keep(device, stored);
        }
        // Each paint adds its place to all of them.
        if !self.spend(verdict.converted.len() as u64) {
            return;
        }
        let entries = self
            .colors
            .colorants
            .get(set)
            .map(|set| set.entries.clone());
        for at in &verdict.converted {
            crate::rows::steps(1);
            if let Some(colorant) = entries.as_ref().and_then(|entries| entries.get(*at)) {
                self.note_function(&colorant.space, way, painted, place.clone(), by);
            }
        }
    }

    /// New bytes `len` counted against `memory_limit`; over the limit — a stop (`pdf.limit`).
    fn charge(&mut self, len: usize) -> bool {
        self.out.store(len);
        if self.out.stored > self.memory_limit {
            self.memory_out = true;
            self.stopped = true;
            return false;
        }
        true
    }

    /// The `cs`/`CS` at `span` found `entry` with the number `id` and `value`: the setting in
    /// force. A new value, setting or entry of a setting counts against the memory before it is
    /// kept; over the limit: `false`.
    fn note_setting(
        &mut self,
        span: Span,
        fill: bool,
        entry: &ResEntry,
        id: Option<ObjId>,
        (value, weight): (&Arc<Object>, usize),
    ) -> bool {
        let key = SetKey(span);
        *self.set_of(fill) = Some(key);
        let known = self.out.settings.get(&key);
        if known.is_some_and(|setting| setting.entries.contains(entry)) {
            return true;
        }
        if !self.out.values.contains_key(entry) {
            if !self.charge(ENTRY.saturating_add(weight)) {
                return false;
            }
            self.out.values.insert(entry.clone(), (id, value.clone()));
        }
        if !self.charge(ENTRY.saturating_add(entry.1.as_bytes().len())) {
            return false;
        }
        let setting = self.out.settings.entry(key).or_insert_with(|| Setting {
            span,
            fill,
            entries: BTreeSet::new(),
        });
        setting.entries.insert(entry.clone());
        true
    }

    /// A painting with the result `index` of the function `slot` in the space set by `by`; what is
    /// new counts against the memory, over the limit: `false`. A form painted after many settings
    /// gives its places to each of them.
    fn note_painter(&mut self, slot: usize, by: Option<SetKey>, index: usize, place: &str) -> bool {
        let Some(used) = self.out.functions.get_mut(slot) else {
            return true;
        };
        used.shown.insert(index);
        let results = used.painters.entry(by).or_default();
        let mut new = if results.contains_key(&index) {
            0
        } else {
            ENTRY
        };
        if results.entry(index).or_default().insert(place.to_owned()) {
            new += size_of::<String>().saturating_add(place.len());
        }
        self.charge(new)
    }

    /// The Indexed table `indexed` (the base is converted).
    fn note_table(&mut self, indexed: &ColorSpace, way: Way, painted: bool, place: String) {
        if self.stopped {
            return;
        }
        let ColorSpace::Indexed { base, lookup, .. } = indexed else {
            return;
        };
        let mut compared = Compared::new(self.out.work, self.work_limit);
        let out = &mut self.out;
        let (uses, index) = (&mut out.tables, &mut out.table_index);
        let slot = use_slot(uses, index, lookup, &mut compared, &mut out.stored);
        let used = slot.and_then(|slot| self.out.tables.get(slot));
        let cached = used.and_then(|used| {
            let result = used.result(way, indexed, &mut compared)?;
            used.cache.get(result).map(|(_, _, table)| table.clone())
        });
        let refused = match &cached {
            Some(_) => None,
            None => used.and_then(|used| used.refusal(way, indexed, &mut compared)),
        };
        self.out.work = compared.work;
        if !self.spend(0) {
            return;
        }
        let Some(slot) = slot else {
            return;
        };
        if let Some(text) = refused {
            let unit = self.here.clone();
            self.out.refuse(crate::code::NOT_READY, &text, place, unit);
            return;
        }
        let table = match cached {
            Some(table) => table,
            None => {
                let indexed = &Arc::new(indexed.clone());
                let table = if self.colors.kind(base).as_is() {
                    None
                } else {
                    let made = crate::spaces::converted_table(self.colors, indexed, way);
                    match made.and_then(|made| made.map_err(String::from)) {
                        Ok(table) => Some(table),
                        Err(text) => {
                            if let Some(used) = self.out.tables.get_mut(slot) {
                                used.refuse(way, indexed, &text, &mut self.out.stored);
                            }
                            let unit = self.here.clone();
                            self.out.refuse(crate::code::NOT_READY, &text, place, unit);
                            return;
                        }
                    }
                };
                if table.as_ref().is_some_and(|t| !self.charge(t.len())) {
                    return;
                }
                if let Some(used) = self.out.tables.get_mut(slot) {
                    let result = (way, indexed.clone(), table.clone());
                    used.cache.keep_bare(result, &mut self.out.stored);
                }
                table
            }
        };
        if let Some(used) = self.out.tables.get_mut(slot) {
            let stored = &mut self.out.stored;
            note_result(used, stored, table, painted, place, self.here.clone());
        }
    }

    /// The alternate's function of a Separation or DeviceN `space`: a new sample, with an ICC
    /// alternate = P — the old one (`None`, T3). Nodes and midpoints — counted against the work.
    ///
    fn note_function(
        &mut self,
        space: &ColorSpace,
        way: Way,
        painted: bool,
        place: String,
        by: Option<SetKey>,
    ) {
        self.note_function_in(space, way, painted, place, None, by);
    }

    /// The function uses: the inks step's (`inks`) or the colors'.
    fn function_uses(&mut self, inks: bool) -> &mut Vec<FunctionUse> {
        self.functions_stored(inks).0
    }

    /// [`Self::function_uses`] with [`Collected::stored`].
    fn functions_stored(&mut self, inks: bool) -> (&mut Vec<FunctionUse>, &mut usize) {
        let uses = match inks {
            true => &mut self.out.inks_functions,
            false => &mut self.out.functions,
        };
        (uses, &mut self.out.stored)
    }

    /// [`Self::note_function`] into the colors' uses or, with the map key `inks` of the
    /// definition, into the inks step's: one use per definition (decision 5).
    fn note_function_in(
        &mut self,
        space: &ColorSpace,
        way: Way,
        painted: bool,
        place: String,
        inks: Option<Arc<ifpdf_inks::DefinitionKey>>,
        by: Option<SetKey>,
    ) {
        if self.stopped {
            return;
        }
        let (ColorSpace::Separation {
            tint, alternate, ..
        }
        | ColorSpace::DeviceN {
            tint, alternate, ..
        }) = space
        else {
            return;
        };
        let mut compared = Compared::new(self.out.work, self.work_limit);
        let slot = match &inks {
            Some(key) if matches!(tint, Src::Value(_)) => {
                let uses = &mut self.out.inks_functions;
                let slot = *self
                    .out
                    .inks_definitions
                    .entry(key.clone())
                    .or_insert(uses.len());
                if slot == uses.len() {
                    uses.push(Uses {
                        src: tint.clone(),
                        painted: BTreeSet::new(),
                        unpainted: BTreeSet::new(),
                        places: BTreeSet::new(),
                        units: BTreeSet::new(),
                        cache: Vec::new(),
                        refused: Vec::new(),
                        painters: BTreeMap::new(),
                        shown: BTreeSet::new(),
                        base: None,
                    });
                }
                Some(slot)
            }
            Some(_) => None,
            None => {
                let out = &mut self.out;
                let (uses, index) = (&mut out.functions, &mut out.function_index);
                use_slot(uses, index, tint, &mut compared, &mut out.stored)
            }
        };
        let inks = inks.is_some();
        // A function has a result for each space over it, painted with or only selected.
        let used = slot.and_then(|slot| self.function_uses(inks).get(slot));
        let cached = used.and_then(|used| {
            let index = used.result(way, space, &mut compared)?;
            let (_, _, sampled) = used.cache.get(index)?;
            Some((index, sampled.clone()))
        });
        let refused = match &cached {
            Some(_) => None,
            None => used.and_then(|used| used.refusal(way, space, &mut compared)),
        };
        self.out.work = compared.work;
        if !self.spend(0) {
            return;
        }
        let Some(slot) = slot else {
            return;
        };
        if let Some(text) = refused {
            let unit = self.here.clone();
            self.out.refuse(crate::code::NOT_READY, &text, place, unit);
            return;
        }
        let (index, sampled) = match cached {
            Some(found) => found,
            None => {
                let space = &Arc::new(space.clone());
                let kind = self.colors.kind(alternate);
                let as_is = if inks {
                    !kind.inks_composed(self.colors.target.model)
                } else {
                    kind.as_is()
                };
                let sampled = if as_is {
                    None
                } else {
                    let left = self.work_limit.saturating_sub(self.out.work);
                    let mut work = crate::spaces::Meter::new(left);
                    let sampled = crate::spaces::sampled(self.colors, space, way, &mut work);
                    self.out.work = self.out.work.saturating_add(work.spent);
                    match sampled {
                        Ok(sampled) => {
                            if sampled.ceiling {
                                self.out.coarse.keep(place.clone(), &mut self.out.stored);
                            }
                            Some(sampled)
                        }
                        Err(crate::spaces::Refused::NotReady(kind)) => {
                            let (uses, stored) = self.functions_stored(inks);
                            if let Some(used) = uses.get_mut(slot) {
                                used.refuse(way, space, &kind, stored);
                            }
                            self.out.refuse(
                                crate::code::NOT_READY,
                                &kind,
                                place,
                                self.here.clone(),
                            );
                            return;
                        }
                        Err(crate::spaces::Refused::Limit) => {
                            self.out.work = self.work_limit.saturating_add(1);
                            self.stopped = true;
                            return;
                        }
                    }
                };
                let Some(sampled) = self.known_samples(inks, slot, sampled) else {
                    return;
                };
                if sampled.as_ref().is_some_and(|s| !self.charge(s.data.len())) {
                    return;
                }
                let mut index = 0;
                let (uses, stored) = self.functions_stored(inks);
                if let Some(used) = uses.get_mut(slot) {
                    index = used.cache.len();
                    let result = (way, space.clone(), sampled.clone());
                    used.cache.keep_bare(result, stored);
                }
                (index, sampled)
            }
        };
        if painted && !inks && !self.note_painter(slot, by, index, &place) {
            return;
        }
        let unit = self.here.clone();
        let (uses, stored) = self.functions_stored(inks);
        let Some(used) = uses.get_mut(slot) else {
            return;
        };
        // Equal samples of one use are one `Arc` ([`Self::known_samples`]), so a result that a set
        // holds is found without its bytes; a new one is compared with the others.
        let set = match painted {
            true => &used.painted,
            false => &used.unpainted,
        };
        if let Some(new) = &sampled {
            let known = (set.iter().flatten()).any(|one| Arc::ptr_eq(&one.data, &new.data));
            if known {
                used.units.keep(unit, stored);
                used.places.keep(place, stored);
                return;
            }
            if !set.is_empty() && !self.count_compared(new) {
                return;
            }
        }
        let (uses, stored) = self.functions_stored(inks);
        if let Some(used) = uses.get_mut(slot) {
            note_result(used, stored, sampled, painted, place, unit);
        }
    }

    /// Counts the comparison of the bytes of `sampled` against the work; over the limit: `false`.
    fn count_compared(&mut self, sampled: &crate::spaces::Sampled) -> bool {
        self.out.work = self.out.work.saturating_add(sampled.compared());
        self.stopped |= self.out.work > self.work_limit;
        !self.stopped
    }

    /// The new result `sampled` of the use `slot`, with the samples of an equal result that the use
    /// has already, so that the bytes are compared here once and not at every painting. Each
    /// comparison counts against the work; over the limit: `None`.
    fn known_samples(
        &mut self,
        inks: bool,
        slot: usize,
        sampled: Option<crate::spaces::Sampled>,
    ) -> Option<Option<crate::spaces::Sampled>> {
        let Some(new) = sampled else {
            return Some(None);
        };
        let results = (self.function_uses(inks).get(slot)).map_or(0, |used| used.cache.len());
        crate::rows::steps(results);
        if !self.spend(results as u64) {
            return None;
        }
        let others = self.function_uses(inks).get(slot);
        let others: Vec<crate::spaces::Sampled> = others
            .into_iter()
            .flat_map(|used| &used.cache)
            .filter_map(|(_, _, other)| other.clone())
            .filter(|other| other.data.len() == new.data.len())
            .collect();
        let mut seen: BTreeSet<*const u8> = BTreeSet::new();
        for other in others {
            if !seen.insert(other.data.as_ptr()) {
                continue;
            }
            if !self.count_compared(&new) {
                return None;
            }
            if other == new {
                return Some(Some(other));
            }
        }
        Some(Some(new))
    }

    /// An untouched Device colour of the model after `Replace` (T13): under `OPM 1` with the flag
    /// in a group that became DeviceCMYK — `grpopm`; under a CIE group of a model ≠ P — `grpdev`.
    ///
    fn replaced_device(
        &mut self,
        color: &Color<'_>,
        state: &GState<'_>,
        fill: bool,
        at: Option<&Span>,
    ) {
        let model = self.colors.target.model;
        let device = matches!(
            (model, color.space.as_ref()),
            (Model::Cmyk, ColorSpace::DeviceCMYK)
                | (Model::Gray, ColorSpace::DeviceGray)
                | (Model::Rgb, ColorSpace::DeviceRGB)
        );
        if !device {
            return;
        }
        let place = || {
            color
                .set_by
                .as_ref()
                .or(at)
                .map_or_else(|| format!("page {}", self.page), place_of)
        };
        if self.chain() == Some(false) {
            let place = place();
            self.out.group_dev.keep(place, &mut self.out.stored);
        }
        let flag = if fill {
            state.overprint.fill
        } else {
            state.overprint.stroke
        };
        if model == Model::Cmyk
            && flag
            && state.overprint.mode == 1
            && self
                .groups
                .iter()
                .rev()
                .find_map(|g| *g)
                .is_some_and(|g| !g.device)
        {
            let place = place();
            self.out.group_opm.keep(place, &mut self.out.stored);
        }
    }

    /// The group of the page (`page`) or of the form `form`: the space — `/CS`, without it
    /// `/ColorSpace`. `Replace` edits the space of every group outside masks that is not equal to
    /// the Device name of the model (also of a form without `/I`). The page group acts at any `/I`
    /// and the form group with `/I true` (§11.7.2, Table 145); the others inherit the space and are
    /// not subject to the other group rules. The target is the Device space of the model or ICCBased
    /// with N of the model equal to P (T3). A group ≠ the target: `None` — `transform.group_space`;
    /// `Keep` — the dictionary is not touched, T6 (a) — on conversion inside (`used`). `res` —
    /// `/Default*` of the resources of the group's content. Returns the effective group.
    ///
    fn group(
        &mut self,
        group: &ifpdf_content::Group,
        page: bool,
        id: Option<ObjId>,
        res: Option<&ResDefaults>,
    ) -> Option<Grp> {
        if self.frame() == Frame::Mask {
            return None;
        }
        let space = group.space.as_ref().or(group.color_space.as_ref())?;
        let model = self.colors.target.model;
        let n = model.components();
        let own = match model {
            Model::Gray => 0,
            Model::Rgb => 1,
            Model::Cmyk => 2,
        };
        // The Device family — by the name in the dictionary: `ifpdf-content` reads the Device space
        // of the group already through `/Default*` of the resources (Table 145).
        let key: &[u8] = if group.space.is_some() {
            b"CS"
        } else {
            b"ColorSpace"
        };
        let family = match group
            .value
            .dict()
            .and_then(|d| d.get(key))
            .and_then(Object::as_name)
        {
            Some(b"DeviceGray") => Some(0),
            Some(b"DeviceRGB") => Some(1),
            Some(b"DeviceCMYK") => Some(2),
            _ => match space.as_ref() {
                ColorSpace::DeviceGray => Some(0),
                ColorSpace::DeviceRGB => Some(1),
                ColorSpace::DeviceCMYK => Some(2),
                _ => None,
            },
        };
        let device = family == Some(own);
        let place = match id {
            Some(id) if !page => format!("obj {} {}", id.num, id.r#gen),
            _ => format!("page {}", self.page),
        };
        let at: GroupAt = (group.value.holder(), group.value.id().is_some());
        let replace = self.colors.target.blend == Some(crate::Blend::Replace);
        if replace && !device {
            self.out.group_edits.insert(at, place.clone());
        }
        if !page && !group.isolated {
            // `gray: KOnly` (decision 4): under `Keep` a replaced ICCBased `/CS` is written
            // `/DeviceGray` also here, where the reader ignores it (§11.6.6, Table 145, CS).
            if self.colors.target.blend == Some(crate::Blend::Keep) {
                self.gray_group(space, family, at);
            }
            return None;
        }
        let cie = match space.as_ref() {
            ColorSpace::IccBased { n: m, profile, .. } if usize::from(*m) == n => {
                Some(self.colors.icc_space_is_p(*m, profile))
            }
            ColorSpace::CalGray(_) if n == 1 => Some(false),
            ColorSpace::CalRGB(_) | ColorSpace::Lab(_) if n == 3 => Some(false),
            _ => None,
        };
        // `/Default*` (Table 145): the Device space of a group is reassigned by an entry of its
        // family; the one written by `Replace` — by the entry of the model.
        if let Some(res) = res {
            let (dict, found) = res.as_ref();
            // Under `Replace` the group is composed in the target's Device space on
            // purpose: what the entry of its family made of the `/CS` is given up.
            if let Some(f) = family
                && !replace
                && found.get(f).is_some_and(Option::is_some)
                && let Some(name) = DEFAULT_NAMES.get(f)
            {
                self.out
                    .group_defaults
                    .entry((*dict, Name::new(*name)))
                    .or_default()
                    .keep(place.clone(), &mut self.out.stored);
            }
        }
        if !device && cie != Some(true) {
            match self.colors.target.blend {
                None => self.out.refuse(
                    crate::code::GROUP_SPACE,
                    "group /CS other than destination",
                    place,
                    Unit::None,
                ),
                Some(crate::Blend::Keep) => {
                    self.out.groups_kept.insert(at);
                    self.gray_group(space, family, at);
                }
                Some(crate::Blend::Replace) => {}
            }
        }
        Some(Grp { device, cie })
    }

    /// `gray: KOnly` (decision 4) under `Blend::Keep`: a replaced ICCBased group `/CS` is
    /// written `/DeviceGray`; the group stays kept and not CMYK. CalGray as at `OFF`.
    fn gray_group(&mut self, space: &ColorSpace, family: Option<usize>, at: GroupAt) {
        if family.is_none()
            && matches!(space, ColorSpace::IccBased { .. })
            && self.colors.gray_device(space) == Ok(true)
        {
            self.out.gray_groups.insert(at);
        }
    }

    /// Whether the space of `group` is the target's own: the model's Device space as
    /// parsed (a `/Default*` of the group's resources already applied) or an ICC space of
    /// the model's N equal to P; `None`: no space, the group inherits.
    fn kept_group(&mut self, group: &ifpdf_content::Group) -> Option<bool> {
        let space = group.space.as_ref().or(group.color_space.as_ref())?;
        let model = self.colors.target.model;
        Some(match space.as_ref() {
            ColorSpace::DeviceGray => model == Model::Gray,
            ColorSpace::DeviceRGB => model == Model::Rgb,
            ColorSpace::DeviceCMYK => model == Model::Cmyk,
            ColorSpace::IccBased { n, profile, .. } if usize::from(*n) == model.components() => {
                self.colors.icc_space_is_p(*n, profile)
            }
            _ => false,
        })
    }

    /// The nearest effective CIE group with N of the model (Device groups do not interrupt,
    /// §11.7.2): `Some(profile P)` (T6 (a)).
    fn chain(&self) -> Option<bool> {
        self.groups.iter().rev().flatten().find_map(|g| g.cie)
    }

    /// The nearest effective group is kept by `Blend::Keep` and is not CMYK: its space is
    /// neither the Device name of the model nor a CIE space with N of the model (the
    /// latter ≠ P is refused in `used`, T6 (a)). Only for a CMYK target: for the others
    /// the keep-black modes do nothing.
    ///
    /// Only on a page the render composes (ruling on D2-A): without a transparency sign the
    /// render builds no group space, the page group included, and the modes act as on a page
    /// with no group. A form `/Group` reachable from the page resources is itself a sign, so
    /// on a page not composed the stack holds the page group and the groups of annotation
    /// appearances only (not signs either), and none of them is honoured by the render.
    fn kept_non_cmyk(&self) -> bool {
        self.composed
            && self.colors.target.blend == Some(crate::Blend::Keep)
            && self.colors.target.model == Model::Cmyk
            && self
                .groups
                .iter()
                .rev()
                .find_map(|g| *g)
                .is_some_and(|g| !g.device && g.cie.is_none())
    }

    /// D2-B: under an lcms mode `space` converts a CMYK source through the black-preserving
    /// link ([`Colors::lcms_cmyk_inside`]) where the render in the mode does not: inside a
    /// group kept by `Blend::Keep` whose space is not CMYK ([`Self::kept_non_cmyk`]; the
    /// render converts into it by the ordinary link), and inside a soft mask at a CMYK
    /// target (the render applies no mode in soft masks).
    ///
    ///
    ///
    ///
    fn kept_lcms(&mut self, space: &ColorSpace) -> bool {
        let kept = if self.frame() == Frame::Mask {
            self.colors.target.model == Model::Cmyk
        } else {
            self.kept_non_cmyk()
        };
        kept && self.colors.lcms_cmyk_inside(space)
    }
}

/// Where a value is written: the object and the way in it, which is empty for the object itself.
pub(crate) type ValueAt = (ObjId, Vec<Step>);

pub(crate) fn written_at(value: &Value) -> Rc<ValueAt> {
    Rc::new((value.holder(), value.path().to_vec()))
}

/// A rectangle as a key.
pub(crate) fn rect_key(rect: Rect) -> [u64; 4] {
    // The two zeros are one.
    [rect.left, rect.bottom, rect.right, rect.top].map(|side| (side + 0.0).to_bits())
}

/// What the interpreter skipped a `scn`, `SCN`, `Tf` or the `/Font` of a `gs` for: the state goes on
/// without it.
#[derive(Clone, Default)]
struct Lost {
    /// The pattern of the fill and of the stroke.
    patterns: [Option<Rc<ValueAt>>; 2],
    font: Option<Rc<ValueAt>>,
    /// Whether the space of the fill and of the stroke is Pattern.
    spaces: [bool; 2],
}

/// What the pages call and the interpreter does not paint.
impl Pass<'_, '_> {
    /// What a page calls, before its data are read: they may be unreadable, and then no other event
    /// tells of it.
    fn note_called(&mut self, lookup: &Lookup<'_>, frame: Frame) {
        let font = match lookup.category {
            Category::XObject => {
                if matches!(frame, Frame::Plain | Frame::Uncolored)
                    && let Some(id) = lookup.found.and_then(|(value, _)| value.id())
                {
                    let signature = self.signature;
                    self.out
                        .shown
                        .entry(id)
                        .or_default()
                        .keep(signature, &mut self.out.stored);
                }
                return;
            }
            Category::Pattern => false,
            Category::Font => true,
            Category::ExtGState => {
                let state = lookup.found.and_then(|(value, _)| value.object());
                let font = state.and_then(|state| crate::calls::font_of(self.colors.doc, state));
                self.state_font = font.and_then(|font| end_of(self.colors.doc, &font));
                return;
            }
            _ => return,
        };
        self.lose();
        self.pending_lost = lookup.found.map(|(value, _)| (font, written_at(value)));
    }

    /// The operator of the last lookup was skipped. Which of `scn` and `SCN` it was no event tells:
    /// it is one of a side whose space is Pattern.
    fn lose(&mut self) {
        match self.pending_lost.take() {
            Some((true, id)) => self.lost.font = Some(id),
            Some((false, id)) => {
                for (lost, space) in self.lost.patterns.iter_mut().zip(self.lost.spaces) {
                    if space {
                        *lost = Some(id.clone());
                    }
                }
            }
            None => {}
        }
    }

    /// The pattern or the font that the operator sets is not lost.
    fn track_lost(&mut self, op: &Operator<'_>) {
        let sets = match self.pending_lost {
            Some((true, _)) => op.name == b"Tf",
            Some((false, _)) => matches!(op.name, b"scn" | b"SCN"),
            None => false,
        };
        if sets {
            self.pending_lost = None;
        }
        self.lose();
        let fill = match op.name {
            b"Tf" => {
                self.lost.font = None;
                return;
            }
            // The state holds the font of the graphics state, unless that was skipped.
            b"gs" => {
                if let Some(font) = self.state_font.take() {
                    let set = op.state.text.font.as_ref();
                    let set = set.is_some_and(|set| set.value.id() == Some(font));
                    self.lost.font = (!set).then(|| Rc::new((font, Vec::new())));
                }
                return;
            }
            b"rg" | b"g" | b"k" | b"cs" | b"sc" | b"scn" => true,
            b"RG" | b"G" | b"K" | b"CS" | b"SC" | b"SCN" => false,
            _ => return,
        };
        let color = if fill {
            &op.state.fill
        } else {
            &op.state.stroke
        };
        let space = matches!(*color.space, ColorSpace::Pattern { .. });
        let [fill_lost, stroke_lost] = &mut self.lost.patterns;
        *(if fill { fill_lost } else { stroke_lost }) = None;
        let [fill_space, stroke_space] = &mut self.lost.spaces;
        *(if fill { fill_space } else { stroke_space }) = space;
    }

    /// A painting of the region with the fill, the stroke or a font: what it lost is shown.
    fn paints_with(&mut self, sides: [bool; 2], text: bool) {
        let used = self.lost.patterns.iter().zip(sides);
        let used = used.filter_map(|(pattern, used)| pattern.as_ref().filter(|_| used));
        for place in used.chain(self.lost.font.as_ref().filter(|_| text)) {
            if !self.out.lost.contains(&**place) {
                self.out.lost.insert(ValueAt::clone(place));
            }
        }
    }

    fn note_lost(&mut self, paint: &Paint<'_>) {
        self.lose();
        if self.frame() != Frame::Plain {
            return;
        }
        let render = paint.state.text.render;
        let (sides, text) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => ([fill.is_some(), *stroke], false),
            PaintKind::Text { .. } => (
                [
                    matches!(render, 0 | 2 | 4 | 6),
                    matches!(render, 1 | 2 | 5 | 6),
                ],
                true,
            ),
            PaintKind::Image(image) => ([image.masks.stencil, false], false),
            PaintKind::Shading { .. } => ([false; 2], false),
        };
        self.paints_with(sides, text);
        let cell = |color: &Color<'_>, used: bool| {
            let pattern = color.pattern.as_ref().filter(|set| used && set.tiling)?;
            Some(pattern.id.unwrap_or(pattern.pattern.holder()))
        };
        let [fill, stroke] = sides;
        self.cells = [
            cell(&paint.state.fill, fill),
            cell(&paint.state.stroke, stroke),
        ];
    }

    /// A painting that the interpreter left out, in whole or a side of it.
    fn note_omitted(&mut self, record: &ifpdf_content::Omitted) {
        use ifpdf_model::Painted as Kind;
        // An entry without a usable `/Subtype` is no annotation to draw (Table 166).
        if record.kind == Kind::Annotation {
            if record.whole && record.reason != "resource_kind" {
                let place = record.object.map(|id| (id, record.bounds.map(rect_key)));
                self.out.lost_annotations.extend(place);
            }
            return;
        }
        if self.frame() != Frame::Plain {
            return;
        }
        if record.whole {
            self.lose();
        }
        let (sides, text) = match record.kind {
            Kind::Fill => ([true, false], false),
            Kind::Stroke => ([false, true], false),
            Kind::FillStroke => ([true; 2], false),
            Kind::Text => ([true; 2], true),
            // A stencil: its cell alone, no event told that it is one.
            Kind::Image | Kind::InlineImage => ([false; 2], false),
            _ => return,
        };
        self.paints_with(sides, text);
        // The cell of the painting before was not run.
        if matches!(record.reason, "pattern" | "form_loop") {
            let cells = self.cells.into_iter().flatten();
            self.out.lost.extend(cells.map(|id| (id, Vec::new())));
        }
    }
}

impl Sink for Pass<'_, '_> {
    fn omitted(&mut self, record: ifpdf_content::Omitted) {
        self.note_omitted(&record);
    }
    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if matches!(scope, Scope::Glyph { .. }) {
            self.block_last();
        }
        self.lose();
        let lost = self.lost.clone();
        self.last_stack.push((self.last, self.set, lost));
        // Only a form and a glyph start with the colour of their caller (8.10.1, 9.6.4).
        if matches!(scope, Scope::Pattern { .. } | Scope::Annotation { .. }) {
            self.set = [None, None];
            self.lost = Lost::default();
            for (_, same) in self.last.iter_mut().flatten() {
                *same = false;
            }
        }
        self.last_marks.push(self.last_stack.len());
        let mut found = None;
        let top_res = self
            .res
            .last()
            .cloned()
            .unwrap_or_else(|| self.page_res.clone());
        let mut res = top_res.clone();
        let in_mask = self.frame() == Frame::Mask;
        let parent = self.frame();
        let takes = matches!(scope, Scope::Form { .. } | Scope::Glyph { .. });
        self.callers.push((self.here.clone(), takes));
        // A kept page, form or pattern cell runs in the kept frame; a glyph or an
        // appearance enters it at its first operator (`operator`).
        let unconverted = match scope {
            Scope::Page { .. } => self.page_kept,
            Scope::Form { form, .. } => form.id().is_some_and(|id| self.out.unconverted.stream(id)),
            Scope::Pattern { pattern, .. } => pattern
                .id()
                .is_some_and(|id| self.out.unconverted.stream(id)),
            _ => false,
        } || (self.frame() == Frame::Unconverted
            && !matches!(scope, Scope::Annotation { .. }));
        let frame = match scope {
            Scope::SoftMask { group, .. } => {
                // The mask form and the dictionary of its group (shared with `Replace`).
                //
                if let Some(group) = group {
                    self.out.mask_objs.insert(group.value.holder());
                }
                Frame::Mask
            }
            Scope::Form { form, group, .. } => {
                if let Some(id) = form.id() {
                    self.out.entered.insert(id);
                    if self.after_do.as_ref().is_some_and(|(form, ..)| *form == id) {
                        self.after_do = None;
                    }
                }
                if in_mask {
                    self.out.mask_objs.extend(form.id());
                    if let Some(group) = group {
                        self.out.mask_objs.insert(group.value.holder());
                    }
                }
                if let Some(own) = ifpdf_model::Resources::of(self.colors.doc, form)
                    .ok()
                    .and_then(|read| read.value)
                {
                    res = defaults_of(&own, &self.colors.places);
                }
                if let Some(group) = group
                    && !unconverted
                {
                    found = self.group(group, false, form.id(), res.as_ref());
                }
                Frame::Plain
            }
            Scope::Page { group: Some(group) } if !unconverted => {
                found = self.group(group, true, None, top_res.as_ref());
                self.page_group = found;
                Frame::Plain
            }
            Scope::Annotation { .. } => {
                if self.groups.iter().all(Option::is_none) {
                    found = self.page_group;
                }
                Frame::Plain
            }
            Scope::Pattern { pattern, .. } => {
                let uncolored = pattern
                    .dict()
                    .and_then(|d| d.get(b"PaintType"))
                    .and_then(Object::as_int)
                    == Some(2);
                if uncolored {
                    Frame::Uncolored
                } else {
                    Frame::Plain
                }
            }
            _ => Frame::Plain,
        };
        // The effective group of a paint inside a soft mask: the mask's own group; inside a
        // mask an isolated group with a space; else the group found by the rules outside.
        let kept = match scope {
            Scope::SoftMask { group, .. } => Some(
                group
                    .as_ref()
                    .is_some_and(|group| self.kept_group(group) == Some(true)),
            ),
            Scope::Form {
                group: Some(group), ..
            } if self.frame() == Frame::Mask => {
                if group.isolated {
                    self.kept_group(group)
                } else {
                    None
                }
            }
            _ => found.map(|g| g.device || g.cie == Some(true)),
        };
        // A mask starts with the caller's colour (T6 (g), §8.10.1).
        let fresh = matches!(scope, Scope::SoftMask { .. });
        let frame = match self.frame() {
            _ if unconverted => Frame::Unconverted,
            Frame::Mask => Frame::Mask,
            _ => frame,
        };
        self.note_scope(scope, matches!(frame, Frame::Mask | Frame::Unconverted));
        // A cell that runs is painted, though no operator of it comes.
        if let Scope::Pattern { pattern, .. } = scope
            && matches!(frame, Frame::Plain | Frame::Uncolored)
        {
            self.out.region_streams.extend(pattern.id());
        }
        let dict = self.visible().then(|| self.scope_dict(scope)).flatten();
        self.dicts.push(dict);
        self.frames.push(frame);
        self.paths.push(OpenPath::default());
        self.alpha.push(match scope {
            Scope::SoftMask { mask, .. } => mask.subtype.as_bytes() == b"Alpha",
            _ => self.in_alpha(),
        });
        self.groups.push(found);
        self.kept.push(kept);
        self.res.push(res);
        // A kept form called from a converted stream takes its colour.
        let top = if fresh
            || takes
                && frame == Frame::Unconverted
                && matches!(parent, Frame::Plain | Frame::Uncolored)
        {
            (true, true)
        } else {
            self.inherit.last().copied().unwrap_or((false, false))
        };
        self.inherit_marks.push(self.inherit.len());
        self.inherit.push(top);
        self.forms.push(matches!(scope, Scope::Form { .. }));
        if let Scope::Form { form, .. } = scope
            && self.forms.iter().filter(|f| **f).count() > self.depth_limit
        {
            let place = form.id().map_or_else(
                || "form".to_string(),
                |id| format!("obj {} {}", id.num, id.r#gen),
            );
            self.out
                .refuse(crate::code::LIMIT, "form nesting", place, Unit::None);
            return Flow::Skip;
        }
        self.tick()
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.forms.pop();
        self.settle();
        if let Some(mark) = self.last_marks.pop() {
            self.last_stack.truncate(mark);
            if let Some(last) = self.last_stack.pop() {
                (self.last, self.set, self.lost) = last;
            }
        }
        self.pending_lost = None;
        self.frames.pop();
        self.paths.pop();
        self.alpha.pop();
        self.callers.pop();
        self.groups.pop();
        self.kept.pop();
        self.res.pop();
        self.dicts.pop();
        if let Some(mark) = self.inherit_marks.pop() {
            self.inherit.truncate(mark);
        }
    }

    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.settle();
        if self.tick() == Flow::Stop {
            return Flow::Stop;
        }
        self.track_lost(op);
        let before = self.track_last(op);
        if let Some(path) = self.paths.last_mut() {
            path.operator(op.name);
        }
        self.here = Unit::at(&op.span, self.page);
        // Spot colourants: the space of the entry that the inks step replaces — without colour
        // rules in any frame; a Device alternate under a `/Default*` that the conversion changes —
        // a refusal.
        if let Some((name, key)) = self.pending_inks.take()
            && matches!(op.name, b"cs" | b"CS")
            && named(op.name, op.operands) == Some(name.as_slice())
        {
            let color = match op.name {
                b"cs" => &op.state.fill,
                _ => &op.state.stroke,
            };
            let way = self.colors.way_of(op.state);
            let space = (&color.space, color.default_in_mask());
            self.inks_space(space, key, way, place_of(&op.span));
        }
        let stream = op.span.from.stream.id();
        // A kept glyph or appearance stream: the kept frame from its first operator.
        if matches!(self.frame(), Frame::Plain | Frame::Uncolored)
            && self.out.unconverted.has(&self.here)
            && let Some(top) = self.frames.last_mut()
        {
            *top = Frame::Unconverted;
            // A glyph takes the converted caller's colour.
            if self.callers.last().is_some_and(|(_, takes)| *takes)
                && let Some(inherit) = self.inherit.last_mut()
            {
                *inherit = (true, true);
            }
        }
        match self.frame() {
            Frame::Unconverted => {
                self.out.mask_streams.insert(stream);
                self.out.foreign_streams.insert(stream);
                self.kept_color(op);
                self.mask_operator(op);
                return Flow::Continue;
            }
            Frame::Mask => {
                self.out.mask_streams.insert(stream);
                if !self.in_alpha() {
                    self.out.foreign_streams.insert(stream);
                }
                self.mask_color(op);
                self.mask_operator(op);
                return Flow::Continue;
            }
            Frame::Uncolored => {
                self.out.region_streams.insert(stream);
                return Flow::Continue;
            }
            Frame::Plain => {
                self.out.region_streams.insert(stream);
            }
        }
        let state = op.state;
        let fill = fill_operator(op.name);
        match op.name {
            b"d1" => {
                if let Some(top) = self.frames.last_mut() {
                    *top = Frame::Uncolored;
                }
            }
            b"Do" => {
                if let Some(image) = self.pending_image.take() {
                    self.out
                        .do_ways
                        .entry(image)
                        .or_insert_with(|| (state.intent.clone(), bpc_key(state.black_point)));
                }
                if let Some((form, _)) = self.pending_form.take() {
                    self.block_last();
                    let caller = crate::lexical::Caller {
                        fill: (self.colors).lexical_space(&state.fill.space, &mut self.out.work),
                        stroke: (self.colors)
                            .lexical_space(&state.stroke.space, &mut self.out.work),
                        op_fill: state.overprint.fill,
                        op_stroke: state.overprint.stroke,
                        opm: state.overprint.mode == 1,
                        bpc: bpc_key(state.black_point),
                    };
                    let intent = state.intent.as_bytes().to_vec();
                    self.after_do = Some((form, intent, self.page, caller));
                }
            }
            b"rg" | b"RG" | b"g" | b"G" | b"k" | b"K" | b"sc" | b"scn" | b"SC" | b"SCN" | b"cs"
            | b"CS" => {
                let color = if fill { &state.fill } else { &state.stroke };
                let pending = self.pending_cs.take();
                let kind = self.colors.kind(&color.space);
                if let Kind::Later(name) = kind {
                    self.out.refuse(
                        crate::code::NOT_READY,
                        name,
                        place_of(&op.span),
                        Unit::at(&op.span, self.page),
                    );
                    return Flow::Continue;
                }
                if matches!(op.name, b"cs" | b"CS")
                    && let Some((name, entry, (value, weight), id)) = pending
                    && named(op.name, op.operands) == Some(name.as_slice())
                {
                    if !self.note_setting(op.span, fill, &entry, id, (&value, weight)) {
                        return Flow::Stop;
                    }
                    match kind {
                        Kind::Translate | Kind::Identity => {
                            self.out.resources.insert(entry, value);
                        }
                        // `gray: KOnly`: the entry is written `/DeviceGray` (decision 2);
                        // one that is already `/DeviceGray` stays.
                        Kind::GrayDevice => {
                            if !is_device_gray(&value) {
                                self.out.gray_entries.insert(entry.clone());
                                self.out.resources.insert(entry, value);
                            }
                        }
                        Kind::Object => {
                            self.out
                                .spaces
                                .entry(entry)
                                .or_insert_with(|| (id, value, color.space.clone()));
                        }
                        _ => {}
                    }
                }
                let way = self.colors.way_of(state);
                if kind == Kind::Object {
                    self.note_object(&color.space, way, false, place_of(&op.span), None);
                }
                let kept = self.kept_non_cmyk();
                let edit = match rule_in(
                    self.colors,
                    op.name,
                    named(op.name, op.operands),
                    &color.space,
                    &color.components,
                    kind,
                    way,
                    kept,
                ) {
                    Ok(edit) => edit,
                    Err(message) => {
                        self.out.refuse(
                            crate::code::NOT_READY,
                            &message,
                            place_of(&op.span),
                            Unit::at(&op.span, self.page),
                        );
                        return Flow::Continue;
                    }
                };
                // The space of the caller, whose numbers may stay.
                let taken = takes_space(op.name).then(|| self.colors.stays(&color.space, kind));
                let devicen = self.visible() && matches!(kind, Kind::Translate | Kind::Identity);
                let dict = self.dicts.last().copied().flatten();
                let stored = &mut self.out.stored;
                let (key, place) = place_at(&mut self.out.places, stored, op.span, || {
                    Place::new(op.name, op.operands)
                });
                place.seen(&key, op.span, stored);
                place.set(edit, stored);
                match taken.flatten() {
                    Some(None) => place.stays = true,
                    Some(Some(n)) => {
                        let names = op.operands.iter().filter(|o| o.as_name().is_some()).count();
                        place.foreign |= enough(op.operands.len() - names, n);
                    }
                    None => {}
                }
                if devicen {
                    place.under(dict, &mut self.out.stored);
                    if let Some(before) = before {
                        self.out
                            .dn_pairs
                            .keep((SetKey(op.span), before), &mut self.out.stored);
                    }
                }
            }
            _ => {}
        }
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.tick() == Flow::Stop {
            return Flow::Stop;
        }
        if let PaintKind::Image(image) = &paint.kind
            && let Src::Value(value) = &image.dict
        {
            self.out.seen_images.extend(value.id());
        }
        self.note_lost(paint);
        if self.colors.inks.is_some() {
            self.inks_paint(paint);
        }
        if self.frame() == Frame::Mask {
            self.mask_paint(paint);
            return Flow::Continue;
        }
        if self.frame() == Frame::Unconverted {
            self.masked_objects(paint);
            return Flow::Continue;
        }
        if self.frame() != Frame::Plain {
            return Flow::Continue;
        }
        let state = paint.state;
        let at = paint.spans.last();
        // The DeviceN wrapper: the path — before the first span of the construction, text, `Do`
        // and `BI` — before the operator; the return — after the painting operator.
        //
        self.wrap = match (paint.spans.first(), at) {
            (Some(first), Some(last)) => {
                Some((first.from, last.to, self.colors.places.of(paint.resources)))
            }
            _ => None,
        };
        self.path_paint = matches!(paint.kind, PaintKind::Path { .. });
        match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => {
                if fill.is_some() {
                    self.use_color(&state.fill, state, true, at);
                }
                if *stroke {
                    self.use_color(&state.stroke, state, false, at);
                }
            }
            PaintKind::Text { .. } => {
                let render = state.text.render;
                if matches!(render, 0 | 2 | 4 | 6) {
                    self.use_color(&state.fill, state, true, at);
                }
                if matches!(render, 1 | 2 | 5 | 6) {
                    self.use_color(&state.stroke, state, false, at);
                }
            }
            PaintKind::Image(image) => match &image.space {
                Some(space) => {
                    let kind = self.colors.kind(space);
                    self.note_image(image, space, kind, Painted::State(state), at);
                }
                None if !image.masks.stencil && jpx(image) => {
                    self.note_jpx(image, Painted::State(state), at);
                }
                None => self.use_color(&state.fill, state, true, at),
            },
            PaintKind::Shading { shading, space } => {
                let shading_type = shading
                    .dict()
                    .and_then(|d| d.get(b"ShadingType"))
                    .and_then(Object::as_int)
                    .unwrap_or(0);
                let space = Arc::clone(space);
                let targets = self.shading_targets(shading, None, paint.resources);
                let way = self.colors.way_of(state);
                self.note_shading(targets, shading_type, &space, way, at);
            }
        }
        Flow::Continue
    }

    fn lookup(&mut self, lookup: &Lookup<'_>) {
        let frame = self.frame();
        self.note_called(lookup, frame);
        // The place of the value, for what is remembered of it.
        let mut at: Option<Rc<ValueAt>> = None;
        // Holders of the translatable region (copy on write). Forms count by their
        // operators.
        if matches!(frame, Frame::Plain | Frame::Uncolored)
            && let Some((value, resources)) = lookup.found
        {
            self.out.region_objs.extend(resources.id());
            let space = lookup.category == Category::ColorSpace;
            let array = match value.object() {
                Some(Object::Array(items)) if lookup.category != Category::XObject => Some(items),
                _ => None,
            };
            if lookup.category != Category::XObject {
                self.out.region_objs.extend(value.id());
            }
            if (space || array.is_some())
                && let at = at.get_or_insert_with(|| written_at(value))
                && !std::mem::replace(&mut self.out.looked(lookup.category, at).region, true)
            {
                if let Some(items) = array {
                    crate::rows::steps(items.len());
                    let named = items.iter().filter_map(Object::as_ref_id);
                    self.out.region_objs.extend(named);
                }
                if space {
                    found_space(value, |space| self.region_space(space));
                }
            }
        }
        match lookup.category {
            Category::ColorSpace => {
                // A name that was looked up and not found is also taken: a DeviceN entry does not
                // take it.
                self.out
                    .cs_names
                    .keep(lookup.name.to_vec(), &mut self.out.stored);
                let Some((value, resources)) = lookup.found else {
                    return;
                };
                let Some(dict) = self.colors.places.of(resources) else {
                    return;
                };
                let entry = (dict, Name::new(lookup.name));
                // A kept entry keeps every stream that looks it up: the next repeat.
                if frame == Frame::Plain && self.out.unconverted.has(&Unit::Entry(entry.clone())) {
                    let unit = self.here.clone();
                    self.out.pulled.insert(unit);
                }
                if matches!(frame, Frame::Mask | Frame::Unconverted) {
                    self.out.mask_dicts.insert(dict);
                    // The space object shared by a mask and a convertible one.
                    //
                    let at = at.get_or_insert_with(|| written_at(value));
                    if !std::mem::replace(&mut self.out.looked(lookup.category, at).kept, true) {
                        found_space(value, |space| self.keep_space(space));
                    }
                }
                if lookup.name.starts_with(b"Default") {
                    if frame == Frame::Uncolored {
                        return;
                    }
                    if matches!(frame, Frame::Mask | Frame::Unconverted) {
                        self.out.default_use(self.colors, entry, value).incomplete = true;
                    } else {
                        self.out.default_used(self.colors, entry, value);
                    }
                    return;
                }
                let doc = self.colors.doc;
                if frame != Frame::Uncolored
                    && let Some(inks) = self.colors.inks.as_mut()
                    && inks.output(doc, &self.colors.places, &entry).is_some()
                {
                    let keys = &mut self.colors.keys;
                    let key = crate::inks::definition_in(doc, value.clone())
                        .and_then(|definition| keys.of(doc, &definition));
                    self.pending_inks = Some((lookup.name.to_vec(), key));
                }
                if frame == Frame::Plain {
                    let at = at.get_or_insert_with(|| written_at(value));
                    let looked = self.out.looked(lookup.category, at);
                    let space = looked.space.get_or_insert_with(|| {
                        let space = value.object().cloned().unwrap_or(Object::Null);
                        let weight = weight(&space);
                        (Arc::new(space), weight)
                    });
                    let space = space.clone();
                    self.pending_cs = Some((lookup.name.to_vec(), entry, space, value.id()));
                }
            }
            Category::XObject => {
                if frame != Frame::Plain {
                    return;
                }
                self.pending_image = lookup
                    .found
                    .and_then(|(value, _)| value.id())
                    .filter(|_| lookup.found.is_some_and(|(value, _)| !is_form(value)));
                self.pending_form = lookup
                    .found
                    .and_then(|(value, _)| value.id())
                    .filter(|_| lookup.found.is_some_and(|(value, _)| is_form(value)))
                    .map(|id| (id, false));
            }
            _ => {}
        }
    }
}

/// What holds a shading: the object of the shading or the pattern, or the direct entry.
fn shading_holder<'v>(at: &ShadingAt, entry: Option<&'v Value>) -> Option<Cow<'v, Object>> {
    match at {
        ShadingAt::Object(id) | ShadingAt::Pattern(id) => Some(Cow::Owned(Object::Ref(*id))),
        ShadingAt::Entry { .. } => entry.and_then(|value| value.object().map(Cow::Borrowed)),
    }
}

/// What `read` makes of the `/ColorSpace` of an image, a shading or a type 2 pattern: no resource
/// names it, so a lookup does not see it.
pub(crate) fn held_space<T>(
    doc: &Document,
    holder: &Object,
    read: impl FnOnce(&Object) -> T,
) -> Option<T> {
    let read = std::cell::Cell::new(Some(read));
    let space = |dict: &Dict| Some(read.take()?(dict.get(b"ColorSpace")?));
    dict_in(doc, holder, |dict| {
        // `Some`: there is a shading, with a space or without one.
        let shading =
            (dict.get(b"Shading")).and_then(|held| dict_in(doc, held, |d| Some(space(d))));
        shading.unwrap_or_else(|| space(dict))
    })
}

/// What `read` finds in the dictionary that `value` is, or in that of the object it names
/// ([`dict_at`]).
fn dict_in<T>(doc: &Document, value: &Object, read: impl FnOnce(&Dict) -> Option<T>) -> Option<T> {
    match value {
        Object::Ref(id) => dict_at(doc, *id, read),
        value => read(value.as_dict()?),
    }
}

/// The colour space a lookup found, for `read`: the reference to its object, or the direct value.
fn found_space(value: &Value, read: impl FnOnce(&Object)) {
    match value.id() {
        Some(id) => read(&Object::Ref(id)),
        None => {
            if let Some(space) = value.object() {
                read(space);
            }
        }
    }
}

/// The objects of a colour space at any depth. They go into `found`; the ones that were not
/// there are the answer. An object already in `found` is not read again: whoever put it there
/// put its children too, so nothing else may write into such a set.
pub(crate) fn space_objects(
    doc: &Document,
    space: &Object,
    found: &mut BTreeSet<ObjId>,
) -> Vec<ObjId> {
    let mut new = Vec::new();
    let mut work = vec![space.clone()];
    while let Some(object) = work.pop() {
        match object {
            Object::Ref(id) => {
                if found.insert(id) {
                    new.push(id);
                    if let Ok(Some(parsed)) = doc.get(id)
                        && let Body::Object(object) = &parsed.body
                    {
                        work.push(object.clone());
                    }
                }
            }
            Object::Array(items) => work.extend(items.iter().cloned()),
            Object::Dict(dict) => work.extend(dict.iter().map(|(_, value)| value.clone())),
            _ => {}
        }
    }
    new
}

/// The refusal of painting with an inherited colour in a mask (T6).
pub(crate) const MASK_INHERITS: &str = "soft mask inherits caller's color";

/// The refusal of a colour operand in the kept frame in a space a converted caller
/// set.
const KEPT_INHERITS: &str = "kept stream inherits caller's color";

fn is_form(value: &Value) -> bool {
    value
        .stream()
        .and_then(|s| s.dict.get(b"Subtype"))
        .and_then(Object::as_name)
        .is_some_and(|n| n == b"Form")
}

/// The value holds a reference (removed by replacing the entry, item 11).
pub(crate) fn contains_ref(object: &Object) -> bool {
    match object {
        Object::Ref(_) => true,
        Object::Array(items) => items.iter().any(contains_ref),
        Object::Dict(dict) => dict.iter().any(|(_, v)| contains_ref(v)),
        _ => false,
    }
}

/// The Separation or DeviceN definition of `space`, also as the base of Indexed or a
/// pattern.
fn definition_of(space: &ColorSpace, depth: usize) -> Option<&ColorSpace> {
    match space {
        _ if depth > 8 => None,
        ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } => Some(space),
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
            definition_of(base, depth + 1)
        }
        _ => None,
    }
}

/// The map key of the Separation or DeviceN `definition` with its alternate as parsed.
fn parsed_key(definition: &ColorSpace) -> Option<ifpdf_inks::DefinitionKey> {
    let (ColorSpace::Separation {
        tint, alternate, ..
    }
    | ColorSpace::DeviceN {
        tint, alternate, ..
    }) = definition
    else {
        return None;
    };
    let record = match tint {
        Src::Value(value) => match value.id() {
            Some(id) => Object::Ref(id),
            None => value.object()?.clone(),
        },
        Src::Inline(object) => object.clone(),
    };
    ifpdf_inks::space_key(alternate, &record)
}

/// The Separation or DeviceN `definition` over the Device space of as many components as its
/// alternate has: the one a default space replaced. `None`: no Device space has so many.
fn device_definition(definition: &ColorSpace) -> Option<ColorSpace> {
    let of_file = match alternate_of(definition)?.components() {
        1 => ColorSpace::DeviceGray,
        3 => ColorSpace::DeviceRGB,
        4 => ColorSpace::DeviceCMYK,
        _ => return None,
    };
    let mut definition = definition.clone();
    if let ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } =
        &mut definition
    {
        **alternate = of_file;
    }
    Some(definition)
}

/// The alternate of a Separation or a DeviceN.
fn alternate_of(definition: &ColorSpace) -> Option<&ColorSpace> {
    match definition {
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            Some(alternate)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Header of 128 bytes: version `major`, flags `flags`, Profile ID `id`.
    fn header(major: u8, flags: u8, id: u8) -> Vec<u8> {
        let mut h = vec![0u8; 128];
        h[8] = major;
        h[44] = flags;
        h[84..100].fill(id);
        h
    }

    /// T3: for v4 with a non-zero ID, equality is by the ID (flags aside); otherwise — by bytes.
    #[test]
    fn profile_id_decides_for_v4() {
        assert!(same_profile(&header(4, 0, 7), &header(4, 1, 7)));
        assert!(!same_profile(&header(4, 0, 7), &header(4, 0, 8)));
        assert!(!same_profile(&header(4, 0, 0), &header(4, 1, 0)));
        assert!(!same_profile(&header(2, 0, 7), &header(2, 1, 7)));
        assert!(same_profile(&header(2, 1, 7), &header(2, 1, 7)));
    }

    /// What a try has is compared with what the run has at a cost of one for each context of a
    /// shading, each function looked at and each painted result, and no further than the limit.
    #[test]
    fn comparisons_count_up_to_the_limit() {
        const COUNT: usize = 40;
        let way = Way {
            intent: Intent::RelativeColorimetric,
            bpc: true,
        };
        let check = |mut run: Collected, own: &Collected, cost: u64| {
            run.work = 5;
            assert!(run.fits(own, u64::MAX));
            assert_eq!(run.work, 5 + cost);
            run.work = 5;
            assert!(run.fits(own, 5 + cost), "{cost}");
            run.work = 5;
            assert!(!run.fits(own, 5 + cost / 2), "{cost}");
            assert_eq!(run.work, 6 + cost / 2);
        };

        let at = ShadingAt::Object(ObjId { num: 9, r#gen: 0 });
        let shaded = |count: usize| {
            let mut out = Collected::default();
            let used = ShadingUse {
                contexts: vec![(way, Kind::Translate, Arc::new(ColorSpace::DeviceRGB)); count],
                places: BTreeSet::new(),
                entry: None,
                shading_type: 2,
            };
            out.shadings.insert(at.clone(), used);
            out
        };
        check(shaded(COUNT), &shaded(1), COUNT as u64);

        // Functions written directly in one object share a key: the search goes through them for one
        // at a place not met before. Here the last stands twice.
        let function = |n: usize| format!("<</FunctionType 2/Domain[0 1]/N {}>>", n + 1);
        let functions: String = (0..COUNT).chain([COUNT - 1]).map(function).collect();
        let doc = crate::calls::tests::document(&[
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[]/Count 0>>".to_string(),
            format!("[{functions}]"),
        ]);
        let list = doc.value(ObjId { num: 3, r#gen: 0 });
        let list = list.expect("read").expect("list");
        let last = COUNT - 1;
        // `results`: of the last function; the others have one each.
        let tinted = |from: usize, to: usize, results: usize| {
            let mut out = Collected::default();
            for index in from..to {
                let tint = Src::Value(list.item(index).expect("function"));
                let uses = (&mut out.functions, &mut out.function_index);
                let mut compared = Compared::new(0, u64::MAX);
                let slot = use_slot(uses.0, uses.1, &tint, &mut compared, &mut out.stored);
                let slot = slot.expect("slot");
                let space = Arc::new(ColorSpace::Separation {
                    name: Name::new(&b"Spot"[..]),
                    alternate: Box::new(ColorSpace::DeviceRGB),
                    tint,
                    cut: false,
                });
                let used = &mut out.functions[slot];
                for result in 0..if index == last { results } else { 1 } {
                    used.cache.push((way, space.clone(), None));
                    used.shown.insert(result);
                }
            }
            out
        };
        // A dictionary, an array and four numbers each, where the place is another.
        let compared = 6 * COUNT as u64 + 7;
        check(tinted(0, COUNT, 7), &tinted(COUNT, COUNT + 1, 1), compared);
        check(tinted(0, COUNT, 7), &tinted(last, COUNT, 1), 7);
    }
}

#[cfg(test)]
mod readers {
    use super::*;
    use ifpdf_content::edit::resolve;

    /// What is known of the entries of `/Colorants` tells of a damaged profile again in each round.
    ///
    #[test]
    fn a_damaged_profile_is_told_in_each_round() {
        let builtin = ifpdf_color::Profiles::builtin();
        let mut bytes = ifpdf_color::transform_api::rgb(&builtin).to_vec();
        let size = u32::try_from(bytes.len()).expect("size") + 64;
        bytes[..4].copy_from_slice(&size.to_be_bytes());
        let mut profile = format!("<</N 3/Length {}>>stream\n", bytes.len()).into_bytes();
        profile.extend(bytes);
        profile.extend(b"\nendstream");
        let tint = "<</FunctionType 2/Domain[0 1]/C0[1 1 1]/C1[1 0 0]/N 1>>";
        let space = format!("[/Separation/S[/ICCBased 3 0 R]{tint}]");
        let objects: Vec<Vec<u8>> = vec![
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            b"<</Type/Pages/Kids[]/Count 0>>".to_vec(),
            profile,
            format!("<</Colorants<</S {space}>>>>").into(),
        ];
        let bytes = ifpdf_model::Bytes::from(ifpdf_cos::testing::document(&objects));
        let doc = Document::open(bytes, &ifpdf_model::Limits::default()).expect("open");
        let value = doc.value(ObjId { num: 4, r#gen: 0 });
        let attributes = Src::Value(value.expect("read").expect("attributes"));
        let target = crate::calls::tests::target();
        let options = ifpdf_color::Options::default();
        let inks = ifpdf_content::Inks::default();
        let planes = ifpdf_color::planes(&inks, &options.limits).expect("planes");
        let converter = Converter::new(&doc, &planes, &options).expect("converter");
        let mut colors = Colors::new(&doc, &target, converter);
        let mut told = || {
            let set = colors
                .attributes(&attributes)
                .as_ref()
                .as_ref()
                .expect("read")
                .colorants;
            assert_eq!(colors.verdict(set.expect("colorants")).converted, [0]);
            colors.swap_damaged(Default::default())
        };
        let first = told();
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(told(), first);
    }

    /// The readers that lend find what `resolve` gives.
    #[test]
    fn what_is_lent_is_what_resolve_gives() {
        let names = "<</A(x)/B 2 0 R/C 3 0 R/D null/E 4 0 R/F 5 0 R/G 6 0 R/H 9 0 R/I 8 0 R>>";
        let objects: Vec<Vec<u8>> = vec![
            b"<</Type/Catalog/Pages 7 0 R>>".to_vec(),
            b"(y)".to_vec(),
            b"2 0 R".to_vec(),
            b"null".to_vec(),
            b"<</Length 1>>stream\n \nendstream".to_vec(),
            b"6 0 R".to_vec(),
            b"<</Type/Pages/Kids[]/Count 0>>".to_vec(),
            names.into(),
        ];
        let bytes = ifpdf_model::Bytes::from(ifpdf_cos::testing::document(&objects));
        let doc = Document::open(bytes, &ifpdf_model::Limits::default()).expect("open");
        let category = |reference: bool| {
            let id = ObjId { num: 8, r#gen: 0 };
            let value = match reference {
                true => Object::Ref(id),
                false => resolve(&doc, &Object::Ref(id))
                    .expect("read")
                    .expect("names"),
            };
            let mut all = Dict::default();
            all.insert(Name::new(b"K"), value);
            all
        };
        for resources in [category(true), category(false)] {
            let mut given = 0;
            let entries = resolve(&doc, resources.get(b"K").expect("K"));
            let entries = entries.expect("read").expect("entries");
            for (name, value) in entries.as_dict().expect("names").iter() {
                let want = resolve(&doc, value).ok().flatten();
                let copy = |value: &Object| Some(value.clone());
                let found = name_at(&doc, &resources, b"K", name.as_bytes(), |value| {
                    found_at(&doc, value, copy)
                });
                assert_eq!(found, want, "{name:?}");
                given += usize::from(want.is_some());
            }
            assert_eq!(given, 4);
            let none = name_at(&doc, &resources, b"K", b"Z", |_| Some(()));
            assert_eq!(none, None);
        }
    }
}
