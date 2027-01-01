//! Optional content configurations: 15930-7 §6.24. The configurations are `/D` and each element of
//! `/Configs` of the catalog's `/OCProperties`, read through `Document::get`; no `/OCProperties` —
//! no findings.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_host::Cancel;
use ifpdf_model::{Dict, Document, ObjId, Object, Step, Value};

use crate::facts::{
    Beat, Facts, Got, PAST, catalog_value, dict_of, got, got_id, held, named, polled,
};

pub(crate) const NAME: &str = "pdfx.oc.name";
pub(crate) const ORDER: &str = "pdfx.oc.order";
const AS: &str = "pdfx.oc.as";

/// How many missing references the `oc.order` text lists.
const FIRST: usize = 8;

/// A configuration dictionary and where it is.
pub(crate) struct Config {
    value: Value,
    pub(crate) place: Place,
    /// `/D`, the default configuration.
    pub(crate) default: bool,
}

impl Config {
    /// The value of `key` as it is kept: [`held`].
    pub(crate) fn held(&self, doc: &Document, key: &[u8]) -> Got<'static> {
        held(doc, self.value.key(key))
    }

    pub(crate) fn dict(&self) -> &Dict {
        dict_of(&self.value)
    }
}

/// `/OCProperties`: its configurations in order (`/D`, then `/Configs`), the groups of `/OCGs` in
/// order (the objects at the chain's end, ISO 32000-2 §7.3.10), and the reasons of unreadable
/// parts.
pub(crate) struct Props {
    pub(crate) configs: Vec<Config>,
    ocgs: Vec<ObjId>,
    /// The same, to ask for one.
    groups: BTreeSet<ObjId>,
    /// The reference `/OCGs` holds to each group of `ocgs`.
    held: Vec<ObjId>,
    pub(crate) broken: Vec<String>,
    /// `/OCGs` items that cannot be read, a chain that loops included: only `pdfx.oc.order` reads
    /// the items.
    pub(crate) ocgs_broken: Vec<String>,
}

/// Why the groups an `/Order` names are not known.
#[derive(Clone)]
pub(crate) enum Unknown {
    /// An item cannot be read.
    Item(String),
    /// The items [`Orders`] may visit are used up.
    Past,
}

/// What an `/Order` lacks: the number of groups and the first of them.
type Lack = (usize, Vec<ObjId>);

/// The place of a value: many keys may lead to one.
pub(crate) type At = (ObjId, Vec<Step>);

pub(crate) fn at(value: &Value) -> At {
    (value.holder(), value.path().to_vec())
}

/// The walks over the `/Order` arrays of the configurations, each array once.
pub(crate) struct Orders {
    known: BTreeMap<At, Result<Lack, Unknown>>,
    /// The items still to visit: `Limits::ceiling.items`. An array around a shared one is a place
    /// of its own, so the walks are counted beside [`Orders::known`].
    room: u64,
}

impl Orders {
    pub(crate) fn new(room: u64) -> Orders {
        Orders {
            known: BTreeMap::new(),
            room,
        }
    }

    /// The groups of `/OCGs` that `order` reaches, at any depth.
    fn named(
        &mut self,
        doc: &Document,
        props: &Props,
        order: &Value,
        cancel: &Cancel,
    ) -> Result<BTreeSet<ObjId>, Unknown> {
        // The references met and the arrays entered, by the object at the chain's end.
        let mut met = BTreeSet::new();
        let mut arrays = BTreeSet::new();
        let mut named = BTreeSet::new();
        // The arrays the walk is in and how many of their items, from the end, are left.
        let mut work: Vec<(Value, usize)> = Vec::new();
        let enter = |work: &mut Vec<(Value, usize)>, value: Value| {
            if let Some(Object::Array(items)) = value.object() {
                let count = items.len();
                work.push((value, count));
            }
        };
        enter(&mut work, order.clone());
        let mut beat = Beat::new(cancel);
        while let Some((array, left)) = work.last_mut() {
            let Some(index) = left.checked_sub(1) else {
                work.pop();
                continue;
            };
            *left = index;
            if beat.stop() {
                return Ok(props.groups.clone());
            }
            crate::tally::add("order", 1);
            self.room = self.room.checked_sub(1).ok_or(Unknown::Past)?;
            let item = match array.object() {
                Some(Object::Array(items)) => items.get(index),
                _ => None,
            };
            let id = match item {
                Some(Object::Array(_)) => {
                    let nested = array.item(index);
                    nested
                        .into_iter()
                        .for_each(|nested| enter(&mut work, nested));
                    continue;
                }
                Some(Object::Ref(id)) if met.insert(*id) => *id,
                _ => continue,
            };
            match got_id(doc, id) {
                Got::Broken(reason) => {
                    return Err(Unknown::Item(format!("/Order item: {reason}")));
                }
                Got::Indirect(value) => {
                    let Some(end) = value.id() else { continue };
                    if props.groups.contains(&end) {
                        named.insert(end);
                    }
                    if arrays.insert(end) {
                        enter(&mut work, value);
                    }
                }
                _ => {}
            }
        }
        Ok(named)
    }

    /// The number of groups of `/OCGs` that `order` does not reach, and the first of them in the
    /// order of `/OCGs`.
    pub(crate) fn lack(
        &mut self,
        doc: &Document,
        props: &Props,
        order: &Value,
        cancel: &Cancel,
    ) -> Result<Lack, Unknown> {
        let at = at(order);
        if let Some(known) = self.known.get(&at) {
            return known.clone();
        }
        let lack = self.named(doc, props, order, cancel).map(|named| {
            let count = props.ocgs.len() - named.len();
            let all = props.ocgs.iter().filter(|end| !named.contains(end));
            // The search ends with the last one that lacks.
            (count, all.take(count.min(FIRST)).copied().collect())
        });
        self.known.insert(at, lack.clone());
        lack
    }

    /// The groups [`Orders::lack`] counts, each as the reference `/OCGs` holds.
    pub(crate) fn missing(
        &mut self,
        doc: &Document,
        props: &Props,
        order: &Value,
    ) -> Result<Vec<ObjId>, Unknown> {
        let named = self.named(doc, props, order, &Cancel::new())?;
        let groups = props.ocgs.iter().zip(&props.held);
        let lack = groups.filter(|(end, _)| !named.contains(end));
        Ok(lack.map(|(_, held)| *held).collect())
    }
}

/// Where a value under a holder is: its own object, else the holder with the key path.
fn place_of(found: &Got, holder: Option<ObjId>, path: String) -> Place {
    match found.id() {
        Some(id) => Place {
            object: Some(id),
            ..Place::default()
        },
        None => Place {
            object: holder,
            key: Some(path),
            ..Place::default()
        },
    }
}

/// `/OCProperties` of the catalog; absent or not a dictionary — `None`.
pub(crate) fn props(doc: &Document) -> Result<Option<Props>, String> {
    props_until(doc, &Cancel::new())
}

/// [`props`] until the flag is set.
fn props_until(doc: &Document, cancel: &Cancel) -> Result<Option<Props>, String> {
    let found = held(doc, catalog_value(doc, b"OCProperties"));
    let (holder, prefix) = match found.id() {
        Some(id) => (Some(id), String::new()),
        None => (doc.store().root(), "OCProperties/".to_string()),
    };
    let props = match &found {
        Got::Missing => return Ok(None),
        Got::Broken(reason) => return Err(reason.clone()),
        Got::Indirect(props) if props.dict().is_some() => props,
        _ => return Ok(None),
    };
    let mut out = Props {
        configs: Vec::new(),
        ocgs: Vec::new(),
        groups: BTreeSet::new(),
        held: Vec::new(),
        broken: Vec::new(),
        ocgs_broken: Vec::new(),
    };
    let config = |out: &mut Props, found: Got<'_>, holder, path: String, default| {
        let place = place_of(&found, holder, path.clone());
        match found {
            Got::Broken(reason) => out.broken.push(format!("{path}: {reason}")),
            Got::Indirect(value) if value.dict().is_some() => out.configs.push(Config {
                value,
                place,
                default,
            }),
            _ => {}
        }
    };
    let own = held(doc, props.key(b"D"));
    config(&mut out, own, holder, format!("{prefix}D"), true);
    let configs = held(doc, props.key(b"Configs"));
    let configs_holder = configs.id().or(holder);
    let configs_prefix = match configs.id() {
        Some(_) => String::new(),
        None => format!("{prefix}Configs/"),
    };
    match (&configs, configs.object()) {
        (Got::Broken(reason), _) => out.broken.push(format!("/Configs: {reason}")),
        (Got::Indirect(list), Some(Object::Array(items))) => {
            for index in polled(cancel, 0..items.len()) {
                let path = format!("{configs_prefix}{index}");
                let item = held(doc, list.item(index));
                config(&mut out, item, configs_holder, path, false);
            }
        }
        _ => {}
    }
    let props = dict_of(props);
    let ocgs = got(doc, props.get(b"OCGs"));
    match (&ocgs, ocgs.object()) {
        (Got::Broken(reason), _) => out.broken.push(format!("/OCGs: {reason}")),
        (_, Some(Object::Array(items))) => {
            for (index, item) in polled(cancel, items.iter().enumerate()) {
                let Object::Ref(held) = item else {
                    continue;
                };
                let found = got(doc, Some(item));
                if let Got::Broken(reason) = &found {
                    out.ocgs_broken
                        .push(format!("/OCGs item {index}: {reason}"));
                } else if let Some(end) = found.id()
                    && out.groups.insert(end)
                {
                    out.ocgs.push(end);
                    out.held.push(*held);
                }
            }
        }
        _ => {}
    }
    Ok(Some(out))
}

/// Configurations and the unreadable parts; the latter give `unchecked` `File` of `rule`.
fn read(facts: &Facts<'_>, out: &mut Collector, rule: &'static str) -> Option<Props> {
    match props_until(facts.doc, &facts.cancel) {
        Ok(Some(props)) => {
            for reason in &props.broken {
                out.unchecked(rule, reason.clone(), Cause::File);
            }
            Some(props)
        }
        Ok(None) => None,
        Err(reason) => {
            out.unchecked(rule, reason, Cause::File);
            None
        }
    }
}

/// Key of a configuration name: its text (`ifpdf_info::text`), or its bytes if the text has
/// U+FFFD.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum NameKey {
    Text(String),
    Bytes(Vec<u8>),
}

pub(crate) fn name_key(bytes: &[u8]) -> NameKey {
    let text = ifpdf_info::text(bytes);
    if text.contains('\u{FFFD}') {
        NameKey::Bytes(bytes.to_vec())
    } else {
        NameKey::Text(text)
    }
}

/// `pdfx.oc.name`: every configuration has a string `/Name`, unlike that of any earlier one
/// (§6.24). An empty name is a name.
pub(crate) fn name(facts: &Facts<'_>, out: &mut Collector) {
    let Some(props) = read(facts, out, NAME) else {
        return;
    };
    let mut seen: BTreeMap<NameKey, usize> = BTreeMap::new();
    // By the place of the string: the first configuration with its text, and the text.
    let mut known: BTreeMap<At, (usize, String)> = BTreeMap::new();
    for (index, config) in facts.polled(props.configs.iter().enumerate()) {
        let found = config.held(facts.doc, b"Name");
        let (value, bytes) = match (&found, found.object()) {
            (Got::Broken(reason), _) => {
                out.unchecked(NAME, format!("/Name: {reason}"), Cause::File);
                continue;
            }
            (Got::Indirect(value), Some(Object::Str(bytes))) => (value, bytes),
            _ => {
                out.finding(
                    NAME,
                    Level::Error,
                    config.place.clone(),
                    "optional content configuration without a string /Name",
                );
                continue;
            }
        };
        let (first, text) = known.entry(at(value)).or_insert_with(|| {
            crate::tally::add("name", bytes.len());
            let first = *seen.entry(name_key(bytes)).or_insert(index);
            (first, named(ifpdf_info::text(bytes).as_bytes()))
        });
        if *first != index {
            out.finding(
                NAME,
                Level::Error,
                config.place.clone(),
                format!(
                    "/Name ({text}) repeats that of configuration {} (order: /D, then /Configs)",
                    *first + 1
                ),
            );
        }
    }
}

/// `pdfx.oc.order`: an explicit `/Order` is empty or refers to every OCG of
/// `/OCProperties /OCGs` (§6.24). References count at any depth, label strings are skipped,
/// comparison by the object at the chain's end (ISO 32000-2 §7.3.10). An item of either list that
/// cannot be read, a chain that loops included, lists the rule as unchecked: an `/OCGs` item for
/// every configuration, an `/Order` item for its own; there is then no finding.
pub(crate) fn order(facts: &Facts<'_>, out: &mut Collector) {
    let Some(props) = read(facts, out, ORDER) else {
        return;
    };
    if !props.ocgs_broken.is_empty() {
        for reason in &props.ocgs_broken {
            out.unchecked(ORDER, reason.clone(), Cause::File);
        }
        return;
    }
    let mut orders = Orders::new(facts.items);
    for config in facts.polled(&props.configs) {
        let found = config.held(facts.doc, b"Order");
        let order = match &found {
            Got::Missing => continue,
            Got::Broken(reason) => {
                out.unchecked(ORDER, format!("/Order: {reason}"), Cause::File);
                continue;
            }
            Got::Direct(_) => continue,
            Got::Indirect(order) => order,
        };
        if matches!(order.object(), Some(Object::Array(items)) if items.is_empty()) {
            continue;
        }
        let (count, first) = match orders.lack(facts.doc, &props, order, &facts.cancel) {
            Ok(lack) => lack,
            Err(Unknown::Item(reason)) => {
                out.unchecked(ORDER, reason, Cause::File);
                continue;
            }
            Err(Unknown::Past) => {
                out.unchecked(ORDER, PAST, Cause::File);
                return;
            }
        };
        if count > 0 {
            let shown: Vec<String> = first
                .iter()
                .map(|id| format!("{} {} R", id.num, id.r#gen))
                .collect();
            out.finding(
                ORDER,
                Level::Error,
                config.place.clone(),
                format!(
                    "/Order lacks {count} of {} OCGs of /OCGs (first: {})",
                    props.ocgs.len(),
                    shown.join(", ")
                ),
            );
        }
    }
}

/// `pdfx.oc.as`: no `/AS` in any configuration (§6.24); `null` is absent.
pub(crate) fn auto_state(facts: &Facts<'_>, out: &mut Collector) {
    let Some(props) = read(facts, out, AS) else {
        return;
    };
    for config in facts.polled(&props.configs) {
        match got(facts.doc, config.dict().get(b"AS")) {
            Got::Missing => {}
            Got::Broken(reason) => out.unchecked(AS, format!("/AS: {reason}"), Cause::File),
            _ => out.finding(
                AS,
                Level::Error,
                config.place.clone(),
                "/AS in an optional content configuration",
            ),
        }
    }
}
