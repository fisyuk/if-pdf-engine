//! Named destinations of the later rising runs of the first input (the later inputs are settled by
//! `join`): the `/Dest` of an annotation and the `/D` of a GoTo action (`/A`, the additional
//! actions `/AA` of an annotation and a page — §12.6.3) with a name or a string are expanded to an
//! explicit destination by the catalog's `/Dests` and the tree `/Names /Dests` of their own input
//! (ISO 32000-2 §12.3.2.4, §7.9.6) before `Transfer::pages`: the name trees of the output come from
//! the first input, and a name of the second would point to its pages. gs expands the same way
//! (`/Dest (n3)` → `/Dest [page 3 /Fit]`). The explicit destination is then carried by `Transfer`
//! (a page outside the selection — `null`). No such name — the key is removed (`null` equals
//! absence, §7.3.7), like a reference to a removed page (`links`).
//!

use std::collections::BTreeSet;

use ifpdf_model::{Dict, Document, Error, Name, ObjId, Object, Put};

use super::join::names::Names;

/// An indirect object in the walk queue.
#[derive(Debug, Clone, Copy)]
enum Queued {
    /// An action.
    Action(ObjId),
    /// The additional actions dictionary `/AA`: the value of every key is an action.
    Triggers(ObjId),
}

/// Result: expanded and removed (the name is not in the input).
#[derive(Debug, Default)]
pub struct Expanded {
    pub found: usize,
    pub missing: usize,
}

/// The walk of the first input's later runs: the names of the document and the rules below.
struct Links(Names);

impl Links {
    /// The destination `key` of the dictionary `dict` — made explicit if it is a named one.
    fn resolve(
        &mut self,
        doc: &Document,
        dict: &Dict,
        key: &[u8],
        out: &mut Option<Dict>,
        done: &mut Expanded,
    ) -> Result<(), Error> {
        let Some(named @ (Object::Name(_) | Object::Str(_))) = dict.get(key) else {
            return Ok(());
        };
        let target = self.0.head(doc, named)?.map(Object::Array);
        let d = out.get_or_insert_with(|| dict.clone());
        match target {
            Some(explicit) => {
                d.insert(Name::new(key), explicit);
                done.found += 1;
            }
            None => {
                d.remove(key);
                done.missing += 1;
            }
        }
        Ok(())
    }

    /// An annotation: `/Dest`, the action `/A` and `/AA` (indirect ones go to the queue); `None` —
    /// without replacements.
    fn annot(
        &mut self,
        doc: &Document,
        dict: &Dict,
        queue: &mut Vec<Queued>,
        done: &mut Expanded,
    ) -> Result<Option<Dict>, Error> {
        let mut out = None;
        self.resolve(doc, dict, b"Dest", &mut out, done)?;
        match dict.get(b"A") {
            Some(Object::Ref(id)) => queue.push(Queued::Action(*id)),
            Some(Object::Dict(action)) => {
                if let Some(new) = self.action(doc, action, queue, done)? {
                    out.get_or_insert_with(|| dict.clone())
                        .insert(Name::new("A"), Object::Dict(new));
                }
            }
            _ => {}
        }
        self.additional(doc, dict, &mut out, queue, done)?;
        Ok(out)
    }

    /// The `/AA` of the dictionary `dict` (annotation or page): a direct one goes to `out`, an
    /// indirect one to the queue.
    fn additional(
        &mut self,
        doc: &Document,
        dict: &Dict,
        out: &mut Option<Dict>,
        queue: &mut Vec<Queued>,
        done: &mut Expanded,
    ) -> Result<(), Error> {
        match dict.get(b"AA") {
            Some(Object::Ref(id)) => queue.push(Queued::Triggers(*id)),
            Some(Object::Dict(triggers)) => {
                if let Some(new) = self.triggers(doc, triggers, queue, done)? {
                    out.get_or_insert_with(|| dict.clone())
                        .insert(Name::new("AA"), Object::Dict(new));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The `/AA` dictionary: each value is an action (an indirect one goes to the queue); `None` —
    /// without replacements.
    fn triggers(
        &mut self,
        doc: &Document,
        triggers: &Dict,
        queue: &mut Vec<Queued>,
        done: &mut Expanded,
    ) -> Result<Option<Dict>, Error> {
        let mut out: Option<Dict> = None;
        for (key, value) in triggers.iter() {
            match value {
                Object::Ref(id) => queue.push(Queued::Action(*id)),
                Object::Dict(action) => {
                    if let Some(new) = self.action(doc, action, queue, done)? {
                        out.get_or_insert_with(|| triggers.clone())
                            .insert(key.clone(), Object::Dict(new));
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// An action: `/D` of GoTo and the `/Next` chain (indirect ones go to the queue; direct ones
    /// nested no deeper than the parse value limit); `None` — without replacements.
    fn action(
        &mut self,
        doc: &Document,
        action: &Dict,
        queue: &mut Vec<Queued>,
        done: &mut Expanded,
    ) -> Result<Option<Dict>, Error> {
        let mut out = None;
        if action.get(b"S").and_then(Object::as_name) == Some(b"GoTo") {
            self.resolve(doc, action, b"D", &mut out, done)?;
        }
        let next = match action.get(b"Next") {
            Some(Object::Ref(id)) => {
                queue.push(Queued::Action(*id));
                None
            }
            Some(Object::Dict(next)) => self.action(doc, next, queue, done)?.map(Object::Dict),
            Some(Object::Array(items)) => {
                let mut changed = false;
                let mut new = items.clone();
                for (slot, item) in new.iter_mut().zip(items) {
                    match item {
                        Object::Ref(id) => queue.push(Queued::Action(*id)),
                        Object::Dict(next) => {
                            if let Some(d) = self.action(doc, next, queue, done)? {
                                *slot = Object::Dict(d);
                                changed = true;
                            }
                        }
                        _ => {}
                    }
                }
                changed.then_some(Object::Array(new))
            }
            _ => None,
        };
        if let Some(next) = next {
            out.get_or_insert_with(|| action.clone())
                .insert(Name::new("Next"), next);
        }
        Ok(out)
    }
}

/// The object by number, if it is a dictionary.
fn dict_at(doc: &Document, id: ObjId) -> Result<Option<Dict>, Error> {
    Ok(match doc.value(id)?.and_then(|v| v.object().cloned()) {
        Some(Object::Dict(d)) => Some(d),
        _ => None,
    })
}

/// Expand the named destinations of the annotations and the `/AA` of the pages `pages`. Direct
/// annotations and the `/AA` of a direct page dictionary in `/Kids` (outside ISO 32000-2 §7.7.3.2)
/// are not edited.
pub fn expand(doc: &mut Document, pages: &[u32]) -> Result<Expanded, Error> {
    let mut names = Links(Names::new(doc)?);
    let mut done = Expanded::default();
    let mut edits: Vec<(ObjId, Object)> = Vec::new();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut queue: Vec<Queued> = Vec::new();
    let numbers: BTreeSet<u32> = pages.iter().copied().collect();
    for number in numbers {
        let Some(page) = doc.page(number as usize) else {
            continue;
        };
        let page = page?;
        // A new page dictionary: `/Annots` in it or `/AA`.
        let mut page_out: Option<Dict> = None;
        // `/Annots` is an array in the page dictionary or an indirect array.
        let annots = match page.dict().get(b"Annots") {
            Some(Object::Ref(id)) => match doc.value(*id)?.and_then(|v| v.object().cloned()) {
                Some(Object::Array(items)) => Some((Some(*id), items)),
                _ => None,
            },
            Some(Object::Array(items)) => Some((None, items.clone())),
            _ => None,
        };
        if let Some((holder, items)) = annots {
            let mut new = items.clone();
            let mut changed = false;
            for (slot, item) in new.iter_mut().zip(&items) {
                match item {
                    Object::Ref(id) => {
                        if !seen.insert(*id) {
                            continue;
                        }
                        if let Some(dict) = dict_at(doc, *id)?
                            && let Some(d) = names.annot(doc, &dict, &mut queue, &mut done)?
                        {
                            edits.push((*id, Object::Dict(d)));
                        }
                    }
                    Object::Dict(dict) => {
                        if let Some(d) = names.annot(doc, dict, &mut queue, &mut done)? {
                            *slot = Object::Dict(d);
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
            if changed {
                match holder {
                    Some(id) => edits.push((id, Object::Array(new))),
                    None => {
                        page_out
                            .get_or_insert_with(|| page.dict().clone())
                            .insert(Name::new("Annots"), Object::Array(new));
                    }
                }
            }
        }
        names.additional(doc, page.dict(), &mut page_out, &mut queue, &mut done)?;
        if let (Some(dict), Some(id)) = (page_out, page.id()) {
            edits.push((id, Object::Dict(dict)));
        }
    }
    while let Some(item) = queue.pop() {
        let (Queued::Action(id) | Queued::Triggers(id)) = item;
        if !seen.insert(id) {
            continue;
        }
        let Some(dict) = dict_at(doc, id)? else {
            continue;
        };
        let new = match item {
            Queued::Action(_) => names.action(doc, &dict, &mut queue, &mut done)?,
            Queued::Triggers(_) => names.triggers(doc, &dict, &mut queue, &mut done)?,
        };
        if let Some(d) = new {
            edits.push((id, Object::Dict(d)));
        }
    }
    if !edits.is_empty() {
        doc.batch(|batch| {
            for (id, object) in edits {
                batch.put(id, Put::Object(object))?;
            }
            Ok(())
        })?;
    }
    Ok(done)
}
