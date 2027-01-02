//! Editing the page tree and the attributes of a leaf.
//!
//! Each method is one [`Document::batch`]: one full rebuild of the open view per call, an error
//! rolls back the whole call. Only the touched objects change: `/Kids` and `/Count` of the nodes on
//! the path, `/Parent` and the inheritable attributes of the moved pages, the keys of the edited
//! pages. Objects are not freed (decisions 2026-11-27, 2026-11-30).
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use std::sync::Mutex;

use ifpdf_cos::{
    Body, Dict, Error, ErrorKind, Name, ObjId, Object, Put, Real, Store, Version, Warning,
};

use super::Batch;
use crate::document::Document;
use crate::page::{BoxKind, Page, Rect};
use crate::read::{Ends, locked, number};
use crate::tree::{CROP, Mend, Pass, ROTATE, Raw, Record, Tree, pass, target};
use crate::value::{Step, Value};

/// The result of removing pages or an annotation: `edit.*` warnings (R6, R13).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Removed {
    pub warnings: Vec<Warning>,
}

/// The result of an edit: `edit.*` warnings (R16).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edited {
    pub warnings: Vec<Warning>,
}

/// Content edit parameters (R15).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditOptions {
    /// The edit date by §7.9.4 (`D:YYYYMMDDHHmmSSOHH'mm`) from the operation ticket.
    pub modified: Option<Vec<u8>>,
}

/// An edit call error (R16).
pub(crate) fn argument(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Argument, message)
}

pub(super) fn unsupported(object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Unsupported,
        message: message.into(),
        object,
        offset: None,
    }
}

pub(super) fn malformed(object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Malformed,
        message: message.into(),
        object,
        offset: None,
    }
}

pub(crate) fn edit_warning(code: &'static str, object: Option<ObjId>, text: String) -> Warning {
    Warning {
        code,
        text,
        object,
        offset: None,
    }
}

/// A box number or `/UserUnit` (R17): an integer in `i32` — `Int`, otherwise the shortest `Real`.
pub fn number_object(value: f64) -> Result<Object, Error> {
    if value.fract() == 0.0 && value >= f64::from(i32::MIN) && value <= f64::from(i32::MAX) {
        Ok(Object::Int(value as i64))
    } else {
        Real::new(value).map(Object::Real)
    }
}

/// A rectangle `[left bottom right top]`, normalized, its numbers by [`number_object`].
pub fn rect_object(rect: &Rect) -> Result<Object, Error> {
    let rect = normalized(rect);
    Ok(Object::Array(vec![
        number_object(rect.left)?,
        number_object(rect.bottom)?,
        number_object(rect.right)?,
        number_object(rect.top)?,
    ]))
}

fn normalized(rect: &Rect) -> Rect {
    Rect {
        left: rect.left.min(rect.right),
        bottom: rect.bottom.min(rect.top),
        right: rect.left.max(rect.right),
        top: rect.bottom.max(rect.top),
    }
}

/// A box goes beyond the MediaBox (§14.11.2.1).
fn outside(rect: &Rect, media: &Rect) -> bool {
    let rect = normalized(rect);
    rect.left < media.left
        || rect.bottom < media.bottom
        || rect.right > media.right
        || rect.top > media.top
}

const V13: Version = Version { major: 1, minor: 3 };

/// The tree shape for editing: parents, repeats, the leaves of nodes.
pub(crate) struct Shape<'t> {
    tree: &'t Tree,
    /// The first node whose `/Kids` holds the entry.
    parent: Vec<Option<usize>>,
    /// The place of an entry in the `/Kids` of the first node (the search for a place for each
    /// page was quadratic).
    place: Vec<Option<usize>>,
    /// How many times a page stands among the pages of the document.
    occurrences: Vec<u32>,
    /// Leaves with repeats under an entry (a page — 1).
    leaves: Vec<usize>,
}

impl Tree {
    /// An edit of a page or node that is a stream refuses: writing its dictionary alone would
    /// drop the data in silence.
    pub(super) fn no_stream(&self, record: usize) -> Result<(), Error> {
        if !self.mends.get(&record).is_some_and(|mend| mend.stream) {
            return Ok(());
        }
        let holder = self.records.get(record).map(|record| record.holder);
        Err(unsupported(
            holder,
            format!(
                "page tree: object {} is a stream, not a dictionary: mend the tree first \
                 (Document::drop_null_kids)",
                holder.map(number).unwrap_or_default()
            ),
        ))
    }
}

impl<'t> Shape<'t> {
    pub(crate) fn new(tree: &'t Tree) -> Shape<'t> {
        let n = tree.records.len();
        let mut parent = vec![None; n];
        let mut place = vec![None; n];
        for (node, kids) in tree.kids.iter().enumerate() {
            for (index, &kid) in kids.iter().flatten().enumerate() {
                if let Some(slot) = parent.get_mut(kid)
                    && slot.is_none()
                {
                    *slot = Some(node);
                    if let Some(at) = place.get_mut(kid) {
                        *at = Some(index);
                    }
                }
            }
        }
        let mut occurrences = vec![0u32; n];
        for page in &tree.pages {
            if let Some(slot) = occurrences.get_mut(page.record) {
                *slot = slot.saturating_add(1);
            }
        }
        // Leaves: a depth-first walk without recursion, a node closes after its children. There are
        // no cycles — open does not let them pass.
        let mut leaves = vec![0usize; n];
        let mut done = vec![false; n];
        let mut stack = vec![(0usize, false)];
        while let Some((record, closing)) = stack.pop() {
            if done.get(record).copied().unwrap_or(true) {
                continue;
            }
            match tree.kids.get(record) {
                Some(Some(kids)) if !closing => {
                    stack.push((record, true));
                    stack.extend(
                        kids.iter()
                            .filter(|kid| !done.get(**kid).copied().unwrap_or(true))
                            .map(|kid| (*kid, false)),
                    );
                }
                Some(Some(kids)) => {
                    let sum = kids
                        .iter()
                        .map(|kid| leaves.get(*kid).copied().unwrap_or(0))
                        .fold(0usize, usize::saturating_add);
                    if let Some(slot) = leaves.get_mut(record) {
                        *slot = sum;
                    }
                    if let Some(slot) = done.get_mut(record) {
                        *slot = true;
                    }
                }
                _ => {
                    if let Some(slot) = leaves.get_mut(record) {
                        *slot = 1;
                    }
                    if let Some(slot) = done.get_mut(record) {
                        *slot = true;
                    }
                }
            }
        }
        Shape {
            tree,
            parent,
            place,
            occurrences,
            leaves,
        }
    }

    /// The entry of page `number` and its object number: a page standing in the tree more than
    /// once, and a page dictionary directly in `/Kids` — `Unsupported` (R5).
    pub(crate) fn page(&self, number: usize) -> Result<(usize, ObjId), Error> {
        let entry = number
            .checked_sub(1)
            .and_then(|index| self.tree.pages.get(index))
            .ok_or_else(|| {
                argument(format!(
                    "page number {number} is outside 1..={}",
                    self.tree.pages.len()
                ))
            })?;
        let record = self
            .tree
            .records
            .get(entry.record)
            .ok_or_else(|| malformed(None, "no page entry"))?;
        let Some(id) = record.id() else {
            return Err(unsupported(
                Some(record.holder),
                format!(
                    "dictionary of page {number} is direct in /Kids: the edit is not supported"
                ),
            ));
        };
        self.tree.no_stream(entry.record)?;
        if self.occurrences.get(entry.record).copied().unwrap_or(0) > 1 {
            return Err(unsupported(
                Some(id),
                format!(
                    "page {number} stands in the tree more than once: the edit is not supported"
                ),
            ));
        }
        Ok((entry.record, id))
    }

    /// The entry, object number and own slot of page `number`, an occurrence of a page object that
    /// stands in the tree more than once with equal values: `None` for any other page, for an
    /// object whose values differ on its paths, and for an occurrence whose slot is shared
    /// ([`Slot::shared`]).
    fn equal_repeat(&self, number: usize, slots: &[Slot]) -> Option<(usize, ObjId, Slot)> {
        let index = number.checked_sub(1)?;
        let record = self.tree.pages.get(index)?.record;
        let id = self.tree.records.get(record)?.id()?;
        let slot = *slots.get(index)?;
        let repeated = self.occurrences.get(record).is_some_and(|count| *count > 1);
        (repeated && !self.tree.repeats.contains_key(&record) && !slot.shared)
            .then_some((record, id, slot))
    }

    /// The page's node.
    pub(crate) fn parent_of(&self, record: usize) -> Result<usize, Error> {
        self.parent
            .get(record)
            .copied()
            .flatten()
            .ok_or_else(|| malformed(None, "the page has no node in the tree"))
    }

    /// The place of the entry in the `/Kids` of its node ([`Shape::parent_of`]).
    fn place_of(&self, record: usize) -> Result<usize, Error> {
        self.place
            .get(record)
            .copied()
            .flatten()
            .ok_or_else(|| malformed(None, "no entry in /Kids of its node"))
    }

    /// The object number of a node: a node that is a direct dictionary (the root in the catalog or
    /// a dictionary in `/Kids`) or a stream — `Unsupported`.
    pub(crate) fn node_id(&self, node: usize) -> Result<ObjId, Error> {
        self.tree.no_stream(node)?;
        let record = self
            .tree
            .records
            .get(node)
            .ok_or_else(|| malformed(None, "no node entry"))?;
        record.id().ok_or_else(|| {
            unsupported(
                Some(record.holder),
                "page tree node is a direct dictionary: editing the tree is not supported",
            )
        })
    }

    /// A node and its ancestors up to the root.
    fn chain(&self, node: usize) -> Vec<usize> {
        let mut chain = vec![node];
        let mut current = node;
        while let Some(parent) = self.parent.get(current).copied().flatten() {
            if chain.len() > self.tree.records.len() {
                break;
            }
            chain.push(parent);
            current = parent;
        }
        #[cfg(test)]
        crate::steps::walked(chain.len());
        chain
    }

    /// The nearest entry from `node` up to the root that holds the key `key` with a value that is
    /// not passed (Table 30, §7.7.3.4): the entry a page under `node` takes, as [`Page`] does. The
    /// walk ends at a node whose answer `reads` knows, and remembers the answer for the nodes it
    /// passed; an answer at `node` itself costs one step and is not remembered, nor is that of a
    /// page.
    pub(crate) fn source(&self, node: usize, key: usize, reads: Reads<'_>) -> Option<usize> {
        let mut passed = 0usize;
        let mut at = Some(node);
        let found = loop {
            let Some(record) = at else {
                break None;
            };
            #[cfg(test)]
            crate::steps::walked(1);
            if let Some(known) = reads.holders.get(record, key) {
                break known;
            }
            if self.holds(record, key, reads) {
                break Some(record);
            }
            passed += 1;
            // A node has one parent of a lower number; a longer walk would be a loop.
            if passed > self.tree.records.len() {
                break None;
            }
            at = self.parent.get(record).copied().flatten();
        };
        if passed > 0 {
            reads
                .holders
                .learn(self, node, passed, key, found, reads.store);
        }
        found
    }

    /// Whether the chain `node` gives the attribute: [`Shape::source`] finds an entry.
    pub(crate) fn gives(&self, node: usize, key: usize, reads: Reads<'_>) -> bool {
        self.source(node, key, reads).is_some()
    }

    /// Whether the entry `record` holds the key `key` with a value that is not passed.
    pub(crate) fn holds(&self, record: usize, key: usize, reads: Reads<'_>) -> bool {
        self.raw(record, key)
            .is_some_and(|raw| pass(raw, &self.tree.derefs, reads.store, reads.ends) == Pass::Holds)
    }

    pub(crate) fn raw(&self, record: usize, key: usize) -> Option<&Raw> {
        self.tree.records.get(record)?.attrs.get(key)
    }

    fn leaves(&self, record: usize) -> usize {
        self.leaves.get(record).copied().unwrap_or(0)
    }

    pub(crate) fn kids(&self, node: usize) -> &[usize] {
        self.tree
            .kids
            .get(node)
            .and_then(Option::as_deref)
            .unwrap_or(&[])
    }

    /// Whether the entry is a node (it has `/Kids`).
    pub(crate) fn is_node(&self, record: usize) -> bool {
        matches!(self.tree.kids.get(record), Some(Some(_)))
    }
}

/// What [`Shape::source`] judges by: a reference outside the objects read at open (`/Resources`)
/// by `store`, past its chain by `ends`; `holders` are the answers found before.
#[derive(Clone, Copy)]
pub(crate) struct Reads<'r> {
    pub(crate) store: &'r Store,
    pub(crate) ends: &'r Ends,
    pub(crate) holders: &'r Holders,
}

/// The entry each walked node takes an attribute from: for one [`Shape`], in a transaction for its
/// [`Batch`]. The tree of the shape does not change; a write changes an answer only through an
/// object by which a reference was judged.
#[derive(Debug, Default)]
pub(crate) struct Holders(Mutex<Known>);

#[derive(Debug, Default)]
struct Known {
    /// By the node and the number of the attribute; `None`: no entry holds it.
    holders: BTreeMap<(usize, usize), Option<usize>>,
    /// The objects that judged them, with every link of a reference chain: as the references name
    /// them, since another generation of a number leads elsewhere.
    judges: BTreeSet<ObjId>,
}

impl Holders {
    fn get(&self, node: usize, key: usize) -> Option<Option<usize>> {
        locked(&self.0).holders.get(&(node, key)).copied()
    }

    /// Remember `found` for the `passed` entries from `node` up, pages aside.
    fn learn(
        &self,
        shape: &Shape<'_>,
        node: usize,
        passed: usize,
        key: usize,
        found: Option<usize>,
        store: &Store,
    ) {
        let mut known = locked(&self.0);
        let above = std::iter::successors(Some(node), |record| {
            shape.parent.get(*record).copied().flatten()
        });
        for record in above.take(passed) {
            #[cfg(test)]
            crate::steps::walked(1);
            if shape.is_node(record) {
                known.holders.insert((record, key), found);
                known.judged_by(shape, record, key, store);
            }
        }
        if let Some(found) = found {
            known.judged_by(shape, found, key, store);
        }
    }

    /// The object `number` is written, added or freed.
    pub(crate) fn changed(&self, number: u32) {
        let mut known = locked(&self.0);
        let generations = ObjId::new(number, 0)..=ObjId::new(number, u16::MAX);
        if known.judges.range(generations).next().is_some() {
            *known = Known::default();
        }
    }
}

impl Known {
    /// Note the objects that judge the entry of `record`: link by link, as [`Ends`] names no object
    /// between the first and the end. An object that is here has the rest of its chain here.
    fn judged_by(&mut self, shape: &Shape<'_>, record: usize, key: usize, store: &Store) {
        let Some(Raw::Value(Object::Ref(id))) = shape.raw(record, key) else {
            return;
        };
        if target(&shape.tree.derefs, *id).is_some() {
            return;
        }
        let mut at = *id;
        // A heavy object is no reference.
        while self.judges.insert(at) && !store.heavy(at) {
            let next = match store.get(at) {
                Ok(Some(parsed)) => match &parsed.body {
                    Body::Object(Object::Ref(next)) => *next,
                    _ => break,
                },
                _ => break,
            };
            at = next;
        }
    }
}

/// One occurrence of a page in the tree: the node whose `/Kids` holds it, its place there, and
/// whether that node or an ancestor on its path stands in the tree more than once, so that its
/// slot is shared by other pages.
#[derive(Clone, Copy, Debug)]
struct Slot {
    node: usize,
    index: usize,
    shared: bool,
}

/// The [`Slot`] of each page in walk order: the walk of the tree view's `/Kids` with repeats, as
/// the page list is made, so slot `i` is page `i + 1`.
fn slots(tree: &Tree) -> Vec<Slot> {
    let mut stands = vec![0u32; tree.records.len()];
    for kid in tree.kids.iter().flatten().flatten() {
        if let Some(count) = stands.get_mut(*kid) {
            *count = count.saturating_add(1);
        }
    }
    let twice = |record: usize| stands.get(record).is_some_and(|count| *count > 1);
    let mut slots = Vec::with_capacity(tree.pages.len());
    let mut stack = vec![(0usize, 0usize, false)];
    while let Some(top) = stack.last_mut() {
        let (node, index, shared) = *top;
        let kids = tree
            .kids
            .get(node)
            .and_then(Option::as_deref)
            .unwrap_or(&[]);
        let Some(&kid) = kids.get(index) else {
            stack.pop();
            continue;
        };
        top.1 += 1;
        match tree.kids.get(kid) {
            Some(Some(_)) => stack.push((kid, 0, shared || twice(kid))),
            _ => slots.push(Slot {
                node,
                index,
                shared,
            }),
        }
    }
    slots
}

/// The dictionary of object `id`, read with no chain walk.
///
/// # Errors
///
/// - An object that is not a dictionary (also an undefined one): `Malformed` with object `id`,
///   offset `None`, and the text `object N G is not a dictionary`, where `N G` is the
///   [`Display`](std::fmt::Display) of `id`.
/// - Read errors pass through.
pub fn dict_of(doc: &Document, id: ObjId) -> Result<Dict, Error> {
    let value = dict_value(doc, id)?;
    Ok(value.dict().cloned().unwrap_or_default())
}

/// The object `id`, a dictionary, without a copy of it; the errors are those of [`dict_of`].
pub(super) fn dict_value(doc: &Document, id: ObjId) -> Result<Value, Error> {
    match doc.store.get(id)? {
        Some(parsed) if matches!(parsed.body, Body::Object(Object::Dict(_))) => {
            Ok(Value::whole(parsed, id))
        }
        _ => Err(malformed(
            Some(id),
            format!("object {} is not a dictionary", number(id)),
        )),
    }
}

/// The refusal of a page tree edit that rewrites `/Kids` or `/Count` of a tree holding skipped
/// `/Kids` items (ISO 32000-2 §7.7.3.2): the view's slots do not match the raw arrays there.
///
///
/// If [`Document::null_kids`] is not empty, its first node gives `Unsupported` with that node as
/// object, offset `None`, and the text `page tree: node N G holds {count} skipped /Kids items: drop
/// them first (Document::drop_null_kids)`, where `N G` is the [`Display`](std::fmt::Display) of
/// the node. Otherwise it is `Ok(())`.
pub fn null_kids_refusal(doc: &Document) -> Result<(), Error> {
    match doc.null_kids().first() {
        Some(&(node, count)) => Err(unsupported(
            Some(node),
            format!(
                "page tree: node {} holds {count} skipped /Kids items: drop them first \
                 (Document::drop_null_kids)",
                number(node)
            ),
        )),
        None => Ok(()),
    }
}

/// The object at the end of the reference chain of `id`; a loop refuses (D4).
fn chain_end(doc: &Document, id: ObjId) -> Result<ObjId, Error> {
    match doc.follow(id)? {
        crate::document::Chain::End(end) => Ok(end),
        crate::document::Chain::Loop(at) => Err(malformed(
            Some(id),
            format!(
                "/Kids refers to a reference chain that loops at object {}",
                number(at)
            ),
        )),
    }
}

/// The `/Kids` items of the node `dict` (ISO 32000-2 §7.7.3.2): a direct array, or an array at the
/// end of a reference chain ([`Document::follow`]). A missing key gives an empty list. `id` only
/// names the node in the errors.
///
/// # Errors
///
/// - A chain that loops: `Malformed` with object the `/Kids` reference, offset `None`, and the
///   text `/Kids refers to a reference chain that loops at object N G`, where `N G` is the
///   [`Display`](std::fmt::Display) of the object where the chain loops.
/// - Anything other than an array: `Malformed` with object `id`, offset `None`, and the text
///   `/Kids of the node is not an array`.
/// - Errors of [`Document::follow`] and read errors pass through.
pub fn kids_of(doc: &Document, id: ObjId, dict: &Dict) -> Result<Vec<Object>, Error> {
    match dict.get(b"Kids") {
        Some(Object::Array(items)) => Ok(items.clone()),
        Some(Object::Ref(target)) => {
            let array = kids_behind(doc, id, *target)?;
            Ok(items_of(&array).to_vec())
        }
        None => Ok(Vec::new()),
        Some(_) => Err(malformed(Some(id), "/Kids of the node is not an array")),
    }
}

/// The `/Kids` array of the node `node` as [`kids_of`] finds it, without a copy of it; `None` for a
/// missing key.
pub(super) fn kids_value(doc: &Document, id: ObjId, node: &Value) -> Result<Option<Value>, Error> {
    let Some(kids) = node.key(b"Kids") else {
        return Ok(None);
    };
    match kids.object() {
        Some(Object::Array(_)) => Ok(Some(kids)),
        Some(Object::Ref(target)) => kids_behind(doc, id, *target).map(Some),
        _ => Err(malformed(Some(id), "/Kids of the node is not an array")),
    }
}

/// The array at the end of the chain of `target`, the `/Kids` of the node `id`.
fn kids_behind(doc: &Document, id: ObjId, target: ObjId) -> Result<Value, Error> {
    let end = chain_end(doc, target)?;
    match doc.store.get(end)? {
        Some(parsed) if matches!(parsed.body, Body::Object(Object::Array(_))) => {
            Ok(Value::whole(parsed, end))
        }
        _ => Err(malformed(Some(id), "/Kids of the node is not an array")),
    }
}

/// The items of an array; none for another value.
pub(super) fn items_of(array: &Value) -> &[Object] {
    match array.object() {
        Some(Object::Array(items)) => items,
        _ => &[],
    }
}

/// The value of a tree entry's key as it lies in the file (a reference as a reference).
pub(crate) fn record_value(
    doc: &Document,
    record: usize,
    key: &[u8],
) -> Result<Option<Object>, Error> {
    let entry = entry_value(doc, record)?;
    Ok(entry.and_then(|entry| entry.dict()?.get(key).cloned()))
}

/// The tree entry `record` as a value; `None` where no value stands.
pub(super) fn entry_value(doc: &Document, record: usize) -> Result<Option<Value>, Error> {
    let Some(record) = doc.tree.records.get(record) else {
        return Ok(None);
    };
    let parsed = doc.store.get(record.holder)?;
    let entry = parsed.map(|parsed| Value::new(parsed, record.holder, record.path.clone()));
    // A stream stands for its dictionary.
    Ok(entry.filter(|entry| entry.object().is_some() || entry.stream().is_some()))
}

/// Page `number` (from 1), as [`Document::page`].
///
/// # Errors
///
/// - A number outside the pages: `Argument`, object and offset `None`, and the text `page number
///   {number} is outside 1..={page_count}`.
/// - Errors of [`Document::page`] pass through.
pub fn page_of(doc: &Document, number: usize) -> Result<Page<'_>, Error> {
    doc.page(number).ok_or_else(|| {
        argument(format!(
            "page number {number} is outside 1..={}",
            doc.page_count()
        ))
    })?
}

/// A page number within `1..=count`.
///
/// # Errors
///
/// 0 or a number above `count`: `Argument`, object and offset `None`, and the text `page number
/// {number} is outside 1..={count}`.
pub fn check_range(number: usize, count: usize) -> Result<(), Error> {
    if number == 0 || number > count {
        return Err(argument(format!(
            "page number {number} is outside 1..={count}"
        )));
    }
    Ok(())
}

/// Page numbers in range and without repeats, checked in order: first [`check_range`], then a
/// repeat.
///
/// # Errors
///
/// - The refusal of [`check_range`].
/// - A repeat: `Argument`, object and offset `None`, and the text `page {number} is in the list
///   twice`.
pub fn distinct(numbers: &[usize], count: usize) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    for &number in numbers {
        check_range(number, count)?;
        if !seen.insert(number) {
            return Err(argument(format!("page {number} is in the list twice")));
        }
    }
    Ok(())
}

/// Editing page dictionaries in one `batch`: (page, new dictionary); one equal to the former is not
/// written.
fn put_dicts(
    doc: &mut Document,
    dicts: Vec<(ObjId, Dict)>,
    versions: &[Version],
) -> Result<(), Error> {
    doc.batch(|batch| {
        for version in versions {
            batch.require_version(*version);
        }
        for (id, dict) in dicts {
            batch.put(id, Put::Object(Object::Dict(dict)))?;
        }
        Ok(())
    })
}

/// What the page tree loses with pages that leave it, and the nodes it then has.
struct Leaving {
    /// The page objects of which no occurrence stays, each with a number it had.
    removed: BTreeMap<ObjId, usize>,
    /// The nodes that leave with all their pages.
    gone: BTreeSet<usize>,
    /// The indirect `/Kids` arrays no node names any more.
    old_kids: BTreeSet<u32>,
    /// The dictionaries to write: the nodes above the pages that leave and the page objects with
    /// another `/Parent`.
    puts: Vec<(ObjId, Dict)>,
}

/// The tree without the pages `numbers`, for [`Document::remove_pages`] and
/// [`Document::keep_pages`]: their refusals, with no object of a page that leaves read.
fn leaving(
    doc: &Document,
    shape: &Shape<'_>,
    numbers: impl IntoIterator<Item = usize>,
) -> Result<Leaving, Error> {
    null_kids_refusal(doc)?;
    // A page → its number before removal; a node → the numbers of the children that leave.
    let mut removed: BTreeMap<ObjId, usize> = BTreeMap::new();
    let mut lost: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    // A node → the pages that leave it directly.
    let mut direct: BTreeMap<usize, usize> = BTreeMap::new();
    // An occurrence of an equal repeat leaves its own slot: the page object's entry → its
    // object number and the numbers of its occurrences that leave.
    let mut slots: Option<Vec<Slot>> = None;
    let mut repeats: BTreeMap<usize, (ObjId, BTreeSet<usize>)> = BTreeMap::new();
    for number in numbers {
        let (node, index) = match shape.page(number) {
            Ok((record, id)) => {
                removed.insert(id, number);
                (shape.parent_of(record)?, shape.place_of(record)?)
            }
            Err(refusal) => {
                let slots = slots.get_or_insert_with(|| self::slots(&doc.tree));
                let Some((record, id, slot)) = shape.equal_repeat(number, slots) else {
                    return Err(refusal);
                };
                repeats
                    .entry(record)
                    .or_insert((id, BTreeSet::new()))
                    .1
                    .insert(number);
                (slot.node, slot.index)
            }
        };
        lost.entry(node).or_default().insert(index);
        *direct.entry(node).or_default() += 1;
    }
    // A node has a higher number than its parent, so from the highest down each is complete when
    // its count goes to the parent.
    let mut delta: BTreeMap<usize, usize> = BTreeMap::new();
    while let Some((node, pages)) = direct.pop_last() {
        #[cfg(test)]
        crate::steps::walked(1);
        delta.insert(node, pages);
        if let Some(parent) = shape.parent.get(node).copied().flatten()
            && parent < node
        {
            *direct.entry(parent).or_default() += pages;
        }
    }
    // Emptied nodes leave their nodes, until we reach the root.
    let mut gone: BTreeSet<usize> = BTreeSet::new();
    let mut queue: Vec<usize> = lost.keys().copied().collect();
    while let Some(node) = queue.pop() {
        if node == 0 || gone.contains(&node) {
            continue;
        }
        let kids = shape.kids(node).len();
        if lost.get(&node).map_or(0, BTreeSet::len) < kids {
            continue;
        }
        gone.insert(node);
        let parent = shape.parent_of(node)?;
        let index = shape.place_of(node)?;
        lost.entry(parent).or_default().insert(index);
        queue.push(parent);
    }
    let mut puts = Vec::new();
    // A page object of an equal repeat counts as removed once no occurrence of it stays. One
    // that stays keeps its `/Parent` while that node still holds an occurrence of it; otherwise
    // it takes the node of its first remaining occurrence in page order (Table 31: the
    // immediate parent).
    let mut stays: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (record, (id, leaving)) in &repeats {
        let count = shape.occurrences.get(*record).copied().unwrap_or(0);
        match leaving.first() {
            Some(first) if leaving.len() >= count as usize => {
                removed.insert(*id, *first);
            }
            _ => {
                stays.insert(*record, Vec::new());
            }
        }
    }
    if let Some(slots) = slots.as_deref()
        && !stays.is_empty()
    {
        for (index, (page, slot)) in doc.tree.pages.iter().zip(slots).enumerate() {
            if let Some(nodes) = stays.get_mut(&page.record)
                && !repeats
                    .get(&page.record)
                    .is_some_and(|(_, leaving)| leaving.contains(&(index + 1)))
            {
                nodes.push(slot.node);
            }
        }
    }
    for (record, nodes) in stays {
        let Some((id, _)) = repeats.get(&record) else {
            continue;
        };
        let mut dict = dict_of(doc, *id)?;
        let parent = dict.get(b"Parent").and_then(Object::as_ref_id);
        let holds = nodes
            .iter()
            .any(|node| shape.node_id(*node).ok() == parent && parent.is_some());
        if let (false, Some(first)) = (holds, nodes.first()) {
            dict.insert(Name::new("Parent"), Object::Ref(shape.node_id(*first)?));
            puts.push((*id, dict));
        }
    }
    // The former indirect `/Kids` arrays of rewritten and departed nodes stay as objects in use
    // with references to the removed pages: the R6 pass does not count them.
    //
    let mut old_kids: BTreeSet<u32> = BTreeSet::new();
    for node in &gone {
        let id = shape.node_id(*node)?;
        if let Some(Object::Ref(kids)) = dict_of(doc, id)?.get(b"Kids") {
            old_kids.insert(kids.num);
        }
    }
    for (node, removed_leaves) in &delta {
        if gone.contains(node) {
            continue;
        }
        let id = shape.node_id(*node)?;
        let mut dict = dict_of(doc, id)?;
        if let Some(indices) = lost.get(node) {
            if let Some(Object::Ref(kids)) = dict.get(b"Kids") {
                old_kids.insert(kids.num);
            }
            let items = kids_of(doc, id, &dict)?
                .into_iter()
                .enumerate()
                .filter(|(index, _)| !indices.contains(index))
                .map(|(_, item)| item)
                .collect();
            dict.insert(Name::new("Kids"), Object::Array(items));
        }
        let total = i64::try_from(shape.leaves(*node).saturating_sub(*removed_leaves))
            .map_err(|_| argument("too many pages"))?;
        dict.insert(Name::new("Count"), Object::Int(total));
        puts.push((id, dict));
    }
    Ok(Leaving {
        removed,
        gone,
        old_kids,
        puts,
    })
}

impl Document {
    /// Page boxes in one call (R7): `Some` — an array into the page dictionary, `None` — the key is
    /// removed (for CropBox with an ancestor's CropBox the effective MediaBox is written; for
    /// MediaBox — `edit.argument`). A (page, box) pair twice, a non-finite number, a MediaBox of
    /// zero area — `edit.argument`; a box outside the MediaBox or of zero area —
    /// `edit.box_outside_media`. One view rebuild per call.
    pub fn set_boxes(&mut self, edits: &[(usize, BoxKind, Option<Rect>)]) -> Result<Edited, Error> {
        let count = self.page_count();
        let mut seen = BTreeSet::new();
        let mut grouped: BTreeMap<usize, Vec<(BoxKind, Option<Rect>)>> = BTreeMap::new();
        for (page, kind, value) in edits {
            check_range(*page, count)?;
            if !seen.insert((*page, *kind)) {
                return Err(argument(format!(
                    "/{} of page {page} is in the list twice",
                    kind.key()
                )));
            }
            match value {
                Some(rect) if !rect.is_finite() => {
                    return Err(argument(format!(
                        "/{} of page {page}: the number is not finite",
                        kind.key()
                    )));
                }
                Some(rect) if *kind == BoxKind::Media && rect.is_zero_area() => {
                    return Err(argument(format!("/MediaBox of page {page} has zero area")));
                }
                None if *kind == BoxKind::Media => {
                    return Err(argument(format!(
                        "/MediaBox of page {page} is required: it cannot be removed"
                    )));
                }
                _ => {}
            }
            grouped.entry(*page).or_default().push((*kind, *value));
        }
        let holders = Holders::default();
        let reads = self.reads(&holders);
        let shape = Shape::new(&self.tree);
        let mut dicts = Vec::new();
        let mut warnings = Vec::new();
        let mut versions = Vec::new();
        for (number, list) in grouped {
            let (record, id) = shape.page(number)?;
            let page = page_of(self, number)?;
            let media = list
                .iter()
                .find_map(|(kind, value)| (*kind == BoxKind::Media).then_some(*value).flatten())
                .map_or_else(|| page.media_box(), |rect| normalized(&rect));
            let before = dict_of(self, id)?;
            let mut dict = before.clone();
            let mut version = None;
            for (kind, value) in list {
                let key = kind.key();
                match value {
                    Some(rect) => {
                        dict.insert(Name::new(key), rect_object(&rect)?);
                        if matches!(kind, BoxKind::Bleed | BoxKind::Trim | BoxKind::Art) {
                            version = Some(V13);
                        }
                        if kind != BoxKind::Media && (outside(&rect, &media) || rect.is_zero_area())
                        {
                            warnings.push(edit_warning(
                                "edit.box_outside_media",
                                Some(id),
                                format!(
                                    "/{key} of page {number} goes beyond MediaBox or has zero area: the intersection with MediaBox applies (ISO 32000-1 §14.11.2.1)"
                                ),
                            ));
                        }
                    }
                    // CropBox with an ancestor's CropBox — replaced in place (R17), otherwise the
                    // key is removed.
                    None if kind == BoxKind::Crop
                        && shape.gives(shape.parent_of(record)?, CROP, reads) =>
                    {
                        dict.insert(Name::new(key), rect_object(&media)?);
                    }
                    None => {
                        dict.remove(key.as_bytes());
                    }
                }
            }
            // The version grows only together with a dictionary edit.
            //
            if dict != before {
                versions.extend(version);
                dicts.push((id, dict));
            }
        }
        put_dicts(self, dicts, &versions)?;
        Ok(Edited { warnings })
    }

    /// One box with one value on a list of pages ([`Document::set_boxes`]).
    pub fn set_box(
        &mut self,
        pages: &[usize],
        kind: BoxKind,
        value: Option<Rect>,
    ) -> Result<Edited, Error> {
        let edits: Vec<_> = pages.iter().map(|page| (*page, kind, value)).collect();
        self.set_boxes(&edits)
    }

    /// Remove `/UserUnit` from pages (R7; `-dNoUserUnit` of gs): a page without the key — no edit;
    /// a repeated page — `edit.argument`. Setting `/UserUnit` is not the engine's.
    pub fn remove_user_units(&mut self, pages: &[usize]) -> Result<Edited, Error> {
        let count = self.page_count();
        distinct(pages, count)?;
        let shape = Shape::new(&self.tree);
        let mut dicts = Vec::new();
        for number in pages {
            let (_, id) = shape.page(*number)?;
            let mut dict = dict_of(self, id)?;
            if dict.remove(b"UserUnit").is_some() {
                dicts.push((id, dict));
            }
        }
        put_dicts(self, dicts, &[])?;
        Ok(Edited::default())
    }

    /// Delete pages (R5, R6): the page leaves the `/Kids` of its node, an emptied node leaves the
    /// `/Kids` of its own node (the root stays); objects are not freed. Delete all — `Unsupported`;
    /// a repeated number — `edit.argument`. The warnings: references to deleted pages, widgets,
    /// `/PageLabels`. A removed page is read by its dictionary alone ([`Document::page_dict`]): no
    /// box of it is read.
    ///
    /// An occurrence of a page object that stands in the tree more than once with equal values
    /// leaves its own slot of `/Kids`, and `/Count` drops along its own path. The object counts
    /// as removed only once no occurrence of it stays; one that stays keeps its `/Parent` while
    /// that node still holds an occurrence of it, otherwise takes the node of its first remaining
    /// occurrence. Still `Unsupported`: an occurrence of an object whose values differ on its
    /// paths ([`Document::split_repeated_pages`] first), and one whose node or an ancestor on its
    /// path stands in the tree more than once.
    pub fn remove_pages(&mut self, numbers: &[usize]) -> Result<Removed, Error> {
        let count = self.page_count();
        distinct(numbers, count)?;
        if numbers.is_empty() {
            return Ok(Removed::default());
        }
        if numbers.len() >= count {
            return Err(unsupported(
                None,
                "all pages cannot be removed: a document without pages is not written",
            ));
        }
        let shape = Shape::new(&self.tree);
        let Leaving {
            removed,
            gone,
            old_kids,
            puts,
        } = leaving(self, &shape, numbers.iter().copied())?;
        // Nodes that left whole — the own subgraph of the removed pages.
        let mut skip: BTreeSet<u32> = gone
            .iter()
            .filter_map(|node| shape.node_id(*node).ok().map(|id| id.num))
            .collect();
        skip.extend(old_kids);
        let mut widgets = BTreeSet::new();
        let mut kinds = crate::transfer::Widgets::default();
        for (&id, &number) in &removed {
            skip.insert(id.num);
            // The dictionary alone, not the page model: a removed page's boxes are not
            // read.
            let page = self.page_value(number).ok_or_else(|| {
                argument(format!("page number {number} is outside 1..={count}"))
            })??;
            let annots = page.dict().and_then(|page| page.get(b"Annots"));
            for annot in own_annotations(self, annots, &mut skip)? {
                if is_widget(self, annot, &mut kinds) {
                    widgets.insert(number);
                }
            }
        }
        put_dicts(self, puts, &[])?;
        let mut warnings = references(self, &removed, &skip);
        for number in widgets {
            warnings.push(edit_warning(
                "edit.page_widgets",
                None,
                format!("widgets of removed page {number} stay /AcroForm fields"),
            ));
        }
        warnings.extend(page_labels_warning(self));
        Ok(Removed { warnings })
    }

    /// Keep only the pages `pages`, in the order of the document: the page tree
    /// [`Document::remove_pages`] of the other pages leaves, without its warnings. Only the nodes
    /// above the pages kept are written, and no object of another page is read. All pages kept:
    /// nothing changes.
    ///
    /// # Errors
    ///
    /// The document unchanged:
    ///
    /// - An empty list: `Unsupported`.
    /// - A number outside the pages or a repeat: the refusals of [`distinct`].
    /// - What [`Document::remove_pages`] of the other pages refuses for their place in the tree.
    pub fn keep_pages(&mut self, pages: &[usize]) -> Result<(), Error> {
        let count = self.page_count();
        distinct(pages, count)?;
        if pages.is_empty() {
            return Err(unsupported(
                None,
                "no page is kept: a document without pages is not written",
            ));
        }
        if pages.len() == count {
            return Ok(());
        }
        let mut kept = pages.to_vec();
        kept.sort_unstable();
        let shape = Shape::new(&self.tree);
        let others = (1..=count).filter(|number| kept.binary_search(number).is_err());
        let puts = leaving(self, &shape, others)?.puts;
        put_dicts(self, puts, &[])
    }

    /// Mend the page tree, so that every reader finds in it the pages the open view found. In one
    /// transaction:
    ///
    /// - the items of [`Document::null_kids`] leave `/Kids`, the other items in order. An array by
    ///   reference is replaced by a direct one; one that several nodes share is mended under its
    ///   own number and shared still. Where an item of it gets a new object, each node gets its own
    ///   array, and a direct dictionary in it becomes one object that all these arrays name;
    ///
    /// - a `/Count` that is not the number of page leaves the view finds below its node, or is given
    ///   by a reference chain, becomes that number;
    /// - a node below the root without a `/Kids` array gets an empty one;
    /// - a `/Type` other than that of the node or page the entry is read as becomes `/Pages` or
    ///   `/Page`;
    /// - a page or node below the root that is a stream, or whose `/Type` names something else,
    ///   stays as it is, since the document can use the object as something else too (a form a page
    ///   draws, the catalog): `/Kids` gets a new object with its dictionary, mended and without the
    ///   keys of a stream (ISO 32000-2 Table 5), and the `/Parent` of its children follows;
    /// - only a dictionary other than the catalog whose `/Parent` is a node of the tree that keeps
    ///   its number (Tables 30, 31) can be nothing but a page or node with a wrong `/Type`: it gets
    ///   the right one under its number, and so does the root.
    ///
    /// What leads to a page follows it to its new object, in every object that reads: a
    /// destination, an array with the page before one of the names of ISO 32000-2 Table 149, `/P`
    /// of an annotation and of an article bead, and `/Pg`. Any other reference still names the old
    /// object: a form a page draws is still drawn, and so do `/Start` and `/End` of a document part
    /// (Table 409) and `/Pages` of a separation dictionary (Table 400).
    ///
    /// A page or node that is a direct dictionary is mended in the object that holds it. Nothing
    /// else changes. Warnings `pdf.page_tree`: one per node that loses items, and one for the rest,
    /// with the number of new objects and the first of them. A tree with nothing to mend: `Edited`
    /// with no change.
    pub fn drop_null_kids(&mut self) -> Result<Edited, Error> {
        let tree = &self.tree;
        if tree.null_kids.is_empty() && tree.mends.is_empty() {
            return Ok(Edited::default());
        }
        self.editable()?;
        let shape = Shape::new(tree);
        let skipped: BTreeMap<usize, &[usize]> = tree
            .null_kids
            .iter()
            .map(|(record, items)| (*record, items.as_slice()))
            .collect();
        let moved = moved_entries(self, &shape)?;
        let mut parents = new_parents(self, &shape, &moved)?;
        let numbers: BTreeMap<ObjId, ObjId> = moved
            .iter()
            .filter_map(|(record, new)| Some((tree.records.get(*record)?.id()?, *new)))
            .collect();
        // The nodes of the moved entries, each with the new number of the item at each such index.
        let mut items: BTreeMap<usize, BTreeMap<usize, ObjId>> = BTreeMap::new();
        for (node, kids) in tree.kids.iter().enumerate() {
            if moved.is_empty() {
                break;
            }
            let past = skipped.get(&node).copied().unwrap_or_default();
            // The entries are the items of the array without the skipped ones, in order.
            let places = (0usize..).filter(|index| past.binary_search(index).is_err());
            for (kid, place) in kids.iter().flatten().zip(places) {
                if let Some(id) = moved.get(kid) {
                    items.entry(node).or_default().insert(place, *id);
                }
            }
        }
        let records: BTreeSet<usize> = skipped
            .keys()
            .chain(tree.mends.keys())
            .chain(items.keys())
            .chain(parents.keys())
            .copied()
            .collect();
        // The arrays by reference of the nodes to mend: how many of them have each, and whether an
        // item of it moved.
        let mut arrays: BTreeMap<ObjId, (usize, bool)> = BTreeMap::new();
        for &record in skipped.keys().chain(items.keys()).collect::<BTreeSet<_>>() {
            let raw = entry_value(self, record)?.and_then(|entry| entry.key(b"Kids"));
            if let Some(Object::Ref(target)) = raw.as_ref().and_then(Value::object)
                && let Some(entry) = tree.records.get(record)
            {
                let array = kids_behind(self, entry.holder, *target)?.holder();
                let (nodes, renewed) = arrays.entry(array).or_default();
                *nodes += 1;
                *renewed |= items.contains_key(&record);
            }
        }
        // The direct dictionaries of the shared arrays that become objects, by their place.
        let mut own: BTreeMap<(ObjId, usize), (ObjId, Object)> = BTreeMap::new();
        let mut next = moved
            .values()
            .map(|id| id.num)
            .max()
            .map_or(self.store.next_id().num, |last| last.saturating_add(1));
        // The edits of each object, with the number of the new object they go to, if any, by the path
        // in it. An entry stands after its node, so the last first: the array a node takes from
        // another object is mended by then. Of two entries for one direct dictionary (nodes with one
        // array) the first the walk met counts.
        let mut edits: BTreeMap<(ObjId, Option<ObjId>), BTreeMap<Vec<Step>, Repair>> =
            BTreeMap::new();
        for &record in records.iter().rev() {
            let entry = tree
                .records
                .get(record)
                .ok_or_else(|| malformed(None, "no page tree entry"))?;
            let mend = tree.mends.get(&record).copied().unwrap_or_default();
            let mut repair = Repair {
                stream: mend.stream,
                parent: parents.remove(&record),
                ..Repair::default()
            };
            if mend.count || mend.surplus {
                let count = i64::try_from(shape.leaves(record))
                    .map_err(|_| malformed(None, "too many pages"))?;
                repair.count = Some(count);
            }
            if mend.kind {
                repair.kind = Some(if shape.is_node(record) {
                    "Pages"
                } else {
                    "Page"
                });
            }
            if mend.kids {
                repair.kids = Some(Vec::new());
            }
            let dropped = skipped.get(&record).copied().unwrap_or_default();
            let items = items.remove(&record).unwrap_or_default();
            if !dropped.is_empty() || !items.is_empty() {
                let raw = entry_value(self, record)?.and_then(|entry| entry.key(b"Kids"));
                match raw.as_ref().and_then(Value::object) {
                    Some(Object::Ref(target)) => {
                        let array = kids_behind(self, entry.holder, *target)?;
                        let (nodes, renews) =
                            arrays.get(&array.holder()).copied().unwrap_or_default();
                        let is_shared = nodes > 1;
                        if is_shared && !renews {
                            // Mended once, under its own number.
                            let repair = Repair {
                                dropped: dropped.to_vec(),
                                ..Repair::default()
                            };
                            let slot = edits.entry((array.holder(), None)).or_default();
                            slot.insert(Vec::new(), repair);
                        } else {
                            let inside = edits.get(&(array.holder(), None)).into_iter().flatten();
                            let Object::Array(mut all) = mended(&array, inside)? else {
                                return Err(malformed(Some(entry.holder), "/Kids is not an array"));
                            };
                            if is_shared {
                                for (place, item) in all.iter_mut().enumerate() {
                                    if !matches!(item, Object::Dict(_)) {
                                        continue;
                                    }
                                    let (id, _) = match own.entry((array.holder(), place)) {
                                        Entry::Occupied(known) => {
                                            let known = known.into_mut();
                                            known.1 = item.clone();
                                            known
                                        }
                                        Entry::Vacant(slot) => {
                                            let id = ObjId::new(next, 0);
                                            next = next.saturating_add(1);
                                            slot.insert((id, item.clone()))
                                        }
                                    };
                                    *item = Object::Ref(*id);
                                }
                            }
                            repair.kids = Some(renewed(all, &items, dropped));
                        }
                    }
                    _ => {
                        repair.items = items;
                        repair.dropped = dropped.to_vec();
                    }
                }
            }
            let slot = edits
                .entry((entry.holder, new_holder(entry, &numbers)))
                .or_default();
            if let Some(later) = slot.insert(entry.path.clone(), repair)
                && let Some(repair) = slot.get_mut(&entry.path)
            {
                // The one `/Parent` of the dictionary names the node of either entry.
                repair.parent = repair.parent.or(later.parent);
            }
        }
        let mut news: BTreeMap<ObjId, Object> = BTreeMap::new();
        let mut puts = Vec::with_capacity(edits.len());
        for (&(id, new), repairs) in &edits {
            let parsed = self
                .store
                .get(id)?
                .ok_or_else(|| malformed(Some(id), "page tree object is missing"))?;
            let object = mended(&Value::whole(parsed, id), repairs)?;
            match new {
                Some(new) => {
                    news.insert(new, object);
                }
                None => puts.push((id, object)),
            }
        }
        news.extend(own.into_values());
        let warnings = mend_warnings(tree, &shape, &numbers);
        let pages: BTreeMap<ObjId, ObjId> = moved
            .iter()
            .filter(|(record, _)| !shape.is_node(**record))
            .filter_map(|(record, new)| Some((tree.records.get(*record)?.id()?, *new)))
            .collect();
        let mut others = Vec::new();
        if !pages.is_empty() {
            for object in news.values_mut().chain(puts.iter_mut().map(|(_, new)| new)) {
                if let Some(new) = led(object, &pages) {
                    *object = new;
                }
            }
            let mended: BTreeSet<u32> = puts.iter().map(|(id, _)| id.num).collect();
            for (num, id) in in_use(&self.store) {
                if mended.contains(&num) {
                    continue;
                }
                let Ok(Some(parsed)) = self.store.get(id) else {
                    continue;
                };
                let new = match &parsed.body {
                    Body::Object(object) => led(object, &pages),
                    Body::Stream(stream) => led_dict(&stream.dict, &pages).map(Object::Dict),
                };
                others.extend(new.map(|new| (id, new)));
            }
        }
        self.batch(|batch| {
            for (id, object) in news {
                if batch.add(Put::Object(object))? != id {
                    return Err(malformed(Some(id), "a new page object has another number"));
                }
            }
            for (id, object) in puts {
                batch.put(id, Put::Object(object))?;
            }
            for (id, new) in others {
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
        })?;
        Ok(Edited { warnings })
    }
}

/// The kinds of an explicit destination (ISO 32000-2 Table 149).
const FITS: [&[u8]; 8] = [
    b"XYZ", b"Fit", b"FitH", b"FitV", b"FitR", b"FitB", b"FitBH", b"FitBV",
];

/// `object` with what leads to the pages `pages` at their new objects; `None`: nothing in it does.
/// As deep as the direct objects of the parsed file.
fn led(object: &Object, pages: &BTreeMap<ObjId, ObjId>) -> Option<Object> {
    match object {
        Object::Array(items) => {
            let mut out: Option<Vec<Object>> = None;
            if let [Object::Ref(page), Object::Name(kind), ..] = items.as_slice()
                && FITS.contains(&kind.as_bytes())
                && let Some(new) = pages.get(page)
                && let Some(first) = out.get_or_insert_with(|| items.clone()).first_mut()
            {
                *first = Object::Ref(*new);
            }
            for (index, item) in items.iter().enumerate() {
                if let Some(new) = led(item, pages)
                    && let Some(slot) = out.get_or_insert_with(|| items.clone()).get_mut(index)
                {
                    *slot = new;
                }
            }
            out.map(Object::Array)
        }
        Object::Dict(dict) => led_dict(dict, pages).map(Object::Dict),
        _ => None,
    }
}

/// [`led`] of a dictionary.
fn led_dict(dict: &Dict, pages: &BTreeMap<ObjId, ObjId>) -> Option<Dict> {
    let has = |keys: &[&[u8]]| keys.iter().all(|key| dict.contains_key(key));
    // An annotation, or an article bead (Table 163).
    let on_page = has(&[b"Rect", b"Subtype"]) || has(&[b"R", b"N", b"V"]);
    let mut out: Option<Dict> = None;
    for (key, value) in dict.iter() {
        let new = match (key.as_bytes(), value) {
            (b"Pg", Object::Ref(page)) => pages.get(page).copied().map(Object::Ref),
            (b"P", Object::Ref(page)) if on_page => pages.get(page).copied().map(Object::Ref),
            _ => led(value, pages),
        };
        if let Some(new) = new {
            out.get_or_insert_with(|| dict.clone())
                .insert(key.clone(), new);
        }
    }
    out
}

/// The objects in use, by number.
fn in_use(store: &Store) -> BTreeMap<u32, ObjId> {
    let mut ids: BTreeMap<u32, ObjId> = BTreeMap::new();
    if let Some(file) = store.file() {
        for (&num, entry) in &file.index().entries {
            match entry {
                ifpdf_cos::Entry::Direct { r#gen, .. } => {
                    ids.insert(num, ObjId::new(num, *r#gen));
                }
                ifpdf_cos::Entry::Packed { .. } => {
                    ids.insert(num, ObjId::new(num, 0));
                }
                _ => {}
            }
        }
    }
    for id in store.changed() {
        ids.insert(id.num, id);
    }
    ids
}

/// The entries [`Document::drop_null_kids`] writes as new objects, each with the number it gets,
/// ascending: below the root, those of an object of their own that is a stream or whose `/Type`
/// names something else. A dictionary keeps its number where its `/Parent` is a node of the tree
/// that keeps its own, unless it is the catalog: it can be nothing else then.
fn moved_entries(doc: &Document, shape: &Shape<'_>) -> Result<BTreeMap<usize, ObjId>, Error> {
    let tree = shape.tree;
    let id_of = |record: usize| tree.records.get(record).and_then(|record| record.id());
    let mut moved = BTreeSet::new();
    // The entries that keep their number if the object they name in `/Parent` does.
    let mut waiting: BTreeMap<ObjId, Vec<usize>> = BTreeMap::new();
    for (&record, mend) in &tree.mends {
        let Some(id) = id_of(record) else {
            continue;
        };
        // The root is the entry 0.
        if record == 0 || !(mend.kind || mend.stream) {
            continue;
        }
        moved.insert(record);
        if !mend.stream
            && id != doc.catalog.holder()
            && let Some(parent) = parent_named(doc, record)?
        {
            waiting.entry(parent).or_default().push(record);
        }
    }
    if moved.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut kept: Vec<ObjId> = (0..tree.records.len())
        .filter(|record| shape.is_node(*record) && !moved.contains(record))
        .filter_map(id_of)
        .collect();
    while let Some(node) = kept.pop() {
        for record in waiting.remove(&node).into_iter().flatten() {
            moved.remove(&record);
            if shape.is_node(record) {
                kept.extend(id_of(record));
            }
        }
    }
    let next = doc.store.next_id();
    moved
        .into_iter()
        .enumerate()
        .map(|(index, record)| {
            let num = u32::try_from(index)
                .ok()
                .and_then(|index| next.num.checked_add(index))
                .ok_or_else(|| malformed(None, "too many objects"))?;
            Ok((record, ObjId::new(num, next.r#gen)))
        })
        .collect()
}

/// The new object the mended `entry` goes to, by the new numbers of the moved objects: the entry
/// itself and what stands in its own `/Kids`. `None`: its holder is mended under its number, also
/// where the root lies in a catalog that is a moved entry too.
fn new_holder(entry: &Record, numbers: &BTreeMap<ObjId, ObjId>) -> Option<ObjId> {
    let own = match entry.path.first() {
        None => true,
        Some(Step::Key(key)) => key.name().as_bytes() == b"Kids",
        Some(Step::Index(_)) => false,
    };
    numbers.get(&entry.holder).copied().filter(|_| own)
}

/// The `/Parent` [`Document::drop_null_kids`] writes, by entry number: in a moved entry its node,
/// in any other child of a moved node the new number of that node where it names the old one
/// (ISO 32000-2 Tables 30, 31).
fn new_parents(
    doc: &Document,
    shape: &Shape<'_>,
    moved: &BTreeMap<usize, ObjId>,
) -> Result<BTreeMap<usize, ObjId>, Error> {
    let id_of = |record: usize| {
        let record = shape.tree.records.get(record);
        record.and_then(|record| record.id())
    };
    let mut parents = BTreeMap::new();
    // What each child names, read once however often it stands in the tree.
    let mut named: BTreeMap<usize, Option<ObjId>> = BTreeMap::new();
    for (&node, &new) in moved {
        for &kid in shape.kids(node) {
            let parent = match named.get(&kid) {
                Some(parent) => *parent,
                None => {
                    let parent = parent_named(doc, kid)?;
                    named.insert(kid, parent);
                    parent
                }
            };
            if parent.is_some() && parent == id_of(node) {
                parents.insert(kid, new);
            }
        }
    }
    for &record in moved.keys() {
        let node = shape.parent_of(record)?;
        if let Some(id) = moved.get(&node).copied().or_else(|| id_of(node)) {
            parents.insert(record, id);
        }
    }
    Ok(parents)
}

/// The object the `/Parent` of the entry `record` names. The object that holds a direct entry is
/// the one pinned at open, not parsed anew for each of its entries.
fn parent_named(doc: &Document, record: usize) -> Result<Option<ObjId>, Error> {
    let Some(entry) = doc.tree.records.get(record) else {
        return Ok(None);
    };
    let value = match &entry.pinned {
        Some(pinned) if !entry.path.is_empty() => Some(Value::new(
            pinned.0.clone(),
            entry.holder,
            entry.path.clone(),
        )),
        _ => entry_value(doc, record)?,
    };
    let parent = value.as_ref().and_then(Value::dict);
    Ok(parent.and_then(|dict| dict.get(b"Parent")?.as_ref_id()))
}

/// The warnings of [`Document::drop_null_kids`].
fn mend_warnings(tree: &Tree, shape: &Shape<'_>, numbers: &BTreeMap<ObjId, ObjId>) -> Vec<Warning> {
    let holder = |record: usize| tree.records.get(record).map(|record| record.holder);
    let mut warnings: Vec<Warning> = tree
        .null_kids
        .iter()
        .map(|(record, items)| {
            let id = holder(*record);
            edit_warning(
                "pdf.page_tree",
                id,
                format!(
                    "page tree: node {}: {} skipped /Kids items dropped, /Count {}",
                    id.map(number).unwrap_or_default(),
                    items.len(),
                    shape.leaves(*record)
                ),
            )
        })
        .collect();
    let count = |has: fn(&Mend) -> bool| tree.mends.values().filter(|mend| has(mend)).count();
    let parts: Vec<String> = [
        ("/Count", count(|mend| mend.count)),
        ("/Kids", count(|mend| mend.kids)),
        ("/Type", count(|mend| mend.kind)),
        (
            "a stream in place of a dictionary",
            count(|mend| mend.stream),
        ),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(what, count)| format!("{what} ({count})"))
    .collect();
    let mut told = tree.mends.iter().filter(|(_, mend)| mend.told());
    let first = told
        .next()
        .and_then(|(record, _)| tree.records.get(*record));
    if let Some(entry) = first {
        // The object the mend wrote, not the one it left as it is.
        let id = new_holder(entry, numbers).unwrap_or(entry.holder);
        let mut text = format!(
            "page tree mended: {}, the first in object {}",
            parts.join(", "),
            number(id)
        );
        if let Some((old, new)) = numbers.iter().min_by_key(|(_, new)| **new) {
            text.push_str(&format!(
                "; pages and nodes that became new objects: {}, the first object {} in place of \
                 object {}, which stays as it is",
                numbers.len(),
                number(*new),
                number(*old)
            ));
        }
        warnings.push(edit_warning("pdf.page_tree", Some(id), text));
    }
    warnings
}

/// What [`Document::drop_null_kids`] writes into one tree dictionary.
#[derive(Default)]
struct Repair {
    /// The whole new `/Kids`.
    kids: Option<Vec<Object>>,
    /// The items of the direct `/Kids` array that refer to a new object, by index.
    items: BTreeMap<usize, ObjId>,
    /// The indices that leave the direct `/Kids` array, ascending.
    dropped: Vec<usize>,
    count: Option<i64>,
    kind: Option<&'static str>,
    parent: Option<ObjId>,
    /// The dictionary is that of a stream: the keys of the stream leave it.
    stream: bool,
}

/// The keys every stream dictionary may have (ISO 32000-2 Table 5).
const STREAM_KEYS: [&[u8]; 7] = [
    b"Length",
    b"Filter",
    b"DecodeParms",
    b"F",
    b"FFilter",
    b"FDecodeParms",
    b"DL",
];

/// The items with the references `new` at their indices and without those at `dropped`, ascending.
fn renewed(items: Vec<Object>, new: &BTreeMap<usize, ObjId>, dropped: &[usize]) -> Vec<Object> {
    items
        .into_iter()
        .enumerate()
        .filter(|(index, _)| dropped.binary_search(index).is_err())
        .map(|(index, item)| new.get(&index).map_or(item, |id| Object::Ref(*id)))
        .collect()
}

/// The whole object `value` with the repairs of the tree dictionaries in it.
fn mended<'r>(
    value: &Value,
    repairs: impl IntoIterator<Item = (&'r Vec<Step>, &'r Repair)>,
) -> Result<Object, Error> {
    let object = match value.object() {
        Some(object) => object.clone(),
        None => Object::Dict(value.dict().cloned().unwrap_or_default()),
    };
    let repairs: Vec<(&[Step], &Repair)> = repairs
        .into_iter()
        .map(|(path, repair)| (path.as_slice(), repair))
        .collect();
    mend(object, &repairs)
}

/// `object` with `repairs`, ordered by path, each path from `object` on. The parts inside first: the
/// indices of `/Kids` count in the array as read. As deep as the direct objects of the parsed file.
fn mend(mut object: Object, repairs: &[(&[Step], &Repair)]) -> Result<Object, Error> {
    let lost = || malformed(None, "no page tree entry at its place");
    let (own, mut rest) = match repairs.split_first() {
        Some((([], own), rest)) => (Some(*own), rest),
        _ => (None, repairs),
    };
    while let Some((step, _)) = rest.first().and_then(|(path, _)| path.split_first()) {
        let len = rest
            .iter()
            .take_while(|(path, _)| path.first() == Some(step))
            .count();
        let (these, others) = rest.split_at(len);
        let below: Vec<(&[Step], &Repair)> = these
            .iter()
            .map(|(path, repair)| (path.get(1..).unwrap_or_default(), *repair))
            .collect();
        match (step, &mut object) {
            (Step::Key(key), Object::Dict(dict)) => {
                let value = dict.remove(key.name().as_bytes()).ok_or_else(lost)?;
                dict.insert(key.name().clone(), mend(value, &below)?);
            }
            (Step::Index(index), Object::Array(items)) => {
                let slot = items.get_mut(*index).ok_or_else(lost)?;
                *slot = mend(std::mem::replace(slot, Object::Null), &below)?;
            }
            _ => return Err(lost()),
        }
        rest = others;
    }
    let Some(own) = own else {
        return Ok(object);
    };
    // A `/Kids` array that several nodes share.
    if let Object::Array(items) = object {
        return Ok(Object::Array(renewed(items, &own.items, &own.dropped)));
    }
    let Object::Dict(dict) = &mut object else {
        return Err(lost());
    };
    if own.stream {
        for key in STREAM_KEYS {
            dict.remove(key);
        }
    }
    if let Some(kids) = &own.kids {
        dict.insert(Name::new("Kids"), Object::Array(kids.clone()));
    } else if !(own.dropped.is_empty() && own.items.is_empty())
        && let Some(Object::Array(items)) = dict.remove(b"Kids")
    {
        let items = renewed(items, &own.items, &own.dropped);
        dict.insert(Name::new("Kids"), Object::Array(items));
    }
    if let Some(count) = own.count {
        dict.insert(Name::new("Count"), Object::Int(count));
    }
    if let Some(kind) = own.kind {
        dict.insert(Name::new("Type"), Object::Name(Name::new(kind)));
    }
    if let Some(parent) = own.parent {
        dict.insert(Name::new("Parent"), Object::Ref(parent));
    }
    Ok(object)
}

/// The insertion place plan: the node, the position in its `/Kids`, the chain of nodes with the
/// number of leaves, whether the chain gives `/CropBox` and `/Rotate`. Read before the
/// transaction.
pub(crate) struct InsertPlan {
    node: ObjId,
    position: usize,
    nodes: Vec<(ObjId, Dict, usize)>,
    kids: Vec<Object>,
    crop: bool,
    rotate: bool,
}

impl InsertPlan {
    /// The keys that a page written as a stream has as a stream.
    pub(crate) const STREAM_KEYS: [&[u8]; 7] = STREAM_KEYS;

    /// The node whose `/Kids` the new pages go into.
    pub(crate) fn node(&self) -> ObjId {
        self.node
    }

    /// Whether the node's chain gives `/CropBox` and `/Rotate`.
    pub(crate) fn gives(&self) -> (bool, bool) {
        (self.crop, self.rotate)
    }
}

/// The insertion place plan before the page `at` (`at` in `1..=page_count()+1` is checked by the
/// caller): step 1 of [`Document::insert_with`].
pub(crate) fn plan_insert(doc: &Document, at: usize) -> Result<InsertPlan, Error> {
    null_kids_refusal(doc)?;
    let count = doc.page_count();
    let shape = Shape::new(&doc.tree);
    let (node, position) = if count == 0 {
        (0, shape.kids(0).len())
    } else {
        let anchor = at.min(count);
        let (record, _) = shape.page(anchor)?;
        let node = shape.parent_of(record)?;
        let index = shape.place_of(record)?;
        (node, if at > count { index + 1 } else { index })
    };
    let holders = Holders::default();
    let reads = doc.reads(&holders);
    let chain = shape.chain(node);
    let mut nodes = Vec::with_capacity(chain.len());
    for record in &chain {
        let id = shape.node_id(*record)?;
        nodes.push((id, dict_of(doc, id)?, shape.leaves(*record)));
    }
    let node_id = shape.node_id(node)?;
    let kids = match nodes.first() {
        Some((id, dict, _)) => kids_of(doc, *id, dict)?,
        None => Vec::new(),
    };
    Ok(InsertPlan {
        node: node_id,
        position,
        nodes,
        kids,
        crop: shape.gives(node, CROP, reads),
        rotate: shape.gives(node, ROTATE, reads),
    })
}

/// The node write (step 2 of [`Document::insert_with`]): `/Kids` with the new pages `ids` in place, `/Count`
/// along the chain.
pub(crate) fn write_nodes(
    batch: &mut Batch<'_>,
    plan: InsertPlan,
    ids: &[ObjId],
) -> Result<(), Error> {
    let added = ids.len();
    for (index, (id, mut dict, leaves)) in plan.nodes.into_iter().enumerate() {
        if index == 0 {
            let mut items = plan.kids.clone();
            let at = plan.position.min(items.len());
            items.splice(at..at, ids.iter().map(|id| Object::Ref(*id)));
            dict.insert(Name::new("Kids"), Object::Array(items));
        }
        let total =
            i64::try_from(leaves.saturating_add(added)).map_err(|_| argument("too many pages"))?;
        dict.insert(Name::new("Count"), Object::Int(total));
        batch.put(id, Put::Object(Object::Dict(dict)))?;
    }
    Ok(())
}

/// The page's annotations by the `/Annots` references; the numbers of the array and the annotations
/// go to `skip`.
fn own_annotations(
    doc: &Document,
    annots: Option<&Object>,
    skip: &mut BTreeSet<u32>,
) -> Result<Vec<ObjId>, Error> {
    let items = match annots {
        Some(Object::Array(items)) => items.clone(),
        Some(Object::Ref(id)) => {
            skip.insert(id.num);
            match doc
                .store
                .get(*id)
                .ok()
                .flatten()
                .as_deref()
                .map(|p| &p.body)
            {
                Some(Body::Object(Object::Array(items))) => items.clone(),
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    let annots: Vec<ObjId> = items.iter().filter_map(Object::as_ref_id).collect();
    skip.extend(annots.iter().map(|id| id.num));
    Ok(annots)
}

fn is_widget(doc: &Document, id: ObjId, kinds: &mut crate::transfer::Widgets) -> bool {
    matches!(
        doc.store.get(id).ok().flatten().as_deref().map(|p| &p.body),
        Some(Body::Object(Object::Dict(dict))) if kinds.contains(doc, dict)
    )
}

/// The `edit.page_labels` warning of an edit that removes or reorders pages, if the catalog
/// has `/PageLabels` (ISO 32000-2 §12.4.2): object and offset `None`, and the text
/// `/PageLabels sets labels by page numbers — after removal or reordering the labels shifted`.
pub fn page_labels_warning(doc: &Document) -> Option<Warning> {
    doc.catalog().contains_key(b"PageLabels").then(|| {
        edit_warning(
            "edit.page_labels",
            None,
            "/PageLabels sets labels by page numbers — after removal or reordering the labels shifted"
                .to_string(),
        )
    })
}

/// How many numbers of referring objects to name in the text.
const NAMED: usize = 10;

/// References to removed pages from objects in use outside their subgraph `skip` (R6): one
/// `edit.page_referenced` warning per page; an object that is not read — a skip and a count.
fn references(
    doc: &Document,
    removed: &BTreeMap<ObjId, usize>,
    skip: &BTreeSet<u32>,
) -> Vec<Warning> {
    let store = &doc.store;
    let mut referrers: BTreeMap<ObjId, Vec<u32>> = BTreeMap::new();
    let mut unread = 0usize;
    for (num, id) in in_use(store) {
        if skip.contains(&num) {
            continue;
        }
        let parsed = match store.get(id) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => continue,
            Err(_) => {
                unread += 1;
                continue;
            }
        };
        let mut found: BTreeSet<ObjId> = BTreeSet::new();
        let mut stack: Vec<&Object> = Vec::new();
        match &parsed.body {
            Body::Object(object) => stack.push(object),
            Body::Stream(stream) => stack.extend(stream.dict.iter().map(|(_, value)| value)),
        }
        while let Some(object) = stack.pop() {
            match object {
                Object::Ref(target) if removed.contains_key(target) => {
                    found.insert(*target);
                }
                Object::Array(items) => stack.extend(items.iter()),
                Object::Dict(dict) => stack.extend(dict.iter().map(|(_, value)| value)),
                _ => {}
            }
        }
        for target in found {
            referrers.entry(target).or_default().push(num);
        }
    }
    let unread_text = if unread > 0 {
        format!("; objects not read: {unread}")
    } else {
        String::new()
    };
    let mut warnings = Vec::new();
    for (id, number) in removed {
        let Some(list) = referrers.get(id) else {
            continue;
        };
        let named: Vec<String> = list.iter().take(NAMED).map(|num| num.to_string()).collect();
        let more = if list.len() > NAMED { ", …" } else { "" };
        warnings.push(edit_warning(
            "edit.page_referenced",
            Some(*id),
            format!(
                "objects refer to removed page {number}: {}{more} (total {}); the page content stays in the file even after strip_unreachable{unread_text}",
                named.join(", "),
                list.len()
            ),
        ));
    }
    if warnings.is_empty() && unread > 0 {
        warnings.push(edit_warning(
            "edit.page_referenced",
            None,
            format!(
                "references to removed pages are not checked in objects that are not read: objects not read: {unread}"
            ),
        ));
    }
    warnings
}

#[cfg(test)]
mod tests;
