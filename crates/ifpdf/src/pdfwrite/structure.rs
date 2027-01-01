//! The logical structure of a selection (ISO 32000-2, 14.7): an element goes with the pages its
//! content is on, for `/ActualText`, `/Alt` and `/E` are text of these pages. The tree is read once
//! an input, before its pages leave ([`Structure`]); what stays is found from the pages kept, so a
//! page costs the same in a longer document.
//!
//! An element is *tied* to pages by a content item or a `/Pg`, its own or of an element below it. A
//! tied element stays with one of these pages; an element that is not tied stays with its parent.
//!
//! The later inputs carry no structure: there a destination on an element becomes one on its page
//! ([`Elements`], 12.3.2.3).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Chain, Dict, Document, Error, Name, ObjId, Object, Put};

use super::join::names;

/// An item of `/K` (14.7.2, Table 355).
enum Item {
    /// An element, with its object if it is not direct.
    Element(Option<ObjId>),
    /// Content of a page.
    Content(ObjId),
    /// Content on no page that the item tells of, or nothing that reads as an item.
    Unread,
}

/// What the object at the end of a reference in `/K` is. The page of the element above is no part of
/// it: many elements may name one item.
#[derive(Clone, Copy)]
enum Known {
    Element,
    Content {
        /// `/Pg` of the item.
        page: Option<ObjId>,
        /// `/Obj` of an object reference.
        object: Option<ObjId>,
    },
    Unread,
}

/// The pages of a document, for the content items.
struct Sheets {
    pages: BTreeSet<ObjId>,
    /// The page of each annotation; read for the first object reference without a `/Pg`.
    annots: Option<BTreeMap<ObjId, ObjId>>,
    /// The items read by reference, by the end of it.
    known: BTreeMap<ObjId, Known>,
}

impl Sheets {
    fn new(pages: BTreeSet<ObjId>) -> Sheets {
        Sheets {
            pages,
            annots: None,
            known: BTreeMap::new(),
        }
    }

    /// The page `/Pg` of `dict` names.
    fn page(&self, doc: &Document, dict: &Dict) -> Option<ObjId> {
        let page = names::end(doc, dict.get(b"Pg")?).ok().flatten()?;
        self.pages.contains(&page).then_some(page)
    }

    /// The page whose `/Annots` holds `object`.
    fn holder(&mut self, doc: &Document, object: ObjId) -> Option<ObjId> {
        let annots = self.annots.get_or_insert_with(|| {
            let mut out = BTreeMap::new();
            // An array that many pages share is read once.
            let mut seen = BTreeSet::new();
            for page in &self.pages {
                let page_dict = names::dict(doc, Some(&Object::Ref(*page))).ok().flatten();
                let annots = page_dict.as_ref().and_then(|dict| dict.get(b"Annots"));
                let Ok(Some(items)) = names::once(doc, annots, &mut seen) else {
                    continue;
                };
                for item in items {
                    if let Ok(Some(id)) = names::end(doc, &item) {
                        out.entry(id).or_insert(*page);
                    }
                }
            }
            out
        });
        annots.get(&object).copied()
    }

    /// What the item `value` of an element with the page `page` is; the dictionary of an element
    /// that is met for the first time.
    fn item(&mut self, doc: &Document, value: &Object, page: Option<ObjId>) -> (Item, Dict) {
        let id = match value {
            Object::Ref(id) => match doc.follow(*id) {
                Ok(Chain::End(end)) => Some(end),
                _ => return (Item::Unread, Dict::default()),
            },
            _ => None,
        };
        if id.is_some_and(|id| self.pages.contains(&id)) {
            return (Item::Unread, Dict::default());
        }
        let (known, dict) = match id.and_then(|id| self.known.get(&id)) {
            Some(known) => (*known, None),
            None => {
                let read = names::look(doc, Some(value), |value| self.read(doc, value));
                let (known, dict) = read.ok().flatten().unwrap_or((Known::Unread, None));
                self.known.extend(id.map(|id| (id, known)));
                (known, dict)
            }
        };
        let item = match known {
            Known::Element => Item::Element(id),
            Known::Content { page: own, object } => own
                .or(page)
                .or_else(|| self.holder(doc, object?))
                .map_or(Item::Unread, Item::Content),
            Known::Unread => Item::Unread,
        };
        (item, dict.unwrap_or_default())
    }

    /// What the item `value` is by itself; the dictionary of an element.
    fn read(&self, doc: &Document, value: &Object) -> (Known, Option<Dict>) {
        let dict = match value {
            Object::Int(_) => {
                let (page, object) = (None, None);
                return (Known::Content { page, object }, None);
            }
            Object::Dict(dict) => dict,
            _ => return (Known::Unread, None),
        };
        let kind = |name: &[u8]| names::is(doc, dict.get(b"Type"), name).unwrap_or(false);
        let page = || self.page(doc, dict);
        if kind(b"MCR") {
            let (page, object) = (page(), None);
            (Known::Content { page, object }, None)
        } else if kind(b"OBJR") {
            let object = dict.get(b"Obj").map(|object| names::end(doc, object));
            let object = object.and_then(Result::ok).flatten();
            let page = page();
            (Known::Content { page, object }, None)
        } else if is_element(doc, dict) {
            #[cfg(test)]
            names::steps::add(dict.len());
            (Known::Element, Some(dict.clone()))
        } else {
            (Known::Unread, None)
        }
    }
}

/// The dictionary is a structure element: `/Type /StructElem`, or `/S` and no `/Type`.
fn is_element(doc: &Document, dict: &Dict) -> bool {
    match dict.get(b"Type") {
        Some(kind) => names::is(doc, Some(kind), b"StructElem").unwrap_or(false),
        None => dict.contains_key(b"S"),
    }
}

/// The items of an array of `/K` that is read for each element naming it. Software that merges
/// equal objects gives many elements one `[0]`.
const SHARED: usize = 32;

/// The items of `/K`, and whether they stand in an array. `None`: an array by reference that is in
/// `read` already, and is longer than [`SHARED`] or has an item that is no number, reference or
/// null. So many elements do not multiply a long array, string or nested array, and direct elements
/// do not lead back into the array they stand in.
fn kids(doc: &Document, dict: &Dict, read: &mut BTreeSet<ObjId>) -> Option<(Vec<Object>, bool)> {
    let Some(value) = dict.get(b"K") else {
        return Some((Vec::new(), false));
    };
    let end = names::end(doc, value).ok().flatten();
    let again = end.is_some_and(|id| !read.insert(id));
    let items = names::look(doc, Some(value), |value| match value {
        Object::Array(items) => {
            let small =
                |item: &Object| matches!(item, Object::Int(_) | Object::Ref(_) | Object::Null);
            if again && (items.len() > SHARED || !items.iter().all(small)) {
                return Some(None);
            }
            #[cfg(test)]
            names::steps::add(items.len());
            Some(Some(items.clone()))
        }
        _ => None,
    });
    match items {
        Ok(Some(Some(items))) => items.map(|items| (items, true)),
        _ if matches!(value, Object::Null) => Some((Vec::new(), false)),
        _ => Some((vec![value.clone()], false)),
    }
}

/// `dict` without `/K`.
fn bare(dict: &Dict) -> Result<Dict, Error> {
    let keys = dict.iter().filter(|(key, _)| key.as_bytes() != b"K");
    let keys = keys.map(|(key, value)| (key.clone(), value.clone()));
    Dict::from_pairs(keys.collect())
}

/// The structure tree of a document. The first element is the root, `/StructTreeRoot`.
#[derive(Default)]
pub struct Structure {
    elements: Vec<Element>,
    by_id: BTreeMap<ObjId, usize>,
    /// The elements with content on a page, with the place of each item in `/K`; without a place
    /// an element tied by its `/Pg` alone.
    by_page: BTreeMap<ObjId, Vec<(usize, Option<usize>)>>,
    parents: Tree,
    ids: Tree,
    /// The values of `/K` by reference that were read.
    read: BTreeSet<ObjId>,
    /// Something repeats or does not read.
    pub broken: bool,
}

struct Element {
    id: Option<ObjId>,
    /// A direct element without its `/K`.
    direct: Option<Dict>,
    /// The element above and the place in its `/K`.
    above: Option<(usize, usize)>,
    /// The nesting of its dictionary in the object it is written in.
    level: usize,
    /// The items of `/K`, with the element an item is.
    kids: Vec<(Object, Option<usize>)>,
    array: bool,
    page: Option<ObjId>,
    tied: bool,
    /// The element whose staying is that of this one: the first tied one from here up, itself
    /// included, or the root.
    anchor: usize,
    /// The places of the elements in `/K` that are not tied.
    free: Vec<usize>,
}

/// `/ParentTree` or `/IDTree`.
#[derive(Default)]
struct Tree {
    /// The key, the value and the place of its elements in `tables`.
    entries: Vec<(Object, Object, usize)>,
    tables: Vec<Table>,
    /// The tables by an element in them.
    by_element: BTreeMap<usize, Vec<usize>>,
    /// The elements in the tables that are not tied, by their anchor.
    free: BTreeMap<usize, Vec<usize>>,
}

/// The elements of a value; one array that several values name has one table.
#[derive(Default)]
struct Table {
    /// The place in the array and the element.
    items: Vec<(usize, usize)>,
    /// The length of an array; `None`: the value is the element.
    len: Option<usize>,
    /// Something in the array is neither `null` nor an element of the tree.
    foreign: bool,
    entries: Vec<usize>,
}

/// The elements that stay with a selection.
pub struct Stay {
    /// The tied elements that stay, with the places in `/K` of what stays there.
    places: BTreeMap<usize, BTreeSet<usize>>,
}

impl Structure {
    /// The tree of `doc` with the page objects `pages`, all there yet. What does not read is left
    /// out.
    pub fn new(doc: &Document, pages: &BTreeSet<ObjId>) -> Structure {
        let mut out = Structure::default();
        let Some(value) = doc.catalog().get(b"StructTreeRoot") else {
            return out;
        };
        let Ok(Some(root)) = names::dict(doc, Some(value)) else {
            return out;
        };
        let id = names::end(doc, value).ok().flatten();
        let mut sheets = Sheets::new(pages.clone());
        let mut stack = Vec::new();
        out.push(doc, id, &root, None, None, &mut stack);
        // Arrays by reference may nest direct elements deeper than an object can.
        let depth = doc.store().limits().depth;
        while let Some((above, place, value)) = stack.pop() {
            let page = out.elements.get(above).and_then(|above| above.page);
            let (item, dict) = sheets.item(doc, &value, page);
            match item {
                Item::Element(id)
                    if id.map_or(out.level(above) < depth, |id| !out.by_id.contains_key(&id)) =>
                {
                    let page = sheets.page(doc, &dict);
                    out.push(doc, id, &dict, Some((above, place)), page, &mut stack);
                    continue;
                }
                Item::Content(page) => {
                    let places = out.by_page.entry(page).or_default();
                    places.push((above, Some(place)));
                }
                _ => out.broken = true,
            }
            if let Some(above) = out.elements.get_mut(above) {
                above.tied = true;
            }
        }
        // An element stands after the one above it.
        for at in (0..out.elements.len()).rev() {
            let Some(element) = out.elements.get_mut(at) else {
                continue;
            };
            if !element.tied
                && let Some(page) = element.page
            {
                element.tied = true;
                out.by_page.entry(page).or_default().push((at, None));
            }
            let tied = element.tied;
            if let Some((above, place)) = element.above
                && let Some(above) = out.elements.get_mut(above)
            {
                match tied {
                    true => above.tied = true,
                    false => above.free.push(place),
                }
            }
        }
        for at in 0..out.elements.len() {
            let above = match out.elements.get(at) {
                Some(element) if !element.tied => element.above,
                _ => None,
            };
            let anchor = above.and_then(|(above, _)| out.elements.get(above));
            if let Some(anchor) = anchor.map(|above| above.anchor)
                && let Some(element) = out.elements.get_mut(at)
            {
                element.anchor = anchor;
            }
        }
        out.parents = out.tree(doc, root.get(b"ParentTree"), b"Nums");
        out.ids = out.tree(doc, root.get(b"IDTree"), b"Names");
        out
    }

    /// The nesting of a direct element in `/K` of the element `above`.
    fn level(&self, above: usize) -> usize {
        let above = self.elements.get(above);
        above.map_or(1, |above| above.level + 1 + usize::from(above.array))
    }

    fn push(
        &mut self,
        doc: &Document,
        id: Option<ObjId>,
        dict: &Dict,
        above: Option<(usize, usize)>,
        page: Option<ObjId>,
        stack: &mut Vec<(usize, usize, Object)>,
    ) {
        let at = self.elements.len();
        let found = kids(doc, dict, &mut self.read);
        // As any item that does not read: tied to no page.
        let unread = found.is_none();
        self.broken |= unread;
        let (items, array) = found.unwrap_or_default();
        let level = match (id, above) {
            (None, Some((above, _))) => self.level(above),
            _ => 1,
        };
        let places = items.iter().cloned().enumerate();
        stack.extend(places.rev().map(|(place, item)| (at, place, item)));
        if let Some(id) = id {
            self.by_id.insert(id, at);
        }
        if let Some((above, place)) = above
            && let Some(above) = self.elements.get_mut(above)
            && let Some((_, kid)) = above.kids.get_mut(place)
        {
            *kid = Some(at);
        }
        self.elements.push(Element {
            id,
            direct: match id {
                Some(_) => None,
                None => bare(dict).ok(),
            },
            above,
            level,
            kids: items.into_iter().map(|item| (item, None)).collect(),
            array,
            page,
            tied: unread,
            anchor: at,
            free: Vec::new(),
        });
    }

    /// The tree `root` with the leaves `key`.
    fn tree(&mut self, doc: &Document, root: Option<&Object>, key: &[u8]) -> Tree {
        let read = names::leaves(doc, root.cloned(), key);
        self.broken |= read.broken;
        let mut out = Tree::default();
        let mut known: BTreeMap<ObjId, usize> = BTreeMap::new();
        for (key, value) in read.pairs {
            let end = names::end(doc, &value).ok().flatten();
            let table = match end.and_then(|id| known.get(&id)) {
                Some(table) => *table,
                None => {
                    let table = self.table(doc, &value, end);
                    let at = out.tables.len();
                    for (_, element) in &table.items {
                        let tables = out.by_element.entry(*element).or_default();
                        if tables.last() != Some(&at) {
                            tables.push(at);
                        }
                    }
                    out.tables.push(table);
                    known.extend(end.map(|id| (id, at)));
                    at
                }
            };
            if let Some(table) = out.tables.get_mut(table) {
                table.entries.push(out.entries.len());
            }
            out.entries.push((key, value, table));
        }
        for at in out.by_element.keys() {
            if let Some(element) = self.elements.get(*at).filter(|element| !element.tied) {
                out.free.entry(element.anchor).or_default().push(*at);
            }
        }
        out
    }

    fn table(&mut self, doc: &Document, value: &Object, end: Option<ObjId>) -> Table {
        let mut out = Table::default();
        if let Some(element) = end.and_then(|id| self.by_id.get(&id)) {
            out.items.push((0, *element));
            return out;
        }
        let Ok(Some(Object::Array(items))) = names::deref(doc, Some(value)) else {
            self.broken = true;
            return out;
        };
        out.len = Some(items.len());
        for (place, item) in items.iter().enumerate() {
            let end = names::end(doc, item).ok().flatten();
            match end.and_then(|id| self.by_id.get(&id)) {
                Some(element) => out.items.push((place, *element)),
                None => out.foreign |= !matches!(item, Object::Null),
            }
        }
        self.broken |= out.foreign;
        out
    }

    /// The element `id` of the tree is tied to a page; `None`: it is no element of the tree.
    pub fn tied(&self, id: ObjId) -> Option<bool> {
        self.elements.get(*self.by_id.get(&id)?).map(|e| e.tied)
    }

    /// What stays with the pages `kept`.
    pub fn stay(&self, kept: &BTreeSet<ObjId>) -> Stay {
        let mut places: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (at, place) in kept.iter().filter_map(|id| self.by_page.get(id)).flatten() {
            let mut at = *at;
            let mut place = *place;
            while let Some(element) = self.elements.get(at) {
                let new = !places.contains_key(&at);
                let here = places.entry(at).or_default();
                here.extend(place);
                if !new {
                    break;
                }
                #[cfg(test)]
                names::steps::add(1);
                here.extend(element.free.iter().copied());
                let Some((above, in_it)) = element.above else {
                    break;
                };
                (at, place) = (above, Some(in_it));
            }
        }
        Stay { places }
    }

    /// As `places` has the tied elements alone, an anchor that is not tied is the root, which stays.
    fn stays(&self, stay: &Stay, at: usize) -> bool {
        #[cfg(test)]
        names::steps::add(1);
        let Some(anchor) = self.elements.get(at).map(|element| element.anchor) else {
            return false;
        };
        stay.places.contains_key(&anchor)
            || self.elements.get(anchor).is_some_and(|root| !root.tied)
    }

    /// The object is an element, or the root, that does not stay.
    pub fn left_out(&self, stay: &Stay, id: ObjId) -> bool {
        self.by_id.get(&id).is_some_and(|at| !self.stays(stay, *at))
    }

    /// The objects of the tied elements that stay.
    pub fn staying(&self, stay: &Stay) -> impl Iterator<Item = ObjId> {
        let elements = stay.places.keys().filter_map(|at| self.elements.get(*at));
        elements.filter_map(|element| element.id)
    }

    /// Write the tree with what stays with the pages `kept`.
    pub fn select(
        &self,
        doc: &mut Document,
        stay: &Stay,
        kept: &BTreeSet<ObjId>,
    ) -> Result<(), Error> {
        let Some(root) = self.elements.first() else {
            return Ok(());
        };
        if !self.stays(stay, 0) {
            return doc.batch(|batch| names::set_catalog(batch, "StructTreeRoot", None));
        }
        let mut edits = Vec::new();
        for at in stay.places.keys().filter(|at| **at != 0) {
            if let Some(element) = self.elements.get(*at)
                && let Some(id) = element.id
                && let Some(new) = self.value(doc, stay, kept, *at)?
            {
                edits.push((id, new));
            }
        }
        let mut top = self.value(doc, stay, kept, 0)?;
        let parents = self.parents.stay(self, stay);
        let ids = self.ids.stay(self, stay);
        if top.is_none() && (parents.is_some() || ids.is_some()) {
            top = names::dict(doc, doc.catalog().get(b"StructTreeRoot"))?;
        }
        doc.batch(|batch| {
            for (id, new) in edits {
                batch.put(id, Put::Object(Object::Dict(new)))?;
            }
            let Some(mut top) = top else { return Ok(()) };
            let trees = [
                ("ParentTree", "Nums", &self.parents, parents),
                ("IDTree", "Names", &self.ids, ids),
            ];
            for (key, leaf, tree, left) in trees {
                let Some(mut left) = left else { continue };
                // A changed array that several entries name stays one object.
                let mut written: BTreeMap<usize, Object> = BTreeMap::new();
                let mut pairs = Vec::with_capacity(left.entries.len());
                for at in left.entries {
                    let Some((name, old, table)) = tree.entries.get(at) else {
                        continue;
                    };
                    let value = match (written.get(table), left.arrays.remove(table)) {
                        (Some(known), _) => known.clone(),
                        (None, None) => old.clone(),
                        (None, Some(items)) => {
                            let mut value = Object::Array(items);
                            if matches!(old, Object::Ref(_)) {
                                value = Object::Ref(batch.add(Put::Object(value))?);
                                written.insert(*table, value.clone());
                            }
                            value
                        }
                    };
                    pairs.push((name.clone(), value));
                }
                if pairs.is_empty() {
                    top.remove(key.as_bytes());
                } else {
                    let tree = names::write(batch, leaf, pairs)?;
                    top.insert(Name::new(key), Object::Dict(tree));
                }
            }
            match root.id {
                Some(id) => batch.put(id, Put::Object(Object::Dict(top))),
                None => names::set_catalog(batch, "StructTreeRoot", Some(Object::Dict(top))),
            }
        })
    }

    /// The tied element `at` with what stays in it; `None`: it stays as it is. As deep as the
    /// direct objects of the parsed file.
    fn value(
        &self,
        doc: &Document,
        stay: &Stay,
        kept: &BTreeSet<ObjId>,
        at: usize,
    ) -> Result<Option<Dict>, Error> {
        let (Some(element), Some(places)) = (self.elements.get(at), stay.places.get(&at)) else {
            return Ok(None);
        };
        let mut changed = places.len() < element.kids.len();
        let mut items = Vec::with_capacity(places.len());
        for place in places {
            let Some((item, kid)) = element.kids.get(*place) else {
                continue;
            };
            let direct = kid.filter(|_| matches!(item, Object::Dict(_)));
            let new = match direct {
                Some(kid) => self.value(doc, stay, kept, kid)?.map(Object::Dict),
                None => None,
            };
            changed |= new.is_some();
            items.push(new.unwrap_or_else(|| item.clone()));
        }
        let page_gone = element.page.is_some_and(|page| !kept.contains(&page));
        if !changed && !page_gone {
            return Ok(None);
        }
        let mut dict = match (&element.direct, element.id) {
            (Some(direct), _) => direct.clone(),
            (None, Some(id)) => {
                let read = names::look(doc, Some(&Object::Ref(id)), |value| {
                    value.as_dict().map(bare)
                })?;
                read.flatten().transpose()?.unwrap_or_default()
            }
            (None, None) => Dict::default(),
        };
        if page_gone {
            dict.remove(b"Pg");
        }
        let value = match (items.len(), element.array) {
            (0, _) => None,
            (1, false) => items.pop(),
            _ => Some(Object::Array(items)),
        };
        if let Some(value) = value {
            dict.insert(Name::new("K"), value);
        }
        Ok(Some(dict))
    }
}

/// What stays of a tree.
#[derive(Default)]
struct Left {
    /// The places of the entries, in their order.
    entries: Vec<usize>,
    /// The new arrays of the tables that change, one a table however many entries name it.
    arrays: BTreeMap<usize, Vec<Object>>,
}

impl Tree {
    /// What stays; `None`: all of it as it is.
    fn stay(&self, structure: &Structure, stay: &Stay) -> Option<Left> {
        let tied = stay.places.keys();
        let root = structure.elements.first().filter(|root| !root.tied);
        let anchors = tied.clone().chain(root.map(|_| &0));
        let free = anchors.filter_map(|at| self.free.get(at)).flatten();
        #[cfg(test)]
        let free = free.inspect(|_| names::steps::add(1));
        let tables: BTreeSet<usize> = tied
            .chain(free)
            .filter_map(|at| self.by_element.get(at))
            .flatten()
            .copied()
            .collect();
        let mut out = Left::default();
        for (at, table) in tables
            .iter()
            .filter_map(|at| Some((*at, self.tables.get(*at)?)))
        {
            let stays = |element: usize| structure.stays(stay, element);
            let whole = !table.foreign && table.items.iter().all(|(_, at)| stays(*at));
            let items = table.len.filter(|_| !whole).map(|len| {
                let mut items = vec![Object::Null; len];
                for (place, at) in table.items.iter().filter(|(_, at)| stays(*at)) {
                    let id = structure.elements.get(*at).and_then(|element| element.id);
                    if let (Some(slot), Some(id)) = (items.get_mut(*place), id) {
                        *slot = Object::Ref(id);
                    }
                }
                items
            });
            out.arrays.extend(items.map(|items| (at, items)));
            out.entries.extend(&table.entries);
        }
        out.entries.sort_unstable();
        (!out.arrays.is_empty() || out.entries.len() < self.entries.len()).then_some(out)
    }
}

/// The pages of structure elements, for destinations of an input that brings no structure.
pub struct Elements {
    sheets: Sheets,
    first: Option<ObjId>,
    /// The page of the first content item of each element read.
    pages: BTreeMap<ObjId, Option<ObjId>>,
    /// The values of `/K` by reference that were read.
    read: BTreeSet<ObjId>,
}

/// An element whose kids are being looked through.
struct Open {
    id: Option<ObjId>,
    page: Option<ObjId>,
    kids: std::vec::IntoIter<Object>,
}

impl Elements {
    /// `pages`: the objects of the pages of the document, in their order.
    pub fn new(pages: impl IntoIterator<Item = Option<ObjId>>) -> Elements {
        let mut pages = pages.into_iter().peekable();
        let first = pages.peek().copied().flatten();
        Elements {
            sheets: Sheets::new(pages.flatten().collect()),
            first,
            pages: BTreeMap::new(),
            read: BTreeSet::new(),
        }
    }

    /// The page of the destination `items` whose first item is a structure element: that of its
    /// first content item, else the first page. `None`: the first item is no element.
    pub fn page(&mut self, doc: &Document, items: &[Object]) -> Option<ObjId> {
        let value @ Object::Ref(_) = items.first()? else {
            return None;
        };
        let end = names::end(doc, value).ok().flatten()?;
        if self.sheets.pages.contains(&end) {
            return None;
        }
        if let Some(known) = self.pages.get(&end) {
            return known.or(self.first);
        }
        // Many destinations may be on one long dictionary that is no element.
        if !refers(doc, value) {
            return None;
        }
        let dict = names::dict(doc, Some(value)).ok().flatten()?;
        let mut stack = vec![self.open(doc, Some(end), &dict)];
        while let Some(open) = stack.last_mut() {
            let page = open.page;
            let Some(kid) = open.kids.next() else {
                stack.pop();
                continue;
            };
            let found = match self.sheets.item(doc, &kid, page) {
                (Item::Content(page), _) => Some(page),
                (Item::Element(id), dict) => match id.and_then(|id| self.pages.get(&id)) {
                    Some(known) => *known,
                    None => {
                        let open = self.open(doc, id, &dict);
                        stack.push(open);
                        None
                    }
                },
                (Item::Unread, _) => None,
            };
            if found.is_some() {
                // The first of every element it stands in.
                for id in stack.iter().filter_map(|open| open.id) {
                    self.pages.insert(id, found);
                }
                break;
            }
        }
        self.pages.get(&end).copied().flatten().or(self.first)
    }

    /// The element is read; without content so far.
    fn open(&mut self, doc: &Document, id: Option<ObjId>, dict: &Dict) -> Open {
        #[cfg(test)]
        names::steps::add(1);
        if let Some(id) = id {
            self.pages.insert(id, None);
        }
        Open {
            id,
            page: self.sheets.page(doc, dict),
            kids: kids(doc, dict, &mut self.read)
                .unwrap_or_default()
                .0
                .into_iter(),
        }
    }
}

/// The value is or refers to a structure element.
pub fn refers(doc: &Document, value: &Object) -> bool {
    let read = |value: &Object| value.as_dict().is_some_and(|dict| is_element(doc, dict));
    names::look(doc, Some(value), read)
        .ok()
        .flatten()
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::super::join::tests::pdf;
    use super::*;

    const COUNT: usize = 100;

    /// Two pages, 3 and 4, under the catalog with a structure tree in object 5.
    fn tagged(root: &str, more: Vec<String>) -> Document {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>";
        let mut objs = vec![
            "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 5 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
            page.to_owned(),
            page.to_owned(),
            format!("<< /Type /StructTreeRoot {root} >>"),
        ];
        objs.extend(more);
        pdf(&objs)
    }

    fn pages(numbers: &[u32]) -> BTreeSet<ObjId> {
        numbers.iter().map(|n| ObjId::new(*n, 0)).collect()
    }

    /// Many entries of `/ParentTree` name one long array: its new value is held and written once.
    #[test]
    fn a_shared_parent_array_is_held_once() {
        let nums: String = (0..COUNT).map(|n| format!("{n} 8 0 R ")).collect();
        let nulls = "null ".repeat(COUNT);
        let mut doc = tagged(
            &format!("/K [6 0 R 7 0 R] /ParentTree << /Nums [{nums}] >>"),
            vec![
                "<< /S /P /P 5 0 R /Pg 3 0 R /K 0 >>".into(),
                "<< /S /P /P 5 0 R /Pg 4 0 R /K 0 >>".into(),
                format!("[6 0 R 7 0 R {nulls}]"),
            ],
        );
        let structure = Structure::new(&doc, &pages(&[3, 4]));
        let kept = pages(&[3]);
        let stay = structure.stay(&kept);
        let left = structure.parents.stay(&structure, &stay).expect("changes");
        let held: usize = left.arrays.values().map(Vec::len).sum();
        assert_eq!((left.entries.len(), held), (COUNT, COUNT + 2));
        structure.select(&mut doc, &stay, &kept).expect("writes");
        let root = names::dict(&doc, doc.catalog().get(b"StructTreeRoot")).expect("reads");
        let tree = root.as_ref().and_then(|root| root.get(b"ParentTree"));
        let read = names::leaves(&doc, tree.cloned(), b"Nums");
        // One node of the tree has fewer entries than there are; each array is one object.
        let arrays: BTreeSet<_> = read.pairs.iter().map(|(_, v)| v.as_ref_id()).collect();
        assert_eq!((read.pairs.len(), arrays.len()), (COUNT, 1));
        let new = names::deref(&doc, read.pairs.first().map(|(_, v)| v)).expect("reads");
        let Some(Object::Array(new)) = new else {
            panic!("{new:?}");
        };
        assert_eq!(new[..2], [Object::Ref(ObjId::new(6, 0)), Object::Null]);
    }

    /// Many elements name one long array as `/K`: it is read once. A short one, which software that
    /// merges equal objects makes, is that of each.
    #[test]
    fn a_shared_array_of_kids_is_read_once() {
        let kids: String = (0..COUNT).map(|n| format!("{} 0 R ", n + 8)).collect();
        let mut more = vec![format!("[{}]", "0 ".repeat(COUNT)), "[0]".to_owned()];
        more.extend((0..COUNT).map(|n| {
            let (page, array) = (3 + n % 2, if n < 2 { 7 } else { 6 });
            format!("<< /S /P /P 5 0 R /Pg {page} 0 R /K {array} 0 R >>")
        }));
        let doc = tagged(&format!("/K [{kids}]"), more);
        // The keys of each element and its items, against a hundred items for each.
        names::steps::take();
        let structure = Structure::new(&doc, &pages(&[3, 4]));
        let steps = names::steps::take();
        assert!(steps < 10 * COUNT, "{steps}");
        assert!(structure.broken);
        let stay = structure.stay(&pages(&[4]));
        let left = |n| structure.left_out(&stay, ObjId::new(n, 0));
        assert_eq!((left(8), left(9)), (true, false));

        let mut elements = Elements::new([3, 4].map(|n| Some(ObjId::new(n, 0))));
        for n in 0..COUNT {
            let id = ObjId::new(u32::try_from(n + 8).expect("small"), 0);
            let page = elements.page(&doc, &[Object::Ref(id)]).expect("an element");
            if n < 2 {
                assert_eq!(page.num as usize, 3 + n % 2);
            }
        }
        let steps = names::steps::take();
        assert!(steps < 10 * COUNT, "{steps}");
    }

    /// A short array with a long string or a nested array, which a small file can name from many
    /// elements: the first element alone holds a copy.
    #[test]
    fn a_shared_array_with_a_long_item_is_held_once() {
        for item in [
            format!("({})", "x".repeat(COUNT)),
            format!("[{}]", "0 ".repeat(COUNT)),
        ] {
            let mut more = vec![format!("[0 {item}]")];
            more.extend((7..10).map(|_| "<< /S /P /P 5 0 R /Pg 3 0 R /K 6 0 R >>".to_owned()));
            let doc = tagged("/K [7 0 R 8 0 R 9 0 R]", more);
            let structure = Structure::new(&doc, &pages(&[3, 4]));
            assert!(structure.broken);
            let long = |kid: &&(Object, _)| matches!(kid.0, Object::Str(_) | Object::Array(_));
            let kids = structure.elements.iter().flat_map(|element| &element.kids);
            assert_eq!(kids.filter(long).count(), 1);
        }
    }

    /// An element, a marked-content reference and an object reference of a hundred keys that two
    /// elements name a hundred times each are read once, and so is a destination on a dictionary
    /// that is no element. The content without a page of its own is on that of the element that
    /// names it.
    #[test]
    fn a_shared_item_is_read_once() {
        let keys: String = (0..COUNT).map(|n| format!("/K{n} {n} ")).collect();
        let kids: String = [8, 9, 10]
            .map(|n| format!("{n} 0 R ").repeat(COUNT))
            .concat();
        let doc = tagged(
            "/K [6 0 R 7 0 R]",
            vec![
                format!("<< /S /P /P 5 0 R /Pg 3 0 R /K [{kids}] >>"),
                format!("<< /S /P /P 5 0 R /Pg 4 0 R /K [{kids}] >>"),
                format!("<< /S /Span /P 6 0 R {keys} >>"),
                format!("<< /Type /MCR /MCID 0 {keys} >>"),
                format!("<< /Type /OBJR /Obj 11 0 R {keys} >>"),
                "<< /Subtype /Link /Rect [0 0 9 9] >>".into(),
                format!("<< {keys} >>"),
            ],
        );
        names::steps::take();
        let structure = Structure::new(&doc, &pages(&[3, 4]));
        let steps = names::steps::take();
        assert!(steps < 10 * COUNT, "the tree: {steps}");
        for (element, page) in [(6, 3), (7, 4)] {
            let at = structure.by_id[&ObjId::new(element, 0)];
            let on = &structure.by_page[&ObjId::new(page, 0)];
            assert!(on.iter().all(|(other, _)| *other == at), "{on:?}");
            assert_eq!(on.len(), 2 * COUNT);
        }

        let mut elements = Elements::new([3, 4].map(|n| Some(ObjId::new(n, 0))));
        let mut page = |n| elements.page(&doc, &[Object::Ref(ObjId::new(n, 0))]);
        let found = [6, 7].map(|n| page(n).map(|id| id.num));
        assert_eq!(found, [Some(3), Some(4)]);
        let steps = names::steps::take();
        assert!(steps < 10 * COUNT, "the elements: {steps}");
        assert!((0..COUNT).all(|_| page(12).is_none()));
        let steps = names::steps::take();
        assert!(steps < 10 * COUNT, "no element: {steps}");
    }

    /// Whether an element without a page stays is one step, in a chain however long. A chain
    /// under a tied element goes and stays with it, not with the root.
    #[test]
    fn a_chain_of_free_elements_is_not_climbed() {
        // The chain from the object `first`, and its entries in `/IDTree`.
        let chain = |first: usize, count: usize| {
            let elements = (1..=count).map(move |n| {
                let next = match n < count {
                    true => format!("/K {} 0 R", first + n),
                    false => String::new(),
                };
                format!("<< /S /P {next} >>")
            });
            let ids: String = (first..first + count)
                .map(|n| format!("({n}) {n} 0 R "))
                .collect();
            (elements, format!("/IDTree << /Names [{ids}] >>"))
        };
        let id = |n: usize| ObjId::new(u32::try_from(n).expect("small"), 0);
        let steps = |count: usize| {
            let (elements, ids) = chain(6, count);
            let doc = tagged(&format!("/K 6 0 R {ids}"), elements.collect());
            let structure = Structure::new(&doc, &pages(&[3, 4]));
            let stay = structure.stay(&pages(&[3]));
            names::steps::take();
            assert!(structure.ids.stay(&structure, &stay).is_none());
            assert!((6..6 + count).all(|n| !structure.left_out(&stay, id(n))));
            names::steps::take()
        };
        let (few, many) = (steps(COUNT), steps(2 * COUNT));
        assert!(few > 0 && many < 3 * few, "{few} {many}");

        let (elements, ids) = chain(8, COUNT);
        let mut more = vec![
            "<< /S /P /Pg 3 0 R /K 0 >>".to_owned(),
            "<< /S /P /Pg 4 0 R /K [0 8 0 R] >>".to_owned(),
        ];
        more.extend(elements);
        let doc = tagged(&format!("/K [6 0 R 7 0 R] {ids}"), more);
        let structure = Structure::new(&doc, &pages(&[3, 4]));
        for (page, goes) in [(3, true), (4, false)] {
            let stay = structure.stay(&pages(&[page]));
            assert!((7..8 + COUNT).all(|n| structure.left_out(&stay, id(n)) == goes));
            let left = structure.ids.stay(&structure, &stay);
            assert_eq!(left.map(|left| left.entries.len()), goes.then_some(0));
        }
    }

    /// Direct elements in arrays by reference, each holding the next array, the last the first:
    /// neither the loop nor the depth is followed.
    #[test]
    fn direct_elements_in_arrays_end() {
        const DEEP: usize = 20_000;
        let mut more = vec!["<< /S /P /P 5 0 R /Pg 3 0 R /K 7 0 R >>".to_owned()];
        more.extend((0..DEEP).map(|n| {
            let next = 7 + (n + 1) % DEEP;
            format!("[0 << /S /P /Pg 3 0 R /K {next} 0 R >>]")
        }));
        let mut doc = tagged("/K 6 0 R", more);
        // No content on the one page given, so all is looked through.
        let page = Some(ObjId::new(4, 0));
        let mut elements = Elements::new([page]);
        assert_eq!(elements.page(&doc, &[Object::Ref(ObjId::new(6, 0))]), page);
        let structure = Structure::new(&doc, &pages(&[3, 4]));
        assert!(structure.broken);
        let kept = pages(&[3]);
        let stay = structure.stay(&kept);
        structure.select(&mut doc, &stay, &kept).expect("writes");
    }
}
