//! Optional content configurations: 15930-7 §6.24. The configurations are `/D` and each element of
//! `/Configs` of the catalog's `/OCProperties`, read through `Document::get`; no `/OCProperties` —
//! no findings.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_model::{Dict, ObjId, Object};

use crate::facts::{Facts, Got, got};

const NAME: &str = "pdfx.oc.name";
const ORDER: &str = "pdfx.oc.order";
const AS: &str = "pdfx.oc.as";

/// How many missing references the `oc.order` text lists.
const FIRST: usize = 8;

/// A configuration dictionary and where it is.
struct Config {
    dict: Dict,
    place: Place,
}

/// `/OCProperties`: its configurations in order (`/D`, then `/Configs`), the groups of `/OCGs` in
/// order (the objects at the chain's end, ISO 32000-2 §7.3.10), and the reasons of unreadable
/// parts.
struct Props {
    configs: Vec<Config>,
    ocgs: Vec<ObjId>,
    broken: Vec<String>,
    /// `/OCGs` items that cannot be read, a chain that loops included: only `pdfx.oc.order` reads
    /// the items.
    ocgs_broken: Vec<String>,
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
fn props(facts: &Facts<'_>) -> Result<Option<Props>, String> {
    let found = got(facts.doc, facts.doc.catalog().get(b"OCProperties"));
    let (holder, prefix) = match found.id() {
        Some(id) => (Some(id), String::new()),
        None => (facts.doc.store().root(), "OCProperties/".to_string()),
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
        broken: Vec::new(),
        ocgs_broken: Vec::new(),
    };
    let config = |out: &mut Props, found: Got, path: String| match (&found, found.dict()) {
        (Got::Broken(reason), _) => out.broken.push(format!("{path}: {reason}")),
        (_, Some(dict)) => out.configs.push(Config {
            dict: dict.clone(),
            place: place_of(&found, holder, path),
        }),
        _ => {}
    };
    config(
        &mut out,
        got(facts.doc, props.get(b"D")),
        format!("{prefix}D"),
    );
    let configs = got(facts.doc, props.get(b"Configs"));
    let configs_holder = configs.id().or(holder);
    let configs_prefix = match configs.id() {
        Some(_) => String::new(),
        None => format!("{prefix}Configs/"),
    };
    match (&configs, configs.object()) {
        (Got::Broken(reason), _) => out.broken.push(format!("/Configs: {reason}")),
        (_, Some(Object::Array(items))) => {
            for (index, item) in items.iter().enumerate() {
                let found = got(facts.doc, Some(item));
                let path = format!("{configs_prefix}{index}");
                match (&found, found.dict()) {
                    (Got::Broken(reason), _) => out.broken.push(format!("{path}: {reason}")),
                    (_, Some(dict)) => out.configs.push(Config {
                        dict: dict.clone(),
                        place: place_of(&found, configs_holder, path),
                    }),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let ocgs = got(facts.doc, props.get(b"OCGs"));
    match (&ocgs, ocgs.object()) {
        (Got::Broken(reason), _) => out.broken.push(format!("/OCGs: {reason}")),
        (_, Some(Object::Array(items))) => {
            let mut seen = BTreeSet::new();
            for (index, item) in items.iter().enumerate() {
                if !matches!(item, Object::Ref(_)) {
                    continue;
                }
                let found = got(facts.doc, Some(item));
                if let Got::Broken(reason) = &found {
                    out.ocgs_broken
                        .push(format!("/OCGs item {index}: {reason}"));
                } else if let Some(end) = found.id()
                    && seen.insert(end)
                {
                    out.ocgs.push(end);
                }
            }
        }
        _ => {}
    }
    Ok(Some(out))
}

/// Configurations and the unreadable parts; the latter give `unchecked` `File` of `rule`.
fn read(facts: &Facts<'_>, out: &mut Collector, rule: &'static str) -> Option<Props> {
    match props(facts) {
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
enum NameKey {
    Text(String),
    Bytes(Vec<u8>),
}

/// `pdfx.oc.name`: every configuration has a string `/Name`, unlike that of any earlier one
/// (§6.24). An empty name is a name.
pub(crate) fn name(facts: &Facts<'_>, out: &mut Collector) {
    let Some(props) = read(facts, out, NAME) else {
        return;
    };
    let mut seen: BTreeMap<NameKey, usize> = BTreeMap::new();
    for (index, config) in props.configs.iter().enumerate() {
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
        let key = if text.contains('\u{FFFD}') {
            NameKey::Bytes(bytes.clone())
        } else {
            NameKey::Text(text.clone())
        };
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
    'configs: for config in &props.configs {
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
        // The objects at the items' chain ends, and the arrays entered, by that end.
        let mut refs = BTreeSet::new();
        let mut arrays = BTreeSet::new();
        let mut items_seen = BTreeSet::new();
        let mut work: Vec<Object> = found.object().cloned().into_iter().collect();
        while let Some(object) = work.pop() {
            match object {
                Object::Array(items) => work.extend(items),
                Object::Ref(id) => {
                    if !items_seen.insert(id) {
                        continue;
                    }
                    let item = got(facts.doc, Some(&Object::Ref(id)));
                    if let Got::Broken(reason) = &item {
                        out.unchecked(ORDER, format!("/Order item: {reason}"), Cause::File);
                        continue 'configs;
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
        let missing: Vec<ObjId> = props
            .ocgs
            .iter()
            .copied()
            .filter(|id| !refs.contains(id))
            .collect();
        if !missing.is_empty() {
            let shown: Vec<String> = missing
                .iter()
                .take(FIRST)
                .map(|id| format!("{} {} R", id.num, id.r#gen))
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
    for config in &props.configs {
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
