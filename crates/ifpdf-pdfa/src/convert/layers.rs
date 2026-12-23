//! `Fix` step of optional content configurations (row 49): a configuration without `/Name`, with
//! an empty one or with the name of an earlier configuration gets `Default` (`/D`) or `Config
//! <n>`; an `/Order` array gets the OCGs of `/OCGs` it lacks, at its end in `/OCGs` order. `/ON`,
//! `/OFF`, `/Locked`, `/BaseState` stay, so the page renders the same: an `/Order` array that such
//! a key names too stays as it is, and the configurations get a new one.
//!
//!
//! The same walk removes `/AS` of a direct configuration (6.9-4, class `Remove`, under `Remove`
//! only); a configuration by reference loses it through `removals`.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Error, Limits};
use ifpdf_cos::{Body, Dict, ErrorKind, Name, ObjId, Object, Put};
use ifpdf_model::Batch;

use crate::chain::Ends;

/// Rule numbers this step fixes.
pub(crate) const RULES: [&str; 3] = ["6.9-1", "6.9-2", "6.9-3"];

/// What the step does.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Order {
    /// Names of the configurations (6.9-1, 6.9-2).
    pub names: bool,
    /// OCGs an `/Order` lacks (6.9-3): off when R0 left 6.9-3 unchecked — the check could
    /// not walk the arrays, so the step does not walk them either.
    pub order: bool,
    /// `/AS` of a direct configuration (6.9-4, under `Remove`).
    pub states: bool,
}

/// The budget of one run (`Limits::ceiling.items`): one count for the configurations, the
/// `/Order` items walked, the OCGs compared and the references appended. Out of budget —
/// `pdf.limit`, the document is not written.
struct Budget(u64);

impl Budget {
    fn spend(&mut self, steps: usize) -> Result<(), Error> {
        let steps = u64::try_from(steps).unwrap_or(u64::MAX);
        match self.0.checked_sub(steps) {
            Some(left) => {
                self.0 = left;
                Ok(())
            }
            None => {
                self.0 = 0;
                Err(ifpdf_cos::Error::new(
                    ErrorKind::Limit,
                    "optional content configurations exceed the step budget".to_owned(),
                )
                .into())
            }
        }
    }
}

fn get(batch: &Batch<'_>, object: &Object) -> Option<Object> {
    match object {
        Object::Ref(id) => match batch.get(*id).ok()??.body.clone() {
            Body::Object(object) => Some(object),
            Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

/// `object`, a reference as the one to the end of its chain: the object to read and to put back.
fn named(batch: &Batch<'_>, ends: &Ends, object: &Object) -> Object {
    let end = ends.id(batch.store(), object).map(Object::Ref);
    end.unwrap_or_else(|| object.clone())
}

/// References of one direct `/Order` tree (nested direct arrays), without recursion.
fn references(items: &[Object], out: &mut Vec<ObjId>, budget: &mut Budget) -> Result<(), Error> {
    let mut stack = vec![items];
    while let Some(items) = stack.pop() {
        budget.spend(items.len())?;
        for item in items {
            match item {
                Object::Ref(id) => out.push(*id),
                Object::Array(inner) => stack.push(inner),
                _ => {}
            }
        }
    }
    Ok(())
}

/// OCG references anywhere in an `/Order` tree (nested arrays, arrays by reference): an
/// iterative walk, an array by reference is walked once (a cycle ends there).
fn collect(
    batch: &Batch<'_>,
    ends: &Ends,
    order: &Object,
    found: &mut BTreeSet<ObjId>,
    budget: &mut Budget,
) -> Result<(), Error> {
    let mut todo = Vec::new();
    let mut seen = BTreeSet::new();
    match order {
        Object::Ref(id) => todo.push(*id),
        Object::Array(items) => references(items, &mut todo, budget)?,
        _ => {}
    }
    while let Some(id) = todo.pop() {
        let Some(id) = ends.id(batch.store(), &Object::Ref(id)) else {
            continue;
        };
        if seen.contains(&id) || found.contains(&id) {
            continue;
        }
        budget.spend(1)?;
        let held = batch.get(id).ok().flatten();
        match held.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Array(items))) => {
                seen.insert(id);
                references(items, &mut todo, budget)?;
            }
            _ => {
                found.insert(id);
            }
        }
    }
    Ok(())
}

/// The `/Order` arrays of one run.
#[derive(Default)]
struct Orders {
    /// Arrays by reference already judged, each with the new array that stands in its place.
    done: BTreeMap<ObjId, Option<ObjId>>,
    /// [`elsewhere`], found when the first array by reference lacks an OCG.
    elsewhere: Option<BTreeSet<ObjId>>,
}

/// The objects a key other than `/Order` names (`/OFF`, the `/OCGs` of an OCMD), and the sets of
/// `/RBGroups`, by the ends of the references. One pass over the live objects.
fn elsewhere(batch: &Batch<'_>, ends: &Ends) -> BTreeSet<ObjId> {
    fn walk(value: &Object, named: &mut BTreeSet<ObjId>, groups: &mut Vec<Object>) {
        match value {
            Object::Array(items) => items.iter().for_each(|item| walk(item, named, groups)),
            Object::Dict(dict) => keys(dict, named, groups),
            _ => {}
        }
    }
    fn keys(dict: &Dict, named: &mut BTreeSet<ObjId>, groups: &mut Vec<Object>) {
        for (key, value) in dict.iter() {
            if key.as_bytes() != b"Order" {
                named.extend(value.as_ref_id());
            }
            if key.as_bytes() == b"RBGroups" {
                groups.push(value.clone());
            }
            walk(value, named, groups);
        }
    }
    let store = batch.store();
    let (mut named, mut groups, mut links) = (BTreeSet::new(), Vec::new(), Vec::new());
    for num in 1..store.next_id().num {
        let Some(r#gen) = store.live_gen(num) else {
            continue;
        };
        let id = ObjId { num, r#gen };
        match store
            .get(id)
            .ok()
            .flatten()
            .as_deref()
            .map(|held| &held.body)
        {
            Some(Body::Object(Object::Ref(_))) => links.push(id),
            Some(Body::Object(value)) => walk(value, &mut named, &mut groups),
            Some(Body::Stream(stream)) => keys(&stream.dict, &mut named, &mut groups),
            None => {}
        }
    }
    for group in &groups {
        if let Some(Object::Array(sets)) = ends.object(store, group) {
            named.extend(sets.iter().filter_map(Object::as_ref_id));
        }
    }
    for link in links {
        if named.contains(&link) {
            named.extend(ends.id(store, &Object::Ref(link)));
        }
    }
    named
}

/// Put `value` back where `holder` came from: its object, or the caller's copy.
fn put_back(
    batch: &mut Batch<'_>,
    holder: &Object,
    value: Object,
) -> Result<Option<Object>, Error> {
    match holder {
        Object::Ref(id) => {
            batch.put(*id, Put::Object(value))?;
            Ok(None)
        }
        _ => Ok(Some(value)),
    }
}

/// One configuration fixed: name and `/Order` (`fix`), `/AS` of a direct one (`states`).
/// Returns the new value when it is direct, whether it was fixed, whether `/AS` went.
#[allow(clippy::too_many_arguments)]
fn config(
    batch: &mut Batch<'_>,
    ends: &Ends,
    holder: &Object,
    name: Option<Vec<u8>>,
    ocgs: &[ObjId],
    orders: &mut Orders,
    (fix, states): (bool, bool),
    budget: &mut Budget,
) -> Result<(Option<Object>, bool, bool), Error> {
    let Some(Object::Dict(mut dict)) = get(batch, holder) else {
        return Ok((None, false, false));
    };
    let mut changed = false;
    if let Some(name) = name {
        dict.insert(Name::new("Name"), Object::Str(name));
        changed = true;
    }
    let order = dict.get(b"Order").filter(|_| fix);
    let order = order.map(|order| named(batch, ends, order));
    let id = order.as_ref().and_then(Object::as_ref_id);
    if let Some(judged) = id.and_then(|id| orders.done.get(&id)) {
        if let Some(copy) = judged {
            dict.insert(Name::new("Order"), Object::Ref(*copy));
            changed = true;
        }
    } else if let Some(order) = order {
        let mut found = BTreeSet::new();
        collect(batch, ends, &order, &mut found, budget)?;
        budget.spend(ocgs.len())?;
        let missing: Vec<Object> = ocgs
            .iter()
            .filter(|id| !found.contains(id))
            .map(|id| Object::Ref(*id))
            .collect();
        let mut copy = None;
        if !missing.is_empty()
            && let Some(Object::Array(mut items)) = get(batch, &order)
        {
            budget.spend(items.len().saturating_add(missing.len()))?;
            items.extend(missing);
            let value = Object::Array(items);
            let direct = if id.is_some_and(|id| {
                let named = orders
                    .elsewhere
                    .get_or_insert_with(|| elsewhere(batch, ends));
                named.contains(&id)
            }) {
                copy = Some(batch.add(Put::Object(value))?);
                copy.map(Object::Ref)
            } else {
                put_back(batch, &order, value)?
            };
            if let Some(direct) = direct {
                dict.insert(Name::new("Order"), direct);
            }
            changed = true;
        }
        if let Some(id) = id {
            orders.done.insert(id, copy);
        }
    }
    let cut = states && holder.as_ref_id().is_none() && dict.remove(b"AS").is_some();
    if !changed && !cut {
        return Ok((None, false, false));
    }
    Ok((put_back(batch, holder, Object::Dict(dict))?, changed, cut))
}

/// Fix the configurations of `/OCProperties` and remove `/AS` of the direct ones, as `what`
/// says; returns the numbers of configurations fixed and of `/AS` removed.
pub(crate) fn run(
    batch: &mut Batch<'_>,
    what: Order,
    limits: &Limits,
) -> Result<(usize, usize), Error> {
    let (fix, states) = (what.names, what.states);
    let mut budget = Budget(limits.ceiling.items);
    let Some(root) = batch.store().root() else {
        return Ok((0, 0));
    };
    let Some(Object::Dict(catalog)) = get(batch, &Object::Ref(root)) else {
        return Ok((0, 0));
    };
    let ends = Ends::default();
    let Some(holder) = catalog.get(b"OCProperties") else {
        return Ok((0, 0));
    };
    let holder = named(batch, &ends, holder);
    let Some(Object::Dict(mut ocp)) = get(batch, &holder) else {
        return Ok((0, 0));
    };
    // `/OCGs` in its order, each OCG once.
    let ocgs: Vec<ObjId> = match ocp
        .get(b"OCGs")
        .and_then(|list| ends.object(batch.store(), list))
    {
        Some(Object::Array(items)) => {
            budget.spend(items.len())?;
            let mut once = BTreeSet::new();
            items
                .iter()
                .filter_map(|item| ends.id(batch.store(), item))
                .filter(|id| once.insert(*id))
                .collect()
        }
        _ => Vec::new(),
    };
    let configs_holder = ocp.get(b"Configs").map(|list| named(batch, &ends, list));
    let mut configs: Vec<Object> = match configs_holder.as_ref().and_then(|list| get(batch, list)) {
        Some(Object::Array(items)) => items,
        _ => Vec::new(),
    };
    // Names in order: `/D`, then `/Configs`; one object judged once.
    let mut entries: Vec<Object> = ocp.get(b"D").into_iter().cloned().collect();
    let first_config = entries.len();
    entries.extend(configs.iter().cloned());
    for entry in &mut entries {
        *entry = named(batch, &ends, entry);
    }
    budget.spend(entries.len())?;
    let mut taken: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut names: Vec<Option<Vec<u8>>> = Vec::new();
    let text = |name: &Object| ends.object(batch.store(), name);
    for entry in &entries {
        if entry.as_ref_id().is_some_and(|id| !seen.insert(id)) {
            names.push(None);
            continue;
        }
        let current = match get(batch, entry) {
            Some(Object::Dict(dict)) => match dict.get(b"Name").and_then(text) {
                Some(Object::Str(name)) if !name.is_empty() => Some(name),
                _ => None,
            },
            _ => None,
        };
        match current {
            Some(name) if taken.insert(name.clone()) => names.push(None),
            _ => names.push(Some(Vec::new())),
        }
    }
    // `Config <n>`: n starts at the place of the configuration and only grows over the
    // slots, so the probes of taken names are one pass, not one per slot.
    let mut number = 0usize;
    for (index, slot) in names.iter_mut().enumerate() {
        if slot.is_none() {
            continue;
        }
        if index == 0 && first_config == 1 && taken.insert(b"Default".to_vec()) {
            *slot = Some(b"Default".to_vec());
            continue;
        }
        number = number
            .saturating_add(1)
            .max(index + usize::from(first_config == 0));
        loop {
            budget.spend(1)?;
            let name = format!("Config {number}").into_bytes();
            if taken.insert(name.clone()) {
                *slot = Some(name);
                break;
            }
            number = number.saturating_add(1);
        }
    }
    if !fix {
        names.iter_mut().for_each(|name| *name = None);
    }
    let mut orders = Orders::default();
    let mut count = 0;
    let mut cuts = 0;
    let mut ocp_changed = false;
    let mut configs_changed = false;
    for (index, (entry, name)) in entries.iter().zip(names).enumerate() {
        let (direct, changed, cut) = config(
            batch,
            &ends,
            entry,
            name,
            &ocgs,
            &mut orders,
            (fix && what.order, states),
            &mut budget,
        )?;
        count += usize::from(changed);
        cuts += usize::from(cut);
        let Some(direct) = direct else {
            continue;
        };
        if index < first_config {
            ocp.insert(Name::new("D"), direct);
            ocp_changed = true;
        } else if let Some(slot) = configs.get_mut(index - first_config) {
            *slot = direct;
            configs_changed = true;
        }
    }
    if configs_changed
        && let Some(list) = &configs_holder
        && let Some(direct) = put_back(batch, list, Object::Array(configs))?
    {
        ocp.insert(Name::new("Configs"), direct);
        ocp_changed = true;
    }
    if ocp_changed && let Some(direct) = put_back(batch, &holder, Object::Dict(ocp))? {
        let mut catalog: Dict = catalog;
        catalog.insert(Name::new("OCProperties"), direct);
        batch.put(root, Put::Object(Object::Dict(catalog)))?;
    }
    Ok((count, cuts))
}
