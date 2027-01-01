//! Where the ink names live: a pass over all live objects of the document in the order of numbers.
//! It finds the container places of names: the Separation and DeviceN arrays, the dictionary keys
//! under `/Colorants`, `/MixingHints` (`/Solidities`, `/DotGain`, `/PrintingOrder`), the `/Process
//! /Components` of an NChannel, the halftones of type 5, `/SeparationInfo /DeviceColorant`. The
//! values under `/PieceInfo` and the objects reachable only through them are not read (private
//! application data).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::colorants::{Colorant, Follow, ProcessInks, colorant, nchannel};
use ifpdf_content::ink_name;
use ifpdf_cos::Entry;
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, Parsed, Value};

use crate::plan::Budget;
use crate::{Error, Warning};

/// A step of a path inside an object.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Key(Name),
    Index(usize),
}

/// Keys of a type 5 halftone that are not inks (ISO 32000-1 Table 134).
pub(crate) const HALFTONE_KEYS: &[&[u8]] = &[b"Type", b"HalftoneType", b"HalftoneName", b"Default"];
/// The key `Default` of `/Solidities` and `/DotGain` (Table 73).
pub(crate) const DEFAULT_KEY: &[&[u8]] = &[b"Default"];

/// What lies in a container.
#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    /// `[/Separation /A alt f]`: the name is element 1.
    Separation,
    /// The array of names of a DeviceN; for an NChannel, `nchannel`.
    Names { nchannel: bool },
    /// The dictionary keys are inks, except the listed ones.
    Keys(&'static [&'static [u8]]),
    /// `/PrintingOrder`: the elements are inks, a repeat after the replacement is removed.
    Order,
    /// `/Process /Components` of an NChannel: only the names of the inks `names`
    /// ([`ifpdf_content::ink_name`]) change (the spot inks of the array of names of the same
    /// NChannel), the process ones never. The set is a membership check without a pass over the
    /// list.
    Components { names: BTreeSet<Name> },
    /// The `/SeparationInfo` dictionary: the value of `/DeviceColorant` is a name or a string.
    DeviceColorant,
}

/// A name place: the holder object, the path in it, the role, the names found as they are in the
/// file, those by reference included ([`Walk::name_of`] gives the name of an element). The ink of
/// a name is [`ifpdf_content::ink_name`].
#[derive(Clone, Debug)]
pub struct Container {
    pub id: ObjId,
    pub path: Vec<Step>,
    pub role: Role,
    pub names: Vec<Name>,
    /// The order of the walk: the object number, then the order inside the object.
    pub order: (u32, usize),
    /// For a Separation, the alternate and the function (elements 2 and 3), as in the file: one
    /// shared value per definition, not a copy per ink.
    pub definition: Option<Arc<(Object, Object)>>,
    /// For `/DeviceColorant` as a string, the UTF-16BE encoding.
    pub utf16: Option<bool>,
}

/// A form with `/PieceInfo` and its own `/Resources` (R7): a part of the result of the walk
/// [`Walk::piece_forms`].
#[derive(Clone, Debug)]
pub struct PieceForm {
    pub id: ObjId,
    pub resources: Object,
}

/// A DeviceN space: the holder of the array and the path to it; an array of names by reference is
/// the object at the end of the reference. The elements are not copied (the memory of the walk):
/// the plan reads them at the holder, only for the spaces with names to remove.
#[derive(Clone, Debug)]
pub struct Space {
    pub id: ObjId,
    pub path: Vec<Step>,
    pub names: Option<ObjId>,
    /// The process components of this space: in a names array shared by several spaces a name can
    /// be an ink in one and a component in another.
    pub components: ProcessInks,
}

/// The result of the walk.
#[derive(Debug, Default)]
pub struct Walk {
    pub containers: Vec<Container>,
    /// The DeviceN spaces in the order of the walk (the removal of a plate).
    pub spaces: Vec<Space>,
    /// `/SeparationInfo /ColorSpace` by reference: the removal of a plate does not change
    /// them.
    pub separation_spaces: BTreeSet<ObjId>,
    pub warnings: Vec<Warning>,
    /// The forms with `/PieceInfo`.
    pub piece_forms: Vec<PieceForm>,
    /// The objects reachable only through `/PieceInfo`.
    pub private: BTreeSet<ObjId>,
    pub(crate) links: Links,
    /// The objects with a warning `inks.malformed`.
    pub(crate) seen: BTreeSet<ObjId>,
}

impl Walk {
    /// The name of an element `item` of a container of names, of an order, or of a Separation:
    /// direct, or at the end of a reference.
    pub fn name_of<'a>(&'a self, item: &'a Object) -> Option<&'a Name> {
        self.links.name(item)
    }
}

/// The objects that are a bare name or a bare reference (ISO 32000-2 §7.3.10): from them a
/// reference is read without a fetch.
#[derive(Debug, Default)]
pub(crate) struct Links {
    /// The objects that are a name, and the references that end at one.
    names: BTreeMap<ObjId, Value>,
    /// The inks of the objects that are a name, made once: every reference shares the bytes.
    inks: BTreeMap<ObjId, Name>,
    /// The objects that are a reference: the object at the end of the chain; `None`: it loops.
    ends: BTreeMap<ObjId, Option<ObjId>>,
}

impl Links {
    /// From the objects that are a name and the ones that are a reference with its target.
    fn new(names: BTreeMap<ObjId, Value>, references: &[(ObjId, ObjId)]) -> Links {
        let ink = |value: &Value| match value.object() {
            Some(Object::Name(name)) => Some(ink_name(name)),
            _ => None,
        };
        let inks = names.iter();
        let mut links = Links {
            inks: inks.filter_map(|(id, v)| Some((*id, ink(v)?))).collect(),
            names,
            ends: references.iter().map(|(id, _)| (*id, None)).collect(),
        };
        let mut back: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
        let mut settled: Vec<(ObjId, ObjId)> = Vec::new();
        for &(id, target) in references {
            match links.ends.contains_key(&target) {
                true => back.entry(target).or_default().push(id),
                false => settled.push((id, target)),
            }
        }
        while let Some((id, end)) = settled.pop() {
            links.ends.insert(id, Some(end));
            if let Some(name) = links.names.get(&end).cloned() {
                links.names.insert(id, name);
            }
            settled.extend(back.remove(&id).into_iter().flatten().map(|id| (id, end)));
        }
        links
    }

    /// The object at the end of the reference `id`; `None`: the chain loops.
    pub(crate) fn end(&self, id: ObjId) -> Option<ObjId> {
        self.ends.get(&id).copied().unwrap_or(Some(id))
    }

    /// The name `item`, direct or by reference.
    pub(crate) fn name<'a>(&'a self, item: &'a Object) -> Option<&'a Name> {
        let object = match item {
            Object::Ref(id) => self.names.get(id)?.object()?,
            direct => direct,
        };
        match object {
            Object::Name(name) => Some(name),
            _ => None,
        }
    }

    /// The colorant name `item`; the bytes read and copied go to `budget` ([`Links::ink`]).
    pub(crate) fn colorant(
        &self,
        item: &Object,
        budget: &mut Budget,
    ) -> Result<Option<Colorant>, Error> {
        colorant(
            item,
            &mut Names {
                links: self,
                budget,
            },
        )
    }

    /// [`Follow::ink`]: the kept ink of a name object, else one made here. The name is charged by
    /// its length ([`Budget::name`]): the sets and the places compare it; the bytes of an ink made
    /// here, that is, of a direct name that byte 0 cuts, are charged in full.
    fn ink(
        &self,
        name: &Name,
        reference: Option<ObjId>,
        budget: &mut Budget,
    ) -> Result<Name, Error> {
        budget.name(name.as_bytes())?;
        let kept = reference
            .and_then(|id| self.end(id))
            .and_then(|end| self.inks.get(&end));
        if let Some(ink) = kept {
            return Ok(ink.clone());
        }
        let ink = ink_name(name);
        if !ink.shares(name) {
            budget.spend(ink.as_bytes().len())?;
        }
        Ok(ink)
    }
}

/// The reading of a colorant name: a reference that ends at no name gives nothing.
struct Names<'a> {
    links: &'a Links,
    budget: &'a mut Budget,
}

impl Follow for Names<'_> {
    type Error = Error;

    fn end(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        Ok(self.links.names.get(&id).cloned())
    }

    fn ink(&mut self, name: &Name, reference: Option<ObjId>) -> Result<Name, Error> {
        self.links.ink(name, reference, self.budget)
    }
}

/// The warnings `inks.malformed`, one per object.
#[derive(Default)]
pub(crate) struct Faults {
    pub(crate) seen: BTreeSet<ObjId>,
    pub(crate) warnings: Vec<Warning>,
}

impl Faults {
    fn add(&mut self, id: ObjId, what: &str) {
        if self.seen.insert(id) {
            self.warnings.push(Warning {
                object: None,
                code: "inks.malformed",
                text: format!("object {} {}: {what}", id.num, id.r#gen),
            });
        }
    }

    fn unreadable(&mut self, id: ObjId, error: &ifpdf_model::Error) {
        let what = format!("object is unreadable ({}) is not edited", error.code());
        self.add(id, &what);
    }

    fn looped(&mut self, id: ObjId) {
        self.add(id, "a reference chain that loops is not edited");
    }
}

/// The objects read by reference, with the sum of their items: at most `Limits::cache_items` of
/// the document, as its own cache. What does not fit beside the objects held lets them go; an
/// object let go is read and charged again.
#[derive(Default)]
pub(crate) struct Values {
    held: BTreeMap<ObjId, Option<Value>>,
    items: usize,
}

impl Values {
    fn keep(&mut self, id: ObjId, value: &Option<Value>, items: usize, most: usize) {
        // As the document's cache weighs a value without items.
        let items = items.max(1);
        if items > most {
            return;
        }
        if items > most.saturating_sub(self.items) {
            *self = Values::default();
        }
        self.items += items;
        self.held.insert(id, value.clone());
    }
}

/// The reading of references by the walk and by the conversion, once per object held ([`Values`]):
/// the elements of an object go to the work budget; a loop or an unreadable object is the warning
/// `inks.malformed` and no value.
pub(crate) struct Source<'a> {
    pub(crate) doc: &'a Document,
    pub(crate) links: &'a Links,
    pub(crate) budget: &'a mut Budget,
    pub(crate) faults: &'a mut Faults,
    pub(crate) values: &'a mut Values,
}

impl Source<'_> {
    /// [`Links::end`]; a loop is a warning.
    pub(crate) fn at(&mut self, id: ObjId) -> Option<ObjId> {
        let end = self.links.end(id);
        if end.is_none() {
            self.faults.looped(id);
        }
        end
    }
}

impl Follow for Source<'_> {
    type Error = Error;

    fn end(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        if let Some(name) = self.links.names.get(&id) {
            return Ok(Some(name.clone()));
        }
        let Some(end) = self.at(id) else {
            return Ok(None);
        };
        if let Some(known) = self.values.held.get(&end) {
            self.budget.spend(1)?;
            return Ok(known.clone());
        }
        let found = self.doc.get(end).and_then(|parsed| match parsed {
            Some(parsed) => Ok(self.doc.value(end)?.map(|value| (parsed.items, value))),
            None => Ok(None),
        });
        let (items, found) = match found {
            Ok(Some((items, value))) => {
                self.budget.spend(items)?;
                (items, Some(value))
            }
            Ok(None) => (0, None),
            Err(error) => {
                self.faults.unreadable(end, &error);
                (0, None)
            }
        };
        let most = self.doc.store().limits().cache_items;
        self.values.keep(end, &found, items, most);
        Ok(found)
    }

    fn ink(&mut self, name: &Name, reference: Option<ObjId>) -> Result<Name, Error> {
        self.links.ink(name, reference, self.budget)
    }
}

/// The [`ProcessInks`] of DeviceN attributes, read once per object of the attributes, of their
/// `/Process` and of its `/Components`.
#[derive(Default)]
pub(crate) struct Components {
    attributes: BTreeMap<ObjId, ProcessInks>,
    process: BTreeMap<ObjId, ProcessInks>,
    lists: BTreeMap<ObjId, ProcessInks>,
}

impl Components {
    /// The components of the attributes `attributes` as they stand (element 4 of a DeviceN); their
    /// names are charged ([`Budget::name`]) each time, as every reader compares them.
    pub(crate) fn of(
        &mut self,
        attributes: &Object,
        source: &mut Source<'_>,
    ) -> Result<ProcessInks, Error> {
        source.budget.spend(1)?;
        let found = self.read(attributes, source)?;
        charged(found, source)
    }

    /// [`Components::of`] of the attributes dictionary `dict`.
    fn of_dict(&mut self, dict: &Dict, source: &mut Source<'_>) -> Result<ProcessInks, Error> {
        let found = self.read_dict(dict, source)?;
        charged(found, source)
    }

    fn read(&mut self, attributes: &Object, source: &mut Source<'_>) -> Result<ProcessInks, Error> {
        match attributes {
            Object::Dict(dict) => self.read_dict(dict, source),
            Object::Ref(id) => {
                let Some(end) = source.at(*id) else {
                    return Ok(ProcessInks::default());
                };
                if let Some(known) = self.attributes.get(&end) {
                    return Ok(known.clone());
                }
                let found = match source.end(end)?.as_ref().and_then(Value::dict) {
                    Some(dict) => self.read_dict(dict, source)?,
                    None => ProcessInks::default(),
                };
                self.attributes.insert(end, found.clone());
                Ok(found)
            }
            _ => Ok(ProcessInks::default()),
        }
    }

    fn read_dict(&mut self, dict: &Dict, source: &mut Source<'_>) -> Result<ProcessInks, Error> {
        let Some(process) = dict.get(b"Process") else {
            return Ok(ProcessInks::default());
        };
        if !nchannel(dict, source)? {
            return Ok(ProcessInks::default());
        }
        let lists = &mut self.lists;
        once(&mut self.process, process, source, |process, source| {
            ProcessInks::of_process(process, source, |list, source| {
                once(lists, list, source, ProcessInks::of_components)
            })
        })
    }
}

/// The components `found`, their names charged ([`Budget::name`]).
fn charged(found: ProcessInks, source: &mut Source<'_>) -> Result<ProcessInks, Error> {
    for ink in found.inks() {
        source.budget.name(ink.as_bytes())?;
    }
    Ok(found)
}

/// What `read` gives for `value`, once per object at the end of its reference.
fn once<'a>(
    kept: &mut BTreeMap<ObjId, ProcessInks>,
    value: &Object,
    source: &mut Source<'a>,
    read: impl FnOnce(&Object, &mut Source<'a>) -> Result<ProcessInks, Error>,
) -> Result<ProcessInks, Error> {
    let Object::Ref(id) = value else {
        return read(value, source);
    };
    let Some(end) = source.at(*id) else {
        return Ok(ProcessInks::default());
    };
    if let Some(known) = kept.get(&end) {
        source.budget.spend(1)?;
        return Ok(known.clone());
    }
    let found = read(value, source)?;
    kept.insert(end, found.clone());
    Ok(found)
}

/// Live objects of the document by number: records of the source (direct and members of `/ObjStm`)
/// and edits of the change layer (new, changed; freed — dropped).
pub(crate) fn live(doc: &Document) -> Result<Vec<ObjId>, Error> {
    let mut ids: BTreeMap<u32, ObjId> = BTreeMap::new();
    if let Some(file) = doc.store().file() {
        for (&number, entry) in &file.index().entries {
            match entry {
                Entry::Direct { r#gen, .. } => {
                    ids.insert(number, ObjId::new(number, *r#gen));
                }
                Entry::Packed { .. } => {
                    ids.insert(number, ObjId::new(number, 0));
                }
                _ => {}
            }
        }
    }
    for id in doc.store().changed().collect::<Vec<_>>() {
        match doc.get(id)? {
            Some(_) => {
                ids.insert(id.num, id);
            }
            None => {
                ids.remove(&id.num);
            }
        }
    }
    Ok(ids.into_values().collect())
}

/// References of a value: outside the values of `/PieceInfo` and inside them.
fn references(object: &Object, inside: bool, out: &mut Vec<ObjId>, piece: &mut Vec<ObjId>) {
    match object {
        Object::Ref(id) => match inside {
            true => piece.push(*id),
            false => out.push(*id),
        },
        Object::Array(items) => {
            for item in items {
                references(item, inside, out, piece);
            }
        }
        Object::Dict(dict) => dict_references(dict, inside, out, piece),
        _ => {}
    }
}

fn dict_references(dict: &Dict, inside: bool, out: &mut Vec<ObjId>, piece: &mut Vec<ObjId>) {
    for (key, value) in dict.iter() {
        let inner = inside || key.as_bytes() == b"PieceInfo";
        references(value, inner, out, piece);
    }
}

/// Private data (like `piece_private` of `census.py`): C — the closure over all references from the
/// values of `/PieceInfo`; L — the closure over references outside `/PieceInfo` from objects not in
/// C and from `/Root` and `/Info` of the trailer; private — C − L. An unreadable object — without
/// references (the walk gives the warning). The same pass collects the [`Links`].
fn private(doc: &Document, ids: &[ObjId]) -> Result<(BTreeSet<ObjId>, Links), Error> {
    let known: BTreeMap<u32, ObjId> = ids.iter().map(|id| (id.num, *id)).collect();
    let mut outside: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
    let mut all: BTreeMap<ObjId, Vec<ObjId>> = BTreeMap::new();
    let mut start = Vec::new();
    let (mut names, mut bare) = (BTreeMap::new(), Vec::new());
    for &id in ids {
        let Ok(Some(parsed)) = doc.get(id) else {
            continue;
        };
        match &parsed.body {
            Body::Object(Object::Name(_)) => names.extend(doc.value(id)?.map(|name| (id, name))),
            Body::Object(Object::Ref(target)) => bare.push((id, *target)),
            _ => {}
        }
        let (mut out, mut piece) = (Vec::new(), Vec::new());
        match &parsed.body {
            Body::Object(object) => references(object, false, &mut out, &mut piece),
            Body::Stream(stream) => dict_references(&stream.dict, false, &mut out, &mut piece),
        }
        start.extend(piece.iter().copied());
        let mut every = out.clone();
        every.extend(piece);
        outside.insert(id, out);
        all.insert(id, every);
    }
    let links = Links::new(names, &bare);
    if start.is_empty() {
        return Ok((BTreeSet::new(), links));
    }
    let live = |id: &ObjId| known.get(&id.num) == Some(id);
    let closure = |from: Vec<ObjId>, edges: &BTreeMap<ObjId, Vec<ObjId>>| {
        let mut seen = BTreeSet::new();
        let mut stack = from;
        while let Some(id) = stack.pop() {
            if !live(&id) || !seen.insert(id) {
                continue;
            }
            if let Some(next) = edges.get(&id) {
                stack.extend(next.iter().copied());
            }
        }
        seen
    };
    let reached = closure(start, &all);
    let mut roots: Vec<ObjId> = ids
        .iter()
        .copied()
        .filter(|id| !reached.contains(id))
        .collect();
    // `/Root` and `/Info` of the trailer are always public: a reference from `/PieceInfo` to the
    // catalog does not make the document private.
    let trailer = doc.store().trailer();
    roots.extend(
        [&b"Root"[..], b"Info"]
            .iter()
            .filter_map(|key| trailer.get(key).and_then(Object::as_ref_id)),
    );
    // An `/Info` in the trailer itself is as public.
    if let (None, Some(info)) = (doc.info_id(), doc.info()) {
        dict_references(info, false, &mut roots, &mut Vec::new());
    }
    let public = closure(roots, &outside);
    Ok((reached.difference(&public).copied().collect(), links))
}

/// The walk: the name containers of all live objects, except the private ones. The reference
/// resolutions of the places (the attributes and the DeviceN names, `/Process /Components`,
/// `/MixingHints`, the objects by reference) go once per `ObjId`, the elements read go into the
/// shared work budget `budget`.
pub fn walk(doc: &Document, budget: &mut Budget) -> Result<Walk, Error> {
    let ids = live(doc)?;
    let (private, links) = private(doc, &ids)?;
    let mut walker = Walker {
        doc,
        walk: Walk::default(),
        links,
        pending: Vec::new(),
        sequence: 0,
        faults: Faults::default(),
        values: Values::default(),
        budget,
        strings: BTreeMap::new(),
        nchannel: BTreeMap::new(),
        names: BTreeMap::new(),
        located: BTreeMap::new(),
        components: BTreeMap::new(),
        spots: BTreeSet::new(),
        inks: Components::default(),
        hints: BTreeMap::new(),
        readers: BTreeMap::new(),
        entries: BTreeMap::new(),
        dropped: BTreeMap::new(),
    };
    for &id in &ids {
        if private.contains(&id) {
            continue;
        }
        // An unreadable object is a warning, the walk goes on (R3, the four-case rule).
        //
        let Some(parsed) = walker.fetch_live(id) else {
            continue;
        };
        walker.sequence = 0;
        let mut path = Vec::new();
        match &parsed.body {
            Body::Object(object) => walker.visit(id, &mut path, object)?,
            Body::Stream(stream) => {
                let dict = &stream.dict;
                if dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Form")
                    && dict.contains_key(b"PieceInfo")
                    && let Some(resources) = dict.get(b"Resources")
                {
                    walker.walk.piece_forms.push(PieceForm {
                        id,
                        resources: resources.clone(),
                    });
                }
                walker.dict(id, &mut path, dict)?;
            }
        }
    }
    // The places by reference, when all their readers are known: the hints dictionaries first,
    // their members take what the dictionary settled on.
    for (id, inks) in std::mem::take(&mut walker.hints) {
        let Some(parsed) = walker.fetch(id)? else {
            continue;
        };
        walker.sequence = 0;
        if let Body::Object(Object::Dict(hints)) = &parsed.body {
            walker.hint_places(id, &[], hints, &inks)?;
        }
    }
    // Roles of objects by reference: an array of names, a `/Colorants` dictionary, etc.
    let pending = std::mem::take(&mut walker.pending);
    let mut done = BTreeSet::new();
    for (id, role) in pending {
        walker.budget.spend(1)?;
        if private.contains(&id) || !done.insert((id, format!("{role:?}"))) {
            continue;
        }
        let Some(parsed) = walker.fetch(id)? else {
            continue;
        };
        let Body::Object(object) = &parsed.body else {
            continue;
        };
        walker.sequence = 0;
        let inks = walker.readers.get(&id).cloned().unwrap_or_default();
        walker.place(id, Vec::new(), object, role, &inks)?;
    }
    walker.push_components()?;
    walker.drop_entries(&ids)?;
    let mut walk = walker.walk;
    walk.warnings = walker.faults.warnings;
    walk.seen = walker.faults.seen;
    walk.links = walker.links;
    // One place — one container (a place can be found by the walk, by a reference and in two
    // roles): an edit by the final name map goes once.
    walk.containers
        .sort_by(|a, b| (a.id.num, &a.path, a.order).cmp(&(b.id.num, &b.path, b.order)));
    walk.containers = collapse(std::mem::take(&mut walk.containers));
    walk.containers.sort_by_key(|container| container.order);
    walk.private = private;
    Ok(walk)
}

/// Containers of one place (object and path; on input — in a row, in walk order) — into one: the
/// role `Names` stays (for a DeviceN names array all names are edited; the NChannel flag — from any
/// of them), otherwise — the first in walk order.
fn collapse(containers: Vec<Container>) -> Vec<Container> {
    let mut out: Vec<Container> = Vec::with_capacity(containers.len());
    for container in containers {
        let Some(last) = out
            .last_mut()
            .filter(|last| last.id == container.id && last.path == container.path)
        else {
            out.push(container);
            continue;
        };
        match (&mut last.role, &container.role) {
            (Role::Names { nchannel }, Role::Names { nchannel: other }) => *nchannel |= *other,
            (Role::Names { .. }, _) => {}
            (_, Role::Names { .. }) => {
                let order = last.order;
                *last = container;
                last.order = order;
            }
            _ => {}
        }
    }
    out
}

/// The `/Process /Components` array of an NChannel: the holder, the path in it, the names of the
/// array and their inks.
#[derive(Debug)]
struct Located {
    holder: ObjId,
    at: Vec<Step>,
    list: Vec<Colorant>,
    set: BTreeSet<Name>,
}

/// Path keys from the NChannel attributes to the array of process components.
const COMPONENTS: &[&[u8]] = &[b"Process", b"Components"];

/// Place of a container: holder object and path in it.
type Place = (ObjId, Vec<Step>);

/// A `/Process /Components` place shared by several NChannels: the union of their spot inks.
struct Spots {
    found: Arc<Located>,
    inks: BTreeSet<Name>,
    order: (u32, usize),
}

struct Walker<'d, 'b> {
    doc: &'d Document,
    walk: Walk,
    links: Links,
    /// Objects by reference and their role: parsed after the walk.
    pending: Vec<(ObjId, Role)>,
    /// Order inside an object.
    sequence: usize,
    faults: Faults,
    /// The objects read by reference.
    values: Values,
    /// The common work budget of the plan: elements of the resolved objects and cache hits.
    budget: &'b mut Budget,
    /// The names of the `/DeviceColorant` strings by `ObjId` ([`string_name`]).
    strings: BTreeMap<ObjId, Option<(Name, Option<bool>)>>,
    /// NChannel flag of an attributes dictionary by `ObjId`.
    nchannel: BTreeMap<ObjId, bool>,
    /// Inks of a DeviceN names array by `ObjId` (read for NChannel only).
    names: BTreeMap<ObjId, Arc<BTreeSet<Name>>>,
    /// `/Process /Components` array by (`ObjId`, number of remaining path keys).
    located: BTreeMap<(ObjId, usize), Option<Arc<Located>>>,
    components: BTreeMap<Place, Spots>,
    /// Accounted readers of a `/Components` place: the names array by reference, and whether the
    /// first four components are process inks.
    spots: BTreeSet<(ObjId, Vec<Step>, ObjId, bool)>,
    inks: Components,
    /// `/MixingHints` by reference and the components of all the dictionaries that hold it.
    hints: BTreeMap<ObjId, ProcessInks>,
    /// The components all the readers of a place by reference have (ISO 32000-2 §8.6.6.5: a
    /// colorant outside the process dictionary is spot).
    readers: BTreeMap<ObjId, ProcessInks>,
    /// The direct `/Colorants` entries of components: "shall be ignored" (§8.6.6.5), so their
    /// Separation is no place of an ink.
    entries: BTreeMap<ObjId, BTreeSet<Vec<Step>>>,
    /// The same by reference: the object and the number of such entries.
    dropped: BTreeMap<ObjId, usize>,
}

/// Adds a reader with the components `inks` to the place `id`.
fn read_by(readers: &mut BTreeMap<ObjId, ProcessInks>, id: ObjId, inks: &ProcessInks) {
    readers
        .entry(id)
        .and_modify(|all| *all = all.both(inks))
        .or_insert_with(|| inks.clone());
}

impl Walker<'_, '_> {
    fn visit(&mut self, id: ObjId, path: &mut Vec<Step>, object: &Object) -> Result<(), Error> {
        match object {
            Object::Array(items) => {
                self.array(id, path, items)?;
                for (index, item) in items.iter().enumerate() {
                    path.push(Step::Index(index));
                    self.visit(id, path, item)?;
                    path.pop();
                }
            }
            Object::Dict(dict) => self.dict(id, path, dict)?,
            _ => {}
        }
        Ok(())
    }

    fn malformed(&mut self, id: ObjId, what: &str) {
        self.faults.add(id, &format!("{what} is not edited"));
    }

    fn source(&mut self) -> Source<'_> {
        Source {
            doc: self.doc,
            links: &self.links,
            budget: self.budget,
            faults: &mut self.faults,
            values: &mut self.values,
        }
    }

    fn next(&mut self) -> usize {
        self.sequence += 1;
        self.sequence
    }

    /// An object by reference (without a copy); the elements go to the work budget. An unreadable
    /// one — the warning `inks.malformed` and `None`.
    fn fetch(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        let parsed = match self.doc.get(id) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.faults.unreadable(id, &error);
                return Ok(None);
            }
        };
        if let Some(parsed) = &parsed {
            self.budget.spend(parsed.items)?;
        }
        Ok(parsed)
    }

    /// A live object of the walk (without a budget: the walk goes once over each).
    fn fetch_live(&mut self, id: ObjId) -> Option<Arc<Parsed>> {
        match self.doc.get(id) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.faults.unreadable(id, &error);
                None
            }
        }
    }

    /// An array: Separation or DeviceN. The parse reads a space by index, so what follows the last
    /// element it needs is ignored.
    fn array(&mut self, id: ObjId, path: &[Step], items: &[Object]) -> Result<(), Error> {
        let family = items.first().and_then(|family| self.links.name(family));
        match family.map(Name::as_bytes) {
            Some(b"Separation") => {
                let name = match items.get(1) {
                    Some(name) => self.links.colorant(name, self.budget)?,
                    None => None,
                };
                let (Some(name), [_, _, alternate, tint, rest @ ..]) = (name, items) else {
                    self.malformed(id, "/Separation array is not of four elements with a name");
                    return Ok(());
                };
                if !rest.is_empty() {
                    let what =
                        "/Separation array is longer than four elements: the rest is ignored";
                    self.faults.add(id, what);
                }
                let order = (id.num, self.next());
                self.walk.containers.push(Container {
                    id,
                    path: path.to_vec(),
                    role: Role::Separation,
                    names: vec![name.written],
                    order,
                    definition: Some(Arc::new((alternate.clone(), tint.clone()))),
                    utf16: None,
                });
            }
            Some(b"DeviceN") => {
                let [_, names, _, _, rest @ ..] = items else {
                    self.malformed(id, "/DeviceN array is not of four to five elements");
                    return Ok(());
                };
                if rest.len() > 1 {
                    let what = "/DeviceN array is longer than five elements: the rest is ignored";
                    self.faults.add(id, what);
                }
                let attributes = rest.first();
                let nchannel = match attributes {
                    Some(attributes) => self.nchannel(attributes)?,
                    None => false,
                };
                // Names at a `/Components` place of a CMYK `/Process` are process components, not
                // inks (ISO 32000-2 §8.6.6.5).
                let components = match attributes {
                    Some(attributes) if nchannel => self.process_inks(attributes)?,
                    _ => ProcessInks::default(),
                };
                self.walk.spaces.push(Space {
                    id,
                    path: path.to_vec(),
                    names: match names {
                        Object::Ref(target) => Some(self.links.end(*target).unwrap_or(*target)),
                        _ => None,
                    },
                    components: components.clone(),
                });
                let mut names_path = path.to_vec();
                names_path.push(Step::Index(1));
                self.assign(id, names_path, names, Role::Names { nchannel }, &components)?;
                // Names and `/Process /Components` are needed only for an NChannel.
                if nchannel && let Some(attributes) = attributes {
                    let mut at = path.to_vec();
                    at.push(Step::Index(4));
                    if let Some(found) = self.locate(id, at, attributes, COMPONENTS)? {
                        self.components(&found, names, &components)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn process_inks(&mut self, attributes: &Object) -> Result<ProcessInks, Error> {
        let mut source = Source {
            doc: self.doc,
            links: &self.links,
            budget: self.budget,
            faults: &mut self.faults,
            values: &mut self.values,
        };
        self.inks.of(attributes, &mut source)
    }

    /// NChannel flag of the attributes; by reference — once per `ObjId`.
    fn nchannel(&mut self, attributes: &Object) -> Result<bool, Error> {
        let target = match attributes {
            Object::Ref(target) => *target,
            Object::Dict(dict) => return nchannel(dict, &mut self.source()),
            _ => return Ok(false),
        };
        let Some(end) = self.source().at(target) else {
            return Ok(false);
        };
        if let Some(&known) = self.nchannel.get(&end) {
            self.budget.spend(1)?;
            return Ok(known);
        }
        let mut source = self.source();
        let found = match source.end(end)?.as_ref().and_then(Value::dict) {
            Some(dict) => nchannel(dict, &mut source)?,
            None => false,
        };
        self.nchannel.insert(end, found);
        Ok(found)
    }

    /// [`string_name`] of the object at the end of the reference `target`: decoded once per object,
    /// however many pages name it; the places share the name.
    fn device_colorant(&mut self, target: ObjId) -> Result<Option<(Name, Option<bool>)>, Error> {
        let Some(end) = self.source().at(target) else {
            return Ok(None);
        };
        self.budget.spend(1)?;
        if let Some(known) = self.strings.get(&end) {
            return Ok(known.clone());
        }
        let value = self.source().end(end)?;
        let found = value.as_ref().and_then(Value::object).and_then(string_name);
        self.strings.insert(end, found.clone());
        Ok(found)
    }

    /// The colorant names among the elements `list`.
    fn colorants(&mut self, list: &[Object]) -> Result<Vec<Colorant>, Error> {
        let names = list.iter();
        names
            .filter_map(|item| self.links.colorant(item, self.budget).transpose())
            .collect()
    }

    /// Inks of a DeviceN names array; by reference — once per `ObjId`.
    fn names(&mut self, object: &Object) -> Result<Arc<BTreeSet<Name>>, Error> {
        let inks = |walker: &mut Self, list: &[Object]| -> Result<Arc<BTreeSet<Name>>, Error> {
            let names = walker.colorants(list)?.into_iter();
            Ok(Arc::new(names.map(|name| name.ink).collect()))
        };
        let target = match object {
            Object::Ref(target) => *target,
            Object::Array(list) => {
                self.budget.spend(list.len())?;
                return inks(self, list);
            }
            _ => return Ok(Arc::default()),
        };
        let Some(end) = self.source().at(target) else {
            return Ok(Arc::default());
        };
        if let Some(known) = self.names.get(&end) {
            self.budget.spend(1)?;
            return Ok(Arc::clone(known));
        }
        let found = match self.source().end(end)?.as_ref().and_then(Value::object) {
            Some(Object::Array(list)) => inks(self, list)?,
            _ => Arc::default(),
        };
        self.names.insert(end, Arc::clone(&found));
        Ok(found)
    }

    /// The array by the key path `keys` from the value `value` (holder `holder`, path `at`): a
    /// reference changes the holder; the answer by reference — once per (`ObjId`, remaining path).
    fn locate(
        &mut self,
        holder: ObjId,
        at: Vec<Step>,
        value: &Object,
        keys: &[&[u8]],
    ) -> Result<Option<Arc<Located>>, Error> {
        let Object::Ref(target) = value else {
            return self.locate_in(holder, at, value, keys);
        };
        let Some(end) = self.source().at(*target) else {
            return Ok(None);
        };
        let key = (end, keys.len());
        if let Some(known) = self.located.get(&key) {
            self.budget.spend(1)?;
            return Ok(known.clone());
        }
        let found = match self.source().end(end)? {
            Some(value) => match (value.object(), value.dict()) {
                (Some(object), _) => self.locate_in(end, Vec::new(), object, keys)?,
                (None, Some(dict)) => self.locate_key(end, Vec::new(), dict, keys)?,
                (None, None) => None,
            },
            None => None,
        };
        self.located.insert(key, found.clone());
        Ok(found)
    }

    fn locate_in(
        &mut self,
        holder: ObjId,
        at: Vec<Step>,
        object: &Object,
        keys: &[&[u8]],
    ) -> Result<Option<Arc<Located>>, Error> {
        match object {
            Object::Dict(dict) => self.locate_key(holder, at, dict, keys),
            Object::Array(list) if keys.is_empty() => {
                self.budget.spend(list.len())?;
                let list = self.colorants(list)?;
                Ok(Some(Arc::new(Located {
                    holder,
                    at,
                    set: list.iter().map(|name| name.ink.clone()).collect(),
                    list,
                })))
            }
            _ => Ok(None),
        }
    }

    fn locate_key(
        &mut self,
        holder: ObjId,
        mut at: Vec<Step>,
        dict: &Dict,
        keys: &[&[u8]],
    ) -> Result<Option<Arc<Located>>, Error> {
        let Some((key, rest)) = keys.split_first() else {
            return Ok(None);
        };
        match dict.get(key) {
            Some(child @ Object::Ref(_)) => self.locate(holder, at, child, rest),
            Some(child) => {
                at.push(Step::Key(Name::new(*key)));
                self.locate_in(holder, at, child, rest)
            }
            None => Ok(None),
        }
    }

    /// `/Process /Components` of an NChannel: only the spot inks of the names array `names` of this
    /// NChannel are changed. A place shared by several NChannel is one container with the union.
    fn components(
        &mut self,
        found: &Arc<Located>,
        names: &Object,
        process: &ProcessInks,
    ) -> Result<(), Error> {
        let place = (found.holder, found.at.clone());
        if let Object::Ref(list) = names {
            let list = self.links.end(*list).unwrap_or(*list);
            let reader = (found.holder, found.at.clone(), list, process.is_empty());
            if !self.spots.insert(reader) {
                self.budget.spend(1)?;
                return Ok(());
            }
        }
        let names = self.names(names)?;
        // Intersection — by walking the smaller set.
        let (small, large) = match names.len() <= found.set.len() {
            true => (&*names, &found.set),
            false => (&found.set, &*names),
        };
        self.budget.spend(small.len())?;
        for ink in small {
            self.budget.name(ink.as_bytes())?;
        }
        let spots = small.iter().filter(|ink| {
            !ifpdf_content::process(ink.as_bytes())
                && process.plane(ink).is_none()
                && large.contains(*ink)
        });
        let order = match self.components.contains_key(&place) {
            true => (0, 0),
            false => (found.holder.num, self.next()),
        };
        let shared = self.components.entry(place).or_insert_with(|| Spots {
            found: Arc::clone(found),
            inks: BTreeSet::new(),
            order,
        });
        shared.inks.extend(spots.cloned());
        Ok(())
    }

    /// The containers of the `/Process /Components` places.
    fn push_components(&mut self) -> Result<(), Error> {
        for ((id, path), Spots { found, inks, order }) in std::mem::take(&mut self.components) {
            self.budget.spend(found.list.len())?;
            let names = found.list.iter().filter(|name| inks.contains(&name.ink));
            self.walk.containers.push(Container {
                id,
                path,
                names: names.map(|name| name.written.clone()).collect(),
                role: Role::Components { names: inks },
                order,
                definition: None,
                utf16: None,
            });
        }
        Ok(())
    }

    /// The Separation of the ignored `/Colorants` entries is no place of an ink. An object by
    /// reference may also be a resource: it leaves only if every reference to it is such an entry.
    fn drop_entries(&mut self, ids: &[ObjId]) -> Result<(), Error> {
        let (entries, mut dropped) = (&self.entries, std::mem::take(&mut self.dropped));
        if !dropped.is_empty() {
            for &id in ids {
                let Ok(Some(parsed)) = self.doc.get(id) else {
                    continue;
                };
                self.budget.spend(1)?;
                let (mut out, mut piece) = (Vec::new(), Vec::new());
                match &parsed.body {
                    Body::Object(object) => references(object, false, &mut out, &mut piece),
                    Body::Stream(stream) => {
                        dict_references(&stream.dict, false, &mut out, &mut piece);
                    }
                }
                // Down to 0 where the entries are all; below, `usize::MAX` marks another one.
                for id in out.iter().chain(&piece) {
                    if let Some(left) = dropped.get_mut(id) {
                        *left = left.checked_sub(1).unwrap_or(usize::MAX);
                    }
                }
            }
        }
        if entries.is_empty() && dropped.is_empty() {
            return Ok(());
        }
        self.budget.spend(self.walk.containers.len())?;
        self.walk.containers.retain(|container| {
            let direct = entries
                .get(&container.id)
                .is_some_and(|places| places.contains(container.path.as_slice()));
            let alone = container.path.is_empty() && dropped.get(&container.id) == Some(&0);
            container.role != Role::Separation || !(direct || alone)
        });
        Ok(())
    }

    /// A dictionary: the keys `/Colorants`, `/MixingHints`, `/SeparationInfo`, a type 5 halftone;
    /// then the values, except `/PieceInfo`.
    fn dict(&mut self, id: ObjId, path: &mut Vec<Step>, dict: &Dict) -> Result<(), Error> {
        if dict.get(b"HalftoneType").and_then(Object::as_int) == Some(5) {
            let names = keys_of(dict, HALFTONE_KEYS);
            self.push(id, path.clone(), Role::Keys(HALFTONE_KEYS), names, None);
        }
        // The readers of the two places are the dictionaries that hold the key, each with its own
        // components.
        let inks = match dict.contains_key(b"Colorants") || dict.contains_key(b"MixingHints") {
            true => self.dict_inks(id, path, dict)?,
            false => ProcessInks::default(),
        };
        for (key, value) in dict.iter() {
            let mut child = path.clone();
            child.push(Step::Key(key.clone()));
            match key.as_bytes() {
                b"Colorants" => self.assign(id, child, value, Role::Keys(&[]), &inks)?,
                b"SeparationInfo" => {
                    let none = ProcessInks::default();
                    self.assign(id, child, value, Role::DeviceColorant, &none)?;
                }
                b"MixingHints" => self.hints(id, &child, value, &inks)?,
                _ => {}
            }
        }
        for (key, value) in dict.iter() {
            if key.as_bytes() == b"PieceInfo" {
                continue;
            }
            path.push(Step::Key(key.clone()));
            self.visit(id, path, value)?;
            path.pop();
        }
        Ok(())
    }

    /// [`Components::of`] of the attributes dictionary `dict` at `path` of the object `id`.
    fn dict_inks(&mut self, id: ObjId, path: &[Step], dict: &Dict) -> Result<ProcessInks, Error> {
        if path.is_empty() {
            return self.process_inks(&Object::Ref(id));
        }
        let mut source = Source {
            doc: self.doc,
            links: &self.links,
            budget: self.budget,
            faults: &mut self.faults,
            values: &mut self.values,
        };
        self.inks.of_dict(dict, &mut source)
    }

    /// `/MixingHints`: `/Solidities` and `/DotGain` — keys, `/PrintingOrder` — elements. By
    /// reference — once per `ObjId`, after the walk (the places are from it).
    fn hints(
        &mut self,
        id: ObjId,
        path: &[Step],
        value: &Object,
        inks: &ProcessInks,
    ) -> Result<(), Error> {
        match value {
            Object::Ref(target) => {
                self.budget.spend(1)?;
                if let Some(end) = self.source().at(*target) {
                    read_by(&mut self.hints, end, inks);
                }
            }
            Object::Dict(hints) => self.hint_places(id, path, hints, inks)?,
            _ => {}
        }
        Ok(())
    }

    fn hint_places(
        &mut self,
        holder: ObjId,
        at: &[Step],
        hints: &Dict,
        inks: &ProcessInks,
    ) -> Result<(), Error> {
        for (key, role) in [
            (&b"Solidities"[..], Role::Keys(DEFAULT_KEY)),
            (b"DotGain", Role::Keys(DEFAULT_KEY)),
            (b"PrintingOrder", Role::Order),
        ] {
            if let Some(child) = hints.get(key) {
                let mut child_path = at.to_vec();
                child_path.push(Step::Key(Name::new(key)));
                self.assign(holder, child_path, child, role, inks)?;
            }
        }
        Ok(())
    }

    /// Role of a value for a reader with the components `inks`: by reference — of the object at
    /// its end (after the walk), direct — at once.
    fn assign(
        &mut self,
        id: ObjId,
        path: Vec<Step>,
        value: &Object,
        role: Role,
        inks: &ProcessInks,
    ) -> Result<(), Error> {
        match value {
            Object::Ref(target) => {
                if let Some(end) = self.source().at(*target) {
                    read_by(&mut self.readers, end, inks);
                    self.pending.push((end, role));
                }
            }
            other => self.place(id, path, other, role, inks)?,
        }
        Ok(())
    }

    /// A container by role, if the value is of a suitable kind; the names of the components `inks`
    /// are no inks there.
    fn place(
        &mut self,
        id: ObjId,
        path: Vec<Step>,
        value: &Object,
        role: Role,
        inks: &ProcessInks,
    ) -> Result<(), Error> {
        if let (Role::DeviceColorant, Object::Dict(dict)) = (&role, value)
            && let Some(Object::Ref(space)) = dict.get(b"ColorSpace")
        {
            let end = self.links.end(*space).unwrap_or(*space);
            self.walk.separation_spaces.insert(end);
        }
        let mut utf16 = None;
        let names: Vec<Name> = match (&role, value) {
            (Role::Names { .. } | Role::Order, Object::Array(list)) => {
                let mut names = Vec::with_capacity(list.len());
                let mut found = 0;
                for item in list {
                    let Some(name) = self.links.colorant(item, self.budget)? else {
                        continue;
                    };
                    found += 1;
                    if inks.plane(&name.ink).is_none() {
                        names.push(name.written);
                    }
                }
                if matches!(role, Role::Names { .. }) && found < list.len() {
                    let what = "names array of a DeviceN has an element that is no name: the space \
                                is not painted and";
                    self.malformed(id, what);
                }
                names
            }
            (Role::Keys(protect), Object::Dict(dict)) => {
                if protect.is_empty() && !inks.is_empty() {
                    self.ignored(id, &path, dict, inks);
                }
                let mut names = keys_of(dict, protect);
                names.retain(|name| inks.is_empty() || inks.plane(&ink_name(name)).is_none());
                names
            }
            (Role::DeviceColorant, Object::Dict(dict)) => {
                let Some(value) = dict.get(b"DeviceColorant") else {
                    return Ok(());
                };
                let found = match (self.links.name(value), value) {
                    (Some(name), _) => Some((name.clone(), None)),
                    (None, Object::Ref(target)) => self.device_colorant(*target)?,
                    (None, value) => string_name(value),
                };
                let Some((name, encoding)) = found else {
                    return Ok(());
                };
                utf16 = encoding;
                vec![name]
            }
            _ => return Ok(()),
        };
        self.push(id, path, role, names, utf16);
        Ok(())
    }

    /// The entries of the `/Colorants` dictionary `dict` that are of the components `inks`.
    fn ignored(&mut self, id: ObjId, path: &[Step], dict: &Dict, inks: &ProcessInks) {
        for (key, value) in dict.iter() {
            if inks.plane(&ink_name(key)).is_none() {
                continue;
            }
            match value {
                Object::Ref(target) => *self.dropped.entry(*target).or_default() += 1,
                _ => {
                    let mut entry = path.to_vec();
                    entry.push(Step::Key(key.clone()));
                    self.entries.entry(id).or_default().insert(entry);
                }
            }
        }
    }

    fn push(
        &mut self,
        id: ObjId,
        path: Vec<Step>,
        role: Role,
        names: Vec<Name>,
        utf16: Option<bool>,
    ) {
        let order = (id.num, self.next());
        self.walk.containers.push(Container {
            id,
            path,
            role,
            names,
            order,
            definition: None,
            utf16,
        });
    }
}

/// The colorant name of `/DeviceColorant` as a string, and whether its encoding is UTF-16BE; `None` —
/// not a string, or a text that is no name.
fn string_name(value: &Object) -> Option<(Name, Option<bool>)> {
    let Object::Str(bytes) = value else {
        return None;
    };
    let text = ifpdf_info::text(bytes);
    let name = ifpdf_info::name_bytes(&text).ok()?;
    let same = ifpdf_info::name(&name) == text;
    same.then(|| (Name::new(name), Some(bytes.starts_with(&[0xFE, 0xFF]))))
}

/// Dictionary keys, except `protect`.
fn keys_of(dict: &Dict, protect: &[&[u8]]) -> Vec<Name> {
    dict.iter()
        .map(|(key, _)| key)
        .filter(|key| !protect.contains(&key.as_bytes()))
        .cloned()
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ifpdf_model::{Bytes, Limits};

    /// A document of one empty page and the objects `bodies`, from number 4 on.
    pub(crate) fn document(bodies: &[String], limits: &Limits) -> Document {
        let fixed = [
            "<</Type /Catalog /Pages 2 0 R>>",
            "<</Type /Pages /Kids [3 0 R] /Count 1>>",
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 9 9]>>",
        ];
        file(
            fixed.into_iter().chain(bodies.iter().map(String::as_str)),
            limits,
        )
    }

    /// A document of the objects `bodies`, from number 1 on; the first is the catalog.
    pub(crate) fn file<'a>(bodies: impl Iterator<Item = &'a str>, limits: &Limits) -> Document {
        let (mut out, mut table) = ("%PDF-1.7\n".to_string(), String::new());
        let mut size = 1;
        for body in bodies {
            table += &format!("{:010} 00000 n \n", out.len());
            out += &format!("{size} 0 obj\n{body}\nendobj\n");
            size += 1;
        }
        let at = out.len();
        out += &format!(
            "xref\n0 {size}\n0000000000 65535 f \n{table}trailer\n\
             <</Size {size} /Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n"
        );
        Document::open(Bytes::from(out.into_bytes()), limits).expect("the file opens")
    }

    /// The ink of a name object that byte 0 cuts is one copy for all the references to it; the ink
    /// of a direct name is charged by its bytes at every reading.
    #[test]
    fn ink_of_a_name_object_is_made_once() {
        let long = format!("/{}#00X", "A".repeat(1 << 20));
        let bodies = [long.clone(), "4 0 R".to_string(), format!("[{long}]")];
        let doc = document(&bodies, &Limits::default());
        let links = private(&doc, &live(&doc).expect("live")).expect("links").1;
        let mut budget = Budget::default();
        let mut read = |item: &Object| links.colorant(item, &mut budget);
        let [first, again, chain] = [4, 4, 5].map(|number| {
            let found = read(&Object::Ref(ObjId::new(number, 0)));
            found.expect("within the budget").expect("a name")
        });
        assert!(first.cut() && first.ink.as_bytes().len() == 1 << 20);
        assert!(first.ink.shares(&again.ink) && first.ink.shares(&chain.ink));
        let list = doc.value(ObjId::new(6, 0)).expect("object").expect("list");
        let Some(Object::Array(items)) = list.object() else {
            panic!("an array");
        };
        // The budget is 2^25; each reading makes 2^20 bytes and the name's own charge.
        let refused = (0..64).position(|_| read(&items[0]).is_err());
        assert_eq!(refused, Some(31));
    }

    /// A `/DeviceColorant` string by reference, through a chain and in UTF-16BE too, is read as the
    /// direct one is; the places over one string object share its name.
    ///
    #[test]
    fn device_colorant_strings_by_reference() {
        let info =
            |value: &str| format!("<</SeparationInfo <</Pages [3 0 R] /DeviceColorant {value}>>>>");
        let bodies = [
            "(Spot A)".to_string(),
            "4 0 R".to_string(),
            "<FEFF00530070006F007400200041>".to_string(),
            info("(Spot A)"),
            info("4 0 R"),
            info("5 0 R"),
            info("6 0 R"),
        ];
        let doc = document(&bodies, &Limits::default());
        let walked = walk(&doc, &mut Budget::default()).expect("walk");
        let found = walked.containers.iter();
        let found: Vec<_> = found.map(|c| (c.id.num, &c.names[..], c.utf16)).collect();
        let name = [Name::new("Spot A")];
        assert_eq!(
            found,
            [(7, false), (8, false), (9, false), (10, true)].map(|(number, utf16)| (
                number,
                &name[..],
                Some(utf16)
            ))
        );
        assert!(found[1].1[0].shares(&found[2].1[0]));
    }

    /// The objects held stay within `Limits::cache_items` of the document, by the items they
    /// hold; one let go is read and charged again.
    #[test]
    fn values_held_are_bounded() {
        let bodies: Vec<String> = [400, 400, 400, 2_000]
            .map(|count| format!("[{}]", "0 ".repeat(count)))
            .to_vec();
        let limits = Limits {
            cache_items: 1_000,
            ..Limits::default()
        };
        let doc = document(&bodies, &limits);
        let (links, mut budget) = (Links::default(), Budget::default());
        let (mut faults, mut values) = (Faults::default(), Values::default());
        for number in [4, 5, 4, 6, 7, 4, 9] {
            let mut source = Source {
                doc: &doc,
                links: &links,
                budget: &mut budget,
                faults: &mut faults,
                values: &mut values,
            };
            let found = source.end(ObjId::new(number, 0)).expect("read");
            assert_eq!(found.is_some(), number != 9);
            let held: usize = values
                .held
                .keys()
                .map(|id| doc.get(*id).expect("object").map_or(1, |p| p.items))
                .sum();
            assert_eq!(held, values.items);
            assert!(held <= 1_000, "object {number}: {held} items");
        }
    }
}
