//! The page edit handle: one `Store` transaction and the open view from before it for reading. The
//! page containers (`/Contents`, `/Annots`, `/Resources` and the category subdictionaries) are
//! written by the edit into the page's own dictionary as a direct object: an indirect or inherited
//! container is copied, the former object is not touched (R9).
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::{
    Body, Dict, Error, ErrorKind, Name, ObjId, Object, Parsed, Put, Store, Txn, Warning,
};

use super::dates;
use super::pages::{EditOptions, Edited, Removed, Shape, argument, edit_warning};
use super::{Batch, Open};
use crate::document::Document;
use crate::read::{Ends, number, reach_in};
use crate::resources::Category;
use crate::tree::{RESOURCES, Tree};
use crate::value::{Target, navigate};

mod pool;

/// The handle of [`Document::edit_pages`]: reading pages with the edits of the transaction,
/// container edits and raw edits of the same transaction ([`PageEdit::batch`]).
pub struct PageEdit<'a> {
    batch: Batch<'a>,
    tree: &'a Tree,
    shape: Shape<'a>,
    /// The category dictionaries written by this transaction: equal ones are one object.
    pool: pool::Pool,
}

/// A transaction rollback if the handle did not reach the end: an error or a panic in the closure.
struct Rollback<'a> {
    store: &'a mut Store,
    txn: Option<Txn>,
}

impl Drop for Rollback<'_> {
    fn drop(&mut self) {
        if let Some(txn) = self.txn.take() {
            self.store.rollback(txn);
        }
    }
}

impl Batch<'_> {
    /// `source` is transferred here: its strings, names and keys have room for one copy of all of
    /// them ([`ifpdf_cos::Store::add_text_room`]).
    pub(crate) fn add_text_room(&mut self, source: &Document) {
        self.store.add_text_room(source.store.text_room());
    }
}

impl Document {
    /// Editing pages in one transaction (R2): `f` reads and edits through [`PageEdit`]; an error or
    /// a panic in `f`, or a rebuild error, rolls back everything. The opening view is rebuilt once,
    /// at exit, if the edits touched it.
    pub fn edit_pages<T>(
        &mut self,
        f: impl FnOnce(&mut PageEdit<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.editable()?;
        let txn = self.store.begin()?;
        let mut guard = Rollback {
            store: &mut self.store,
            txn: Some(txn),
        };
        let value = {
            let mut edit = PageEdit {
                batch: Batch {
                    store: &mut *guard.store,
                    ends: Ends::default(),
                },
                tree: &self.tree,
                shape: Shape::new(&self.tree),
                pool: pool::Pool::default(),
            };
            f(&mut edit)
        }?;
        let txn = guard.txn.take();
        drop(guard);
        let open = Open { doc: self, txn };
        open.finish()?;
        Ok(value)
    }

    /// [`PageEdit::add_resource`] in its own transaction.
    pub fn add_resource(
        &mut self,
        page: usize,
        category: Category,
        value: Object,
        hint: Option<Name>,
        avoid: &BTreeSet<Name>,
    ) -> Result<Name, Error> {
        self.edit_pages(|edit| edit.add_resource(page, category, value, hint, avoid))
    }

    /// [`PageEdit::add_annotation`] in its own transaction.
    pub fn add_annotation(&mut self, page: usize, dict: Dict) -> Result<ObjId, Error> {
        self.edit_pages(|edit| edit.add_annotation(page, dict))
    }

    /// [`PageEdit::remove_annotation`] in its own transaction.
    pub fn remove_annotation(&mut self, page: usize, id: ObjId) -> Result<Removed, Error> {
        self.edit_pages(|edit| edit.remove_annotation(page, id))
    }
}

fn malformed(object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Malformed,
        message: message.into(),
        object,
        offset: None,
    }
}

/// The object by the reference `id` past a reference chain (ISO 32000-2 §7.3.10): the end's
/// number and its object, `None` for an undefined one; a chain that loops refuses, naming
/// `what`. `ends` is the memo of one read: the edits of the transaction may change a chain.
fn reach(
    store: &Store,
    ends: &Ends,
    id: ObjId,
    what: &str,
) -> Result<(ObjId, Option<Arc<Parsed>>), Error> {
    reach_in(store, ends, id, Some(id), what)
}

/// A value by reference (not a stream), a reference chain to its end (§7.3.10); a direct one — as
/// is; `null` and a missing one — `None`; a chain that loops refuses, naming `what`.
fn resolve(
    store: &Store,
    ends: &Ends,
    object: &Object,
    what: &str,
) -> Result<Option<Object>, Error> {
    match object {
        Object::Ref(id) => match reach(store, ends, *id, what)?
            .1
            .as_deref()
            .map(|parsed| &parsed.body)
        {
            Some(Body::Object(Object::Null)) | None => Ok(None),
            Some(Body::Object(object)) => Ok(Some(object.clone())),
            Some(Body::Stream(_)) => Err(malformed(Some(*id), "a non-stream was expected")),
        },
        Object::Null => Ok(None),
        other => Ok(Some(other.clone())),
    }
}

/// A dictionary by reference or direct; none — an empty one; not a dictionary — a refusal.
fn dict_value(
    store: &Store,
    ends: &Ends,
    object: Option<&Object>,
    place: ObjId,
    what: &str,
) -> Result<Dict, Error> {
    match object
        .map(|object| resolve(store, ends, object, what))
        .transpose()?
        .flatten()
    {
        None => Ok(Dict::default()),
        Some(Object::Dict(dict)) => Ok(dict),
        Some(_) => Err(malformed(
            Some(place),
            format!("{what} is not a dictionary"),
        )),
    }
}

/// The `/Resources` of a page or node: `null` and a missing object, also at the end of a reference
/// chain, give `None`: the key is absent (ISO 32000-2, 7.3.7 and 7.3.10), as when reading the page
/// (`Page::resources`); a non-dictionary and a chain that loops refuse.
fn resources_value(
    store: &Store,
    ends: &Ends,
    object: &Object,
    place: ObjId,
) -> Result<Option<Dict>, Error> {
    match resolve(store, ends, object, "/Resources")? {
        Some(Object::Dict(dict)) => Ok(Some(dict)),
        Some(_) => Err(malformed(Some(place), "/Resources is not a dictionary")),
        None => Ok(None),
    }
}

/// The items of an array by reference or direct; none — empty; not an array — a refusal.
fn array_value(
    store: &Store,
    ends: &Ends,
    object: Option<&Object>,
    place: ObjId,
    what: &str,
) -> Result<Vec<Object>, Error> {
    match object
        .map(|object| resolve(store, ends, object, what))
        .transpose()?
        .flatten()
    {
        None => Ok(Vec::new()),
        Some(Object::Array(items)) => Ok(items),
        Some(_) => Err(malformed(Some(place), format!("{what} is not an array"))),
    }
}

/// The dictionary of the object `id`, a reference chain to its end (§7.3.10).
fn dict_in(store: &Store, ends: &Ends, id: ObjId) -> Result<Dict, Error> {
    Ok(dict_at(store, ends, id)?.1)
}

/// [`dict_in`] with the number of the object read: the end of the chain of `id`.
fn dict_at(store: &Store, ends: &Ends, id: ObjId) -> Result<(ObjId, Dict), Error> {
    let what = format!("object {}", number(id));
    let (end, parsed) = reach(store, ends, id, &what)?;
    match parsed.as_deref().map(|parsed| &parsed.body) {
        Some(Body::Object(Object::Dict(dict))) => Ok((end, dict.clone())),
        _ => Err(malformed(
            Some(id),
            format!("object {} is not a dictionary", number(id)),
        )),
    }
}

/// The greatest `N` among the names `pdfeN` where `N` is non-empty ASCII digits (no sign) that fit
/// `u64`. With no such name it is 0.
pub fn largest_pdfe<'n>(names: impl Iterator<Item = &'n Name>) -> u64 {
    names
        .filter_map(|name| {
            let digits = name.as_bytes().strip_prefix(b"pdfe")?;
            if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            std::str::from_utf8(digits).ok()?.parse::<u64>().ok()
        })
        .max()
        .unwrap_or(0)
}

/// A name is free: it is neither in the category nor in `avoid`.
fn free(entries: &Dict, avoid: &BTreeSet<Name>, name: &Name) -> bool {
    !entries.contains_key(name.as_bytes()) && !avoid.contains(name)
}

/// A free resource name `pdfeN` for the category `entries` (ISO 32000-2 §7.8.3): a name neither
/// among the keys of `entries` nor in `avoid`.
///
/// It is `pdfe` + ([`largest_pdfe`] over the keys and `avoid`) + 1, if neither holds it. On a
/// counter overflow (the name `/pdfe18446744073709551615`) or a taken name, it is the smallest free
/// `pdfeK` for K = 1, 2, …: among the first (keys + `avoid` + 1) numbers one is always free, so the
/// result is always `Some`.
pub fn free_pdfe(entries: &Dict, avoid: &BTreeSet<Name>) -> Option<Name> {
    let largest = largest_pdfe(entries.iter().map(|(name, _)| name).chain(avoid.iter()));
    if let Some(next) = largest.checked_add(1) {
        let name = Name::new(format!("pdfe{next}"));
        if free(entries, avoid, &name) {
            return Some(name);
        }
    }
    let bound = (entries.len() as u64)
        .saturating_add(avoid.len() as u64)
        .saturating_add(1);
    (1..=bound)
        .map(|number| Name::new(format!("pdfe{number}")))
        .find(|name| free(entries, avoid, name))
}

/// The resource `hint`: an empty name or one with a byte 0 — `edit.argument`.
fn check_hint(hint: Option<&Name>) -> Result<(), Error> {
    match hint {
        Some(hint) if hint.as_bytes().contains(&0) || hint.as_bytes().is_empty() => Err(argument(
            "resource name is empty or contains byte 0 (ISO 32000-1 §7.3.5)",
        )),
        _ => Ok(()),
    }
}

/// The new resources of one page before writing ([`PageEdit::add_resources`]): `/Resources` is read
/// once, categories at first access.
struct NewResources<'v> {
    page: ObjId,
    resources: Dict,
    avoid: &'v BTreeSet<Name>,
    /// The index of category references — for a batch of more than one item; one edit makes do with
    /// a scan, as before.
    index: bool,
    categories: BTreeMap<Category, Entries>,
    /// The categories with new names — in the order of the first new name: this way the keys are
    /// appended to `/Resources` as with editing one at a time.
    order: Vec<Category>,
    /// The same in the order of the last new name: this way equal dictionaries become objects in
    /// the order of editing one at a time.
    last: Vec<Category>,
}

/// A category in a batch: the pairs; at the first need — the name of each reference value (the
/// first in dictionary order not from `avoid` — as a search for an equal value) and the greatest
/// `N` of the names `pdfeN` of the category and `avoid`; the new pairs update them.
struct Entries {
    dict: Dict,
    refs: Option<BTreeMap<ObjId, Name>>,
    largest: Option<u64>,
}

impl Entries {
    /// The name of an equal value not from `avoid`, the first in dictionary order; a reference with
    /// `index` — by object number.
    fn equal(&mut self, value: &Object, avoid: &BTreeSet<Name>, index: bool) -> Option<Name> {
        if let (Object::Ref(id), true) = (value, index) {
            let dict = &self.dict;
            let refs = self.refs.get_or_insert_with(|| {
                let mut refs = BTreeMap::new();
                for (name, item) in dict.iter() {
                    if let Object::Ref(id) = item
                        && !avoid.contains(name)
                    {
                        refs.entry(*id).or_insert_with(|| name.clone());
                    }
                }
                refs
            });
            return refs.get(id).cloned();
        }
        self.dict
            .iter()
            .find(|(name, item)| *item == value && !avoid.contains(*name))
            .map(|(name, _)| name.clone())
    }

    /// A free `pdfeN`, as [`free_pdfe`]: the greatest used `N` is known after the first time.
    fn next_pdfe(&mut self, avoid: &BTreeSet<Name>) -> Option<Name> {
        let dict = &self.dict;
        let largest = *self.largest.get_or_insert_with(|| {
            largest_pdfe(dict.iter().map(|(name, _)| name).chain(avoid.iter()))
        });
        if let Some(next) = largest.checked_add(1) {
            let name = Name::new(format!("pdfe{next}"));
            if free(&self.dict, avoid, &name) {
                return Some(name);
            }
        }
        free_pdfe(&self.dict, avoid)
    }

    fn insert(&mut self, name: Name, value: Object) {
        if let Some(largest) = &mut self.largest {
            *largest = (*largest).max(largest_pdfe(std::iter::once(&name)));
        }
        if let (Some(refs), Object::Ref(id)) = (&mut self.refs, &value) {
            refs.entry(*id).or_insert_with(|| name.clone());
        }
        self.dict.insert(name, value);
    }
}

impl<'v> NewResources<'v> {
    fn read(
        edit: &PageEdit<'_>,
        page: usize,
        avoid: &'v BTreeSet<Name>,
        index: bool,
    ) -> Result<Self, Error> {
        Ok(NewResources {
            page: edit.page_id(page)?,
            resources: edit.resources(page)?,
            avoid,
            index,
            categories: BTreeMap::new(),
            order: Vec::new(),
            last: Vec::new(),
        })
    }

    /// The step of [`PageEdit::add_resource`] without writing the page.
    fn add(
        &mut self,
        store: &Store,
        ends: &Ends,
        category: Category,
        value: Object,
        hint: Option<Name>,
    ) -> Result<Name, Error> {
        let avoid = self.avoid;
        let entries = match self.categories.entry(category) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let key = category.key();
                let dict = dict_value(
                    store,
                    ends,
                    self.resources.get(key.as_bytes()),
                    self.page,
                    key,
                )?;
                entry.insert(Entries {
                    dict,
                    refs: None,
                    largest: None,
                })
            }
        };
        if let Some(name) = entries.equal(&value, avoid, self.index) {
            return Ok(name);
        }
        let name = match hint {
            Some(hint)
                if hint.as_bytes().len() <= NAME_MAX && free(&entries.dict, avoid, &hint) =>
            {
                hint
            }
            _ => entries.next_pdfe(avoid).ok_or_else(|| {
                Error::new(
                    ErrorKind::Unsupported,
                    "no free name pdfeN for the resource",
                )
            })?,
        };
        // The last line of defence: a used name is not written — a foreign resource is not
        // overwritten (principle 1).
        if !free(&entries.dict, avoid, &name) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                format!(
                    "resource name /{} is taken",
                    String::from_utf8_lossy(name.as_bytes())
                ),
            ));
        }
        entries.insert(name.clone(), value);
        if !self.order.contains(&category) {
            self.order.push(category);
        }
        self.last.retain(|each| *each != category);
        self.last.push(category);
        Ok(name)
    }

    /// The categories with new names — into the page's resources (R9), the page dictionary — in one
    /// write; no new names — the page is not written. A direct category dictionary equal to one
    /// that the transaction wrote to another page becomes a reference to one object: those with new
    /// names, and all others where `/Resources` is new to the page dictionary.
    fn write(mut self, edit: &mut PageEdit<'_>) -> Result<(), Error> {
        if self.order.is_empty() {
            return Ok(());
        }
        for category in &self.order {
            if let Some(entries) = self.categories.remove(category) {
                self.resources
                    .insert(Name::new(category.key()), Object::Dict(entries.dict));
            }
        }
        let before = dict_in(edit.batch.store(), edit.batch.ends(), self.page)?;
        let own = matches!(before.get(b"Resources"), Some(Object::Dict(_)));
        let others = CATEGORIES
            .into_iter()
            .filter(|category| !own && !self.last.contains(category));
        for category in others.chain(self.last.iter().copied()) {
            let key = category.key();
            let Some(Object::Dict(entries)) = self.resources.get(key.as_bytes()) else {
                continue;
            };
            let place = edit
                .pool
                .place(&mut edit.batch, self.page, category, entries)?;
            if let Some(object) = place {
                self.resources.insert(Name::new(key), object);
            }
        }
        let mut dict = before.clone();
        dict.insert(Name::new("Resources"), Object::Dict(self.resources));
        edit.put_page(self.page, &before, dict)
    }
}

/// The categories in one order of the pool.
const CATEGORIES: [Category; 7] = [
    Category::ExtGState,
    Category::ColorSpace,
    Category::Pattern,
    Category::Shading,
    Category::XObject,
    Category::Font,
    Category::Properties,
];

/// The greatest name length readers expect (ISO 32000-1, Annex C, Table C.1).
const NAME_MAX: usize = 127;

impl<'a> PageEdit<'a> {
    /// Raw edits of the same transaction: new streams, object edits. Edits of tree keys (`/Kids`,
    /// `/Parent`, inheritable attributes) made through it are not seen by the handle's reading — it
    /// sees the view from before the transaction; after exit the view is rebuilt.
    pub fn batch(&mut self) -> &mut Batch<'a> {
        &mut self.batch
    }

    pub fn page_count(&self) -> usize {
        self.tree.pages.len()
    }

    /// The page object number: a repeated page and a direct dictionary — `Unsupported`.
    pub fn page_id(&self, page: usize) -> Result<ObjId, Error> {
        self.shape.page(page).map(|(_, id)| id)
    }

    /// The page dictionary with the edits of the transaction.
    pub fn page_dict(&self, page: usize) -> Result<Dict, Error> {
        dict_in(self.batch.store(), self.batch.ends(), self.page_id(page)?)
    }

    /// The effective resources of the page: its own (with the edits of the transaction) or
    /// inherited — the source by the view from before the transaction; nowhere — an empty
    /// dictionary. A `/Resources` that is `null` or a missing object, also past a reference chain,
    /// is absent (ISO 32000-2, 7.3.7 and 7.3.10): the value above it counts.
    pub fn resources(&self, page: usize) -> Result<Dict, Error> {
        let (record, id) = self.shape.page(page)?;
        let store = self.batch.store();
        let ends = self.batch.ends();
        let dict = dict_in(store, ends, id)?;
        if let Some(own) = dict.get(b"Resources")
            && let Some(own) = resources_value(store, ends, own, id)?
        {
            return Ok(own);
        }
        let mut above = Some(self.shape.parent_of(record)?);
        while let Some(node) = above {
            let Some(source) = self.shape.source(node, RESOURCES, store) else {
                break;
            };
            let Some(holder) = self.tree.records.get(source) else {
                break;
            };
            let Some(parsed) = store.get(holder.holder)? else {
                break;
            };
            let value = match navigate(&parsed, &holder.path) {
                Some(Target::Object(Object::Dict(node))) => node.get(b"Resources"),
                _ => None,
            };
            if let Some(value) = value
                && let Some(found) = resources_value(store, ends, value, holder.holder)?
            {
                return Ok(found);
            }
            // The root has no node above it.
            above = self.shape.parent_of(source).ok();
        }
        Ok(Dict::default())
    }

    /// The `/Contents` parts in order.
    pub fn contents(&self, page: usize) -> Result<Vec<ObjId>, Error> {
        let id = self.page_id(page)?;
        let store = self.batch.store();
        let ends = self.batch.ends();
        let dict = dict_in(store, ends, id)?;
        match dict.get(b"Contents") {
            None => Ok(Vec::new()),
            // A reference chain to its end (§7.3.10): the stream there is the part.
            Some(Object::Ref(target)) => {
                let (end, parsed) = reach(store, ends, *target, "/Contents")?;
                match parsed.as_deref().map(|parsed| &parsed.body) {
                    Some(Body::Stream(_)) => Ok(vec![end]),
                    Some(Body::Object(Object::Array(items))) => {
                        Ok(items.iter().filter_map(Object::as_ref_id).collect())
                    }
                    _ => Err(malformed(
                        Some(id),
                        "/Contents is neither a stream nor an array",
                    )),
                }
            }
            Some(Object::Array(items)) => Ok(items.iter().filter_map(Object::as_ref_id).collect()),
            Some(_) => Err(malformed(
                Some(id),
                "/Contents is neither a stream nor an array",
            )),
        }
    }

    /// The `/Annots` references in order.
    pub fn annots(&self, page: usize) -> Result<Vec<ObjId>, Error> {
        Ok(self
            .annot_items(page)?
            .iter()
            .filter_map(Object::as_ref_id)
            .collect())
    }

    fn annot_items(&self, page: usize) -> Result<Vec<Object>, Error> {
        let id = self.page_id(page)?;
        let store = self.batch.store();
        let ends = self.batch.ends();
        let dict = dict_in(store, ends, id)?;
        array_value(store, ends, dict.get(b"Annots"), id, "/Annots")
    }

    /// Write the page dictionary, if it changed.
    fn put_page(&mut self, id: ObjId, before: &Dict, dict: Dict) -> Result<(), Error> {
        if *before != dict {
            self.batch.put(id, Put::Object(Object::Dict(dict)))?;
        }
        Ok(())
    }

    /// A new direct `/Contents` array (R9); an empty list — the key is removed. Does no isolation.
    pub fn set_contents(&mut self, page: usize, parts: &[ObjId]) -> Result<(), Error> {
        let id = self.page_id(page)?;
        let before = dict_in(self.batch.store(), self.batch.ends(), id)?;
        let mut dict = before.clone();
        if parts.is_empty() {
            dict.remove(b"Contents");
        } else {
            dict.insert(
                Name::new("Contents"),
                Object::Array(parts.iter().map(|part| Object::Ref(*part)).collect()),
            );
        }
        self.put_page(id, &before, dict)
    }

    /// A page resource under a free name (R12): an equal value under a name not from `avoid` — the
    /// same name without an edit; otherwise `hint`, if it is free (not in the category and not in
    /// `avoid`), or `pdfeN` from the largest used `pdfeN` + 1. The new name is written into the
    /// page resources (R9). A `hint` with byte 0 — `edit.argument`; longer than 127 bytes (Annex C)
    /// — not taken, the name is `pdfeN`.
    ///
    /// Pages share within one [`Document::edit_pages`] only: the first page keeps its new category
    /// dictionary direct, and when a later page comes to an equal one, both refer to one new
    /// object. That object is never edited: a further addition gives its page a dictionary of its
    /// own. An object that its last page has left stays in the file unreferenced, so a call that
    /// adds one resource to all pages, then the next to all pages, leaves one per round; for
    /// several resources of a page use [`PageEdit::add_resources`].
    pub fn add_resource(
        &mut self,
        page: usize,
        category: Category,
        value: Object,
        hint: Option<Name>,
        avoid: &BTreeSet<Name>,
    ) -> Result<Name, Error> {
        check_hint(hint.as_ref())?;
        let mut pending = NewResources::read(self, page, avoid, false)?;
        let name = pending.add(self.batch.store(), self.batch.ends(), category, value, hint)?;
        pending.write(self)?;
        Ok(name)
    }

    /// Many page resources in one edit: the result is as of [`PageEdit::add_resource`] for each item in
    /// order (the same names, the same dictionaries, the same key order; which equal dictionaries of
    /// the pages are one object may differ), but `/Resources` is read once and the page dictionary is
    /// written once. An equal reference value is looked up by object number, the next `pdfeN` — from
    /// the largest used one without enumeration: the time is by the number of items and the size of
    /// categories, not their product. The `hint` of all items is checked before the page is read.
    pub fn add_resources(
        &mut self,
        page: usize,
        items: Vec<(Category, Object, Option<Name>)>,
        avoid: &BTreeSet<Name>,
    ) -> Result<Vec<Name>, Error> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        for (_, _, hint) in &items {
            check_hint(hint.as_ref())?;
        }
        let mut pending = NewResources::read(self, page, avoid, items.len() > 1)?;
        let mut names = Vec::with_capacity(items.len());
        for (category, value, hint) in items {
            names.push(pending.add(
                self.batch.store(),
                self.batch.ends(),
                category,
                value,
                hint,
            )?);
        }
        pending.write(self)?;
        Ok(names)
    }

    /// A new page annotation (R13): `/Subtype` (a name) and `/Rect` (4 numbers) are required, `/P`
    /// is a reference to the page (another one — `edit.argument`); a widget — `Unsupported`. The
    /// new object goes by reference to the end of `/Annots` (R9).
    pub fn add_annotation(&mut self, page: usize, mut dict: Dict) -> Result<ObjId, Error> {
        let subtype = dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .ok_or_else(|| argument("annotation has no /Subtype (a name, Table 164)"))?
            .to_vec();
        let rect = matches!(dict.get(b"Rect"), Some(Object::Array(items))
            if items.len() == 4
                && items.iter().all(|item| matches!(item, Object::Int(_) | Object::Real(_))));
        if !rect {
            return Err(argument("annotation has no /Rect of 4 numbers (Table 164)"));
        }
        if subtype == b"Widget" {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "widget is an /AcroForm field: the 'Transfer' task",
            ));
        }
        let id = self.page_id(page)?;
        match dict.get(b"P") {
            None => {
                dict.insert(Name::new("P"), Object::Ref(id));
            }
            Some(Object::Ref(target)) if *target == id => {}
            Some(_) => return Err(argument("annotation /P is not this page")),
        }
        let mut items = self.annot_items(page)?;
        let annot = self.batch.add(Put::Object(Object::Dict(dict)))?;
        items.push(Object::Ref(annot));
        let before = dict_in(self.batch.store(), self.batch.ends(), id)?;
        let mut page_dict = before.clone();
        page_dict.insert(Name::new("Annots"), Object::Array(items));
        self.put_page(id, &before, page_dict)?;
        Ok(annot)
    }

    /// A new page `/Annots` in one call: a direct array `items` in the page dictionary (R9; the
    /// previous indirect array is not touched), an empty one — the key is removed. Items are
    /// written as given: what is not an annotation, the caller carries over as it was. Annotation
    /// objects are not freed; the page dictionary is written only if it changed. The time is by the
    /// length of `items`, without searching `/Annots`.
    pub fn set_annots(&mut self, page: usize, items: Vec<Object>) -> Result<(), Error> {
        let id = self.page_id(page)?;
        let before = dict_in(self.batch.store(), self.batch.ends(), id)?;
        let mut dict = before.clone();
        if items.is_empty() {
            dict.remove(b"Annots");
        } else {
            dict.insert(Name::new("Annots"), Object::Array(items));
        }
        self.put_page(id, &before, dict)
    }

    /// Remove an annotation from the page `/Annots` (R13); the object is not freed. A markup
    /// annotation leaves this page with its popup annotation; a popup alone — `edit.annot_popup`; a
    /// widget — `edit.page_widgets`. Not in `/Annots` — `edit.argument`. The last one — the
    /// `/Annots` key is removed.
    pub fn remove_annotation(&mut self, page: usize, annot: ObjId) -> Result<Removed, Error> {
        let id = self.page_id(page)?;
        let mut items = self.annot_items(page)?;
        if !items.contains(&Object::Ref(annot)) {
            return Err(argument(format!(
                "annotation {} is not in /Annots of page {page}",
                number(annot)
            )));
        }
        let store = self.batch.store();
        let ends = self.batch.ends();
        let dict = dict_in(store, ends, annot).unwrap_or_default();
        let subtype = dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .map(<[u8]>::to_vec);
        let mut gone = vec![Object::Ref(annot)];
        let mut warnings = Vec::new();
        match subtype.as_deref() {
            Some(b"Popup") => warnings.push(edit_warning(
                "edit.annot_popup",
                Some(annot),
                format!(
                    "popup annotation {} was removed from page {page} separately: /Popup of its parent is not edited",
                    number(annot)
                ),
            )),
            Some(b"Widget") => warnings.push(edit_warning(
                "edit.page_widgets",
                Some(annot),
                format!(
                    "widget {} of page {page} stays an /AcroForm field",
                    number(annot)
                ),
            )),
            _ => {}
        }
        if subtype.as_deref() != Some(b"Popup")
            && let Some(Object::Ref(popup)) = dict.get(b"Popup")
            && items.contains(&Object::Ref(*popup))
        {
            gone.push(Object::Ref(*popup));
        }
        items.retain(|item| !gone.contains(item));
        let before = dict_in(self.batch.store(), self.batch.ends(), id)?;
        let mut page_dict = before.clone();
        if items.is_empty() {
            page_dict.remove(b"Annots");
        } else {
            page_dict.insert(Name::new("Annots"), Object::Array(items));
        }
        self.put_page(id, &before, page_dict)?;
        Ok(Removed { warnings })
    }

    /// `/LastModified` of pages and forms with `/PieceInfo` whose content the edit changed, and
    /// `/ModDate` of the `/Info` dictionary when the catalog has `/PieceInfo` (R15). The date is
    /// `modified`, otherwise the largest of the data dates and the previous one + 1 s; an
    /// unparseable `modified` — `edit.argument`. Without `/PieceInfo` nothing is touched.
    pub fn touch_contents(
        &mut self,
        pages: &[usize],
        forms: &[ObjId],
        options: &EditOptions,
    ) -> Result<Edited, Error> {
        let ticket = match &options.modified {
            Some(text) => Some(dates::parse(text).ok_or_else(|| {
                argument(format!(
                    "edit date is not per ISO 32000-1 §7.9.4: {}",
                    String::from_utf8_lossy(text)
                ))
            })?),
            None => None,
        };
        let mut warnings = Vec::new();
        if pages.is_empty() && forms.is_empty() {
            return Ok(Edited { warnings });
        }
        let mut seen = BTreeSet::new();
        for &page in pages {
            if !seen.insert(page) {
                continue;
            }
            let id = self.page_id(page)?;
            let before = dict_in(self.batch.store(), self.batch.ends(), id)?;
            let Some(piece) = before.get(b"PieceInfo") else {
                continue;
            };
            let piece = dict_value(
                self.batch.store(),
                self.batch.ends(),
                Some(piece),
                id,
                "/PieceInfo",
            )?;
            let (date, coincided) =
                self.choose(&piece, before.get(b"LastModified"), ticket, options)?;
            let mut dict = before.clone();
            dict.insert(Name::new("LastModified"), Object::Str(date.clone()));
            self.put_page(id, &before, dict)?;
            warnings.push(piece_warning(
                format!("of page {page}"),
                Some(id),
                "/LastModified",
                &date,
                coincided,
            ));
        }
        let mut done = BTreeSet::new();
        for &form in forms {
            if !done.insert(form) {
                continue;
            }
            let store = self.batch.store();
            let ends = self.batch.ends();
            // A form by a reference chain: the stream at its end is touched.
            let what = format!("form {}", number(form));
            let (end, parsed) = reach(store, ends, form, &what)?;
            let stream_dict = match parsed.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Stream(stream)) => stream.dict.clone(),
                _ => continue,
            };
            let Some(piece) = stream_dict.get(b"PieceInfo") else {
                continue;
            };
            let piece = dict_value(store, ends, Some(piece), form, "/PieceInfo")?;
            let (date, coincided) =
                self.choose(&piece, stream_dict.get(b"LastModified"), ticket, options)?;
            let value = Object::Str(date.clone());
            self.batch.edit(end, |put| {
                if let Put::Stream { dict, .. } = put {
                    dict.insert(Name::new("LastModified"), value);
                }
                Ok(())
            })?;
            warnings.push(piece_warning(
                format!("of form {}", number(form)),
                Some(form),
                "/LastModified",
                &date,
                coincided,
            ));
        }
        self.touch_catalog(ticket, options, &mut warnings)?;
        Ok(Edited { warnings })
    }

    /// `/ModDate` of the `/Info` dictionary when the catalog has `/PieceInfo` (§14.5, Table 317):
    /// `/Info` is copied with the new key under the same number; no `/Info` — a new dictionary.
    fn touch_catalog(
        &mut self,
        ticket: Option<dates::Moment>,
        options: &EditOptions,
        warnings: &mut Vec<Warning>,
    ) -> Result<(), Error> {
        let store = self.batch.store();
        let ends = self.batch.ends();
        let Some(root) = store.root() else {
            return Ok(());
        };
        let catalog = dict_in(store, ends, root)?;
        let Some(piece) = catalog.get(b"PieceInfo") else {
            return Ok(());
        };
        let piece = dict_value(store, ends, Some(piece), root, "/PieceInfo of the catalog")?;
        // The trailer `/Info` is indirect: the model does not open a direct dictionary.
        let info = match store.trailer().get(b"Info") {
            Some(Object::Ref(id)) => Some(*id),
            None => None,
            Some(_) => return Err(malformed(Some(root), "trailer /Info is not a reference")),
        };
        // `/Info` by a reference chain: the dictionary at its end is written.
        let (info, before) = match info {
            Some(id) => {
                let (end, dict) = dict_at(store, ends, id)?;
                (Some(end), dict)
            }
            None => (None, Dict::default()),
        };
        let (date, coincided) = self.choose(&piece, before.get(b"ModDate"), ticket, options)?;
        let mut dict = before;
        dict.insert(Name::new("ModDate"), Object::Str(date.clone()));
        match info {
            Some(id) => self.batch.put(id, Put::Object(Object::Dict(dict)))?,
            None => {
                let id = self.batch.add(Put::Object(Object::Dict(dict)))?;
                self.batch
                    .set_trailer(Name::new("Info"), Some(Object::Ref(id)))?;
            }
        }
        warnings.push(piece_warning(
            "of the catalog".to_string(),
            Some(root),
            "/ModDate of the /Info dictionary",
            &date,
            coincided,
        ));
        Ok(())
    }

    /// The date for an object with data `piece` and the previous date `previous` (R15): the ticket
    /// date, if it is not equal to the date of any of the data; otherwise the largest of the
    /// parseable data dates and the previous one + 1 s; none — `D:19700101000000Z`.
    fn choose(
        &self,
        piece: &Dict,
        previous: Option<&Object>,
        ticket: Option<dates::Moment>,
        options: &EditOptions,
    ) -> Result<(Vec<u8>, bool), Error> {
        let store = self.batch.store();
        let ends = self.batch.ends();
        let mut data = Vec::new();
        for (_, value) in piece.iter() {
            let Ok(Some(Object::Dict(entry))) = resolve(store, ends, value, "/PieceInfo entry")
            else {
                continue;
            };
            if let Some(Object::Str(text)) = entry
                .get(b"LastModified")
                .and_then(|date| resolve(store, ends, date, "/LastModified").ok().flatten())
                && let Some(instant) = dates::parse(&text)
            {
                data.push(instant);
            }
        }
        let coincided = ticket.is_some_and(|ticket| data.contains(&ticket));
        if let (Some(_), Some(text), false) = (ticket, &options.modified, coincided) {
            return Ok((text.clone(), false));
        }
        let previous = previous
            .and_then(|date| resolve(store, ends, date, "/LastModified").ok().flatten())
            .and_then(|date| match date {
                Object::Str(text) => dates::parse(&text),
                _ => None,
            });
        let latest = data.iter().copied().chain(previous).max();
        let date = match latest {
            Some(latest) => dates::format(latest.saturating_add(1)),
            None => dates::format(0),
        };
        Ok((date, coincided))
    }
}

fn piece_warning(
    whose: String,
    object: Option<ObjId>,
    key: &str,
    date: &[u8],
    coincided: bool,
) -> Warning {
    let note = if coincided {
        "; the ticket date matches the application data date"
    } else {
        ""
    };
    edit_warning(
        "edit.piece_info",
        object,
        format!(
            "application data (/PieceInfo) {whose} relate to the previous content: {key} updated to {}{note}",
            String::from_utf8_lossy(date)
        ),
    )
}
