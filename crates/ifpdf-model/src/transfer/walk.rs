//! The graph copy of one call (R3–R5): pass 1 — the walk and indices, pass 2 — the write.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::{
    Body, Dict, Error, ErrorKind, Name, ObjId, Object, Parsed, Put, StreamData, Version, Warning,
};

use super::annots::{self, Death, Kind, Member, Members};
use super::elements::Elements;
use super::{Report, Transfer, argument, unsupported, warning};
use crate::document::Document;
use crate::edit::Batch;

/// The value of a synthetic object of the call (a form, a changed copy of an appearance, the
/// `/OCProperties` dictionary): built in the second pass, when the numbers of all copies are known.
pub type Build<'t> = Box<dyn FnOnce(&mut Rewriter<'_>) -> Result<Put, Error> + 't>;

/// Stream data in an external file (§7.3.8.2): `/F`, `/FFilter` or `/FDecodeParms` is present.
pub fn external(dict: &Dict) -> bool {
    [&b"F"[..], b"FFilter", b"FDecodeParms"]
        .into_iter()
        .any(|key| dict.contains_key(key))
}

/// A stream with data in an external file is not transferred (`Unsupported`): the copy would refer
/// to a foreign file. A shared check of stream copies, modified appearance copies and form XObject
/// content.
///
/// A stream dictionary `dict` with `/F`, `/FFilter` or `/FDecodeParms` ([`external`]; ISO 32000-2
/// §7.3.8.2) gives `Unsupported` with object `id`, offset `None`, and the text `{what} with /F,
/// /FFilter or /FDecodeParms (data in an external file, §7.3.8.2) is not transferred`. Otherwise
/// it is `Ok(())`.
pub fn refuse_external(dict: &Dict, id: ObjId, what: &str) -> Result<(), Error> {
    if external(dict) {
        return Err(unsupported(
            Some(id),
            format!(
                "{what} with /F, /FFilter or /FDecodeParms (data in an external file, §7.3.8.2) is not transferred"
            ),
        ));
    }
    Ok(())
}

/// A form XObject without its own `/Resources` (a `Do` call, the `/G` of a soft mask — any role) is
/// refused in a walk that asks for it ([`Session::set_refuse_bare_forms`]; `Unsupported` with the
/// form XObject number): by the standard it takes the page resources (ISO 32000-2 §7.8.3; decision
/// 2026-12-05) — after a transfer of a page as a form that would be the carrier page, not the
/// source page. The page transfer (`Transfer::pages`) and the object transfer — without a refusal:
/// the resources of the copy page are the same.
pub(crate) fn refuse_bare_form(dict: &Dict, id: ObjId) -> Result<(), Error> {
    if dict.get(b"Subtype").and_then(Object::as_name) == Some(&b"Form"[..])
        && !dict.contains_key(b"Resources")
    {
        return Err(unsupported(
            Some(id),
            format!(
                "form {} {} R without /Resources would take the resources of the carrier page, not of the source page, when transferred as a form (ISO 32000-2 §7.8.3) — not transferred",
                id.num, id.r#gen
            ),
        ));
    }
    Ok(())
}

/// The call objects in index order.
enum Slot<'t> {
    /// A copy of a source object.
    Source(Arc<Parsed>),
    /// A synthetic object; `None` — the place is taken, the value not set yet.
    Synth(Option<Build<'t>>),
}

/// One transfer call in the target transaction: new objects by index, the count and warnings.
/// Opened in [`crate::Document::batch`] of the target, closed by [`Session::finish`]; the result
/// goes into the registry by [`Transfer::absorb`] after the transaction.
pub struct Session<'t, 's> {
    pub(crate) tr: &'t Transfer<'s>,
    /// The number of the object with index 0: `next_id()` of the target at the start of the
    /// transaction.
    base: u32,
    new: BTreeMap<ObjId, u32>,
    slots: Vec<Slot<'t>>,
    reused: BTreeSet<ObjId>,
    pub(crate) report: Report,
    pub(crate) warnings: Vec<Warning>,
    /// New copies of OCG (source objects with `/Type /OCG`) in walk order (R15).
    pub(crate) ocgs: Vec<ObjId>,
    /// New copies of OCMD (R15: the hiding ones are in the text `transfer.oc_revived`).
    pub(crate) ocmds: Vec<ObjId>,
    /// Values in source terms that the caller rewrites after the write.
    extra: Vec<Extra<'t>>,
    /// The `pages` mode: the R4 set; `None` — `objects`.
    pub(crate) members: Option<&'t Members>,
    /// The plan of a `pages` call: what will have a copy.
    pub(crate) planned: Planned,
    /// Indirect actions that are dropped whole.
    pub(crate) dead: BTreeSet<ObjId>,
    /// Copies of a `pages` call: pages, annotations, field nodes.
    pub(crate) copies: CallCopies,
    /// A form without its own `/Resources` met in the walk is a refusal ([`refuse_bare_form`]):
    /// [`Session::set_refuse_bare_forms`].
    pub(crate) refuse_bare_forms: bool,
    /// A stream with data in an external file is copied as it is: [`Session::set_external_as_is`].
    external_as_is: bool,
    /// The strings of the file specifications of such streams, and their objects read.
    externals: BTreeSet<Vec<u8>>,
    externals_read: BTreeSet<ObjId>,
    /// The pages of structure elements, for destinations on them.
    elements: Elements<'s>,
}

/// The value of [`Session::extra`]: in source terms or built at write.
enum Extra<'t> {
    Value(Object),
    Build(ExtraBuild<'t>),
}

/// A value built on write, when the numbers of all copies are known ([`Session::extra_build`]).
pub type ExtraBuild<'t> = Box<dyn FnOnce(&mut Rewriter<'_>) -> Result<Object, Error> + 't>;

/// The `pages` call plan: page entries, (annotation, k), (field node or widget, k).
#[derive(Default)]
pub(crate) struct Planned {
    pub(crate) pages: BTreeSet<usize>,
    pub(crate) annots: BTreeSet<(ObjId, usize)>,
    pub(crate) fields: BTreeSet<(ObjId, usize)>,
}

/// The copies of the `pages` call by indices.
#[derive(Default)]
pub(crate) struct CallCopies {
    /// A source page entry → the copy indices in the order of k.
    pub(crate) pages: BTreeMap<usize, Vec<u32>>,
    /// (annotation, k) → the first copy.
    pub(crate) annots: BTreeMap<(ObjId, usize), u32>,
    /// (widget or field node, k) → copy.
    pub(crate) fields: BTreeMap<(ObjId, usize), u32>,
}

/// The result of a call for the registry ([`Transfer::absorb`]).
pub struct Done {
    pub(crate) map: BTreeMap<ObjId, ObjId>,
    pub(crate) report: Report,
    pub(crate) warnings: Vec<Warning>,
    /// The rewritten values of [`Session::extra`].
    pub(crate) extra: Vec<Object>,
    /// A new contribution of the source to the target's layers; `None` — the previous one.
    pub(crate) layers: Option<super::layers::Contribution>,
    /// Copies of pages, annotations and field nodes of a `pages` call.
    pub(crate) pages: BTreeMap<usize, Vec<ObjId>>,
    pub(crate) annots: BTreeMap<(ObjId, usize), ObjId>,
    pub(crate) fields: BTreeMap<(ObjId, usize), ObjId>,
    /// Registry copies that the call referred to: the `alive` check (R12).
    pub(crate) used: BTreeSet<ObjId>,
}

#[cfg(test)]
thread_local! {
    /// A walk panic at the object with this index (A2 'rollback').
    pub(crate) static PANIC_AT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

impl<'t, 's> Session<'t, 's> {
    /// A session of registry `tr` in the transaction of target `batch`: the numbers of new objects
    /// start at `batch.next_id()`.
    pub fn new(tr: &'t Transfer<'s>, batch: &Batch<'_>) -> Result<Session<'t, 's>, Error> {
        // A source with the gs reading is for drawing and reporting.
        tr.source().writable()?;
        Ok(Session {
            tr,
            base: batch.next_id().num,
            new: BTreeMap::new(),
            slots: Vec::new(),
            reused: BTreeSet::new(),
            report: Report::default(),
            warnings: Vec::new(),
            ocgs: Vec::new(),
            ocmds: Vec::new(),
            extra: Vec::new(),
            members: None,
            planned: Planned::default(),
            dead: BTreeSet::new(),
            copies: CallCopies::default(),
            refuse_bare_forms: false,
            external_as_is: false,
            externals: BTreeSet::new(),
            externals_read: BTreeSet::new(),
            elements: Elements::new(tr.source()),
        })
    }

    /// The session's registry.
    pub fn transfer(&self) -> &'t Transfer<'s> {
        self.tr
    }

    /// Whether a widget or field node has a copy (node, k): in the registry or in the call's plan.
    /// As in the three methods below, `id` is any link of the chain that leads to the node.
    pub fn form_exists(&self, id: ObjId, k: usize) -> bool {
        let key = (self.tr.member_id(id), k);
        self.tr.field_copies.contains_key(&key) || self.planned.fields.contains(&key)
    }

    /// Whether there is a copy (node, k) with a place: in the registry or already in the call.
    pub fn form_copy_exists(&self, id: ObjId, k: usize) -> bool {
        let key = (self.tr.member_id(id), k);
        self.tr.field_copies.contains_key(&key) || self.copies.fields.contains_key(&key)
    }

    /// The call's plan will have a copy (a widget or field node, k): before the places
    /// ([`super::PagesStep::place`]), so that the walk knows about it (R12).
    pub fn plan_form(&mut self, id: ObjId, k: usize) {
        self.planned.fields.insert((self.tr.member_id(id), k));
    }

    /// The place of a copy (a widget or field node, k) — index `index` ([`Session::reserve`]):
    /// [`Rewriter`] leads references to it, the registry remembers it after the transaction.
    pub fn place_form(&mut self, id: ObjId, k: usize, index: u32) {
        self.copies.fields.insert((self.tr.member_id(id), k), index);
    }

    /// A warning of the call.
    pub fn warn(&mut self, warning: Warning) {
        self.warnings.push(warning);
    }

    /// A walk in which a form XObject without its own `/Resources` is a refusal
    /// (`refuse_bare_form`); off by default.
    pub fn set_refuse_bare_forms(&mut self, on: bool) {
        self.refuse_bare_forms = on;
    }

    /// A walk in which a stream with data in an external file (§7.3.8.2) is copied as it is, never
    /// the data of its file: for a caller whose output names the file as the input does. Off by
    /// default: the copy is refused. The target reads no file under a name these streams give
    /// unless its setting of external files is that of the source (`File::foreign_externals` of
    /// `ifpdf-cos`).
    pub fn set_external_as_is(&mut self, on: bool) {
        self.external_as_is = on;
    }

    /// Every string that the file specification `/F` of a copied stream may give (§7.11.3), whatever
    /// of it the copy keeps; an object is read once, for many streams may share it.
    fn external_names(&mut self, dict: &Dict) -> Result<(), Error> {
        let Some(spec) = dict.get(b"F") else {
            return Ok(());
        };
        let mut stack = vec![spec.clone()];
        while let Some(value) = stack.pop() {
            match value {
                Object::Ref(id) if self.externals_read.insert(id) => {
                    if let Some(parsed) = self.tr.source().get(id)?
                        && let Body::Object(object) = &parsed.body
                    {
                        stack.push(object.clone());
                    }
                }
                Object::Str(name) => {
                    self.externals.insert(name);
                }
                Object::Dict(spec) => {
                    stack.extend(
                        [&b"F"[..], b"UF"]
                            .iter()
                            .filter_map(|key| spec.get(key))
                            .cloned(),
                    );
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The object of the R4 set that a reference in a source value leads to.
    fn member(&self, id: ObjId) -> Option<Member> {
        self.members?.referred(self.tr.source, id, &self.tr.map)
    }

    /// An object of the R4 set: `Some(whether (id, k) will have a copy)`; otherwise `None`.
    fn member_planned(&self, id: ObjId, k: usize) -> Option<bool> {
        Some(match self.member(id)? {
            (Kind::Form, end) => self.form_exists(end, k),
            (Kind::Annot, end) => {
                self.tr.annot_copies.contains_key(&(end, k))
                    || self.planned.annots.contains(&(end, k))
            }
        })
    }

    /// A reference to a source page, node or catalog that will have no page copy.
    fn page_gone(&self, id: ObjId) -> bool {
        if !self.tr.pages.contains(&id) {
            return false;
        }
        let record = self.members.and_then(|m| m.page_ids.get(&id));
        !record.is_some_and(|record| {
            self.planned.pages.contains(record)
                || self
                    .tr
                    .page_copies
                    .get(record)
                    .is_some_and(|c| !c.is_empty())
        })
    }

    /// References of a direct value for the walk: in the `pages` mode — without the dropped
    /// actions.
    fn refs(&self, object: &Object, k: usize, out: &mut Vec<ObjId>) {
        if self.members.is_none() {
            collect(object, &self.elements, out);
            return;
        }
        let member = |id: ObjId| self.member_planned(id, k);
        let gone = |id: ObjId| self.page_gone(id);
        annots::collect_live(object, &self.elements, out, &member, &gone);
    }

    /// A walk of a direct value of the copy with number k.
    pub fn walk_live(&mut self, batch: &Batch<'_>, object: &Object, k: usize) -> Result<(), Error> {
        let mut refs = Vec::new();
        self.refs(object, k, &mut refs);
        self.walk(batch, refs)
    }

    /// [`Session::walk_live`] of the entry `key` of a dictionary: a destination on a structure
    /// element is walked as the one on its page that [`Rewriter::entry`] writes.
    pub(crate) fn walk_entry(
        &mut self,
        batch: &Batch<'_>,
        (dict, key): (&Dict, &Name),
        value: &Object,
        k: usize,
    ) -> Result<(), Error> {
        let own = self.elements.entry(dict, key.as_bytes(), value);
        self.walk_live(batch, own.as_ref().unwrap_or(value), k)
    }

    /// The target number of the object with index `index`.
    pub fn id_of(&self, index: u32) -> Result<ObjId, Error> {
        self.base
            .checked_add(index)
            .filter(|number| *number < u32::MAX - 1)
            .map(|number| ObjId::new(number, 0))
            .ok_or_else(|| Error::new(ErrorKind::Limit, "new object number outside u32"))
    }

    /// The next index.
    fn next_index(&self) -> Result<u32, Error> {
        u32::try_from(self.slots.len())
            .map_err(|_| Error::new(ErrorKind::Limit, "too many new objects"))
    }

    /// Take the place of a synthetic object: the index.
    pub fn reserve(&mut self) -> Result<u32, Error> {
        let index = self.next_index()?;
        self.slots.push(Slot::Synth(None));
        Ok(index)
    }

    /// The value of a taken place.
    pub fn fill(&mut self, index: u32, build: Build<'t>) {
        if let Some(slot) = self.slots.get_mut(index as usize) {
            *slot = Slot::Synth(Some(build));
        }
    }

    /// The copy number of a source object: new in this call or from the map.
    pub(crate) fn copy_of(&self, id: ObjId) -> Result<ObjId, Error> {
        if let Some(index) = self.new.get(&id) {
            return self.id_of(*index);
        }
        self.tr
            .map
            .get(&id)
            .copied()
            .ok_or_else(|| argument(format!("object {} {} not copied", id.num, id.r#gen)))
    }

    /// A registry copy is alive in the target (R2).
    ///
    /// # Errors
    ///
    /// - A `copy` missing from the target `batch`: `Argument`, object and offset `None`, and the
    ///   text `source object copy was freed in the target (object N G): the transfer registry is
    ///   stale`, where `N G` is the [`Display`](std::fmt::Display) of `copy`.
    /// - Read errors pass through.
    pub fn alive(&self, batch: &Batch<'_>, copy: ObjId) -> Result<(), Error> {
        if batch.get(copy)?.is_none() {
            return Err(argument(format!(
                "source object copy was freed in the target (object {} {}): the transfer registry is stale",
                copy.num, copy.r#gen
            )));
        }
        Ok(())
    }

    /// A walk of the references of a direct value `object` (R3): references in value order.
    pub(crate) fn walk_value(&mut self, batch: &Batch<'_>, object: &Object) -> Result<(), Error> {
        let mut refs = Vec::new();
        self.refs(object, 1, &mut refs);
        self.walk(batch, refs)
    }

    /// A depth-first walk in the 'on opening' order from `roots` in order (R3): without recursion;
    /// an object of the map, of the call, a page and a missing one are not walked.
    pub(crate) fn walk(&mut self, batch: &Batch<'_>, roots: Vec<ObjId>) -> Result<(), Error> {
        let mut stack = roots;
        stack.reverse();
        while let Some(id) = stack.pop() {
            if self.new.contains_key(&id) || self.reused.contains(&id) {
                continue;
            }
            if let Some(copy) = self.tr.map.get(&id) {
                self.alive(batch, *copy)?;
                self.reused.insert(id);
                continue;
            }
            if self.tr.pages.contains(&id) || self.members.is_some_and(|m| m.own(id).is_some()) {
                continue;
            }
            if self.dead.contains(&id) {
                continue;
            }
            let Some(parsed) = self.tr.source.get(id)? else {
                continue;
            };
            // A link to a member leads straight to its copy.
            if annots::link(&parsed) && self.member(id).is_some() {
                continue;
            }
            let mut refs = Vec::new();
            match &parsed.body {
                Body::Object(object) => {
                    if let Object::Dict(dict) = object {
                        if self.members.is_some() {
                            let member = |id: ObjId| self.member_planned(id, 1);
                            let gone = |id: ObjId| self.page_gone(id);
                            if let Some(death) = annots::dead(dict, &self.elements, &member, &gone)
                            {
                                match death {
                                    Death::Page => self.report.page_refs += 1,
                                    Death::Annot => self.report.annot_refs += 1,
                                    Death::Document => self.report.document_refs += 1,
                                }
                                self.dead.insert(id);
                                continue;
                            }
                        }
                        match dict.get(b"Type").and_then(Object::as_name) {
                            Some(b"OCG") => self.ocgs.push(id),
                            Some(b"OCMD") => self.ocmds.push(id),
                            _ => {}
                        }
                    }
                    self.refs(object, 1, &mut refs);
                }
                Body::Stream(stream) => {
                    match self.external_as_is {
                        true => self.external_names(&stream.dict)?,
                        false => refuse_external(&stream.dict, id, "stream")?,
                    }
                    if self.refuse_bare_forms {
                        refuse_bare_form(&stream.dict, id)?;
                    }
                    collect_stream_dict(&stream.dict, &self.elements, &mut refs);
                }
            }
            #[cfg(test)]
            if PANIC_AT.with(std::cell::Cell::get) == Some(self.slots.len()) {
                panic!("test hook: panic of the walk");
            }
            let index = self.next_index()?;
            self.slots.push(Slot::Source(parsed));
            self.new.insert(id, index);
            stack.extend(refs.into_iter().rev());
        }
        Ok(())
    }

    /// A value in source terms for rewriting after the write: references are walked, the result is
    /// [`Done::extra`] under this number.
    pub fn extra(&mut self, batch: &Batch<'_>, value: Object) -> Result<usize, Error> {
        self.walk_value(batch, &value)?;
        self.extra.push(Extra::Value(value));
        Ok(self.extra.len() - 1)
    }

    /// A value that `build` builds on write (a direct copy of a dictionary): the result is
    /// [`Done::extra`] under this number. The references of the value are walked by the caller.
    pub fn extra_build(&mut self, build: ExtraBuild<'t>) -> usize {
        self.extra.push(Extra::Build(build));
        self.extra.len() - 1
    }

    /// Pass 2 (R3, R5): layers (R15), the limit of the object count before the first write, then
    /// the write in ascending index order with a number check; the target version is not lower than
    /// the source's.
    pub fn finish(mut self, batch: &mut Batch<'_>) -> Result<Done, Error> {
        let layers = super::layers::plan(&mut self, batch)?;
        let link = match layers.as_ref().and_then(super::layers::LayerPlan::slot) {
            Some(slot) => Some(self.id_of(slot)?),
            None => None,
        };
        let limits = *batch.store().limits();
        if batch.live().saturating_add(self.slots.len()) > limits.entries {
            return Err(Error::new(
                ErrorKind::Limit,
                format!(
                    "transfer: live target objects {} and new {} exceed the limit {}",
                    batch.live(),
                    self.slots.len(),
                    limits.entries
                ),
            ));
        }
        batch.require_version(known(self.tr.source.version()));
        batch.foreign_externals(self.tr.source, std::mem::take(&mut self.externals));
        // Once a registry: it copies each object once; a call taken back takes the room back.
        //
        if self.tr.target.is_none() {
            batch.add_text_room(self.tr.source);
        }
        let mut rewriter = Rewriter {
            map: &self.tr.map,
            new: &self.new,
            base: self.base,
            pages: &self.tr.pages,
            page_refs: 0,
            missing_refs: 0,
            links: Links {
                source: self.tr.source,
                members: self.members,
                page_ids: self.tr.members.as_ref().map(|m| &m.page_ids),
                reg_pages: &self.tr.page_copies,
                new_pages: &self.copies.pages,
                reg_annots: &self.tr.annot_copies,
                new_annots: &self.copies.annots,
                reg_fields: &self.tr.field_copies,
                new_fields: &self.copies.fields,
                dead: &self.dead,
                elements: &self.elements,
            },
            k: 1,
            dest_k: None,
            annot_refs: 0,
            document_refs: 0,
            named_dests: 0,
            used: BTreeSet::new(),
        };
        // Layers: the source contribution in target terms — once; the new `/OCProperties` — into
        // its place.
        let mut contribution = None;
        let mut extend = None;
        if let Some(plan) = layers {
            let lists = plan.lists(&mut rewriter)?;
            contribution = Some(plan.contribution(lists.clone()));
            match plan.slot() {
                Some(slot) => {
                    let put = plan.create(&mut rewriter, &lists)?;
                    if let Some(place) = self.slots.get_mut(slot as usize) {
                        *place = Slot::Synth(Some(Box::new(move |_: &mut Rewriter<'_>| Ok(put))));
                    }
                }
                None => extend = Some((plan, lists)),
            }
        }
        let count = self.slots.len();
        for (index, slot) in self.slots.into_iter().enumerate() {
            let put = match slot {
                Slot::Source(parsed) => rewriter.body(&parsed)?,
                Slot::Synth(Some(build)) => build(&mut rewriter)?,
                Slot::Synth(None) => {
                    return Err(unsupported(None, "transfer: object place without a value"));
                }
            };
            let expected = ObjId::new(self.base.saturating_add(index as u32), 0);
            let id = batch.add(put)?;
            if id != expected {
                return Err(unsupported(
                    Some(id),
                    format!(
                        "transfer: copy number {} is not equal to the expected {}",
                        id.num, expected.num
                    ),
                ));
            }
        }
        if let Some(id) = link {
            super::layers::link(batch, id)?;
        }
        if let Some((plan, lists)) = extend {
            plan.extend(lists, &self.tr.layers, batch)?;
        }
        let extra = self
            .extra
            .into_iter()
            .map(|value| match value {
                Extra::Value(value) => rewriter.object(&value),
                Extra::Build(build) => build(&mut rewriter),
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let mut report = self.report;
        report.copied = count;
        report.reused = self.reused.len();
        report.page_refs += rewriter.page_refs;
        report.missing_refs += rewriter.missing_refs;
        report.annot_refs += rewriter.annot_refs;
        report.document_refs += rewriter.document_refs;
        report.named_dests += rewriter.named_dests;
        let used = std::mem::take(&mut rewriter.used);
        let mut warnings = self.warnings;
        if report.page_refs > 0 {
            warnings.push(warning(
                "transfer.page_ref",
                format!(
                    "references to pages, page tree nodes or the catalog of the source outside the transfer: {}; null in their place (for a destination array /Dest or /D — the whole value)",
                    report.page_refs
                ),
            ));
        }
        let base = self.base;
        let to_id = |index: u32| ObjId::new(base.saturating_add(index), 0);
        Ok(Done {
            map: self
                .new
                .iter()
                .map(|(id, index)| (*id, to_id(*index)))
                .collect(),
            report,
            warnings,
            extra,
            layers: contribution,
            pages: self
                .copies
                .pages
                .iter()
                .map(|(record, indices)| (*record, indices.iter().map(|i| to_id(*i)).collect()))
                .collect(),
            annots: self
                .copies
                .annots
                .iter()
                .map(|(key, index)| (*key, to_id(*index)))
                .collect(),
            fields: self
                .copies
                .fields
                .iter()
                .map(|(key, index)| (*key, to_id(*index)))
                .collect(),
            used,
        })
    }
}

impl Done {
    /// The rewritten values of [`Session::extra`] by number.
    pub fn extra(&self) -> &[Object] {
        &self.extra
    }

    /// The registry copies the call referred to. [`Session::finish`] does not check that they are
    /// alive in the target; [`PagesStep::finish`](super::steps::PagesStep::finish) and
    /// [`Done::check_used`] do.
    pub fn used(&self) -> &BTreeSet<ObjId> {
        &self.used
    }
}

/// The references of a value in value order (dictionary keys — in file order).
fn collect(object: &Object, elements: &Elements<'_>, out: &mut Vec<ObjId>) {
    match object {
        Object::Ref(id) => out.push(*id),
        Object::Array(items) => items.iter().for_each(|item| collect(item, elements, out)),
        Object::Dict(dict) => dict.iter().for_each(|(key, item)| {
            let own = elements.entry(dict, key.as_bytes(), item);
            collect(own.as_ref().unwrap_or(item), elements, out);
        }),
        _ => {}
    }
}

/// The version for the target (S1): the greatest genuine one (1.0–1.7, 2.0) not above the source
/// version. A header outside the list (`%PDF-3.2` in the corpus) does not pass into the output: a
/// write with such a header is refused by a check (`pdf.header`).
fn known(version: Version) -> Version {
    match (version.major, version.minor) {
        (1, 0..=7) | (2, 0) => version,
        (0, _) => Version { major: 1, minor: 0 },
        (1, _) => Version { major: 1, minor: 7 },
        _ => Version { major: 2, minor: 0 },
    }
}

/// The references of a stream dictionary without `/Length`: the length is written by the write
/// (R3).
fn collect_stream_dict(dict: &Dict, elements: &Elements<'_>, out: &mut Vec<ObjId>) {
    for (key, item) in dict.iter() {
        if key.as_bytes() != b"Length" {
            collect(item, elements, out);
        }
    }
}

/// Replacing source references with copy numbers (R3, R4): the [`Build`] context in the second pass
/// of the session.
pub struct Rewriter<'r> {
    map: &'r BTreeMap<ObjId, ObjId>,
    new: &'r BTreeMap<ObjId, u32>,
    base: u32,
    pages: &'r BTreeSet<ObjId>,
    pub(crate) page_refs: usize,
    pub(crate) missing_refs: usize,
    links: Links<'r>,
    /// The number of the copy in whose direct values the rewrite goes: references to the objects
    /// of the set go to the copy of the same k; in indirect objects — 1.
    pub(crate) k: usize,
    /// The k rule for pages (R5): only in the direct `/Dest` and `/A` of an annotation.
    pub(crate) dest_k: Option<usize>,
    pub(crate) annot_refs: usize,
    pub(crate) document_refs: usize,
    pub(crate) named_dests: usize,
    used: BTreeSet<ObjId>,
}

/// The copies of pages, annotations and field nodes: the registry and the call.
struct Links<'r> {
    source: &'r Document,
    /// The `pages` mode: the R4 set.
    members: Option<&'r Members>,
    page_ids: Option<&'r BTreeMap<ObjId, usize>>,
    reg_pages: &'r BTreeMap<usize, Vec<ObjId>>,
    new_pages: &'r BTreeMap<usize, Vec<u32>>,
    reg_annots: &'r BTreeMap<(ObjId, usize), ObjId>,
    new_annots: &'r BTreeMap<(ObjId, usize), u32>,
    reg_fields: &'r BTreeMap<(ObjId, usize), ObjId>,
    new_fields: &'r BTreeMap<(ObjId, usize), u32>,
    dead: &'r BTreeSet<ObjId>,
    elements: &'r Elements<'r>,
}

/// Copies by (object, k): of the registry and of the call.
type Copies<'r> = (
    &'r BTreeMap<(ObjId, usize), ObjId>,
    &'r BTreeMap<(ObjId, usize), u32>,
);

impl<'r> Links<'r> {
    fn copies(&self, kind: Kind) -> Copies<'r> {
        match kind {
            Kind::Form => (self.reg_fields, self.new_fields),
            Kind::Annot => (self.reg_annots, self.new_annots),
        }
    }

    fn leads_to_member(&self, id: ObjId) -> bool {
        self.members
            .is_some_and(|members| members.end(self.source, id).is_some())
    }
}

impl Rewriter<'_> {
    fn at(&self, index: u32) -> ObjId {
        ObjId::new(self.base.saturating_add(index), 0)
    }

    /// The source page copy (R5): the k-th at `dest_k`, if present, otherwise the first.
    fn page_copy(&mut self, id: ObjId) -> Option<ObjId> {
        let record = self.links.page_ids?.get(&id)?;
        let registry = self
            .links
            .reg_pages
            .get(record)
            .map_or(&[][..], Vec::as_slice);
        let call = self
            .links
            .new_pages
            .get(record)
            .map_or(&[][..], Vec::as_slice);
        let total = registry.len() + call.len();
        if total == 0 {
            return None;
        }
        let index = self
            .dest_k
            .map(|k| k - 1)
            .filter(|index| *index < total)
            .unwrap_or(0);
        match registry.get(index) {
            Some(copy) => {
                self.used.insert(*copy);
                Some(*copy)
            }
            None => call.get(index - registry.len()).map(|i| self.at(*i)),
        }
    }

    fn has_page_copy(&self, id: &ObjId) -> bool {
        self.links
            .page_ids
            .and_then(|ids| ids.get(id))
            .is_some_and(|record| {
                self.links
                    .reg_pages
                    .get(record)
                    .is_some_and(|c| !c.is_empty())
                    || self
                        .links
                        .new_pages
                        .get(record)
                        .is_some_and(|c| !c.is_empty())
            })
    }

    /// The copy number k of the values (R4): the result is the previous one.
    pub fn set_k(&mut self, k: usize) -> usize {
        std::mem::replace(&mut self.k, k)
    }

    /// The k rule for `/Dest` and `/A` of an annotation (R5): `Some(k)` — for the time of writing
    /// the key.
    pub fn set_dest_k(&mut self, k: Option<usize>) {
        self.dest_k = k;
    }

    /// The copy of an R4 set object (object, k), `id` being any link of the chain that leads to it;
    /// none — `None`.
    pub fn member_copy(&mut self, id: ObjId, k: usize) -> Option<ObjId> {
        let (kind, end) = self.links.members?.end(self.links.source, id)?;
        let (registry, call) = self.links.copies(kind);
        if let Some(copy) = registry.get(&(end, k)) {
            self.used.insert(*copy);
            return Some(*copy);
        }
        call.get(&(end, k)).map(|index| self.at(*index))
    }

    fn member_exists(&self, id: ObjId, k: usize) -> Option<bool> {
        let members = self.links.members?;
        let (kind, end) = members.referred(self.links.source, id, self.map)?;
        let (registry, call) = self.links.copies(kind);
        Some(registry.contains_key(&(end, k)) || call.contains_key(&(end, k)))
    }

    /// A reference to an object of the R4 set: its copy, or `null` and the count.
    fn member_ref(&mut self, id: ObjId) -> Object {
        match self.member_copy(id, self.k) {
            Some(copy) => Object::Ref(copy),
            None => {
                self.annot_refs += 1;
                Object::Null
            }
        }
    }

    /// The value is dropped: a reference to a dropped indirect action or a direct action that is
    /// dropped whole (the count is here).
    fn dead_value(&mut self, value: &Object) -> bool {
        if self.links.members.is_none() {
            return false;
        }
        match value {
            Object::Ref(id) => self.links.dead.contains(id),
            Object::Dict(dict) => {
                let k = self.k;
                let death = {
                    let member = |id: ObjId| self.member_exists(id, k);
                    let gone = |id: ObjId| self.pages.contains(&id) && !self.has_page_copy(&id);
                    annots::dead(dict, self.links.elements, &member, &gone)
                };
                match death {
                    Some(Death::Page) => self.page_refs += 1,
                    Some(Death::Annot) => self.annot_refs += 1,
                    Some(Death::Document) => self.document_refs += 1,
                    None => return false,
                }
                true
            }
            _ => false,
        }
    }

    /// Writing the dictionary `dict` with key `key`: `None` — the key is dropped. A
    /// destination on a structure element is written as one on its page.
    pub fn entry(
        &mut self,
        dict: &Dict,
        key: &Name,
        value: &Object,
    ) -> Result<Option<Object>, Error> {
        let own = self.links.elements.entry(dict, key.as_bytes(), value);
        let value = own.as_ref().unwrap_or(value);
        if self.links.members.is_some() {
            if self.dead_value(value) {
                return Ok(None);
            }
            if annots::document_key(dict, key.as_bytes(), value) {
                self.document_refs += 1;
                return Ok(None);
            }
            let goto = annots::action(dict) == Some(b"GoTo");
            if (key.as_bytes() == b"Dest" || (goto && key.as_bytes() == b"D"))
                && matches!(value, Object::Name(_) | Object::Str(_))
            {
                self.named_dests += 1;
            }
            if matches!(key.as_bytes(), b"Fields" | b"T")
                && let Object::Array(items) = value
            {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    if let Object::Ref(id) = item
                        && self.member_exists(*id, self.k) == Some(false)
                    {
                        self.annot_refs += 1;
                        continue;
                    }
                    if self.dead_value(item) {
                        continue;
                    }
                    out.push(self.object(item)?);
                }
                return Ok(Some(Object::Array(out)));
            }
        }
        Ok(Some(if self.page_destination(key, value) {
            self.page_refs += 1;
            Object::Null
        } else {
            self.object(value)?
        }))
    }

    fn target(&self, id: ObjId) -> Option<ObjId> {
        if let Some(index) = self.new.get(&id) {
            return Some(ObjId::new(self.base.saturating_add(*index), 0));
        }
        self.map.get(&id).copied()
    }

    /// A value with references replaced; a reference outside the copy — `null` (R4).
    pub fn object(&mut self, object: &Object) -> Result<Object, Error> {
        Ok(match object {
            Object::Ref(id) if self.links.members.is_some_and(|m| m.own(*id).is_some()) => {
                self.member_ref(*id)
            }
            Object::Ref(id) => match self.target(*id) {
                Some(copy) => Object::Ref(copy),
                None => match self.page_copy(*id) {
                    Some(copy) => Object::Ref(copy),
                    None if self.links.dead.contains(id) => Object::Null,
                    None if self.pages.contains(id) => {
                        self.page_refs += 1;
                        Object::Null
                    }
                    None if self.links.leads_to_member(*id) => self.member_ref(*id),
                    None => {
                        self.missing_refs += 1;
                        Object::Null
                    }
                },
            },
            Object::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    if self.dead_value(item) {
                        continue;
                    }
                    out.push(self.object(item)?);
                }
                Object::Array(out)
            }
            Object::Dict(dict) => Object::Dict(self.dict(dict)?),
            other => other.clone(),
        })
    }

    /// A dictionary with references replaced; the key order is the previous. A destination array
    /// `/Dest` or `/D` with a reference to a page outside the transfer is the whole value `null`
    /// (R4, §7.3.7).
    pub(crate) fn dict(&mut self, dict: &Dict) -> Result<Dict, Error> {
        let mut pairs = Vec::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            if let Some(rewritten) = self.entry(dict, key, value)? {
                pairs.push((key.clone(), rewritten));
            }
        }
        Dict::from_pairs(pairs)
    }

    /// `/Dest` or `/D` is an array with a reference to a source page outside the transfer.
    fn page_destination(&self, key: &Name, value: &Object) -> bool {
        matches!(key.as_bytes(), b"Dest" | b"D")
            && matches!(value, Object::Array(items) if items.iter().any(|item| matches!(
                item,
                Object::Ref(id) if self.target(*id).is_none()
                    && self.pages.contains(id)
                    && !self.has_page_copy(id)
            )))
    }

    /// The copy body (R3, R4): a stream is a raw slice with `/Filter` and `/DecodeParms` as in the
    /// file; for forms and images `/StructParent` and `/StructParents` are removed.
    fn body(&mut self, parsed: &Parsed) -> Result<Put, Error> {
        Ok(match &parsed.body {
            Body::Object(object) => Put::Object(self.object(object)?),
            Body::Stream(stream) => Put::Stream {
                dict: self.copy_dict(&stream.dict)?,
                data: StreamData::Encoded(stream.data.clone()),
            },
        })
    }

    /// The dictionary of a stream copy (R4): `Rewriter::stream_dict`; for forms and images
    /// `/StructParent` and `/StructParents` are removed. Common to copies and changed copies of
    /// appearances.
    pub fn copy_dict(&mut self, dict: &Dict) -> Result<Dict, Error> {
        let mut out = self.stream_dict(dict)?;
        if matches!(
            dict.get(b"Subtype").and_then(Object::as_name),
            Some(b"Form" | b"Image")
        ) {
            out.remove(b"StructParent");
            out.remove(b"StructParents");
        }
        Ok(out)
    }

    /// A stream dictionary: `/Length` stays in place as it is — the write replaces it with a
    /// number.
    pub(crate) fn stream_dict(&mut self, dict: &Dict) -> Result<Dict, Error> {
        let mut pairs = Vec::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            let rewritten = if key.as_bytes() == b"Length" {
                Object::Int(0)
            } else if self.page_destination(key, value) {
                self.page_refs += 1;
                Object::Null
            } else {
                self.object(value)?
            };
            pairs.push((key.clone(), rewritten));
        }
        Dict::from_pairs(pairs)
    }
}
