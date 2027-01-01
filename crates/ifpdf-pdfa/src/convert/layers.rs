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
use std::sync::Arc;

use ifpdf_conform::{Error, Limits};
use ifpdf_cos::{Body, Dict, ErrorKind, Name, ObjId, Object, Put};
use ifpdf_host::Cancel;
use ifpdf_model::Batch;

use crate::chain::Ends;
use crate::checks::Got;
use crate::checks::objects::order_key;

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
            Body::Object(object) => {
                let keys = object.as_dict().map_or(0, Dict::len);
                crate::tally::add("configurations", keys);
                Some(object)
            }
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
        crate::tally::add("orders", items.len());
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
        crate::tally::add("orders", 1);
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
struct Orders<'o> {
    /// The OCGs of `/OCGs`, each once.
    ocgs: &'o [ObjId],
    /// Arrays by reference already judged, each with the new array that stands in its place.
    done: BTreeMap<ObjId, Option<ObjId>>,
    /// The OCGs an array lacks by what it holds ([`order_key`]); an edit of an array object drops all.
    missing: BTreeMap<Vec<ObjId>, Arc<[ObjId]>>,
    /// [`elsewhere`], found when the first array by reference lacks an OCG.
    elsewhere: Option<BTreeSet<ObjId>>,
    /// The items of the direct arrays kept for the direct `/Configs`, which end in one value.
    held: usize,
}

impl Orders<'_> {
    /// The OCGs the array `order` lacks.
    fn missing(
        &mut self,
        batch: &Batch<'_>,
        ends: &Ends,
        order: &Object,
        budget: &mut Budget,
    ) -> Result<Arc<[ObjId]>, Error> {
        let end = |object: &Object| {
            crate::tally::add("orders", 1);
            ends.id(batch.store(), object)
        };
        // The conversion has no flag inside a step: the budget ends it.
        let key = order_key(order, end, &Cancel::new());
        if let Some(key) = &key
            && let Some(known) = self.missing.get(key)
        {
            budget.spend(key.len())?;
            return Ok(Arc::clone(known));
        }
        let mut found = BTreeSet::new();
        collect(batch, ends, order, &mut found, budget)?;
        crate::tally::add("orders", self.ocgs.len());
        budget.spend(self.ocgs.len())?;
        let missing = self.ocgs.iter().filter(|id| !found.contains(id)).copied();
        let missing: Arc<[ObjId]> = missing.collect();
        if let Some(key) = key {
            self.missing.insert(key, Arc::clone(&missing));
        }
        Ok(missing)
    }

    /// `items` more in the direct arrays of the direct `/Configs`: past what the store takes in one
    /// value, its refusal, before they are made.
    fn hold(&mut self, batch: &Batch<'_>, items: usize) -> Result<(), Error> {
        self.held = self.held.saturating_add(items);
        let limits = batch.store().limits();
        let (value, edit) = (limits.value_items, limits.edit_items());
        if self.held <= value.min(edit) {
            return Ok(());
        }
        let text = if value <= edit {
            "too many elements in a PDF value"
        } else {
            "edit memory exceeds the file size limit"
        };
        Err(ifpdf_cos::Error::new(ErrorKind::Limit, text.to_owned()).into())
    }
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
        if let Some(sets) = ends.read(store, group).as_ref().and_then(Got::array) {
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

/// One configuration fixed: name and `/Order` (`fix`), `/AS` of a direct one (`states`); `listed` — it
/// stands in `/Configs`. Returns the new value when it is direct, whether it was fixed, whether `/AS`
/// went.
#[allow(clippy::too_many_arguments)]
fn config(
    batch: &mut Batch<'_>,
    ends: &Ends,
    (holder, listed): (&Object, bool),
    name: Option<Vec<u8>>,
    orders: &mut Orders<'_>,
    (fix, states): (bool, bool),
    budget: &mut Budget,
) -> Result<(Option<Object>, bool, bool), Error> {
    let held = ends.read(batch.store(), holder);
    let Some(dict) = held.as_ref().and_then(Got::dict) else {
        return Ok((None, false, false));
    };
    let direct_config = holder.as_ref_id().is_none();
    let mut sets: Vec<(&str, Object)> = Vec::new();
    let mut changed = false;
    if let Some(name) = name {
        sets.push(("Name", Object::Str(name)));
        changed = true;
    }
    let order = dict.get(b"Order").filter(|_| fix);
    let id = order.and_then(|order| ends.id(batch.store(), order));
    if let Some(judged) = id.and_then(|id| orders.done.get(&id)) {
        if let Some(copy) = judged {
            sets.push(("Order", Object::Ref(*copy)));
            changed = true;
        }
    } else if let Some(order) = order {
        let mut copy = None;
        let array = ends.read(batch.store(), order);
        if let Some(own) = array.as_ref().and_then(Got::array) {
            let missing = orders.missing(batch, ends, order, budget)?;
            if !missing.is_empty() {
                let count = own.len().saturating_add(missing.len());
                budget.spend(count)?;
                if id.is_none() && direct_config && listed {
                    orders.hold(batch, count)?;
                }
                crate::tally::add("added", missing.len());
                let missing = missing.iter().map(|id| Object::Ref(*id));
                let value = Object::Array(own.iter().cloned().chain(missing).collect());
                if let Some(id) = id {
                    let named = orders
                        .elsewhere
                        .get_or_insert_with(|| elsewhere(batch, ends));
                    if named.contains(&id) {
                        let new = batch.add(Put::Object(value))?;
                        copy = Some(new);
                        sets.push(("Order", Object::Ref(new)));
                    } else {
                        batch.put(id, Put::Object(value))?;
                        // An array another `/Order` holds may have changed.
                        orders.missing.clear();
                    }
                } else {
                    sets.push(("Order", value));
                }
                changed = true;
            }
        }
        if let Some(id) = id {
            orders.done.insert(id, copy);
        }
    }
    let cut = states && direct_config && dict.contains_key(b"AS");
    if sets.is_empty() && !cut {
        return Ok((None, changed, false));
    }
    crate::tally::add("configurations", dict.len());
    let mut dict = dict.clone();
    for (key, value) in sets {
        dict.insert(Name::new(key), value);
    }
    if cut {
        dict.remove(b"AS");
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
    let list = ocp.get(b"OCGs");
    let list = list.and_then(|list| ends.read(batch.store(), list));
    let ocgs: Vec<ObjId> = match list.as_ref().and_then(Got::array) {
        Some(items) => {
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
    // Name objects already read: another configuration with one repeats it, or has no name either.
    let mut read: BTreeSet<ObjId> = BTreeSet::new();
    for entry in &entries {
        if entry.as_ref_id().is_some_and(|id| !seen.insert(id)) {
            names.push(None);
            continue;
        }
        let held = ends.read(batch.store(), entry);
        let name = held.as_ref().and_then(Got::dict);
        let name = name.and_then(|dict| dict.get(b"Name"));
        let id = name.and_then(|name| ends.id(batch.store(), name));
        if id.is_some_and(|id| read.contains(&id)) {
            names.push(Some(Vec::new()));
            continue;
        }
        let name = name.and_then(|name| ends.read(batch.store(), name));
        let name = name.as_ref().and_then(Got::string);
        let current = name.filter(|name| !name.is_empty()).map(<[u8]>::to_vec);
        read.extend(id);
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
    let mut orders = Orders {
        ocgs: &ocgs,
        done: BTreeMap::new(),
        missing: BTreeMap::new(),
        elsewhere: None,
        held: 0,
    };
    let mut visited: BTreeSet<ObjId> = BTreeSet::new();
    let mut count = 0;
    let mut cuts = 0;
    let mut ocp_changed = false;
    let mut configs_changed = false;
    for (index, (entry, name)) in entries.iter().zip(names).enumerate() {
        // One object is one configuration.
        if entry.as_ref_id().is_some_and(|id| !visited.insert(id)) {
            continue;
        }
        let (direct, changed, cut) = config(
            batch,
            &ends,
            (entry, index >= first_config),
            name,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::batch;
    use crate::tally::testing as tally;
    use ifpdf_model::{Bytes, Document};

    /// A file with `configs` as `/Configs` over the groups `ocgs`, both lists of references or values,
    /// then `objects` from number 5.
    fn file(configs: &str, ocgs: &str, objects: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
        let mut all = vec![
            b"<< /Type /Catalog /Pages 2 0 R /OCProperties 4 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".to_vec(),
            format!("<< /D << /Name (d) >> /OCGs [{ocgs}] /Configs [{configs}] >>").into_bytes(),
        ];
        all.extend(objects);
        all
    }

    fn group(at: usize) -> Vec<u8> {
        format!("<< /Type /OCG /Name (g{at}) >>").into_bytes()
    }

    fn refs(numbers: std::ops::Range<usize>) -> String {
        numbers.map(|number| format!("{number} 0 R ")).collect()
    }

    /// The names and the arrays of `doc` fixed, the steps counted anew.
    fn fixed(doc: &mut Document) -> Result<(usize, usize), Error> {
        let what = Order {
            names: true,
            order: true,
            states: false,
        };
        tally::reset();
        batch(doc, |batch| run(batch, what, &Limits::default()))
    }

    /// The `/Order` of each configuration of `/Configs`, as it is written.
    fn orders(doc: &Document) -> Vec<String> {
        let end = |object: &Object| crate::chain::read(doc, object)?.object().cloned();
        let held = Object::Ref(ObjId { num: 4, r#gen: 0 });
        let Some(Object::Dict(held)) = end(&held) else {
            panic!("no /OCProperties");
        };
        let Some(Object::Array(configs)) = held.get(b"Configs").and_then(end) else {
            panic!("no /Configs");
        };
        let order = |config: &Object| match end(config) {
            Some(Object::Dict(config)) => shown(config.get(b"Order").expect("an /Order")),
            _ => panic!("no configuration"),
        };
        configs.iter().map(order).collect()
    }

    fn shown(object: &Object) -> String {
        match object {
            Object::Ref(id) => id.num.to_string(),
            Object::Array(items) => {
                let items: Vec<_> = items.iter().map(shown).collect();
                format!("[{}]", items.join(" "))
            }
            _ => "-".to_owned(),
        }
    }

    /// One configuration many references name is read once.
    #[test]
    fn configurations_are_read_once() {
        let keys: String = (0..1_000).map(|at| format!("/k{at} 1 ")).collect();
        let held = format!("<< {keys} >>").into_bytes();
        let mut doc = tally::open(&file(&"5 0 R ".repeat(200), "", vec![held]));
        fixed(&mut doc).expect("fixed");
        let copied = tally::of("configurations");
        assert!((1_000..=1_100).contains(&copied), "{copied} entries");
    }

    /// An array of groups is walked once, by the check and by the conversion, however the
    /// configurations wrap it, and each of them gets the group it lacks.
    #[test]
    fn orders_are_walked_once() {
        let configs: String = (0..200)
            .map(|at| {
                let order = if at % 2 == 0 {
                    "[5 0 R]"
                } else {
                    "[(a) [5 0 R]]"
                };
                format!("<< /Name (c{at}) /Order {order} >> ")
            })
            .collect();
        let groups = 1_000;
        let mut over = Vec::new();
        for lacks in [0, 1] {
            let mut objects = vec![format!("[{}]", refs(6..6 + groups - lacks)).into_bytes()];
            objects.extend((0..groups).map(group));
            let objects = file(&configs, &refs(6..6 + groups), objects);
            // The sum: the groups, those of the array, a configuration with what its array holds.
            let most = 2 * (groups + groups + 200 * 3);
            let bytes = ifpdf_cos::testing::document(&objects);
            let report = tally::check(bytes, &crate::parts::A2B, 50_000);
            let steps = tally::of("orders");
            if steps > most {
                over.push(format!("check, {lacks} missing: {steps} steps"));
            }
            let found = report.findings.iter().filter(|f| f.rule.ends_with("6.9-3"));
            let found = found.count();
            let unchecked: Vec<_> = report.unchecked.iter().map(|one| one.rule).collect();
            if !unchecked.is_empty() {
                over.push(format!("check, {lacks} missing: unchecked {unchecked:?}"));
            } else {
                assert_eq!(found > 0, lacks > 0);
            }
            let mut doc = tally::open(&objects);
            fixed(&mut doc).expect("fixed");
            let steps = tally::of("orders");
            if steps > most {
                over.push(format!("conversion, {lacks} missing: {steps} steps"));
            }
            let last = format!(" {}]", 5 + groups);
            for (at, order) in orders(&doc).iter().enumerate() {
                let own = if at % 2 == 0 { "[5" } else { "[- [5]" };
                let end = if lacks == 0 { "]" } else { &last };
                assert_eq!(*order, format!("{own}{end}"), "{at}");
            }
        }
        assert!(over.is_empty(), "{over:#?}");
    }

    /// What an `/Order` holds decides, not its first item or the array it wraps.
    #[test]
    fn each_order_gets_what_it_lacks() {
        // Objects 5 and 6: the arrays; 7, 8, 9: the groups.
        let run = |configs: &[&str], five: &str, six: &str| {
            let configs: String = configs
                .iter()
                .enumerate()
                .map(|(at, order)| format!("<< /Name (c{at}) /Order {order} >> "))
                .collect();
            let arrays = [five, six].map(|array| array.as_bytes().to_vec());
            let objects = arrays.into_iter().chain((0..3).map(group)).collect();
            let mut doc = tally::open(&file(&configs, &refs(7..10), objects));
            fixed(&mut doc).expect("fixed");
            let held = doc.get(ObjId { num: 5, r#gen: 0 }).ok().flatten();
            let five = match held.as_deref().map(|held| &held.body) {
                Some(Body::Object(object)) => shown(object),
                _ => panic!("no array"),
            };
            (orders(&doc), five)
        };
        let gaps = run(&["[5 0 R 6 0 R]", "[6 0 R]"], "[7 0 R]", "[8 0 R]");
        assert_eq!(gaps.0, ["[5 6 9]", "[6 7 9]"]);
        assert_eq!(gaps.1, "[7]");
        // The second configuration edits the array, the third finds nothing missing.
        let edited = run(&["[5 0 R]", "5 0 R", "[5 0 R]"], "[7 0 R 8 0 R]", "[8 0 R]");
        assert_eq!(edited.0, ["[5 9]", "5", "[5]"]);
        assert_eq!(edited.1, "[7 8 9]");
        // A group beside the array.
        let beside = run(&["[5 0 R]", "[5 0 R 9 0 R]"], "[7 0 R 8 0 R]", "[]");
        assert_eq!(beside.0, ["[5 9]", "[5 9]"]);
    }

    /// References appended to direct arrays are counted before they are held.
    #[test]
    fn order_additions_are_counted() {
        let configs: String = (0..50)
            .map(|at| format!("<< /Name (c{at}) /Order [] >> "))
            .collect();
        let objects = file(&configs, &refs(5..1_005), (0..1_000).map(group).collect());
        let limits = ifpdf_model::Limits {
            file_bytes: 1 << 20,
            ..ifpdf_model::Limits::default()
        };
        let bytes = Bytes::from(ifpdf_cos::testing::document(&objects));
        let mut doc = Document::open(bytes, &limits).expect("opens");
        let refused = fixed(&mut doc).expect_err("over the limit");
        assert!(
            refused
                .message
                .contains("edit memory exceeds the file size limit"),
            "{}",
            refused.message
        );
        let added = tally::of("added");
        assert!(added <= limits.edit_items(), "{added} references");
    }
}
