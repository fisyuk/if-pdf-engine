//! References to removed pages (measurement P2, step 0, conclusion 1): after the page selection a
//! reference to a removed page in objects reachable from the trailer not through the removed page
//! itself is `null`, so `strip_unreachable` removes the page and its content. The rule is the same
//! as for page transfer (`Transfer::pages`): a `/Dest` or `/D` destination array with a reference
//! to a removed page is `null` as a whole; a dictionary key with a `null` value is removed (ISO
//! 32000-2 §7.3.7: `null` equals the absence of a key); an array element is `null`.
//!

use std::collections::BTreeSet;

use ifpdf_model::{Body, Dict, Document, Error, ObjId, Object, Put};

/// Replace references to the pages `removed` in reachable objects; the result is the number of
/// replacements.
pub fn drop_refs(doc: &mut Document, removed: &BTreeSet<ObjId>) -> Result<usize, Error> {
    doc.batch(|batch| {
        let mut count = 0usize;
        let mut objects: Vec<(ObjId, Object)> = Vec::new();
        let mut dicts: Vec<(ObjId, Dict)> = Vec::new();
        {
            let store = batch.store();
            let mut queue: Vec<ObjId> = Vec::new();
            refs(&Object::Dict(store.trailer().clone()), &mut queue);
            let mut seen: BTreeSet<ObjId> = BTreeSet::new();
            while let Some(id) = queue.pop() {
                if removed.contains(&id) || !seen.insert(id) {
                    continue;
                }
                let Some(parsed) = store.get(id)? else {
                    continue;
                };
                match &parsed.body {
                    Body::Object(object) => {
                        refs(object, &mut queue);
                        if let Some(new) = fix(object, removed, &mut count) {
                            objects.push((id, new));
                        }
                    }
                    Body::Stream(stream) => {
                        for (_, value) in stream.dict.iter() {
                            refs(value, &mut queue);
                        }
                        if let Some(new) = fix_dict(&stream.dict, removed, &mut count) {
                            dicts.push((id, new));
                        }
                    }
                }
            }
        }
        for (id, object) in objects {
            batch.put(id, Put::Object(object))?;
        }
        for (id, dict) in dicts {
            batch.edit(id, |put| {
                if let Put::Stream { dict: old, .. } = put {
                    *old = dict;
                }
                Ok(())
            })?;
        }
        Ok(count)
    })
}

/// References of the value go to the walk queue.
fn refs(object: &Object, queue: &mut Vec<ObjId>) {
    match object {
        Object::Ref(id) => queue.push(*id),
        Object::Array(items) => items.iter().for_each(|item| refs(item, queue)),
        Object::Dict(dict) => dict.iter().for_each(|(_, value)| refs(value, queue)),
        _ => {}
    }
}

fn dead(object: &Object, removed: &BTreeSet<ObjId>) -> bool {
    matches!(object, Object::Ref(id) if removed.contains(id))
}

/// The value with replacement; `None` — no replacements.
fn fix(object: &Object, removed: &BTreeSet<ObjId>, count: &mut usize) -> Option<Object> {
    match object {
        Object::Ref(id) if removed.contains(id) => {
            *count += 1;
            Some(Object::Null)
        }
        Object::Array(items) => {
            let mut changed = false;
            let out = items
                .iter()
                .map(|item| match fix(item, removed, count) {
                    Some(new) => {
                        changed = true;
                        new
                    }
                    None => item.clone(),
                })
                .collect();
            changed.then_some(Object::Array(out))
        }
        Object::Dict(dict) => fix_dict(dict, removed, count).map(Object::Dict),
        _ => None,
    }
}

/// The dictionary with replacement; `None` — no replacements. The order of other keys is as before.
fn fix_dict(dict: &Dict, removed: &BTreeSet<ObjId>, count: &mut usize) -> Option<Dict> {
    let mut out = dict.clone();
    let mut changed = false;
    for (key, value) in dict.iter() {
        let destination = matches!(key.as_bytes(), b"Dest" | b"D")
            && matches!(value, Object::Array(items) if items.iter().any(|i| dead(i, removed)));
        if destination || dead(value, removed) {
            out.remove(key.as_bytes());
            *count += 1;
            changed = true;
        } else if let Some(new) = fix(value, removed, count) {
            out.insert(key.clone(), new);
            changed = true;
        }
    }
    changed.then_some(out)
}
