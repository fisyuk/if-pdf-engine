//! Removals of class `Remove` that take a key out of one dictionary (rows 9, 40, 43, 49, 50, 51),
//! under `Remove` only, a `pdfa.removed` warning per object:
//!
//! - catalog `/AA` (part 1 6.6.2-3; parts 2/3 6.5.2-1), page `/AA` (6.5.2-2);
//! - widget `/A`, `/AA` (part 1 6.6.1-3, 6.6.2-1; parts 2/3 6.4.1-1), field `/AA` (part 1 6.6.2-2;
//!   6.4.1-2), `NeedAppearances` (part 1 6.9-1; 6.4.1-3), `/XFA` (6.4.2-1);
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
//!   finding names, or for a direct `ExtGState` the entry it names in the `/ExtGState` of that
//!   object (or of its direct `/Resources`). An inline image (a finding with a span) is class
//!   `Cannot`.
//! - row 21 (parts 2/3, 6.2.5-4, -5, -6): the `/HT` of every `ExtGState` that reaches the halftone
//!   the finding names, as its `/HT` or as a component of a type 5 halftone there. An `ExtGState`
//!   is an object with `/HT`, or a direct entry of the `/ExtGState` of an object or of its direct
//!   `/Resources`; the document is scanned once. A direct halftone (the finding names its holder
//!   and the key `HT`) is cut where it is the one direct `/HT` of that object; else class `Cannot`.
//!
//! The key is the one the R0 finding names, in the object it names; a dictionary held directly by
//! the catalog (`/Names`, `/Perms`, `/AcroForm`) is reached through it. A key that is not where the
//! finding says, or a direct dictionary elsewhere, is class `Cannot`.
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ifpdf_conform::{Error, Place};
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Put, Store};
use ifpdf_model::{Batch, Document};

use crate::chain::{self, Ends};

/// A key to remove: the direct keys walked down from the object, the key.
pub(crate) type Cut = (Vec<Vec<u8>>, Vec<u8>);
/// An object and the direct keys walked down from it.
type Holder = Option<(ObjId, Vec<Vec<u8>>)>;

/// Rules of part `number` this step removes.
pub(crate) fn rules(number: u8) -> &'static [&'static str] {
    if number == 1 {
        &[
            "6.6.2-3", "6.6.1-3", "6.6.2-1", "6.6.2-2", "6.9-1", "6.1.11-1", "6.1.11-2",
        ]
    } else {
        &[
            "6.5.2-1", "6.5.2-2", "6.4.1-1", "6.4.1-2", "6.4.1-3", "6.4.2-1", "6.4.2-2", "6.11-1",
            "6.10-1", "6.10-2", "6.1.12-1", "6.9-4",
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

/// An `ExtGState` with `/HT`: the object, the path to the state, the halftone and its components (the
/// objects at the end of the references), one set for all the states of a halftone.
pub(crate) type Halftone = (ObjId, Vec<Vec<u8>>, Rc<BTreeSet<ObjId>>);

/// Paths of the dictionaries of `dict` that may be an `ExtGState`: itself and the direct
/// entries of its `/ExtGState` and of its direct `/Resources /ExtGState`.
fn states_in(dict: &Dict) -> Vec<Vec<Vec<u8>>> {
    let mut paths = vec![Vec::new()];
    for base in [
        vec![b"ExtGState".to_vec()],
        vec![b"Resources".to_vec(), b"ExtGState".to_vec()],
    ] {
        if let Some(states) = walk(dict, &base) {
            for (name, value) in states.iter() {
                if matches!(value, Object::Dict(_)) {
                    let mut path = base.clone();
                    path.push(name.as_bytes().to_vec());
                    paths.push(path);
                }
            }
        }
    }
    paths
}

/// Every `ExtGState` `/HT` of the live objects.
fn halftone_holders(doc: &Document) -> Vec<Halftone> {
    let store = doc.store();
    let ends = Ends::default();
    let components = |halftone: Option<ObjId>, dict: Option<Dict>| -> Rc<BTreeSet<ObjId>> {
        let values = dict.iter().flat_map(Dict::iter);
        let named = values.filter_map(|(_, component)| ends.id(store, component));
        Rc::new(halftone.into_iter().chain(named).collect())
    };
    let mut known: BTreeMap<ObjId, Rc<BTreeSet<ObjId>>> = BTreeMap::new();
    let mut found = Vec::new();
    for number in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(number) else {
            continue;
        };
        let id = ObjId { num: number, r#gen };
        let Some(dict) = dict_of(store, id) else {
            continue;
        };
        for path in states_in(&dict) {
            if let Some(value) = walk(&dict, &path).and_then(|state| state.get(b"HT").cloned()) {
                let reached = match ends.id(store, &value) {
                    Some(id) => {
                        let read = || components(Some(id), dict_of(store, id));
                        Rc::clone(known.entry(id).or_insert_with(read))
                    }
                    None => components(None, value.as_dict().cloned()),
                };
                found.push((id, path, reached));
            }
        }
    }
    found
}

/// The `/HT` keys to remove for a halftone finding at `place`.
fn halftone_cuts(
    doc: &Document,
    place: &Place,
    holders: &mut Option<Vec<Halftone>>,
) -> Result<Vec<(ObjId, Cut)>, String> {
    let store = doc.store();
    let id = match (place.object, &place.span) {
        (Some(id), None) => id,
        _ => return Err("the halftone is not in an object the step can edit".into()),
    };
    let ht = b"HT".to_vec();
    if place.key.as_deref() == Some("HT") {
        let dict = dict_of(store, id)
            .ok_or_else(|| format!("object {} {} holds no dictionary", id.num, id.r#gen))?;
        let direct: Vec<_> = states_in(&dict)
            .into_iter()
            .filter(|path| {
                walk(&dict, path)
                    .is_some_and(|state| matches!(state.get(b"HT"), Some(Object::Dict(_))))
            })
            .map(|path| (id, (path, ht.clone())))
            .collect();
        return match direct.len() {
            1 => Ok(direct),
            count => Err(format!(
                "object {} {} holds {count} direct halftones",
                id.num, id.r#gen
            )),
        };
    }
    let cuts: Vec<_> = holders
        .get_or_insert_with(|| halftone_holders(doc))
        .iter()
        .filter(|(_, _, reached)| reached.contains(&id))
        .map(|(holder, path, _)| (*holder, (path.clone(), ht.clone())))
        .collect();
    if cuts.is_empty() {
        return Err(format!(
            "no ExtGState /HT reaches the halftone {} {}",
            id.num, id.r#gen
        ));
    }
    Ok(cuts)
}

/// The holder of a graphics key: the object, or a direct resource entry of it.
fn graphics_holder(store: &Store, place: &Place) -> Holder {
    if place.span.is_some() {
        return None;
    }
    let id = place.object?;
    let Some(name) = &place.key else {
        return Some((id, Vec::new()));
    };
    let dict = dict_of(store, id)?;
    let entry = vec![b"ExtGState".to_vec(), name.clone().into_bytes()];
    let mut nested = vec![b"Resources".to_vec()];
    nested.extend(entry.iter().cloned());
    [entry, nested]
        .into_iter()
        .find(|path| walk(&dict, path).is_some())
        .map(|path| (id, path))
}

/// The dictionary of `id` (a stream's dictionary for a stream).
fn dict_of(store: &Store, id: ObjId) -> Option<Dict> {
    match &store.get(id).ok()??.body {
        Body::Object(Object::Dict(dict)) => Some(dict.clone()),
        Body::Stream(stream) => Some(stream.dict.clone()),
        Body::Object(_) => None,
    }
}

/// The dictionary at `path` below `dict`, direct keys only.
fn walk(dict: &Dict, path: &[Vec<u8>]) -> Option<Dict> {
    let mut dict = dict.clone();
    for key in path {
        match dict.get(key) {
            Some(Object::Dict(inner)) => dict = inner.clone(),
            _ => return None,
        }
    }
    Some(dict)
}

/// The object and the path of the dictionary the catalog holds at `key`.
fn under_catalog(doc: &Document, key: &[u8]) -> Option<(ObjId, Vec<Vec<u8>>)> {
    let root = doc.store().root()?;
    match dict_of(doc.store(), root)?.get(key)? {
        value @ Object::Ref(_) => Some((chain::id(doc, value)?, Vec::new())),
        Object::Dict(_) => Some((root, vec![key.to_vec()])),
        _ => None,
    }
}

/// The keys to remove for the finding of `rule` (local id) at `place`.
pub(crate) fn cuts_for(
    doc: &Document,
    number: u8,
    rule: &str,
    place: &Place,
    halftones: &mut Option<Vec<Halftone>>,
) -> Result<Vec<(ObjId, Cut)>, String> {
    let store = doc.store();
    if is_halftone(number, rule) {
        return halftone_cuts(doc, place, halftones);
    }
    let named = place.key.clone().unwrap_or_default().into_bytes();
    if let Some((_, keys)) = graphics(number).iter().find(|(id, _)| *id == rule) {
        let holder = graphics_holder(store, place);
        let keys = keys.iter().map(|key| key.as_bytes().to_vec()).collect();
        return found(doc, holder, keys);
    }
    let (holder, keys): (Holder, Vec<Vec<u8>>) = match rule {
        "6.10-1" => (
            under_catalog(doc, b"Names"),
            vec![b"AlternatePresentations".to_vec()],
        ),
        "6.1.12-1" => (under_catalog(doc, b"Perms"), vec![named]),
        "6.1.11-2" => (
            under_catalog(doc, b"Names"),
            vec![b"EmbeddedFiles".to_vec()],
        ),
        "6.1.11-1" => (
            place.object.map(|id| (id, Vec::new())),
            vec![b"EF".to_vec()],
        ),
        "6.4.1-1" => (
            place.object.map(|id| (id, Vec::new())),
            vec![b"A".to_vec(), b"AA".to_vec()],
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
    found(doc, holder, keys)
}

/// The keys of `keys` present at `holder` (`/Subtype2` only with the value `/PS`, `/TR2`
/// only with a value other than `/Default`, `/Interpolate` only with one other than
/// `false`).
fn found(doc: &Document, holder: Holder, keys: Vec<Vec<u8>>) -> Result<Vec<(ObjId, Cut)>, String> {
    let Some((id, path)) = holder else {
        return Err("the dictionary of the key is not an object the step can edit".into());
    };
    let dict = dict_of(doc.store(), id)
        .and_then(|dict| walk(&dict, &path))
        .ok_or_else(|| format!("object {} {} holds no dictionary there", id.num, id.r#gen))?;
    let found: Vec<_> = keys
        .into_iter()
        .filter(|key| {
            let Some(value) = dict.get(key) else {
                return false;
            };
            let value = chain::object(doc, value);
            let name = value.as_ref().and_then(Object::as_name);
            match key.as_slice() {
                b"Subtype2" => name == Some(b"PS".as_slice()),
                b"TR2" => name != Some(b"Default".as_slice()),
                b"Interpolate" => value != Some(Object::Bool(false)),
                _ => !key.is_empty(),
            }
        })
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

/// Remove `key` at `path` of `dict`; whether it was there.
fn cut(dict: &mut Dict, path: &[Vec<u8>], key: &[u8]) -> bool {
    match path.split_first() {
        None => dict.remove(key).is_some(),
        Some((first, rest)) => {
            let Some(Object::Dict(inner)) = dict.get(first) else {
                return false;
            };
            let mut inner = inner.clone();
            let done = cut(&mut inner, rest, key);
            if done {
                dict.insert(Name::new(first.as_slice()), Object::Dict(inner));
            }
            done
        }
    }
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
            for (path, key) in list {
                if cut(dict, path, key) {
                    let mut name = String::new();
                    for step in path.iter().chain(std::iter::once(key)) {
                        name.push('/');
                        name.push_str(&String::from_utf8_lossy(step));
                    }
                    names.push(name);
                }
            }
            Ok(())
        })?;
        if !names.is_empty() {
            removed.push((id, names));
        }
    }
    Ok(removed)
}
