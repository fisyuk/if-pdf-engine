//! The weight of the dictionaries that the joined file holds again at every place after the
//! first: a small file may name one large annotation thousands of times. The transfer has its own
//! bound for pages and annotations; this one is lower and counts the field nodes too, which the
//! transfer does not see.
use std::collections::BTreeMap;

use ifpdf_model::{Dict, Document, Error, ErrorKind, ObjId, Object, Step};

use super::fields::Source;

/// The bytes of an item in the edit memory of the store.
const ITEM: u64 = 64;

/// Refuse the pages `numbers` of `doc` if the repeats weigh over `bound` bytes. What stands once
/// weighs nothing.
pub(crate) fn weigh(
    doc: &Document,
    numbers: &[usize],
    source: &Source,
    bound: usize,
) -> Result<(), Error> {
    let mut total = 0u64;
    let mut add = |weight: u64, places: usize| {
        total = total.saturating_add(weight.saturating_mul(places as u64));
        if total > bound as u64 {
            return Err(Error::new(
                ErrorKind::Limit,
                format!(
                    "the repeated annotations, pages and fields of the input take more than \
                     {bound} bytes in the joined file"
                ),
            ));
        }
        Ok(())
    };
    // The places of each page object; a page without one is known by its number.
    let mut places: BTreeMap<(Option<ObjId>, usize), (usize, usize)> = BTreeMap::new();
    for &n in numbers {
        let Some(page) = doc.page(n) else { continue };
        let page = page?;
        let key = (page.id(), if page.id().is_some() { 0 } else { n });
        let known = places.entry(key).or_insert((n, 0));
        known.1 += 1;
        if known.1 > 1 || page.id().is_none() {
            add(weight(page.dict()), 1)?;
        }
    }
    let mut pages: Vec<(usize, usize)> = places.into_values().collect();
    // The most repeated first: a field node is copied once for each k of its pages.
    pages.sort_by_key(|(n, count)| (std::cmp::Reverse(*count), *n));
    let mut known: BTreeMap<(ObjId, Vec<Step>), u64> = BTreeMap::new();
    let mut above = std::collections::BTreeSet::new();
    for (n, count) in pages {
        let Some(page) = doc.page(n) else { continue };
        for annotation in page?.annotations()?.value {
            let key = (annotation.value.holder(), annotation.value.path().to_vec());
            match known.get(&key) {
                Some(weight) => add(*weight, count)?,
                None => {
                    let title = annotation.id.map_or(0, |id| source.title(id));
                    let weight = weight(annotation.dict()) + title;
                    known.insert(key, weight);
                    add(weight, count - 1)?;
                }
            }
            if count > 1 {
                let mut at = annotation.id.and_then(|id| source.parent(id));
                while let Some(id) = at
                    && above.insert(id)
                {
                    let node = super::names::dict(doc, Some(&Object::Ref(id)))?;
                    let node = node.as_ref().map_or(0, weight);
                    add(node + source.title(id), count - 1)?;
                    at = source.parent(id);
                }
            }
        }
    }
    Ok(())
}

/// The items of the dictionary by the store's estimate, and the bytes of its strings.
fn weight(dict: &Dict) -> u64 {
    let mut total = ITEM;
    let mut stack: Vec<&Object> = dict.iter().map(|(_, value)| value).collect();
    while let Some(value) = stack.pop() {
        total += ITEM;
        match value {
            Object::Array(items) => stack.extend(items),
            Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
            Object::Str(s) => total += s.len() as u64,
            _ => {}
        }
    }
    total
}
