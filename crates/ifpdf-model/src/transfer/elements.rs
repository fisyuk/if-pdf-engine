//! Structure destinations (ISO 32000-2, 12.3.2.3): a destination whose first item is a structure
//! element is one on a page. The copy has that page in place of the element, for no structure
//! goes along; so the element is never walked or copied.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

use ifpdf_cos::{Dict, ObjId, Object};

use super::annots;
use crate::document::{Chain, Document};
use crate::value::Value;

/// The items of a destination array by reference that are written in place: Table 149 has no longer
/// one, and many links may name one long array.
const ITEMS: usize = 6;
/// The longest name or real of such an array that is kept: the names of Table 149 have five bytes
/// at most, and every link writes the items out again.
const TOKEN: usize = 127;
/// The items of an array of `/K` by reference that is read again for another element naming it.
const SHARED: usize = 32;

/// The structure elements of the source that the destinations of a call name. A broken one, a loop
/// too, is one without content.
pub(crate) struct Elements<'s> {
    source: &'s Document,
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    /// The page objects of the source and the first page; read for the first destination.
    pages: Option<(BTreeSet<ObjId>, Option<ObjId>)>,
    /// What each object asked for is.
    objects: BTreeMap<ObjId, Found>,
    /// Destination arrays by reference, those with an element, cut.
    arrays: BTreeMap<ObjId, Option<Vec<Object>>>,
    /// Arrays of `/K` by reference that were read.
    read: BTreeSet<ObjId>,
}

#[derive(Clone, Copy)]
enum Found {
    /// No structure element.
    Other,
    /// An element without content on a page, so far.
    Empty,
    /// An element with its first content on this page.
    Page(ObjId),
}

/// An element whose kids are being looked through.
struct Open {
    id: Option<ObjId>,
    /// Its `/Pg`.
    page: Option<ObjId>,
    kids: Kids,
    next: usize,
}

enum Kids {
    None,
    One(Value),
    Array(Value),
}

impl Open {
    fn kid(&mut self) -> Option<Value> {
        let at = self.next;
        self.next += 1;
        match &self.kids {
            Kids::One(kid) if at == 0 => Some(kid.clone()),
            Kids::Array(array) => array.item(at),
            _ => None,
        }
    }
}

/// What an item of `/K` is (14.7.2, Table 355).
enum Item {
    Page(ObjId),
    Element(Option<ObjId>, Value),
    Nothing,
}

impl<'s> Elements<'s> {
    pub(crate) fn new(source: &'s Document) -> Elements<'s> {
        Elements {
            source,
            known: Mutex::default(),
        }
    }

    /// The value of the entry `key` of `dict` with the page of the element in place of it; `None`:
    /// it is no structure destination. It is a direct array, also where the entry names one by
    /// reference.
    pub(crate) fn entry(&self, dict: &Dict, key: &[u8], value: &Object) -> Option<Object> {
        (key == b"Dest" || (key == b"D" && annots::action(dict) == Some(b"GoTo")))
            .then(|| self.destination(value))
            .flatten()
    }

    /// [`Elements::entry`] of a value known to be a destination.
    pub(crate) fn destination(&self, value: &Object) -> Option<Object> {
        if !matches!(value, Object::Array(_) | Object::Ref(_)) {
            return None;
        }
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        match value {
            Object::Array(items) => known.array(self.source, items, false),
            Object::Ref(id) => {
                let end = known.end(self.source, *id)?;
                if let Some(array) = known.arrays.get(&end) {
                    return array.clone().map(Object::Array);
                }
                let parsed = self.source.get(end).ok().flatten()?;
                let array = match Value::whole(parsed, end).object() {
                    Some(Object::Array(items)) => known.array(self.source, items, true),
                    _ => None,
                };
                let items = match &array {
                    Some(Object::Array(items)) => Some(items.clone()),
                    _ => None,
                };
                known.arrays.insert(end, items);
                array
            }
            _ => None,
        }
    }
}

impl Known {
    fn end(&self, doc: &Document, id: ObjId) -> Option<ObjId> {
        match doc.follow(id).ok()? {
            Chain::End(end) => Some(end),
            Chain::Loop(_) => None,
        }
    }

    /// The page objects of the source.
    fn pages(&mut self, doc: &Document) -> &(BTreeSet<ObjId>, Option<ObjId>) {
        self.pages.get_or_insert_with(|| {
            let object = |entry: &crate::tree::PageEntry| {
                let record = doc.tree.records.get(entry.record);
                record.and_then(|record| record.id())
            };
            let first = doc.tree.pages.first().and_then(object);
            // A first page without an object has no copy a reference could lead to, like the
            // catalog.
            let first = first.or_else(|| doc.store().root());
            (doc.tree.pages.iter().filter_map(object).collect(), first)
        })
    }

    /// A destination array with the page in place of the element.
    ///
    /// Of one by reference (`shared`) the first [`ITEMS`] stay, each as [`scalar`] leaves it: a
    /// dictionary below it whose `/Dest` or `/D` names the array again would be expanded without
    /// end, and each link would write a heavy item again. A direct array stays as it is: what is
    /// expanded below it is a smaller part of it or an array by reference, which has nothing below
    /// it, so it ends, and it is written once.
    fn array(&mut self, doc: &Document, items: &[Object], shared: bool) -> Option<Object> {
        let page = Object::Ref(self.page(doc, items.first()?.as_ref_id()?)?);
        let rest = items.iter().skip(1);
        Some(Object::Array(match shared {
            true => std::iter::once(page)
                .chain(rest.take(ITEMS - 1).map(scalar))
                .collect(),
            false => std::iter::once(page).chain(rest.cloned()).collect(),
        }))
    }

    /// The page of the structure element `id`: that of its first content item in the order of the
    /// arrays, down into its elements, else the first page of the document.
    fn page(&mut self, doc: &Document, id: ObjId) -> Option<ObjId> {
        if self.pages(doc).0.contains(&id) {
            return None;
        }
        let end = self.end(doc, id)?;
        if self.pages(doc).0.contains(&end) {
            return None;
        }
        let found = match self.objects.get(&end) {
            Some(found) => *found,
            None => {
                let parsed = doc.get(end).ok().flatten();
                let value = parsed.map(|parsed| Value::whole(parsed, end));
                match value.filter(|value| is_element(doc, value)) {
                    Some(value) => self.search(doc, end, &value),
                    None => {
                        self.objects.insert(end, Found::Other);
                        Found::Other
                    }
                }
            }
        };
        match found {
            Found::Other => None,
            Found::Empty => self.pages(doc).1,
            Found::Page(page) => Some(page),
        }
    }

    /// The element `id`, read for the first time.
    fn search(&mut self, doc: &Document, id: ObjId, value: &Value) -> Found {
        let mut stack = vec![self.open(doc, Some(id), value)];
        while let Some(open) = stack.last_mut() {
            let page = open.page;
            let Some(kid) = open.kid() else {
                stack.pop();
                continue;
            };
            let found = match self.item(doc, kid, page) {
                Item::Page(page) => Some(page),
                Item::Element(id, value) => match id.and_then(|id| self.objects.get(&id)) {
                    Some(Found::Page(page)) => Some(*page),
                    Some(_) => None,
                    None => {
                        let open = self.open(doc, id, &value);
                        stack.push(open);
                        None
                    }
                },
                Item::Nothing => None,
            };
            if let Some(page) = found {
                // The first of every element it stands in.
                let ids = stack.iter().filter_map(|open| open.id);
                self.objects.extend(ids.map(|id| (id, Found::Page(page))));
                return Found::Page(page);
            }
        }
        Found::Empty
    }

    /// The element is read; without content so far, so a loop ends at it.
    fn open(&mut self, doc: &Document, id: Option<ObjId>, value: &Value) -> Open {
        self.objects.extend(id.map(|id| (id, Found::Empty)));
        let page = value.dict().and_then(|dict| self.page_of(doc, dict));
        let kids = match (value.key(b"K"), annots::behind(doc, value, b"K")) {
            (Some(kid), Some(kids)) => match kids.object() {
                Some(Object::Array(items)) => {
                    // Many elements do not multiply a long array, and direct elements do not lead
                    // back into the array they stand in.
                    let small = |item: &Object| {
                        matches!(item, Object::Int(_) | Object::Ref(_) | Object::Null)
                    };
                    let again = kids.id().is_some_and(|id| !self.read.insert(id));
                    match again && (items.len() > SHARED || !items.iter().all(small)) {
                        true => Kids::None,
                        false => Kids::Array(kids),
                    }
                }
                _ => Kids::One(kid),
            },
            _ => Kids::None,
        };
        Open {
            id,
            page,
            kids,
            next: 0,
        }
    }

    /// The page `/Pg` of a dictionary names.
    fn page_of(&mut self, doc: &Document, dict: &Dict) -> Option<ObjId> {
        let end = self.end(doc, dict.get(b"Pg")?.as_ref_id()?)?;
        self.pages(doc).0.contains(&end).then_some(end)
    }

    /// The item `value` of an element with the page `page`.
    fn item(&mut self, doc: &Document, value: Value, page: Option<ObjId>) -> Item {
        let content = |page: Option<ObjId>| page.map_or(Item::Nothing, Item::Page);
        let (id, value) = match value.object() {
            Some(Object::Ref(id)) => {
                let Some(end) = self.end(doc, *id) else {
                    return Item::Nothing;
                };
                if self.objects.contains_key(&end) {
                    return Item::Element(Some(end), value);
                }
                match doc.get(end) {
                    Ok(Some(parsed)) => (Some(end), Value::whole(parsed, end)),
                    _ => return Item::Nothing,
                }
            }
            _ => (None, value),
        };
        if matches!(value.object(), Some(Object::Int(_))) {
            return content(page);
        }
        let Some(dict) = value.dict() else {
            return Item::Nothing;
        };
        let kind = annots::behind(doc, &value, b"Type");
        let kind = kind.as_ref().and_then(Value::object);
        match kind.and_then(Object::as_name) {
            Some(b"MCR" | b"OBJR") => content(self.page_of(doc, dict).or(page)),
            _ if is_element(doc, &value) => Item::Element(id, value),
            _ => Item::Nothing,
        }
    }
}

/// The item of a destination array by reference: a name, a number or `null` of the length such a
/// destination has, `null` for anything else, so that the items after it keep their places.
fn scalar(item: &Object) -> Object {
    match item {
        Object::Int(_) => item.clone(),
        Object::Name(name) if name.as_bytes().len() <= TOKEN => item.clone(),
        Object::Real(real) if real.lexeme().len() <= TOKEN => item.clone(),
        _ => Object::Null,
    }
}

/// The dictionary is a structure element: `/Type /StructElem`, or `/S` and no `/Type`.
fn is_element(doc: &Document, value: &Value) -> bool {
    let Some(Object::Dict(dict)) = value.object() else {
        return false;
    };
    match annots::behind(doc, value, b"Type") {
        Some(kind) => kind.object().and_then(Object::as_name) == Some(b"StructElem"),
        None => dict.contains_key(b"S"),
    }
}
