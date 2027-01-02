//! Transfer layers (R15): the OCGs reached by the copy are entered into the target's
//! `/OCProperties` with the source state by `/D` without `/AS` (the rule of `Layers::base`);
//! `/Order`, `/RBGroups`, `/Locked`, `/AS` are selected by the copies. OCGs with the same name stay
//! different objects; a warning only with different states.
//!
//! The lists do not depend on how the pages are split into calls: the selection is over all source
//! OCGs transferred by the registry, and the source's contribution to the target lists is replaced
//! in place, not appended.
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::{Body, Dict, Error, Name, ObjId, Object, Put, Store};

use super::walk::{Rewriter, Session};
use super::{malformed, warning};
use crate::document::Document;
use crate::edit::Batch;
use crate::layers::with_every_group_on;
use crate::read::{Ends, Held, end_in, limit, reach_in};

/// The `/D` lists that the transfer appends to.
const LISTS: [&str; 6] = ["OFF", "ON", "Order", "RBGroups", "Locked", "AS"];

/// The registry's contribution to the target layers (R15): the source OCGs transferred by the
/// registry and the items of the target lists entered by its last call with layers.
#[derive(Clone, Debug, Default)]
pub(crate) struct Contribution {
    /// All transferred OCGs of the source.
    copied: BTreeSet<ObjId>,
    /// The transferred OCGs outside the source `/OCGs` — in walk order.
    unlisted: Vec<ObjId>,
    /// `OCGs` and the `/D` lists → the entered items in target terms.
    lists: BTreeMap<&'static str, Vec<Object>>,
}

/// What a reference of `/OCProperties` is called in its refusals.
const VALUE: &str = "/OCProperties: a value";

/// A value by reference: the number (if there was a reference) and the value where it lies; a
/// stream — a refusal. `ends` — the chain memo: the source document's, or one of a read of the
/// target.
fn deref<'v>(
    store: &Store,
    ends: &Ends,
    object: &'v Object,
) -> Result<Option<(Option<ObjId>, Held<'v>)>, Error> {
    match object {
        // A reference chain to its end: the number is the end's, where a change is
        // written.
        Object::Ref(id) => match reach_in(store, ends, *id, Some(*id), VALUE)? {
            (_, None) => Ok(None),
            (end, Some(parsed)) => match &parsed.body {
                Body::Object(Object::Null) => Ok(None),
                Body::Object(_) => Ok(Some((Some(end), Held::Read(parsed)))),
                Body::Stream(_) => Err(malformed(
                    Some(end),
                    "/OCProperties: a stream instead of a value",
                )),
            },
        },
        Object::Null => Ok(None),
        other => Ok(Some((None, Held::Here(other)))),
    }
}

/// The value of `key` in the source dictionary `dict`, if it has one.
fn value_of<'v>(
    source: &Document,
    dict: Option<&'v Dict>,
    key: &[u8],
) -> Result<Option<Held<'v>>, Error> {
    match dict.and_then(|dict| dict.get(key)) {
        Some(value) => Ok(deref(&source.store, &source.ends, value)?.map(|(_, value)| value)),
        None => Ok(None),
    }
}

/// The dictionary `value` is.
fn dict_of<'h>(value: &'h Option<Held<'_>>) -> Option<&'h Dict> {
    value.as_ref().and_then(|value| value.object().as_dict())
}

/// The items of the array `value` is; any other value has none.
fn items_of<'h>(value: &'h Option<Held<'_>>) -> &'h [Object] {
    match value.as_ref().map(Held::object) {
        Some(Object::Array(items)) => items,
        _ => &[],
    }
}

/// The object at the end of the chain of the source reference `object`; `None`: no reference.
fn end_of(source: &Document, object: &Object) -> Result<Option<ObjId>, Error> {
    let Object::Ref(id) = object else {
        return Ok(None);
    };
    end_in(&source.store, &source.ends, *id, Some(*id), VALUE).map(Some)
}

/// A copy of `items`, counted in the tests.
fn copy_of(items: &[Object]) -> Vec<Object> {
    #[cfg(test)]
    crate::steps::copied(items.len());
    items.to_vec()
}

/// Copies of the references to the layers `kept` among `items`, counted in the tests.
fn members(items: &[Object], kept: &BTreeSet<ObjId>) -> Vec<Object> {
    let members: Vec<Object> = items
        .iter()
        .filter(|item| item.as_ref_id().is_some_and(|id| kept.contains(&id)))
        .cloned()
        .collect();
    #[cfg(test)]
    crate::steps::copied(members.len());
    members
}

/// A dictionary or array of `/OCProperties` with a place: an object number or a direct value.
#[derive(Clone)]
struct At<T> {
    id: Option<ObjId>,
    value: T,
    changed: bool,
}

/// The target's `/OCProperties` before the call.
struct TargetProps {
    root: ObjId,
    props: At<Dict>,
    ocgs: At<Vec<Object>>,
    d: At<Dict>,
    lists: BTreeMap<&'static str, At<Vec<Object>>>,
    /// The OCGs of the target's `/D` `/ON` and `/OFF`: the state without looking through the lists.
    on: BTreeSet<ObjId>,
    off: BTreeSet<ObjId>,
}

fn dict_at(store: &Store, ends: &Ends, object: Option<&Object>) -> Result<Option<At<Dict>>, Error> {
    Ok(
        match object.map(|o| deref(store, ends, o)).transpose()?.flatten() {
            Some((id, value)) => match value.object() {
                Object::Dict(dict) => Some(At {
                    id,
                    value: dict.clone(),
                    changed: false,
                }),
                _ => {
                    return Err(malformed(
                        id,
                        "target /OCProperties: a dictionary was expected",
                    ));
                }
            },
            None => None,
        },
    )
}

fn array_at(store: &Store, ends: &Ends, object: Option<&Object>) -> Result<At<Vec<Object>>, Error> {
    Ok(
        match object.map(|o| deref(store, ends, o)).transpose()?.flatten() {
            Some((id, value)) => match value.object() {
                Object::Array(items) => At {
                    id,
                    value: copy_of(items),
                    changed: false,
                },
                _ => {
                    return Err(malformed(id, "target /OCProperties: an array was expected"));
                }
            },
            None => At {
                id: None,
                value: Vec::new(),
                changed: false,
            },
        },
    )
}

impl TargetProps {
    fn read(store: &Store) -> Result<Option<TargetProps>, Error> {
        let Some(root) = store.root() else {
            return Ok(None);
        };
        // The target is not edited while it is read: one chain memo.
        let ends = &Ends::default();
        let (_, catalog) = reach_in(store, ends, root, Some(root), "target /Root")?;
        let catalog = match catalog.as_deref().map(|p| &p.body) {
            Some(Body::Object(Object::Dict(dict))) => dict.clone(),
            _ => return Err(malformed(Some(root), "target catalog is not a dictionary")),
        };
        let Some(props) = dict_at(store, ends, catalog.get(b"OCProperties"))? else {
            return Ok(None);
        };
        let ocgs = array_at(store, ends, props.value.get(b"OCGs"))?;
        let d = dict_at(store, ends, props.value.get(b"D"))?.unwrap_or(At {
            id: None,
            value: Dict::default(),
            changed: false,
        });
        let mut lists = BTreeMap::new();
        for key in LISTS {
            lists.insert(key, array_at(store, ends, d.value.get(key.as_bytes()))?);
        }
        let set = |key: &str| -> BTreeSet<ObjId> {
            lists
                .get(key)
                .map(|list| list.value.iter().filter_map(Object::as_ref_id).collect())
                .unwrap_or_default()
        };
        let (on, off) = (set("ON"), set("OFF"));
        Ok(Some(TargetProps {
            root,
            props,
            ocgs,
            d,
            lists,
            on,
            off,
        }))
    }

    fn base_off(&self) -> bool {
        self.d.value.get(b"BaseState").and_then(Object::as_name) == Some(b"OFF")
    }

    /// The state of a target OCG by `/D` without `/AS` (the rule of `Layers::base`).
    fn base(&self, ocg: ObjId) -> bool {
        if self.base_off() {
            self.on.contains(&ocg)
        } else {
            !self.off.contains(&ocg)
        }
    }
}

/// What the call enters into the target layers: the whole source contribution.
pub(crate) struct LayerPlan {
    /// The transferred OCGs (old and new) in the order of the source `/OCGs`, then the unlisted
    /// ones — in walk order.
    copies: Vec<ObjId>,
    unlisted: Vec<ObjId>,
    off: Vec<ObjId>,
    on: Vec<ObjId>,
    order: Vec<Object>,
    rbgroups: Vec<Object>,
    locked: Vec<ObjId>,
    usage: Vec<Object>,
    /// The source `/D` `/Name`, `/Creator`, `/ListMode` — for a new `/OCProperties`.
    meta: Vec<(Name, Object)>,
    target: Option<TargetProps>,
    /// The place of a new `/OCProperties` (the call's last index, R3).
    slot: Option<u32>,
}

/// Layers pass 1 (R15): states, selection of lists, warnings; the place of a new `/OCProperties` —
/// the last index.
pub(crate) fn plan(
    session: &mut Session<'_, '_>,
    batch: &Batch<'_>,
) -> Result<Option<LayerPlan>, Error> {
    if session.ocgs.is_empty() {
        return Ok(None);
    }
    let source = session.tr.source;
    let before = &session.tr.layers;
    for id in &before.copied {
        if let Some(copy) = session.tr.map.get(id) {
            session.alive(batch, *copy)?;
        }
    }
    let layers = source.layers()?;
    let declared = layers.declared();
    let fresh: Vec<ObjId> = session
        .ocgs
        .iter()
        .filter(|id| !before.copied.contains(id))
        .copied()
        .collect();
    let mut walked = before.copied.clone();
    walked.extend(fresh.iter().copied());
    let mut copies: Vec<ObjId> = layers
        .groups()
        .iter()
        .filter(|id| walked.contains(id))
        .copied()
        .collect::<Vec<_>>();
    let listed: BTreeSet<ObjId> = copies.iter().copied().collect();
    let mut unlisted_all = before.unlisted.clone();
    let mut seen: BTreeSet<ObjId> = listed.iter().chain(&before.unlisted).copied().collect();
    let mut unlisted = 0usize;
    for id in &fresh {
        if seen.insert(*id) {
            unlisted_all.push(*id);
            unlisted += 1;
        }
    }
    copies.extend(unlisted_all.iter().copied());
    let state = |id: ObjId| !declared || layers.base(id);
    let target = TargetProps::read(batch.store())?;
    let base_off = target.as_ref().is_some_and(TargetProps::base_off);
    let off: Vec<ObjId> = copies.iter().filter(|id| !state(**id)).copied().collect();
    let on: Vec<ObjId> = if base_off {
        copies.iter().filter(|id| state(**id)).copied().collect()
    } else {
        Vec::new()
    };
    // The source `/D` and `/Configs` lists.
    let catalog = source.catalog();
    let props = value_of(source, Some(catalog), b"OCProperties")?;
    let props = dict_of(&props);
    let d = value_of(source, props, b"D")?;
    let d = dict_of(&d);
    let kept: BTreeSet<ObjId> = copies.iter().copied().collect();
    let order = filter_order(source, items_of(&value_of(source, d, b"Order")?), &kept)?;
    // A group or an entry behind a reference is taken once, by the object at the end of its chain:
    // a second reference says nothing new (ISO 32000-2, Table 99 and 8.11.4.4).
    let mut rbgroups = Vec::new();
    let mut taken = BTreeSet::new();
    for group in items_of(&value_of(source, d, b"RBGroups")?) {
        if end_of(source, group)?.is_some_and(|end| !taken.insert(end)) {
            continue;
        }
        let group = deref(&source.store, &source.ends, group)?.map(|(_, group)| group);
        let members = members(items_of(&group), &kept);
        if !members.is_empty() {
            rbgroups.push(Object::Array(members));
        }
    }
    let locked: Vec<ObjId> = items_of(&value_of(source, d, b"Locked")?)
        .iter()
        .filter_map(Object::as_ref_id)
        .filter(|id| kept.contains(id))
        .collect();
    let mut usage = Vec::new();
    let mut taken = BTreeSet::new();
    let mut shared = Shared::default();
    for item in items_of(&value_of(source, d, b"AS")?) {
        if end_of(source, item)?.is_some_and(|end| !taken.insert(end)) {
            continue;
        }
        let entry = deref(&source.store, &source.ends, item)?.map(|(_, entry)| entry);
        let Some(dict) = dict_of(&entry) else {
            continue;
        };
        let members = match dict.get(b"OCGs") {
            Some(groups) => shared.members(source, groups, &kept)?,
            None => continue,
        };
        if members.is_empty() {
            continue;
        }
        let mut members = Some(Object::Array(members));
        let pairs = dict.iter().map(|(key, value)| {
            let value = match key.as_bytes() == b"OCGs" {
                true => members.take(),
                false => None,
            }
            .unwrap_or_else(|| value.clone());
            (key.clone(), value)
        });
        usage.push(Object::Dict(Dict::from_pairs(pairs.collect())?));
    }
    let meta = ["Name", "Creator", "ListMode"]
        .iter()
        .filter_map(|key| {
            let value = d?.get(key.as_bytes())?;
            Some((Name::new(*key), value.clone()))
        })
        .collect();
    // Warnings.
    if props.is_some_and(|props| props.contains_key(b"Configs")) {
        session.warnings.push(warning(
            "transfer.layer_configs",
            "source layer /Configs are not transferred: only the /D configuration in the target"
                .into(),
        ));
    }
    if declared && unlisted > 0 {
        session.warnings.push(warning(
            "transfer.ocg_unlisted",
            format!(
                "source OCG outside its /OCGs (§8.11.4.2: every OCG is in /OCGs): {unlisted}; the state is by /D"
            ),
        ));
    }
    if !declared {
        // One budget of `/VE` elements for all the OCMDs: they may share one long array.
        let mut left = Some(source.store.limits().value_items);
        let hiding = session
            .ocmds
            .iter()
            .filter(|id| hides(source, **id, &mut left).unwrap_or(false))
            .count();
        let least = if left.is_none() { "at least " } else { "" };
        session.warnings.push(warning(
            "transfer.oc_revived",
            format!(
                "the source has no /OCProperties, its OC objects had no effect (§8.11.4.2); in the target they do: OCGs {} are added as switched on; hiding OCMDs (/P /AllOff, /AnyOff, /VE with Not): {least}{hiding} — the appearance of such places will change",
                fresh.len()
            ),
        ));
    }
    if let Some(target) = &target {
        // Its own former copies are not 'target layers': OCGs of one source with the same name are
        // compared the same way under any split of calls.
        let own: BTreeSet<ObjId> = before
            .copied
            .iter()
            .filter_map(|id| session.tr.map.get(id).copied())
            .collect();
        let names = Names::of(batch.store(), &target.ocgs.value, &own)?;
        let mut found = NameEnds::default();
        // The states of target OCGs with the same name — once per name, by its number: (there is
        // an on one, there is an off one).
        let mut states: BTreeMap<usize, (bool, bool)> = BTreeMap::new();
        let mut clashed: BTreeSet<usize> = BTreeSet::new();
        for id in &fresh {
            let name = found.number(&source.store, &source.ends, *id, |name| {
                names.numbers.get(name).copied()
            })?;
            let Some(name) = name.filter(|name| !clashed.contains(name)) else {
                continue;
            };
            let (any_on, any_off) = *states.entry(name).or_insert_with(|| {
                let others = names.layers.get(name).map_or(&[][..], Vec::as_slice);
                others.iter().fold((false, false), |(on, off), other| {
                    let base = target.base(*other);
                    (on || base, off || !base)
                })
            });
            if if state(*id) { any_off } else { any_on } {
                clashed.insert(name);
            }
        }
        let clashes: BTreeSet<String> = names
            .numbers
            .iter()
            .filter(|(_, number)| clashed.contains(number))
            .map(|(name, _)| String::from_utf8_lossy(name).into_owned())
            .collect();
        if !clashes.is_empty() {
            session.warnings.push(warning(
                "transfer.layer_name",
                format!(
                    "layers of the target and the source with the same name but different states stay different OCGs: {}",
                    clashes.into_iter().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
    }
    session.report.layers = fresh.len();
    let slot = if target.is_none() {
        Some(session.reserve()?)
    } else {
        None
    };
    Ok(Some(LayerPlan {
        copies,
        unlisted: unlisted_all,
        off,
        on,
        order,
        rbgroups,
        locked,
        usage,
        meta,
        target,
        slot,
    }))
}

/// An OCMD that hides when all OCGs are on: by its visibility expression, without one by `/P
/// /AllOff` or `/AnyOff`. The intents of the groups play no part: whether they act is up to the
/// `/D` of the target. `left` is what is left of the budget of `/VE` elements; `None`: it ran out,
/// and an OCMD with a `/VE` is not read, so it does not count as hiding.
fn hides(source: &Document, id: ObjId, left: &mut Option<usize>) -> Result<bool, Error> {
    // An OCMD by a reference chain: the one at its end.
    let what = format!("object {}", crate::read::number(id));
    let (end, parsed) = reach_in(&source.store, &source.ends, id, Some(id), &what)?;
    let Some(parsed) = parsed else {
        return Ok(false);
    };
    let Body::Object(Object::Dict(dict)) = &parsed.body else {
        return Ok(false);
    };
    if left.is_none() && !matches!(dict.get(b"VE"), None | Some(Object::Null)) {
        return Ok(false);
    }
    let mut spend = |items: usize| {
        *left = left.and_then(|left| left.checked_sub(items));
        match left {
            Some(_) => Ok(()),
            None => Err(limit(
                &source.store,
                Some(end),
                "the /VE of the OCMDs counted have too many elements (Limits::value_items)",
            )),
        }
    };
    if let Some(visible) = with_every_group_on(source, end, dict, &mut spend)? {
        return Ok(!visible);
    }
    Ok(matches!(
        dict.get(b"P").and_then(Object::as_name),
        Some(b"AllOff" | b"AnyOff")
    ))
}

/// The layers of shared `/OCGs` arrays of `/AS` that are transferred.
#[derive(Default)]
struct Shared {
    /// By the array at the end of a reference chain: found once.
    members: BTreeMap<ObjId, Vec<Object>>,
    /// The layers copied out of them for the entries of this call.
    copied: usize,
}

impl Shared {
    /// The transferred layers of the `/OCGs` value `groups` for one entry. Entries of their own on
    /// one array get a list each, so the lists are counted before the copy; a direct array is paid
    /// for by the file.
    fn members(
        &mut self,
        source: &Document,
        groups: &Object,
        kept: &BTreeSet<ObjId>,
    ) -> Result<Vec<Object>, Error> {
        let read = |groups| -> Result<Vec<Object>, Error> {
            let groups = deref(&source.store, &source.ends, groups)?.map(|(_, groups)| groups);
            Ok(members(items_of(&groups), kept))
        };
        let Some(end) = end_of(source, groups)? else {
            return read(groups);
        };
        let list = match self.members.entry(end) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(place) => place.insert(read(groups)?),
        };
        self.copied = self.copied.saturating_add(list.len());
        if self.copied > source.store.limits().items {
            return Err(limit(
                &source.store,
                Some(end),
                "the /AS entries copy too many layers out of shared /OCGs arrays (Limits::items)",
            ));
        }
        Ok(copy_of(list))
    }
}

/// The numbers of the layer names behind references, each name looked at once: by the layer and by
/// its `/Name`, both at the end of a reference chain. `None`: no name, or one without a number.
///
#[derive(Default)]
struct NameEnds {
    layers: BTreeMap<ObjId, Option<usize>>,
    names: BTreeMap<ObjId, Option<usize>>,
}

impl NameEnds {
    /// The number of the name of the layer `id`, by `number` for a name not seen yet.
    fn number(
        &mut self,
        store: &Store,
        ends: &Ends,
        id: ObjId,
        mut number: impl FnMut(&[u8]) -> Option<usize>,
    ) -> Result<Option<usize>, Error> {
        let mut number = |name: &[u8]| {
            #[cfg(test)]
            crate::steps::copied(name.len());
            number(name)
        };
        // An OCG and its `/Name` by a reference chain: the ones at its end.
        let what = format!("object {}", crate::read::number(id));
        let layer = end_in(store, ends, id, Some(id), &what)?;
        if let Some(known) = self.layers.get(&layer) {
            return Ok(*known);
        }
        let (_, parsed) = reach_in(store, ends, id, Some(id), &what)?;
        let name = match parsed.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Dict(dict))) => dict.get(b"Name"),
            _ => None,
        };
        let found = match name {
            Some(Object::Str(name)) => number(name),
            Some(value @ Object::Ref(name)) => {
                let end = end_in(store, ends, *name, Some(*name), VALUE)?;
                match self.names.get(&end) {
                    Some(known) => *known,
                    None => {
                        let value = deref(store, ends, value)?;
                        let found = match value.as_ref().map(|(_, value)| value.object()) {
                            Some(Object::Str(name)) => number(name),
                            _ => None,
                        };
                        self.names.insert(end, found);
                        found
                    }
                }
            }
            _ => None,
        };
        self.layers.insert(layer, found);
        Ok(found)
    }
}

/// The names of the target's OCGs: each once, with its number.
#[derive(Default)]
struct Names {
    numbers: BTreeMap<Vec<u8>, usize>,
    /// The OCGs of a name by its number.
    layers: Vec<Vec<ObjId>>,
}

impl Names {
    /// The names of `ocgs`, except `own`.
    fn of(store: &Store, ocgs: &[Object], own: &BTreeSet<ObjId>) -> Result<Names, Error> {
        let mut names = Names::default();
        let mut found = NameEnds::default();
        let ends = &Ends::default();
        for id in ocgs
            .iter()
            .filter_map(Object::as_ref_id)
            .filter(|id| !own.contains(id))
        {
            let number = found.number(store, ends, id, |name| {
                if let Some(known) = names.numbers.get(name) {
                    return Some(*known);
                }
                let number = names.layers.len();
                names.numbers.insert(name.to_vec(), number);
                names.layers.push(Vec::new());
                Some(number)
            })?;
            if let Some(layers) = number.and_then(|number| names.layers.get_mut(number)) {
                layers.push(id);
            }
        }
        Ok(names)
    }
}

/// The `/Order` selection frame.
struct Frame {
    items: Vec<Object>,
    pos: usize,
    out: Vec<Object>,
    /// The previous item is an OCG that left: an array of sublayers without a label after it is
    /// expanded one level up.
    parent_gone: bool,
}

/// The `/Order` selection (R15) without recursion: a reference to a copy stays, to an untransferred
/// OCG — leaves; a nested array is selected itself, an empty one leaves; an array of sublayers
/// without a label whose OCG left is expanded one level up; the label stays first.
fn filter_order(
    source: &Document,
    order: &[Object],
    kept: &BTreeSet<ObjId>,
) -> Result<Vec<Object>, Error> {
    // The objects at the ends of the references met: whether each is an array, which is then
    // expanded once.
    let mut visited: BTreeMap<ObjId, bool> = BTreeMap::new();
    let mut stack = vec![Frame {
        items: copy_of(order),
        pos: 0,
        out: Vec::new(),
        parent_gone: false,
    }];
    loop {
        let Some(frame) = stack.last_mut() else {
            return Ok(Vec::new());
        };
        if frame.pos >= frame.items.len() {
            let Some(done) = stack.pop() else {
                return Ok(Vec::new());
            };
            let labelled = matches!(done.out.first(), Some(Object::Str(_)));
            let content = done.out.len() - usize::from(labelled);
            let Some(parent) = stack.last_mut() else {
                return Ok(done.out);
            };
            let flatten = parent.parent_gone && !labelled;
            parent.parent_gone = false;
            if content == 0 {
                continue;
            }
            if flatten {
                parent.out.extend(done.out);
            } else {
                parent.out.push(Object::Array(done.out));
            }
            continue;
        }
        let index = frame.pos;
        frame.pos += 1;
        // An item is taken from the frame, not copied: a copy of the nested array at each level
        // would give a square of the depth.
        let Some(item) = frame
            .items
            .get_mut(index)
            .map(|slot| std::mem::replace(slot, Object::Null))
        else {
            continue;
        };
        match item {
            Object::Str(_) if index == 0 => frame.out.push(item),
            Object::Array(items) => {
                stack.push(Frame {
                    items,
                    pos: 0,
                    out: Vec::new(),
                    parent_gone: false,
                });
            }
            Object::Ref(id) => {
                if kept.contains(&id) {
                    frame.out.push(item);
                    frame.parent_gone = false;
                    continue;
                }
                let end = end_in(&source.store, &source.ends, id, Some(id), VALUE)?;
                if let Some(array) = visited.get(&end) {
                    frame.parent_gone |= !array;
                    continue;
                }
                let value = deref(&source.store, &source.ends, &item)?;
                let array = match value.as_ref().map(|(_, value)| value.object()) {
                    Some(Object::Array(items)) => Some(copy_of(items)),
                    _ => None,
                };
                visited.insert(end, array.is_some());
                match array {
                    Some(items) => stack.push(Frame {
                        items,
                        pos: 0,
                        out: Vec::new(),
                        parent_gone: false,
                    }),
                    None => frame.parent_gone = true,
                }
            }
            _ => {}
        }
    }
}

/// The plan lists in target terms: `OCGs` and the `/D` lists.
pub(crate) type Lists = BTreeMap<&'static str, Vec<Object>>;

/// Replace in `at` the former contribution `old` (the last occurrence in a row) with `new`; no
/// contribution — append.
///
/// The window is first compared by its ends: the items of the contribution refer to the copies of
/// this registry, outside its block there are none, so the full comparison falls only to the block
/// itself, and the search is linear even with repeats in the contribution (`/Locked`, the source
/// `/Order`).
fn replace(at: &mut At<Vec<Object>>, old: &[Object], new: Vec<Object>) {
    let found = match (old.first(), old.last()) {
        (Some(first), Some(last)) if old.len() <= at.value.len() => {
            (0..=at.value.len() - old.len()).rev().find(|start| {
                let end = *start + old.len();
                at.value.get(end - 1) == Some(last)
                    && at.value.get(*start) == Some(first)
                    && at.value.get(*start..end) == Some(old)
            })
        }
        _ => None,
    };
    match found {
        Some(start) => {
            if at.value.get(start..start + old.len()) != Some(new.as_slice()) {
                at.value.splice(start..start + old.len(), new);
                at.changed = true;
            }
        }
        None => {
            if !new.is_empty() {
                at.value.extend(new);
                at.changed = true;
            }
        }
    }
}

impl LayerPlan {
    /// The place of a new `/OCProperties`; `None` — the target already has one.
    pub(crate) fn slot(&self) -> Option<u32> {
        self.slot
    }

    /// The source contribution in target terms; computed once per call.
    pub(crate) fn lists(&self, rw: &mut Rewriter<'_>) -> Result<Lists, Error> {
        let refs = |rw: &mut Rewriter<'_>, ids: &[ObjId]| -> Result<Vec<Object>, Error> {
            ids.iter().map(|id| rw.object(&Object::Ref(*id))).collect()
        };
        let objects = |rw: &mut Rewriter<'_>, items: &[Object]| -> Result<Vec<Object>, Error> {
            items.iter().map(|item| rw.object(item)).collect()
        };
        Ok(BTreeMap::from([
            ("OCGs", refs(rw, &self.copies)?),
            ("OFF", refs(rw, &self.off)?),
            ("ON", refs(rw, &self.on)?),
            ("Order", objects(rw, &self.order)?),
            ("RBGroups", objects(rw, &self.rbgroups)?),
            ("Locked", refs(rw, &self.locked)?),
            ("AS", objects(rw, &self.usage)?),
        ]))
    }

    /// The contribution for the registry after the call.
    pub(crate) fn contribution(&self, lists: Lists) -> Contribution {
        Contribution {
            copied: self.copies.iter().copied().collect(),
            unlisted: self.unlisted.clone(),
            lists,
        }
    }

    /// The target's new `/OCProperties` (R15): `/OCGs` — copies, `/D` — the source `/Name`,
    /// `/Creator`, `/ListMode` and the selected lists.
    pub(crate) fn create(&self, rw: &mut Rewriter<'_>, lists: &Lists) -> Result<Put, Error> {
        let mut d = Vec::new();
        for (key, value) in &self.meta {
            d.push((key.clone(), rw.object(value)?));
        }
        for key in LISTS {
            if let Some(list) = lists.get(key).filter(|list| !list.is_empty()) {
                d.push((Name::new(key), Object::Array(list.clone())));
            }
        }
        let ocgs = lists.get("OCGs").cloned().unwrap_or_default();
        Ok(Put::Object(Object::Dict(Dict::from_pairs(vec![
            (Name::new("OCGs"), Object::Array(ocgs)),
            (Name::new("D"), Object::Dict(Dict::from_pairs(d)?)),
        ])?)))
    }

    /// The source contribution to the target `/OCProperties` (R15): the former contribution
    /// `before` is replaced in place, the new lists are appended.
    pub(crate) fn extend(
        self,
        lists: Lists,
        before: &Contribution,
        batch: &mut Batch<'_>,
    ) -> Result<(), Error> {
        let Some(mut target) = self.target else {
            return Ok(());
        };
        for (key, items) in lists {
            let old = before.lists.get(key).map_or(&[][..], Vec::as_slice);
            let at = if key == "OCGs" {
                Some(&mut target.ocgs)
            } else {
                target.lists.get_mut(key)
            };
            if let Some(at) = at {
                replace(at, old, items);
            }
        }
        write_back(batch, target)
    }
}

/// The target catalog's reference to the new `/OCProperties`.
pub(crate) fn link(batch: &mut Batch<'_>, id: ObjId) -> Result<(), Error> {
    let root = batch
        .store()
        .root()
        .ok_or_else(|| malformed(None, "the target has no catalog"))?;
    batch.edit(root, |put| {
        if let Put::Object(Object::Dict(catalog)) = put {
            catalog.insert(Name::new("OCProperties"), Object::Ref(id));
        }
        Ok(())
    })
}

/// Write the changed parts of the target `/OCProperties` where they lie.
fn write_back(batch: &mut Batch<'_>, mut target: TargetProps) -> Result<(), Error> {
    let array = |batch: &mut Batch<'_>, at: &At<Vec<Object>>| -> Result<Option<Object>, Error> {
        if !at.changed {
            return Ok(None);
        }
        let value = Object::Array(at.value.clone());
        match at.id {
            Some(id) => {
                batch.put(id, Put::Object(value))?;
                Ok(None)
            }
            None => Ok(Some(value)),
        }
    };
    for key in LISTS {
        if let Some(at) = target.lists.get(key)
            && let Some(value) = array(batch, at)?
        {
            target.d.value.insert(Name::new(key), value);
            target.d.changed = true;
        }
    }
    if let Some(value) = array(batch, &target.ocgs)? {
        target.props.value.insert(Name::new("OCGs"), value);
        target.props.changed = true;
    }
    if target.d.changed {
        match target.d.id {
            Some(id) => batch.put(id, Put::Object(Object::Dict(target.d.value.clone())))?,
            None => {
                target
                    .props
                    .value
                    .insert(Name::new("D"), Object::Dict(target.d.value.clone()));
                target.props.changed = true;
            }
        }
    }
    if target.props.changed {
        match target.props.id {
            Some(id) => batch.put(id, Put::Object(Object::Dict(target.props.value)))?,
            None => {
                let props = target.props.value;
                batch.edit(target.root, |put| {
                    if let Put::Object(Object::Dict(catalog)) = put {
                        catalog.insert(Name::new("OCProperties"), Object::Dict(props));
                    }
                    Ok(())
                })?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
