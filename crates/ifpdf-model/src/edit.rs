//! Document editing: edits go into the change layer [`Store`] and are visible to lazy reads at
//! once. The open view (catalog, version, `/Info`, the type of `/OutputIntents`, the page tree) is
//! rebuilt by the same functions as at `open`, only if the edit touches something read at open. An
//! edit is all or nothing: an error of the edit or of the rebuild rolls it back by the `Store`
//! journal.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::{
    Body, Dict, Error, ErrorKind, Name, ObjId, Object, Parsed, Put, SaveOptions, Saved, Store, Txn,
    Version,
};

use crate::document::{Document, View, info_in};
use crate::read::Ends;
use crate::sign;
use crate::tree::Tree;

mod dates;
mod handle;
mod pages;
mod split;

pub use handle::{PageEdit, free_pdfe, largest_pdfe};
pub use pages::{
    EditOptions, Edited, Removed, check_range, dict_of, distinct, kids_of, null_kids_refusal,
    number_object, page_labels_warning, page_of, rect_object,
};
pub(crate) use pages::{
    Holders, InsertPlan, Reads, Shape, argument, plan_insert, record_value, write_nodes,
};

/// The keys of a node or page dictionary that the tree reads (`tree.rs`): `/Type`, `/Kids`,
/// `/Count`, `/Parent`, the inheritable attributes (Table 30) and `/UserUnit`.
pub(crate) const TREE_KEYS: [&[u8]; 9] = [
    b"Type",
    b"Kids",
    b"Count",
    b"Parent",
    b"Resources",
    b"MediaBox",
    b"CropBox",
    b"Rotate",
    b"UserUnit",
];

/// The numbers whose edit touches the open view beyond the general rule 'any edit of an object read
/// at open' (`opened`): the catalog, the `/OutputIntents` objects, `/Kids` by reference and the
/// holders of tree entries lying inside another object — are in `opened`, and any edit of them
/// rebuilds the view.
#[derive(Debug, Default)]
pub(crate) struct Watch {
    /// The trailer `/Info` and the numbers by references from the boxes, `/Rotate`, `/UserUnit`
    /// (the tree's `derefs`): any edit, `free` and a new object under this number — even if the
    /// number is a tree entry or the reference led to a missing object (§7.3.10).
    always: BTreeSet<u32>,
    /// Nodes and pages whose dictionary is the object itself: an edit of the [`TREE_KEYS`] keys or
    /// `free`.
    records: BTreeMap<u32, ObjId>,
}

impl Watch {
    /// `chained`: the objects of the reference chains the build walked.
    pub(crate) fn new(info: Option<ObjId>, tree: &Tree, chained: &BTreeSet<ObjId>) -> Watch {
        let mut watch = Watch::default();
        watch.always.extend(info.map(|id| id.num));
        watch.always.extend(tree.derefs.keys().map(|id| id.num));
        watch.always.extend(chained.iter().map(|id| id.num));
        for record in &tree.records {
            if let Some(id) = record.id() {
                watch.records.insert(id.num, id);
            }
        }
        watch
    }
}

impl Document {
    /// The change layer: the source file and the edits.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// A new object: number `next`, generation 0 (R2).
    pub fn add(&mut self, value: Put) -> Result<ObjId, Error> {
        self.batch(|batch| batch.add(value))
    }

    /// Replace the value of an in-use object (R2).
    pub fn put(&mut self, id: ObjId, value: Put) -> Result<(), Error> {
        self.batch(|batch| batch.put(id, value))
    }

    /// Copy on write: the value is edited by `f` (R2).
    pub fn edit(
        &mut self,
        id: ObjId,
        f: impl FnOnce(&mut Put) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.batch(|batch| batch.edit(id, f))
    }

    /// Free an in-use object (R2).
    pub fn free(&mut self, id: ObjId) -> Result<(), Error> {
        self.batch(|batch| batch.free(id))
    }

    /// A trailer key of the output; `None` — remove (R2).
    pub fn set_trailer(&mut self, key: Name, value: Option<Object>) -> Result<(), Error> {
        self.batch(|batch| batch.set_trailer(key, value))
    }

    /// Several edits in one transaction (R3): one rebuild of the opening view at the end, if the
    /// edits touched it; an error of an edit or of the rebuild, or a panic in `f`, rolls back all
    /// edits, and the document stays as it was.
    ///
    /// `f` edits and reads through the handle [`Batch`]: it does not allow replacing the whole
    /// `Store` or managing the transaction.
    ///
    /// ```compile_fail,E0308
    /// fn replace(doc: &mut ifpdf_model::Document, other: ifpdf_model::Store) {
    ///     let _ = doc.batch(|batch| {
    ///         let _ = std::mem::replace(batch, other);
    ///         Ok(())
    ///     });
    /// }
    /// ```
    pub fn batch<T>(
        &mut self,
        f: impl FnOnce(&mut Batch<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.editable()?;
        let txn = self.store.begin()?;
        let open = Open {
            doc: self,
            txn: Some(txn),
        };
        let value = f(&mut Batch {
            store: &mut open.doc.store,
            ends: Ends::default(),
            holders: Holders::default(),
        })?;
        open.finish()?;
        Ok(value)
    }

    /// Several transactions as one: `f` edits the document by any number of [`Document::batch`]
    /// and [`Document::edit_pages`] calls and reads it between them; an error of `f`, or a panic
    /// in it, takes back all that was committed inside, the opening view and the version included.
    /// A call inside another one is taken back alone, and with the outer one too; a call inside a
    /// [`Document::batch`] is not possible.
    pub fn all_or_nothing<T, E: From<Error>>(
        &mut self,
        f: impl FnOnce(&mut Document) -> Result<T, E>,
    ) -> Result<T, E> {
        let held = self.store.hold()?;
        self.put_aside();
        let mut undo = Undo {
            doc: self,
            held: Some(held),
        };
        let value = f(undo.doc)?;
        if let Some(held) = undo.held.take() {
            undo.doc.store.release(held);
            // What an outer call puts back is the view of its own start.
            if let Some(aside) = undo.doc.asides.pop()
                && let Some(outer) = undo.doc.asides.last_mut()
                && outer.view.is_none()
            {
                outer.view = aside.view;
            }
        }
        Ok(value)
    }

    /// The output version is not lower than `version` (R12); the document's `version()` too.
    pub fn require_version(&mut self, version: Version) {
        self.store.require_version(version);
    }

    /// Save the document as a full save ([`Store::save`]); signature warnings (R11) are in
    /// `Saved::warnings`. Appending is the product's (`pdfe-incremental`).
    ///
    /// A document without pages is not saved — `Unsupported` before the write: Ghostscript
    /// 10.08.0 and poppler 26.09.0 do not open such a file as a document. A document opened with
    /// the gs reading ([`Document::open_gs_reading`]) is not saved either: `Unsupported`.
    ///
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
    ///
    /// let bytes = std::fs::read("input.pdf")?;
    /// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    /// let saved = doc.save(&SaveOptions::default())?;
    /// for warning in &saved.warnings {
    ///     eprintln!("Warning: {warning}");
    /// }
    /// std::fs::write("output.pdf", &*saved.bytes)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn save(&self, options: &SaveOptions) -> Result<Saved, Error> {
        // A document with the gs reading is never written, a drawing copy included.
        //
        self.writable()?;
        if self.page_count() == 0 {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "a document without pages is not written",
            ));
        }
        let mut saved = match &self.spools.0 {
            spools if options.linearized => {
                let pages = crate::linear::plan(self)?;
                self.store.save_linear(
                    options,
                    pages.as_ref().map_err(Clone::clone),
                    spools.as_deref(),
                )?
            }
            Some(spools) => self.store.save_to(options, spools.as_ref())?,
            None => self.store.save(options)?,
        };
        saved.warnings.extend(sign::warnings(self));
        Ok(saved)
    }

    /// Whether the transaction touches the opening view (R3).
    pub(crate) fn affected(&self, txn: &Txn) -> bool {
        let touched = self.store.touched(txn);
        if touched.trailer() {
            return true;
        }
        let watch = &self.watch;
        let mut numbers = touched.numbers();
        numbers.any(|number| {
            if watch.always.contains(&number) {
                return true;
            }
            if let Some(&id) = watch.records.get(&number) {
                return !same_for_tree(touched.before(number), self.store.get(id));
            }
            self.opened
                .range(ObjId::new(number, 0)..=ObjId::new(number, u16::MAX))
                .next()
                .is_some()
        })
    }
}

/// The edit handle in [`Document::batch`]: edits and reads of the change layer of this transaction.
pub struct Batch<'a> {
    store: &'a mut Store,
    /// The end memo of reference chains read through this handle ([`PageEdit`] reads): every
    /// write below empties it, since an edit may change a chain.
    ends: Ends,
    /// The holders of inherited values found in this transaction: a write of an object that judged
    /// one empties it.
    holders: Holders,
}

impl Batch<'_> {
    /// Reading: the change layer with the edits of this transaction.
    pub fn store(&self) -> &Store {
        self.store
    }

    /// What [`Shape::source`] judges by in this transaction.
    pub(crate) fn reads(&self) -> Reads<'_> {
        Reads {
            store: self.store,
            ends: &self.ends,
            holders: &self.holders,
        }
    }

    /// The object `id` is another one from now on.
    fn changed(&self, id: ObjId) {
        self.ends.clear();
        self.holders.changed(id.num);
    }

    /// The end memo of reference chains valid for the change layer as it is now.
    pub(crate) fn ends(&self) -> &Ends {
        &self.ends
    }

    /// [`Store::get`]: the value with the edits of this transaction.
    pub fn get(&self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        self.store.get(id)
    }

    /// [`Store::next_id`]: the number of the next `add` in this transaction.
    pub fn next_id(&self) -> ObjId {
        self.store.next_id()
    }

    /// Streams of `source` copied here name the external files `names`: `File::foreign_externals`
    /// of `ifpdf-cos`. It stays if the transaction is taken back: then a name is refused in vain.
    pub(crate) fn foreign_externals(&mut self, source: &Document, names: BTreeSet<Vec<u8>>) {
        let off = ifpdf_cos::ExternalFiles::Off;
        let file = source.store.file();
        let from = file.map_or(&off, ifpdf_cos::File::external_files);
        self.store.foreign_externals(from, names);
    }

    /// [`Store::live`]: the in-use objects with the edits of this transaction.
    pub fn live(&self) -> usize {
        self.store.live()
    }

    /// A new object: number `next`, generation 0 (R2).
    pub fn add(&mut self, value: Put) -> Result<ObjId, Error> {
        let id = self.store.add(value)?;
        self.changed(id);
        Ok(id)
    }

    /// Replace the value of an in-use object (R2).
    pub fn put(&mut self, id: ObjId, value: Put) -> Result<(), Error> {
        self.changed(id);
        self.store.put(id, value)
    }

    /// Copy on write: the value is edited by `f` (R2).
    pub fn edit(
        &mut self,
        id: ObjId,
        f: impl FnOnce(&mut Put) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.changed(id);
        self.store.edit(id, f)
    }

    /// Free an in-use object (R2).
    pub fn free(&mut self, id: ObjId) -> Result<(), Error> {
        self.changed(id);
        self.store.free(id)
    }

    /// A trailer key of the output; `None` — remove (R2).
    pub fn set_trailer(&mut self, key: Name, value: Option<Object>) -> Result<(), Error> {
        self.ends.clear();
        self.store.set_trailer(key, value)
    }

    /// The document information of the trailer `/Info` as [`Document::info`] reads it, with the
    /// edits of this transaction, and the object that is the dictionary: `None` in place of the
    /// object for a dictionary in the trailer itself, which cannot be written there again
    /// ([`Batch::put_info`]). `None`: no information, a value of another kind included.
    pub fn info(&self) -> Result<Option<(Option<ObjId>, Dict)>, Error> {
        info_in(self.store, &self.ends)
    }

    /// Write the document information `dict` in the object `at` ([`Batch::info`]); without one, in
    /// a new object the trailer `/Info` then refers to (ISO 32000-2 Table 15).
    pub fn put_info(&mut self, at: Option<ObjId>, dict: Dict) -> Result<(), Error> {
        let value = Put::Object(Object::Dict(dict));
        match at {
            Some(id) => self.put(id, value),
            None => {
                let id = self.add(value)?;
                self.set_trailer(Name::new("Info"), Some(Object::Ref(id)))
            }
        }
    }

    /// The output version is not lower than `version` (R12); rolled back with the transaction.
    pub fn require_version(&mut self, version: Version) {
        self.store.require_version(version);
    }
    /// [`Store::set_header`] for [`Document::set_version`]; rolled back with the transaction.
    pub(crate) fn set_header(&mut self, version: Version) {
        self.store.set_header(version);
    }
}

/// An open [`Document::batch`] transaction. One not finished by [`Open::finish`] — an error of the
/// edit or the rebuild, a panic in the closure — is rolled back in `Drop` by the `Store` journal:
/// the document stays as before, the journal is closed.
struct Open<'a> {
    doc: &'a mut Document,
    txn: Option<Txn>,
}

impl Open<'_> {
    /// Rebuild the open view if the edits touched it, and close the transaction.
    fn finish(mut self) -> Result<(), Error> {
        // Every edit may change a chain: the ends walked before are forgotten.
        // `Document::batch` and `Document::edit_pages` both end here; `f` sees only the store.
        self.doc.ends.clear();
        let view = match &self.txn {
            Some(txn) if self.doc.affected(txn) => {
                let view = View::build(
                    &self.doc.store,
                    &self.doc.limits,
                    self.doc.gs_reading(),
                    self.doc.gs_stop(),
                    &self.doc.ends,
                )?;
                // An edit creates no defect the view before it lacked.
                view.refuse_new(&self.doc.refusals)?;
                Some(view)
            }
            _ => None,
        };
        if let Some(txn) = self.txn.take() {
            self.doc.store.commit(txn);
        }
        if let Some(view) = view {
            let before = self.doc.set_view(view);
            // The view the first rebuild replaces is the one to put back.
            if let Some(aside) = self.doc.asides.last_mut()
                && aside.view.is_none()
            {
                aside.view = Some(before);
            }
        }
        Ok(())
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        if let Some(txn) = self.txn.take() {
            self.doc.store.rollback(txn);
            // The failed rebuild may have walked the rolled-back objects.
            self.doc.ends.clear();
        }
    }
}

/// An open [`Document::all_or_nothing`]: not ended by its success, it takes back in `Drop` all
/// that was committed since and puts the opening view back.
struct Undo<'a> {
    doc: &'a mut Document,
    held: Option<Txn>,
}

impl Drop for Undo<'_> {
    fn drop(&mut self) {
        if let Some(held) = self.held.take() {
            self.doc.store.undo(held);
            self.doc.ends.clear();
            if let Some(aside) = self.doc.asides.pop() {
                self.doc.put_back(aside);
            }
        }
    }
}

/// A node or page before and after the edit is the same for the tree: the same body kind and the
/// same [`TREE_KEYS`] values. A read error — 'not the same': the rebuild decides itself.
fn same_for_tree(
    before: Result<Option<Arc<Parsed>>, Error>,
    after: Result<Option<Arc<Parsed>>, Error>,
) -> bool {
    let (Ok(before), Ok(after)) = (before, after) else {
        return false;
    };
    match (before.as_deref().map(part), after.as_deref().map(part)) {
        (None, None) => true,
        (Some((a, first)), Some((b, second))) if a == b => TREE_KEYS.iter().all(|key| {
            first.and_then(|dict| dict.get(key)) == second.and_then(|dict| dict.get(key))
        }),
        _ => false,
    }
}

/// The body kind and the dictionary: a dictionary, another value, a stream.
fn part(parsed: &Parsed) -> (u8, Option<&Dict>) {
    match &parsed.body {
        Body::Object(Object::Dict(dict)) => (0, Some(dict)),
        Body::Object(_) => (1, None),
        Body::Stream(stream) => (2, Some(&stream.dict)),
    }
}

#[cfg(test)]
mod tests;
