//! Actions of a type ISO 32000-1 does not define are removed. The `check` judges actions by the ISO
//! 19005 list, so such an action is no finding; a reader of ISO 32000-1 does not perform it, so
//! removing it changes nothing a reader does, and validators with a list of allowed types accept
//! the output. The step runs on every converted file, without a finding.
//!
//! Places: the catalog `/OpenAction` and `/AA`, page `/AA`, annotation `/A` and `/AA`, form field
//! `/AA`, outline item `/A`, and the `/Next` chains under them. An action removed from a chain
//! hands its `/Next` on: a holder key gets the tail (none — the key is removed), a `/Next` array
//! splices it. A tail of several actions at a holder key stays with its action (a key holds one
//! action). Types ISO 19005 bans (`SetState`, `NOP` among them) and named actions outside its four
//! are removed the same way under `Remove` only, when R0 finds one (class `Remove`, row 42; part 1
//! 6.6.1-1, -2; parts 2/3 6.5.1-1, -2): the lists are those of `checks::objects`.
//!
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::Error;
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Put};
use ifpdf_model::{Batch, Document};

use crate::chain::{self, Ends};
use crate::checks::Got;

/// Action types of ISO 32000-1:2008, 12.6.4.1, Table 198
/// (<https://opensource.adobe.com/dc-acrobat-sdk-docs/pdfstandards/PDF32000_2008.pdf>).
const TYPES: [&[u8]; 18] = [
    b"GoTo",
    b"GoToR",
    b"GoToE",
    b"Launch",
    b"Thread",
    b"URI",
    b"Sound",
    b"Movie",
    b"Hide",
    b"Named",
    b"SubmitForm",
    b"ResetForm",
    b"ImportData",
    b"JavaScript",
    b"SetOCGState",
    b"Rendition",
    b"Trans",
    b"GoTo3DView",
];

/// Types ISO 19005-1, 6.6.1 and ISO 19005-2, 6.5.1 ban by name.
const BANNED: [&[u8]; 2] = [b"SetState", b"NOP"];

/// Nodes visited over the whole step (pages, fields, outline items, actions), values of the
/// `/Next` arrays walked and values copied from one list of actions into another.
const STEPS: usize = 1 << 20;
/// Depth of a `/Next` chain walked; deeper tails stay.
const DEPTH: usize = 256;

/// A replacement list for an action value: `None` — unchanged.
type Cleaned = Option<Vec<Object>>;

struct Walk<'b, 'a> {
    batch: &'b mut Batch<'a>,
    /// Outcome by action object; an entry in progress is `None` (a cycle stays).
    memo: BTreeMap<ObjId, Cleaned>,
    changed: BTreeSet<ObjId>,
    steps: usize,
    ends: Ends,
    /// Part number whose banned actions are removed too (class `Remove`).
    banned: Option<u8>,
}

/// Spends a step of [`STEPS`] for each value of `list`, those inside included, before the list is
/// copied: a shared action hands its list to every caller, so a chain doubles it at each level.
/// `false` — the steps are gone.
fn spend_copy(steps: &mut usize, list: &[Object]) -> bool {
    let mut left: Vec<&Object> = list.iter().collect();
    while let Some(value) = left.pop() {
        // A long string or real takes as much to copy as many values; names are shared.
        *steps = steps.saturating_add(match value {
            Object::Str(bytes) => 1 + bytes.len() / 64,
            Object::Real(real) => 1 + real.lexeme().len() / 64,
            _ => 1,
        });
        if *steps > STEPS {
            return false;
        }
        match value {
            Object::Array(items) => left.extend(items),
            Object::Dict(dict) => left.extend(dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    true
}

fn unknown(kind: Option<&[u8]>) -> bool {
    kind.is_some_and(|kind| !TYPES.contains(&kind) && !BANNED.contains(&kind))
}

/// An action ISO 19005 part `number` bans by type, or a named action (`name`) outside its four.
fn banned(kind: Option<&[u8]>, name: Option<&[u8]>, number: u8) -> bool {
    use crate::checks::objects::{BANNED_1, BANNED_2, NAMED};
    let list: &[&[u8]] = if number == 1 { &BANNED_1 } else { &BANNED_2 };
    match kind {
        Some(b"Named") => name.is_none_or(|name| !NAMED.contains(&name)),
        Some(kind) => list.contains(&kind),
        None => false,
    }
}

impl Walk<'_, '_> {
    fn spend(&mut self) -> bool {
        self.steps += 1;
        self.steps <= STEPS
    }

    fn get(&self, id: ObjId) -> Result<Option<Object>, Error> {
        let held = self.ends.get(self.batch.store(), id)?;
        Ok(held.and_then(|(_, parsed)| match &parsed.body {
            Body::Object(object) => Some(object.clone()),
            Body::Stream(_) => None,
        }))
    }

    /// The number of the object `value` stands for: what an edit is put under.
    fn id(&self, value: &Object) -> Option<ObjId> {
        self.ends.id(self.batch.store(), value)
    }

    fn dict(&self, object: &Object) -> Result<Option<Dict>, Error> {
        Ok(match object {
            Object::Dict(dict) => Some(dict.clone()),
            Object::Ref(id) => match self.get(*id)? {
                Some(Object::Dict(dict)) => Some(dict),
                _ => None,
            },
            _ => None,
        })
    }

    /// The action `value` with unknown types removed from its chain.
    fn clean(&mut self, value: &Object, depth: usize) -> Result<Cleaned, Error> {
        if depth > DEPTH || !self.spend() {
            return Ok(None);
        }
        let id = self.id(value);
        if let Some(id) = id {
            if let Some(known) = self.memo.get(&id) {
                if let Some(list) = known
                    && !spend_copy(&mut self.steps, list)
                {
                    return Ok(None);
                }
                return Ok(known.clone());
            }
            self.memo.insert(id, None);
        }
        let Some(mut dict) = self.dict(value)? else {
            return Ok(None);
        };
        // The tail as a list, and whether it changed.
        let next = dict.get(b"Next").cloned();
        let (tail, changed) = match &next {
            None => (Vec::new(), false),
            Some(next) => {
                let items = match next {
                    Object::Array(items) => Some(items.clone()),
                    Object::Ref(array) => match self.get(*array)? {
                        Some(Object::Array(items)) => Some(items),
                        _ => None,
                    },
                    _ => None,
                };
                match items {
                    Some(items) => {
                        // This level holds its copy of the array while it walks the items.
                        if !spend_copy(&mut self.steps, &items) {
                            return Ok(None);
                        }
                        let mut out = Vec::new();
                        let mut changed = false;
                        for item in &items {
                            match self.clean(item, depth + 1)? {
                                Some(list) => {
                                    changed = true;
                                    if !spend_copy(&mut self.steps, &list) {
                                        return Ok(None);
                                    }
                                    out.extend(list);
                                }
                                None => {
                                    if !spend_copy(&mut self.steps, std::slice::from_ref(item)) {
                                        return Ok(None);
                                    }
                                    out.push(item.clone());
                                }
                            }
                        }
                        (out, changed)
                    }
                    None => match self.clean(next, depth + 1)? {
                        Some(list) => (list, true),
                        None => (vec![next.clone()], false),
                    },
                }
            }
        };
        let name = |key: &[u8]| self.ends.read(self.batch.store(), dict.get(key)?);
        let (kind, named) = (name(b"S"), name(b"N"));
        let kind = kind.as_ref().and_then(Got::name);
        let named = named.as_ref().and_then(Got::name);
        let is_banned = |number| banned(kind, named, number);
        let outcome = if unknown(kind) || self.banned.is_some_and(is_banned) {
            Some(tail)
        } else if changed {
            match tail.len() {
                0 => {
                    dict.remove(b"Next");
                }
                1 => {
                    let only = tail.into_iter().next().unwrap_or(Object::Null);
                    dict.insert(Name::new("Next"), only);
                }
                _ => {
                    dict.insert(Name::new("Next"), Object::Array(tail));
                }
            }
            match id {
                Some(id) => {
                    self.batch.put(id, Put::Object(Object::Dict(dict)))?;
                    self.changed.insert(id);
                    None
                }
                None => Some(vec![Object::Dict(dict)]),
            }
        } else {
            None
        };
        if let Some(id) = id {
            if let Some(list) = &outcome
                && !spend_copy(&mut self.steps, list)
            {
                return Ok(None);
            }
            self.memo.insert(id, outcome.clone());
        }
        Ok(outcome)
    }

    /// `holder` (a dictionary) with the action at `key` cleaned; whether it changed.
    fn place(&mut self, holder: &mut Dict, key: &Name) -> Result<bool, Error> {
        let Some(value) = holder.get(key.as_bytes()).cloned() else {
            return Ok(false);
        };
        if matches!(value, Object::Array(_)) {
            // `/OpenAction` as a destination.
            return Ok(false);
        }
        match self.clean(&value, 0)? {
            None => Ok(false),
            Some(list) if list.is_empty() => {
                holder.remove(key.as_bytes());
                Ok(true)
            }
            Some(list) if list.len() == 1 => {
                let only = list.into_iter().next().unwrap_or(Object::Null);
                holder.insert(key.clone(), only);
                Ok(true)
            }
            // A key holds one action: the unknown one stays with its tail.
            Some(_) => Ok(false),
        }
    }

    /// `/AA` of `holder`: a direct dictionary is cleaned in `holder`, an indirect one in
    /// place; whether `holder` changed.
    fn additional(&mut self, holder: &mut Dict) -> Result<bool, Error> {
        match holder.get(b"AA").cloned() {
            Some(Object::Dict(mut aa)) => {
                let changed = self.every(&mut aa)?;
                if changed {
                    holder.insert(Name::new("AA"), Object::Dict(aa));
                }
                Ok(changed)
            }
            Some(value @ Object::Ref(_)) => {
                if self.spend()
                    && let Some(id) = self.id(&value)
                    && let Some(Object::Dict(mut aa)) = self.get(id)?
                    && self.every(&mut aa)?
                {
                    self.batch.put(id, Put::Object(Object::Dict(aa)))?;
                    self.changed.insert(id);
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    /// Every value of an `/AA` dictionary cleaned; whether it changed.
    fn every(&mut self, aa: &mut Dict) -> Result<bool, Error> {
        let keys: Vec<Name> = aa.iter().map(|(key, _)| key.clone()).collect();
        let mut changed = false;
        for key in &keys {
            changed |= self.place(aa, key)?;
        }
        Ok(changed)
    }

    /// Clean the indirect dictionary `id`: the actions at `keys` and its `/AA` if `aa`.
    fn object(&mut self, id: ObjId, keys: &[&str], aa: bool) -> Result<(), Error> {
        if !self.spend() {
            return Ok(());
        }
        let Some(Object::Dict(mut dict)) = self.get(id)? else {
            return Ok(());
        };
        let mut changed = false;
        for key in keys {
            changed |= self.place(&mut dict, &Name::new(*key))?;
        }
        if aa {
            changed |= self.additional(&mut dict)?;
        }
        if changed {
            self.batch.put(id, Put::Object(Object::Dict(dict)))?;
            self.changed.insert(id);
        }
        Ok(())
    }

    /// Items of an array value (direct or by reference).
    fn items(&self, value: Option<&Object>) -> Result<Vec<Object>, Error> {
        Ok(match value {
            Some(Object::Array(items)) => items.clone(),
            Some(Object::Ref(id)) => match self.get(*id)? {
                Some(Object::Array(items)) => items,
                _ => Vec::new(),
            },
            _ => Vec::new(),
        })
    }
}

/// Whether an action of the direct annotation `annotation` (`/A`, `/AA`, their `/Next`) is one part
/// `number` bans: the walk edits the annotations that are objects, so this one is made one.
pub(crate) fn bans(doc: &Document, annotation: &Dict, number: u8) -> bool {
    let mut stack: Vec<Object> = annotation.get(b"A").into_iter().cloned().collect();
    let triggers = annotation.get(b"AA").and_then(|aa| chain::read(doc, aa));
    if let Some(aa) = triggers.as_ref().and_then(Got::dict) {
        stack.extend(aa.iter().map(|(_, value)| value.clone()));
    }
    let mut seen = BTreeSet::new();
    let mut steps = 0;
    while let Some(value) = stack.pop() {
        steps += 1;
        if steps > DEPTH * DEPTH {
            // The walk asks again.
            return true;
        }
        if value.as_ref_id().is_some_and(|id| !seen.insert(id)) {
            continue;
        }
        let held = chain::read(doc, &value);
        match held.as_ref().and_then(Got::object) {
            Some(Object::Array(items)) => stack.extend(items.iter().cloned()),
            Some(Object::Dict(action)) => {
                let name = |key: &[u8]| chain::read(doc, action.get(key)?);
                let (kind, named) = (name(b"S"), name(b"N"));
                let kind = kind.as_ref().and_then(Got::name);
                if banned(kind, named.as_ref().and_then(Got::name), number) {
                    return true;
                }
                stack.extend(action.get(b"Next").cloned());
            }
            _ => {}
        }
    }
    false
}

/// Remove the actions of unknown type, and with `banned` those part `banned` bans;
/// returns the objects changed.
pub(crate) fn run(
    batch: &mut Batch<'_>,
    pages: &[ObjId],
    banned: Option<u8>,
) -> Result<Vec<ObjId>, Error> {
    let Some(root) = batch.store().root() else {
        return Ok(Vec::new());
    };
    let mut walk = Walk {
        batch,
        ends: Ends::default(),
        memo: BTreeMap::new(),
        changed: BTreeSet::new(),
        steps: 0,
        banned,
    };
    walk.object(root, &["OpenAction"], true)?;
    let catalog = walk.get(root)?.and_then(|object| match object {
        Object::Dict(dict) => Some(dict),
        _ => None,
    });
    let catalog = catalog.unwrap_or_default();
    for &page in pages {
        walk.object(page, &[], true)?;
        let annotations = match walk.get(page)? {
            Some(Object::Dict(dict)) => walk.items(dict.get(b"Annots"))?,
            _ => continue,
        };
        for annotation in annotations {
            if let Some(id) = walk.id(&annotation) {
                walk.object(id, &["A"], true)?;
            }
        }
    }
    // Form fields and their kids.
    let form = match catalog.get(b"AcroForm") {
        Some(value) => walk.dict(value)?,
        None => None,
    };
    let mut stack: Vec<ObjId> = walk
        .items(form.as_ref().and_then(|form| form.get(b"Fields")))?
        .iter()
        .filter_map(|field| walk.id(field))
        .collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) || !walk.spend() {
            continue;
        }
        walk.object(id, &[], true)?;
        if let Some(Object::Dict(field)) = walk.get(id)? {
            let kids = walk.items(field.get(b"Kids"))?;
            stack.extend(kids.iter().filter_map(|kid| walk.id(kid)));
        }
    }
    // Outline items.
    let outlines = match catalog.get(b"Outlines") {
        Some(value) => walk.dict(value)?,
        None => None,
    };
    let mut stack: Vec<ObjId> = outlines
        .and_then(|root| root.get(b"First").and_then(|first| walk.id(first)))
        .into_iter()
        .collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) || !walk.spend() {
            continue;
        }
        walk.object(id, &["A"], false)?;
        if let Some(Object::Dict(item)) = walk.get(id)? {
            for key in [&b"First"[..], b"Next"] {
                if let Some(next) = item.get(key).and_then(|next| walk.id(next)) {
                    stack.push(next);
                }
            }
        }
    }
    Ok(walk.changed.into_iter().collect())
}
