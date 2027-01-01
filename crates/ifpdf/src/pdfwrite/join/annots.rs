//! Annotations of a later input that gs leaves out of the output, where the read of the page would
//! refuse the join: one without `/Subtype` (Table 166), and a shown widget without `/FT` or `/T`
//! along its `/Parent` chain. And the places of `/Annots` that go, for the `/A` of the target of
//! an embedded go-to action (Table 205).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Document, Error, Name, ObjId, Object, Purpose, Put};

use super::{Added, Pages, names};

/// What went of the `/Annots` arrays of the selected pages.
#[derive(Default)]
pub(super) struct Gone {
    /// Items without `/Subtype`.
    no_subtype: usize,
    /// Shown widgets without a field.
    no_field: usize,
    /// The widgets among them that are objects: no field carries them.
    pub widgets: BTreeSet<ObjId>,
    /// The items that go by the number of the page, `null` ones among them, ascending.
    places: BTreeMap<usize, Vec<usize>>,
}

impl Gone {
    /// The place in the output of the item `at` of `/Annots` of page `n`; `None`: it goes.
    pub fn place(&self, n: usize, at: usize) -> Option<usize> {
        let Some(gone) = self.places.get(&n) else {
            return Some(at);
        };
        gone.binary_search(&at).err().map(|before| at - before)
    }

    pub fn lines(&self, added: &mut Added) {
        for (what, count) in [
            ("annotations without /Subtype", self.no_subtype),
            (
                "shown widgets without /FT or /T in their field",
                self.no_field,
            ),
        ] {
            if count > 0 {
                added.line("pdf.gs_repair", format!("{what} left out: {count}"));
            }
        }
    }
}

/// What an item of `/Annots` is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Item {
    Null,
    NoSubtype,
    /// A widget without a `/FT` or a `/T` of its own: its field may have them.
    Widget,
    Sound,
}

/// The kind of the item, and its `/Subtype` where that is a reference: many items may lead to one
/// large annotation, which is not cloned.
fn direct(value: &Object) -> (Item, Option<ObjId>) {
    let dict = match value {
        Object::Null => return (Item::Null, None),
        Object::Dict(dict) => dict,
        // A value of another type refuses in the read of the page.
        _ => return (Item::Sound, None),
    };
    let present = |key: &[u8]| {
        dict.get(key)
            .is_some_and(|value| !matches!(value, Object::Null))
    };
    let widget = match present(b"FT") && present(b"T") {
        true => Item::Sound,
        false => Item::Widget,
    };
    match dict.get(b"Subtype") {
        Some(Object::Ref(id)) => (widget, Some(*id)),
        subtype => (by_subtype(subtype, widget), None),
    }
}

/// `widget`: what the annotation is if it is a widget.
fn by_subtype(subtype: Option<&Object>, widget: Item) -> Item {
    match subtype {
        None | Some(Object::Null) => Item::NoSubtype,
        Some(Object::Name(name)) if name.as_bytes() == b"Widget" => widget,
        Some(_) => Item::Sound,
    }
}

fn item(doc: &Document, item: &Object) -> Result<Item, Error> {
    let Some((kind, subtype)) = names::look(doc, Some(item), direct)? else {
        return Ok(match missing(doc, item)? {
            true => Item::Null,
            false => Item::Sound,
        });
    };
    let Some(subtype) = subtype.map(Object::Ref) else {
        return Ok(kind);
    };
    let found = names::look(doc, Some(&subtype), |value| by_subtype(Some(value), kind))?;
    Ok(match found {
        Some(kind) => kind,
        None if missing(doc, &subtype)? => Item::NoSubtype,
        None => Item::Sound,
    })
}

/// The reference leads to no object: a loop and a stream are none of these.
fn missing(doc: &Document, value: &Object) -> Result<bool, Error> {
    let end = names::end(doc, value)?;
    Ok(end
        .map(|id| doc.get(id))
        .transpose()?
        .is_some_and(|value| value.is_none()))
}

/// Take those annotations out of the selected pages of the input's own document.
pub(super) fn take_out(doc: &mut Document, pages: &Pages) -> Result<Gone, Error> {
    let mut out = Gone::default();
    // Pages by the object of a shared array: it is read and mended once.
    let mut shared: BTreeMap<ObjId, usize> = BTreeMap::new();
    for &n in &pages.numbers {
        let Some(page) = doc.page_value(n).transpose()? else {
            continue;
        };
        let id = page.id();
        let annots = page.dict().and_then(|page| page.get(b"Annots"));
        let holder = annots.map(|annots| names::end(doc, annots)).transpose()?;
        let holder = holder.flatten();
        let Some(at) = holder.or(id) else {
            continue;
        };
        if let Some(first) = shared.get(&at) {
            if let Some(places) = out.places.get(first).cloned() {
                out.places.insert(n, places);
            }
            continue;
        }
        shared.insert(at, n);
        let kinds = names::look(doc, annots, |annots| match annots {
            Object::Array(items) => items.iter().map(|i| item(doc, i)).collect(),
            _ => Ok(Vec::new()),
        })?;
        let kinds: Vec<Item> = kinds.transpose()?.unwrap_or_default();
        let of = |kind| {
            let places = kinds.iter().enumerate();
            places
                .filter(move |(_, item)| **item == kind)
                .map(|(place, _)| place)
        };
        let mut gone: BTreeSet<usize> = of(Item::NoSubtype).collect();
        out.no_subtype += gone.len();
        if !gone.is_empty() {
            cut(doc, (holder, at), &gone)?;
        }
        if of(Item::Widget).next().is_some() {
            // The read of the page says which are shown; what it refuses besides, it refuses later.
            let read = match doc.page(n) {
                Some(page) => page?.annotations_without_nulls(Purpose::Print).ok(),
                None => None,
            };
            let left: Vec<usize> = (0..kinds.len()).filter(|at| !gone.contains(at)).collect();
            let mut fields = BTreeSet::new();
            for widget in read.iter().flat_map(|read| &read.value) {
                if widget.shown() && widget.no_field() {
                    out.widgets.extend(widget.id);
                    gone.extend(left.get(widget.index));
                    fields.insert(widget.index);
                }
            }
            out.no_field += fields.len();
            if !fields.is_empty() {
                cut(doc, (holder, at), &fields)?;
            }
        }
        gone.extend(of(Item::Null));
        if !gone.is_empty() {
            out.places.insert(n, gone.into_iter().collect());
        }
    }
    Ok(out)
}

/// The items `gone` out of `/Annots`: the array `holder`, or the entry of the page `at`.
fn cut(
    doc: &mut Document,
    (holder, at): (Option<ObjId>, ObjId),
    gone: &BTreeSet<usize>,
) -> Result<(), Error> {
    doc.batch(|batch| {
        let mut value = names::value_in(batch, Some(&Object::Ref(at)))?;
        let annots = match (&mut value, holder) {
            (Object::Dict(page), None) => page.remove(b"Annots"),
            (array, _) => Some(array.clone()),
        };
        let Some(Object::Array(items)) = annots else {
            return Ok(());
        };
        let left = items.into_iter().enumerate();
        let left = left.filter(|(place, _)| !gone.contains(place));
        let items = Object::Array(left.map(|(_, item)| item).collect());
        let value = match (value, holder) {
            (Object::Dict(mut page), None) => {
                page.insert(Name::new("Annots"), items);
                Object::Dict(page)
            }
            _ => items,
        };
        batch.put(at, Put::Object(value))
    })
}
