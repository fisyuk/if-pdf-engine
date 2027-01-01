//! Joining inputs: what the document of a later input, one that does not give the output its
//! first page, brings besides its pages. `Transfer::pages` carries pages and annotations; the
//! names, bookmarks, labels, fields and attachments are carried here by the public steps of the
//! transfer, in one transaction with the pages.
//!
//! 1. [`settle`]: the document of the input is private to the run, so its own names are settled in
//!    it before the transfer: a link never leads by a name into another file.
//! 2. [`Join::add`]: pages, then what refers to them.
//! 3. [`Join::finish`]: the structures of the catalog, collected over all inputs, are written once.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{
    Batch, Body, Chain, Dict, Document, Error, Name, ObjId, Object, Put, Transfer, Warning,
};

use super::links::{self, Used};
use super::structure::Elements;
use names::Names;

mod annots;
pub(crate) mod copies;
mod digest;
pub(crate) mod fields;
mod files;
pub(crate) mod labels;
pub(crate) mod names;
pub(crate) mod outline;
#[cfg(test)]
pub(crate) mod tests;

/// The trees of `/Names` that nothing on a page leads into but scripts (Table 32); gs writes none
/// of them, and those of a later input are not carried.
const OTHER_TREES: [&str; 7] = [
    "AP",
    "Pages",
    "Templates",
    "IDS",
    "URLS",
    "AlternatePresentations",
    "Renditions",
];

/// The output document while later inputs are joined to it.
#[derive(Default)]
pub(crate) struct Join {
    names: Option<Destinations>,
    /// Begun by the first input with bookmarks after the first one.
    outline: Option<outline::Output>,
    /// Begun by the first later input.
    fields: Option<fields::Output>,
    /// Begun by the first later input with attachments.
    files: Option<files::Output>,
    /// Names that the selection of the first input removed.
    gone: Used,
    /// Names that links of the first input use in vain.
    unknown: Option<Used>,
    /// The names of fields in its actions and locks are taken.
    reserved: bool,
    /// The top-level bookmarks the last input brought.
    pub tops: usize,
}

/// The destination names of the output.
#[derive(Default)]
struct Destinations {
    /// Names not to add: the output has them, or a link of the first input uses them in vain.
    strings: BTreeSet<Vec<u8>>,
    names: BTreeSet<Vec<u8>>,
    new_strings: Vec<(Vec<u8>, Object)>,
    new_names: Vec<(Vec<u8>, Object)>,
}

impl Destinations {
    fn has(&self, name: &[u8]) -> bool {
        self.strings.contains(name) || self.names.contains(name)
    }
}

/// What came of [`Join::add`]: the lines of the input, without `Warning: ` and the label.
#[derive(Default)]
pub(crate) struct Added {
    pub lines: Vec<(&'static str, String)>,
    /// The warnings of the transfer.
    pub warnings: Vec<Warning>,
}

impl Added {
    fn line(&mut self, code: &'static str, text: String) {
        self.lines.push((code, text));
    }
}

/// The selected pages of an input by their objects.
pub(crate) struct Pages {
    /// Every page object of the document, in page order (`None`: direct in `/Kids`).
    all: Vec<Option<ObjId>>,
    /// The first number of each selected page.
    selected: BTreeMap<ObjId, usize>,
    /// The pages selected, each once.
    numbers: BTreeSet<usize>,
    /// The place of each in the selection, the first one of a repeated page.
    places: BTreeMap<usize, usize>,
    /// The pages of the output before those of the input.
    before: usize,
}

impl Pages {
    pub(crate) fn new(doc: &Document, pages: &[usize]) -> Pages {
        let all: Vec<Option<ObjId>> = (1..=doc.page_count())
            .map(|n| {
                doc.page_value(n)
                    .and_then(Result::ok)
                    .and_then(|page| page.id())
            })
            .collect();
        let numbers: BTreeSet<usize> = pages.iter().copied().collect();
        let mut selected = BTreeMap::new();
        for &n in &numbers {
            if let Some(id) = all.get(n - 1).copied().flatten() {
                selected.entry(id).or_insert(n);
            }
        }
        let mut places = BTreeMap::new();
        for (place, &n) in pages.iter().enumerate() {
            places.entry(n).or_insert(place);
        }
        Pages {
            all,
            selected,
            numbers,
            places,
            before: 0,
        }
    }
}

pub(crate) use fields::XFA;

/// What an object is to [`settle`]: only by its place in the document.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
enum Role {
    #[default]
    Other,
    /// An annotation or an outline item: its `/Dest` is a destination.
    Linked,
    /// The `/Annots` array of a selected page.
    Annots,
    /// A `/Lock` dictionary of a signature field: its `/Fields` are names of fields.
    Lock,
}

/// What a `/Dest` or a `/D` holds; the arrays are cut by [`names::short`].
#[derive(Clone)]
enum Found {
    /// A name, and its destination.
    Named(Option<Vec<Object>>),
    Array(Vec<Object>),
    Other,
}

/// What [`Settle::once`] makes of an object.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
    Fields,
    Appearance,
    Target,
    /// The `/N` of a target: the key of an attachment.
    Key,
}

/// A value after the walk.
#[derive(Clone)]
enum Fixed {
    Same,
    New(Object),
    /// An action that goes.
    Gone,
}

/// The new names of the input that the walk writes.
struct Given<'a> {
    fields: &'a mut fields::Names,
    form: &'a mut fields::Output,
    /// The keys of the input's attachments.
    files: &'a BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    /// The items of `/Annots` that go.
    gone: &'a annots::Gone,
    /// Field nodes: their `/DA` and `/Lock` are read as those of annotations.
    nodes: &'a BTreeSet<ObjId>,
}

/// The walk of [`settle`].
struct Settle<'a> {
    given: Given<'a>,
    /// An action runs a script.
    scripts: bool,
    doc: &'a Document,
    own: Names,
    pages: &'a Pages,
    elements: Elements,
    /// Names without a destination on a selected page.
    missing: usize,
    /// Integer pages in local destinations.
    integers: usize,
    /// Null and missing `/Annots` items.
    nulls: usize,
    /// Whether the object at the end of the reference is a GoTo action that goes.
    actions: BTreeMap<ObjId, bool>,
    /// Destinations given by reference, by the end of it.
    dests: BTreeMap<ObjId, Found>,
    /// Other values given by reference, by [`Settle::once`].
    shared: BTreeMap<(ObjId, Kind), Fixed>,
    /// The page that `/P` of a target names, by the end of its reference.
    attached: BTreeMap<ObjId, Option<Option<usize>>>,
    /// The objects it adds, numbered from `next`.
    copies: Vec<Object>,
    next: ObjId,
}

impl Settle<'_> {
    /// The explicit destination of the array `items` with the page as a reference, also in place of
    /// a structure element, for no structure comes along; `None`: the page of an integer is absent
    /// or not selected.
    fn explicit(&mut self, mut items: Vec<Object>) -> Option<Object> {
        let page = self.elements.page(self.doc, &items);
        if let (Some(page), Some(first)) = (page, items.first_mut()) {
            *first = Object::Ref(page);
        } else if let Some(first @ Object::Int(_)) = items.first_mut() {
            self.integers += 1;
            let id = first
                .as_int()
                .and_then(|page| usize::try_from(page).ok())
                .and_then(|page| self.pages.all.get(page).copied().flatten())
                .filter(|id| self.pages.selected.contains_key(id))?;
            *first = Object::Ref(id);
        }
        Some(Object::Array(items))
    }

    /// The value of `/Dest` or `/D`: `None`: it goes.
    fn dest(&mut self, value: &Object) -> Result<Option<Fixed>, Error> {
        let id = names::end(self.doc, value)?;
        let found = match id.and_then(|id| self.dests.get(&id)) {
            Some(known) => known.clone(),
            None => {
                let found = self.found(value)?;
                if let Some(id) = id {
                    self.dests.insert(id, found.clone());
                }
                found
            }
        };
        let dest = match found {
            Found::Other => return Ok(Some(Fixed::Same)),
            Found::Array(items) => {
                // One by reference is written in place, so that the transfer sees its page.
                if id.is_none()
                    && !matches!(items.first(), Some(Object::Int(_)))
                    && self.elements.page(self.doc, &items).is_none()
                {
                    return Ok(Some(Fixed::Same));
                }
                self.explicit(items)
            }
            Found::Named(items) => items
                .and_then(|items| self.explicit(items))
                .filter(|dest| on_selected(dest, self.pages)),
        };
        self.missing += usize::from(dest.is_none());
        Ok(dest.map(Fixed::New))
    }

    fn found(&mut self, value: &Object) -> Result<Found, Error> {
        if let Some(name) = names::atom(self.doc, Some(value))? {
            return Ok(Found::Named(self.own.head(self.doc, &name)?));
        }
        let items = names::look(self.doc, Some(value), names::short)?.flatten();
        Ok(items.map_or(Found::Other, Found::Array))
    }

    /// The new value of an entry, by `make`. One given by reference is made once, as an object of
    /// its own: many may refer to it, and the old object may also stand elsewhere (D13).
    fn once(
        &mut self,
        value: &Object,
        kind: Kind,
        make: impl FnOnce(&mut Self) -> Result<Fixed, Error>,
    ) -> Result<Fixed, Error> {
        let Some(id) = names::end(self.doc, value)? else {
            return make(self);
        };
        if let Some(known) = self.shared.get(&(id, kind)) {
            return Ok(known.clone());
        }
        let fixed = match make(self)? {
            Fixed::New(new) => {
                let at = u32::try_from(self.copies.len()).unwrap_or(u32::MAX);
                let copy = ObjId::new(self.next.num.saturating_add(at), 0);
                self.copies.push(new);
                Fixed::New(Object::Ref(copy))
            }
            fixed => fixed,
        };
        self.shared.insert((id, kind), fixed.clone());
        Ok(fixed)
    }

    /// The object is a GoTo or GoToE action that goes: every reference to it goes too.
    fn action_goes(&mut self, id: ObjId) -> Result<bool, Error> {
        // Many references may lead to one long object: it is looked at once and not cloned (D13).
        let doc = self.doc;
        let id = match doc.follow(id) {
            Ok(Chain::End(end)) => end,
            _ => id,
        };
        if let Some(known) = self.actions.get(&id) {
            return Ok(*known);
        }
        // What does not read is no action here: the transfer reads it if the page needs it.
        let goes = names::look(doc, Some(&Object::Ref(id)), |action| {
            action.as_dict().map(|action| self.goes(action))
        });
        let goes = goes.ok().flatten().flatten().unwrap_or(Ok(false))?;
        self.actions.insert(id, goes);
        Ok(goes)
    }

    /// [`Settle::action_goes`] of the dictionary.
    fn goes(&mut self, action: &Dict) -> Result<bool, Error> {
        #[cfg(test)]
        names::steps::add(action.len());
        let Some(kind) = names::kind(self.doc, action)? else {
            return Ok(false);
        };
        let counts = (self.missing, self.integers);
        let goes = match (kind.as_bytes(), action.get(b"D")) {
            (b"GoTo", Some(dest)) => self.dest(dest)?.is_none(),
            (b"GoToE", _) => self.embedded(action)?.is_none(),
            _ => false,
        };
        if !goes {
            // Counted when the action itself is walked.
            (self.missing, self.integers) = counts;
        }
        Ok(goes)
    }

    /// The `/T` of an embedded go-to into this file (§12.6.4.4, Table 205) with the key its file
    /// has in the output; `None`: the action goes, the output has no such file of this input.
    fn embedded(&mut self, action: &Dict) -> Result<Option<Fixed>, Error> {
        if action.contains_key(b"F") {
            return Ok(Some(Fixed::Same));
        }
        let Some(target) = action.get(b"T") else {
            return Ok(Some(Fixed::Same));
        };
        Ok(
            match self.once(target, Kind::Target, |walk| walk.target(target))? {
                Fixed::Gone => {
                    self.missing += 1;
                    None
                }
                fixed => Some(fixed),
            },
        )
    }

    /// The target dictionary of [`Settle::embedded`]: an attachment by its key, or by the page and
    /// the place of its annotation.
    fn target(&mut self, target: &Object) -> Result<Fixed, Error> {
        let Some(mut target) = names::dict(self.doc, Some(target))? else {
            return Ok(Fixed::Same);
        };
        if !names::is(self.doc, target.get(b"R"), b"C")? {
            return Ok(Fixed::Same);
        }
        let moved = match self.attachment_page(&target)? {
            None => false,
            Some(None) => return Ok(Fixed::Gone),
            Some(Some(n)) => {
                let at = names::int(self.doc, target.get(b"A"))?;
                if let Some(at) = at.and_then(|at| usize::try_from(at).ok()) {
                    let Some(place) = self.given.gone.place(n, at) else {
                        return Ok(Fixed::Gone);
                    };
                    if place != at {
                        let place = Object::Int(i64::try_from(place).unwrap_or(i64::MAX));
                        target.insert(Name::new("A"), place);
                    }
                }
                let place = self.pages.places.get(&n).copied().unwrap_or_default();
                let place = i64::try_from(self.pages.before + place).unwrap_or(i64::MAX);
                target.insert(Name::new("P"), Object::Int(place));
                true
            }
        };
        let Some(key) = target.get(b"N") else {
            return Ok(match moved {
                true => Fixed::New(Object::Dict(target)),
                false => Fixed::Same,
            });
        };
        // A key by reference stays one object, whatever the number of targets (D13).
        let fixed = self.once(key, Kind::Key, |walk| walk.file_key(key))?;
        Ok(match fixed {
            Fixed::New(new) => {
                target.insert(Name::new("N"), new);
                Fixed::New(Object::Dict(target))
            }
            Fixed::Same if moved => Fixed::New(Object::Dict(target)),
            fixed => fixed,
        })
    }

    /// The number of the page that `/P` of a target names, by an integer from 0 or by a named
    /// destination; `Some(None)`: no page taken from the input, `None`: `/P` names none.
    fn attachment_page(&mut self, target: &Dict) -> Result<Option<Option<usize>>, Error> {
        let Some(page) = target.get(b"P") else {
            return Ok(None);
        };
        // Many targets may name one long string.
        let end = names::end(self.doc, page)?;
        if let Some(known) = end.and_then(|id| self.attached.get(&id)) {
            return Ok(*known);
        }
        let doc = self.doc;
        let found = names::look(doc, Some(page), |page| self.page_of(page))?;
        let found = found.unwrap_or(Ok(None))?;
        self.attached.extend(end.map(|id| (id, found)));
        Ok(found)
    }

    /// [`Settle::attachment_page`] of the value of `/P`.
    fn page_of(&mut self, page: &Object) -> Result<Option<Option<usize>>, Error> {
        let number = match page {
            Object::Int(page) => usize::try_from(*page).ok().and_then(|n| n.checked_add(1)),
            name @ (Object::Str(_) | Object::Name(_)) => {
                #[cfg(test)]
                names::steps::bytes(name);
                let items = self.own.head(self.doc, name)?.unwrap_or_default();
                let id = match (self.elements.page(self.doc, &items), items.first()) {
                    (Some(id), _) => Some(id),
                    (None, Some(Object::Ref(id))) => Some(*id),
                    (None, Some(Object::Int(page))) => usize::try_from(*page)
                        .ok()
                        .and_then(|page| self.pages.all.get(page).copied().flatten()),
                    _ => None,
                };
                id.and_then(|id| self.pages.selected.get(&id).copied())
            }
            _ => return Ok(None),
        };
        Ok(Some(number.filter(|n| self.pages.numbers.contains(n))))
    }

    /// The key of an attachment as the output has it.
    fn file_key(&self, key: &Object) -> Result<Fixed, Error> {
        let new = names::look(self.doc, Some(key), |key| match key {
            Object::Str(key) => match self.given.files.get(key) {
                Some(Some(new)) if new == key => Fixed::Same,
                Some(Some(new)) => Fixed::New(Object::Str(new.clone())),
                _ => Fixed::Gone,
            },
            _ => Fixed::Same,
        })?;
        Ok(new.unwrap_or(Fixed::Same))
    }

    /// Names of fields as strings, one or an array, with the names of the output.
    fn field_names(&mut self, value: &Object) -> Fixed {
        let Given { fields, form, .. } = &mut self.given;
        match value {
            Object::Str(name) => match fields.string(name, form) {
                Some(new) => Fixed::New(Object::Str(new)),
                None => Fixed::Same,
            },
            Object::Array(items) => {
                let mut out: Option<Vec<Object>> = None;
                for (at, item) in items.iter().enumerate() {
                    if let Object::Str(name) = item
                        && let Some(new) = fields.string(name, form)
                    {
                        out.get_or_insert_with(|| items.clone())[at] = Object::Str(new);
                    }
                }
                out.map_or(Fixed::Same, |items| Fixed::New(Object::Array(items)))
            }
            _ => Fixed::Same,
        }
    }

    /// The `/Annots` item is `null` or refers to a missing object.
    fn absent(&self, item: &Object) -> Result<bool, Error> {
        Ok(match item {
            Object::Null => true,
            Object::Ref(id) => match self.doc.follow(*id)? {
                Chain::End(end) => self
                    .doc
                    .get(end)?
                    .is_none_or(|parsed| matches!(parsed.body, Body::Object(Object::Null))),
                Chain::Loop(_) => false,
            },
            _ => false,
        })
    }

    /// A value under a key other than those of [`Settle::dict`]; references go to `queue`.
    fn value(
        &mut self,
        value: &Object,
        role: Role,
        queue: &mut Vec<(ObjId, Role)>,
    ) -> Result<Fixed, Error> {
        Ok(match value {
            Object::Ref(id) => {
                if role == Role::Other && self.action_goes(*id)? {
                    return Ok(Fixed::Gone);
                }
                queue.push((*id, role));
                Fixed::Same
            }
            Object::Dict(dict) => self.dict(dict, role, queue)?,
            Object::Array(items) => {
                let annots = role == Role::Annots;
                let role = if annots { Role::Linked } else { Role::Other };
                let mut out: Option<Vec<Object>> = None;
                for (at, item) in items.iter().enumerate() {
                    let fixed = if annots && self.absent(item)? {
                        self.nulls += 1;
                        Fixed::Gone
                    } else {
                        self.value(item, role, queue)?
                    };
                    match fixed {
                        Fixed::Same => {
                            if let Some(out) = &mut out {
                                out.push(item.clone());
                            }
                        }
                        Fixed::New(new) => {
                            out.get_or_insert_with(|| items[..at].to_vec()).push(new)
                        }
                        Fixed::Gone => {
                            out.get_or_insert_with(|| items[..at].to_vec());
                        }
                    }
                }
                out.map_or(Fixed::Same, |items| Fixed::New(Object::Array(items)))
            }
            _ => Fixed::Same,
        })
    }

    /// A dictionary: a destination by its role, an action by its `/S`.
    fn dict(
        &mut self,
        dict: &Dict,
        role: Role,
        queue: &mut Vec<(ObjId, Role)>,
    ) -> Result<Fixed, Error> {
        let mut out: Option<Dict> = None;
        let mut leave = Vec::new();
        let kind = names::kind(self.doc, dict)?;
        let action = kind.clone();
        let action = action.as_ref().map(Name::as_bytes).unwrap_or_default();
        self.scripts |= action == b"JavaScript";
        let goto = action == b"GoTo";
        if goto
            && matches!(dict.get(b"S"), Some(Object::Ref(_)))
            && let Some(kind) = kind
        {
            // In place, so that the transfer sees the action.
            out.get_or_insert_with(|| dict.clone())
                .insert(Name::new("S"), Object::Name(kind));
        }
        for (at, (key, value)) in dict.iter().enumerate() {
            let bytes = key.as_bytes();
            let fixed = if goto && bytes == b"D" {
                match self.dest(value)? {
                    Some(fixed) => fixed,
                    None => return Ok(Fixed::Gone),
                }
            } else if role == Role::Linked && bytes == b"Dest" {
                self.dest(value)?.unwrap_or(Fixed::Gone)
            } else if action == b"GoToE" && bytes == b"T" {
                match self.embedded(dict)? {
                    Some(fixed) => fixed,
                    None => return Ok(Fixed::Gone),
                }
            } else if (action == b"Hide" && bytes == b"T")
                || (matches!(action, b"SubmitForm" | b"ResetForm") && bytes == b"Fields")
                || (role == Role::Lock && bytes == b"Fields")
            {
                let renamed = self.once(value, Kind::Fields, |walk| {
                    let fixed = names::look(walk.doc, Some(value), |names| walk.field_names(names));
                    Ok(fixed?.unwrap_or(Fixed::Same))
                })?;
                match renamed {
                    Fixed::Same => self.value(value, Role::Other, queue)?,
                    fixed => fixed,
                }
            } else if role == Role::Linked && bytes == b"DA" {
                self.once(value, Kind::Appearance, |walk| {
                    let new = names::look(walk.doc, Some(value), |da| match da {
                        Object::Str(da) => walk.given.fields.appearance(da),
                        _ => None,
                    });
                    Ok(match new?.flatten() {
                        Some(new) => Fixed::New(Object::Str(new)),
                        None => Fixed::Same,
                    })
                })?
            } else if role == Role::Linked && bytes == b"Lock" {
                self.value(value, Role::Lock, queue)?
            } else {
                self.value(value, Role::Other, queue)?
            };
            match fixed {
                Fixed::Same => {}
                Fixed::New(new) => {
                    out.get_or_insert_with(|| dict.clone())
                        .insert(key.clone(), new);
                }
                Fixed::Gone => {
                    out.get_or_insert_with(|| dict.clone());
                    leave.push(at);
                }
            }
        }
        if let Some(out) = &mut out {
            links::take_out(out, &leave);
        }
        Ok(out.map_or(Fixed::Same, |dict| Fixed::New(Object::Dict(dict))))
    }
}

fn on_selected(dest: &Object, pages: &Pages) -> bool {
    matches!(dest, Object::Array(items)
        if matches!(items.first(), Some(Object::Ref(id)) if pages.selected.contains_key(id)))
}

/// The counts of [`settle`] and the names of the input.
struct Settled {
    scripts: bool,
    own: Names,
    elements: Elements,
    missing: usize,
    integers: usize,
    nulls: usize,
}

/// Settle the names of the input's own document: from the selected pages and the outline items
/// `items`; no other page, no node of the page tree and not the catalog.
fn settle(
    doc: &mut Document,
    pages: &Pages,
    items: &[ObjId],
    given: Given<'_>,
) -> Result<Settled, Error> {
    let nodes = given.nodes;
    let mut walk = Settle {
        given,
        scripts: false,
        doc,
        own: Names::new(doc)?,
        pages,
        elements: Elements::new(pages.all.iter().copied()),
        missing: 0,
        integers: 0,
        nulls: 0,
        actions: BTreeMap::new(),
        dests: BTreeMap::new(),
        shared: BTreeMap::new(),
        attached: BTreeMap::new(),
        copies: Vec::new(),
        next: doc.store().next_id(),
    };
    let mut seen: BTreeSet<ObjId> = doc.page_tree_objects().into_iter().collect();
    seen.extend(doc.store().root());
    let mut edits: Vec<(ObjId, Object)> = Vec::new();
    // Linked objects first: an object reached before by another way would lose its role.
    let mut queue: Vec<(ObjId, Role)> = Vec::new();
    let mut late: Vec<(ObjId, Role)> = Vec::new();
    let mut walked: BTreeSet<ObjId> = BTreeSet::new();
    for &n in &pages.numbers {
        let Some(page) = doc.page_value(n) else {
            continue;
        };
        let page = page?;
        let id = page.id();
        // A page that stands twice in the tree is one object.
        if id.is_some_and(|id| !walked.insert(id)) {
            continue;
        }
        let Some(dict) = page.dict() else {
            continue;
        };
        let mut out: Option<Dict> = None;
        let mut leave = Vec::new();
        for (at, (key, value)) in dict.iter().enumerate() {
            let bytes = key.as_bytes();
            if bytes == b"Parent" {
                continue;
            }
            let (role, queue) = if bytes == b"Annots" {
                (Role::Annots, &mut queue)
            } else {
                (Role::Other, &mut late)
            };
            match walk.value(value, role, queue)? {
                Fixed::Same => {}
                Fixed::New(new) => {
                    out.get_or_insert_with(|| dict.clone())
                        .insert(key.clone(), new);
                }
                Fixed::Gone => {
                    out.get_or_insert_with(|| dict.clone());
                    leave.push(at);
                }
            }
        }
        if let (Some(mut out), Some(id)) = (out, id) {
            links::take_out(&mut out, &leave);
            edits.push((id, Object::Dict(out)));
        }
    }
    queue.extend(items.iter().chain(nodes).map(|id| (*id, Role::Linked)));
    while let Some((id, role)) = queue.pop().or_else(|| late.pop()) {
        // An object that does not read: the transfer reads it if a page needs it, else it is a part
        // of a tree that is left out (D13).
        let Ok(Chain::End(id)) = doc.follow(id) else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let Ok(Some(parsed)) = doc.get(id) else {
            continue;
        };
        let mut found = Vec::new();
        let fixed = match &parsed.body {
            Body::Object(object) => walk.value(object, role, &mut found)?,
            Body::Stream(stream) => walk.dict(&stream.dict, role, &mut found)?,
        };
        if let Fixed::New(new) = fixed {
            edits.push((id, new));
        }
        for (id, role) in found {
            let to = match role {
                Role::Other => &mut late,
                _ => &mut queue,
            };
            to.push((id, role));
        }
    }
    let settled = Settled {
        scripts: walk.scripts,
        own: walk.own,
        elements: walk.elements,
        missing: walk.missing,
        integers: walk.integers,
        nulls: walk.nulls,
    };
    let (copies, next) = (walk.copies, walk.next);
    if !copies.is_empty() {
        doc.batch(|batch| {
            debug_assert_eq!(batch.next_id(), next);
            copies
                .into_iter()
                .try_for_each(|copy| batch.add(Put::Object(copy)).map(drop))
        })?;
    }
    links::put(doc, edits)?;
    Ok(settled)
}

impl Join {
    /// `gone`: the names that the selection of the first input removed.
    pub fn new(gone: Used) -> Join {
        Join {
            gone,
            ..Join::default()
        }
    }

    /// Join the pages `numbers` of `doc` to the end of `target`, with what the input has besides.
    pub fn add(
        &mut self,
        target: &mut Document,
        doc: &mut Document,
        numbers: &[usize],
    ) -> Result<Added, Error> {
        let mut added = Added::default();
        fields::pages(doc, numbers)?;
        let mut pages = Pages::new(doc, numbers);
        pages.before = target.page_count();
        let gone = annots::take_out(doc, &pages)?;
        gone.lines(&mut added);
        let bookmarks: Vec<ObjId> = outline::Tree::read(doc)?
            .items
            .iter()
            .map(|item| item.id)
            .collect();
        // Its static pages are joined (D9), as gs does.
        let needs = doc.catalog().contains_key(b"NeedsRendering");
        if needs {
            doc.batch(|batch| names::set_catalog(batch, "NeedsRendering", None))?;
        }
        fields::objects(doc, &pages)?;
        let source = fields::Source::read(doc, &pages, &gone.widgets)?;
        let mut form = match self.fields.take() {
            Some(form) => form,
            None => fields::Output::new(target)?,
        };
        if source.has_names() && !self.reserved {
            form.reserve(&self.unknown(target)?.fields);
            self.reserved = true;
        }
        let mut given = form.names(doc, &source)?;
        let attached = self.attachments(target, doc, &mut added)?;
        let mut settled = settle(
            doc,
            &pages,
            &bookmarks,
            Given {
                fields: &mut given,
                form: &mut form,
                files: &attached.keys,
                gone: &gone,
                nodes: &source.carried,
            },
        )?;
        form.settle(doc, &source, &given, &mut added)?;
        let doc = &*doc;
        // If it does not read, the lines of its trees say so.
        let own = names::dict(doc, doc.catalog().get(b"Names")).unwrap_or_default();
        if let Some(own) = &own {
            let mut trees = Vec::new();
            for key in OTHER_TREES {
                let null = |tree: &Object| matches!(tree, Object::Null);
                // One that does not read is not carried either.
                if !matches!(
                    names::look(doc, own.get(key.as_bytes()), null),
                    Ok(None | Some(true))
                ) {
                    trees.push(format!("/{key}"));
                }
            }
            if !trees.is_empty() {
                added.line(
                    "pdfwrite.join_names",
                    format!("trees of /Names that are not carried: {}", trees.join(", ")),
                );
            }
        }
        if own.is_some_and(|own| own.contains_key(b"JavaScript"))
            || doc.catalog().contains_key(b"AA")
            || (settled.scripts && (given.renamed() || attached.renamed))
        {
            added.line(
                "pdfwrite.join_scripts",
                "scripts of the document are not carried, and scripts that name a renamed field \
                 or file are not changed"
                    .into(),
            );
        }
        let bookmarks = outline::Tree::read(doc)?;
        self.tops = bookmarks.tops();
        if bookmarks.broken {
            added.line(
                "pdfwrite.tree",
                "bookmarks that repeat or do not read are left out".into(),
            );
        }
        if settled.missing > 0 {
            added.line(
                "pdfwrite.named_dest",
                format!(
                    "destinations not found on the pages taken from the input removed from links: {}",
                    settled.missing
                ),
            );
        }
        if settled.integers > 0 {
            added.line(
                "pdf.gs_repair",
                format!(
                    "page numbers in place of the page reference of a destination read as pages of \
                     the input: {}",
                    settled.integers
                ),
            );
        }
        if settled.nulls > 0 {
            added.line(
                "pdf.gs_repair",
                format!("null or missing /Annots items skipped: {}", settled.nulls),
            );
        }
        let dests = self.destinations(target, doc, &pages, &mut settled, &mut added)?;
        let place = target.page_count() + 1;
        let mut transfer = Transfer::new(doc);
        let Some(call) = transfer.prepare_pages(target, numbers, place)? else {
            return Ok(added);
        };
        copies::weigh(doc, numbers, &source, doc.store().limits().file_bytes)?;
        if !bookmarks.items.is_empty() && self.outline.is_none() {
            self.outline = Some(outline::Output::new(target)?);
        }
        let outline = &mut self.outline;
        let registry = &transfer;
        let ((ids, done), dests, (placed, entries), kept) = target.batch(|batch| {
            let mut step = registry.plan_pages(batch, call)?;
            step.session().set_external_as_is(true);
            let mut placed = fields::Placed::plan(&source, &mut step);
            step.place(batch)?;
            placed.place(doc, &source, &mut form, &given, batch, &mut step)?;
            let entries = std::mem::take(&mut given.entries)
                .into_iter()
                .map(|(category, name, value)| {
                    Ok((category, name, step.session().extra(batch, value)?))
                })
                .collect::<Result<Vec<_>, Error>>()?;
            let kept = attached
                .new
                .iter()
                .map(|(_, value)| step.session().extra(batch, value.clone()))
                .collect::<Result<Vec<_>, Error>>()?;
            let dests = dests
                .into_iter()
                .map(|(key, value)| Ok((key, step.session().extra(batch, value)?)))
                .collect::<Result<Vec<_>, Error>>()?;
            let ends = match outline.as_mut() {
                Some(outline) => outline.place(batch, step.session(), bookmarks)?,
                None => None,
            };
            let written = step.finish(batch)?;
            if let (Some(outline), Some(ends)) = (outline, ends) {
                outline.link(batch, ends)?;
            }
            placed.annots(batch, &written.0)?;
            Ok((written, dests, (placed, entries), kept))
        })?;
        form.absorb(doc, &source, placed, entries, &done, &mut added)?;
        if source.xfa() || needs {
            added.line("pdfwrite.join_form", fields::XFA.into());
        }
        self.fields = Some(form);
        if let Some(files) = &mut self.files {
            let values = kept.iter().filter_map(|at| done.extra().get(*at).cloned());
            files.absorb(attached, values.collect());
        }
        if let Some(known) = &mut self.names {
            for (key, at) in dests {
                let Some(value) = done.extra().get(at).cloned() else {
                    continue;
                };
                match key {
                    Object::Name(n) => known.new_names.push((n.as_bytes().to_vec(), value)),
                    Object::Str(s) => known.new_strings.push((s, value)),
                    _ => {}
                }
            }
        }
        added.warnings = transfer.absorb_pages(target, ids, done).warnings;
        Ok(added)
    }

    /// The names that links of the first input use in vain.
    fn unknown(&mut self, target: &Document) -> Result<&Used, Error> {
        if self.unknown.is_none() {
            self.unknown = Some(links::unknown_names(target)?);
        }
        Ok(self.unknown.get_or_insert_default())
    }

    /// The keys of the input's attachments in the output.
    fn attachments(
        &mut self,
        target: &Document,
        doc: &Document,
        added: &mut Added,
    ) -> Result<files::Source, Error> {
        let none = match names::dict(doc, doc.catalog().get(b"Names")) {
            Ok(own) => own.is_none_or(|own| !own.contains_key(b"EmbeddedFiles")),
            Err(_) => false,
        };
        if none && !doc.catalog().contains_key(b"AF") {
            return Ok(files::Source::default());
        }
        let mut files = match self.files.take() {
            Some(files) => files,
            None => files::Output::new(target, self.unknown(target)?)?,
        };
        let source = files.take(doc, added)?;
        self.files = Some(files);
        Ok(source)
    }

    /// The destination names of the input that come along: their page does, and the output has no
    /// such name in either place.
    fn destinations(
        &mut self,
        target: &Document,
        doc: &Document,
        pages: &Pages,
        settled: &mut Settled,
        added: &mut Added,
    ) -> Result<Vec<(Object, Object)>, Error> {
        let Settled { own, elements, .. } = settled;
        let (tree, broken, _) = own.tree(doc)?;
        if *broken {
            added.line(
                "pdfwrite.tree",
                "parts of the tree /Names /Dests that repeat or do not read are left out".into(),
            );
        }
        let strings = tree
            .iter()
            .map(|(k, v)| (Object::Str(k.clone()), v.clone()));
        let mut all: Vec<(Object, Object)> = strings.collect();
        all.extend(
            own.dests
                .iter()
                .map(|(k, v)| (Object::Name(k.clone()), v.clone())),
        );
        if all.is_empty() {
            return Ok(Vec::new());
        }
        if self.names.is_none() {
            let mut has = Names::new(target)?;
            let (tree, _, error) = has.tree(target)?;
            if let Some(e) = error {
                return Err(e.clone());
            }
            let mut strings: BTreeSet<Vec<u8>> = tree.keys().cloned().collect();
            let mut used: BTreeSet<Vec<u8>> = has
                .dests
                .iter()
                .map(|(k, _)| k.as_bytes().to_vec())
                .collect();
            strings.extend(self.gone.strings.iter().cloned());
            used.extend(self.gone.names.iter().cloned());
            let unknown = self.unknown(target)?;
            strings.extend(unknown.strings.iter().cloned());
            used.extend(unknown.names.iter().cloned());
            self.names = Some(Destinations {
                strings,
                names: used,
                ..Destinations::default()
            });
        }
        let Some(known) = &mut self.names else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        let mut taken = 0usize;
        let mut unread = 0usize;
        // The names of this input do not stand in each other's way: `(x)` and `/x` may differ.
        let mut mine = Vec::new();
        for (key, value) in all {
            let items = match names::head(doc, Some(&value)) {
                Ok(Some(items)) => items,
                Ok(None) => continue,
                Err(_) => {
                    unread += 1;
                    continue;
                }
            };
            let page = match items.first() {
                Some(Object::Int(n)) => usize::try_from(*n)
                    .ok()
                    .and_then(|n| pages.all.get(n).copied().flatten()),
                Some(Object::Ref(id)) => elements.page(doc, &items).or(Some(*id)),
                _ => None,
            };
            let Some(page) = page.filter(|id| pages.selected.contains_key(id)) else {
                continue;
            };
            let bytes = match &key {
                Object::Name(n) => n.as_bytes(),
                Object::Str(s) => s,
                _ => continue,
            };
            if known.has(bytes) {
                taken += 1;
                continue;
            }
            mine.push(key.clone());
            let mut items = items;
            if let Some(first) = items.first_mut() {
                *first = Object::Ref(page);
            }
            out.push((key, Object::Array(items)));
        }
        for key in mine {
            match key {
                Object::Name(n) => known.names.insert(n.as_bytes().to_vec()),
                Object::Str(s) => known.strings.insert(s),
                _ => false,
            };
        }
        if unread > 0 {
            added.line(
                "pdfwrite.tree",
                format!("names whose destination does not read are left out: {unread}"),
            );
        }
        if taken > 0 {
            added.line(
                "pdfwrite.join_names",
                format!(
                    "destination names that the output has or uses already are not carried (links \
                     lead to their pages without them): {taken}"
                ),
            );
        }
        Ok(out)
    }

    /// The structures of the catalog, after the last input; the result: the XFA form of the first
    /// input went.
    pub fn finish(self, target: &mut Document) -> Result<bool, Error> {
        let old = match &self.names {
            Some(known) if !known.new_strings.is_empty() => {
                names::strings(names::named(target, b"Dests").pairs)
            }
            _ => BTreeMap::new(),
        };
        let needs = target.catalog().contains_key(b"NeedsRendering");
        target.batch(|batch| {
            if let Some(known) = self.names {
                write_destinations(batch, known, old)?;
            }
            if let Some(outline) = self.outline {
                outline.write(batch)?;
            }
            if let Some(files) = self.files {
                files.write(batch)?;
            }
            // A processor would build the pages from the XFA and lose the joined ones (D9).
            if needs {
                names::set_catalog(batch, "NeedsRendering", None)?;
            }
            let form = self.fields.unwrap_or_default();
            Ok(form.write(batch, needs)? || needs)
        })
    }
}

fn write_destinations(
    batch: &mut Batch<'_>,
    known: Destinations,
    mut old: BTreeMap<Vec<u8>, Object>,
) -> Result<(), Error> {
    if !known.new_strings.is_empty() {
        old.extend(known.new_strings);
        let pairs = old.into_iter().map(|(k, v)| (Object::Str(k), v)).collect();
        let root = names::write(batch, "Names", pairs)?;
        names::set_in(batch, "Names", "Dests", Some(Object::Dict(root)))?;
    }
    if !known.new_names.is_empty() {
        let (id, mut dests) = names::catalog_dict(batch.store(), "Dests")?;
        // A dictionary grows by a merge of the pairs: an insert looks through all keys.
        let mut pairs: Vec<(Name, Object)> =
            dests.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        pairs.extend(known.new_names.into_iter().map(|(k, v)| (Name::new(k), v)));
        dests = Dict::from_pairs(pairs)?;
        match id {
            Some(id) => batch.put(id, Put::Object(Object::Dict(dests)))?,
            None => names::set_catalog(batch, "Dests", Some(Object::Dict(dests)))?,
        }
    }
    Ok(())
}
