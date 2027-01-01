//! Removals of class `Remove` that take a key out of one dictionary (rows 9, 40, 43, 49, 50, 51),
//! under `Remove` only, a `pdfa.removed` warning per object:
//!
//! - catalog `/AA` (part 1 6.6.2-3; parts 2/3 6.5.2-1), page `/AA` (6.5.2-2);
//! - widget `/A`, `/AA` (part 1 6.6.1-3, 6.6.2-1; parts 2/3 6.4.1-1), field `/AA` (part 1 6.6.2-2;
//!   6.4.1-2), `NeedAppearances` (part 1 6.9-1; 6.4.1-3), `/XFA` (6.4.2-1);
//! - the keys of an annotation `/AP` other than `/N` (part 1 6.5.3-4; parts 2/3 6.3.3-2): the page
//!   looks the same, the pressed and rollover looks are lost. An `/AP` without `/N` is class `Cannot`;
//! - catalog `/NeedsRendering` (6.4.2-2), `/Requirements` (6.11-1), `/AlternatePresentations` of
//!   `/Names` (6.10-1), page `/PresSteps` (6.10-2);
//! - `/Perms` keys other than `UR3`, `DocMDP` (6.1.12-1); `/AS` of an optional content
//!   configuration (6.9-4);
//! - part 1 row 48: `/EF` of the file specification the finding names (6.1.11-1; a direct
//!   specification inside a `FileAttachment` annotation leaves with the annotation,
//!   `annotations.rs`; inside another object it is class `Cannot`), `/EmbeddedFiles` of the catalog
//!   `/Names` (6.1.11-2);
//! - rows 20, 23, 25: `ExtGState` `/TR`, `/TR2` other than `/Default`, `/HTP`; image `/Alternates`,
//!   `/OPI`, `/Interpolate` other than `false`; form `/OPI`, `/PS`, `/Subtype2 /PS`, `/Ref` (the
//!   form's own content stays). The key is fixed by the rule; the dictionary is the object the
//!   finding names, or a direct dictionary at the way the finding gives inside it. An inline image (a finding with a span) is class
//!   `Cannot`.
//! - row 21 (parts 2/3, 6.2.5-4, -5, -6), what `halftones.rs` cannot fix: the `/HT` of every `ExtGState` that reaches the halftone
//!   the finding names, as its `/HT` or as a component of a type 5 halftone there. An `ExtGState`
//!   is an object with `/HT`, or a direct state anywhere below an object ([`halftones_in`]); the
//!   document is scanned once. A direct halftone is cut in the state the way of the finding names.
//!
//! A key that refers to null (null itself, a null object, no object) is absent by ISO 32000-1, 7.3.7
//! and 7.3.10: it leaves at any policy, as a fix, not a loss.
//!
//! The key is the one the R0 finding names, in the object it names; a dictionary held directly by
//! the catalog (`/Names`, `/Perms`, `/AcroForm`) is reached through it. A key that is not where the
//! finding says, or a direct dictionary elsewhere, is class `Cannot`.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_conform::{Error, Place};
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Parsed, Put, Store};
use ifpdf_model::{Batch, Document, Step};

use super::direct::Directs;
use crate::chain::{self, Ends};
use crate::checks::Got;
use crate::checks::objects::no_value;

/// The direct keys walked down from an object. A [`Name`] is shared, not copied: one long name above
/// many dictionaries is in the paths of them all.
pub(crate) type Path = Vec<Name>;
/// A key to remove: the path of its dictionary, the key.
pub(crate) type Cut = (Path, Name);
/// An object and the path of a dictionary in it.
type Holder = Option<(ObjId, Path)>;

/// Rules of part `number` this step removes.
pub(crate) fn rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.6.2-3", "6.6.1-3", "6.6.2-1", "6.6.2-2", "6.9-1", "6.1.11-1", "6.1.11-2", "6.5.3-4",
        ]
    } else {
        &[
            "6.5.2-1", "6.5.2-2", "6.4.1-1", "6.4.1-2", "6.4.1-3", "6.4.2-1", "6.4.2-2", "6.11-1",
            "6.10-1", "6.10-2", "6.1.12-1", "6.9-4", "6.3.3-2",
        ]
    }
}

/// Rules of rows 20, 23, 25 of part `number` and the keys each removes.
fn graphics(number: u8) -> &'static [(&'static str, &'static [&'static str])] {
    if number == 1 {
        &[
            ("6.2.8-1", &["TR"]),
            ("6.2.8-2", &["TR2"]),
            ("6.2.4-1", &["Alternates"]),
            ("6.2.4-2", &["OPI"]),
            ("6.2.4-3", &["Interpolate"]),
            ("6.2.5-1", &["PS", "Subtype2"]),
            ("6.2.6-1", &["Ref"]),
        ]
    } else {
        &[
            ("6.2.5-1", &["TR"]),
            ("6.2.5-2", &["TR2"]),
            ("6.2.5-3", &["HTP"]),
            ("6.2.8-1", &["Alternates"]),
            ("6.2.8-2", &["OPI"]),
            ("6.2.8-3", &["Interpolate"]),
            ("6.2.9-1", &["OPI", "PS", "Subtype2"]),
            ("6.2.9-2", &["Ref"]),
        ]
    }
}

/// Whether the graphics rules of part `number` hold `rule`.
pub(crate) fn is_graphics(number: u8, rule: &str) -> bool {
    graphics(number).iter().any(|(id, _)| *id == rule)
}

/// Halftone rules of parts 2/3 (row 21).
const HALFTONE: [&str; 3] = ["6.2.5-4", "6.2.5-5", "6.2.5-6"];

/// Whether `rule` is a halftone rule of part `number`.
pub(crate) fn is_halftone(number: u8, rule: &str) -> bool {
    number != 1 && HALFTONE.contains(&rule)
}

/// The states with `/HT` of the document by what they reach.
#[derive(Default)]
pub(crate) struct Halftones {
    /// Per halftone, the object and the path of each `ExtGState` that names it.
    states: Vec<Vec<(ObjId, Path)>>,
    /// The halftones by their object and by the objects of their components (at the end of the
    /// references).
    reached: BTreeMap<ObjId, Vec<usize>>,
}

/// Where the cuts of a finding come from, if another finding can have them too: the states of a
/// halftone, by their place in [`Halftones`], and an `/AP`, which many annotations can share.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Source {
    Halftone(usize),
    Looks(Spot),
}

/// What the findings of one plan share.
#[derive(Default)]
pub(crate) struct Known {
    /// Scanned once, for the first finding that asks.
    halftones: Option<Halftones>,
    /// The sources the plan has the cuts of, by rule, and whether any of them is a loss.
    stays: BTreeMap<(&'static str, Source), bool>,
}

impl Known {
    /// The plan has the cuts of `source`; `stays` — one of them is a loss.
    pub(crate) fn taken(&mut self, rule: &'static str, source: Source, stays: bool) {
        self.stays.insert((rule, source), stays);
    }
}

/// Cuts by the object, with their source if they can have one.
type Sourced = (Option<Source>, Vec<(ObjId, Cut)>);

/// The cuts for a finding.
pub(crate) struct Cuts {
    /// Those the plan does not have yet, by their source.
    pub new: Vec<Sourced>,
    /// Whether one the plan has from an earlier finding is a loss.
    pub stays: bool,
}

impl Cuts {
    fn new(source: Option<Source>, cuts: Vec<(ObjId, Cut)>) -> Self {
        Self {
            new: vec![(source, cuts)],
            stays: false,
        }
    }
}

/// Calls `found` with the path and `/HT` of each dictionary of `dict` that may be an `ExtGState` and
/// has the key: itself, the direct entries of any direct `/ExtGState` category below it (of the
/// object, its resources, a Type 3 font or a pattern there) and the direct `/ExtGState` of a shading
/// pattern (ISO 32000-1, Table 76), at most `depth` dictionaries down. A state without `/HT` costs no
/// path.
pub(crate) fn halftones_in(dict: &Dict, depth: usize, found: &mut dyn FnMut(Path, &Object)) {
    fn state(value: &Dict, path: &[&Name], found: &mut dyn FnMut(Path, &Object)) {
        if let Some(halftone) = value.get(b"HT") {
            found(path.iter().copied().cloned().collect(), halftone);
        }
    }
    fn visit<'d>(
        dict: &'d Dict,
        depth: usize,
        path: &mut Vec<&'d Name>,
        found: &mut dyn FnMut(Path, &Object),
    ) {
        if depth == 0 {
            return;
        }
        let pattern = dict.contains_key(b"PatternType");
        for (name, value) in dict.iter() {
            let Object::Dict(inner) = value else {
                continue;
            };
            path.push(name);
            if name.as_bytes() == b"ExtGState" {
                if pattern {
                    state(inner, path, found);
                } else {
                    for (name, value) in inner.iter() {
                        if let Object::Dict(value) = value {
                            path.push(name);
                            state(value, path, found);
                            path.pop();
                        }
                    }
                }
            }
            visit(inner, depth - 1, path, found);
            path.pop();
        }
    }
    state(dict, &[], found);
    visit(dict, depth, &mut Vec::new(), found);
}

/// How many steps of `way` lead to the state whose `/HT` the way goes through: the states of
/// [`halftones_in`], looked at along this one way only.
fn state_on(dict: &Dict, way: &[Name], depth: usize) -> Option<usize> {
    let mut dict = dict;
    // Whether the dictionary is a state, and whether it is a category whose direct entries are.
    let (mut state, mut category) = (true, false);
    for (at, step) in way.iter().enumerate() {
        if state && step.as_bytes() == b"HT" {
            return Some(at);
        }
        let named = at < depth && step.as_bytes() == b"ExtGState";
        let pattern = dict.contains_key(b"PatternType");
        state = category || (named && pattern);
        category = named && !pattern;
        let Some(Object::Dict(inner)) = dict.get(step.as_bytes()) else {
            return None;
        };
        dict = inner;
    }
    None
}

/// The dictionary keys of the way `text`; `None` — no way or one through an array.
pub(crate) fn keys_of(text: &str) -> Option<Path> {
    let way = crate::way::read(text)?.into_iter();
    way.map(|step| match step {
        Step::Key(key) => Some(key.name().clone()),
        Step::Index(_) => None,
    })
    .collect()
}

/// Every `ExtGState` `/HT` of the live objects; each halftone is read once, however many states name it.
fn halftone_holders(doc: &Document) -> Halftones {
    let store = doc.store();
    let ends = Ends::default();
    let mut all = Halftones::default();
    let add = |all: &mut Halftones, halftone: Option<ObjId>, dict: Option<&Dict>| -> usize {
        let values = dict.into_iter().flat_map(Dict::iter);
        let named = values.filter_map(|(_, component)| ends.id(store, component));
        let reached: BTreeSet<ObjId> = halftone.into_iter().chain(named).collect();
        let group = all.states.len();
        all.states.push(Vec::new());
        for id in reached {
            all.reached.entry(id).or_default().push(group);
        }
        group
    };
    let mut known: BTreeMap<ObjId, usize> = BTreeMap::new();
    for number in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(number) else {
            continue;
        };
        let id = ObjId { num: number, r#gen };
        let held = held(store, id);
        let Some(dict) = held.as_deref().and_then(dict_of) else {
            continue;
        };
        halftones_in(dict, store.limits().depth, &mut |path, value| {
            step();
            let group = match ends.id(store, value) {
                Some(id) => *known.entry(id).or_insert_with(|| {
                    let halftone = self::held(store, id);
                    add(&mut all, Some(id), halftone.as_deref().and_then(dict_of))
                }),
                None => add(&mut all, None, value.as_dict()),
            };
            if let Some(states) = all.states.get_mut(group) {
                states.push((id, path));
            }
        });
    }
    all
}

/// Counts a state looked at, for the test of the growth.
fn step() {
    #[cfg(test)]
    STEPS.with(|steps| steps.set(steps.get() + 1));
}

/// The `/HT` keys to remove for a halftone finding at `place`.
fn halftone_cuts(
    doc: &Document,
    rule: &'static str,
    place: &Place,
    known: &mut Known,
) -> Result<Cuts, String> {
    let store = doc.store();
    let id = match (place.object, &place.span) {
        (Some(id), None) => id,
        _ => return Err("the halftone is not in an object the step can edit".into()),
    };
    if place.key.as_deref().is_some_and(crate::way::is_cut) {
        return Err(format!(
            "the way to the halftone in object {} {} is too long for the step",
            id.num, id.r#gen
        ));
    }
    let ht = Name::new(*b"HT");
    // A halftone written in its state, or a component of one: the way names the state.
    if let Some(mut way) = place.key.as_deref().and_then(keys_of)
        && let Some(held) = held(store, id)
        && let Some(state) =
            dict_of(&held).and_then(|dict| state_on(dict, &way, store.limits().depth))
    {
        way.truncate(state);
        return Ok(Cuts::new(None, vec![(id, (way, ht))]));
    }
    let Known { halftones, stays } = known;
    let holders = halftones.get_or_insert_with(|| halftone_holders(doc));
    let groups = holders.reached.get(&id).ok_or_else(|| {
        format!(
            "no ExtGState /HT reaches the halftone {} {}",
            id.num, id.r#gen
        )
    })?;
    let mut cuts = Cuts {
        new: Vec::new(),
        stays: false,
    };
    for &group in groups {
        let source = Source::Halftone(group);
        if let Some(stays) = stays.get(&(rule, source.clone())) {
            cuts.stays |= stays;
            continue;
        }
        let states = holders.states.get(group).into_iter().flatten();
        let states = states.inspect(|_| step());
        let states = states.map(|(holder, path)| (*holder, (path.clone(), ht.clone())));
        cuts.new.push((Some(source), states.collect()));
    }
    Ok(cuts)
}

/// The holder of a graphics key: the object, or the direct dictionary at the way the place names.
fn graphics_holder(store: &Store, place: &Place) -> Holder {
    if place.span.is_some() {
        return None;
    }
    let id = place.object?;
    let Some(name) = &place.key else {
        return Some((id, Vec::new()));
    };
    let path = keys_of(name)?;
    walk(dict_of(&*held(store, id)?)?, &path)?;
    Some((id, path))
}

/// The object `id`.
fn held(store: &Store, id: ObjId) -> Option<Arc<Parsed>> {
    store.get(id).ok()?
}

/// The dictionary of `object` (a stream's dictionary for a stream).
pub(crate) fn dict_of(object: &Parsed) -> Option<&Dict> {
    match &object.body {
        Body::Object(Object::Dict(dict)) => Some(dict),
        Body::Stream(stream) => Some(&stream.dict),
        Body::Object(_) => None,
    }
}

/// The dictionary at `path` below `dict`, direct keys only.
pub(crate) fn walk<'d>(dict: &'d Dict, path: &[Name]) -> Option<&'d Dict> {
    path.iter()
        .try_fold(dict, |dict, key| match dict.get(key.as_bytes()) {
            Some(Object::Dict(inner)) => Some(inner),
            _ => None,
        })
}

/// The object and the path of the dictionary the catalog holds at `key`.
fn under_catalog(doc: &Document, key: &[u8]) -> Holder {
    let root = doc.store().root()?;
    match dict_of(&*held(doc.store(), root)?)?.get(key)? {
        value @ Object::Ref(_) => Some((chain::id(doc, value)?, Vec::new())),
        Object::Dict(_) => Some((root, vec![Name::new(key)])),
        _ => None,
    }
}

/// Where the `/AP` of annotation `id` lies.
fn looks(doc: &Document, directs: &Directs, id: ObjId) -> Option<Spot> {
    let (shared, own) = directs.with(doc, id, |annotation| match annotation.get(b"AP") {
        Some(Object::Dict(_)) => (None, true),
        Some(value) => (chain::id(doc, value), false),
        None => (None, false),
    })?;
    match shared {
        Some(shared) => Some((shared, Vec::new())),
        None => own.then(|| (id, vec![Name::new(*b"AP")])),
    }
}

/// The keys other than `/N` of the `/AP` at `spot`; no `/N` — `None`.
fn other_looks(doc: &Document, directs: &Directs, (id, path): &Spot) -> Option<Vec<Name>> {
    directs.with(doc, *id, |dict| {
        let ap = walk(dict, path)?;
        let others = ap.iter().map(|(key, _)| key);
        let others = others.filter(|key| key.as_bytes() != b"N").cloned();
        ap.contains_key(b"N").then(|| others.collect())
    })?
}

/// The keys to remove for the finding of `rule` (local id) at `place`.
pub(crate) fn cuts_for(
    doc: &Document,
    directs: &Directs,
    number: u8,
    rule: &'static str,
    place: &Place,
    known: &mut Known,
) -> Result<Cuts, String> {
    let store = doc.store();
    if is_halftone(number, rule) {
        return halftone_cuts(doc, rule, place, known);
    }
    if matches!(rule, "6.3.3-2" | "6.5.3-4") {
        let refused = || "/AP of the annotation is no dictionary with /N".to_owned();
        let spot = place.object.and_then(|id| looks(doc, directs, id));
        let spot = spot.ok_or_else(refused)?;
        let source = Source::Looks(spot.clone());
        if let Some(stays) = known.stays.get(&(rule, source.clone())) {
            return Ok(Cuts {
                new: Vec::new(),
                stays: *stays,
            });
        }
        let keys = other_looks(doc, directs, &spot).ok_or_else(refused)?;
        let cuts = found(doc, directs, Some(spot), keys)?;
        return Ok(Cuts::new(Some(source), cuts));
    }
    let named = Name::new(place.key.clone().unwrap_or_default());
    if let Some((_, keys)) = graphics(number).iter().find(|(id, _)| *id == rule) {
        let holder = graphics_holder(store, place);
        let keys = keys.iter().map(|key| Name::new(*key)).collect();
        return Ok(Cuts::new(None, found(doc, directs, holder, keys)?));
    }
    let (holder, keys): (Holder, Vec<Name>) = match rule {
        "6.10-1" => (
            under_catalog(doc, b"Names"),
            vec![Name::new(*b"AlternatePresentations")],
        ),
        "6.1.12-1" => (under_catalog(doc, b"Perms"), vec![named]),
        "6.1.11-2" => (
            under_catalog(doc, b"Names"),
            vec![Name::new(*b"EmbeddedFiles")],
        ),
        "6.1.11-1" => (
            place.object.map(|id| (id, Vec::new())),
            vec![Name::new(*b"EF")],
        ),
        "6.4.1-1" => (
            place.object.map(|id| (id, Vec::new())),
            vec![Name::new(*b"A"), Name::new(*b"AA")],
        ),
        "6.9-1" | "6.4.1-3" | "6.4.2-1" => (
            match place.object {
                Some(id) => Some((id, Vec::new())),
                None => under_catalog(doc, b"AcroForm"),
            },
            vec![named],
        ),
        _ => (place.object.map(|id| (id, Vec::new())), vec![named]),
    };
    Ok(Cuts::new(None, found(doc, directs, holder, keys)?))
}

/// Whether the key of `cut` in object `id` refers to null: null itself, a null object or no object.
pub(crate) fn is_null(doc: &Document, directs: &Directs, id: ObjId, (path, key): &Cut) -> bool {
    let null = |dict: &Dict| {
        let value = walk(dict, path).and_then(|dict| dict.get(key.as_bytes()));
        value.is_some_and(|value| no_value(doc, value))
    };
    directs.with(doc, id, null).unwrap_or(false)
}

/// The keys of `keys` present at `holder` (`/Subtype2` only with the value `/PS`, `/TR2`
/// only with a value other than `/Default`, `/Interpolate` only with one other than
/// `false`).
fn found(
    doc: &Document,
    directs: &Directs,
    holder: Holder,
    keys: Vec<Name>,
) -> Result<Vec<(ObjId, Cut)>, String> {
    let Some((id, path)) = holder else {
        return Err("the dictionary of the key is not an object the step can edit".into());
    };
    let present = |dict: &Dict| {
        let dict = walk(dict, &path)?;
        let keys = keys.into_iter().filter(|key| {
            let Some(value) = dict.get(key.as_bytes()) else {
                return false;
            };
            let value = chain::read(doc, value);
            let name = value.as_ref().and_then(Got::name);
            match key.as_bytes() {
                b"Subtype2" => name == Some(b"PS".as_slice()),
                b"TR2" => name != Some(b"Default".as_slice()),
                b"Interpolate" => !matches!(
                    value.as_ref().and_then(Got::object),
                    Some(Object::Bool(false))
                ),
                _ => !key.as_bytes().is_empty(),
            }
        });
        Some(keys.collect::<Vec<_>>())
    };
    let keys = directs
        .with(doc, id, present)
        .flatten()
        .ok_or_else(|| format!("object {} {} holds no dictionary there", id.num, id.r#gen))?;
    let found: Vec<_> = keys
        .into_iter()
        .map(|key| (id, (path.clone(), key)))
        .collect();
    if found.is_empty() {
        return Err(format!(
            "the key the finding names is not in object {} {}",
            id.num, id.r#gen
        ));
    }
    Ok(found)
}

/// `edit` of the dictionary at `path` of `dict`, direct keys only; `false` — there is none. The
/// dictionaries on the way are taken out and put back, not copied: many edits can go through one large
/// dictionary.
pub(crate) fn at(dict: &mut Dict, path: &[Name], edit: &mut dyn FnMut(&mut Dict)) -> bool {
    let Some((first, rest)) = path.split_first() else {
        edit(dict);
        return true;
    };
    if !matches!(dict.get(first.as_bytes()), Some(Object::Dict(_))) {
        return false;
    }
    let Some(Object::Dict(mut inner)) = dict.insert(first.clone(), Object::Null) else {
        return false;
    };
    let done = at(&mut inner, rest, edit);
    dict.insert(first.clone(), Object::Dict(inner));
    done
}

/// A dictionary: its object and the way of direct dictionaries in it, empty for the object itself.
pub(crate) type Spot = (ObjId, Path);

/// Keys to set by object: the way of the dictionary, the key, its value (`None` — the key leaves).
pub(crate) type Sets = BTreeMap<ObjId, Vec<(Path, Name, Option<Object>)>>;

/// Make the edits, each object once: many can go to the values of one large object.
pub(crate) fn set(batch: &mut Batch<'_>, sets: Sets) -> Result<(), Error> {
    for (id, sets) in sets {
        batch.edit(id, |put| {
            let (Put::Object(Object::Dict(dict)) | Put::Stream { dict, .. }) = put else {
                return Ok(());
            };
            for (path, key, value) in sets {
                at(dict, &path, &mut |dict| {
                    match &value {
                        Some(value) => dict.insert(key.clone(), value.clone()),
                        None => dict.remove(key.as_bytes()),
                    };
                });
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// Remove the keys of `cuts`, all at one path, from `dict` in one pass; the names of those that were
/// there.
fn cut(dict: &mut Dict, cuts: &[&Cut]) -> Vec<String> {
    let mut names = Vec::new();
    let Some((path, _)) = cuts.first() else {
        return names;
    };
    at(dict, path, &mut |dict| {
        crate::tally::add("passes", 1);
        let keys = cuts.iter().map(|(_, key)| key);
        let there: BTreeSet<&Name> = keys
            .filter(|key| dict.contains_key(key.as_bytes()))
            .collect();
        dict.retain(|key, _| !there.contains(key));
        for key in there {
            let mut name = String::new();
            for step in path.iter().chain(std::iter::once(key)) {
                name.push('/');
                name.push_str(&String::from_utf8_lossy(step.as_bytes()));
            }
            names.push(name);
        }
    });
    names
}

/// Make the removals; returns per object changed the keys removed, for `pdfa.removed`.
pub(crate) fn run(
    batch: &mut Batch<'_>,
    cuts: &BTreeMap<ObjId, BTreeSet<Cut>>,
) -> Result<Vec<(ObjId, Vec<String>)>, Error> {
    let mut removed = Vec::new();
    for (&id, list) in cuts {
        let mut names = Vec::new();
        batch.edit(id, |value| {
            let dict = match value {
                Put::Object(Object::Dict(dict)) | Put::Stream { dict, .. } => dict,
                Put::Object(_) => return Ok(()),
            };
            // In the order of path and key: the cuts of one dictionary stand together.
            let cuts: Vec<&Cut> = list.iter().collect();
            for cuts in cuts.chunk_by(|left, right| left.0 == right.0) {
                names.extend(cut(dict, cuts));
            }
            Ok(())
        })?;
        if !names.is_empty() {
            removed.push((id, names));
        }
    }
    Ok(removed)
}

#[cfg(test)]
thread_local! {
    /// The states with `/HT` looked at on this thread.
    static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use ifpdf_conform::Place;
    use ifpdf_cos::ObjId;
    use ifpdf_model::{Bytes, Document, Limits};

    use super::{STEPS, halftone_cuts};

    /// The states looked at for a finding on each of `n` single halftones, each in a state of its own.
    fn steps(n: usize) -> usize {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_owned(),
        ];
        objects.extend((0..n).map(|at| format!("<< /Type /ExtGState /HT {} 0 R >>", 4 + n + at)));
        objects.extend((0..n).map(|_| "<< /Type /Halftone /HalftoneType 1 >>".to_owned()));
        let objects: Vec<Vec<u8>> = objects.into_iter().map(String::into_bytes).collect();
        let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
        let doc = Document::open(bytes, &Limits::default()).expect("opens");
        STEPS.with(|steps| steps.set(0));
        let mut known = super::Known::default();
        for at in 0..n {
            let number = |at: usize| u32::try_from(at).expect("a small number");
            let id = |at: usize| ObjId {
                num: number(at),
                r#gen: 0,
            };
            let place = Place {
                object: Some(id(4 + n + at)),
                ..Place::default()
            };
            let cuts =
                halftone_cuts(&doc, "6.2.5-4", &place, &mut known).expect("a state names it");
            let cuts = cuts.new.iter().flat_map(|(_, cuts)| cuts);
            let holders: Vec<ObjId> = cuts.map(|(holder, _)| *holder).collect();
            assert_eq!(holders, [id(4 + at)]);
        }
        STEPS.with(std::cell::Cell::get)
    }

    /// A finding on a halftone looks at the states of that halftone, not at every state of the document.
    #[test]
    fn a_finding_looks_at_the_states_of_its_halftone() {
        const N: usize = 200;
        let (one, two) = (steps(N), steps(2 * N));
        assert!(one >= N, "{one} steps for {N} states");
        assert!(two <= 2 * one, "{two} steps for twice the states of {one}");
    }

    /// The keys of one dictionary leave it in one pass, named in the order of the cuts; one that is not
    /// there is not named. Catches a pass for each key.
    #[test]
    fn keys_leave_in_one_pass() {
        const KEYS: usize = 2_000;
        let keys: String = (0..KEYS).map(|at| format!("/k{at} 1 ")).collect();
        let below = "/Below << /a 1 /b 2 /c 3 >>";
        let mut doc = crate::tally::testing::open(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_vec(),
            format!("<< /N 3 0 R {keys} {below} >>").into_bytes(),
        ]);
        let id = ObjId { num: 4, r#gen: 0 };
        let name = |name: String| ifpdf_cos::Name::new(name);
        let mut cuts: BTreeSet<super::Cut> = (0..KEYS)
            .map(|at| (Vec::new(), name(format!("k{at}"))))
            .collect();
        cuts.insert((Vec::new(), name("absent".into())));
        for key in ["a", "c", "d"] {
            cuts.insert((vec![name("Below".into())], name(key.into())));
        }
        crate::tally::testing::reset();
        let cut = crate::convert::batch(&mut doc, |batch| {
            super::run(batch, &BTreeMap::from([(id, cuts)]))
        })
        .expect("edits");
        let passes = crate::tally::testing::of("passes");
        let mut names: Vec<String> = (0..KEYS).map(|at| format!("/k{at}")).collect();
        names.sort();
        names.extend(["/Below/a".to_owned(), "/Below/c".to_owned()]);
        assert_eq!(cut, [(id, names)]);
        let left = doc.get(id).expect("reads").expect("there");
        let left: Vec<_> = super::dict_of(&left)
            .expect("a dictionary")
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    value.as_dict().map(|below| below.iter().count()),
                )
            })
            .collect();
        assert_eq!(
            left,
            [(name("N".into()), None), (name("Below".into()), Some(1))]
        );
        assert_eq!(passes, 2, "one for each dictionary");
    }
}
