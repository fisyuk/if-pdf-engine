//! Optional content configurations: 15930-7 §6.24. The configurations are `/D` and each element of
//! `/Configs` of the catalog's `/OCProperties`, read through `Document::get`; no `/OCProperties` —
//! no findings.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_host::Cancel;
use ifpdf_model::{Dict, Document, ObjId, Object};

use crate::facts::{Beat, Facts, Got, got, polled};

pub(crate) const NAME: &str = "pdfx.oc.name";
pub(crate) const ORDER: &str = "pdfx.oc.order";
const AS: &str = "pdfx.oc.as";

/// How many missing references the `oc.order` text lists.
const FIRST: usize = 8;

/// A configuration dictionary and where it is.
pub(crate) struct Config {
    pub(crate) dict: Dict,
    pub(crate) place: Place,
    /// `/D`, the default configuration.
    pub(crate) default: bool,
}

/// `/OCProperties`: its configurations in order (`/D`, then `/Configs`), the groups of `/OCGs` in
/// order (the objects at the chain's end, ISO 32000-2 §7.3.10), and the reasons of unreadable
/// parts.
pub(crate) struct Props {
    pub(crate) configs: Vec<Config>,
    ocgs: Vec<ObjId>,
    /// The reference `/OCGs` holds to each group of `ocgs`.
    held: Vec<ObjId>,
    pub(crate) broken: Vec<String>,
    /// `/OCGs` items that cannot be read, a chain that loops included: only `pdfx.oc.order` reads
    /// the items.
    pub(crate) ocgs_broken: Vec<String>,
}

impl Props {
    /// The groups of `/OCGs` an `/Order` does not reach, in the order of `/OCGs`, each with the
    /// reference `/OCGs` holds; an `/Order` item that cannot be read is the error.
    pub(crate) fn missing(
        &self,
        doc: &Document,
        order: &Got,
    ) -> Result<Vec<(ObjId, ObjId)>, String> {
        self.missing_until(doc, order, &Cancel::new())
    }

    /// [`Props::missing`] until the flag is set: then none is missing.
    fn missing_until(
        &self,
        doc: &Document,
        order: &Got,
        cancel: &Cancel,
    ) -> Result<Vec<(ObjId, ObjId)>, String> {
        // The objects at the items' chain ends, and the arrays entered, by that end.
        let mut refs = BTreeSet::new();
        let mut arrays = BTreeSet::new();
        let mut items_seen = BTreeSet::new();
        let mut work: Vec<Object> = order.object().cloned().into_iter().collect();
        let mut beat = Beat::new(cancel);
        while let Some(object) = work.pop() {
            if beat.stop() {
                return Ok(Vec::new());
            }
            match object {
                Object::Array(items) => work.extend(items),
                Object::Ref(id) => {
                    if !items_seen.insert(id) {
                        continue;
                    }
                    let item = got(doc, Some(&Object::Ref(id)));
                    if let Got::Broken(reason) = &item {
                        return Err(format!("/Order item: {reason}"));
                    }
                    let Some(end) = item.id() else {
                        continue;
                    };
                    refs.insert(end);
                    if arrays.insert(end)
                        && let Some(Object::Array(items)) = item.object()
                    {
                        work.extend(items.iter().cloned());
                    }
                }
                _ => {}
            }
        }
        let groups = polled(
            cancel,
            self.ocgs.iter().copied().zip(self.held.iter().copied()),
        );
        Ok(groups.filter(|(end, _)| !refs.contains(end)).collect())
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
    let found = got(doc, doc.catalog().get(b"OCProperties"));
    let (holder, prefix) = match found.id() {
        Some(id) => (Some(id), String::new()),
        None => (doc.store().root(), "OCProperties/".to_string()),
    };
    let props = match (&found, found.dict()) {
        (Got::Missing, _) => return Ok(None),
        (Got::Broken(reason), _) => return Err(reason.clone()),
        (_, Some(props)) => props,
        _ => return Ok(None),
    };
    let mut out = Props {
        configs: Vec::new(),
        ocgs: Vec::new(),
        held: Vec::new(),
        broken: Vec::new(),
        ocgs_broken: Vec::new(),
    };
    let config = |out: &mut Props, found: Got, path: String| match (&found, found.dict()) {
        (Got::Broken(reason), _) => out.broken.push(format!("{path}: {reason}")),
        (_, Some(dict)) => out.configs.push(Config {
            dict: dict.clone(),
            place: place_of(&found, holder, path),
            default: true,
        }),
        _ => {}
    };
    config(&mut out, got(doc, props.get(b"D")), format!("{prefix}D"));
    let configs = got(doc, props.get(b"Configs"));
    let configs_holder = configs.id().or(holder);
    let configs_prefix = match configs.id() {
        Some(_) => String::new(),
        None => format!("{prefix}Configs/"),
    };
    match (&configs, configs.object()) {
        (Got::Broken(reason), _) => out.broken.push(format!("/Configs: {reason}")),
        (_, Some(Object::Array(items))) => {
            for (index, item) in polled(cancel, items.iter().enumerate()) {
                let found = got(doc, Some(item));
                let path = format!("{configs_prefix}{index}");
                match (&found, found.dict()) {
                    (Got::Broken(reason), _) => out.broken.push(format!("{path}: {reason}")),
                    (_, Some(dict)) => out.configs.push(Config {
                        dict: dict.clone(),
                        place: place_of(&found, configs_holder, path),
                        default: false,
                    }),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let ocgs = got(doc, props.get(b"OCGs"));
    match (&ocgs, ocgs.object()) {
        (Got::Broken(reason), _) => out.broken.push(format!("/OCGs: {reason}")),
        (_, Some(Object::Array(items))) => {
            let mut seen = BTreeSet::new();
            for (index, item) in polled(cancel, items.iter().enumerate()) {
                let Object::Ref(held) = item else {
                    continue;
                };
                let found = got(doc, Some(item));
                if let Got::Broken(reason) = &found {
                    out.ocgs_broken
                        .push(format!("/OCGs item {index}: {reason}"));
                } else if let Some(end) = found.id()
                    && seen.insert(end)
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
    for (index, config) in facts.polled(props.configs.iter().enumerate()) {
        let found = got(facts.doc, config.dict.get(b"Name"));
        let bytes = match (&found, found.object()) {
            (Got::Broken(reason), _) => {
                out.unchecked(NAME, format!("/Name: {reason}"), Cause::File);
                continue;
            }
            (_, Some(Object::Str(bytes))) => bytes,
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
        let text = ifpdf_info::text(bytes);
        let key = name_key(bytes);
        if let Some(first) = seen.get(&key) {
            out.finding(
                NAME,
                Level::Error,
                config.place.clone(),
                format!(
                    "/Name ({text}) repeats that of configuration {} (order: /D, then /Configs)",
                    first + 1
                ),
            );
        } else {
            seen.insert(key, index);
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
    for config in facts.polled(&props.configs) {
        let found = got(facts.doc, config.dict.get(b"Order"));
        match (&found, found.object()) {
            (Got::Missing, _) => continue,
            (Got::Broken(reason), _) => {
                out.unchecked(ORDER, format!("/Order: {reason}"), Cause::File);
                continue;
            }
            (_, Some(Object::Array(items))) if items.is_empty() => continue,
            _ => {}
        }
        let missing = match props.missing_until(facts.doc, &found, &facts.cancel) {
            Ok(missing) => missing,
            Err(reason) => {
                out.unchecked(ORDER, reason, Cause::File);
                continue;
            }
        };
        if !missing.is_empty() {
            let shown: Vec<String> = missing
                .iter()
                .take(FIRST)
                .map(|(id, _)| format!("{} {} R", id.num, id.r#gen))
                .collect();
            out.finding(
                ORDER,
                Level::Error,
                config.place.clone(),
                format!(
                    "/Order lacks {} of {} OCGs of /OCGs (first: {})",
                    missing.len(),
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
        match got(facts.doc, config.dict.get(b"AS")) {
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
