//! Page transfer: the page dictionary, annotations as annotations. The field widgets are not
//! transferred by the engine transfer, as in gs (`strict-fields-merge`): their list goes to the
//! caller's step in the same session.
//!
//! The call goes in passes. The plan: the copy number k of each page and the fate of each `/Annots`
//! entry — without indices, so that the walk knows which objects of the R4 set and which pages will
//! have a copy. The places: indices in the order of R12 and the value walk. The write
//! (`Session::finish`), then the tree nodes.
use std::collections::BTreeMap;

use ifpdf_cos::{Dict, Error, Name, ObjId, Object, Put};

use super::annots::is_widget;
use super::walk::{Rewriter, Session};
use super::{Report, argument, unsupported};
use crate::edit::Batch;
use crate::tree::{ATTRIBUTES, CROP, MEDIA, RESOURCES, ROTATE};

/// A copy of an annotation dictionary (R4).
#[derive(Clone, Debug)]
struct AnnotCopy {
    dict: Dict,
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
                _ => session.walk_live(batch, value, self.k)?,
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
    Value(Object),
    /// A shared new object of the holder's direct `/Resources`.
    Shared(ObjId),
}

/// A copy of a page dictionary (R2).
#[derive(Clone, Debug)]
struct PageCopy {
    dict: Dict,
    k: usize,
    node: ObjId,
    annots: Option<Vec<Entry>>,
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
        let mut pairs = Vec::with_capacity(self.dict.len() + self.inherited.len());
        for (key, value) in self.dict.iter() {
            let value = match key.as_bytes() {
                b"Parent" => Some(Object::Ref(self.node)),
                b"Annots" => {
                    let mut items = Vec::new();
                    for entry in self.annots.as_deref().unwrap_or(&[]) {
                        items.push(match entry {
                            Entry::Indirect(id) => Object::Ref(*id),
                            Entry::Direct(copy) => Object::Dict(copy.build(rw)?),
                        });
                    }
                    Some(Object::Array(items))
                }
                b"StructParents" | b"B" | b"DPart" => None,
                _ => rw.entry(&self.dict, key, value)?,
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

/// The fate of an `/Annots` entry in the plan.
#[derive(Clone, Debug)]
enum Fate {
    /// A field widget: the engine transfer does not transfer it, there is no entry.
    Widget,
    /// An annotation copy.
    Copy { id: Option<ObjId>, dict: Dict },
}

/// The page plan of a call.
pub(crate) struct PagePlan {
    record: usize,
    k: usize,
    dict: Dict,
    fates: Vec<Fate>,
    /// Inherited attributes: the key, the value, the holder of the direct `/Resources`.
    inherited: Vec<(usize, Object, Option<usize>)>,
    /// The `/Annots` key is in the source.
    has_annots: bool,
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
    /// The widget dictionary.
    pub dict: Dict,
}

/// The copy number of the page entry `record`: the copies in the registry and in the call plus one.
fn next_k(session: &Session<'_, '_>, counts: &BTreeMap<usize, usize>, record: usize) -> usize {
    session.tr.page_copies.get(&record).map_or(0, Vec::len)
        + counts.get(&record).copied().unwrap_or(0)
        + 1
}

/// Pass 1 of the `pages` call (R2–R4): the plan without indices and the widgets of the pages.
pub(crate) fn plan(
    session: &mut Session<'_, '_>,
    numbers: &[usize],
    gives: (bool, bool),
) -> Result<(Vec<PagePlan>, Vec<PageWidget>), Error> {
    let source = session.tr.source;
    if session.members.is_none() {
        return Err(argument(
            "page transfer without the source's annotation and form field set",
        ));
    }
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    let mut plans = Vec::with_capacity(numbers.len());
    let mut widgets = Vec::new();
    for (call_page, &number) in numbers.iter().enumerate() {
        let entry = source
            .tree
            .pages
            .get(number - 1)
            .ok_or_else(|| argument(format!("no page {number}")))?
            .clone();
        let record = entry.record;
        // The holders below are taken over the occurrence's own path, not the run's.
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
        let k = next_k(session, &counts, record);
        *counts.entry(record).or_default() += 1;
        session.planned.pages.insert(record);
        let page = source
            .page(number)
            .ok_or_else(|| argument(format!("no page {number}")))??;
        let annotations = page.annotations()?.value;
        let mut fates = Vec::with_capacity(annotations.len());
        for (place, annotation) in annotations.into_iter().enumerate() {
            let dict = annotation.dict().clone();
            let id = annotation.id;
            if is_widget(&dict) {
                widgets.push(PageWidget {
                    page: call_page,
                    k,
                    place,
                    id,
                    dict,
                });
                fates.push(Fate::Widget);
                continue;
            }
            if let Some(id) = id {
                session.planned.annots.insert((id, k));
            }
            fates.push(Fate::Copy { id, dict });
        }
        let mut dict = page.dict().clone();
        let mut inherited = Vec::new();
        for key in [RESOURCES, MEDIA, CROP, ROTATE] {
            // The entry the page takes, past passed entries, as `Page` does.
            let holder = source.tree.taken(&entry, key, &source.store);
            if holder == Some(record) {
                continue;
            }
            // The page's own passed entry is not held: the inherited value replaces it, and a
            // reference to a missing object is never copied.
            dict.remove(attribute(key).as_bytes());
            let raw = match holder {
                Some(holder) => {
                    crate::edit::record_value(source, holder, attribute(key).as_bytes())?
                }
                None => None,
            };
            let shared = match (&raw, holder) {
                (Some(Object::Dict(_)), Some(holder)) if key == RESOURCES => Some(holder),
                _ => None,
            };
            let value = match (key, raw) {
                (ROTATE, Some(_)) => Some(Object::Int(i64::from(page.rotate()))),
                (ROTATE, None) if gives.1 => Some(Object::Int(0)),
                (CROP, None) if gives.0 => Some(crate::edit::rect_object(&page.media_box())?),
                (MEDIA, None) => Some(crate::edit::rect_object(&page.media_box())?),
                (RESOURCES, None) => Some(Object::Dict(Dict::default())),
                (_, value) => value,
            };
            if let Some(value) = value {
                inherited.push((key, value, shared));
            }
        }
        plans.push(PagePlan {
            record,
            k,
            dict,
            fates,
            inherited,
            has_annots: page.dict().contains_key(b"Annots"),
        });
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
            .entry(plan.record)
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
        for (key, value) in plan.dict.iter() {
            match key.as_bytes() {
                b"Parent" | b"Annots" | b"StructParents" => {}
                b"B" => {
                    report.beads += match value {
                        Object::Array(items) => items.len().max(1),
                        _ => 1,
                    };
                }
                b"DPart" => report.document_refs += 1,
                _ => session.walk_live(batch, value, k)?,
            }
        }
        let mut inherited = Vec::new();
        for (key, value, holder) in &plan.inherited {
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
        let mut entries = Vec::with_capacity(plan.fates.len());
        for fate in &plan.fates {
            let Fate::Copy { id, dict } = fate else {
                continue;
            };
            let subtype = dict
                .get(b"Subtype")
                .and_then(Object::as_name)
                .map(|name| Name::new(name.to_vec()))
                .unwrap_or_else(|| Name::new(""));
            *report.carried.entry(subtype).or_default() += 1;
            let copy = AnnotCopy {
                dict: dict.clone(),
                k,
                page: page_id,
            };
            let index = match id {
                Some(id) => {
                    let index = session.reserve()?;
                    session.copies.annots.entry((*id, k)).or_insert(index);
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
            dict: plan.dict.clone(),
            k,
            node,
            annots: plan.has_annots.then_some(entries),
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
