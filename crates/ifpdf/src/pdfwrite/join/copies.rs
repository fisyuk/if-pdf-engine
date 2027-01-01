//! The weight of the dictionaries that the joined file holds again at every place after the
//! first: a small file may name one large annotation thousands of times. The transfer has its own
//! bound for pages and annotations; this one is lower and counts the field nodes too, which the
//! transfer does not see.
use std::collections::BTreeMap;

use ifpdf_model::{Dict, Document, Error, ErrorKind, ObjId, Object};

use super::fields::Source;
use super::names;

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
        let Some(page) = doc.page_value(n) else {
            continue;
        };
        let page = page?;
        let key = (page.id(), if page.id().is_some() { 0 } else { n });
        let known = places.entry(key).or_insert((n, 0));
        known.1 += 1;
        if known.1 > 1 || page.id().is_none() {
            add(page.dict().map_or(0, weight), 1)?;
        }
    }
    let mut pages: Vec<(usize, usize)> = places.into_values().collect();
    // The most repeated first: a field node is copied once for each k of its pages.
    pages.sort_by_key(|(n, count)| (std::cmp::Reverse(*count), *n));
    let mut known: BTreeMap<Place, u64> = BTreeMap::new();
    let mut above = std::collections::BTreeSet::new();
    for (n, count) in pages {
        for (place, item) in annotations(doc, n)? {
            let id = match place {
                Place::Object(id) => Some(id),
                Place::Item(..) => None,
            };
            match known.get(&place) {
                Some(weight) => add(*weight, count)?,
                None => {
                    let title = id.map_or(0, |id| source.title(id));
                    let own = names::look(doc, Some(&item), |item| item.as_dict().map(weight));
                    let weight = own?.flatten().unwrap_or(0) + title;
                    known.insert(place, weight);
                    add(weight, count - 1)?;
                }
            }
            if count > 1 {
                let mut at = id.and_then(|id| source.parent(id));
                while let Some(id) = at
                    && above.insert(id)
                {
                    let node = names::dict(doc, Some(&Object::Ref(id)))?;
                    let node = node.as_ref().map_or(0, weight);
                    add(node + source.title(id), count - 1)?;
                    at = source.parent(id);
                }
            }
        }
    }
    Ok(())
}

/// Where an annotation dictionary stands: an object, or an item of an array, which is an object or
/// that of the page with the number.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum Place {
    Object(ObjId),
    Item(Result<ObjId, usize>, usize),
}

/// The items of `/Annots` of page `n`; one that is no annotation is not refused, for a page of the
/// output document may have it.
fn annotations(doc: &Document, n: usize) -> Result<Vec<(Place, Object)>, Error> {
    let Some(page) = doc.page_value(n).transpose()? else {
        return Ok(Vec::new());
    };
    let Some(annots) = page.dict().and_then(|page| page.get(b"Annots")) else {
        return Ok(Vec::new());
    };
    let array = names::end(doc, annots)?.or(page.id()).ok_or(n);
    let items = names::look(doc, Some(annots), |annots| match annots {
        Object::Array(items) => items.clone(),
        _ => Vec::new(),
    })?;
    let items = items.unwrap_or_default().into_iter().enumerate();
    items
        .map(|(at, item)| {
            let place = match names::end(doc, &item)? {
                Some(id) => Place::Object(id),
                None => Place::Item(array, at),
            };
            Ok((place, item))
        })
        .collect()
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
