//! Links to removed pages: after the page selection no object reachable from the trailer refers to
//! a removed page, so `strip_unreachable` removes the page and its content. A destination that
//! names the page (ISO 32000-2 §12.3.2.2) goes where it stands, as in `Transfer`: a name leaves the
//! name tree or `/Dests`; a GoTo action, whose `/D` is required (§12.6.4.2), goes whole with its
//! `/Next`, direct or by reference; a `/Dest` and a destination in `/OpenAction` go. Any other
//! reference to the page: the dictionary key goes (§7.3.7: `null` equals absence), an array item
//! becomes `null`.
//!
//! What goes is found from the pages kept: the [`Index`] is read once an input, before its pages
//! leave, and "left out" is a page of the index that is not kept. The walk of [`Index::select`]
//! then goes over what the pages kept and the catalog reach.
//!
//! A page number in place of the page of a destination is a page of the input, and `/P` of the
//! target of an embedded go-to action in this file one of the output (D7).
//!
//! Exception: a page the mend of the page tree gave a new object (`Document::drop_null_kids`).
//! What leads to the page names the new object; the references the mend leaves on the old one (a
//! form a page draws, `/Start` and `/End` of a document part, ISO 32000-2 Table 409, `/Pages` of
//! a separation dictionary, Table 400) are none to a removed page: they stay, and no
//! `pdfwrite.page_ref` tells of them.
//!
//! A structure element that goes with its page is as a page left out: no reference keeps it
//! ([`structure`]).

use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Batch, Body, Dict, Document, Error, Name, ObjId, Object, Put};

use super::join::names::{self, Names};
use super::structure::{self, Structure};

/// Names of destinations, by the two kinds of §12.3.2.4.
#[derive(Debug, Default)]
pub struct Used {
    pub strings: BTreeSet<Vec<u8>>,
    pub names: BTreeSet<Vec<u8>>,
    /// Keys of `/Names /EmbeddedFiles` in embedded go-to actions.
    pub files: BTreeSet<Vec<u8>>,
    /// Names of fields given as strings in actions and in locks of signature fields, those the
    /// document has too.
    pub fields: BTreeSet<Vec<u8>>,
}

/// What a document has that goes with its pages, read once an input before any of them leaves.
pub struct Index {
    /// The object of each page by its number less 1, `None` for a direct dictionary.
    pages: Vec<Option<ObjId>>,
    /// The same objects.
    all: BTreeSet<ObjId>,
    structure: Structure,
    /// The strings of `/Names /Dests` in their order, and the names of the catalog `/Dests`.
    strings: Group,
    names: Group,
    /// The pages with widgets of which no line has told yet.
    widgets: BTreeSet<usize>,
    /// The destinations by reference that gave a page number, each made anew once for all names
    /// that share it, and their places by the end of the reference.
    made: Vec<Dest>,
    made_at: BTreeMap<ObjId, usize>,
}

/// The value of a named destination, with its page as a reference.
enum Dest {
    /// As it is written: the value of the file, or one made of a direct value.
    Plain(Object),
    /// A dictionary whose `/D` is this one of [`Index::made`].
    Holds(Dict, usize),
    /// This one of [`Index::made`].
    Made(usize),
}

/// The named destinations of one kind.
#[derive(Default)]
struct Group {
    /// The key, the value and where it leads.
    entries: Vec<(Object, Dest, Lead)>,
    places: BTreeMap<Vec<u8>, usize>,
    /// The places in `entries` by the page they lead to, or by the element that has its pages;
    /// under `None` those that lead to neither.
    by_page: BTreeMap<Option<ObjId>, Vec<usize>>,
    /// The values that gave a page number in place of the page.
    integers: usize,
}

/// Where a named destination leads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    /// To a page of the document.
    Page(ObjId),
    /// To a structure element of the tree, and whether it goes with pages.
    Element(ObjId, bool),
    /// To a page number the document does not have, or to an element that is not in the tree.
    Nowhere,
    /// To no page that the value tells of.
    Other,
}

impl Group {
    fn push(&mut self, key: Object, value: Dest, lead: Lead) {
        let at = self.entries.len();
        let bytes = match &key {
            Object::Name(name) => name.as_bytes().to_vec(),
            Object::Str(string) => string.clone(),
            _ => return,
        };
        self.places.insert(bytes, at);
        let page = match lead {
            Lead::Page(id) | Lead::Element(id, true) => Some(id),
            Lead::Element(_, false) | Lead::Other => None,
            Lead::Nowhere => {
                self.entries.push((key, value, lead));
                return;
            }
        };
        self.by_page.entry(page).or_default().push(at);
        self.entries.push((key, value, lead));
    }

    /// The entries that stay with the pages kept, in their order.
    fn stay(&self, kept: &Kept<'_>) -> Vec<(&Object, &Dest)> {
        let pages = kept.pages.iter().copied();
        let pages = pages.chain(kept.structure.staying(&kept.stay));
        let pages = pages.map(Some).chain([None]);
        let mut places: Vec<usize> = pages
            .filter_map(|page| self.by_page.get(&page))
            .flatten()
            .copied()
            .collect();
        places.sort_unstable();
        places
            .into_iter()
            .filter_map(|at| self.entries.get(at))
            .filter(|(_, _, lead)| !kept.left(*lead))
            .map(|(key, value, _)| (key, value))
            .collect()
    }

    /// The keys that do not stay.
    fn gone(&self, kept: &Kept<'_>) -> BTreeSet<Vec<u8>> {
        self.places
            .iter()
            .filter(|(_, at)| {
                self.entries
                    .get(**at)
                    .is_some_and(|(_, _, lead)| kept.left(*lead))
            })
            .map(|(key, _)| key.clone())
            .collect()
    }
}

/// The pages a selection keeps and the structure elements that stay with them.
struct Kept<'a> {
    /// All pages of the input.
    all: &'a BTreeSet<ObjId>,
    pages: BTreeSet<ObjId>,
    structure: &'a Structure,
    stay: structure::Stay,
}

impl Kept<'_> {
    /// The object is a page or a structure element that goes.
    fn left_out(&self, id: ObjId) -> bool {
        self.all.contains(&id) && !self.pages.contains(&id)
            || self.structure.left_out(&self.stay, id)
    }

    /// The destination is on a page, or an element, that goes.
    fn left(&self, lead: Lead) -> bool {
        match lead {
            Lead::Page(id) | Lead::Element(id, _) => self.left_out(id),
            Lead::Nowhere => true,
            Lead::Other => false,
        }
    }
}

/// What [`Index::select`] did.
#[derive(Debug, Default)]
pub struct Dropped {
    /// Places changed for a page left out.
    pub count: usize,
    /// Destinations with a page number in place of the page.
    pub integers: usize,
}

impl Index {
    /// The index of `doc`, whose pages are all there yet.
    pub fn new(doc: &Document) -> Result<Index, Error> {
        let mut pages = Vec::with_capacity(doc.page_count());
        let mut widgets = BTreeSet::new();
        let mut all = BTreeSet::new();
        let mut annots = BTreeMap::new();
        for number in 1..=doc.page_count() {
            // The dictionary alone, not the page model: a box of a page outside the selection is
            // not read.
            let page = doc.page_value(number).transpose()?;
            let id = page.as_ref().and_then(|page| page.id());
            pages.push(id);
            // A page object that stands twice tells of its widgets once.
            if id.is_some_and(|id| all.insert(id))
                && let Some(page) = page.as_ref().and_then(|page| page.dict())
                && has_widget(doc, page, &mut annots)
            {
                widgets.insert(number);
            }
        }
        let mut index = Index {
            structure: Structure::new(doc, &all),
            pages,
            all,
            strings: Group::default(),
            names: Group::default(),
            widgets,
            made: Vec::new(),
            made_at: BTreeMap::new(),
        };
        let mut own = Names::new(doc)?;
        for (key, value) in own.dests.iter() {
            index.add(doc, Object::Name(key.clone()), value, true)?;
        }
        let (tree, _, error) = own.tree(doc)?;
        if let Some(e) = error {
            // The write strips and has to read it.
            return Err(e.clone());
        }
        for (key, value) in tree {
            index.add(doc, Object::Str(key.clone()), value, false)?;
        }
        Ok(index)
    }

    /// Take the named destination `key` in.
    fn add(
        &mut self,
        doc: &Document,
        key: Object,
        value: &Object,
        name: bool,
    ) -> Result<(), Error> {
        let read = |value: &Object| match value {
            Object::Array(items) => Some((false, self.first(doc, items))),
            _ => None,
        };
        let found = names::look(doc, Some(value), |value| match value {
            // A dictionary with the destination as `/D` (§12.3.2.4).
            Object::Dict(dict) => Ok(names::look(doc, dict.get(b"D"), read)?
                .flatten()
                .map(|(_, first)| (true, first))),
            value => Ok(read(value)),
        })?;
        let plain = || Dest::Plain(value.clone());
        let (value, lead, integer) = match found.unwrap_or(Ok(None))? {
            None => (plain(), Lead::Other, false),
            Some((_, First::Page(id))) => (plain(), Lead::Page(id), false),
            Some((_, First::Element(id))) => {
                let tied = self.structure.tied(id).unwrap_or(false);
                (plain(), Lead::Element(id, tied), false)
            }
            Some((_, First::Nowhere)) => (plain(), Lead::Nowhere, false),
            Some((_, First::Other)) => (plain(), Lead::Other, false),
            Some((_, First::Number(None))) => (plain(), Lead::Nowhere, true),
            Some((inside, First::Number(Some(id)))) => {
                (self.numbered(doc, value, inside, id)?, Lead::Page(id), true)
            }
        };
        let group = match name {
            true => &mut self.names,
            false => &mut self.strings,
        };
        group.integers += usize::from(integer);
        group.push(key, value, lead);
        Ok(())
    }

    /// The destination `value`, an array or a dictionary with one as `/D` (`inside`), with the page
    /// `id` in place of its number. The object of the file is not changed, for other places may use
    /// it; one that several names share is made once.
    fn numbered(
        &mut self,
        doc: &Document,
        value: &Object,
        inside: bool,
        id: ObjId,
    ) -> Result<Dest, Error> {
        let end = names::end(doc, value)?;
        if let Some(known) = end.and_then(|end| self.made_at.get(&end)) {
            return Ok(Dest::Made(*known));
        }
        let new = match names::deref(doc, Some(value))?.unwrap_or(Object::Null) {
            Object::Dict(mut dict) if inside => {
                let dest = dict.get(b"D").unwrap_or(&Object::Null);
                match self.numbered(doc, dest, false, id)? {
                    Dest::Made(at) => Dest::Holds(dict, at),
                    Dest::Plain(dest) => {
                        dict.insert(Name::new("D"), dest);
                        Dest::Plain(Object::Dict(dict))
                    }
                    holds => holds,
                }
            }
            mut array => {
                set_first(&mut array, id);
                Dest::Plain(array)
            }
        };
        let Some(end) = end else { return Ok(new) };
        let at = self.made.len();
        self.made.push(new);
        self.made_at.insert(end, at);
        Ok(Dest::Made(at))
    }

    /// The value of `dest` in the output; `written`: the references to those of [`Index::made`]
    /// that are there. As deep as a dictionary by reference with `/D` by reference.
    fn write(
        &self,
        batch: &mut Batch<'_>,
        dest: &Dest,
        written: &mut BTreeMap<usize, Object>,
    ) -> Result<Object, Error> {
        Ok(match dest {
            Dest::Plain(value) => value.clone(),
            Dest::Holds(dict, at) => {
                let mut dict = dict.clone();
                dict.insert(
                    Name::new("D"),
                    self.write(batch, &Dest::Made(*at), written)?,
                );
                Object::Dict(dict)
            }
            Dest::Made(at) => {
                if let Some(known) = written.get(at) {
                    return Ok(known.clone());
                }
                let Some(made) = self.made.get(*at) else {
                    return Ok(Object::Null);
                };
                let value = self.write(batch, made, written)?;
                let new = Object::Ref(batch.add(Put::Object(value))?);
                written.insert(*at, new.clone());
                new
            }
        })
    }

    /// The page or the structure element the array of a destination leads to.
    fn first(&self, doc: &Document, items: &[Object]) -> First {
        #[cfg(test)]
        names::steps::add(1);
        match items.first() {
            Some(Object::Ref(id)) if self.all.contains(id) => First::Page(*id),
            Some(Object::Int(number)) => First::Number(
                usize::try_from(*number)
                    .ok()
                    .and_then(|number| self.pages.get(number).copied().flatten()),
            ),
            Some(value @ Object::Ref(_)) => match names::end(doc, value) {
                Ok(Some(id)) if self.structure.tied(id).is_some() => First::Element(id),
                _ if structure::refers(doc, value) => First::Nowhere,
                _ => First::Other,
            },
            _ => First::Other,
        }
    }

    /// The named destination `key`, a string or a name; on a miss in its own place the other one,
    /// as [`Names::value`].
    fn named(&self, key: &Object) -> Option<Lead> {
        let (bytes, places) = match key {
            Object::Name(name) => (name.as_bytes(), [&self.names, &self.strings]),
            Object::Str(string) => (string.as_slice(), [&self.strings, &self.names]),
            _ => return None,
        };
        places.into_iter().find_map(|group| {
            let (_, _, lead) = group.entries.get(*group.places.get(bytes)?)?;
            Some(*lead)
        })
    }

    /// The objects of the pages `numbers`.
    fn objects(&self, numbers: &[usize]) -> BTreeSet<ObjId> {
        let page = |number: &usize| self.pages.get(number.checked_sub(1)?).copied().flatten();
        numbers.iter().filter_map(page).collect()
    }

    fn kept(&self, numbers: &[usize]) -> Kept<'_> {
        let pages = self.objects(numbers);
        Kept {
            all: &self.all,
            stay: self.structure.stay(&pages),
            structure: &self.structure,
            pages,
        }
    }

    /// Parts of the structure tree repeat or do not read.
    pub fn broken_structure(&self) -> bool {
        self.structure.broken
    }

    /// The names that leave with the pages other than `numbers`.
    pub fn gone(&self, numbers: &[usize]) -> Used {
        let kept = self.kept(numbers);
        Used {
            strings: self.strings.gone(&kept),
            names: self.names.gone(&kept),
            ..Used::default()
        }
    }

    /// The pages with widgets that a selection of `numbers` leaves out, each once however many
    /// selections are made.
    pub fn widgets(&mut self, numbers: &[usize]) -> Vec<usize> {
        let kept = self.objects(numbers);
        let object = |number: usize| self.pages.get(number - 1).copied().flatten();
        let gone: Vec<usize> = self
            .widgets
            .iter()
            .copied()
            .filter(|number| object(*number).is_none_or(|id| !kept.contains(&id)))
            .collect();
        for number in &gone {
            self.widgets.remove(number);
        }
        gone
    }

    /// Remove from `doc`, whose page tree has the pages `numbers` alone, in output order, the
    /// destinations on the pages left out and the references to them.
    pub fn select(&self, doc: &mut Document, numbers: &[usize]) -> Result<Dropped, Error> {
        let kept = self.kept(numbers);
        self.structure.select(doc, &kept.stay, &kept.pages)?;
        let mut out = Dropped::default();
        let mut edits = Vec::new();
        for (group, in_tree) in [(&self.strings, true), (&self.names, false)] {
            let stay = group.stay(&kept);
            let gone = group.entries.len() - stay.len();
            out.count += gone;
            out.integers += group.integers;
            if gone > 0 || group.integers > 0 {
                edits.push((in_tree, stay));
            }
        }
        if !edits.is_empty() {
            doc.batch(|batch| {
                let mut written = BTreeMap::new();
                for (in_tree, stay) in edits {
                    let stay = stay
                        .into_iter()
                        .map(|(key, dest)| {
                            Ok((key.clone(), self.write(batch, dest, &mut written)?))
                        })
                        .collect::<Result<Vec<_>, Error>>()?;
                    if in_tree {
                        let root = match stay.is_empty() {
                            true => None,
                            false => Some(Object::Dict(names::write(batch, "Names", stay)?)),
                        };
                        names::set_in(batch, "Names", "Dests", root)?;
                    } else {
                        let pairs = stay.into_iter().filter_map(|(key, value)| match key {
                            Object::Name(name) => Some((name, value)),
                            _ => None,
                        });
                        let dests = Dict::from_pairs(pairs.collect())?;
                        let value = (!dests.is_empty()).then_some(Object::Dict(dests));
                        names::set_catalog(batch, "Dests", value)?;
                    }
                }
                Ok(())
            })?;
        }
        let mut fixer = Fixer {
            doc,
            index: self,
            kept: &kept,
            places: BTreeMap::new(),
            links: BTreeMap::new(),
            dead: BTreeMap::new(),
            peers: BTreeSet::new(),
            attached: BTreeMap::new(),
            patches: BTreeMap::new(),
            count: 0,
            integers: 0,
        };
        for (place, number) in numbers.iter().enumerate() {
            fixer.places.entry(*number).or_insert(place);
        }
        let mut edits: BTreeMap<ObjId, Object> = BTreeMap::new();
        let mut queue: Vec<ObjId> = Vec::new();
        let trailer = doc.store().trailer().clone();
        // The write copies the keys of the trailer it does not know.
        let mut top: Vec<(Name, Option<Object>)> = Vec::new();
        for (key, value) in trailer.iter().filter(|(key, _)| key.as_bytes() != b"Root") {
            if let Some(new) = fixer.fix(value)? {
                // A reference to a page became `null`; `/Info` is none but a reference.
                let stays = new != Object::Null && key.as_bytes() != b"Info";
                top.push((key.clone(), stays.then_some(new)));
            }
        }
        refs(&Object::Dict(trailer), &mut queue);
        let mut seen: BTreeSet<ObjId> = BTreeSet::new();
        while let Some(id) = queue.pop() {
            if fixer.kept.left_out(id) || !seen.insert(id) {
                continue;
            }
            #[cfg(test)]
            names::steps::add(1);
            let Some(parsed) = doc.get(id)? else {
                continue;
            };
            // What the fixed value refers to is walked: what hangs on a dead link alone goes with
            // it.
            match &parsed.body {
                Body::Object(object) => {
                    let peers = match fixer.peers.contains(&id) {
                        true => fixer.taken(object),
                        false => None,
                    };
                    match fixer.fix_new(object, peers)? {
                        Some(new) => {
                            refs(&new, &mut queue);
                            edits.insert(id, new);
                        }
                        None => refs(object, &mut queue),
                    }
                }
                Body::Stream(stream) => match fixer.fix_dict(&stream.dict)? {
                    Some(new) => {
                        let new = Object::Dict(new);
                        refs(&new, &mut queue);
                        edits.insert(id, new);
                    }
                    None => stream.dict.iter().for_each(|(_, v)| refs(v, &mut queue)),
                },
            }
        }
        for (id, patch) in std::mem::take(&mut fixer.patches) {
            let mut value = match edits.remove(&id) {
                Some(value) => value,
                None => names::deref(doc, Some(&Object::Ref(id)))?.unwrap_or(Object::Null),
            };
            patch.apply(&mut value);
            edits.insert(id, value);
        }
        out.count += fixer.count;
        out.integers += fixer.integers;
        put(doc, edits.into_iter().collect())?;
        for (key, value) in top {
            doc.set_trailer(key, value)?;
        }
        Ok(out)
    }
}

/// The page dictionary `page` has a widget among its annotations by reference; what does not read
/// is none. `known`: the answers by the end of the reference `/Annots`, for pages may share an array.
fn has_widget(doc: &Document, page: &Dict, known: &mut BTreeMap<ObjId, bool>) -> bool {
    let Some(annots) = page.get(b"Annots") else {
        return false;
    };
    let end = names::end(doc, annots).ok().flatten();
    if let Some(known) = end.and_then(|id| known.get(&id)) {
        return *known;
    }
    let widget = |annot: &Object| {
        #[cfg(test)]
        names::steps::add(1);
        let widget = names::look(doc, annot.as_ref_id().map(|_| annot), |annot| {
            let kind = annot.as_dict().and_then(|annot| annot.get(b"Subtype"));
            names::is(doc, kind, b"Widget").unwrap_or(false)
        });
        matches!(widget, Ok(Some(true)))
    };
    let has = names::look(doc, Some(annots), |annots| match annots {
        Object::Array(annots) => annots.iter().any(widget),
        _ => false,
    });
    let has = matches!(has, Ok(Some(true)));
    known.extend(end.map(|id| (id, has)));
    has
}

/// The first item of the array of a destination.
#[derive(Clone, Copy)]
enum First {
    /// A page of the document.
    Page(ObjId),
    /// A page number, from 0, with the page of that number.
    Number(Option<ObjId>),
    /// A structure element of the tree.
    Element(ObjId),
    /// A structure element that is not in the tree.
    Nowhere,
    Other,
}

/// The page `id` as the first item of the array `dest`.
fn set_first(dest: &mut Object, id: ObjId) {
    if let Object::Array(items) = dest
        && let Some(first) = items.first_mut()
    {
        *first = Object::Ref(id);
    }
}

/// A change of an object that several places refer to, made once.
#[derive(Clone, Copy)]
enum Patch {
    /// The page of a destination.
    First(ObjId),
    /// `/P` of the target of an embedded go-to action.
    Target(i64),
}

impl Patch {
    fn apply(self, value: &mut Object) {
        match (self, value) {
            (Patch::First(id), value) => set_first(value, id),
            (Patch::Target(page), Object::Dict(dict)) => {
                dict.insert(Name::new("P"), Object::Int(page));
            }
            _ => {}
        }
    }
}

/// Write changed values; for a stream the value is its dictionary.
pub(super) fn put(doc: &mut Document, edits: Vec<(ObjId, Object)>) -> Result<(), Error> {
    if edits.is_empty() {
        return Ok(());
    }
    doc.batch(|batch| {
        for (id, new) in edits {
            batch.edit(id, |put| {
                match (put, new) {
                    (Put::Stream { dict, .. }, Object::Dict(new)) => *dict = new,
                    (Put::Object(old), new) => *old = new,
                    _ => {}
                }
                Ok(())
            })?;
        }
        Ok(())
    })
}

/// References of the value go to the walk queue.
pub(super) fn refs(object: &Object, queue: &mut Vec<ObjId>) {
    match object {
        Object::Ref(id) => queue.push(*id),
        Object::Array(items) => items.iter().for_each(|item| refs(item, queue)),
        Object::Dict(dict) => dict.iter().for_each(|(_, value)| refs(value, queue)),
        _ => {}
    }
}

/// An outline item or an annotation: its `/Dest` is a destination, by name too (Tables 151, 176);
/// elsewhere the name is foreign data.
fn has_dest(dict: &Dict) -> bool {
    dict.contains_key(b"Title") || dict.contains_key(b"Subtype")
}

/// The walk of [`Index::select`]. Many links may share one long array: each object is read once and
/// not cloned (D13).
struct Fixer<'a> {
    doc: &'a Document,
    index: &'a Index,
    kept: &'a Kept<'a>,
    /// The first place in the output of each page kept, from 0, by its number.
    places: BTreeMap<usize, usize>,
    /// Where a destination by reference, an array or a name, leads: by the end of the reference.
    links: BTreeMap<ObjId, Target>,
    /// Whether the object at the end of the reference is an action that goes.
    dead: BTreeMap<ObjId, bool>,
    /// The `/Ref` arrays of structure elements.
    peers: BTreeSet<ObjId>,
    /// What [`Fixer::embedded`] found, by the object it was found at.
    attached: BTreeMap<(ObjId, Asked), Attached>,
    patches: BTreeMap<ObjId, Patch>,
    count: usize,
    integers: usize,
}

/// What an object is to [`Fixer::embedded`]; one object may be both.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Asked {
    /// The value of `/P` of a target.
    Page,
    /// A target with a direct `/P`.
    Target,
}

/// The page of [`Fixer::embedded`].
type Attached = Option<Option<i64>>;

/// Where a destination leads, as the walk needs it.
#[derive(Clone, Copy)]
struct Target {
    /// A page left out is among its items.
    refers: bool,
    first: Option<First>,
    /// The destination of the name it is.
    named: Option<Lead>,
}

impl Fixer<'_> {
    /// The `/Ref` array of a structure element (Table 355) without the elements that go; `None`:
    /// all stay. What stays may still hold a reference that goes, deeper.
    fn taken(&self, value: &Object) -> Option<Object> {
        let Object::Array(items) = value else {
            return None;
        };
        let stays = |item: &&Object| !matches!(item, Object::Ref(id) if self.kept.left_out(*id));
        let new: Vec<Object> = items.iter().filter(stays).cloned().collect();
        (new.len() < items.len()).then_some(Object::Array(new))
    }

    /// The destination `value`, read once by the end of its reference.
    fn target(&mut self, value: &Object) -> Result<(Option<ObjId>, Target), Error> {
        let end = names::end(self.doc, value)?;
        if let Some(known) = end.and_then(|id| self.links.get(&id)) {
            return Ok((end, *known));
        }
        let target = names::look(self.doc, Some(value), |value| match value {
            Object::Array(items) => {
                #[cfg(test)]
                names::steps::add(items.len());
                let left =
                    |item: &Object| matches!(item, Object::Ref(id) if self.kept.left_out(*id));
                Target {
                    refers: items.iter().any(left),
                    first: Some(self.index.first(self.doc, items)),
                    named: None,
                }
            }
            value => Target {
                refers: false,
                first: None,
                named: self.index.named(value),
            },
        })?;
        let target = target.unwrap_or(Target {
            refers: false,
            first: None,
            named: None,
        });
        if let Some(id) = end {
            self.links.insert(id, target);
        }
        Ok((end, target))
    }

    /// The destination goes: it is on a page left out, or on none by a page number.
    /// `is_dest`: the value is one for certain, so a name and a page number are read as such.
    fn dead_dest(&mut self, value: &Object, is_dest: bool) -> Result<bool, Error> {
        let (_, target) = self.target(value)?;
        let by_number = match target.first {
            Some(First::Number(page)) => page.is_none_or(|id| self.kept.left_out(id)),
            Some(First::Nowhere) => true,
            _ => false,
        };
        let by_name = target.named.is_some_and(|lead| self.kept.left(lead));
        Ok(target.refers || is_dest && (by_number || by_name))
    }

    /// The destination `value`, which stays, with the page in place of its number: the new value,
    /// or `None` where it needs none or its object gets it.
    fn numbered(&mut self, value: &Object) -> Result<Option<Object>, Error> {
        let (end, target) = self.target(value)?;
        let Some(First::Number(Some(id))) = target.first else {
            return Ok(None);
        };
        self.integers += 1;
        if let Some(end) = end {
            self.patches.insert(end, Patch::First(id));
            return Ok(None);
        }
        let mut value = value.clone();
        set_first(&mut value, id);
        Ok(Some(value))
    }

    /// A GoTo or an embedded go-to action whose destination goes.
    fn dead_action(&mut self, dict: &Dict) -> Result<bool, Error> {
        let kind = names::kind(self.doc, dict)?;
        Ok(match (kind.as_ref().map(Name::as_bytes), dict.get(b"D")) {
            (Some(b"GoTo"), Some(dest)) => {
                let dead = self.dead_dest(dest, true)?;
                if dead
                    && let (
                        _,
                        Target {
                            first: Some(First::Number(_)),
                            ..
                        },
                    ) = self.target(dest)?
                {
                    self.integers += 1;
                }
                dead
            }
            (Some(b"GoToE"), _) => matches!(self.embedded(dict)?, Some(None)),
            _ => false,
        })
    }

    /// The page of the output that holds the attachment an embedded go-to action of this file leads
    /// to (§12.6.4.4, Table 205), from 0: `Some(None)` where that page is left out, `None` where
    /// `/P` stays as it is. Many targets may name one long string by `/P`, and many actions one
    /// target with such a string: it is looked up once.
    fn embedded(&mut self, action: &Dict) -> Result<Attached, Error> {
        if action.contains_key(b"F") {
            return Ok(None);
        }
        let Some(target) = action.get(b"T") else {
            return Ok(None);
        };
        let doc = self.doc;
        // `/N` names a file of the name tree, `/P` with `/A` an attachment annotation.
        let page = names::look(doc, Some(target), |value| {
            let Some(dict) = value.as_dict() else {
                return Ok(None);
            };
            if !names::is(doc, dict.get(b"R"), b"C")? {
                return Ok(None);
            }
            let Some(page) = dict.get(b"P") else {
                return Ok(None);
            };
            let at = match names::end(doc, page)? {
                Some(id) => Some((id, Asked::Page)),
                None => names::end(doc, target)?.map(|id| (id, Asked::Target)),
            };
            if let Some(known) = at.and_then(|at| self.attached.get(&at)) {
                return Ok(*known);
            }
            let found = names::look(doc, Some(page), |page| self.attachment(page))?.flatten();
            self.attached.extend(at.map(|at| (at, found)));
            Ok(found)
        })?;
        page.unwrap_or(Ok(None))
    }

    /// [`Fixer::embedded`] of the value of `/P`.
    fn attachment(&self, page: &Object) -> Attached {
        match page {
            Object::Int(number) => {
                let number = usize::try_from(*number).ok().and_then(|n| n.checked_add(1));
                let place = number.and_then(|number| self.places.get(&number).copied());
                Some(place.and_then(|place| i64::try_from(place).ok()))
            }
            name @ (Object::Str(_) | Object::Name(_)) => {
                #[cfg(test)]
                names::steps::bytes(name);
                let lead = self.index.named(name);
                lead.filter(|lead| self.kept.left(*lead)).map(|_| None)
            }
            _ => None,
        }
    }

    /// The value is an action that goes, direct or by reference.
    fn dead_value(&mut self, value: &Object) -> Result<bool, Error> {
        match value {
            Object::Dict(dict) => self.dead_action(dict),
            Object::Ref(id) if !self.kept.left_out(*id) => {
                let doc = self.doc;
                let Some(end) = names::end(doc, value)? else {
                    return Ok(false);
                };
                if let Some(known) = self.dead.get(&end) {
                    return Ok(*known);
                }
                let dead = names::look(doc, Some(&Object::Ref(end)), |action| {
                    action.as_dict().map(|action| self.dead_action(action))
                })?;
                let dead = dead.flatten().unwrap_or(Ok(false))?;
                self.dead.insert(end, dead);
                Ok(dead)
            }
            _ => Ok(false),
        }
    }

    /// `value` with replacement, also in what already took its place: a value made anew is a copy
    /// that may refer to a page left out deeper. `None`: no replacements.
    fn fix_new(&mut self, value: &Object, new: Option<Object>) -> Result<Option<Object>, Error> {
        match new {
            Some(new) => Ok(Some(self.fix(&new)?.unwrap_or(new))),
            None => self.fix(value),
        }
    }

    /// The value with replacement; `None` — no replacements.
    fn fix(&mut self, object: &Object) -> Result<Option<Object>, Error> {
        Ok(match object {
            Object::Ref(id) if self.kept.left_out(*id) => {
                self.count += 1;
                Some(Object::Null)
            }
            Object::Array(items) => {
                let mut changed = false;
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    if self.dead_value(item)? {
                        self.count += 1;
                        changed = true;
                        continue;
                    }
                    match self.fix(item)? {
                        Some(new) => {
                            changed = true;
                            out.push(new);
                        }
                        None => out.push(item.clone()),
                    }
                }
                changed.then_some(Object::Array(out))
            }
            Object::Dict(dict) => self.fix_dict(dict)?.map(Object::Dict),
            _ => None,
        })
    }

    /// The dictionary with replacement; `None` — no replacements. The order of other keys is as
    /// before.
    fn fix_dict(&mut self, dict: &Dict) -> Result<Option<Dict>, Error> {
        let mut out: Option<Dict> = None;
        let mut leave = Vec::new();
        let kind = match dict.contains_key(b"D") || dict.contains_key(b"T") {
            true => names::kind(self.doc, dict)?,
            false => None,
        };
        let kind = kind.as_ref().map(Name::as_bytes);
        for (at, (key, value)) in dict.iter().enumerate() {
            let is_dest = match key.as_bytes() {
                b"Dest" => has_dest(dict),
                b"D" => kind == Some(b"GoTo"),
                // An action by reference is a dictionary.
                b"OpenAction" => true,
                _ => false,
            };
            let gone = matches!(value, Object::Ref(id) if self.kept.left_out(*id))
                || match key.as_bytes() {
                    b"Dest" | b"D" | b"OpenAction" | b"SD" => self.dead_dest(value, is_dest)?,
                    _ => false,
                }
                || self.dead_value(value)?;
            if gone {
                out.get_or_insert_with(|| dict.clone());
                leave.push(at);
                self.count += 1;
                let number =
                    is_dest && matches!(self.target(value)?.1.first, Some(First::Number(_)));
                self.integers += usize::from(number);
                continue;
            }
            let peers = key.as_bytes() == b"Ref" && dict.contains_key(b"S");
            let mut new = None;
            if is_dest {
                new = self.numbered(value)?;
            } else if peers {
                self.peers.extend(names::end(self.doc, value)?);
                new = self.taken(value);
            }
            if new.is_none()
                && key.as_bytes() == b"T"
                && kind == Some(b"GoToE")
                && let Some(Some(page)) = self.embedded(dict)?
            {
                match names::end(self.doc, value)? {
                    Some(end) => drop(self.patches.insert(end, Patch::Target(page))),
                    None => {
                        let mut value = value.clone();
                        Patch::Target(page).apply(&mut value);
                        new = Some(value);
                    }
                }
            }
            if let Some(new) = self.fix_new(value, new)? {
                let out = out.get_or_insert_with(|| dict.clone());
                if peers && matches!(&new, Object::Array(items) if items.is_empty()) {
                    leave.push(at);
                } else {
                    out.insert(key.clone(), new);
                }
            }
        }
        if let Some(out) = &mut out {
            take_out(out, &leave);
        }
        Ok(out)
    }
}

/// Remove the pairs of `dict` at `places`, given in their order, in one pass.
pub(super) fn take_out(dict: &mut Dict, places: &[usize]) {
    let mut places = places.iter().peekable();
    if places.peek().is_none() {
        return;
    }
    let mut at = 0;
    dict.retain(|_, _| {
        let goes = places.next_if(|place| **place == at).is_some();
        at += 1;
        !goes
    });
}

/// The names that links of the document use without having them: a name of another file
/// under such a key would bring the dead link to life.
pub fn unknown_names(doc: &Document) -> Result<Used, Error> {
    let mut own = Names::new(doc)?;
    let files = names::named(doc, b"EmbeddedFiles");
    if let Some(e) = files.error {
        return Err(e);
    }
    let files = names::strings(files.pairs);
    let mut out = Used::default();
    // A value by reference is read once under a key: many links, fields and actions may share it.
    let mut read: BTreeSet<(ObjId, &str)> = BTreeSet::new();
    let mut first = |value: &Object, key| -> Result<bool, Error> {
        Ok(names::end(doc, value)?.is_none_or(|id| read.insert((id, key))))
    };
    let mut queue: Vec<ObjId> = Vec::new();
    refs(&Object::Dict(doc.store().trailer().clone()), &mut queue);
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    while let Some(id) = queue.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(parsed) = doc.get(id)? else {
            continue;
        };
        let mut dicts: Vec<&Dict> = Vec::new();
        let mut stack: Vec<&Object> = Vec::new();
        match &parsed.body {
            Body::Object(object) => stack.push(object),
            Body::Stream(stream) => dicts.push(&stream.dict),
        }
        loop {
            while let Some(object) = stack.pop() {
                match object {
                    Object::Ref(id) => queue.push(*id),
                    Object::Array(items) => stack.extend(items),
                    Object::Dict(dict) => dicts.push(dict),
                    _ => {}
                }
            }
            let Some(dict) = dicts.pop() else { break };
            stack.extend(dict.iter().map(|(_, value)| value));
            let action = names::kind(doc, dict)?;
            let kind = action.as_ref().map(Name::as_bytes);
            let used = match kind {
                Some(b"Hide") => dict.get(b"T").cloned(),
                Some(b"SubmitForm" | b"ResetForm") => dict.get(b"Fields").cloned(),
                _ => None,
            };
            let locked = match dict.get(b"Lock") {
                Some(lock) if first(lock, "Lock")? => names::look(doc, Some(lock), |lock| {
                    lock.as_dict().and_then(|lock| lock.get(b"Fields")).cloned()
                })?
                .flatten(),
                _ => None,
            };
            for used in [used, locked].into_iter().flatten() {
                if !first(&used, "Fields")? {
                    continue;
                }
                names::look(doc, Some(&used), |used| {
                    let names = match used {
                        Object::Array(items) => items.as_slice(),
                        one => std::slice::from_ref(one),
                    };
                    out.fields
                        .extend(names.iter().filter_map(|name| match name {
                            Object::Str(name) => Some(name.clone()),
                            _ => None,
                        }));
                })?;
            }
            let dest = match kind {
                Some(b"GoTo") => dict.get(b"D"),
                Some(b"GoToE") if !dict.contains_key(b"F") => {
                    if let Some(target) = dict.get(b"T")
                        && first(target, "T")?
                        && let Some(Some(key)) = names::look(doc, Some(target), |target| {
                            target
                                .as_dict()
                                .and_then(|target| target.get(b"N"))
                                .cloned()
                        })?
                        && first(&key, "N")?
                        && let Some(Object::Str(key)) = names::atom(doc, Some(&key))?
                        && !files.contains_key(&key)
                    {
                        out.files.insert(key);
                    }
                    None
                }
                _ if has_dest(dict) => dict.get(b"Dest"),
                _ => None,
            };
            let Some(dest) = dest else { continue };
            if !first(dest, "Dest")? {
                continue;
            }
            let Some(name) = names::atom(doc, Some(dest))? else {
                continue;
            };
            if own.head(doc, &name)?.is_none() {
                match name {
                    Object::Name(name) => out.names.insert(name.as_bytes().to_vec()),
                    Object::Str(name) => out.strings.insert(name),
                    _ => false,
                };
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::join::tests::pdf;
    use super::*;

    /// D10: a GoTo to a removed page goes whole, with `/Next`, from every place that refers to it.
    #[test]
    fn dead_actions_go_whole() {
        let page =
            |more: &str| format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {more} >>");
        let mut doc = pdf(&[
            // By a reference to a reference.
            "<< /Type /Catalog /Pages 2 0 R /OpenAction 8 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            page("/AA << /O 5 0 R /C 6 0 R >> /Annots [7 0 R]"),
            page(""),
            "<< /S /GoTo /D [4 0 R /Fit] >>".into(),
            "<< /S /GoTo /D [3 0 R /Fit] /Next [5 0 R << /S /Named /N /NextPage >>] >>".into(),
            "<< /Subtype /Link /Rect [0 0 9 9] /A << /S /GoTo /D [4 0 R /Fit] /Next 6 0 R >> >>"
                .into(),
            "5 0 R".into(),
        ]);
        let index = Index::new(&doc).expect("reads");
        doc.keep_pages(&[1]).expect("two pages");
        let dropped = index.select(&mut doc, &[1]).expect("reads");
        let dict = |n| {
            names::dict(&doc, Some(&Object::Ref(ObjId::new(n, 0))))
                .expect("reads")
                .expect("a dictionary")
        };
        assert!(!doc.catalog().contains_key(b"OpenAction"));
        let actions = names::dict(&doc, dict(3).get(b"AA"))
            .expect("reads")
            .expect("/AA");
        assert!(!actions.contains_key(b"O") && actions.contains_key(b"C"));
        assert!(!dict(7).contains_key(b"A"));
        let Some(Object::Array(next)) = dict(6).get(b"Next").cloned() else {
            panic!("{:?}", dict(6));
        };
        assert_eq!(next.len(), 1, "{next:?}");
        // `/OpenAction`, `/O`, `/A` and the item of `/Next`.
        assert_eq!(dropped.count, 4);
    }

    /// The keys of a dictionary that all go but the first and the last are not taken out one by
    /// one.
    #[test]
    fn many_keys_go_at_once() {
        let moved = |count: usize| {
            let keys: String = (0..count).map(|n| format!("/K{n:04} 4 0 R ")).collect();
            let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>";
            let mut doc = pdf(&[
                "<< /Type /Catalog /Pages 2 0 R /X 5 0 R >>".into(),
                "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
                page.into(),
                page.into(),
                format!("<< /First 1 {keys} /Last 2 >>"),
            ]);
            let index = Index::new(&doc).expect("reads");
            doc.keep_pages(&[1]).expect("two pages");
            ifpdf_cos::testing::steps::take();
            let dropped = index.select(&mut doc, &[1]).expect("reads");
            let moved = ifpdf_cos::testing::steps::take();
            assert_eq!(dropped.count, count);
            let left = names::dict(&doc, Some(&Object::Ref(ObjId::new(5, 0)))).expect("reads");
            let left = left.expect("a dictionary");
            let left: Vec<_> = left.iter().map(|(_, value)| value.as_int()).collect();
            assert_eq!(left, [Some(1), Some(2)]);
            moved
        };
        let (few, many) = (moved(100), moved(400));
        assert!(few > 0 && many < 8 * few, "{few} {many}");
    }

    /// An array of annotations that a hundred pages name, each by a reference of its own, is looked
    /// through once, and each page has the widget at its end.
    #[test]
    fn shared_annotations_are_looked_through_once() {
        const MANY: usize = 100;
        let refs = |from: usize| -> String {
            let refs = (from..from + MANY).map(|n| format!("{n} 0 R "));
            refs.collect()
        };
        let mut objs = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            format!("<< /Type /Pages /Kids [{}] /Count {MANY} >>", refs(3)),
        ];
        objs.extend((3..3 + MANY).map(|n| {
            let annots = n + MANY;
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Annots {annots} 0 R >>")
        }));
        objs.extend((0..MANY).map(|_| format!("{} 0 R", 3 + 2 * MANY)));
        objs.push(format!("[{}]", refs(4 + 2 * MANY)));
        objs.extend((1..MANY).map(|_| "<< /Subtype /Link /Rect [0 0 9 9] >>".to_owned()));
        objs.push("<< /Subtype /Widget /Rect [0 0 9 9] >>".into());
        let doc = pdf(&objs);
        names::steps::take();
        let index = Index::new(&doc).expect("reads");
        let steps = names::steps::take();
        assert_eq!(index.widgets, (1..=MANY).collect());
        assert!(steps < 10 * MANY, "{steps}");
    }

    /// A long string as `/P` of the targets of embedded go-to actions is looked up once, by the
    /// reference of each `/P` and by that of a shared target. A dictionary that is a target here
    /// and a `/P` there has an answer for each.
    #[test]
    fn a_long_attachment_page_is_looked_up_once() {
        const LONG: usize = 10_000;
        let long = "x".repeat(LONG);
        let page =
            |more: &str| format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] {more} >>");
        let to = |target: &str| format!("<< /S /GoToE /T {target} >> ");
        let mut doc = pdf(&[
            format!(
                "<< /Type /Catalog /Pages 2 0 R /Names << /Dests << /Names [({long}) [4 0 R /Fit]] \
                 >> >> >>"
            ),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            page(&format!(
                "/Own [{}] /Shared [{}{}]",
                to("<< /R /C /P 5 0 R >>").repeat(100),
                to("6 0 R").repeat(100),
                to("<< /R /C /P 6 0 R >>")
            )),
            page(""),
            format!("({long})"),
            format!("<< /R /C /P ({long}) >>"),
        ]);
        let index = Index::new(&doc).expect("reads");
        doc.keep_pages(&[1]).expect("two pages");
        names::steps::take();
        index.select(&mut doc, &[1]).expect("reads");
        let steps = names::steps::take();
        let page = names::dict(&doc, Some(&Object::Ref(ObjId::new(3, 0)))).expect("reads");
        let page = page.expect("a page");
        let left = |key: &[u8]| match page.get(key) {
            Some(Object::Array(items)) => items.clone(),
            other => panic!("{other:?}"),
        };
        assert!(left(b"Own").is_empty());
        let shared = left(b"Shared");
        assert_eq!(shared.len(), 1, "{shared:?}");
        let target = shared[0].as_dict().and_then(|action| action.get(b"T"));
        let p = target.and_then(Object::as_dict).and_then(|t| t.get(b"P"));
        assert_eq!(p, Some(&Object::Ref(ObjId::new(6, 0))));
        assert!(steps < 10 * LONG, "{steps}");
    }

    /// A destination with a page number that a hundred names share, as an array and by a
    /// dictionary, is made once and stays one object; that of the file is as it was. A direct one
    /// stays direct.
    #[test]
    fn a_shared_page_number_is_replaced_once() {
        const LONG: usize = 1_000;
        let names: String = (0..100)
            .map(|n| format!("(a{n:02}) 5 0 R "))
            .chain((0..100).map(|n| format!("(b{n:02}) 6 0 R ")))
            .collect();
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>";
        let mut doc = pdf(&[
            format!(
                "<< /Type /Catalog /Pages 2 0 R /Names << /Dests << /Names [{names} (c) [0 /Fit] \
                 (d) << /D 5 0 R >>] >> >> >>"
            ),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            page.into(),
            page.into(),
            format!("[0 /Fit {}]", "0 ".repeat(LONG - 2)),
            "<< /D 5 0 R >>".into(),
        ]);
        names::steps::take();
        let index = Index::new(&doc).expect("reads");
        doc.keep_pages(&[1]).expect("two pages");
        let dropped = index.select(&mut doc, &[1]).expect("reads");
        let steps = names::steps::take();
        assert_eq!((dropped.count, dropped.integers), (0, 202));
        assert!(steps < 10 * LONG, "{steps}");
        let read = names::strings(names::named(&doc, b"Dests").pairs);
        let of = |kind: u8| -> BTreeSet<ObjId> {
            let of = read.iter().filter(|(key, _)| key[0] == kind);
            of.map(|(_, value)| value.as_ref_id().expect("an object"))
                .collect()
        };
        let (arrays, dicts) = (of(b'a'), of(b'b'));
        assert_eq!((read.len(), arrays.len(), dicts.len()), (202, 1, 1));
        let array = Object::Ref(*arrays.first().expect("one"));
        let value = |object: &Object| {
            let value = names::deref(&doc, Some(object)).expect("reads");
            value.expect("a value")
        };
        let first = |object: &Object| match value(object) {
            Object::Array(items) => items[0].clone(),
            other => panic!("{other:?}"),
        };
        let page = Object::Ref(ObjId::new(3, 0));
        assert_eq!(first(&array), page);
        assert_eq!(first(&Object::Ref(ObjId::new(5, 0))), Object::Int(0));
        for dict in [
            value(&Object::Ref(*dicts.first().expect("one"))),
            read[&b"d"[..]].clone(),
        ] {
            let dest = dict.as_dict().and_then(|dict| dict.get(b"D"));
            assert_eq!(dest, Some(&array), "{dict:?}");
        }
        assert_eq!(
            read[&b"c"[..]],
            Object::Array(vec![page, Object::Name(Name::new("Fit"))])
        );
    }

    /// D13: 400 links share long destinations by a name, a string and a reference: each is read
    /// once, in the walk of a selection and in the search for names used in vain.
    #[test]
    fn long_destinations_are_read_once() {
        const LONG: usize = 1_000;
        let long = |page: u32| format!("[{page} 0 R /Fit {}]", "0 ".repeat(LONG));
        let page = |more: &str| {
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources << >> {more} >>")
        };
        let kinds = [
            "/Dest /x",
            "/Dest (y)",
            "/Dest 5 0 R",
            "/A << /S /GoTo /D 5 0 R >>",
            "/A << /S 6 0 R /D /x >>",
            "/A << /S /GoToE /T 7 0 R >>",
            "/Dest /kept",
            "/Dest 6 0 R",
        ];
        let links: Vec<String> = (0..400)
            .map(|n| {
                let keys = kinds[n % kinds.len()];
                format!("<< /Subtype /Link /Rect [0 0 9 9] {keys} >>")
            })
            .collect();
        let annots: String = (0..400).map(|n| format!("{} 0 R ", n + 8)).collect();
        let mut objs = vec![
            format!(
                "<< /Type /Catalog /Pages 2 0 R /Dests << /x {} /kept {} >> \
                 /Names << /Dests << /Names [(y) << /D 5 0 R >>] >> >> >>",
                long(4),
                long(3)
            ),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".into(),
            page(&format!("/Annots [{annots}]")),
            page(""),
            long(4),
            long(4),
            format!("<< /R /C /N (no) /X [{}] >>", "0 ".repeat(LONG)),
        ];
        objs.extend(links);
        let mut doc = pdf(&objs);
        // The items written in the file, each read a few times, against 50 links of each kind.
        let bound = 5 * (6 * LONG);
        names::steps::take();
        let used = unknown_names(&doc).expect("reads");
        let steps = names::steps::take();
        assert!(steps < bound, "{steps}");
        assert_eq!(used.files, BTreeSet::from([b"no".to_vec()]));
        assert!(used.names.is_empty() && used.strings.is_empty(), "{used:?}");
        let index = Index::new(&doc).expect("reads");
        doc.keep_pages(&[1]).expect("two pages");
        index.select(&mut doc, &[1]).expect("reads");
        let steps = names::steps::take();
        assert!(steps < bound, "{steps}");
        let gone = index.gone(&[1]);
        assert_eq!(gone.names, BTreeSet::from([b"x".to_vec()]));
        assert_eq!(gone.strings, BTreeSet::from([b"y".to_vec()]));
        for n in 0..400 {
            let id = Object::Ref(ObjId::new(n + 8, 0));
            let link = names::dict(&doc, Some(&id))
                .expect("reads")
                .expect("a link");
            let has = link.contains_key(b"Dest") || link.contains_key(b"A");
            // The action with an array as `/S` is none, and `/kept` is on the page that stays.
            assert_eq!(has, matches!(n % 8, 4..=6), "{n}: {link:?}");
        }
    }

    /// Once the index is read, a page costs the same whatever the number of the others.
    #[test]
    fn a_page_costs_the_same_in_a_longer_book() {
        let steps = |count: u32| {
            let tree = 2 * count + 3;
            let kids: String = (0..count).map(|n| format!("{} 0 R ", 2 * n + 3)).collect();
            let names: String = (0..count)
                .map(|n| format!("(n{n:03}) [{} 0 R /Fit] ", 2 * n + 3))
                .collect();
            let mut objs = vec![
                format!(
                    "<< /Type /Catalog /Pages 2 0 R /Names << /Dests << /Names [{names}] >> >> \
                     /StructTreeRoot {tree} 0 R >>"
                ),
                format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"),
            ];
            for n in 0..count {
                let annot = 2 * n + 4;
                objs.push(format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Annots [{annot} 0 R] >>"
                ));
                objs.push(format!(
                    "<< /Subtype /Link /Rect [0 0 9 9] /Dest (n{:03}) >>",
                    (n + 1) % count
                ));
            }
            // Object `tree` is the root, an element of each page after it.
            let elements: String = (1..=count).map(|n| format!("{} 0 R ", tree + n)).collect();
            let numbers: String = (0..count)
                .map(|n| format!("{n} [{} 0 R] ", tree + 1 + n))
                .collect();
            objs.push(format!(
                "<< /Type /StructTreeRoot /K [{elements}] /ParentTree << /Nums [{numbers}] >> >>"
            ));
            objs.extend((0..count).map(|n| {
                let page = 2 * n + 3;
                format!("<< /Type /StructElem /S /P /P {tree} 0 R /Pg {page} 0 R /K 0 >>")
            }));
            let mut doc = pdf(&objs);
            let index = Index::new(&doc).expect("reads");
            names::steps::take();
            doc.keep_pages(&[7]).expect("a page");
            let dropped = index.select(&mut doc, &[7]).expect("reads");
            // The names of the other pages and the link of this one.
            assert_eq!(dropped.count, count as usize);
            names::steps::take()
        };
        let (short, long) = (steps(50), steps(100));
        // The page and its annotation; the elements read as well.
        assert!(long < short + 2, "{short} {long}");
    }
}
