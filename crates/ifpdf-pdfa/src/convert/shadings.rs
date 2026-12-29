//! Shadings of shading patterns under a `/Default*` space (T132). ISO 32000-1, 8.6.5.6 remaps a
//! device space selected for painting through the `/Default*` entry of the current resource
//! dictionary, the shading dictionary's space included; the check takes the `/Default*` of the
//! resources that name the pattern for the shading of a shading pattern, veraPDF 1.30.4 does not.
//! So the shading gets that `/Default*` space as its own `/ColorSpace`: the colour a conforming
//! reader paints is the same.
//!
//!
//! Runs on every converted file, after the fields: a shading pattern (`/PatternType 2`) named in
//! the `/Pattern` resources of a resource dictionary whose `/ColorSpace` holds the `/Default*` of
//! the family of the shading's device `/ColorSpace`; the pattern is an object or a direct dictionary,
//! known by its object and the way in it. Two resource dictionaries can name one `/Pattern` dictionary
//! (a page with its copy of an inherited `/Resources`): its names count once. The shading is edited in place when every use
//! of the pattern is under equal `/Default*` values and the shading has no other use; a shared
//! shading dictionary is copied (copy on write) and the pattern names the copy. Anything else (a
//! pattern also used without that `/Default*` or under another one, a shared shading stream, a
//! device space inside an `Indexed`, `Separation` or `DeviceN` space of the
//! shading) keeps the claim back: the device colour rule of the family, class `Cannot`.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::Error;
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Parsed, Put, Store};
use ifpdf_model::{Batch, Document};

use super::plan::Item;
use super::removals::{Sets, Spot, dict_of, set, walk};
use crate::chain;

/// Device family names and their `/Default*` keys (ISO 32000-1, 8.6.5.6).
const FAMILIES: [(&[u8], &[u8]); 3] = [
    (b"DeviceGray", b"DefaultGray"),
    (b"DeviceRGB", b"DefaultRGB"),
    (b"DeviceCMYK", b"DefaultCMYK"),
];

/// Device colour rules of part `number` by family (Gray, RGB, CMYK), full ids.
fn rule(number: u8, family: usize) -> &'static str {
    let local = if number == 1 {
        ["6.2.3.3-3", "6.2.3.3-1", "6.2.3.3-2"]
    } else {
        ["6.2.4.3-4", "6.2.4.3-2", "6.2.4.3-3"]
    };
    let id = format!("pdfa{number}:{}", local.get(family).unwrap_or(&""));
    crate::RULES
        .iter()
        .find(|entry| entry.rule.id == id)
        .map_or("pdfa", |entry| entry.rule.id)
}

/// The dictionary at the end of the references of `object` (a stream's dictionary for a stream).
fn dict_at(doc: &Document, object: &Object) -> Option<Dict> {
    match object {
        Object::Dict(dict) => Some(dict.clone()),
        Object::Ref(id) => match &chain::get(doc, *id).ok()??.1.body {
            Body::Object(Object::Dict(dict)) => Some(dict.clone()),
            Body::Stream(stream) => Some(stream.dict.clone()),
            Body::Object(_) => None,
        },
        _ => None,
    }
}

/// The dictionary `value`, the entry `name` of the one at `base`: the object at the end of its
/// references, or the way one step longer.
fn below(doc: &Document, base: &Spot, name: &Name, value: &Object) -> Spot {
    chain::id(doc, value).map_or_else(
        || {
            let mut way = base.1.clone();
            way.push(name.clone());
            (base.0, way)
        },
        |id| (id, Vec::new()),
    )
}

/// The dictionary at `spot`.
fn dict_there(doc: &Document, spot: &Spot) -> Option<Dict> {
    let held = doc.get(spot.0).ok()??;
    Some(walk(dict_of(&held)?, &spot.1)?.clone())
}

/// The colour space `space` with its reference, or those of its items, named by the ends of the
/// chains: two names of one profile are one space.
fn at_ends(doc: &Document, space: &Object) -> Object {
    let end = |object: &Object| chain::id(doc, object).map_or_else(|| object.clone(), Object::Ref);
    match space {
        Object::Array(items) => Object::Array(items.iter().map(end).collect()),
        other => end(other),
    }
}

/// Family index of a device family name.
fn family_of(name: &[u8]) -> Option<usize> {
    FAMILIES.iter().position(|(device, _)| *device == name)
}

/// Families named inside the array space `items` .
fn inner_families(doc: &Document, items: &[Object]) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    for item in items {
        match chain::object(doc, item) {
            Some(Object::Name(name)) => found.extend(family_of(name.as_bytes())),
            Some(Object::Array(inner)) => {
                for value in &inner {
                    if let Some(Object::Name(name)) = chain::object(doc, value) {
                        found.extend(family_of(name.as_bytes()));
                    }
                }
            }
            _ => {}
        }
    }
    found
}

/// One use of a shading pattern: the `/Default*` value of the shading's family in the
/// resources naming it (`None` — those resources have none).
struct Uses {
    family: usize,
    defaults: Vec<Option<Object>>,
    /// The names of the pattern: each `/Pattern` dictionary with the name there.
    names: BTreeSet<Spot>,
}

/// References to each of `ids` from the live objects of `doc`, through chains too: a link of a chain
/// is another name of its end, not a user of it.
fn references(doc: &Document, ids: &BTreeSet<ObjId>) -> BTreeMap<ObjId, usize> {
    let mut names: BTreeMap<ObjId, ObjId> = ids.iter().map(|id| (*id, *id)).collect();
    let (counts, links) = counted(doc.store(), &names);
    if links.is_empty() {
        return counts;
    }
    for link in links {
        if let Some(end) = chain::id(doc, &Object::Ref(link)).filter(|end| ids.contains(end)) {
            names.insert(link, end);
        }
    }
    counted(doc.store(), &names).0
}

/// How many references name each object by one of `names`, and the objects whose value is a
/// reference.
fn counted(store: &Store, names: &BTreeMap<ObjId, ObjId>) -> (BTreeMap<ObjId, usize>, Vec<ObjId>) {
    fn walk(object: &Object, ids: &BTreeMap<ObjId, ObjId>, counts: &mut BTreeMap<ObjId, usize>) {
        match object {
            Object::Ref(id) => {
                if let Some(end) = ids.get(id) {
                    *counts.entry(*end).or_default() += 1;
                }
            }
            Object::Array(items) => items.iter().for_each(|item| walk(item, ids, counts)),
            Object::Dict(dict) => dict.iter().for_each(|(_, value)| walk(value, ids, counts)),
            _ => {}
        }
    }
    let (mut counts, mut links) = (BTreeMap::new(), Vec::new());
    if names.is_empty() {
        return (counts, links);
    }
    for number in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(number) else {
            continue;
        };
        let Ok(Some(parsed)) = store.get(ObjId { num: number, r#gen }) else {
            continue;
        };
        match &parsed.body {
            Body::Object(Object::Ref(_)) => links.push(ObjId { num: number, r#gen }),
            Body::Object(object) => walk(object, names, &mut counts),
            Body::Stream(stream) => {
                for (_, value) in stream.dict.iter() {
                    walk(value, names, &mut counts);
                }
            }
        }
    }
    (counts, links)
}

/// Fix the shadings of `doc` for part `number`; returns the number of objects changed
/// and the items that keep the claim back.
pub(crate) fn run(doc: &mut Document, number: u8) -> Result<(usize, Vec<Item>), Error> {
    let store = doc.store();
    let mut blocked = Vec::new();
    let mut uses: BTreeMap<Spot, Uses> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for num in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(num) else {
            continue;
        };
        let holder = ObjId { num, r#gen };
        // The object itself: a link of a chain is another name of a holder met by its own number.
        let dict = match store.get(holder).ok().flatten().as_deref() {
            Some(Parsed {
                body: Body::Object(Object::Dict(dict)),
                ..
            }) => dict.clone(),
            Some(Parsed {
                body: Body::Stream(stream),
                ..
            }) => stream.dict.clone(),
            _ => continue,
        };
        let Some(value) = dict.get(b"Resources") else {
            continue;
        };
        let key = chain::id(doc, value).unwrap_or(holder);
        if !seen.insert(key) {
            continue;
        }
        let Some(resources) = dict_at(doc, value) else {
            continue;
        };
        let Some(listed) = resources.get(b"Pattern") else {
            continue;
        };
        let Some(patterns) = dict_at(doc, listed) else {
            continue;
        };
        let own = below(doc, &(holder, Vec::new()), &Name::new(*b"Resources"), value);
        let own = below(doc, &own, &Name::new(*b"Pattern"), listed);
        let colour = resources
            .get(b"ColorSpace")
            .and_then(|c| dict_at(doc, c))
            .unwrap_or_default();
        let defaulted = |family: usize| {
            FAMILIES
                .get(family)
                .and_then(|(_, key)| Some(at_ends(doc, colour.get(key)?)))
        };
        for (name, entry) in patterns.iter() {
            let Some(pattern) = dict_at(doc, entry) else {
                continue;
            };
            let kind = pattern.get(b"PatternType");
            if kind.and_then(|kind| chain::object(doc, kind)?.as_int()) != Some(2) {
                continue;
            }
            let Some(shading) = pattern.get(b"Shading").and_then(|s| dict_at(doc, s)) else {
                continue;
            };
            let space = shading
                .get(b"ColorSpace")
                .and_then(|space| chain::object(doc, space));
            let spot = below(doc, &own, name, entry);
            let mut named = own.clone();
            named.1.push(name.clone());
            match space {
                Some(Object::Name(name)) => {
                    let Some(family) = family_of(name.as_bytes()) else {
                        continue;
                    };
                    let found = uses.entry(spot).or_insert_with(|| Uses {
                        family,
                        defaults: Vec::new(),
                        names: BTreeSet::new(),
                    });
                    found.defaults.push(defaulted(family));
                    found.names.insert(named);
                }
                Some(Object::Array(items)) => {
                    for family in inner_families(doc, &items) {
                        if defaulted(family).is_some() {
                            blocked.push(Item {
                                rule: rule(number, family),
                                object: Some(spot.0),
                                reason: "a device space inside the shading space of a pattern \
                                         under /Default*"
                                    .into(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // Patterns every use of which is under one `/Default*` value.
    let mut fixes: Vec<(Spot, Object)> = Vec::new();
    let objects = uses.keys().filter(|(_, way)| way.is_empty());
    let patterns: BTreeSet<ObjId> = objects.map(|(id, _)| *id).collect();
    let counts = references(doc, &patterns);
    for (spot, found) in &uses {
        if found.defaults.iter().all(Option::is_none) {
            continue;
        }
        let first = found.defaults.first().cloned().flatten();
        let one = found.defaults.iter().all(|value| *value == first);
        // A direct pattern has the one name it stands under.
        let known = !spot.1.is_empty() || counts.get(&spot.0) == Some(&found.names.len());
        match first {
            Some(value) if one && known => fixes.push((spot.clone(), value)),
            _ => blocked.push(Item {
                rule: rule(number, found.family),
                object: Some(spot.0),
                reason: "a shading pattern used under different /Default* spaces or elsewhere"
                    .into(),
            }),
        }
    }
    // Shadings by reference: edited in place when the fixed patterns are all their uses.
    let mut by_shading: BTreeMap<ObjId, Vec<(Spot, Object)>> = BTreeMap::new();
    let mut direct = Vec::new();
    for (pattern, value) in fixes {
        let shading =
            dict_there(doc, &pattern).and_then(|pattern| chain::id(doc, pattern.get(b"Shading")?));
        match shading {
            Some(shading) => {
                by_shading
                    .entry(shading)
                    .or_default()
                    .push((pattern, value));
            }
            _ => direct.push((pattern, value)),
        }
    }
    let shadings: BTreeSet<ObjId> = by_shading.keys().copied().collect();
    let shading_counts = references(doc, &shadings);
    let mut edits: Vec<(ObjId, Object)> = Vec::new();
    let mut copies: Vec<(Spot, Dict)> = Vec::new();
    for (shading, users) in by_shading {
        let Some(value) = users.first().map(|(_, value)| value.clone()) else {
            continue;
        };
        let one = users.iter().all(|(_, other)| *other == value);
        if one && shading_counts.get(&shading) == Some(&users.len()) {
            edits.push((shading, value));
            continue;
        }
        match store.get(shading).ok().flatten().map(|p| p.body.clone()) {
            Some(Body::Object(Object::Dict(dict))) => {
                for (pattern, value) in users {
                    let mut copy = dict.clone();
                    copy.insert(Name::new("ColorSpace"), value);
                    copies.push((pattern, copy));
                }
            }
            _ => {
                for (pattern, _) in users {
                    blocked.push(Item {
                        rule: rule(number, uses.get(&pattern).map_or(1, |u| u.family)),
                        object: Some(pattern.0),
                        reason: "a shared shading stream of a pattern under /Default*".into(),
                    });
                }
            }
        }
    }
    if edits.is_empty() && copies.is_empty() && direct.is_empty() {
        return Ok((0, blocked));
    }
    let changed = super::batch(doc, |batch: &mut Batch<'_>| {
        let (space, shading) = (Name::new(*b"ColorSpace"), Name::new(*b"Shading"));
        let changed = edits.len() + 2 * copies.len() + direct.len();
        let mut sets = Sets::new();
        for (id, value) in edits {
            let sets = sets.entry(id).or_default();
            sets.push((Vec::new(), space.clone(), Some(value)));
        }
        for ((id, way), copy) in copies {
            let copy = Object::Ref(batch.add(Put::Object(Object::Dict(copy)))?);
            let sets = sets.entry(id).or_default();
            sets.push((way, shading.clone(), Some(copy)));
        }
        for ((id, mut way), value) in direct {
            way.push(shading.clone());
            let sets = sets.entry(id).or_default();
            sets.push((way, space.clone(), Some(value)));
        }
        set(batch, sets)?;
        Ok(changed)
    })?;
    Ok((changed, blocked))
}
