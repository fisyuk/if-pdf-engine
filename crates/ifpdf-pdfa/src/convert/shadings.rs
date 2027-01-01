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
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_conform::Error;
use ifpdf_cos::{Body, Dict, ErrorKind, Name, ObjId, Object, Parsed, Put, Store};
use ifpdf_model::{Batch, Document};

use super::plan::Item;
use super::removals::{Sets, Spot, dict_of, set, walk};
use crate::chain;
use crate::checks::Got;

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

/// A dictionary where it lies: a value, or the object at the end of its references (the dictionary of a
/// stream for a stream).
enum At<'o> {
    Direct(&'o Dict),
    Held(Arc<Parsed>),
}

impl<'o> At<'o> {
    fn of(doc: &Document, object: &'o Object) -> Option<Self> {
        match object {
            Object::Dict(dict) => Some(Self::Direct(dict)),
            Object::Ref(id) => Some(Self::Held(chain::get(doc, *id).ok()??.1)),
            _ => None,
        }
    }

    fn dict(&self) -> Option<&Dict> {
        match self {
            Self::Direct(dict) => Some(dict),
            Self::Held(held) => dict_of(held),
        }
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
        match chain::read(doc, item).as_ref().and_then(Got::object) {
            Some(Object::Name(name)) => found.extend(family_of(name.as_bytes())),
            Some(Object::Array(inner)) => {
                for value in inner {
                    if let Some(name) = chain::read(doc, value).as_ref().and_then(Got::name) {
                        found.extend(family_of(name));
                    }
                }
            }
            _ => {}
        }
    }
    found
}

/// The `/Default*` spaces of a `/ColorSpace` dictionary, in the order of [`FAMILIES`].
type Defaults = [Option<Arc<Object>>; 3];

/// What the resource dictionaries over a pattern give for one family.
#[derive(Clone)]
struct Given {
    /// The `/Default*` space of the first; `None` — it has none.
    first: Option<Arc<Object>>,
    /// Whether the others give the same.
    equal: bool,
    /// Whether any gives one.
    any: bool,
}

impl Given {
    fn add(into: &mut Option<Self>, other: Self) {
        crate::tally::add("shadings", 1);
        match into {
            Some(given) => {
                let same = match (&given.first, &other.first) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
                    (None, None) => true,
                    _ => false,
                };
                given.equal &= same && other.equal;
                given.any |= other.any;
            }
            None => *into = Some(other),
        }
    }
}

/// The device spaces in the shading of a pattern.
enum Space {
    /// The space itself, by its family.
    Own(usize),
    /// The families inside an array space.
    Inner(BTreeSet<usize>),
}

/// A `/Pattern` dictionary: its shading patterns, read once, and what the resource dictionaries that name
/// it give, by family.
struct Patterns {
    list: Vec<(Spot, Space)>,
    given: [Option<Given>; 3],
}

/// The shading patterns with a device space of the `/Pattern` dictionary `patterns` at `own`.
fn listed(doc: &Document, own: &Spot, patterns: &Dict) -> Vec<(Spot, Space)> {
    let mut list = Vec::new();
    for (name, entry) in patterns.iter() {
        crate::tally::add("shadings", 1);
        let pattern = At::of(doc, entry);
        let Some(pattern) = pattern.as_ref().and_then(At::dict) else {
            continue;
        };
        let kind = pattern.get(b"PatternType");
        if kind.and_then(|kind| chain::read(doc, kind)?.int()) != Some(2) {
            continue;
        }
        let shading = pattern.get(b"Shading").and_then(|s| At::of(doc, s));
        let Some(shading) = shading.as_ref().and_then(At::dict) else {
            continue;
        };
        let space = shading.get(b"ColorSpace");
        let space = space.and_then(|space| chain::read(doc, space));
        let space = match space.as_ref().and_then(Got::object) {
            Some(Object::Name(name)) => family_of(name.as_bytes()).map(Space::Own),
            Some(Object::Array(items)) => Some(Space::Inner(inner_families(doc, items))),
            _ => None,
        };
        list.extend(space.map(|space| (below(doc, own, name, entry), space)));
    }
    list
}

/// The [`Defaults`] of the `/ColorSpace` dictionary `spaces`.
fn defaults(doc: &Document, spaces: &Dict) -> Defaults {
    crate::tally::add("shadings", 1);
    FAMILIES.map(|(_, key)| Some(Arc::new(at_ends(doc, spaces.get(key)?))))
}

/// One shading pattern under all the resource dictionaries that name it.
struct Uses {
    family: usize,
    given: Option<Given>,
    /// The number of its names in `/Pattern` dictionaries.
    names: usize,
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

/// The array items and dictionary pairs of `dict` with those inside it.
fn items_of(dict: &Dict) -> usize {
    let values = dict.iter().map(|(_, value)| value).collect();
    dict.len().saturating_add(items_in(values))
}

/// The array items and dictionary pairs inside the values `open`.
fn items_in(mut open: Vec<&Object>) -> usize {
    let mut total = 0usize;
    while let Some(value) = open.pop() {
        match value {
            Object::Array(items) => {
                total = total.saturating_add(items.len());
                open.extend(items);
            }
            Object::Dict(dict) => {
                total = total.saturating_add(dict.len());
                open.extend(dict.iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
    total
}

/// The bytes of the strings and names of `value`, the keys too.
fn text_in(value: &Object) -> usize {
    let (mut total, mut open) = (0usize, vec![value]);
    while let Some(value) = open.pop() {
        match value {
            Object::Str(text) => total = total.saturating_add(text.len()),
            Object::Name(name) => total = total.saturating_add(name.as_bytes().len()),
            Object::Array(items) => open.extend(items),
            Object::Dict(dict) => {
                for (key, value) in dict.iter() {
                    total = total.saturating_add(key.as_bytes().len());
                    open.push(value);
                }
            }
            _ => {}
        }
    }
    total
}

/// Patterns, each with the space its shading gets.
type Fixes = Vec<(Spot, Arc<Object>)>;

/// Fix the shadings of `doc` for part `number`; returns the number of objects changed
/// and the items that keep the claim back.
pub(crate) fn run(doc: &mut Document, number: u8) -> Result<(usize, Vec<Item>), Error> {
    let store = doc.store();
    let mut blocked = Vec::new();
    let mut named: BTreeMap<Spot, Patterns> = BTreeMap::new();
    let mut colours: BTreeMap<ObjId, Defaults> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for num in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(num) else {
            continue;
        };
        let holder = ObjId { num, r#gen };
        // The object itself: a link of a chain is another name of a holder met by its own number.
        let Some(held) = store.get(holder).ok().flatten() else {
            continue;
        };
        let Some(value) = dict_of(&held).and_then(|dict| dict.get(b"Resources")) else {
            continue;
        };
        let key = chain::id(doc, value).unwrap_or(holder);
        if !seen.insert(key) {
            continue;
        }
        let resources = At::of(doc, value);
        let Some(resources) = resources.as_ref().and_then(At::dict) else {
            continue;
        };
        let Some(listing) = resources.get(b"Pattern") else {
            continue;
        };
        let patterns = At::of(doc, listing);
        let Some(patterns) = patterns.as_ref().and_then(At::dict) else {
            continue;
        };
        let own = below(doc, &(holder, Vec::new()), &Name::new(*b"Resources"), value);
        let own = below(doc, &own, &Name::new(*b"Pattern"), listing);
        let spaces = resources.get(b"ColorSpace");
        let read = || {
            let spaces = spaces.and_then(|spaces| At::of(doc, spaces));
            let spaces = spaces.as_ref().and_then(At::dict);
            spaces.map_or_else(Defaults::default, |spaces| defaults(doc, spaces))
        };
        let colour = match spaces.and_then(|spaces| chain::id(doc, spaces)) {
            Some(id) => colours.entry(id).or_insert_with(read).clone(),
            None => read(),
        };
        let patterns = match named.entry(own) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let list = listed(doc, entry.key(), patterns);
                let given = [None, None, None];
                entry.insert(Patterns { list, given })
            }
        };
        for (given, first) in patterns.given.iter_mut().zip(colour) {
            let any = first.is_some();
            let equal = true;
            Given::add(given, Given { first, equal, any });
        }
    }
    let mut uses: BTreeMap<Spot, Uses> = BTreeMap::new();
    let mut inside: BTreeSet<(Spot, usize)> = BTreeSet::new();
    for Patterns { list, given } in named.into_values() {
        let of = |family: usize| given.get(family).and_then(Option::as_ref);
        for (spot, space) in list {
            match space {
                Space::Own(family) => {
                    let found = uses.entry(spot).or_insert(Uses {
                        family,
                        given: None,
                        names: 0,
                    });
                    if let Some(given) = of(family) {
                        Given::add(&mut found.given, given.clone());
                    }
                    found.names += 1;
                }
                Space::Inner(families) => {
                    let under = |family: &usize| of(*family).is_some_and(|given| given.any);
                    let families = families.into_iter().filter(under);
                    inside.extend(families.map(|family| (spot.clone(), family)));
                }
            }
        }
    }
    for (spot, family) in inside {
        blocked.push(Item {
            rule: rule(number, family),
            object: Some(spot.0),
            reason: "a device space inside the shading space of a pattern under /Default*".into(),
        });
    }
    // Patterns every use of which is under one `/Default*` value.
    let mut fixes: Fixes = Vec::new();
    let objects = uses.keys().filter(|(_, way)| way.is_empty());
    let patterns: BTreeSet<ObjId> = objects.map(|(id, _)| *id).collect();
    let counts = references(doc, &patterns);
    for (spot, found) in &uses {
        let Some(given) = found.given.as_ref().filter(|given| given.any) else {
            continue;
        };
        // A direct pattern has the one name it stands under.
        let known = !spot.1.is_empty() || counts.get(&spot.0) == Some(&found.names);
        match &given.first {
            Some(value) if given.equal && known => fixes.push((spot.clone(), Arc::clone(value))),
            _ => blocked.push(Item {
                rule: rule(number, found.family),
                object: Some(spot.0),
                reason: "a shading pattern used under different /Default* spaces or elsewhere"
                    .into(),
            }),
        }
    }
    // Shadings by reference: edited in place when the fixed patterns are all their uses.
    let mut by_shading: BTreeMap<ObjId, Fixes> = BTreeMap::new();
    let mut direct = Vec::new();
    for (pattern, value) in fixes {
        let held = doc.get(pattern.0).ok().flatten();
        let dict = held.as_deref().and_then(dict_of);
        let dict = dict.and_then(|dict| walk(dict, &pattern.1));
        let shading = dict.and_then(|pattern| chain::id(doc, pattern.get(b"Shading")?));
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
    let mut edits: Vec<(ObjId, Arc<Object>)> = Vec::new();
    let mut copies: Vec<(Arc<Parsed>, Fixes)> = Vec::new();
    for (shading, users) in by_shading {
        let Some(value) = users.first().map(|(_, value)| Arc::clone(value)) else {
            continue;
        };
        let one = users
            .iter()
            .all(|(_, other)| Arc::ptr_eq(other, &value) || *other == value);
        if one && shading_counts.get(&shading) == Some(&users.len()) {
            edits.push((shading, value));
            continue;
        }
        match store.get(shading).ok().flatten() {
            Some(held) if matches!(held.body, Body::Object(Object::Dict(_))) => {
                copies.push((held, users));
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
    let laid: usize = copies.iter().map(|(_, users)| users.len()).sum();
    let changed = super::batch(doc, |batch: &mut Batch<'_>| {
        let (space, shading) = (Name::new(*b"ColorSpace"), Name::new(*b"Shading"));
        let changed = edits.len() + 2 * laid + direct.len();
        let mut sets = Sets::new();
        // All the copies, of a space or a shading, stay in the edits: what the store refuses in the
        // end is not made.
        let limits = batch.store().limits();
        let most = limits.edit_items();
        // The bound of the store for strings and names: it holds the texts of these copies and more.
        let room = limits.file_bytes.saturating_add(batch.store().text_room());
        let (mut held, mut texts) = (0usize, 0usize);
        // A copy of `value`, and `items` beside it.
        let mut count = |items: usize, value: &Object| -> Result<(), Error> {
            let limit = |text: String| ifpdf_cos::Error::new(ErrorKind::Limit, text);
            let items = items.saturating_add(items_in(vec![value]));
            held = held.saturating_add(items);
            if held > most {
                let text = "edit memory exceeds the file size limit";
                return Err(limit(text.to_owned()).into());
            }
            let text = text_in(value);
            texts = texts.saturating_add(text);
            if texts > room {
                return Err(limit(format!(
                    "strings and names of the changed objects take more than {room} bytes: the \
                     file size limit and the size of the sources"
                ))
                .into());
            }
            crate::tally::add("shading copies", items);
            crate::tally::add("shading texts", text);
            Ok(())
        };
        for (id, value) in edits {
            count(0, &value)?;
            let sets = sets.entry(id).or_default();
            sets.push((Vec::new(), space.clone(), Some(Object::clone(&value))));
        }
        for (original, users) in copies {
            let Some(dict) = dict_of(&original) else {
                continue;
            };
            let items = items_of(dict);
            for ((id, way), value) in users {
                count(items, &value)?;
                let mut copy = dict.clone();
                copy.insert(space.clone(), Object::clone(&value));
                let copy = Object::Ref(batch.add(Put::Object(Object::Dict(copy)))?);
                let sets = sets.entry(id).or_default();
                sets.push((way, shading.clone(), Some(copy)));
            }
        }
        for ((id, mut way), value) in direct {
            count(0, &value)?;
            way.push(shading.clone());
            let sets = sets.entry(id).or_default();
            sets.push((way, space.clone(), Some(Object::clone(&value))));
        }
        set(batch, sets)?;
        Ok(changed)
    })?;
    Ok((changed, blocked))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tally::testing as tally;
    use ifpdf_model::Bytes;

    const PATTERNS: usize = 100;

    /// 100 resource dictionaries over the `/Pattern` 4, each with a `/ColorSpace` of its own; the last
    /// one names the profile `last`. The patterns have the numbers from 7.
    fn file(space: &str, last: usize) -> Vec<Vec<u8>> {
        let named: String = (0..PATTERNS)
            .map(|at| format!("/P{at} {} 0 R ", 7 + at))
            .collect();
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_vec(),
            format!("<< {named} >>").into_bytes(),
            ifpdf_cos::testing::stream_object(b"p", "/N 3"),
            ifpdf_cos::testing::stream_object(b"q", "/N 3"),
        ];
        objects.extend((0..PATTERNS).map(|_| {
            format!("<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace {space} >> >>")
                .into_bytes()
        }));
        objects.extend((0..100).map(|at| {
            let profile = if at == 99 { last } else { 5 };
            let spaces = format!("<< /DefaultRGB [/ICCBased {profile} 0 R] >>");
            format!("<< /Resources << /Pattern 4 0 R /ColorSpace {spaces} >> >>").into_bytes()
        }));
        objects
    }

    /// The patterns many resource dictionaries share are read once, and so are the default spaces of
    /// each; every dictionary has its say.
    #[test]
    fn patterns_are_read_once() {
        let indexed = "[/Indexed /DeviceRGB 0 <000000>]";
        let mut over = Vec::new();
        for (name, space, last, fixed, kept) in [
            ("equal", "/DeviceRGB", 5, PATTERNS, 0),
            ("one other", "/DeviceRGB", 6, 0, PATTERNS),
            ("inside", indexed, 5, 0, PATTERNS),
        ] {
            let mut doc = tally::open(&file(space, last));
            tally::reset();
            let (changed, blocked) = run(&mut doc, 2).expect("runs");
            let steps = tally::of("shadings");
            // For each pattern its two entries, its shading's two, and its name; for each resource
            // dictionary its two entries and the default space.
            if steps > 2 * (5 * PATTERNS + 3 * 100) {
                over.push(format!("{name}: {steps} steps"));
            }
            assert_eq!(changed, fixed, "{name}");
            if blocked.len() != kept {
                over.push(format!("{name}: {} items", blocked.len()));
            }
            let named: BTreeSet<_> = blocked.iter().map(|item| item.object).collect();
            assert_eq!(named.len(), kept, "{name}");
            for at in 0..fixed {
                let id = ObjId {
                    num: u32::try_from(7 + at).expect("a number"),
                    r#gen: 0,
                };
                let held = doc.get(id).expect("reads").expect("a pattern");
                let pattern = dict_of(&held).expect("a dictionary");
                let shading = pattern.get(b"Shading").and_then(Object::as_dict);
                let space = shading.and_then(|shading| shading.get(b"ColorSpace"));
                let profile = match space {
                    Some(Object::Array(items)) => items.get(1).and_then(Object::as_ref_id),
                    _ => None,
                };
                assert_eq!(profile.map(|id| id.num), Some(5), "{name}");
            }
        }
        assert!(over.is_empty(), "{over:#?}");
    }

    /// The copies of a shared shading, and of a default space for each shading, are counted before
    /// they are made.
    #[test]
    fn shading_copies_are_counted() {
        let users = 50;
        let named: String = (0..users)
            .map(|at| format!("/P{at} {} 0 R ", 8 + at))
            .collect();
        let held = format!("/Held [{}]", "0 ".repeat(1_000));
        let large = format!("[/CalRGB << /WhitePoint [1 1 1] {held} >>]");
        let long = "s".repeat(100_000);
        let long = format!("[/CalRGB << /WhitePoint [1 1 1] /Held ({long}) >>]");
        let own = "<< /ShadingType 2 /ColorSpace /DeviceRGB >>";
        let limits = ifpdf_model::Limits {
            file_bytes: 1 << 20,
            ..ifpdf_model::Limits::default()
        };
        let mut wrong = Vec::new();
        let items = ("shading copies", limits.edit_items());
        let texts = ("shading texts", limits.file_bytes);
        for (name, space, (what, most)) in [
            ("one shading", "[/ICCBased 6 0 R]", items),
            ("direct shadings", &large, items),
            ("a shading each", &large, items),
            ("one shading", &long, texts),
            ("direct shadings", &long, texts),
            ("a shading each", &long, texts),
        ] {
            let mut objects = vec![
                b"<< /Type /Catalog /Pages 2 0 R /Other 7 0 R >>".to_vec(),
                b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources 4 0 R >>".to_vec(),
                format!("<< /Pattern 5 0 R /ColorSpace << /DefaultRGB {space} >> >>").into_bytes(),
                format!("<< {named} >>").into_bytes(),
                ifpdf_cos::testing::stream_object(b"p", "/N 3"),
                format!("<< /ShadingType 2 /ColorSpace /DeviceRGB {held} >>").into_bytes(),
            ];
            objects.extend((0..users).map(|at| {
                let shading = match name {
                    "direct shadings" => own.to_owned(),
                    "one shading" => "7 0 R".to_owned(),
                    _ => format!("{} 0 R", 8 + users + at),
                };
                format!("<< /PatternType 2 /Shading {shading} >>").into_bytes()
            }));
            objects.extend((0..users).map(|_| own.as_bytes().to_vec()));
            let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
            // What the file can hold of strings and names, the store lets the changes take too.
            let most = if what == texts.0 {
                most + bytes.len()
            } else {
                most
            };
            let mut doc = Document::open(bytes, &limits).expect("opens");
            tally::reset();
            let refused = run(&mut doc, 2).map(|(changed, _)| changed);
            let refused = refused.expect_err("over the limit").message;
            let why = if what == texts.0 {
                "strings and names of the changed objects take"
            } else {
                "edit memory exceeds the file size limit"
            };
            assert!(refused.contains(why), "{name}: {refused}");
            let copied = tally::of(what);
            if !(1..=most).contains(&copied) {
                wrong.push(format!("{name}, {what}: {copied}, at most {most}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
