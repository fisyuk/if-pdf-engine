//! The P1 dictionary rules over what is reachable from the catalog and the trailer: filters
//! (6.1.7.2; part 1 — 6.1.10), UTF-8 names (6.1.8), `/Perms` (6.1.12), boxes (6.1.13-11), output
//! intent (6.2.3; part 1 — 6.2.2), annotations (6.3; part 1 — 6.5), forms and signature (6.4; part
//! 1 — 6.6, 6.9), actions (6.5; part 1 — 6.6; T21, T23), layers (6.9; part 1 — 6.1.13-1),
//! `AlternatePresentations` (6.10), `Requirements` (6.11).
//!
//! Values are read through [`Ctx::read`], [`Ctx::value`] and [`Ctx::numbers`]: a reference is
//! dereferenced, the object behind a reference is not copied. The full traversal of a value behind
//! a reference (an array shared by many owners) is paid for from the common budget —
//! [`Ctx::charge`].
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Cause, Place};
use ifpdf_cos::{Body, Dict, ErrorKind, ObjId, Object};
use ifpdf_host::Cancel;
use ifpdf_model::{Chain, Document};

/// The conditions of the graphics rules the conversion asks too.
pub(crate) use super::graphics::{NOT_COMPONENT, blend_ok, blend_taken, tails, transfer_required};
use super::{Ctx, Found, Got, Intent, Spec, at, at_key};
use crate::chain;

/// The step ceiling of the tree traversals (fields, bookmarks, actions).
const STEPS: usize = 1_000_000;

/// The limit of the length of a name and a string in a finding text, in bytes.
const TEXT: usize = 256;

/// `bytes` of a name or a string for a finding, cut at [`TEXT`].
pub(crate) fn text(bytes: &[u8]) -> String {
    let cut = bytes.get(..TEXT).unwrap_or(bytes);
    let mut text = String::from_utf8_lossy(cut).into_owned();
    if cut.len() < bytes.len() {
        text.push('…');
    }
    text
}

fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// Actions to check: the value and the owner.
type Actions = Vec<(Object, Site)>;

/// The dictionary a finding names a key of: an object, or a direct annotation by the object that holds
/// its `/Annots` array and its place there. Neither — a direct dictionary elsewhere.
#[derive(Clone, Copy)]
struct Site {
    object: Option<ObjId>,
    /// Whether the array stands in the page, the index in it.
    entry: Option<(bool, usize)>,
}

impl Site {
    fn object(object: Option<ObjId>) -> Self {
        Self {
            object,
            entry: None,
        }
    }

    /// The place of the key `key`: `Annots[2]/AP` in the page, `[2]/AP` in an array object.
    fn key(self, key: &str) -> Place {
        match self.entry {
            None => at_key(self.object, key),
            Some((true, index)) => at_key(self.object, &format!("Annots[{index}]/{key}")),
            Some((false, index)) => at_key(self.object, &format!("[{index}]/{key}")),
        }
    }
}

pub(super) fn run(cx: &mut Ctx<'_>) {
    let catalog = cx.doc.catalog().clone();
    let root = cx
        .doc
        .store()
        .file()
        .and_then(|file| file.trailer().get(b"Root"))
        .and_then(|root| cx.end_of(root));
    let mut actions: Actions = Vec::new();
    catalog_rules(cx, &catalog, root, &mut actions);
    let output = intents(cx, &catalog);
    let signatures = forms(cx, &catalog, &mut actions);
    if cx.number > 1
        && let Some(perms) = catalog.get(b"Perms")
    {
        permissions(cx, perms, root, &signatures);
    }
    pages(cx, output, &mut actions);
    outlines(cx, &catalog, &mut actions);
    run_actions(cx, actions);
    reachable(cx);
}

/// The catalog: `/AA`, `/NeedsRendering`, `/Requirements`, `/AlternatePresentations`,
/// `/OCProperties`, `/Perms`, `/OpenAction`.
fn catalog_rules(cx: &mut Ctx<'_>, catalog: &Dict, root: Option<ObjId>, actions: &mut Actions) {
    let one = cx.number == 1;
    if let Some(aa) = given(cx.doc, catalog, b"AA") {
        cx.fail(
            if one { "6.6.2-3" } else { "6.5.2-1" },
            at_key(root, "AA"),
            "/AA in the catalog",
        );
        additional(cx, aa, Site::object(root), actions);
    }
    if let Some(open) = catalog.get(b"OpenAction") {
        actions.push((open.clone(), Site::object(root)));
    }
    if one {
        if given(cx.doc, catalog, b"OCProperties").is_some() {
            cx.fail(
                "6.1.13-1",
                at_key(root, "OCProperties"),
                "/OCProperties in the catalog",
            );
        }
        return;
    }
    if given(cx.doc, catalog, b"NeedsRendering").is_some() {
        cx.fail(
            "6.4.2-2",
            at_key(root, "NeedsRendering"),
            "/NeedsRendering in the catalog",
        );
    }
    if given(cx.doc, catalog, b"Requirements").is_some() {
        cx.fail(
            "6.11-1",
            at_key(root, "Requirements"),
            "/Requirements in the catalog",
        );
    }
    if let Some(names) = catalog.get(b"Names")
        && let Some(names) = cx.read(names, &["6.10-1"])
        && names
            .any_dict()
            .is_some_and(|dict| given(cx.doc, dict, b"AlternatePresentations").is_some())
    {
        cx.fail(
            "6.10-1",
            at_key(root, "AlternatePresentations"),
            "/AlternatePresentations in /Names",
        );
    }
    if let Some(ocp) = catalog.get(b"OCProperties") {
        layers(cx, ocp);
    }
}

/// The values of an `/AA` dictionary are actions. A broken dictionary — the action rules are
/// 'unchecked'.
fn additional(cx: &mut Ctx<'_>, aa: &Object, owner: Site, actions: &mut Actions) {
    let rules = action_rules(cx.number == 1);
    let Some(got) = cx.read(aa, &rules) else {
        return;
    };
    let Some(dict) = got.dict() else {
        return;
    };
    if !cx.charge(&got, &rules, "/AA") {
        return;
    }
    for (_, value) in dict.iter() {
        actions.push((value.clone(), owner));
    }
}

/// Layers of parts 2/3: a `/Name` in each configuration, without repeats; `/Order` contains all
/// OCGs; no `/AS`. A configuration with one ObjId is read once, the result of the comparison with
/// `/Order` by reference is remembered by the ObjId of the array; all steps come from the common
/// budget, when it ran out — 6.9-x 'unchecked'.
fn layers(cx: &mut Ctx<'_>, ocp: &Object) {
    const RULES: [&str; 4] = ["6.9-1", "6.9-2", "6.9-3", "6.9-4"];
    let Some(ocp) = cx.read(ocp, &RULES) else {
        return;
    };
    let Some(ocp) = ocp.dict() else {
        return;
    };
    // The OCGs of the file — once per call. An `/OCGs` reference to a missing object or to `null`
    // is not an OCG (ISO 32000-1, 7.3.10): it is not expected in `/Order`.
    let mut ocgs: Groups = BTreeMap::new();
    let list = cx.value(ocp, b"OCGs", &RULES);
    for item in list.as_ref().and_then(Got::array).unwrap_or_default() {
        if !cx.spend(1) {
            cx.exhausted(&RULES, "/OCGs");
            return;
        }
        if let Some(id) = cx.end_of(item)
            && !is_null(cx, id)
        {
            ocgs.insert(id, ocg_name(cx, id));
        }
    }
    let configs_list = cx.value(ocp, b"Configs", &RULES);
    let mut entries: Vec<&Object> = ocp.get(b"D").into_iter().collect();
    if let Some(items) = configs_list.as_ref().and_then(Got::array) {
        entries.extend(items);
    }
    // The configuration dictionaries — one per ObjId; an occurrence is the dictionary number and
    // 'whether the first'.
    let mut slots: BTreeMap<ObjId, Option<usize>> = BTreeMap::new();
    let mut dicts: Vec<Got<'_>> = Vec::new();
    let mut configs: Vec<(Option<ObjId>, usize, bool)> = Vec::new();
    for entry in entries {
        if !cx.spend(1) {
            cx.exhausted(&RULES, "layer configurations");
            return;
        }
        let id = cx.end_of(entry);
        let (slot, first) = match id.and_then(|id| slots.get(&id).copied()) {
            Some(slot) => (slot, false),
            None => {
                let slot = cx
                    .read(entry, &RULES)
                    .filter(|got| got.dict().is_some())
                    .map(|got| {
                        dicts.push(got);
                        dicts.len() - 1
                    });
                if let Some(id) = id {
                    slots.insert(id, slot);
                }
                (slot, true)
            }
        };
        if let Some(slot) = slot {
            configs.push((id, slot, first));
        }
    }
    // The `/Name` is dereferenced, once per dictionary; the names — over all occurrences (a repeat
    // of one configuration is a repeat of the name), the string comparison — once per dictionary.
    let mut names: Vec<Option<Got<'_>>> = Vec::with_capacity(dicts.len());
    for got in &dicts {
        let name = match got.dict() {
            Some(dict) => cx
                .value(dict, b"Name", &RULES)
                .filter(|name| name.string().is_some()),
            None => None,
        };
        if let Some(name) = &name
            && !cx.charge(name, &RULES, "layer configuration names")
        {
            return;
        }
        names.push(name);
    }
    let mut uses = vec![0usize; dicts.len()];
    for (_, slot, _) in &configs {
        if let Some(count) = uses.get_mut(*slot) {
            *count += 1;
        }
    }
    let name_of = |slot: usize| -> Option<&[u8]> {
        names
            .get(slot)
            .and_then(Option::as_ref)
            .and_then(Got::string)
    };
    let mut counts: BTreeMap<&[u8], usize> = BTreeMap::new();
    for (slot, count) in uses.iter().enumerate() {
        if let Some(name) = name_of(slot) {
            *counts.entry(name).or_default() += count;
        }
    }
    let repeated: Vec<bool> = (0..dicts.len())
        .map(|slot| {
            name_of(slot).is_some_and(|name| counts.get(name).is_some_and(|count| *count > 1))
        })
        .collect();
    // The result of comparing `/OCGs` with `/Order` by what it holds ([`order_key`]): the text of the 6.9-3 finding or
    // none.
    let mut orders: BTreeMap<Vec<ObjId>, Option<String>> = BTreeMap::new();
    // The budget ran out on `/Order`: 6.9-3 is already 'unchecked', the `/Order` comparison of the
    // other configurations is skipped, while 6.9-1, -2, -4 spend no budget and run to the end.
    let mut order_out = false;
    for (id, slot, first) in &configs {
        let Some(config) = dicts.get(*slot).and_then(Got::dict) else {
            continue;
        };
        match name_of(*slot) {
            Some(name) if !name.is_empty() => {
                if repeated.get(*slot) == Some(&true) {
                    cx.fail(
                        "6.9-2",
                        at_key(*id, "Name"),
                        format!("repeated name '{}'", text(name)),
                    );
                }
            }
            _ => cx.fail(
                "6.9-1",
                at_key(*id, "Name"),
                "layer configuration has no /Name",
            ),
        }
        if !first {
            continue;
        }
        if config
            .get(b"AS")
            .is_some_and(|value| !no_value(cx.doc, value))
        {
            cx.fail("6.9-4", at_key(*id, "AS"), "/AS in the layer configuration");
        }
        if order_out {
            continue;
        }
        let Some(order) = config.get(b"Order") else {
            continue;
        };
        let end = |object: &Object| {
            crate::tally::add("orders", 1);
            cx.end_of(object)
        };
        let key = order_key(order, end, &cx.cancel);
        let known = key.as_ref().and_then(|key| orders.get(key).cloned());
        let gap = match known {
            Some(gap) => {
                let held = key.as_ref().map_or(0, Vec::len);
                if !cx.spend(u64::try_from(held).unwrap_or(u64::MAX)) {
                    cx.exhausted(&["6.9-3"], "/Order");
                    order_out = true;
                    continue;
                }
                gap
            }
            None => {
                let Some(gap) = order_gap(cx, order, &ocgs) else {
                    order_out = true;
                    continue;
                };
                if let Some(key) = key {
                    orders.insert(key, gap.clone());
                }
                gap
            }
        };
        if let Some(gap) = gap {
            cx.fail("6.9-3", at_key(*id, "Order"), gap);
        }
    }
}

/// What decides the groups an `/Order` holds: the ends of the references it is or has in its direct
/// part, in their order. None if anything but arrays and labels stands there, or a reference without an
/// `end`, or the flag is set: such an `/Order` is walked each time.
pub(crate) fn order_key(
    order: &Object,
    mut end: impl FnMut(&Object) -> Option<ObjId>,
    cancel: &Cancel,
) -> Option<Vec<ObjId>> {
    let mut key = Vec::new();
    let mut open = vec![order];
    while let Some(item) = open.pop() {
        if cancel.is_cancelled() {
            return None;
        }
        match item {
            Object::Ref(_) => key.push(end(item)?),
            Object::Array(items) => open.extend(items.iter().rev()),
            Object::Str(_) => {}
            _ => return None,
        }
    }
    Some(key)
}

/// The OCGs of `/OCGs` and their names ([`ocg_name`]).
type Groups = BTreeMap<ObjId, Option<Vec<u8>>>;

/// The comparison of `/OCGs` with `/Order`: the text of the 6.9-3 finding if `/Order` does not hold
/// all OCGs. The cost of the comparison — the number of OCGs and of `/Order` members — comes from
/// the common budget; when it ran out — `None` and 6.9-3 'unchecked'.
fn order_gap(cx: &mut Ctx<'_>, order: &Object, ocgs: &Groups) -> Option<Option<String>> {
    let listed = order_members(cx, order)?;
    crate::tally::add("orders", ocgs.len() + listed.len());
    if !cx.spend((ocgs.len() + listed.len()) as u64) {
        cx.exhausted(&["6.9-3"], "/Order");
        return None;
    }
    let missing: Vec<&Option<Vec<u8>>> = ocgs
        .iter()
        .filter(|(ocg, _)| !listed.contains(ocg))
        .map(|(_, name)| name)
        .collect();
    if missing.is_empty() {
        return Some(None);
    }
    // For parsing: how many skipped OCGs of `/Order` have the same name and how many are not OCG
    // dictionaries.
    let names: BTreeSet<Vec<u8>> = listed
        .iter()
        .filter_map(|member| match ocgs.get(member) {
            Some(name) => name.clone(),
            None => ocg_name(cx, *member),
        })
        .collect();
    let same = missing
        .iter()
        .filter(|name| name.as_ref().is_some_and(|name| names.contains(name)))
        .count();
    let alien = missing.iter().filter(|name| name.is_none()).count();
    // The reading of ISO 19005-2, 6.9: 'all OCGs' — by objects; veraPDF compares by `/Name` and does
    // not count a skipped same-name OCG as a violation (docs/guide/codes.md, `pdfa`).
    Some(Some(format!(
        "{} OCG not in /Order: with the same name as an OCG from /Order {same}, not OCG with /Name {alien}",
        missing.len()
    )))
}

/// `value` is null or a reference that leads to null or to no object: the entry is as good as absent (ISO
/// 32000-1, 7.3.7, 7.3.10). A chain that loops or cannot be read is none of these.
pub(crate) fn no_value(doc: &Document, value: &Object) -> bool {
    match value {
        Object::Null => true,
        Object::Ref(id) => match (doc.follow(*id), chain::get(doc, *id)) {
            (Ok(Chain::End(_)), Ok(end)) => {
                end.is_none_or(|(_, end)| matches!(end.body, Body::Object(Object::Null)))
            }
            _ => false,
        },
        _ => false,
    }
}

/// The value of `key` in `dict` as it is written, unless [`no_value`]: the test of every rule on the
/// presence of a key.
pub(crate) fn given<'d>(doc: &Document, dict: &'d Dict, key: &[u8]) -> Option<&'d Object> {
    dict.get(key).filter(|value| !no_value(doc, value))
}

/// Object `id` is not in the file, or it is `null`. A broken object is not `null`.
fn is_null(cx: &Ctx<'_>, id: ObjId) -> bool {
    match cx.doc.get(id) {
        Ok(None) => true,
        Ok(Some(parsed)) => matches!(&parsed.body, Body::Object(Object::Null)),
        Err(_) => false,
    }
}

/// The `/Name` of an OCG dictionary; not a `/Type /OCG` dictionary with a string `/Name` — `None`.
fn ocg_name(cx: &Ctx<'_>, id: ObjId) -> Option<Vec<u8>> {
    let Ok(Some(parsed)) = cx.doc.get(id) else {
        return None;
    };
    let Body::Object(Object::Dict(dict)) = &parsed.body else {
        return None;
    };
    let end = |key: &[u8]| crate::chain::read(cx.doc, dict.get(key)?);
    if end(b"Type")?.name() != Some(b"OCG") {
        return None;
    }
    let name = end(b"Name")?;
    let name = name.string()?;
    Some(name.get(..TEXT).unwrap_or(name).to_vec())
}

/// The OCG references in `/Order` (nested arrays); the budget ran out — `None` and 6.9-3
/// 'unchecked'.
fn order_members(cx: &mut Ctx<'_>, order: &Object) -> Option<BTreeSet<ObjId>> {
    let mut members = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut stack = vec![order.clone()];
    while let Some(item) = stack.pop() {
        crate::tally::add("orders", 1);
        if !cx.spend(1) {
            cx.exhausted(&["6.9-3"], "/Order");
            return None;
        }
        match item {
            Object::Array(items) => stack.extend(items),
            Object::Ref(id) => {
                if !seen.insert(id) {
                    continue;
                }
                match cx.reach(id, &["6.9-3"]) {
                    Some((end, parsed)) => match &parsed.body {
                        Body::Object(Object::Array(items)) => {
                            if end == id || seen.insert(end) {
                                stack.extend(items.iter().cloned());
                            }
                        }
                        _ => {
                            members.insert(end);
                        }
                    },
                    // Not an OCG either: none of `/OCGs` is absent.
                    None => {
                        members.insert(id);
                    }
                }
            }
            _ => {}
        }
    }
    Some(members)
}

/// `/Perms`: only `UR3` and `DocMDP` (6.1.12-1); with `DocMDP` the signature references have no
/// `Digest*` (6.1.12-2): the signatures of `/Perms` and of the signature fields.
fn permissions(cx: &mut Ctx<'_>, perms: &Object, root: Option<ObjId>, fields: &Signatures) {
    let Some(perms) = cx.read(perms, &["6.1.12-1", "6.1.12-2"]) else {
        return;
    };
    let Some(perms) = perms.dict() else {
        return;
    };
    for (key, value) in perms.iter() {
        let known = [&b"UR3"[..], b"DocMDP"].contains(&key.as_bytes());
        if !known && !no_value(cx.doc, value) {
            cx.fail(
                "6.1.12-1",
                at_key(root, &text(key.as_bytes())),
                "key /Perms outside UR3, DocMDP",
            );
        }
    }
    let Some(docmdp) = perms.get(b"DocMDP") else {
        return;
    };
    let mut extra: Signatures = Vec::new();
    for signature in [Some(docmdp), perms.get(b"UR3")].into_iter().flatten() {
        let owner = cx.end_of(signature);
        if owner.is_some() && fields.iter().chain(&extra).any(|(id, _)| *id == owner) {
            continue;
        }
        if let Some(got) = cx.read(signature, &["6.1.12-2"])
            && let Some(dict) = got.dict()
        {
            extra.push((owner, dict.clone()));
        }
    }
    for (owner, signature) in fields.iter().chain(&extra) {
        let Some(references) = cx.value(signature, b"Reference", &["6.1.12-2"]) else {
            continue;
        };
        let Some(items) = references.array() else {
            continue;
        };
        if !cx.charge(&references, &["6.1.12-2"], "/Reference of the signature") {
            return;
        }
        for reference in items {
            let Some(reference) = cx.read(reference, &["6.1.12-2"]) else {
                continue;
            };
            let Some(reference) = reference.dict() else {
                continue;
            };
            for key in [&b"DigestLocation"[..], b"DigestMethod", b"DigestValue"] {
                if given(cx.doc, reference, key).is_some() {
                    cx.fail(
                        "6.1.12-2",
                        at_key(*owner, &text(key)),
                        "Digest* in the signature reference with DocMDP",
                    );
                }
            }
        }
    }
}

/// Output intents: the GTS_PDFA1 profile (class, space, version), one indirect profile stream for
/// all intents, no `DestOutputProfileRef` in GTS_PDFX. The result — the space of the GTS_PDFA1
/// profile (for part 1, 6.5.3-3); the intent for the colour rules (T62) — in `cx.intent`.
pub(super) fn intents(cx: &mut Ctx<'_>, catalog: &Dict) -> Option<[u8; 4]> {
    let mut unreadable = None;
    let output = intents_of(cx, catalog, &mut unreadable);
    cx.intent = Some(match (output, unreadable) {
        (Some(space), _) => Intent::Model(space),
        (None, Some((reason, cause))) => Intent::Unreadable(reason, cause),
        (None, None) => Intent::Absent,
    });
    output
}

/// [`intents`]; `unreadable` — a GTS_PDFA1 profile whose space is not read.
fn intents_of(
    cx: &mut Ctx<'_>,
    catalog: &Dict,
    unreadable: &mut Option<(String, Cause)>,
) -> Option<[u8; 4]> {
    let one = cx.number == 1;
    let (header_rule, same_rule) = if one {
        ("6.2.2-1", "6.2.2-2")
    } else {
        ("6.2.3-1", "6.2.3-2")
    };
    let rules = [header_rule, same_rule, "6.2.3-3"];
    let list = cx.value(catalog, b"OutputIntents", &rules)?;
    let items = list.array()?;
    // The decompression budget is the common budget of the check (`Ctx::work`); the header — once
    // per profile ObjId.
    let mut headers: BTreeSet<Option<ObjId>> = BTreeSet::new();
    let mut profiles = BTreeSet::new();
    // Profiles whose `/N` is judged (part 1, T130): once each.
    let mut channels = BTreeSet::new();
    let mut output = None;
    for item in items {
        if !cx.spend(1) {
            cx.exhausted(&rules, "output intents");
            unreadable.get_or_insert((
                "output intents: over the step cap".to_owned(),
                Cause::Engine,
            ));
            return output;
        }
        let Some((owner, intent)) = cx.open(item, &rules) else {
            continue;
        };
        let Some(intent) = intent.dict() else {
            continue;
        };
        let subtype = cx.value(intent, b"S", &rules);
        let subtype = subtype.as_ref().and_then(Got::name);
        if !one
            && subtype == Some(b"GTS_PDFX")
            && given(cx.doc, intent, b"DestOutputProfileRef").is_some()
        {
            cx.fail(
                "6.2.3-3",
                at_key(owner, "DestOutputProfileRef"),
                "DestOutputProfileRef in GTS_PDFX",
            );
        }
        let Some(profile) = intent.get(b"DestOutputProfile") else {
            continue;
        };
        let key = cx.end_of(profile);
        profiles.insert(key);
        if subtype != Some(b"GTS_PDFA1") {
            // Part 1: `/N` of every intent profile (T130).
            if one && channels.insert(key) {
                let stream = cx
                    .read(profile, &["6.2.3.2-2"])
                    .is_some_and(|got| got.stream().is_some());
                if stream && let Some(header) = icc_header(cx, profile, "6.2.3.2-2") {
                    intent_channels(cx, profile, &header);
                }
            }
            continue;
        }
        if key.is_some() && !headers.insert(key) {
            continue;
        }
        let Some(header) = icc_header(cx, profile, header_rule) else {
            unreadable.get_or_insert((
                "PDF/A OutputIntent profile cannot be read".to_owned(),
                Cause::File,
            ));
            continue;
        };
        let class = header.get(12..16).unwrap_or_default();
        let space = header.get(16..20).unwrap_or_default();
        let major = header.get(8).copied().unwrap_or(0);
        let limit = if one { 3 } else { 5 };
        if !matches!(class, b"prtr" | b"mntr")
            || !matches!(space, b"RGB " | b"CMYK" | b"GRAY")
            || major >= limit
        {
            cx.fail(
                header_rule,
                at_key(key, "DestOutputProfile"),
                format!(
                    "output intent profile: class '{}', colour space '{}', version {major}",
                    text(class),
                    text(space)
                ),
            );
        }
        if one && channels.insert(key) {
            intent_channels(cx, profile, &header);
        }
        if output.is_none() {
            match <[u8; 4]>::try_from(space) {
                Ok(space) => output = Some(space),
                Err(_) => {
                    unreadable.get_or_insert((
                        "PDF/A OutputIntent profile shorter than 20 bytes".to_owned(),
                        Cause::File,
                    ));
                }
            }
        }
    }
    if profiles.len() > 1 {
        cx.fail(
            same_rule,
            at_key(None, "OutputIntents"),
            "the output intents have different profile streams",
        );
    }
    output
}

/// Part 1: `/N` of an intent's profile stream against the channels of its header
/// (6.2.3.2-2; T130). `DestOutputProfile` is an ICC profile stream (ISO 32000-1, 14.11.5,
/// Table 365), whose `/N` shall match the profile (8.6.5.5, Table 66); judged for every
/// intent, whatever its `/S`.
fn intent_channels(cx: &mut Ctx<'_>, profile: &Object, header: &[u8]) {
    const RULE: &str = "6.2.3.2-2";
    let Some((id, got)) = cx.open(profile, &[RULE]) else {
        return;
    };
    let Some(stream) = got.stream() else {
        return;
    };
    let n = cx.value(&stream.dict, b"N", &[RULE]).and_then(|n| n.int());
    let channels = header.get(16..20).and_then(super::color::channels);
    if n.is_none() || n != channels {
        cx.fail(
            RULE,
            at_key(id, "N"),
            format!(
                "/N {} of the output intent profile, {} channels in its header",
                n.map_or_else(|| "absent".to_owned(), |n| n.to_string()),
                channels.map_or_else(|| "unknown".to_owned(), |c| c.to_string())
            ),
        );
    }
}

/// The first 128 bytes of an ICC profile: without a filter — the file bytes; with a filter —
/// decompression from the common budget of the check, `pdf.limit` with 128 bytes already gathered —
/// a success.
fn icc_header(cx: &mut Ctx<'_>, profile: &Object, rule: &str) -> Option<Vec<u8>> {
    let got = cx.read(profile, &[rule]);
    let Some(stream) = got.as_ref().and_then(Got::stream) else {
        cx.fail(
            rule,
            at_key(cx.end_of(profile), "DestOutputProfile"),
            "profile is not a stream",
        );
        return None;
    };
    const HEADER: usize = 128;
    if !stream.dict.contains_key(b"Filter") {
        // Without a filter — the file bytes: no decompression, no budget spent.
        let range = stream.data.range();
        let end = range.end.min(range.start.saturating_add(HEADER));
        let raw: &[u8] = stream.data.bytes();
        return Some(raw.get(range.start..end).unwrap_or_default().to_vec());
    }
    let mut header = Vec::new();
    // The call budget is the rest of the common one: the `ifpdf-cos` decompression may refuse
    // before it gives the first bytes if the output is larger than the call budget (measurement: a
    // 132-byte stream with a budget of 128 — `pdf.limit` without bytes), so we never set it below
    // the rest.
    let budget = cx.work.left();
    let doc = cx.doc;
    let decoded = doc.decode(stream, budget, &mut cx.work, |chunk| {
        if header.len() < HEADER {
            header.extend_from_slice(chunk);
        }
    });
    match decoded {
        Ok(_) => {}
        Err(error) if error.kind == ErrorKind::Limit && header.len() >= HEADER => {}
        Err(error) => {
            cx.unchecked(
                rule,
                format!(
                    "profile header cannot be decompressed: {}",
                    error.kind.code()
                ),
                Cause::File,
            );
            return None;
        }
    }
    header.truncate(HEADER);
    Some(header)
}

/// A signature: the values of the `/FT /Sig` fields, one per ObjId of the signature dictionary.
type Signatures = Vec<(Option<ObjId>, Dict)>;

/// `/AcroForm`: `NeedAppearances`, `/XFA`, the `/AA` of fields, signatures (6.4.3-1). A broken form
/// or field — the form rules are 'unchecked'.
fn forms(cx: &mut Ctx<'_>, catalog: &Dict, actions: &mut Actions) -> Signatures {
    let one = cx.number == 1;
    let Some(form) = catalog.get(b"AcroForm") else {
        return Vec::new();
    };
    let need = if one { "6.9-1" } else { "6.4.1-3" };
    let field_aa = if one { "6.6.2-2" } else { "6.4.1-2" };
    // The field rules: their /AA, actions and signatures (6.4.3-1, 6.1.12-2 of parts 2/3).
    let mut field_rules = vec![field_aa];
    field_rules.extend(action_rules(one));
    if !one {
        field_rules.extend(["6.4.3-1", "6.1.12-2"]);
    }
    let mut form_rules = field_rules.clone();
    form_rules.push(need);
    if !one {
        form_rules.push("6.4.2-1");
    }
    let Some((owner, form)) = cx.open(form, &form_rules) else {
        return Vec::new();
    };
    let Some(form) = form.dict() else {
        return Vec::new();
    };
    let needs = cx.value(form, b"NeedAppearances", &[need]);
    if needs.as_ref().and_then(Got::object) == Some(&Object::Bool(true)) {
        cx.fail(
            need,
            at_key(owner, "NeedAppearances"),
            "NeedAppearances true",
        );
    }
    if !one && given(cx.doc, form, b"XFA").is_some() {
        cx.fail("6.4.2-1", at_key(owner, "XFA"), "/XFA in /AcroForm");
    }
    let mut signatures: Signatures = Vec::new();
    let mut signed = BTreeSet::new();
    let mut stack: Vec<Object> = cx
        .value(form, b"Fields", &field_rules)
        .as_ref()
        .and_then(Got::array)
        .map(<[Object]>::to_vec)
        .unwrap_or_default();
    let mut seen = BTreeSet::new();
    let mut steps = 0;
    while let Some(field) = stack.pop() {
        if cx.stopped() {
            break;
        }
        steps += 1;
        if steps > STEPS {
            for rule in &field_rules {
                cx.unchecked(rule, "form fields over the step cap", Cause::Engine);
            }
            break;
        }
        let Some((id, got)) = cx.fresh(&field, &mut seen, &field_rules) else {
            continue;
        };
        let Some(dict) = got.dict() else {
            continue;
        };
        if let Some(aa) = given(cx.doc, dict, b"AA") {
            cx.fail(field_aa, at_key(id, "AA"), "/AA of a form field");
            additional(cx, aa, Site::object(id), actions);
        }
        // Signatures are needed by the rules of parts 2/3; `/FT` — with inheritance by `/Parent`. A
        // child without its own `/FT` and `/T` is a widget of the parent field, not a field (ISO
        // 32000-1, 12.7.3.1, Table 220, `Kids`): its `/V` is not a field value; veraPDF 1.30.4
        // reads it the same way.
        if !one
            && let Some(value) = dict.get(b"V")
            && [&b"FT"[..], b"T"]
                .into_iter()
                .any(|key| given(cx.doc, dict, key).is_some())
            && field_is(cx, dict, b"Sig", &["6.4.3-1", "6.1.12-2"])
            && let Some((key, signature)) = cx.open(value, &["6.4.3-1", "6.1.12-2"])
            && let Some(signature) = signature.dict()
            && key.is_none_or(|key| signed.insert(key))
        {
            signatures.push((key, signature.clone()));
        }
        if let Some(kids) = cx.value(dict, b"Kids", &field_rules)
            && let Some(items) = kids.array()
        {
            if !cx.charge(&kids, &field_rules, "/Kids of form fields") {
                break;
            }
            stack.extend(items.iter().cloned());
        }
    }
    if !one {
        byte_ranges(cx, &signatures);
    }
    signatures
}

/// 6.4.3-1: `/ByteRange` covers the whole file except the `/Contents` string.
fn byte_ranges(cx: &mut Ctx<'_>, signatures: &Signatures) {
    let Some(file) = cx.doc.store().file() else {
        return;
    };
    let bytes: &[u8] = file.bytes();
    for (id, signature) in signatures {
        let range: Vec<i64> = cx
            .numbers(signature, b"ByteRange", &["6.4.3-1"])
            .unwrap_or_default()
            .iter()
            .filter_map(Object::as_int)
            .collect();
        let covers = match range.as_slice() {
            [0, b, c, d] => {
                let (b, c, d) = (*b as usize, *c as usize, *d as usize);
                c.checked_add(d) == Some(bytes.len())
                    && b < c
                    && bytes.get(b) == Some(&b'<')
                    && c.checked_sub(1).and_then(|end| bytes.get(end)) == Some(&b'>')
            }
            _ => false,
        };
        if !covers {
            cx.fail(
                "6.4.3-1",
                at_key(*id, "ByteRange"),
                "/ByteRange does not cover the file without /Contents",
            );
        }
    }
}

/// The page and annotation rules (for 'unchecked' when the budget is exhausted); the action rules —
/// `action_rules`.
const PAGE_RULES: [&str; 23] = [
    "5.1-2",
    "5.1-3",
    "6.5.2-2",
    "6.10-2",
    "6.1.13-11",
    "6.3.1-1",
    "6.3.2-1",
    "6.3.2-2",
    "6.3.3-1",
    "6.3.3-2",
    "6.3.3-3",
    "6.3.3-4",
    "6.4.1-1",
    "6.5.2-1",
    "6.5.3-1",
    "6.5.3-2",
    "6.5.3-3",
    "6.5.3-4",
    "6.5.3-5",
    "6.5.3-6",
    "6.6.1-3",
    "6.6.2-1",
    "6.9-2",
];

/// [`PAGE_RULES`] of the part: in part 1 5.1-2 is the rule of a repaired file, not of a page.
fn listed_rules(one: bool) -> impl Iterator<Item = &'static str> {
    let rules = PAGE_RULES.into_iter();
    rules.filter(move |rule| !one || *rule != "5.1-2")
}

/// The page, annotation and action rules of the part — for 'unchecked' on a broken object.
fn page_rules(one: bool) -> Vec<&'static str> {
    let mut rules: Vec<_> = listed_rules(one).collect();
    rules.extend(action_rules(one));
    rules
}

/// Pages: `/AA`, `/PresSteps`, boxes, annotations. An `/Annots` array and an annotation with one
/// ObjId are checked once; the steps come from the common budget, when it ran out — 'unchecked'.
fn pages(cx: &mut Ctx<'_>, output: Option<[u8; 4]>, actions: &mut Actions) {
    let one = cx.number == 1;
    let rules = page_rules(one);
    let mut arrays = BTreeSet::new();
    let mut annotations = BTreeSet::new();
    let mut owners = Owners::default();
    for number in 1..=cx.doc.page_count() {
        if !cx.spend(1) {
            cx.exhausted(&rules, "the page");
            return;
        }
        let id = match cx.doc.page(number) {
            Some(Ok(page)) => page.id(),
            Some(Err(error)) => {
                for rule in listed_rules(one) {
                    cx.unchecked(
                        rule,
                        format!("page {number}: {}", error.kind.code()),
                        Cause::File,
                    );
                }
                continue;
            }
            None => continue,
        };
        let Some(id) = id else {
            continue;
        };
        let Some(got) = cx.load(id, &rules) else {
            continue;
        };
        let Some(page) = got.dict() else {
            continue;
        };
        if let Some(aa) = given(cx.doc, page, b"AA") {
            if !one {
                cx.fail("6.5.2-2", at_key(Some(id), "AA"), "/AA of a page");
            }
            additional(cx, aa, Site::object(Some(id)), actions);
        }
        if !one {
            if given(cx.doc, page, b"PresSteps").is_some() {
                cx.fail(
                    "6.10-2",
                    at_key(Some(id), "PresSteps"),
                    "/PresSteps of a page",
                );
            }
            boxes(cx, id, page);
        }
        let Some(list) = page.get(b"Annots") else {
            continue;
        };
        let annots = cx.fresh(list, &mut arrays, &rules);
        let Some(items) = annots.as_ref().and_then(|(_, got)| got.array()) else {
            // An array read before: its annotations are those of the page that listed it first.
            owners.met(cx, list, (number, id));
            continue;
        };
        let array = annots.as_ref().and_then(|(array, _)| *array);
        for (index, annot) in items.iter().enumerate() {
            if !cx.spend(1) {
                cx.exhausted(&rules, "annotations");
                return;
            }
            if let Some((owner, got)) = cx.fresh(annot, &mut annotations, &rules) {
                if let Some(dict) = got.dict() {
                    owners.keep(array, id);
                    owners.keep(owner, id);
                    let site = match owner {
                        Some(_) => Site::object(owner),
                        None => Site {
                            object: array.or(Some(id)),
                            entry: Some((array.is_none(), index)),
                        },
                    };
                    annotation(cx, site, dict, output, actions);
                }
            } else {
                owners.met(cx, annot, (number, id));
            }
        }
    }
}

/// The page object that lists an annotation, or an `/Annots` array with one, first (5.1-2; ISO
/// 32000-1, 12.5.2: "referenced from the Annots array of only one page"). A page is its object: one
/// twice in `/Kids` lists its annotations once.
#[derive(Default)]
struct Owners(BTreeMap<ObjId, Option<ObjId>>);

impl Owners {
    fn keep(&mut self, id: Option<ObjId>, page: ObjId) {
        if let Some(id) = id {
            self.0.entry(id).or_insert(Some(page));
        }
    }

    /// `object` is met again, on `page`; a second page is a fault of parts 2 and 3, named once.
    fn met(&mut self, cx: &mut Ctx<'_>, object: &Object, (number, page): (usize, ObjId)) {
        // Part 1 rests on PDF Reference 1.4.
        if cx.number == 1 {
            return;
        }
        let Some(id) = cx.end_of(object) else {
            return;
        };
        if let Some(owner) = self.0.get_mut(&id)
            && let Some(first) = owner.filter(|first| *first != page)
        {
            *owner = None;
            cx.fail(
                "5.1-2",
                Place {
                    page: u32::try_from(number).ok(),
                    ..at(Some(id))
                },
                format!(
                    "in the /Annots of two pages, objects {} {} and {} {}",
                    first.num, first.r#gen, page.num, page.r#gen
                ),
            );
        }
    }
}

/// The first answer of `find` for dictionary `dict` or its ancestors by `/Parent` (up to 64
/// levels). The ancestor dictionaries are not copied: a flat tree of N pages with a shared `/Pages`
/// costs N steps, not N². A broken ancestor — the rules `rules` 'unchecked'.
fn up<T>(
    cx: &mut Ctx<'_>,
    dict: &Dict,
    rules: &[&str],
    mut find: impl FnMut(&mut Ctx<'_>, &Dict) -> Option<T>,
) -> Option<T> {
    if let Some(found) = find(cx, dict) {
        return Some(found);
    }
    let mut parent = dict.get(b"Parent").and_then(Object::as_ref_id)?;
    let mut seen = BTreeSet::new();
    for _ in 0..64 {
        if !seen.insert(parent) {
            return None;
        }
        let got = cx.load(parent, rules)?;
        let next = got.dict()?;
        if let Some(found) = find(cx, next) {
            return Some(found);
        }
        parent = next.get(b"Parent").and_then(Object::as_ref_id)?;
    }
    None
}

/// 6.1.13-11: the size of the page boxes — from 3 to 14,400 on each axis (T7).
fn boxes(cx: &mut Ctx<'_>, id: ObjId, page: &Dict) {
    const RULE: [&str; 1] = ["6.1.13-11"];
    for (key, inherit) in [
        (&b"MediaBox"[..], true),
        (b"CropBox", true),
        (b"BleedBox", false),
        (b"TrimBox", false),
        (b"ArtBox", false),
    ] {
        let value = if inherit {
            up(cx, page, &RULE, |cx, dict| cx.numbers(dict, key, &RULE))
        } else {
            cx.numbers(page, key, &RULE)
        };
        let Some(items) = value else {
            continue;
        };
        let corners: Vec<f64> = items.iter().filter_map(number).collect();
        let [x1, y1, x2, y2] = corners.as_slice() else {
            continue;
        };
        let (width, height) = ((x2 - x1).abs(), (y2 - y1).abs());
        let fits = |side: f64| (3.0..=14_400.0).contains(&side);
        if !fits(width) || !fits(height) {
            cx.fail(
                "6.1.13-11",
                at_key(Some(id), &text(key)),
                format!("box {width} × {height}"),
            );
        }
    }
}

/// The annotation types of ISO 32000-1 without 3D, Sound, Screen, Movie (parts 2/3, 6.3.1).
const ANNOTS_2: [&[u8]; 22] = [
    b"Text",
    b"Link",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Polygon",
    b"PolyLine",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Stamp",
    b"Caret",
    b"Ink",
    b"Popup",
    b"FileAttachment",
    b"Widget",
    b"PrinterMark",
    b"TrapNet",
    b"Watermark",
    b"Redact",
];

/// The annotation types of PDF Reference 1.4 without FileAttachment, Sound, Movie (part 1, 6.5.2).
const ANNOTS_1: [&[u8]; 16] = [
    b"Text",
    b"Link",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Stamp",
    b"Ink",
    b"Popup",
    b"Widget",
    b"PrinterMark",
    b"TrapNet",
];

/// The `/FT` of a field is `kind`; with inheritance by `/Parent`, the value is dereferenced.
fn field_is(cx: &mut Ctx<'_>, dict: &Dict, kind: &[u8], rules: &[&str]) -> bool {
    up(cx, dict, rules, |cx, dict| {
        cx.value(dict, b"FT", rules)
            .map(|got| got.name() == Some(kind))
    })
    .unwrap_or(false)
}

/// The annotation rules: the type, the flags, the appearance, `/CA`, `/C`, `/IC`, `/A`, the widget
/// `/AA`.
fn annotation(
    cx: &mut Ctx<'_>,
    site: Site,
    dict: &Dict,
    output: Option<[u8; 4]>,
    actions: &mut Actions,
) {
    let one = cx.number == 1;
    let doc = cx.doc;
    let has = |key: &[u8]| given(doc, dict, key).is_some();
    // All annotation rules depend on the type: a broken `/Subtype` makes them 'unchecked'.
    let subtype = cx.value(dict, b"Subtype", &PAGE_RULES);
    let subtype: &[u8] = subtype.as_ref().and_then(Got::name).unwrap_or_default();
    let allowed: &[&[u8]] = if one { &ANNOTS_1 } else { &ANNOTS_2 };
    if !allowed.contains(&subtype) {
        cx.fail(
            if one { "6.5.2-1" } else { "6.3.1-1" },
            site.key("Subtype"),
            format!("annotation type '{}'", text(subtype)),
        );
    }
    let popup = subtype == b"Popup";
    let widget = subtype == b"Widget";
    let flag_rules: &[&str] = if one {
        &["6.5.3-2"]
    } else {
        &["6.3.2-1", "6.3.2-2"]
    };
    let flags = cx.value(dict, b"F", flag_rules).as_ref().and_then(Got::int);
    if one {
        let ok = flags.is_some_and(|f| f & 4 == 4 && f & 1 == 0 && f & 2 == 0 && f & 32 == 0);
        if !ok {
            cx.fail(
                "6.5.3-2",
                site.key("F"),
                format!("annotation flags {flags:?}"),
            );
        }
        if let Some(ca) = cx
            .value(dict, b"CA", &["6.5.3-1"])
            .as_ref()
            .and_then(Got::number)
            && ca != 1.0
        {
            cx.fail("6.5.3-1", site.key("CA"), format!("/CA {ca}"));
        }
        if (has(b"C") || has(b"IC")) && output != Some(*b"RGB ") {
            cx.fail(
                "6.5.3-3",
                site.key("C"),
                "/C or /IC without an RGB output intent",
            );
        }
    } else {
        if !popup && !has(b"F") {
            cx.fail("6.3.2-1", site.key("F"), "annotation has no /F");
        }
        if let Some(f) = flags
            && !(f & 4 == 4 && f & 1 == 0 && f & 2 == 0 && f & 32 == 0 && f & 256 == 0)
        {
            cx.fail("6.3.2-2", site.key("F"), format!("annotation flags {f}"));
        }
    }
    if popup && !one && cx.value(dict, b"AP", &["5.1-3"]).is_some() {
        // ISO 32000-1, 12.5.6.14: a pop-up "shall have no appearance stream".
        cx.fail("5.1-3", site.key("AP"), "/AP of a pop-up annotation");
    }
    appearance(cx, site, dict, subtype, widget);
    if widget {
        if one {
            if has(b"A") {
                cx.fail("6.6.1-3", site.key("A"), "/A of a widget");
            }
            if has(b"AA") {
                cx.fail("6.6.2-1", site.key("AA"), "/AA of a widget");
            }
        } else if has(b"A") || has(b"AA") {
            cx.fail("6.4.1-1", site.key("A"), "/A or /AA of a widget");
        }
    }
    if let Some(action) = dict.get(b"A") {
        actions.push((action.clone(), site));
    }
    if let Some(aa) = dict.get(b"AA") {
        additional(cx, aa, site, actions);
    }
}

/// The annotation appearance: present (parts 2/3 — except Popup, Link, a zero `/Rect`; part 1 — for
/// widgets), only `/N` in `/AP`; the `/N` of a `Btn` widget is a dictionary of appearances, of the
/// others — a stream.
fn appearance(cx: &mut Ctx<'_>, site: Site, dict: &Dict, subtype: &[u8], widget: bool) {
    let one = cx.number == 1;
    let (present, only_n, button, stream) = if one {
        ("6.9-2", "6.5.3-4", "6.5.3-5", "6.5.3-6")
    } else {
        ("6.3.3-1", "6.3.3-2", "6.3.3-3", "6.3.3-4")
    };
    let Some(ap) = cx.value(dict, b"AP", &[only_n, button, stream]) else {
        let required = if one {
            widget
        } else {
            let rect: Vec<f64> = cx
                .numbers(dict, b"Rect", &[present])
                .unwrap_or_default()
                .iter()
                .filter_map(number)
                .collect();
            let empty = matches!(rect.as_slice(), [x1, y1, x2, y2] if x1 == x2 && y1 == y2);
            !(empty || subtype == b"Popup" || subtype == b"Link")
        };
        if required {
            cx.fail(present, site.key("AP"), "annotation has no /AP");
        }
        return;
    };
    // Not a dictionary — as an empty dictionary: it is not 'only /N'.
    let ap = ap.dict().filter(|ap| ap.contains_key(b"N"));
    let others = |ap: &Dict| {
        let mut others = ap.iter().filter(|(key, _)| key.as_bytes() != b"N");
        others.any(|(_, value)| !no_value(cx.doc, value))
    };
    if ap.is_none_or(others) {
        cx.fail(only_n, site.key("AP"), "/AP has more than /N");
    }
    // `/N` is judged beside other keys too: a conversion takes only those out.
    let Some(ap) = ap else {
        return;
    };
    let is_button = widget && field_is(cx, dict, b"Btn", &[button, stream]);
    let normal = ap
        .get(b"N")
        .and_then(|normal| cx.read(normal, &[button, stream]));
    if is_button {
        let ok = normal
            .as_ref()
            .and_then(Got::dict)
            .is_some_and(|states| !states.is_empty());
        if !ok {
            cx.fail(
                button,
                site.key("AP"),
                "/N of a Btn widget is not a dictionary of appearances",
            );
        }
    } else if !normal
        .as_ref()
        .is_some_and(|normal| normal.stream().is_some())
    {
        cx.fail(stream, site.key("AP"), "/N is not a stream");
    }
}

/// Bookmarks: the `/A` of each item. A broken item — the action rules are 'unchecked'.
fn outlines(cx: &mut Ctx<'_>, catalog: &Dict, actions: &mut Actions) {
    let rules = action_rules(cx.number == 1);
    let Some(root) = catalog.get(b"Outlines") else {
        return;
    };
    let Some(root) = cx.read(root, &rules) else {
        return;
    };
    let Some(root) = root.dict() else {
        return;
    };
    let mut stack: Vec<ObjId> = root
        .get(b"First")
        .and_then(Object::as_ref_id)
        .into_iter()
        .collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if cx.stopped() {
            break;
        }
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > STEPS {
            // The actions of bookmarks not passed are not gathered.
            for rule in rules {
                cx.unchecked(rule, "bookmarks over the step cap", Cause::Engine);
            }
            break;
        }
        let Some((end, item)) = cx.reach(id, &rules) else {
            continue;
        };
        // At the end of a chain: another reference to the item may have come first.
        if end != id && !seen.insert(end) {
            continue;
        }
        let item = Got::Held(item);
        let Some(item) = item.dict() else {
            continue;
        };
        if let Some(action) = item.get(b"A") {
            actions.push((action.clone(), Site::object(Some(end))));
        }
        for key in [&b"First"[..], b"Next"] {
            if let Some(next) = item.get(key).and_then(Object::as_ref_id) {
                stack.push(next);
            }
        }
    }
}

/// The actions forbidden by ISO (T23): parts 2/3 — 6.5.1; part 1 — 6.6.1 with Cor.2 (Hide).
/// `SetState`, `NOP` — the obsolete 'set-state' and 'no-op'.
pub(crate) const BANNED_2: [&[u8]; 13] = [
    b"Launch",
    b"Sound",
    b"Movie",
    b"ResetForm",
    b"ImportData",
    b"Hide",
    b"SetOCGState",
    b"Rendition",
    b"Trans",
    b"GoTo3DView",
    b"JavaScript",
    b"SetState",
    b"NOP",
];
pub(crate) const BANNED_1: [&[u8]; 9] = [
    b"Launch",
    b"Sound",
    b"Movie",
    b"ResetForm",
    b"ImportData",
    b"JavaScript",
    b"Hide",
    b"SetState",
    b"NOP",
];
pub(crate) const NAMED: [&[u8]; 4] = [b"NextPage", b"PrevPage", b"FirstPage", b"LastPage"];

/// The actions and their `/Next` chains (T21: only at action places). The action rules of the part:
/// the type and the named action.
fn action_rules(one: bool) -> [&'static str; 2] {
    if one {
        ["6.6.1-1", "6.6.1-2"]
    } else {
        ["6.5.1-1", "6.5.1-2"]
    }
}

fn run_actions(cx: &mut Ctx<'_>, mut stack: Actions) {
    let one = cx.number == 1;
    let rules = action_rules(one);
    let [type_rule, named_rule] = rules;
    let banned: &[&[u8]] = if one { &BANNED_1 } else { &BANNED_2 };
    let mut seen = BTreeSet::new();
    let mut steps = 0;
    while let Some((action, owner)) = stack.pop() {
        if cx.stopped() {
            break;
        }
        steps += 1;
        if steps > STEPS {
            for rule in rules {
                cx.unchecked(rule, "actions over the step cap", Cause::Engine);
            }
            break;
        }
        let Some((id, got)) = cx.fresh(&action, &mut seen, &rules) else {
            continue;
        };
        let owner = if id.is_some() {
            Site::object(id)
        } else {
            owner
        };
        let Some(dict) = got.dict() else {
            continue;
        };
        let kind = cx.value(dict, b"S", &rules);
        let kind: &[u8] = kind.as_ref().and_then(Got::name).unwrap_or_default();
        if banned.contains(&kind) {
            cx.fail(type_rule, owner.key("S"), format!("action {}", text(kind)));
        }
        if kind == b"Named" {
            let named = cx.value(dict, b"N", &[named_rule]);
            let named: &[u8] = named.as_ref().and_then(Got::name).unwrap_or_default();
            if !NAMED.contains(&named) {
                cx.fail(
                    named_rule,
                    owner.key("N"),
                    format!("named action {}", text(named)),
                );
            }
        }
        // `/Next` is an action or an array of actions; the array may be by reference too.
        let Some(next) = dict.get(b"Next") else {
            continue;
        };
        match cx.read(next, &rules) {
            Some(list) if list.array().is_some() => {
                if !cx.charge(&list, &rules, "/Next") {
                    break;
                }
                let items = list.array().unwrap_or_default();
                stack.extend(items.iter().map(|item| (item.clone(), owner)));
            }
            Some(_) => stack.push((next.clone(), owner)),
            None => {}
        }
    }
}

/// The filters of parts 2/3 (Table 6 of ISO 32000-1 without LZW; `Crypt` — only `Identity`).
const FILTERS: [&[u8]; 8] = [
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"FlateDecode",
    b"RunLengthDecode",
    b"CCITTFaxDecode",
    b"JBIG2Decode",
    b"DCTDecode",
    b"JPXDecode",
];

/// The traversal of what is reachable from the trailer: the stream filters and the UTF-8 names; for
/// the P2a rules — the `/Metadata` streams, the dictionaries with `/EF` and the `/AF` arrays
/// ([`Found`]).
fn reachable(cx: &mut Ctx<'_>) {
    let one = cx.number == 1;
    let filter_rule = if one { "6.1.10-1" } else { "6.1.7.2-1" };
    let rules = [filter_rule, "6.1.8-1"];
    let Some(file) = cx.doc.store().file() else {
        cx.found.cut = Some(("no file to walk".into(), Cause::Engine));
        return;
    };
    let mut queue: Vec<ObjId> = Vec::new();
    refs(&Object::Dict(file.trailer().clone()), &mut queue);
    let mut seen = BTreeSet::new();
    let mut found = std::mem::take(&mut cx.found);
    // The file has an object whose value is a reference.
    let mut chained = false;
    while let Some(id) = queue.pop() {
        if cx.stopped() {
            break;
        }
        if !seen.insert(id) {
            continue;
        }
        let parsed = match cx.doc.get(id) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => continue,
            Err(error) => {
                let reason = format!("object {} {}: {}", id.num, id.r#gen, error.kind.code());
                for rule in rules {
                    cx.unchecked(rule, reason.clone(), Cause::File);
                }
                found.cut.get_or_insert((reason, Cause::File));
                continue;
            }
        };
        if !cx.spend(parsed.items as u64) {
            cx.exhausted(&rules, "reachable");
            found.cut = Some(("reachable: over the step cap".into(), Cause::Engine));
            cx.found = found;
            return;
        }
        let root = match &parsed.body {
            Body::Object(object) => object.clone(),
            Body::Stream(stream) => {
                filters(cx, id, &stream.dict);
                Object::Dict(stream.dict.clone())
            }
        };
        let repairs = parsed
            .warnings
            .iter()
            .filter(|warning| super::repair(warning));
        found.repairs.extend(repairs.cloned());
        chained |= matches!(root, Object::Ref(_));
        if !one {
            unicode_names(cx, id, &root);
        }
        scan(cx.doc, &root, id, &mut queue, &mut found);
    }
    if chained {
        ends(cx, &mut found);
    }
    cx.found = found;
    associate(cx);
    placed(cx);
}

/// The numbers [`scan`] gathered, each at the end of its chain of references: the dictionary there is
/// the metadata stream, the specification or the array, whatever reference names it.
fn ends(cx: &Ctx<'_>, found: &mut Found) {
    let end = |id: ObjId| cx.end_of(&Object::Ref(id));
    for set in [
        &mut found.metadata,
        &mut found.associated,
        &mut found.af_arrays,
        &mut found.placed,
    ] {
        *set = std::mem::take(set).into_iter().filter_map(end).collect();
    }
    found.fs_by_ref = std::mem::take(&mut found.fs_by_ref)
        .into_iter()
        .filter_map(|(subtype, spec)| Some((subtype, end(spec)?)))
        .collect();
}

/// The references of value `root` of object `id` and the findings for P2a: the `/Metadata` streams,
/// the dictionaries with `/EF` (the top dictionary of an object — with its own number), the
/// elements of `/AF` arrays.
fn scan(doc: &Document, root: &Object, id: ObjId, queue: &mut Vec<ObjId>, found: &mut Found) {
    // The value, whether it is the top one, a direct element of a direct `/AF` array, a direct
    // `/FS` value of a `FileAttachment` annotation, a direct `/FS` value of a dictionary with a
    // `/Subtype` by reference — the number of the `/Subtype` (T33).
    let mut stack = vec![(root, true, false, false, None)];
    while let Some((item, top, in_af, placed, placed_if)) = stack.pop() {
        match item {
            Object::Ref(target) => queue.push(*target),
            Object::Array(items) => {
                stack.extend(items.iter().map(|item| (item, false, false, false, None)));
            }
            Object::Dict(dict) => {
                if let Some(Object::Ref(stream)) = dict.get(b"Metadata") {
                    found.metadata.insert(*stream);
                }
                if given(doc, dict, b"EF").is_some() {
                    found.specs.push(Spec {
                        owner: id,
                        id: top.then_some(id),
                        dict: dict.clone(),
                        direct_af: in_af,
                        placed,
                        placed_if,
                    });
                }
                let attachment = dict.get(b"Subtype").and_then(Object::as_name)
                    == Some(b"FileAttachment".as_slice());
                // A `/Subtype` by reference: the type is learnt after the traversal
                // (`attachments`); only the number is accumulated, without a copy of the value.
                let by_ref = dict.get(b"Subtype").and_then(Object::as_ref_id);
                for (key, value) in dict.iter() {
                    match (key.as_bytes(), value) {
                        (b"FS", Object::Ref(spec)) if attachment => {
                            found.placed.insert(*spec);
                            queue.push(*spec);
                        }
                        (b"FS", Object::Dict(_)) if attachment => {
                            stack.push((value, false, false, true, None));
                        }
                        (b"FS", Object::Ref(spec)) if by_ref.is_some() => {
                            if let Some(subtype) = by_ref {
                                found.fs_by_ref.push((subtype, *spec));
                            }
                            queue.push(*spec);
                        }
                        (b"FS", Object::Dict(_)) if by_ref.is_some() => {
                            stack.push((value, false, false, false, by_ref));
                        }
                        (b"AF", Object::Ref(array)) => {
                            found.af_arrays.insert(*array);
                            queue.push(*array);
                        }
                        (b"AF", Object::Array(items)) => {
                            for element in items {
                                match element {
                                    Object::Ref(spec) => {
                                        found.associated.insert(*spec);
                                        queue.push(*spec);
                                    }
                                    Object::Dict(_) => {
                                        stack.push((element, false, true, false, None));
                                    }
                                    other => stack.push((other, false, false, false, None)),
                                }
                            }
                        }
                        _ => stack.push((value, false, false, false, None)),
                    }
                }
            }
            _ => {}
        }
    }
}

/// The key of a direct dictionary for comparison with the specifications is its record. The
/// estimate of the record length ([`size`]) is charged to the step budget before the record is
/// built (the cost of the record and of the comparison). The budget ran out — `None`, no record.
fn keyed(cx: &mut Ctx<'_>, dict: &Dict) -> Option<String> {
    let mut steps = 1u64;
    for (key, value) in dict.iter() {
        steps = steps.saturating_add(key.as_bytes().len() as u64 + size(value));
    }
    cx.spend(steps).then(|| format!("{dict:?}"))
}

/// The estimate of the length of a value's record without building it: the bytes of strings and
/// names, a step per other value and per element; a pass without allocating memory.
fn size(object: &Object) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![object];
    while let Some(item) = stack.pop() {
        total = total.saturating_add(match item {
            Object::Str(bytes) => bytes.len() as u64 + 1,
            Object::Name(name) => name.as_bytes().len() as u64 + 1,
            Object::Array(items) => {
                stack.extend(items.iter());
                1
            }
            Object::Dict(dict) => {
                let mut keys = 1u64;
                for (key, value) in dict.iter() {
                    keys = keys.saturating_add(key.as_bytes().len() as u64);
                    stack.push(value);
                }
                keys
            }
            _ => 1,
        });
    }
    total
}

/// The `/AF` arrays by reference: their reference elements are linked specifications, the direct
/// dictionaries with `/EF` in them too.
fn associate(cx: &mut Ctx<'_>) {
    let arrays = std::mem::take(&mut cx.found.af_arrays);
    // The direct dictionaries by key (an array, a dictionary): the comparison with the
    // specifications is linear, not 'each with each'; each key is charged to the step budget.
    let mut direct: BTreeSet<(ObjId, String)> = BTreeSet::new();
    let mut cut = false;
    'arrays: for array in &arrays {
        let Some(got) = cx.load(*array, &[]) else {
            continue;
        };
        for element in got.array().unwrap_or_default() {
            match element {
                Object::Ref(_) => {
                    cx.found.associated.extend(cx.end_of(element));
                }
                Object::Dict(dict) => {
                    let Some(key) = keyed(cx, dict) else {
                        cut = true;
                        break 'arrays;
                    };
                    direct.insert((*array, key));
                }
                _ => {}
            }
        }
    }
    if !cut && !direct.is_empty() {
        let owners: BTreeSet<ObjId> = direct.iter().map(|(owner, _)| *owner).collect();
        let mut specs = std::mem::take(&mut cx.found.specs);
        for spec in &mut specs {
            if spec.id.is_some() || !owners.contains(&spec.owner) {
                continue;
            }
            let Some(key) = keyed(cx, &spec.dict) else {
                cut = true;
                break;
            };
            if direct.contains(&(spec.owner, key)) {
                spec.direct_af = true;
            }
        }
        cx.found.specs = specs;
    }
    if cut {
        cx.found.cut = Some(("/AF arrays: over the step cap".into(), Cause::Engine));
    }
    cx.found.af_arrays = arrays;
}

/// The places of file specifications (T33): the `/FS` of dictionaries with a `/Subtype` by
/// reference to `FileAttachment` (a direct name — in `scan`) and the values of the `/EmbeddedFiles`
/// tree. Indirect ones — in `Found::placed`, direct dictionaries — the flag `Spec::placed`; the
/// values of the tree — by key (owner, dictionary): the comparison is linear, not 'each with each'.
/// The step budget ran out or the tree is deeper than [`TREE_DEPTH`] — `Found::cut` (the row 48
/// rules 'unchecked').
fn placed(cx: &mut Ctx<'_>) {
    let mut direct: BTreeSet<(ObjId, String)> = BTreeSet::new();
    if !attachments(cx) || !embedded_tree(cx, &mut direct) || direct.is_empty() {
        return;
    }
    let owners: BTreeSet<ObjId> = direct.iter().map(|(owner, _)| *owner).collect();
    let mut specs = std::mem::take(&mut cx.found.specs);
    for spec in &mut specs {
        if spec.id.is_some() || !owners.contains(&spec.owner) {
            continue;
        }
        let Some(key) = keyed(cx, &spec.dict) else {
            cx.found.cut = Some((
                "specification places: over the step cap".into(),
                Cause::Engine,
            ));
            break;
        };
        if direct.contains(&(spec.owner, key)) {
            spec.placed = true;
        }
    }
    cx.found.specs = specs;
}

/// The `/FS` of dictionaries with a `/Subtype` by reference (`Found::fs_by_ref`,
/// `Spec::placed_if`): the reference leads to the name `FileAttachment` (ISO 32000-1, Table 184) —
/// the `/FS` is at the place of a specification. The dereferencing is charged to the step budget,
/// the result by the number of the `/Subtype` — once. The budget ran out — `false` (`Found::cut`).
fn attachments(cx: &mut Ctx<'_>) -> bool {
    let mut kinds: BTreeMap<ObjId, bool> = BTreeMap::new();
    let mut attachment = |cx: &mut Ctx<'_>, subtype: ObjId| -> Option<bool> {
        if let Some(known) = kinds.get(&subtype) {
            return Some(*known);
        }
        let known = match cx.load(subtype, &[]) {
            Some(got) => {
                if !cx.spend(got.weight()) {
                    cx.found.cut = Some(("/Subtype: over the step cap".into(), Cause::Engine));
                    return None;
                }
                got.name() == Some(b"FileAttachment".as_slice())
            }
            None => false,
        };
        kinds.insert(subtype, known);
        Some(known)
    };
    let candidates = std::mem::take(&mut cx.found.fs_by_ref);
    for (subtype, spec) in candidates {
        match attachment(cx, subtype) {
            Some(true) => {
                cx.found.placed.insert(spec);
            }
            Some(false) => {}
            None => return false,
        }
    }
    let mut specs = std::mem::take(&mut cx.found.specs);
    let mut whole = true;
    for spec in &mut specs {
        let Some(subtype) = spec.placed_if else {
            continue;
        };
        match attachment(cx, subtype) {
            Some(known) => spec.placed |= known,
            None => {
                whole = false;
                break;
            }
        }
    }
    cx.found.specs = specs;
    whole
}

/// The depth of the `/EmbeddedFiles` name tree is at most this: a deeper node — `Found::cut`.
const TREE_DEPTH: usize = 64;

/// The values of the `/EmbeddedFiles` name tree of the catalog (ISO 32000-1, 7.9.6, Tables 31, 36)
/// are the places of file specifications (T33): indirect ones — in `Found::placed`, direct
/// dictionaries — by key (owner, dictionary) in `direct`. The `/Kids` and `/Names` of a node are
/// direct or by reference (7.3.10); a node and an array by reference — once; the traversal is
/// charged to the step budget. The budget ran out or a node is deeper than [`TREE_DEPTH`] — `false`
/// (`Found::cut`).
fn embedded_tree(cx: &mut Ctx<'_>, direct: &mut BTreeSet<(ObjId, String)>) -> bool {
    let over = |cx: &mut Ctx<'_>| {
        cx.found.cut = Some((
            "/EmbeddedFiles tree: over the step cap".into(),
            Cause::Engine,
        ));
    };
    let Some(file) = cx.doc.store().file() else {
        return true;
    };
    let Some(root) = file.trailer().get(b"Root").and_then(|root| cx.end_of(root)) else {
        return true;
    };
    let catalog = cx.doc.catalog().clone();
    let Some(names) = catalog.get(b"Names") else {
        return true;
    };
    // The owner of a direct value is the indirect object where it lies.
    let (names, owner) = match names {
        Object::Ref(id) => match cx.reach(*id, &[]) {
            Some((end, parsed)) => match &parsed.body {
                Body::Object(Object::Dict(dict)) => (dict.clone(), end),
                _ => return true,
            },
            None => return true,
        },
        Object::Dict(dict) => (dict.clone(), root),
        _ => return true,
    };
    let Some(tree) = names.get(b"EmbeddedFiles").cloned() else {
        return true;
    };
    let mut seen = BTreeSet::new();
    let mut stack = vec![(tree, owner, 0usize)];
    while let Some((node, owner, depth)) = stack.pop() {
        if depth > TREE_DEPTH {
            cx.found.cut = Some((
                format!("/EmbeddedFiles tree: deeper than {TREE_DEPTH} levels"),
                Cause::Engine,
            ));
            return false;
        }
        let (node, owner) = match node {
            node @ Object::Ref(_) => {
                let Some((Some(id), got)) = cx.fresh(&node, &mut seen, &[]) else {
                    continue;
                };
                if !cx.spend(got.weight()) {
                    over(cx);
                    return false;
                }
                match got.dict() {
                    Some(dict) => (dict.clone(), id),
                    None => continue,
                }
            }
            Object::Dict(dict) => (dict, owner),
            _ => continue,
        };
        for key in [b"Kids".as_slice(), b"Names"] {
            // The owner of the direct elements of an array by reference is the array itself.
            let Some((id, got)) = node
                .get(key)
                .and_then(|value| cx.fresh(value, &mut seen, &[]))
                .filter(|(_, got)| got.is_set())
            else {
                continue;
            };
            let owner = id.unwrap_or(owner);
            if !cx.spend(got.weight()) {
                over(cx);
                return false;
            }
            let Some(items) = got.array() else {
                continue;
            };
            if key == b"Kids" {
                stack.extend(items.iter().map(|kid| (kid.clone(), owner, depth + 1)));
                continue;
            }
            for value in items.iter().skip(1).step_by(2) {
                match value {
                    Object::Ref(_) => {
                        cx.found.placed.extend(cx.end_of(value));
                    }
                    Object::Dict(dict) => {
                        let Some(key) = keyed(cx, dict) else {
                            over(cx);
                            return false;
                        };
                        direct.insert((owner, key));
                    }
                    _ => {}
                }
            }
        }
    }
    true
}

/// The references of a value.
pub(crate) fn refs(object: &Object, queue: &mut Vec<ObjId>) {
    let mut stack = vec![object];
    while let Some(item) = stack.pop() {
        match item {
            Object::Ref(id) => queue.push(*id),
            Object::Array(items) => stack.extend(items.iter()),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
}

/// The value of a key or an element as a list: an array — its elements, anything else — one value.
fn listed<'a>(got: Option<&'a Got<'_>>) -> &'a [Object] {
    match got.and_then(Got::object) {
        Some(Object::Array(items)) => items,
        Some(single) => std::slice::from_ref(single),
        None => &[],
    }
}

/// The `/Filter` of a stream: parts 2/3 — from Table 6 without LZW, `Crypt` only `Identity`; part 1
/// — not LZW. `/Filter`, `/DecodeParms` and their elements are dereferenced.
fn filters(cx: &mut Ctx<'_>, id: ObjId, dict: &Dict) {
    let one = cx.number == 1;
    let rule = if one { "6.1.10-1" } else { "6.1.7.2-1" };
    let Some(filter) = cx.value(dict, b"Filter", &[rule]) else {
        return;
    };
    if !cx.charge(&filter, &[rule], "/Filter") {
        return;
    }
    let parms = if one {
        None
    } else {
        cx.value(dict, b"DecodeParms", &[rule])
    };
    if let Some(parms) = &parms
        && !cx.charge(parms, &[rule], "/DecodeParms")
    {
        return;
    }
    let parms = listed(parms.as_ref());
    for (index, filter) in listed(Some(&filter)).iter().enumerate() {
        let Some(filter) = cx.read(filter, &[rule]) else {
            continue;
        };
        let Some(filter) = filter.name() else {
            continue;
        };
        if one {
            if filter == b"LZWDecode" {
                cx.fail("6.1.10-1", at_key(Some(id), "Filter"), "LZWDecode filter");
            }
            continue;
        }
        let ok = if filter == b"Crypt" {
            let parms = parms.get(index).and_then(|parms| cx.read(parms, &[rule]));
            let crypt = match parms.as_ref().and_then(Got::dict) {
                Some(parms) => cx.value(parms, b"Name", &[rule]),
                None => None,
            };
            crypt
                .as_ref()
                .and_then(Got::name)
                .is_none_or(|crypt| crypt == b"Identity")
        } else {
            FILTERS.contains(&filter)
        };
        if !ok {
            cx.fail(
                "6.1.7.2-1",
                at_key(Some(id), "Filter"),
                format!("filter {}", text(filter)),
            );
        }
    }
}

/// The name `value` (dereferenced) is not UTF-8: its text goes into `bad`. The weight of a name
/// behind a reference comes from the budget; when it ran out — `false` and 6.1.8-1 'unchecked'.
fn utf8(cx: &mut Ctx<'_>, value: &Object, bad: &mut Vec<String>) -> bool {
    let Some(got) = cx.read(value, &["6.1.8-1"]) else {
        return true;
    };
    let Some(name) = got.name() else {
        return true;
    };
    if !cx.charge(&got, &["6.1.8-1"], "names") {
        return false;
    }
    if std::str::from_utf8(name).is_err() {
        bad.push(text(name));
    }
    true
}

/// 6.1.8-1: the names of fonts, of Separation and DeviceN colourants, of structure types are UTF-8.
/// The names and the flags (`/Type`, the space family) are dereferenced.
fn unicode_names(cx: &mut Ctx<'_>, id: ObjId, root: &Object) {
    const RULE: [&str; 1] = ["6.1.8-1"];
    let mut bad: Vec<String> = Vec::new();
    let mut stack = vec![root];
    while let Some(item) = stack.pop() {
        match item {
            Object::Array(items) => {
                let family = items.first().and_then(|first| cx.read(first, &RULE));
                match (family.as_ref().and_then(Got::name), items.get(1)) {
                    (Some(b"Separation"), Some(colorant)) => {
                        if !utf8(cx, colorant, &mut bad) {
                            return;
                        }
                    }
                    (Some(b"DeviceN"), Some(colorants)) => {
                        let Some(colorants) = cx.read(colorants, &RULE) else {
                            continue;
                        };
                        if !cx.charge(&colorants, &RULE, "DeviceN colourants") {
                            return;
                        }
                        for colorant in colorants.array().unwrap_or_default() {
                            if !utf8(cx, colorant, &mut bad) {
                                return;
                            }
                        }
                    }
                    _ => {}
                }
                stack.extend(items.iter());
            }
            Object::Dict(dict) => {
                let kind = cx.value(dict, b"Type", &RULE);
                let key: Option<&[u8]> = match kind.as_ref().and_then(Got::name) {
                    Some(b"Font") => Some(b"BaseFont"),
                    Some(b"FontDescriptor") => Some(b"FontName"),
                    Some(b"StructElem") => Some(b"S"),
                    _ => None,
                };
                if let Some(value) = key.and_then(|key| dict.get(key))
                    && !utf8(cx, value, &mut bad)
                {
                    return;
                }
                stack.extend(dict.iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
    for value in bad {
        cx.fail(
            "6.1.8-1",
            at(Some(id)),
            format!("name '{value}' is not UTF-8"),
        );
    }
}
