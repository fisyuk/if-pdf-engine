//! `/Colorants` of a DeviceN under `X4` (ISO 15930-7, 6.4.3.4; ISO 32000-2, 8.6.6.5): the entry
//! says how an ink looks alone, so it is added only where the file says that itself, by
//! Separations of the ink's name that have one form throughout the file and the alternate space of
//! the DeviceN. It is never derived from the tint transform of the DeviceN. A space gets an entry
//! for every ink it lacks, or stays as it is. What it leaves, R1 finds.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Error, Limits};
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Put};
use ifpdf_model::{Chain, Document, Value};

use super::steps::{Hop as Seg, edit};
use super::{Done, Left, steps};
use crate::color::{Form, Forms, device_form, spots};
use crate::facts::{Facts, Got, got, held, named};

/// The deepest direct value the walk enters, as [`steps::transfer`].
const DEPTH: usize = 64;

/// A direct value: its object and the way in it.
type At = (ObjId, Vec<Seg>);

/// Takes an array of [`spaces`]: its items, its way, whether it is an alternate.
type Visit<'f, 'v> = dyn FnMut(&'v [Object], &[Seg], bool) + 'f;

/// The same with the object.
type VisitAll<'f> = dyn FnMut(ObjId, &[Object], &[Seg], bool) + 'f;

/// Every array of `object` headed by `/Separation` or `/DeviceN`: the array, its way and whether
/// it is the alternate of another such array.
fn spaces<'v>(object: &'v Object, path: &mut Vec<Seg>, alternate: bool, visit: &mut Visit<'_, 'v>) {
    if path.len() > DEPTH {
        return;
    }
    match object {
        Object::Dict(dict) => {
            for (key, value) in dict.iter() {
                path.push(Seg::Key(key.clone()));
                spaces(value, path, false, visit);
                path.pop();
            }
        }
        Object::Array(items) => {
            let head = items.first().and_then(Object::as_name);
            let special = matches!(head, Some(b"Separation" | b"DeviceN"));
            if special {
                visit(items, path, alternate);
            }
            for (index, value) in items.iter().enumerate() {
                path.push(Seg::Index(index));
                spaces(value, path, special && index == 2, visit);
                path.pop();
            }
        }
        _ => {}
    }
}

/// [`spaces`] of every live object, in the order of the numbers.
fn each(doc: &Document, visit: &mut VisitAll<'_>) {
    for (num, r#gen) in crate::walk::live(doc.store()) {
        let id = ObjId { num, r#gen };
        let Ok(Some(parsed)) = doc.get(id) else {
            continue;
        };
        let mut visit = |items: &[Object], path: &[Seg], alternate| {
            visit(id, items, path, alternate);
        };
        match &parsed.body {
            Body::Object(object) => spaces(object, &mut Vec::new(), false, &mut visit),
            Body::Stream(stream) => {
                for (key, value) in stream.dict.iter() {
                    let mut path = vec![Seg::Key(key.clone())];
                    spaces(value, &mut path, false, &mut visit);
                }
            }
        }
    }
}

/// The names of an array, references resolved; `None` when an item is no name.
fn names(doc: &Document, value: Option<&Object>) -> Option<Vec<Name>> {
    let found = got(doc, value);
    let Some(Object::Array(items)) = found.object() else {
        return None;
    };
    let name = |item: &Object| match got(doc, Some(item)).object() {
        Some(Object::Name(name)) => Some(name.clone()),
        _ => None,
    };
    items.iter().map(name).collect()
}

/// A DeviceN with spots that have no `/Colorants` entry.
struct Lacking {
    at: At,
    inks: Vec<Vec<u8>>,
    /// The attributes to lay in the array: an empty dictionary where there is none, a copy of an
    /// indirect one; `None`: the direct ones are edited.
    attributes: Option<Dict>,
    /// The same of `/Colorants`.
    colorants: Option<Dict>,
}

/// Why a space is left when the room is used up.
const PAST: &str = "past the cap of names and entries read and copied";

/// What a copied value takes of the room beyond its own bytes: about its memory, so that the default
/// room holds the copies of all spaces to some 64 MB.
const COPIED: usize = 64;

/// Takes a copied value with `bytes` of its own from `room`. One that does not fit empties it: the
/// values shared by many spaces are then not measured again for each.
fn take(room: &mut u64, bytes: usize) -> bool {
    let rest = room.checked_sub((COPIED + bytes) as u64);
    *room = rest.unwrap_or(0);
    rest.is_some()
}

/// [`take`] of the entries of `dict` with all that is nested in them.
fn take_dict(room: &mut u64, dict: &Dict) -> bool {
    dict.iter()
        .all(|(key, value)| take(room, key.as_bytes().len()) && take_value(room, value))
}

/// [`take`] of `value` with all that is nested in it.
fn take_value(room: &mut u64, value: &Object) -> bool {
    let bytes = match value {
        Object::Str(bytes) => bytes.len(),
        Object::Name(name) => name.as_bytes().len(),
        _ => 0,
    };
    take(room, bytes)
        && match value {
            Object::Array(items) => items.iter().all(|item| take_value(room, item)),
            Object::Dict(dict) => take_dict(room, dict),
            _ => true,
        }
}

/// What the array `items` at `at` lacks: nothing, a space to complete, or why it is left. `room`
/// is the number of names and entries still to read: many spaces may share one long list. What a
/// space gets of its own is charged to it by size ([`take`]): they may share one large dictionary.
fn lacking(
    doc: &Document,
    items: &[Object],
    at: At,
    room: &mut u64,
) -> Option<Result<Lacking, String>> {
    let count = |value: Option<&Object>| match got(doc, value).object() {
        Some(Object::Array(items)) => items.len(),
        Some(Object::Dict(dict)) => dict.len(),
        _ => 0,
    };
    let attributes = got(doc, items.get(4));
    let empty = Dict::default();
    let dict = match &attributes {
        Got::Missing => &empty,
        found => match found.dict() {
            Some(dict) => dict,
            None => return Some(Err("attributes that are no dictionary".into())),
        },
    };
    let colorants = got(doc, dict.get(b"Colorants"));
    let entries = match &colorants {
        Got::Missing => &empty,
        found => match found.dict() {
            Some(dict) => dict,
            None => return Some(Err("a /Colorants that is no dictionary".into())),
        },
    };
    let subtype = got(doc, dict.get(b"Subtype"));
    let nchannel = subtype.object().and_then(Object::as_name) == Some(b"NChannel".as_slice());
    let process = match nchannel {
        true => got(doc, dict.get(b"Process")),
        false => Got::Missing,
    };
    let components = process.dict().and_then(|dict| dict.get(b"Components"));
    let size = count(items.get(1)) + count(components) + dict.len() + entries.len();
    let Some(rest) = room.checked_sub(size as u64) else {
        return Some(Err(PAST.into()));
    };
    *room = rest;
    let names = names(doc, items.get(1))?;
    let process = self::names(doc, components).unwrap_or_default();
    let mut inks: Vec<Vec<u8>> = Vec::new();
    let mut met = BTreeSet::new();
    for ink in spots(&names, &process) {
        if !entries.contains_key(ink) && met.insert(ink) {
            inks.push(ink.to_vec());
        }
    }
    if inks.is_empty() {
        return None;
    }
    if nchannel {
        return Some(Err("an NChannel space: its inks are used one by one".into()));
    }
    let fits = inks.iter().all(|ink| take(room, ink.len()))
        && [(&attributes, dict), (&colorants, entries)]
            .into_iter()
            .all(|(found, dict)| matches!(found, Got::Direct(_)) || take_dict(room, dict));
    if !fits {
        return Some(Err(PAST.into()));
    }
    let lay = |found: &Got, dict: &Dict| match found {
        Got::Direct(_) => None,
        _ => Some(dict.clone()),
    };
    Some(Ok(Lacking {
        at,
        inks,
        attributes: lay(&attributes, dict),
        colorants: lay(&colorants, entries),
    }))
}

/// The definitions of the inks, by the forms of the check.
struct Inks<'f, 'd> {
    facts: &'f Facts<'d>,
    forms: Forms<'f, 'd>,
}

impl Inks<'_, '_> {
    /// The value past a reference chain.
    fn past(&self, value: Value) -> Result<Value, String> {
        match held(self.facts.doc, Some(value)) {
            Got::Indirect(value) => Ok(value),
            Got::Broken(reason) => Err(reason),
            _ => Err("no value".into()),
        }
    }

    /// The form of an alternate space: a device space by its name, an ICCBased one by its profile.
    fn alternate(&mut self, value: Value) -> Result<Form, String> {
        let value = self.past(value)?;
        let name = match value.object() {
            Some(Object::Name(name)) => Some(name),
            Some(Object::Array(items)) => match items.as_slice() {
                [Object::Name(name)] => Some(name),
                _ => None,
            },
            _ => None,
        };
        if let Some(name) = name {
            return Ok(device_form(name.as_bytes()));
        }
        let icc = value.item(0);
        let icc = icc
            .as_ref()
            .and_then(Value::object)
            .and_then(Object::as_name);
        if icc == Some(b"ICCBased")
            && let Some(profile) = value.item(1)
        {
            return self.forms.value(&profile);
        }
        self.forms.value(&value)
    }

    /// The value at `at` of the document.
    fn value(&self, (id, way): &At) -> Result<Value, String> {
        let whole = self.facts.doc.value(*id).map_err(|error| error.to_string());
        way.iter()
            .try_fold(whole?.ok_or("no value")?, |value, seg| match seg {
                Seg::Key(key) => value.key(key.as_bytes()),
                Seg::Index(index) => value.item(*index),
            })
            .ok_or_else(|| "no value".to_owned())
    }

    /// The alternate and the tint transform of a Separation or the alternate of a DeviceN.
    fn item(&self, at: &At, index: usize) -> Result<Value, String> {
        let item = self.value(at)?.item(index);
        item.ok_or_else(|| "no value".to_owned())
    }

    /// The one alternate all the Separations of an ink have, or why they are no definition. A tint
    /// transform that all of them name is one: only its data has to be there.
    fn definition(&mut self, separations: &[At]) -> Result<Form, String> {
        let mut one: Option<(Form, Value)> = None;
        for at in separations {
            let equal = (|| {
                let alternate = self.alternate(self.item(at, 2)?)?;
                let tint = self.past(self.item(at, 3)?)?;
                self.forms.decodes(&tint)?;
                let Some((known, first)) = &one else {
                    one = Some((alternate, tint));
                    return Ok(true);
                };
                let same = (first.holder(), first.path()) == (tint.holder(), tint.path());
                Ok(*known == alternate
                    && (same || self.forms.value(first)? == self.forms.value(&tint)?))
            })();
            if !equal.map_err(|reason: String| format!("has a Separation not read: {reason}"))? {
                return Err("has Separations that differ in the file".into());
            }
        }
        one.map(|(alternate, _)| alternate)
            .ok_or_else(|| "has no Separation in the file".into())
    }
}

/// The entries of `/Colorants` by ink.
type Entries = BTreeMap<Vec<u8>, Object>;

/// The spaces to complete, the entries of their inks, and what stays. The entry of an ink is a
/// reference to its Separation of the lowest object number; where all are direct, the first of
/// four elements itself, for one new object.
fn plan(doc: &Document, limits: &Limits, left: &mut Left) -> (Vec<Lacking>, Entries) {
    let mut room = limits.ceiling.items;
    let mut wanted: Vec<Lacking> = Vec::new();
    let mut alternates = BTreeSet::new();
    let mut separations: BTreeMap<Vec<u8>, Vec<At>> = BTreeMap::new();
    each(doc, &mut |id, items, path, alternate| {
        if let Some(Object::Ref(alternate)) = items.get(2)
            && let Ok(Chain::End(end)) = doc.follow(*alternate)
        {
            alternates.insert(end);
        }
        if items.first().and_then(Object::as_name) != Some(b"DeviceN") {
            return;
        }
        match lacking(doc, items, (id, path.to_vec()), &mut room) {
            None => {}
            Some(Ok(_)) if alternate => left.add(Some(id), ALTERNATE),
            Some(Ok(space)) => {
                for ink in &space.inks {
                    separations.entry(ink.clone()).or_default();
                }
                wanted.push(space);
            }
            Some(Err(reason)) => left.add(Some(id), reason),
        }
    });
    wanted.retain(|space| {
        let other = space.at.1.is_empty() && alternates.contains(&space.at.0);
        if other {
            left.add(Some(space.at.0), ALTERNATE);
        }
        !other
    });
    if wanted.is_empty() {
        return (Vec::new(), Entries::new());
    }
    let mut past = false;
    each(doc, &mut |id, items, path, _| {
        if !past
            && items.first().and_then(Object::as_name) == Some(b"Separation")
            && let Some(Object::Name(name)) = got(doc, items.get(1)).object()
            && let Some(list) = separations.get_mut(name.as_bytes())
        {
            match room.checked_sub(path.len() as u64) {
                Some(rest) => {
                    room = rest;
                    list.push((id, path.to_vec()));
                }
                None => past = true,
            }
        }
    });
    if past {
        // An ink is judged by all its spaces.
        for space in &wanted {
            left.add(Some(space.at.0), PAST);
        }
        return (Vec::new(), Entries::new());
    }
    let facts = Facts::read(doc, &crate::X4, limits);
    let mut forms = Inks {
        facts: &facts,
        forms: Forms::new(&facts),
    };
    let mut inks: BTreeMap<Vec<u8>, Result<(Form, Object), String>> = BTreeMap::new();
    for (ink, list) in &separations {
        let definition = forms.definition(list).and_then(|form| {
            let direct = |at: &At| match forms.value(at).ok()?.object()? {
                Object::Array(items) if items.len() == 4 => Some(Object::Array(items.clone())),
                _ => None,
            };
            let entry = match list.iter().find(|(_, way)| way.is_empty()) {
                Some((id, _)) => Some(Object::Ref(*id)),
                None => list.iter().find_map(direct),
            };
            let entry = entry.ok_or("has no Separation of four elements in the file")?;
            Ok((form, entry))
        });
        inks.insert(ink.clone(), definition);
    }
    wanted.retain(|space| {
        let own = forms.item(&space.at, 2).and_then(|v| forms.alternate(v));
        let mut whole = true;
        for ink in &space.inks {
            let why = match (inks.get(ink), &own) {
                (Some(Ok((form, _))), Ok(own)) if form == own => continue,
                (Some(Ok(_)), Ok(_)) => "has a Separation with another alternate space",
                (Some(Err(reason)), _) => reason.as_str(),
                (_, Err(reason)) => reason.as_str(),
                (None, _) => "has no Separation in the file",
            };
            whole = false;
            let ink = named(ink);
            left.add(
                Some(space.at.0),
                format!("a DeviceN whose ink /{ink} {why}"),
            );
        }
        whole
    });
    let used: BTreeSet<&Vec<u8>> = wanted.iter().flat_map(|space| &space.inks).collect();
    let entries = inks
        .into_iter()
        .filter(|(ink, _)| used.contains(ink))
        .filter_map(|(ink, definition)| Some((ink, definition.ok()?.1)))
        .collect();
    (wanted, entries)
}

/// Why a DeviceN under another space is left.
const ALTERNATE: &str = "a DeviceN that is the alternate of another space";

/// Lay the entries into the DeviceN array.
fn complete(slot: &mut Object, space: &Lacking, entries: &Entries) {
    let Object::Array(items) = slot else { return };
    let own = |object: Option<&Object>| object.and_then(Object::as_dict).cloned();
    let mut attributes = match &space.attributes {
        Some(dict) => dict.clone(),
        None => own(items.get(4)).unwrap_or_default(),
    };
    let mut colorants = match &space.colorants {
        Some(dict) => dict.clone(),
        None => own(attributes.get(b"Colorants")).unwrap_or_default(),
    };
    for ink in &space.inks {
        if let Some(entry) = entries.get(ink) {
            colorants.insert(Name::new(ink.as_slice()), entry.clone());
        }
    }
    attributes.insert(Name::new("Colorants"), Object::Dict(colorants));
    match items.get_mut(4) {
        Some(slot) => *slot = Object::Dict(attributes),
        None => items.push(Object::Dict(attributes)),
    }
}

/// The step over every live object.
pub(super) fn run(doc: &mut Document, limits: &Limits) -> Result<Done, Error> {
    let mut done = Done::default();
    let (spaces, mut entries) = plan(doc, limits, &mut done.left);
    let mut objects: BTreeMap<ObjId, Vec<Lacking>> = BTreeMap::new();
    for space in spaces {
        objects.entry(space.at.0).or_default().push(space);
    }
    if objects.is_empty() {
        return Ok(done);
    }
    let mut edits = Vec::new();
    for (id, mut spaces) in objects {
        if let Some(object) = steps::body(doc, id) {
            // An inner space before the one it lies in.
            spaces.sort_by_key(|space| std::cmp::Reverse(space.at.1.len()));
            edits.push((id, object, spaces));
        }
    }
    let direct = |entry: &&mut Object| !matches!(entry, Object::Ref(_));
    done.objects = edits.len() + entries.values_mut().filter(direct).count();
    super::batch(doc, |batch| {
        // One object per ink, however many spaces name it.
        for entry in entries.values_mut().filter(direct) {
            let separation = std::mem::replace(entry, Object::Null);
            *entry = Object::Ref(batch.add(Put::Object(separation))?);
        }
        for (id, mut object, spaces) in edits {
            for space in &spaces {
                edit(&mut object, &space.at.1, |slot| {
                    complete(slot, space, &entries);
                });
            }
            steps::lay(batch, id, object)?;
        }
        Ok(())
    })?;
    done.tail = format!(
        "; /Colorants names the file's own Separation of {} ink(s): a preview or print proof may show them by it, the plates stay",
        entries.len()
    );
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Many spaces and Separations below one long key: every way to them holds the one name of the
    /// parsed object, not a copy of its bytes.
    #[test]
    fn a_key_above_many_spaces_is_not_copied() {
        const SPACES: usize = 50;
        let key = "K".repeat(10_000);
        let space = "[/DeviceN [/Spot1] /DeviceCMYK 4 0 R]";
        let separation = "[/Separation /Spot1 /DeviceCMYK 4 0 R]";
        let list = format!("{space} {separation} ").repeat(SPACES);
        let bytes = ifpdf_cos::testing::document(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [5 0 R] /Count 1 >>".to_vec(),
            format!("<< /{key} [{list}] >>").into_bytes(),
            b"<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [0 1 0 0] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_vec(),
        ]);
        let limits = ifpdf_model::Limits::default();
        let doc = Document::open(bytes.into(), &limits).unwrap();
        let mut ways = Vec::new();
        each(&doc, &mut |_, _, path, _| ways.push(path.to_vec()));
        let mut left = Left::default();
        let (spaces, _) = plan(&doc, &Limits::default(), &mut left);
        assert_eq!((ways.len(), spaces.len()), (2 * SPACES, SPACES));
        ways.extend(spaces.into_iter().map(|space| space.at.1));
        let names = ways.iter().map(|way| match way.first() {
            Some(Seg::Key(name)) => name,
            _ => panic!("no key"),
        });
        let first = names.clone().next().unwrap();
        assert!(names.clone().all(|name| name.shares(first)));
    }

    #[test]
    fn a_long_key_is_held_once() {
        use crate::tally::{counting, open, pages};
        let key = "K".repeat(64 << 10);
        let separations = "[/Separation /Ink /DeviceCMYK 4 0 R] ".repeat(500);
        let spaces = "[/DeviceN [/Ink] /DeviceCMYK 4 0 R] ".repeat(100);
        // One finding, so that one text of the key is made.
        let state = "<< /Type /ExtGState /TR /Identity >>";
        let mut bodies = pages("", 5, 1, "");
        bodies[2] = format!(
            "<< /{key} [{separations} {spaces} {state}] /Numbers [{}] >>",
            "1 ".repeat(10_000)
        );
        bodies[3] = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 1 1 1] /N 1 >>".into();
        let mut doc = open(&bodies);
        let limits = Limits::default();
        let (_, steps) = counting("steps", || {
            let facts = Facts::read(&doc, &crate::X4, &limits);
            assert!(facts.objects().unread.is_none());
        });
        assert!(steps <= 1000, "{steps}");
        let (done, bytes) = counting("path", || {
            let facts = Facts::read(&doc, &crate::X4, &limits);
            facts.objects();
            run(&mut doc, &limits).expect("the step")
        });
        assert_eq!(done.objects, 2);
        assert!((64 << 10..256 << 10).contains(&bytes), "{bytes}");
    }
}
