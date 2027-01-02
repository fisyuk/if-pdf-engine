//! Page transfer: the page dictionary, annotations as annotations. The field widgets are not
//! transferred by the engine transfer, as in gs (`strict-fields-merge`): their list goes to the
//! caller's step in the same session.
//!
//! The call goes in passes. The plan: the copy number k of each page and the fate of each `/Annots`
//! entry — without indices, so that the walk knows which objects of the R4 set and which pages will
//! have a copy. The places: indices in the order of R12 and the value walk. The write
//! (`Session::finish`), then the tree nodes.
//!
//! The plan holds each source dictionary once, by an `Arc`, whatever the number of its places; a
//! copy comes into being at its write, so the target refuses with one in hand. The work of the
//! places that repeat is counted before the lists of places are made (D6).
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ifpdf_cos::{Dict, Error, ErrorKind, Name, ObjId, Object, Put};

use super::annots::WIDGET;
use super::walk::{Rewriter, Session};
use super::{Report, argument, unsupported};
use crate::document::{Chain, Document};
use crate::edit::{Batch, InsertPlan};
use crate::page::Page;
use crate::tree::{ATTRIBUTES, CROP, MEDIA, PageEntry, RESOURCES, ROTATE};
use crate::value::Step;

/// A copy of an annotation dictionary (R4).
#[derive(Clone, Debug)]
struct AnnotCopy {
    dict: Arc<Dict>,
    k: usize,
    /// A new page for `/P`.
    page: ObjId,
}

impl AnnotCopy {
    fn build(&self, rw: &mut Rewriter<'_>) -> Result<Dict, Error> {
        let saved = rw.set_k(self.k);
        let result = self.pairs(rw);
        rw.set_k(saved);
        Dict::from_pairs(result?)
    }

    fn pairs(&self, rw: &mut Rewriter<'_>) -> Result<Vec<(Name, Object)>, Error> {
        let mut pairs = Vec::with_capacity(self.dict.len());
        for (key, value) in self.dict.iter() {
            let value = match key.as_bytes() {
                b"P" => Some(Object::Ref(self.page)),
                b"StructParent" => None,
                b"Dest" | b"A" => {
                    rw.set_dest_k(Some(self.k));
                    let value = rw.entry(&self.dict, key, value);
                    rw.set_dest_k(None);
                    value?
                }
                _ => rw.entry(&self.dict, key, value)?,
            };
            if let Some(value) = value {
                pairs.push((key.clone(), value));
            }
        }
        Ok(pairs)
    }

    /// The walk of the copy's values (R12): without `/P` and `/StructParent`.
    fn walk(&self, session: &mut Session<'_, '_>, batch: &Batch<'_>) -> Result<(), Error> {
        for (key, value) in self.dict.iter() {
            match key.as_bytes() {
                b"P" | b"StructParent" => {}
                _ => session.walk_entry(batch, (&self.dict, key), value, self.k)?,
            }
        }
        Ok(())
    }
}

/// The `/Annots` entry of a page copy.
#[derive(Clone, Debug)]
enum Entry {
    Indirect(ObjId),
    Direct(Box<AnnotCopy>),
}

/// An inherited attribute of a page copy (R2).
#[derive(Clone, Debug)]
enum Inherit {
    /// A value in source terms.
    Value(Arc<Object>),
    /// A shared new object of the holder's direct `/Resources`.
    Shared(ObjId),
}

/// A copy of a page dictionary (R2).
#[derive(Clone, Debug)]
struct PageCopy {
    source: Arc<PageSource>,
    k: usize,
    node: ObjId,
    annots: Vec<Entry>,
    inherited: Vec<(Name, Inherit)>,
}

impl PageCopy {
    fn build(&self, rw: &mut Rewriter<'_>) -> Result<Put, Error> {
        let saved = rw.set_k(self.k);
        let result = self.pairs(rw);
        rw.set_k(saved);
        Ok(Put::Object(Object::Dict(Dict::from_pairs(result?)?)))
    }

    fn pairs(&self, rw: &mut Rewriter<'_>) -> Result<Vec<(Name, Object)>, Error> {
        let dict = &self.source.dict;
        let mut pairs = Vec::with_capacity(dict.len() + self.inherited.len());
        for (key, value) in self.source.entries() {
            let value = match key.as_bytes() {
                b"Parent" => Some(Object::Ref(self.node)),
                b"Annots" => {
                    let mut items = Vec::with_capacity(self.annots.len());
                    for entry in &self.annots {
                        items.push(match entry {
                            Entry::Indirect(id) => Object::Ref(*id),
                            Entry::Direct(copy) => Object::Dict(copy.build(rw)?),
                        });
                    }
                    Some(Object::Array(items))
                }
                b"StructParents" | b"B" | b"DPart" => None,
                _ => rw.entry(dict, key, value)?,
            };
            if let Some(value) = value {
                pairs.push((key.clone(), value));
            }
        }
        for (key, value) in &self.inherited {
            pairs.push((
                key.clone(),
                match value {
                    Inherit::Value(value) => rw.object(value)?,
                    Inherit::Shared(id) => Object::Ref(*id),
                },
            ));
        }
        Ok(pairs)
    }
}

/// An entry of `/Annots` in the plan.
#[derive(Clone, Debug)]
pub(super) struct Note {
    id: Option<ObjId>,
    pub(super) dict: Arc<Dict>,
    /// `None` for a field widget.
    subtype: Option<Box<Name>>,
    /// The number of the dictionary in the call.
    own: u32,
    /// What a place of the dictionary after the first weighs (D6).
    again: u32,
}

impl Note {
    /// A field widget: the engine transfer does not transfer it, there is no entry.
    fn is_widget(&self) -> bool {
        self.subtype.is_none()
    }
}

/// The `/Annots` of pages: one for an array, whatever the number of pages that share it.
#[derive(Debug, Default)]
pub(super) struct List {
    notes: Vec<Note>,
    widgets: usize,
    /// The number of the list in the call.
    own: usize,
    /// What a place of the list after the first weighs: every dictionary of it has a place then.
    again: usize,
}

/// An inherited attribute of the plan: its number, the value, the holder of the direct
/// `/Resources`.
type Inherited = (usize, Arc<Object>, Option<usize>);

/// What the plan takes from a page object.
#[derive(Debug)]
pub(super) struct PageSource {
    record: usize,
    pub(super) dict: Arc<Dict>,
    /// The page is written as a stream.
    stream: bool,
    /// The attributes whose own entry the page passes: the inherited value replaces it, and a
    /// reference to a missing object is never copied.
    passed: [bool; 4],
    pub(super) list: Arc<List>,
    pub(super) inherited: Vec<Inherited>,
    /// What a place of the page after the first weighs (D6), without its annotations and without
    /// what `over` has.
    again: usize,
    /// The inherited values that every page under the holder walks and copies: the holder, the
    /// attribute and the items over those of a rectangle.
    over: Vec<(usize, usize, usize)>,
}

impl PageSource {
    /// The entries of the page dictionary that the copy has or replaces: the copy is no stream, so
    /// those of the stream stay behind.
    fn entries(&self) -> impl Iterator<Item = (&Name, &Object)> {
        self.dict.iter().filter(|(key, _)| {
            !(self.stream && InsertPlan::STREAM_KEYS.contains(&key.as_bytes()))
                && !(0..ATTRIBUTES.len()).any(|at| {
                    self.passed.get(at) == Some(&true) && attribute(at).as_bytes() == key.as_bytes()
                })
        })
    }
}

/// The page plan of a call.
pub(crate) struct PagePlan {
    pub(super) source: Arc<PageSource>,
    k: usize,
}

/// A field widget of a page of the call that the engine's transfer does not transfer (as gs
/// `strict-fields-merge`): it can be transferred by a step of the caller in the same session
/// ([`super::PagesStep`]).
#[derive(Clone, Debug)]
pub struct PageWidget {
    /// A page of the call: the place in the list `pages` (from 0).
    pub page: usize,
    /// The copy number k of the page (R4).
    pub k: usize,
    /// The place of the entry in the source `/Annots` (from 0).
    pub place: usize,
    /// The widget number in the source; `None` — a direct dictionary in `/Annots`.
    pub id: Option<ObjId>,
    /// The widget dictionary: one for all places of the widget in the call.
    pub dict: Arc<Dict>,
}

/// The copy number of the page entry `record`: the copies in the registry and in the call plus one.
fn next_k(session: &Session<'_, '_>, counts: &BTreeMap<usize, usize>, record: usize) -> usize {
    session.tr.page_copies.get(&record).map_or(0, Vec::len)
        + counts.get(&record).copied().unwrap_or(0)
        + 1
}

/// The value of an attribute in an entry of the page tree, and its items.
type Holding = (Option<Arc<Object>>, usize);

/// An annotation dictionary in [`Sources`]: its number, its items and the dictionary.
type Known = (u32, u32, Arc<Dict>);

/// What the pages of a call share, read once (D5).
struct Sources<'s> {
    source: &'s Document,
    /// Whether a page gets the default `/CropBox` and `/Rotate` ([`crate::edit::InsertPlan`]).
    gives: (bool, bool),
    /// By the page record and the holders of its inheritable attributes.
    pages: BTreeMap<(usize, [Option<usize>; 4]), Arc<PageSource>>,
    /// The page dictionary by its record.
    dicts: BTreeMap<usize, Arc<Dict>>,
    /// By the end of the array's chain or, for a direct one, by its page record; and whether the
    /// page is rotated: the read of an annotation looks at that too.
    lists: BTreeMap<(Result<ObjId, usize>, bool), Arc<List>>,
    /// Annotation dictionaries by their object; a hash table is one block of memory, which goes
    /// back whole before the widgets are listed, and it is only asked, never walked.
    notes: HashMap<ObjId, Known>,
    /// Direct ones by the holder and the path.
    direct: BTreeMap<(ObjId, Vec<Step>), Known>,
    /// Inherited values by the holder and the attribute, with their items.
    values: BTreeMap<(usize, usize), Holding>,
}

impl<'s> Sources<'s> {
    fn new(source: &'s Document, gives: (bool, bool)) -> Sources<'s> {
        Sources {
            source,
            gives,
            pages: BTreeMap::new(),
            dicts: BTreeMap::new(),
            lists: BTreeMap::new(),
            notes: HashMap::new(),
            direct: BTreeMap::new(),
            values: BTreeMap::new(),
        }
    }

    /// The page `number` (from 1) of the tree entry `entry`.
    fn page(&mut self, number: usize, entry: &PageEntry) -> Result<Arc<PageSource>, Error> {
        let record = entry.record;
        // The entry the page takes, past passed entries, as `Page` does.
        let holders: [Option<usize>; 4] = std::array::from_fn(|key| {
            let source = self.source;
            source.tree.taken(entry, key, &source.store, &source.ends)
        });
        if let Some(known) = self.pages.get(&(record, holders)) {
            return Ok(known.clone());
        }
        let page = self
            .source
            .page(number)
            .ok_or_else(|| argument(format!("no page {number}")))??;
        let list = self.list(&page, record)?;
        let mut passed = [false; 4];
        let mut inherited = Vec::new();
        let mut over = Vec::new();
        for key in [RESOURCES, MEDIA, CROP, ROTATE] {
            let holder = holders.get(key).copied().flatten();
            if holder == Some(record) {
                continue;
            }
            if let Some(passed) = passed.get_mut(key) {
                *passed = true;
            }
            let (raw, items) = match holder {
                Some(holder) => self.value(holder, key)?,
                None => (None, 0),
            };
            let shared = match (raw.as_deref(), holder) {
                (Some(Object::Dict(_)), Some(holder)) if key == RESOURCES => Some(holder),
                _ => None,
            };
            if let Some(holder) = holder
                && key != ROTATE
                && shared.is_none()
                && items > BOX_ITEMS
            {
                over.push((holder, key, items - BOX_ITEMS));
            }
            let value = match (key, raw) {
                (ROTATE, Some(_)) => Some(Object::Int(i64::from(page.rotate())).into()),
                (ROTATE, None) if self.gives.1 => Some(Object::Int(0).into()),
                (CROP, None) if self.gives.0 => {
                    Some(crate::edit::rect_object(&page.media_box())?.into())
                }
                (MEDIA, None) => Some(crate::edit::rect_object(&page.media_box())?.into()),
                (RESOURCES, None) => Some(Object::Dict(Dict::default()).into()),
                (_, value) => value,
            };
            if let Some(value) = value {
                inherited.push((key, value, shared));
            }
        }
        let dict = self
            .dicts
            .entry(record)
            .or_insert_with(|| Arc::new(page.dict().clone()))
            .clone();
        // The entries of `/Annots` weigh by themselves.
        let own = dict.iter().filter(|(key, _)| key.as_bytes() != b"Annots");
        let from = inherited.iter().filter(|(.., shared)| shared.is_none());
        let items = dict.len()
            + inherited.len()
            + own.map(|(_, value)| items(value)).sum::<usize>()
            + from
                .map(|(_, value, _)| items(value).min(BOX_ITEMS))
                .sum::<usize>();
        let made = Arc::new(PageSource {
            record,
            stream: page.value().stream().is_some(),
            dict,
            passed,
            list,
            inherited,
            again: items.max(LEAST as usize),
            over,
        });
        self.pages.insert((record, holders), made.clone());
        Ok(made)
    }

    /// The `/Annots` list of a page.
    fn list(&mut self, page: &Page<'_>, record: usize) -> Result<Arc<List>, Error> {
        let array = match page.dict().get(b"Annots") {
            Some(Object::Ref(id)) => match self.source.follow(*id) {
                Ok(Chain::End(end)) => Ok(end),
                _ => Err(record),
            },
            _ => Err(record),
        };
        let key = (array, page.rotate() != 0);
        if let Some(known) = self.lists.get(&key) {
            return Ok(known.clone());
        }
        let mut list = List {
            own: self.lists.len(),
            ..List::default()
        };
        for annotation in page.annotations()?.value {
            let next = count(self.notes.len() + self.direct.len());
            let read = || {
                let dict = annotation.dict();
                (next, count(dict_items(dict)), Arc::new(dict.clone()))
            };
            let (own, items, dict) = match annotation.value.id() {
                Some(id) => self.notes.entry(id).or_insert_with(read),
                None => {
                    let place = (annotation.value.holder(), annotation.value.path().to_vec());
                    self.direct.entry(place).or_insert_with(read)
                }
            }
            .clone();
            // `/Subtype` is read through references.
            let widget = annotation.subtype.as_bytes() == WIDGET;
            let again = if widget {
                WIDGET_PLACE
            } else {
                items.max(LEAST)
            };
            list.widgets += usize::from(widget);
            list.again = list.again.saturating_add(again as usize);
            list.notes.push(Note {
                id: annotation.id,
                dict,
                subtype: (!widget).then(|| Box::new(annotation.subtype)),
                own,
                again,
            });
        }
        let list = Arc::new(list);
        self.lists.insert(key, list.clone());
        Ok(list)
    }

    /// The value of the attribute `key` in the entry `holder`, as it lies there, and its items.
    fn value(&mut self, holder: usize, key: usize) -> Result<Holding, Error> {
        if let Some(known) = self.values.get(&(holder, key)) {
            return Ok(known.clone());
        }
        let name = attribute(key).as_bytes();
        let value = crate::edit::record_value(self.source, holder, name)?.map(Arc::new);
        let value = (value.clone(), value.as_deref().map_or(0, items));
        self.values.insert((holder, key), value.clone());
        Ok(value)
    }
}

/// What a place of a repeated page or annotation weighs at least, in items (D6): the bookkeeping of
/// a place.
const LEAST: u32 = 8;
/// The items of a rectangle: an inherited one weighs nothing on a page of its own.
const BOX_ITEMS: usize = 4;
/// What a place of a repeated widget weighs: the engine makes no copy of it.
const WIDGET_PLACE: u32 = 2;

/// A number of a call in the four bytes of a [`Note`].
fn count(number: usize) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}

/// The array items and dictionary pairs of a value, as the store counts them.
fn items(value: &Object) -> usize {
    let mut total = 0;
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Object::Array(items) => {
                total += items.len();
                stack.extend(items);
            }
            Object::Dict(dict) => {
                total += dict.len();
                stack.extend(dict.iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
    total
}

fn dict_items(dict: &Dict) -> usize {
    dict.len() + dict.iter().map(|(_, value)| items(value)).sum::<usize>()
}

/// The work of the places that repeat in a call (D6): a place counts when its dictionary already
/// has one in this call. A long inherited value counts for each page after the first one under its
/// holder: a `/CropBox` that is a dictionary is walked and copied for each of them.
struct Repeats {
    pages: BTreeSet<usize>,
    values: BTreeSet<(usize, usize)>,
    lists: BTreeSet<usize>,
    /// By the number of the dictionary.
    notes: Vec<bool>,
    items: usize,
    bound: usize,
}

impl Repeats {
    fn add(&mut self, items: usize) -> Result<(), Error> {
        self.items = self.items.saturating_add(items);
        if self.items > self.bound {
            return Err(Error::new(
                ErrorKind::Limit,
                format!(
                    "transfer: pages and annotations that repeat in the call take {} items, the \
                     limit is {}",
                    self.items, self.bound
                ),
            ));
        }
        Ok(())
    }

    /// One more place of a page.
    fn place(&mut self, page: &PageSource) -> Result<(), Error> {
        if !self.pages.insert(page.record) {
            self.add(page.again)?;
        }
        for &(holder, key, items) in &page.over {
            if !self.values.insert((holder, key)) {
                self.add(items)?;
            }
        }
        if !self.lists.insert(page.list.own) {
            return self.add(page.list.again);
        }
        for note in &page.list.notes {
            let own = note.own as usize;
            if self.notes.len() <= own {
                self.notes.resize(own + 1, false);
            }
            if let Some(known) = self.notes.get_mut(own)
                && std::mem::replace(known, true)
            {
                self.add(note.again as usize)?;
            }
        }
        Ok(())
    }
}

/// Pass 1 of the `pages` call (R2–R4): the plan without indices and the widgets of the pages. The
/// places that repeat take at most `bound` items (D6).
pub(crate) fn plan(
    session: &mut Session<'_, '_>,
    numbers: &[usize],
    gives: (bool, bool),
    bound: usize,
) -> Result<(Vec<PagePlan>, Vec<PageWidget>), Error> {
    let source = session.tr.source;
    if session.members.is_none() {
        return Err(argument(
            "page transfer without the source's annotation and form field set",
        ));
    }
    let mut sources = Sources::new(source, gives);
    let mut repeats = Repeats {
        pages: BTreeSet::new(),
        values: BTreeSet::new(),
        lists: BTreeSet::new(),
        notes: Vec::new(),
        items: 0,
        bound,
    };
    let mut pages = Vec::with_capacity(numbers.len());
    for &number in numbers {
        let entry = source
            .tree
            .pages
            .get(number - 1)
            .ok_or_else(|| argument(format!("no page {number}")))?;
        let record = entry.record;
        // The holders are taken over the occurrence's own path, not the run's.
        if let Some(repeat) = source.tree.repeats.get(&record)
            && let Some(key) = repeat.keys.iter().position(|differs| *differs)
        {
            return Err(unsupported(
                source.tree.records.get(record).and_then(|own| own.id()),
                format!(
                    "page {number} stands in the tree more than once and /{} differs on its \
                     paths: split the repeated pages first (Document::split_repeated_pages)",
                    attribute(key)
                ),
            ));
        }
        let page = sources.page(number, entry)?;
        repeats.place(&page)?;
        pages.push(page);
    }
    // The plan holds what it needs of these.
    drop((sources, repeats));
    // Every list below has the length counted above.
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    let mut plans = Vec::with_capacity(pages.len());
    let mut widgets = Vec::with_capacity(pages.iter().map(|page| page.list.widgets).sum());
    for (call_page, page) in pages.into_iter().enumerate() {
        let k = next_k(session, &counts, page.record);
        *counts.entry(page.record).or_default() += 1;
        session.planned.pages.insert(page.record);
        for (place, note) in page.list.notes.iter().enumerate() {
            if note.is_widget() {
                widgets.push(PageWidget {
                    page: call_page,
                    k,
                    place,
                    id: note.id,
                    dict: note.dict.clone(),
                });
            } else if let Some(id) = note.id {
                session.planned.annots.insert((id, k));
            }
        }
        plans.push(PagePlan { source: page, k });
    }
    Ok((plans, widgets))
}

/// The places of the `pages` call (R12): the page places, the value walk and the annotation places
/// (the write is pass 2, `Session::finish`); the result is the numbers of the new pages in plan
/// order.
pub(crate) fn place(
    session: &mut Session<'_, '_>,
    batch: &Batch<'_>,
    plans: Vec<PagePlan>,
    node: ObjId,
) -> Result<Vec<ObjId>, Error> {
    let mut page_ids = Vec::with_capacity(plans.len());
    let mut slots = Vec::with_capacity(plans.len());
    for plan in &plans {
        let index = session.reserve()?;
        session
            .copies
            .pages
            .entry(plan.source.record)
            .or_default()
            .push(index);
        slots.push(index);
        page_ids.push(session.id_of(index)?);
    }
    let mut shared: BTreeMap<usize, ObjId> = BTreeMap::new();
    let mut report = Report::default();
    for (plan, (&slot, &page_id)) in plans.iter().zip(slots.iter().zip(&page_ids)) {
        let k = plan.k;
        // The values of the page dictionary.
        for (key, value) in plan.source.entries() {
            match key.as_bytes() {
                b"Parent" | b"Annots" | b"StructParents" => {}
                b"B" => {
                    report.beads += match value {
                        Object::Array(items) => items.len().max(1),
                        _ => 1,
                    };
                }
                b"DPart" => report.document_refs += 1,
                _ => session.walk_entry(batch, (&plan.source.dict, key), value, k)?,
            }
        }
        let mut inherited = Vec::new();
        for (key, value, holder) in &plan.source.inherited {
            let name = Name::new(attribute(*key));
            if let Some(holder) = holder {
                let id = match shared.get(holder) {
                    Some(id) => *id,
                    None => {
                        let index = session.reserve()?;
                        let id = session.id_of(index)?;
                        session.walk_live(batch, value, 1)?;
                        let dict = value.clone();
                        session.fill(
                            index,
                            Box::new(move |rw: &mut Rewriter<'_>| {
                                Ok(Put::Object(rw.object(&dict)?))
                            }),
                        );
                        shared.insert(*holder, id);
                        id
                    }
                };
                inherited.push((name, Inherit::Shared(id)));
                continue;
            }
            session.walk_live(batch, value, k)?;
            inherited.push((name, Inherit::Value(value.clone())));
        }
        // Annotations in `/Annots` order; widgets — the caller's step.
        let list = &plan.source.list;
        let mut entries = Vec::with_capacity(list.notes.len() - list.widgets);
        for note in &list.notes {
            let Some(subtype) = &note.subtype else {
                continue;
            };
            *report.carried.entry((**subtype).clone()).or_default() += 1;
            let copy = AnnotCopy {
                dict: note.dict.clone(),
                k,
                page: page_id,
            };
            let index = match note.id {
                Some(id) => {
                    let index = session.reserve()?;
                    session.copies.annots.entry((id, k)).or_insert(index);
                    Some(index)
                }
                None => None,
            };
            copy.walk(session, batch)?;
            match index {
                Some(index) => {
                    let id = session.id_of(index)?;
                    session.fill(
                        index,
                        Box::new(move |rw: &mut Rewriter<'_>| {
                            Ok(Put::Object(Object::Dict(copy.build(rw)?)))
                        }),
                    );
                    entries.push(Entry::Indirect(id));
                }
                None => entries.push(Entry::Direct(Box::new(copy))),
            }
        }
        let copy = PageCopy {
            source: plan.source.clone(),
            k,
            node,
            annots: entries,
            inherited,
        };
        session.fill(slot, Box::new(move |rw: &mut Rewriter<'_>| copy.build(rw)));
    }
    report.pages = plans.len();
    merge_report(&mut session.report, report);
    Ok(page_ids)
}

/// The name of an inheritable attribute by number (Table 30).
fn attribute(key: usize) -> &'static str {
    ATTRIBUTES.get(key).copied().unwrap_or("")
}

fn merge_report(into: &mut Report, from: Report) {
    into.pages += from.pages;
    for (key, count) in from.carried {
        *into.carried.entry(key).or_default() += count;
    }
    into.beads += from.beads;
    into.document_refs += from.document_refs;
}
