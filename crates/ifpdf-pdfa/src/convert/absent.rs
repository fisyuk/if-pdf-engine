//! Entries that have no value but are written.
//!
//! - A key whose reference leads to null, or to no object, is as good as absent (ISO 32000-1, 7.3.7,
//!   7.3.10). A validator that goes by presence still counts it, so the conversion takes out the keys a
//!   rule of PDF/A forbids.
//! - A chain of references that closes on itself has no value either: its entry leaves, an item of an
//!   array becomes null.
//! - A transfer function that is the identity, or that `/TR2` overrides, changes nothing while no state
//!   of the document has a function in effect.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_conform::Error;
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Parsed, Put, Store};
use ifpdf_model::{Batch, Chain, Document, Step};

use super::removals::{Cut, dict_of};
use crate::chain;
use crate::checks::Got;

/// A step to a value inside an object.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum At {
    Key(Name),
    Index(usize),
}

pub(crate) type Way = Vec<At>;

/// A dictionary: its object and the way in it.
type Spot = (ObjId, Way);

/// What a dictionary is to the rules.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Role {
    State,
    Form,
    Image,
    Annotation,
    Widget,
    /// The `/AP` of an annotation.
    Looks,
    Catalog,
    Names,
    AcroForm,
    /// A form field.
    Field,
    /// An output intent.
    Intent,
    /// An optional content configuration.
    Layers,
    Page,
    /// Any dictionary: no walk looks for its holders.
    Any,
}

/// The keys a reference to null at which fails a rule of parts 1 to 3, by holder.
const KEYS: &[(Role, &[&[u8]])] = &[
    (Role::State, &[b"TR", b"TR2", b"HTP"]),
    (Role::Form, &[b"OPI", b"PS", b"Subtype2", b"Ref"]),
    (Role::Image, &[b"Alternates", b"OPI"]),
    (Role::Annotation, &[b"AA"]),
    (Role::Widget, &[b"A"]),
    (Role::Looks, &[b"D", b"R"]),
    (Role::Catalog, &[b"AA", b"NeedsRendering", b"Requirements"]),
    (Role::Names, &[b"AlternatePresentations"]),
    (Role::AcroForm, &[b"NeedAppearances", b"XFA"]),
    (Role::Field, &[b"AA"]),
    (Role::Intent, &[b"DestOutputProfileRef"]),
    (Role::Layers, &[b"AS"]),
    (Role::Page, &[b"AA", b"PresSteps"]),
    // It makes a dictionary a specification of an embedded file.
    (Role::Any, &[b"EF"]),
];

/// The same in part 1 alone.
const KEYS_ONE: &[(Role, &[&[u8]])] = &[
    (Role::State, &[b"BM", b"CA", b"ca", b"SMask"]),
    (Role::Annotation, &[b"C", b"IC"]),
    (Role::Catalog, &[b"OCProperties"]),
    (Role::Names, &[b"EmbeddedFiles"]),
];

fn tables(number: u8) -> impl Iterator<Item = &'static (Role, &'static [&'static [u8]])> {
    KEYS.iter()
        .chain(KEYS_ONE.iter().filter(move |_| number == 1))
}

/// Calls `found` with each live object of the document that is no service stream.
fn each(store: &Store, found: &mut dyn FnMut(ObjId, &Parsed)) {
    for number in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(number) else {
            continue;
        };
        if store.is_service(number) {
            continue;
        }
        let id = ObjId { num: number, r#gen };
        if let Ok(Some(held)) = store.get(id) {
            found(id, &held);
        }
    }
}

/// Calls `found` with the way of each dictionary in `parsed` and the dictionary.
fn dicts<'d>(parsed: &'d Parsed, found: &mut dyn FnMut(&[At], &'d Dict)) {
    fn dict<'d>(dict: &'d Dict, way: &mut Way, found: &mut dyn FnMut(&[At], &'d Dict)) {
        found(way, dict);
        for (key, item) in dict.iter() {
            if matches!(item, Object::Array(_) | Object::Dict(_)) {
                way.push(At::Key(key.clone()));
                value(item, way, found);
                way.pop();
            }
        }
    }
    fn value<'d>(object: &'d Object, way: &mut Way, found: &mut dyn FnMut(&[At], &'d Dict)) {
        match object {
            Object::Dict(inner) => dict(inner, way, found),
            Object::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    if matches!(item, Object::Array(_) | Object::Dict(_)) {
                        way.push(At::Index(index));
                        value(item, way, found);
                        way.pop();
                    }
                }
            }
            _ => {}
        }
    }
    match &parsed.body {
        Body::Object(object) => value(object, &mut Way::new(), found),
        Body::Stream(stream) => dict(&stream.dict, &mut Way::new(), found),
    }
}

/// What one walk over the live objects found.
pub(crate) struct Absent {
    /// The objects whose chain of references closes on itself, and those that lead there.
    loops: BTreeSet<ObjId>,
    /// Keys of the tables that refer to null, with the holder.
    nulls: Vec<(Spot, Name)>,
    number: u8,
}

/// The most entries of one object that a note names: a file can put any number of references that loop
/// below one long name.
const NAMED: usize = 20;

/// The references that loop taken out of one object.
pub(crate) struct Looped {
    pub object: ObjId,
    /// The ways of the first [`NAMED`], as [`crate::way::write`] writes them.
    named: Vec<String>,
    /// How many more there were.
    more: usize,
}

impl Looped {
    fn add(&mut self, way: &[Step]) {
        if self.named.len() == NAMED {
            self.more += 1;
            return;
        }
        // A key as in a file: with its `/`.
        let key = matches!(way.first(), Some(Step::Key(_)));
        let root = if key { "/" } else { "" };
        self.named.push(format!("{root}{}", crate::way::write(way)));
    }

    /// The entries taken out, as a list for a note.
    pub(crate) fn list(&self) -> String {
        first(&self.named, self.more)
    }
}

/// `named`, and the number of the entries that are not among them.
fn first(named: &[String], more: usize) -> String {
    let list = named.join(", ");
    match more {
        0 => list,
        more => format!("{list} and {more} more"),
    }
}

/// The first [`NAMED`] of `keys` and the number of the rest, for a note.
pub(crate) fn capped(keys: &[String]) -> String {
    let (named, rest) = keys.split_at(keys.len().min(NAMED));
    first(named, rest.len())
}

/// Key removals by object.
pub(crate) type Taken = BTreeMap<ObjId, BTreeSet<(Way, Name)>>;

impl Absent {
    pub(crate) fn of(doc: &Document, number: u8) -> Self {
        let store = doc.store();
        let names: BTreeSet<&[u8]> = tables(number)
            .flat_map(|(_, keys)| keys.iter().copied())
            .collect();
        let mut links: BTreeMap<ObjId, ObjId> = BTreeMap::new();
        let mut empty: BTreeSet<ObjId> = BTreeSet::new();
        let mut nulls: Vec<(Spot, Name, ObjId)> = Vec::new();
        each(store, &mut |id, held| {
            match &held.body {
                Body::Object(Object::Ref(next)) => _ = links.insert(id, *next),
                Body::Object(Object::Null) => _ = empty.insert(id),
                _ => {}
            }
            dicts(held, &mut |way, dict| {
                for (key, value) in dict.iter() {
                    if let Object::Ref(to) = value
                        && key.as_bytes().len() <= 22
                        && names.contains(key.as_bytes())
                    {
                        nulls.push(((id, way.to_vec()), key.clone(), *to));
                    }
                }
            });
        });
        // The ends of the chains: an object that is no link, or a loop.
        let mut ends: BTreeMap<ObjId, Option<ObjId>> = BTreeMap::new();
        for &start in links.keys() {
            let mut path = Vec::new();
            let mut at = start;
            let end = loop {
                if let Some(end) = ends.get(&at) {
                    break *end;
                }
                let Some(next) = links.get(&at) else {
                    break Some(at);
                };
                // A link of this walk counts as a loop until the end is known.
                ends.insert(at, None);
                path.push(at);
                at = *next;
            };
            ends.extend(path.into_iter().map(|link| (link, end)));
        }
        let looped = ends.iter().filter(|(_, end)| end.is_none());
        let loops = looped.map(|(id, _)| *id).collect();
        let nothing = |id: ObjId| match ends.get(&id) {
            Some(None) => false,
            Some(Some(end)) => empty.contains(end) || store.live_gen(end.num) != Some(end.r#gen),
            None => empty.contains(&id) || store.live_gen(id.num) != Some(id.r#gen),
        };
        let nulls = nulls
            .into_iter()
            .filter(|(.., to)| nothing(*to))
            .map(|(spot, key, _)| (spot, key))
            .collect();
        Self {
            loops,
            nulls,
            number,
        }
    }

    pub(crate) fn has_loops(&self) -> bool {
        !self.loops.is_empty()
    }

    /// Take the references that loop out of every object; returns the entries by object.
    pub(crate) fn take_loops(&self, batch: &mut Batch<'_>) -> Result<Vec<Looped>, Error> {
        let looped = |value: &Object| self.looped(value);
        fn any(value: &Object, looped: &dyn Fn(&Object) -> bool) -> bool {
            #[cfg(test)]
            STEPS.with(|steps| steps.set(steps.get() + 1));
            match value {
                Object::Dict(dict) => dict.iter().any(|(_, value)| any(value, looped)),
                Object::Array(items) => items.iter().any(|value| any(value, looped)),
                value => looped(value),
            }
        }
        let mut holders = Vec::new();
        each(batch.store(), &mut |id, held| {
            let holds = match &held.body {
                // A link is no holder: nobody names it when its holders are done.
                Body::Object(Object::Ref(_)) => false,
                Body::Object(value) => any(value, &looped),
                Body::Stream(stream) => stream.dict.iter().any(|(_, value)| any(value, &looped)),
            };
            if holds {
                holders.push(id);
            }
        });
        let mut taken = Vec::new();
        for object in holders {
            let mut out = Looped {
                object,
                named: Vec::new(),
                more: 0,
            };
            batch.edit(object, |put| {
                whole(put, &mut |value| {
                    self.strip(value, &mut Vec::new(), &mut out)
                })
            })?;
            taken.push(out);
        }
        Ok(taken)
    }

    fn looped(&self, value: &Object) -> bool {
        matches!(value, Object::Ref(id) if self.loops.contains(id))
    }

    /// Take the references that loop out of `value`, which stands at `way`: each value is met once, a
    /// value that stays is moved, not copied, and a dictionary is built anew once, however many of its
    /// keys leave.
    fn strip(
        &self,
        value: &mut Object,
        way: &mut Vec<Step>,
        out: &mut Looped,
    ) -> Result<(), ifpdf_cos::Error> {
        #[cfg(test)]
        STEPS.with(|steps| steps.set(steps.get() + 1));
        match value {
            Object::Dict(dict) => {
                let rebuilt = dict.iter().any(|(_, value)| self.looped(value));
                let keys = dict.iter().filter(|(_, value)| {
                    rebuilt || matches!(value, Object::Array(_) | Object::Dict(_))
                });
                let keys: Vec<Name> = keys.map(|(key, _)| key.clone()).collect();
                let mut kept = Vec::new();
                for key in keys {
                    let Some(mut inner) = dict.insert(key.clone(), Object::Null) else {
                        continue;
                    };
                    way.push(Step::Key(key.clone().into()));
                    let gone = self.looped(&inner);
                    if gone {
                        out.add(way);
                    } else {
                        self.strip(&mut inner, way, out)?;
                    }
                    way.pop();
                    if !rebuilt {
                        dict.insert(key, inner);
                    } else if !gone {
                        kept.push((key, inner));
                    }
                }
                if rebuilt {
                    *dict = Dict::from_pairs(kept)?;
                }
            }
            Object::Array(items) => {
                for (index, item) in items.iter_mut().enumerate() {
                    way.push(Step::Index(index));
                    if self.looped(item) {
                        *item = Object::Null;
                        out.add(way);
                    } else {
                        self.strip(item, way, out)?;
                    }
                    way.pop();
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The keys that refer to null at a holder of their table.
    pub(crate) fn null_keys(&self, doc: &Document) -> Taken {
        let mut taken = Taken::new();
        if self.nulls.is_empty() {
            return taken;
        }
        let roles = roles(doc);
        for (spot, key) in &self.nulls {
            let held = roles.get(spot).into_iter().flatten().chain([&Role::Any]);
            let forbidden = held.into_iter().any(|role| {
                let mut tables = tables(self.number).filter(|(of, _)| of == role);
                tables.any(|(_, keys)| keys.contains(&key.as_bytes()))
            });
            if forbidden {
                let keys = taken.entry(spot.0).or_default();
                keys.insert((spot.1.clone(), key.clone()));
            }
        }
        taken
    }
}

/// `edit` of the value of `put`; the dictionary for a stream.
fn whole(
    put: &mut Put,
    edit: &mut dyn FnMut(&mut Object) -> Result<(), ifpdf_cos::Error>,
) -> Result<(), ifpdf_cos::Error> {
    match put {
        Put::Object(value) => edit(value),
        Put::Stream { dict, .. } => {
            let mut value = Object::Dict(std::mem::take(dict));
            let done = edit(&mut value);
            if let Object::Dict(back) = value {
                *dict = back;
            }
            done
        }
    }
}

/// Take `keys` out; returns the objects changed.
pub(crate) fn run(batch: &mut Batch<'_>, keys: &Taken) -> Result<BTreeSet<ObjId>, Error> {
    fn cut(value: &mut Object, way: &[At], key: &Name) -> bool {
        match (way.split_first(), value) {
            (None, Object::Dict(dict)) => dict.remove(key.as_bytes()).is_some(),
            (Some((At::Key(step), rest)), Object::Dict(dict)) => {
                if !dict.contains_key(step.as_bytes()) {
                    return false;
                }
                let Some(mut inner) = dict.insert(step.clone(), Object::Null) else {
                    return false;
                };
                let done = cut(&mut inner, rest, key);
                dict.insert(step.clone(), inner);
                done
            }
            (Some((At::Index(index), rest)), Object::Array(items)) => items
                .get_mut(*index)
                .is_some_and(|item| cut(item, rest, key)),
            _ => false,
        }
    }
    let mut changed = BTreeSet::new();
    for (&id, keys) in keys {
        batch.edit(id, |put| {
            whole(put, &mut |value| {
                for (way, key) in keys {
                    if cut(value, way, key) {
                        changed.insert(id);
                    }
                }
                Ok(())
            })
        })?;
    }
    Ok(changed)
}

/// `value`, which stands at `step` of what stands at `spot`, at the end of its references and with its
/// place; the object behind a reference is kept in `held`, not copied. `None`: no object, a stream, or
/// it cannot be read.
fn reach<'o>(
    doc: &Document,
    spot: &Spot,
    step: At,
    value: &'o Object,
    held: &'o mut Option<Arc<Parsed>>,
) -> Option<(Spot, &'o Object)> {
    #[cfg(test)]
    STEPS.with(|steps| steps.set(steps.get() + 1));
    if let Object::Ref(id) = value {
        let (end, parsed) = chain::get(doc, *id).ok()??;
        return match &held.insert(parsed).body {
            Body::Object(value) => Some(((end, Way::new()), value)),
            Body::Stream(_) => None,
        };
    }
    let mut way = spot.1.clone();
    way.push(step);
    Some(((spot.0, way), value))
}

/// [`reach`] of the value at `key` of `dict`, which stands at `spot`.
fn child<'o>(
    doc: &Document,
    spot: &Spot,
    dict: &'o Dict,
    key: &[u8],
    held: &'o mut Option<Arc<Parsed>>,
) -> Option<(Spot, &'o Object)> {
    reach(doc, spot, At::Key(Name::new(key)), dict.get(key)?, held)
}

/// Calls `found` with each item of `list` that [`reach`] leads to.
fn items(doc: &Document, list: Option<(Spot, &Object)>, found: &mut dyn FnMut(Spot, &Object)) {
    let Some((spot, Object::Array(list))) = list else {
        return;
    };
    for (index, value) in list.iter().enumerate() {
        if let Some((spot, value)) = reach(doc, &spot, At::Index(index), value, &mut None) {
            found(spot, value);
        }
    }
}

/// Calls `found` with each field of `form`, which stands at `spot`, by `/Fields` and `/Kids`: a list or a
/// field met twice is walked once. What stands in its holder nests no deeper than the parser reads.
fn fields(doc: &Document, spot: &Spot, form: &Dict, found: &mut dyn FnMut(Spot)) {
    fn list(
        (id, way): &Spot,
        key: &[u8],
        holder: &Dict,
        queue: &mut Vec<ObjId>,
        found: &mut dyn FnMut(Spot),
    ) {
        match holder.get(key) {
            Some(Object::Ref(list)) => queue.push(*list),
            Some(Object::Array(items)) => {
                let mut way = way.clone();
                way.push(At::Key(Name::new(key)));
                each(&(*id, way), items, queue, found);
            }
            _ => {}
        }
    }
    fn each(
        (id, way): &Spot,
        items: &[Object],
        queue: &mut Vec<ObjId>,
        found: &mut dyn FnMut(Spot),
    ) {
        for (index, item) in items.iter().enumerate() {
            match item {
                Object::Ref(item) => queue.push(*item),
                Object::Dict(item) => {
                    let mut way = way.clone();
                    way.push(At::Index(index));
                    field((*id, way), item, queue, found);
                }
                _ => {}
            }
        }
    }
    fn field(spot: Spot, dict: &Dict, queue: &mut Vec<ObjId>, found: &mut dyn FnMut(Spot)) {
        list(&spot, b"Kids", dict, queue, found);
        found(spot);
    }
    let mut queue = Vec::new();
    let mut seen = BTreeSet::new();
    list(spot, b"Fields", form, &mut queue, found);
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Ok(Some((end, held))) = chain::get(doc, id) else {
            continue;
        };
        if end != id && !seen.insert(end) {
            continue;
        }
        let spot = (end, Way::new());
        match &held.body {
            Body::Object(Object::Array(items)) => each(&spot, items, &mut queue, found),
            Body::Object(Object::Dict(dict)) => field(spot, dict, &mut queue, found),
            _ => {}
        }
    }
}

/// Every dictionary of the document that a table names, with its roles. A list of annotations or a
/// category of states that many pages or resources share is walked once.
fn roles(doc: &Document) -> BTreeMap<Spot, BTreeSet<Role>> {
    let mut roles: BTreeMap<Spot, BTreeSet<Role>> = BTreeMap::new();
    let mut set = |spot: Spot, role| _ = roles.entry(spot).or_default().insert(role);
    if let Some(root) = doc.store().root() {
        let spot = (root, Way::new());
        let catalog = doc.catalog();
        if let Some((spot, _)) = child(doc, &spot, catalog, b"Names", &mut None) {
            set(spot, Role::Names);
        }
        let mut held = None;
        if let Some((spot, form)) = child(doc, &spot, catalog, b"AcroForm", &mut held) {
            if let Object::Dict(form) = form {
                fields(doc, &spot, form, &mut |spot| set(spot, Role::Field));
            }
            set(spot, Role::AcroForm);
        }
        let mut held = None;
        let intents = child(doc, &spot, catalog, b"OutputIntents", &mut held);
        items(doc, intents, &mut |spot, _| set(spot, Role::Intent));
        let mut held = None;
        if let Some((spot, Object::Dict(layers))) =
            child(doc, &spot, catalog, b"OCProperties", &mut held)
        {
            let mut held = None;
            let configs = child(doc, &spot, layers, b"Configs", &mut held);
            items(doc, configs, &mut |spot, _| set(spot, Role::Layers));
            if let Some((spot, _)) = child(doc, &spot, layers, b"D", &mut None) {
                set(spot, Role::Layers);
            }
        }
        set(spot, Role::Catalog);
    }
    let mut lists: BTreeSet<Spot> = BTreeSet::new();
    for number in 1..=doc.page_count() {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let Some(id) = page.id() else {
            continue;
        };
        let spot = (id, Way::new());
        let mut held = None;
        let list = child(doc, &spot, page.dict(), b"Annots", &mut held);
        let list = list.filter(|(spot, _)| lists.insert(spot.clone()));
        items(doc, list, &mut |spot, annotation| {
            let Object::Dict(annotation) = annotation else {
                return;
            };
            if let Some((spot, _)) = child(doc, &spot, annotation, b"AP", &mut None) {
                set(spot, Role::Looks);
            }
            let kind = annotation.get(b"Subtype");
            let kind = kind.and_then(|kind| chain::read(doc, kind));
            if kind.is_some_and(|kind| kind.name() == Some(b"Widget".as_slice())) {
                set(spot.clone(), Role::Widget);
            }
            set(spot, Role::Annotation);
        });
        set(spot, Role::Page);
    }
    // The states by the `/ExtGState` that names them, the category itself perhaps an object.
    let mut states: BTreeSet<Spot> = BTreeSet::new();
    let mut categories: BTreeSet<Spot> = BTreeSet::new();
    each(doc.store(), &mut |id, held| {
        if let Body::Stream(stream) = &held.body {
            let kind = stream.dict.get(b"Subtype");
            let kind = kind.and_then(|kind| chain::read(doc, kind));
            match kind.as_ref().and_then(Got::name) {
                Some(b"Form") => set((id, Way::new()), Role::Form),
                Some(b"Image") => set((id, Way::new()), Role::Image),
                _ => {}
            }
        }
        dicts(held, &mut |way, dict| {
            let spot = || (id, way.to_vec());
            if dict.get(b"Type").and_then(Object::as_name) == Some(b"ExtGState") {
                states.insert(spot());
            }
            if !dict.contains_key(b"ExtGState") {
                return;
            }
            let mut held = None;
            let Some((spot, category)) = child(doc, &spot(), dict, b"ExtGState", &mut held) else {
                return;
            };
            if dict.contains_key(b"PatternType") {
                states.insert(spot);
            } else if let Object::Dict(category) = category
                && categories.insert(spot.clone())
            {
                for (name, value) in category.iter() {
                    let step = At::Key(name.clone());
                    if let Some((spot, _)) = reach(doc, &spot, step, value, &mut None) {
                        states.insert(spot);
                    }
                }
            }
        });
    });
    for spot in states {
        set(spot, Role::State);
    }
    roles
}

/// The transfer function in effect in a state, `/TR2` before `/TR` (ISO 32000-1, Table 58): whether it
/// is a function or an array, and none where neither key has a value.
fn tone(doc: &Document, state: &Dict) -> Option<bool> {
    let value = |key| match state.get(key)? {
        Object::Null => None,
        Object::Ref(id) => match (doc.follow(*id), chain::get(doc, *id)) {
            (Ok(Chain::End(_)), Ok(Some((_, held)))) => match &held.body {
                Body::Object(Object::Null) => None,
                Body::Object(value) => Some(matches!(value, Object::Dict(_) | Object::Array(_))),
                Body::Stream(_) => Some(true),
            },
            (Ok(Chain::End(_)), Ok(None)) => None,
            // No value that can be read is no proof of a name.
            _ => Some(true),
        },
        value => Some(matches!(value, Object::Dict(_) | Object::Array(_))),
    };
    value(b"TR2").or_else(|| value(b"TR"))
}

/// Whether `dict` is a soft mask, whose `/TR` maps the mask and no colour (ISO 32000-1, Table 144).
fn is_mask(doc: &Document, dict: &Dict) -> bool {
    let kind = dict.get(b"S").and_then(|kind| chain::read(doc, kind));
    let kind = kind.as_ref().and_then(Got::name);
    dict.contains_key(b"G") && matches!(kind, Some(b"Luminosity" | b"Alpha"))
}

/// Whether a dictionary of the document that may be a state has a function in effect.
pub(crate) fn has_tone(doc: &Document) -> bool {
    let mut found = false;
    each(doc.store(), &mut |_, held| {
        dicts(held, &mut |_, dict| {
            found = found
                || (dict.contains_key(b"TR") || dict.contains_key(b"TR2"))
                    && tone(doc, dict) == Some(true)
                    && !is_mask(doc, dict);
        });
    });
    found
}

/// Whether the key of `cut` in object `id` changes nothing, provided no state has a function in effect:
/// an `/Identity`, or a `/TR` beside a `/TR2` that is set.
pub(crate) fn idle(doc: &Document, id: ObjId, (path, key): &Cut) -> bool {
    let Ok(Some(held)) = doc.get(id) else {
        return false;
    };
    let Some(state) = dict_of(&held).and_then(|dict| super::removals::walk(dict, path)) else {
        return false;
    };
    let named = |key: &[u8], test: &dyn Fn(&[u8]) -> bool| {
        let value = state.get(key).and_then(|value| chain::read(doc, value));
        value.is_some_and(|value| value.name().is_some_and(test))
    };
    let identity = |name: &[u8]| name == b"Identity";
    match key.as_bytes() {
        b"TR2" => named(b"TR2", &identity),
        b"TR" => named(b"TR", &identity) || named(b"TR2", &|_| true),
        _ => false,
    }
}

#[cfg(test)]
thread_local! {
    /// The values met by the walks for loops and the entries met by [`reach`] on this thread.
    static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use ifpdf_model::{Bytes, Document, Limits};

    use super::{Absent, STEPS};

    fn open(objects: &[String]) -> Document {
        let objects: Vec<Vec<u8>> = objects
            .iter()
            .map(|object| object.clone().into_bytes())
            .collect();
        let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
        Document::open(bytes, &Limits::default()).expect("opens")
    }

    fn steps<T>(run: impl FnOnce() -> T) -> (T, usize) {
        STEPS.with(|steps| steps.set(0));
        let done = run();
        (done, STEPS.with(std::cell::Cell::get))
    }

    /// The values below many levels are met once by the search and once by the removal, not once for
    /// each level above them; the report names the first entries and counts the rest.
    #[test]
    fn a_deep_value_is_walked_once_for_its_loops() {
        const LEVELS: usize = 40;
        const ITEMS: usize = 2_000;
        let deep = format!(
            "{}{}4 0 R{}{}",
            "<< /A [".repeat(LEVELS / 2),
            "1 ".repeat(ITEMS),
            " 4 0 R".repeat(24),
            "] >>".repeat(LEVELS / 2)
        );
        let mut doc = open(&[
            "<< /Type /Catalog /Pages 2 0 R /Deep 5 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_owned(),
            "4 0 R".to_owned(),
            deep,
        ]);
        let absent = Absent::of(&doc, 2);
        let (taken, steps) =
            steps(|| super::super::batch(&mut doc, |batch| absent.take_loops(batch)));
        let taken = taken.expect("takes them out");
        let [taken] = taken.as_slice() else {
            panic!("{} objects", taken.len());
        };
        let list = taken.list();
        assert!(list.starts_with("/A[0]/A[0]"), "{list}");
        assert!(list.ends_with(" and 5 more"), "{list}");
        assert!(
            steps <= 3 * (ITEMS + LEVELS),
            "{steps} steps for {ITEMS} values below {LEVELS} levels"
        );
    }

    /// One category of states that many resources name, and one list of annotations that many pages
    /// name, are walked once.
    #[test]
    fn a_shared_list_is_walked_once_for_its_roles() {
        const USERS: usize = 200;
        const ENTRIES: usize = 200;
        let kids: String = (0..USERS).map(|at| format!("{} 0 R ", at + 5)).collect();
        let states: String = (0..ENTRIES)
            .map(|at| format!("/s{at} << /TR 9999 0 R >> "))
            .collect();
        let annotation = "<< /Type /Annot /Subtype /Square /Rect [0 0 9 9] /F 4 /AA 9999 0 R >> ";
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {USERS} >>"),
            format!("<< {states} >>"),
            format!("[{}]", annotation.repeat(ENTRIES)),
        ];
        objects.extend((0..USERS).map(|_| {
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << /ExtGState 3 0 R >> \
             /Annots 4 0 R >>"
                .to_owned()
        }));
        let doc = open(&objects);
        let absent = Absent::of(&doc, 2);
        let (keys, steps) = steps(|| absent.null_keys(&doc));
        assert_eq!(
            keys.values().map(|keys| keys.len()).sum::<usize>(),
            2 * ENTRIES
        );
        assert!(
            steps <= 3 * (USERS + ENTRIES),
            "{steps} steps for {USERS} users of {ENTRIES} entries"
        );
    }
}
