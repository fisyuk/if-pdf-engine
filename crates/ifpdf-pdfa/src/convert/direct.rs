//! Direct annotations in `/Annots`. ISO 32000-2, Table 31 wants indirect references there; a direct
//! dictionary stays as it is unless the plan edits or removes it. The steps name an annotation by
//! its object, so such an annotation is **lifted** right after the plan: it becomes an object, its
//! entry of the array the reference.
//!
//! The check names a key of a direct annotation by the object that holds the array and the way
//! (`Annots[2]/AP` in the page, `[2]/AP` in an array object). The plan gives the annotation a stand-in
//! number the document does not use and names the key by it; [`lift`] adds the objects, and the
//! numbers of the plan change to theirs. A refusal of the plan leaves the document as it was.
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_conform::{Error, Place};
use ifpdf_cos::{Body, Dict, Name, ObjId, Object, Parsed, Put};
use ifpdf_model::{Batch, Document};

use super::removals::dict_of;
use crate::chain;

/// A direct annotation: the object that holds the `/Annots` array, whether the array stands in it as
/// the `/Annots` of a page or is the object, and the index in the array.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Entry {
    pub holder: ObjId,
    pub page: bool,
    pub index: usize,
}

/// The entries of the `/Annots` array in `held`: of a page (`page`) or the object itself.
fn entries(held: &Parsed, page: bool) -> &[Object] {
    match &held.body {
        Body::Object(Object::Array(items)) if !page => items,
        Body::Object(Object::Dict(dict)) if page => match dict.get(b"Annots") {
            Some(Object::Array(items)) => items,
            _ => &[],
        },
        _ => &[],
    }
}

/// The direct annotations the plan names, by their stand-in numbers.
#[derive(Debug, Default)]
pub(crate) struct Directs {
    ids: BTreeMap<Entry, ObjId>,
    entries: BTreeMap<ObjId, Entry>,
}

impl Directs {
    /// The stand-in number of `entry`; `None` — it is no direct annotation, or no number is left.
    pub(crate) fn add(&mut self, doc: &Document, entry: Entry) -> Option<ObjId> {
        if let Some(id) = self.ids.get(&entry) {
            return Some(*id);
        }
        let held = doc.get(entry.holder).ok()??;
        entries(&held, entry.page).get(entry.index)?.as_dict()?;
        let used = u32::try_from(self.ids.len()).ok()?;
        let num = doc.store().next_id().num.checked_add(used)?;
        let id = ObjId { num, r#gen: 0 };
        self.ids.insert(entry, id);
        self.entries.insert(id, entry);
        Some(id)
    }

    /// `place`, or where it is a key of a direct annotation, that key of its stand-in number.
    pub(crate) fn place<'p>(&mut self, doc: &Document, place: &'p Place) -> Cow<'p, Place> {
        let named = || {
            let key = place.key.as_deref()?;
            let (page, rest) = match key.strip_prefix("Annots[") {
                Some(rest) => (true, rest),
                None => (false, key.strip_prefix('[')?),
            };
            let (index, key) = rest.split_once("]/")?;
            let entry = Entry {
                holder: place.object?,
                page,
                index: index.parse().ok()?,
            };
            Some((entry, key.to_owned()))
        };
        match named().and_then(|(entry, key)| Some((self.add(doc, entry)?, key))) {
            Some((id, key)) => Cow::Owned(Place {
                object: Some(id),
                key: Some(key),
                ..place.clone()
            }),
            None => Cow::Borrowed(place),
        }
    }

    /// Whether `id` is a stand-in number.
    pub(crate) fn holds(&self, id: ObjId) -> bool {
        self.entries.contains_key(&id)
    }

    /// The stand-in number of `entry`, if it has one.
    pub(crate) fn id(&self, entry: Entry) -> Option<ObjId> {
        self.ids.get(&entry).copied()
    }

    /// The entry of the stand-in number `id`.
    pub(crate) fn entry(&self, id: ObjId) -> Option<Entry> {
        self.entries.get(&id).copied()
    }

    /// `read` of the dictionary of `id`, an object (a stream's dictionary for a stream) or a stand-in
    /// number.
    pub(crate) fn with<T>(
        &self,
        doc: &Document,
        id: ObjId,
        read: impl FnOnce(&Dict) -> T,
    ) -> Option<T> {
        match self.entry(id) {
            Some(entry) => {
                let held = doc.get(entry.holder).ok()??;
                let annotation = entries(&held, entry.page).get(entry.index)?.as_dict()?;
                Some(read(annotation))
            }
            None => {
                let held = doc.get(id).ok()??;
                Some(read(dict_of(&held)?))
            }
        }
    }
}

/// Calls `found` with each direct annotation of the pages, an array of many pages once.
pub(crate) fn each(doc: &Document, found: &mut dyn FnMut(Entry, &Dict)) {
    let mut seen = BTreeSet::new();
    for number in 1..=doc.page_count() {
        let Some(Ok(read)) = doc.page(number) else {
            continue;
        };
        let holder = match read.dict().get(b"Annots") {
            Some(Object::Array(_)) => read.id().map(|id| (id, true)),
            Some(list @ Object::Ref(_)) => chain::id(doc, list).map(|id| (id, false)),
            _ => None,
        };
        let Some((holder, page)) = holder.filter(|(id, _)| seen.insert(*id)) else {
            continue;
        };
        let Ok(Some(held)) = doc.get(holder) else {
            continue;
        };
        for (index, item) in entries(&held, page).iter().enumerate() {
            if let Object::Dict(annotation) = item {
                let entry = Entry {
                    holder,
                    page,
                    index,
                };
                found(entry, annotation);
            }
        }
    }
}

/// Whether object `id` holds dictionaries with `/EF` and each stands in a direct `FileAttachment`
/// annotation of its array: those annotations. A finding of such a dictionary names the object alone,
/// so one elsewhere in it leaves the finding to nobody (`None`).
pub(crate) fn attachments(doc: &Document, id: ObjId) -> Option<Vec<Entry>> {
    fn embeds(value: &Object) -> bool {
        let mut stack = vec![value];
        while let Some(value) = stack.pop() {
            match value {
                Object::Array(items) => stack.extend(items),
                Object::Dict(dict) => {
                    if !matches!(dict.get(b"EF"), None | Some(Object::Null)) {
                        return true;
                    }
                    stack.extend(dict.iter().map(|(_, value)| value));
                }
                _ => {}
            }
        }
        false
    }
    let held = doc.get(id).ok()??;
    let page = match &held.body {
        Body::Object(Object::Dict(dict)) => {
            let own = dict.contains_key(b"EF");
            let mut others = dict.iter().filter(|(key, value)| {
                key.as_bytes() != b"Annots" || !matches!(value, Object::Array(_))
            });
            if own || others.any(|(_, value)| embeds(value)) {
                return None;
            }
            true
        }
        Body::Object(Object::Array(_)) => false,
        _ => return None,
    };
    let mut found = Vec::new();
    for (index, item) in entries(&held, page).iter().enumerate() {
        if !embeds(item) {
            continue;
        }
        let kind = item.as_dict()?.get(b"Subtype")?;
        if chain::object(doc, kind)?.as_name() != Some(b"FileAttachment".as_slice()) {
            return None;
        }
        found.push(Entry {
            holder: id,
            page,
            index,
        });
    }
    (!found.is_empty()).then_some(found)
}

/// Make the annotations `wanted` objects, each array edited once; the object of each stand-in number.
pub(crate) fn lift(
    batch: &mut Batch<'_>,
    directs: &Directs,
    wanted: &BTreeSet<ObjId>,
) -> Result<BTreeMap<ObjId, ObjId>, Error> {
    let mut holders: BTreeMap<(ObjId, bool), Vec<(usize, ObjId)>> = BTreeMap::new();
    for id in wanted {
        if let Some(entry) = directs.entry(*id) {
            let list = holders.entry((entry.holder, entry.page)).or_default();
            list.push((entry.index, *id));
        }
    }
    let mut lifted = BTreeMap::new();
    for ((holder, page), list) in holders {
        let Some(held) = batch.get(holder)? else {
            continue;
        };
        let mut references = Vec::new();
        for (index, id) in list {
            if let Some(annotation @ Object::Dict(_)) = entries(&held, page).get(index) {
                let object = batch.add(Put::Object(annotation.clone()))?;
                references.push((index, object));
                lifted.insert(id, object);
            }
        }
        drop(held);
        if references.is_empty() {
            continue;
        }
        batch.edit(holder, |put| {
            match put {
                Put::Object(Object::Array(items)) if !page => refer(items, &references),
                Put::Object(Object::Dict(dict)) if page => {
                    // Taken out and put back, not copied.
                    if let Some(Object::Array(mut items)) =
                        dict.insert(Name::new(*b"Annots"), Object::Null)
                    {
                        refer(&mut items, &references);
                        dict.insert(Name::new(*b"Annots"), Object::Array(items));
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
    }
    Ok(lifted)
}

/// Put the references in the entries of `items`.
fn refer(items: &mut [Object], references: &[(usize, ObjId)]) {
    for (index, object) in references {
        if let Some(item) = items.get_mut(*index) {
            *item = Object::Ref(*object);
        }
    }
}
