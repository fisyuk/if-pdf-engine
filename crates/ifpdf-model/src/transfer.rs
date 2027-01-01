//! Transfer between documents: a copy of the source object graph into the target in one
//! transaction, pages, layers. The session [`Session`] — transfer of objects in the caller's
//! transaction; the steps for extensions — [`steps`].
//!
//!
//! The registry [`Transfer`] holds the source borrow and the map 'source object → copy' per 'source
//! → target' pair (R2): a shared subgraph is copied once, a repeated call copies nothing. The copy
//! goes in two passes (R3): a depth-first walk in the 'at open' order from the call roots gives
//! each new object an index, the write adds objects in ascending index, the number is `base` +
//! index. References to pages, tree nodes and the catalog of the source are not walked, references
//! to missing objects are `null` (R4). An error or a panic inside a call rolls back the target, the
//! map stays as before (R5).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::filter::Work;
use ifpdf_cos::{Error, ErrorKind, Name, ObjId, Stream, Warning};

use crate::document::Document;
use crate::edit::Batch;

mod annots;
mod elements;
mod layers;
mod page;
pub mod steps;
mod walk;

pub(crate) use annots::Widgets;
use page::PageWidget;
pub(crate) use walk::external;
use walk::{Done, Session};

#[cfg(test)]
mod tests;

/// The transfer registry from one source (R2): the map of copies and the copies of pages,
/// annotations and fields. The target is the document the registry is first called with.
#[derive(Debug)]
pub struct Transfer<'s> {
    source: &'s Document,
    /// `instance()` of the target: another document — `Argument`.
    target: Option<u64>,
    /// A source object → its copy in the target.
    map: BTreeMap<ObjId, ObjId>,
    /// Objects that are not copied (R4): pages, tree nodes, their holders and the catalog.
    pages: BTreeSet<ObjId>,
    /// The source's contribution to the target's layers (R15).
    layers: layers::Contribution,
    /// Page copies: a source tree entry → copies in order k.
    page_copies: BTreeMap<usize, Vec<ObjId>>,
    /// Annotation copies (R4): (annotation, k) → the first copy; its own map, not `map`.
    annot_copies: BTreeMap<(ObjId, usize), ObjId>,
    /// Copies of widgets and field nodes (R7): (node, k) → copy.
    field_copies: BTreeMap<(ObjId, usize), ObjId>,
    /// The R4 set: built at the first `pages`, does not depend on rollback.
    members: Option<annots::Members>,
}

/// The result of a transfer call (R20).
#[derive(Clone, Debug)]
pub struct Moved<T> {
    pub value: T,
    pub report: Report,
    pub warnings: Vec<Warning>,
}

/// The count of a transfer call (R20).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// New objects of the target.
    pub copied: usize,
    /// Source objects found in the map of earlier calls.
    pub reused: usize,
    /// References to source pages, nodes and the catalog that became `null` (R4).
    pub page_refs: usize,
    /// References to missing objects that became `null` (§7.3.10).
    pub missing_refs: usize,
    /// Flattened annotations by subtype (R9).
    pub stamped: BTreeMap<Name, usize>,
    /// Annotations not transferred, by subtype (R9).
    pub dropped: BTreeMap<Name, usize>,
    /// Pages with `/Group` whose form has no group (`Drop`, R8).
    pub groups_dropped: usize,
    /// Annotation appearances whose copy had `/Group` removed (R9).
    pub appearance_groups_dropped: usize,
    /// Annotation appearances whose copy got `/Type` and `/Subtype` added (R9).
    pub appearance_subtypes_added: usize,
    /// Pages whose `/Metadata`, `/PieceInfo`, `/LastModified` are not transferred (R10).
    pub page_data_left: usize,
    /// OCG put into the `/OCGs` of the target (R15).
    pub layers: usize,
    /// New pages.
    pub pages: usize,
    /// Copied annotations by subtype (R3).
    pub carried: BTreeMap<Name, usize>,
    /// Field widgets that the engine's page transfer did not transfer.
    ///
    pub widgets_dropped: usize,
    /// References to annotations and fields without a copy (R4).
    pub annot_refs: usize,
    /// Named destinations left as they are (R5).
    pub named_dests: usize,
    /// Removed article beads (R2).
    pub beads: usize,
    /// Removed document-level references: `/DPart`, `/SD`, `Thread` (R2, R5).
    pub document_refs: usize,
}

/// The decompression budget: for content — per transfer call, for profiles — per input. `Work`
/// charges the output of the filters in the chain; the bytes handed out have their own counter
/// `left`, because a stream without filters is not charged to `Work`. Each decompression gets no
/// more than both remainders; beyond — `Limit` from `decode`.
pub struct Budget {
    work: Work,
    left: usize,
}

impl Budget {
    /// A budget of `limit` bytes.
    pub fn new(limit: usize) -> Self {
        Budget {
            work: Work::new(limit),
            left: limit,
        }
    }

    /// Decompress `stream`; the result is the cost: what was charged to `Work` and not less than
    /// what was handed out.
    pub fn decode(
        &mut self,
        doc: &Document,
        stream: &Stream,
        mut append: impl FnMut(&[u8]),
    ) -> Result<usize, Error> {
        let cap = self.left.min(self.work.left());
        let before = self.work.left();
        let mut given = 0usize;
        doc.decode(stream, cap, &mut self.work, |chunk| {
            given = given.saturating_add(chunk.len());
            append(chunk);
        })?;
        self.left = self.left.saturating_sub(given);
        Ok(before.saturating_sub(self.work.left()).max(given))
    }

    /// The remainder: the smaller of the two counters.
    pub fn left(&self) -> usize {
        self.left.min(self.work.left())
    }

    /// Charge work outside [`Budget::decode`] to both counters; beyond the remainder — `Limit`, the
    /// budget is exhausted.
    pub fn charge(&mut self, amount: usize) -> Result<(), Error> {
        let left = self.left();
        let rest = left.checked_sub(amount);
        self.left = rest.unwrap_or(0);
        self.work = Work::new(rest.unwrap_or(0));
        rest.map(|_| ()).ok_or_else(|| {
            Error::new(
                ErrorKind::Limit,
                "transfer decompression budget exceeded (group profile headers)",
            )
        })
    }
}

/// A call error (`edit.argument`).
pub(crate) fn argument(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Argument, message)
}

pub(crate) fn unsupported(object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Unsupported,
        message: message.into(),
        object,
        offset: None,
    }
}

/// A broken object error (`pdf.malformed`).
pub fn malformed(object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Malformed,
        message: message.into(),
        object,
        offset: None,
    }
}

impl Done {
    /// The registry copies that the call's write referred to ([`Done::used`]) are in use in the
    /// target `batch`, checked in ascending order. Returned from the batch, the error rolls the
    /// transaction back.
    ///
    /// The write notes the copies of source pages and of R4 set members it refers to; a registry
    /// copy the walk reaches is checked by the walk itself ([`Session::alive`]).
    ///
    /// # Errors
    ///
    /// - The first one missing from the target: `Argument`, object and offset `None`, and the
    ///   text `registry copy was freed in the target (object N G): the transfer registry is
    ///   stale`, where `N G` is the [`Display`](std::fmt::Display) of the copy.
    /// - Read errors pass through.
    pub fn check_used(&self, batch: &Batch<'_>) -> Result<(), Error> {
        for copy in &self.used {
            if batch.get(*copy)?.is_none() {
                return Err(argument(format!(
                    "registry copy was freed in the target (object {} {}): the transfer registry is stale",
                    copy.num, copy.r#gen
                )));
            }
        }
        Ok(())
    }
}

/// A warning of a transfer call.
pub fn warning(code: &'static str, text: String) -> Warning {
    Warning {
        code,
        text,
        object: None,
        offset: None,
    }
}

impl<'s> Transfer<'s> {
    /// The transfer registry from `source`; the target is remembered at the first call.
    pub fn new(source: &'s Document) -> Transfer<'s> {
        let mut pages = BTreeSet::new();
        for record in &source.tree.records {
            pages.insert(record.holder);
        }
        pages.extend(source.store.root());
        Transfer {
            source,
            target: None,
            map: BTreeMap::new(),
            pages,
            layers: layers::Contribution::default(),
            page_copies: BTreeMap::new(),
            annot_copies: BTreeMap::new(),
            field_copies: BTreeMap::new(),
            members: None,
        }
    }

    pub fn source(&self) -> &'s Document {
        self.source
    }

    /// The copy of source object `id` in the map of earlier calls (R2).
    pub fn copy(&self, id: ObjId) -> Option<ObjId> {
        self.map.get(&id).copied()
    }

    /// The copy of a widget or field node (id, k) of earlier calls (R7); `id` is any link of the
    /// reference chain that leads to it (ISO 32000-2 §7.3.10), once a `pages` call was prepared.
    pub fn field_copy(&self, id: ObjId, k: usize) -> Option<ObjId> {
        self.field_copies.get(&(self.member_id(id), k)).copied()
    }

    /// The number by which the copies of an object of the R4 set are known: the end of its chain; a
    /// number that leads to no member stays itself.
    fn member_id(&self, id: ObjId) -> ObjId {
        self.members
            .as_ref()
            .and_then(|members| members.end(self.source, id))
            .map_or(id, |(_, end)| end)
    }

    /// The target of the call is the same as in earlier calls (R2); another document —
    /// `edit.argument`.
    pub fn check_target(&self, target: &Document) -> Result<(), Error> {
        match self.target {
            Some(instance) if instance != target.instance() => {
                Err(argument("transfer registry is bound to another document"))
            }
            _ => Ok(()),
        }
    }

    /// Copies of the source objects `ids` and their closures (R3–R5, R15); the result is the
    /// numbers of the copies in the order of `ids`. The target version is not lower than the source
    /// version (R3), in the same transaction. A root that is a page, a node, the catalog or a
    /// missing object — `edit.argument`.
    pub fn objects(
        &mut self,
        target: &mut Document,
        ids: &[ObjId],
    ) -> Result<Moved<Vec<ObjId>>, Error> {
        self.check_target(target)?;
        if ids.is_empty() {
            return Ok(Moved {
                value: Vec::new(),
                report: Report::default(),
                warnings: Vec::new(),
            });
        }
        let this = &*self;
        let (value, done) = target.batch(|batch| {
            let mut session = walk::Session::new(this, batch)?;
            for id in ids {
                if this.pages.contains(id) {
                    return Err(argument(format!(
                        "object {} {} is a page, page tree node or catalog of the source: it is transferred by pages",
                        id.num, id.r#gen
                    )));
                }
                if this.source.get(*id)?.is_none() {
                    return Err(argument(format!(
                        "source object {} {} is missing",
                        id.num, id.r#gen
                    )));
                }
            }
            session.walk(batch, ids.to_vec())?;
            let value = ids
                .iter()
                .map(|id| session.copy_of(*id))
                .collect::<Result<Vec<_>, Error>>()?;
            let done = session.finish(batch)?;
            done.check_used(batch)?;
            Ok((value, done))
        })?;
        Ok(self.absorb(target, value, done))
    }

    /// Pages `pages` (from 1) as pages of the target before page `at` (from 1; `page_count() + 1` —
    /// at the end): the dictionary (R2), annotations as annotations (R3–R5). Field widgets are not
    /// transferred, the target's `/AcroForm` is not touched — as in gs (`strict-fields-merge`):
    /// their count is `Report::widgets_dropped`. The result is the numbers of the new pages in the
    /// order of `pages`. An empty list — no transaction.
    pub fn pages(
        &mut self,
        target: &mut Document,
        pages: &[usize],
        at: usize,
    ) -> Result<Moved<Vec<ObjId>>, Error> {
        let Some(call) = self.prepare_pages(target, pages, at)? else {
            return Ok(Moved {
                value: Vec::new(),
                report: Report::default(),
                warnings: Vec::new(),
            });
        };
        let this = &*self;
        let (value, done) = target.batch(|batch| {
            let mut step = this.plan_pages(batch, call)?;
            step.place(batch)?;
            let dropped = step.widgets().len();
            let (value, mut done) = step.finish(batch)?;
            done.report.widgets_dropped = dropped;
            Ok((value, done))
        })?;
        Ok(self.absorb_pages(target, value, done))
    }

    /// Checks of a `pages` call before the transaction: page numbers, the insertion place,
    /// `/NeedsRendering`, the R4 set. An empty list — `None`.
    pub fn prepare_pages(
        &mut self,
        target: &Document,
        pages: &[usize],
        at: usize,
    ) -> Result<Option<PagesCall>, Error> {
        self.check_target(target)?;
        if pages.is_empty() {
            return Ok(None);
        }
        let count = self.source.page_count();
        if let Some(bad) = pages.iter().find(|page| **page == 0 || **page > count) {
            return Err(argument(format!(
                "page number {bad} is outside 1..={count}"
            )));
        }
        let places = target.page_count() + 1;
        if at == 0 || at > places {
            return Err(argument(format!(
                "insertion place {at} is outside 1..={places}"
            )));
        }
        if matches!(
            annots::deref(self.source, self.source.catalog().get(b"NeedsRendering")),
            Some(ifpdf_cos::Object::Bool(true))
        ) {
            return Err(unsupported(
                None,
                "/NeedsRendering true (dynamic XFA, §12.7.8): pages are built by XFA",
            ));
        }
        if self.members.is_none() {
            self.members = Some(annots::Members::build(self.source));
        }
        Ok(Some(PagesCall {
            pages: pages.to_vec(),
            insert: crate::edit::plan_insert(target, at)?,
        }))
    }

    /// Pass 1 of a `pages` call in the transaction of target `batch` (the same document as in
    /// [`Transfer::prepare_pages`]): the plan of pages and annotations and the list of widgets
    /// ([`PagesStep::widgets`]).
    pub fn plan_pages<'t>(
        &'t self,
        batch: &Batch<'_>,
        call: PagesCall,
    ) -> Result<PagesStep<'t, 's>, Error> {
        let mut session = walk::Session::new(self, batch)?;
        session.members = self.members.as_ref();
        // What the target takes and four times as much, for the rewriting drops some of it (D6).
        let bound = batch.store().limits().edit_items().saturating_mul(4);
        let (plans, widgets) = page::plan(&mut session, &call.pages, call.insert.gives(), bound)?;
        Ok(PagesStep {
            session,
            plans: Some(plans),
            widgets,
            insert: call.insert,
            pages: Vec::new(),
        })
    }

    /// [`Transfer::absorb`] of a `pages` call with warnings counted by the report (R11).
    pub fn absorb_pages(
        &mut self,
        target: &Document,
        value: Vec<ObjId>,
        done: Done,
    ) -> Moved<Vec<ObjId>> {
        let mut moved = self.absorb(target, value, done);
        page_warnings(&mut moved);
        moved
    }

    /// Merge the result of the session [`Session`] into the registry after a successful transaction
    /// of the target (R2): the map changes only after `batch`; the result is the call value, the
    /// report and warnings.
    pub fn absorb<T>(&mut self, target: &Document, value: T, done: Done) -> Moved<T> {
        self.target = Some(target.instance());
        for (record, copies) in done.pages {
            self.page_copies.entry(record).or_default().extend(copies);
        }
        for (key, copy) in done.annots {
            self.annot_copies.entry(key).or_insert(copy);
        }
        self.field_copies.extend(done.fields);
        self.map.extend(done.map);
        if let Some(layers) = done.layers {
            self.layers = layers;
        }
        Moved {
            value,
            report: done.report,
            warnings: done.warnings,
        }
    }
}

/// The `pages` warnings by the report count (R11).
fn page_warnings<T>(moved: &mut Moved<T>) {
    let report = &moved.report;
    let mut add = |code: &'static str, count: usize, text: &str| {
        if count > 0 {
            moved
                .warnings
                .push(warning(code, format!("{text}: {count}")));
        }
    };
    add(
        "transfer.annot_ref",
        report.annot_refs,
        "references to annotations and fields outside the copy (removed: null, array item or action)",
    );
    add(
        "transfer.named_dest",
        report.named_dests,
        "named destinations left as they are; they work in the target if the source /Dests or /Names /Dests were transferred",
    );
    add(
        "transfer.widget_dropped",
        report.widgets_dropped,
        "field widgets not transferred (fields are not transferred with pages)",
    );
    add(
        "transfer.beads",
        report.beads,
        "article beads (/B) removed: articles are not transferred",
    );
    add(
        "transfer.document_ref",
        report.document_refs,
        "document-level references (/DPart, /SD, Thread) removed",
    );
}

/// A `pages` call checked before the transaction ([`Transfer::prepare_pages`]).
pub struct PagesCall {
    pages: Vec<usize>,
    insert: crate::edit::InsertPlan,
}

/// A `pages` call in steps inside the caller's transaction: pass 1 ([`Transfer::plan_pages`]),
/// places ([`PagesStep::place`]), the write ([`PagesStep::finish`]). Between the passes the caller
/// transfers the widgets [`PagesStep::widgets`] with the same session ([`PagesStep::session`]):
/// before the places — the plan ([`Session::plan_form`]), after the places — the places and values.
///
pub struct PagesStep<'t, 's> {
    session: Session<'t, 's>,
    /// The pass 1 plan; `None` — the places are taken.
    plans: Option<Vec<page::PagePlan>>,
    widgets: Vec<PageWidget>,
    insert: crate::edit::InsertPlan,
    pages: Vec<ObjId>,
}

impl<'t, 's> PagesStep<'t, 's> {
    /// Field widgets of the pages of the call in the order of pages and `/Annots`: the engine's
    /// transfer does not transfer them.
    pub fn widgets(&self) -> &[PageWidget] {
        &self.widgets
    }

    /// The session of the call.
    pub fn session(&mut self) -> &mut Session<'t, 's> {
        &mut self.session
    }

    /// Places (R12): places of pages and annotations, a walk of values; the write (pass 2) is
    /// [`PagesStep::finish`]. A repeat — `edit.argument`.
    pub fn place(&mut self, batch: &Batch<'_>) -> Result<(), Error> {
        let plans = self
            .plans
            .take()
            .ok_or_else(|| argument("the call places of pages are already taken"))?;
        self.pages = page::place(&mut self.session, batch, plans, self.insert.node())?;
        Ok(())
    }

    /// The numbers of the new pages in the order of `pages` (after [`PagesStep::place`]).
    pub fn pages(&self) -> &[ObjId] {
        &self.pages
    }

    /// The write (`Session::finish`), page tree nodes, a check of the registry copies; the result
    /// is the numbers of the new pages and the session result for [`Transfer::absorb_pages`].
    pub fn finish(mut self, batch: &mut Batch<'_>) -> Result<(Vec<ObjId>, Done), Error> {
        if self.plans.is_some() {
            return Err(argument("the pages call entry before the places"));
        }
        if self.session.members.is_some_and(|m| m.structure) {
            self.session.warnings.push(warning(
                "transfer.structure",
                String::from(
                    "the source has /StructTreeRoot: the structure is not transferred, /StructParent(s) of the copies removed",
                ),
            ));
        }
        let done = self.session.finish(batch)?;
        crate::edit::write_nodes(batch, self.insert, &self.pages)?;
        done.check_used(batch)?;
        Ok((self.pages, done))
    }
}
