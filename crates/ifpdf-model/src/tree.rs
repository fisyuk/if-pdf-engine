//! The page tree (§7.7.3) — everything at open, a depth-first walk in `/Kids` order, without
//! recursion.
//!
//! Stricter than Ghostscript (an interpretation for the tree): the
//! whole tree is checked at open; a cycle in `/Kids` and a `/Count` of a node that is not equal to
//! the number of its leaves — a refusal, although Ghostscript is silent on some such files. A page
//! object that stands in the tree more than once with an inheritable attribute differing on its
//! paths is read as Ghostscript reads it, in every reading, with a `pdf.gs_repair` note: ISO
//! 32000-2 Table 31 gives a page one parent and no reading for such a tree. Editing refuses an
//! occurrence of such an object until [`crate::Document::split_repeated_pages`].
//!
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use ifpdf_cos::{Body, Error, Limits, ObjId, Object, Parsed, Store};

use crate::read::{
    ABSENT, BEYOND_GS, BY_STANDARD, GS_REPAIR, Got, NullItem, Nulls, Reach, Reader, STOP, Unusable,
    kind_of, limit, malformed, number, shape, warning,
};
use crate::value::{Step, Value};

/// The inheritable attributes (Table 30) and their numbers in an entry.
pub(crate) const RESOURCES: usize = 0;
pub(crate) const MEDIA: usize = 1;
pub(crate) const CROP: usize = 2;
pub(crate) const ROTATE: usize = 3;
pub(crate) const ATTRIBUTES: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

/// The raw value of an attribute in a node or page entry. A copy only for a number, name, `null`, a
/// reference and an array of at most 4 items (another item — `null`: for boxes that is 'not a
/// number'); dictionaries are not copied.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Raw {
    Absent,
    Value(Object),
    /// `/Resources` — a direct dictionary in the entry itself.
    Holder,
    /// Other: the type and length for the refusal text.
    Bad {
        kind: &'static str,
        len: usize,
    },
}

impl Raw {
    fn of(object: Option<&Object>, resources: bool) -> Raw {
        let scalar = |object: &Object| {
            matches!(
                object,
                Object::Null | Object::Int(_) | Object::Real(_) | Object::Name(_) | Object::Ref(_)
            )
        };
        match object {
            None => Raw::Absent,
            Some(object) if scalar(object) => Raw::Value(object.clone()),
            Some(Object::Array(items)) if !resources && items.len() <= 4 => {
                Raw::Value(Object::Array(
                    items
                        .iter()
                        .map(|item| {
                            if scalar(item) {
                                item.clone()
                            } else {
                                Object::Null
                            }
                        })
                        .collect(),
                ))
            }
            Some(Object::Dict(_)) if resources => Raw::Holder,
            Some(object) => Raw::Bad {
                kind: kind_of(Some(object)),
                len: match object {
                    Object::Array(items) => items.len(),
                    Object::Dict(dict) => dict.len(),
                    Object::Str(bytes) => bytes.len(),
                    _ => 0,
                },
            },
        }
    }
}

/// A tree node or page: the place of the dictionary and its own raw inheritable attributes.
#[derive(Clone, Debug)]
pub(crate) struct Record {
    /// The indirect object where the dictionary lies: the node itself or the containing object.
    pub(crate) holder: ObjId,
    pub(crate) path: Vec<Step>,
    pub(crate) attrs: [Raw; 4],
    /// Its own `/UserUnit`: not inherited (Table 30), read only on a page.
    pub(crate) user_unit: Raw,
    /// A page's own `/BleedBox`, `/TrimBox` and `/ArtBox` (not inherited, Table 30), in that order:
    /// their references and items are read at open into [`Tree::derefs`]; absent on a node.
    /// [`crate::Page`] reads the keys from the page dictionary itself.
    pub(crate) boxes: [Raw; 3],
    /// Per attribute, the items of its direct array that are a direct `null` in the file, one bit
    /// per item (MediaBox and CropBox only): [`Raw::of`] writes an item of another type as `null`
    /// too.
    pub(crate) nulls: [u8; 4],
    /// A holder pinned at open: the entry's dictionary lies in a foreign object (the path is not
    /// empty) or the entry is a node with its own direct `/Resources`. `Page::read` takes it
    /// rather than parsing the holder anew.
    pub(crate) pinned: Option<Pinned>,
}

/// The `Arc` of an entry's holder from the open view build memory: the same one for all entries of
/// one holder. `Debug` prints the weight, not the body.
#[derive(Clone)]
pub(crate) struct Pinned(pub(crate) Arc<Parsed>);

impl fmt::Debug for Pinned {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Pinned({} items)", self.0.items)
    }
}

/// An object by reference from the attribute MediaBox, CropBox, `/Rotate`, `/UserUnit`, a page's
/// own `/BleedBox`, `/TrimBox`, `/ArtBox` or from an item of such a rectangle, read once per object
/// at open, and every object of a chain such a reference starts. A refusal on it is still at the
/// `page` step.
#[derive(Clone, Debug)]
pub(crate) enum Deref {
    /// A reference to a missing or free object.
    Missing,
    /// A `File::get` error.
    Failed(Error),
    Stream,
    /// A value in the same form as the raw value of an entry.
    Object(Raw),
    /// An object whose value is a reference: the end of its chain, walked once at open.
    Chain(End),
}

/// Where a chain of objects whose value is a reference ends (ISO 32000-2 §7.3.10: an indirect
/// reference refers to the object).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum End {
    /// At this object, whose value is not a reference: its [`Deref`] is in the same map.
    At(ObjId),
    /// Nowhere: the chain comes back to this object.
    Loop(ObjId),
}

/// What a reference gives past a chain: the object at the end (the reference's own object when
/// it is no chain) and what it holds, or the object a loop comes back to.
#[derive(Clone, Debug)]
pub(crate) enum Target<D> {
    At(ObjId, D),
    Loop(ObjId),
}

/// What the reference `id` gives past a chain, from the objects read at open: no walk, no read.
/// `None` for a reference outside them.
pub(crate) fn target(derefs: &BTreeMap<ObjId, Deref>, id: ObjId) -> Option<Target<&Deref>> {
    Some(match derefs.get(&id)? {
        Deref::Chain(End::At(end)) => Target::At(*end, derefs.get(end)?),
        Deref::Chain(End::Loop(at)) => Target::Loop(*at),
        deref => Target::At(id, deref),
    })
}

/// [`target`] for a reference that may lie outside the objects read at open (a page key edited
/// without a rebuild of the view): its chain is walked through `reader`, with a set of the objects
/// seen, up to an object read at open or the end.
pub(crate) fn follow(
    reader: &mut Reader<'_>,
    derefs: Option<&BTreeMap<ObjId, Deref>>,
    id: ObjId,
) -> Target<Deref> {
    let mut seen = BTreeSet::new();
    let mut at = id;
    loop {
        if let Some(found) = derefs.and_then(|derefs| target(derefs, at)) {
            return match found {
                Target::At(end, deref) => Target::At(end, deref.clone()),
                Target::Loop(object) => Target::Loop(object),
            };
        }
        if !seen.insert(at) {
            return Target::Loop(at);
        }
        match read_deref(reader, at) {
            Deref::Object(Raw::Value(Object::Ref(next))) => at = next,
            deref => return Target::At(at, deref),
        }
    }
}

/// The object `id` as the open view holds it.
fn read_deref(reader: &mut Reader<'_>, id: ObjId) -> Deref {
    match reader.get(id) {
        Err(error) => Deref::Failed(error),
        Ok(None) => Deref::Missing,
        Ok(Some(parsed)) => match &parsed.body {
            Body::Stream(_) => Deref::Stream,
            Body::Object(object) => Deref::Object(Raw::of(Some(object), false)),
        },
    }
}

/// The chain the raw value `raw` refers to, if any: the object it names and the object at the
/// end. `None` for a value that is no reference, a reference to an object whose value is no
/// reference, a loop and a reference outside the objects read at open.
pub(crate) fn chain_of(derefs: &BTreeMap<ObjId, Deref>, raw: &Raw) -> Option<(ObjId, ObjId)> {
    let Raw::Value(Object::Ref(id)) = raw else {
        return None;
    };
    match derefs.get(id)? {
        Deref::Chain(End::At(end)) => Some((*id, *end)),
        _ => None,
    }
}

/// The word for a box value of another type than an array: any value but an array, null or a
/// reference; `None` for those.
pub(crate) fn other_object(object: &Object) -> Option<&'static str> {
    match object {
        Object::Array(_) | Object::Null | Object::Ref(_) => None,
        other => Some(kind_of(Some(other))),
    }
}

/// [`other_object`] for a raw value; an array of more than 4 items is an array.
pub(crate) fn other_type(raw: &Raw) -> Option<&'static str> {
    match raw {
        Raw::Absent | Raw::Holder => None,
        Raw::Value(object) => other_object(object),
        Raw::Bad { kind, .. } => (*kind != "array").then_some(*kind),
    }
}

impl Record {
    pub(crate) fn id(&self) -> Option<ObjId> {
        self.path.is_empty().then_some(self.holder)
    }
}

/// A page: its entry and the chains of its four attributes on its path.
#[derive(Clone, Debug)]
pub(crate) struct PageEntry {
    pub(crate) record: usize,
    /// Per attribute (by its number), the nearest entry along the `/Kids` path that holds the key,
    /// as an index into [`Tree::links`]: the page takes the first holder whose value is not passed
    /// ([`pass`]; §7.3.7, §7.3.10, §7.7.3.4).
    pub(crate) chains: [Option<usize>; 4],
    /// Per attribute, the chain the page reads: its own, or the chain of the occurrence of the same
    /// page object whose value the run stores.
    pub(crate) read: [Option<usize>; 4],
    /// Per attribute that differs on the paths of a repeated page object, whether
    /// this occurrence's own path gives a value: the entry it takes there exists.
    pub(crate) gives: [bool; 4],
}

/// A page object that stands more than once with an inheritable attribute differing on its paths
/// (in every reading).
#[derive(Clone, Debug, Default)]
pub(crate) struct Repeat {
    /// The attributes, by number, that differ on the paths.
    pub(crate) keys: [bool; 4],
    /// The page indices of the occurrences in walk order.
    occurrences: Vec<usize>,
}

/// A page that has no `/MediaBox` as Ghostscript reads it, under the gs reading: gs draws it at
/// its current page size. A page whose `/MediaBox` differs on its paths is judged by the chain it
/// reads in the run ([`Tree::run`]): L1 and L3 only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NoBox {
    /// L1: no entry on the page's chain holds `/MediaBox`: the key is absent on the page and every
    /// ancestor, or every entry that has it is passed (§7.3.9, §7.3.10).
    Absent,
    /// L2: the entry the page takes refers to this member of an object stream whose value is a
    /// single reference (§7.3.10 NOTE); gs reads the key as absent and does not inherit past it.
    SingleReference(ObjId),
    /// L3: the entry the page takes, its own or an ancestor's, is of another type than an array
    /// (the word of the type); gs reads the key as absent and does not inherit past it.
    ///
    Other(&'static str),
    /// The entry the page takes refers to a reference chain that loops at this object; gs reads
    /// the key as absent and does not inherit past it.
    ///
    Loop(ObjId),
}

/// One entry of an attribute chain: the entry that holds the key and the next holder above it. The
/// chains of all pages share their links: one link per node visit and key, not per page and depth.
///
/// For MediaBox, CropBox and `/Rotate` the entry is judged once, when its link is made: `held`,
/// `null`, `missing` and `missed` answer a page without a walk of the chain. For `/Resources` the
/// four are empty: its reference is not read at open, a reader walks `up`.
///
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    pub(crate) record: usize,
    pub(crate) up: Option<usize>,
    /// The nearest link at or above this one whose entry holds ([`Pass::Holds`]).
    pub(crate) held: Option<usize>,
    /// Some entry from this link up to `held`, without it, is [`Pass::Null`].
    pub(crate) null: bool,
    /// The nearest link from this one up to `held`, without it, whose entry is [`Pass::Missing`].
    pub(crate) missing: Option<usize>,
    /// How many entries from this link up to `held`, without it, are [`Pass::Missing`]: the count of
    /// the link above plus this entry, so a page names the nearest one and counts the rest without
    /// a walk.
    pub(crate) missed: usize,
}

/// How an entry's value of an inheritable attribute counts on the `/Kids` path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Pass {
    /// The entry has no such key.
    Absent,
    /// `null`, or a reference to a null object: the absent key (§7.3.7).
    Null,
    /// A reference to an undefined object (a free entry, beyond `/Size`, a member of a dropped
    /// object stream): null (§7.3.10), so the absent key.
    Missing(ObjId),
    /// Any other value: the page takes it (§7.7.3.4) and its reader judges it.
    Holds,
}

/// Whether an entry's raw value is passed: one predicate for the page reader, the tree check,
/// editing and transfer. A reference is judged by the objects read at open; one outside them
/// (`/Resources`) by `store`; a failed read holds, so its reader refuses it as before.
pub(crate) fn pass(raw: &Raw, derefs: &BTreeMap<ObjId, Deref>, store: &Store) -> Pass {
    judge(raw, derefs).unwrap_or_else(|| match raw {
        Raw::Value(Object::Ref(id)) => read_pass(*id, store.get(*id)),
        _ => Pass::Holds,
    })
}

/// [`pass`] without a read: `None` for a reference outside the objects read at open.
fn judge(raw: &Raw, derefs: &BTreeMap<ObjId, Deref>) -> Option<Pass> {
    Some(match raw {
        Raw::Absent => Pass::Absent,
        Raw::Value(Object::Null) => Pass::Null,
        // Past a chain: its end counts (§7.3.10); a loop holds, its reader judges it.
        Raw::Value(Object::Ref(id)) => match target(derefs, *id)? {
            Target::At(end, Deref::Missing) => Pass::Missing(end),
            Target::At(_, Deref::Object(Raw::Value(Object::Null))) => Pass::Null,
            _ => Pass::Holds,
        },
        _ => Pass::Holds,
    })
}

/// How a reference to the object `id`, read as `got`, counts: a failed read holds.
fn read_pass(id: ObjId, got: Result<Option<Arc<Parsed>>, Error>) -> Pass {
    match got {
        Ok(None) => Pass::Missing(id),
        Ok(Some(parsed)) if matches!(parsed.body, Body::Object(Object::Null)) => Pass::Null,
        _ => Pass::Holds,
    }
}

/// The entry the chain `chain` gives for MediaBox, CropBox or `/Rotate`: by [`Link::held`], without
/// a walk.
fn held(links: &[Link], chain: Option<usize>) -> Option<usize> {
    let held = links.get(chain?)?.held?;
    Some(links.get(held)?.record)
}

/// Whether two chains give the same entry whatever their references hold: one link, or two links of
/// one entry under one link above (a page standing more than once in one node). `repeats` then
/// reads nothing for `/Resources`.
fn alike(links: &[Link], [a, b]: [Option<usize>; 2]) -> bool {
    if a == b {
        return true;
    }
    let link = |chain: Option<usize>| links.get(chain?);
    matches!((link(a), link(b)), (Some(x), Some(y)) if x.record == y.record && x.up == y.up)
}

/// The entry a page takes for the attribute `key` from its chain `chain`: the first holder whose
/// value is not passed (§7.7.3.4). A walk of the chain: for `/Resources`, whose links are not
/// judged at open.
fn taken(
    records: &[Record],
    links: &[Link],
    derefs: &BTreeMap<ObjId, Deref>,
    store: &Store,
    chain: Option<usize>,
    key: usize,
) -> Option<usize> {
    let mut at = chain;
    while let Some(Link { record, up, .. }) = at.and_then(|index| links.get(index)) {
        at = *up;
        let raw = records.get(*record).and_then(|own| own.attrs.get(key));
        if raw.is_some_and(|raw| pass(raw, derefs, store) == Pass::Holds) {
            return Some(*record);
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Tree {
    pub(crate) records: Vec<Record>,
    pub(crate) pages: Vec<PageEntry>,
    /// The references from the MediaBox, CropBox, `/Rotate` and `/UserUnit` of the entries, from a
    /// page's own `/BleedBox`, `/TrimBox` and `/ArtBox`, from the items of these rectangles, and
    /// the objects of the reference chains they start, each with its end.
    pub(crate) derefs: BTreeMap<ObjId, Deref>,
    /// The links of the attribute chains of [`PageEntry::chains`].
    pub(crate) links: Vec<Link>,
    /// The children of an entry in `/Kids` order (entry numbers, with repeats): for a node —
    /// `Some`, for a page — `None`. Needed by tree editing; the root is entry 0.
    pub(crate) kids: Vec<Option<Vec<usize>>>,
    /// The repeated page objects (entry numbers) whose inheritable attributes differ on their
    /// paths, in every reading.
    pub(crate) repeats: BTreeMap<usize, Repeat>,
    /// Under the gs reading, the pages (indices from 0) that have no `/MediaBox` as Ghostscript
    /// reads it; empty under the default reading.
    pub(crate) no_box: BTreeMap<usize, NoBox>,
    /// The tree is read with the gs reading: [`Tree::run`] judges no-box pages only then.
    pub(crate) gs_reading: bool,
    /// The nodes (entry numbers, ascending: the order the walk meets them) whose `/Kids` holds
    /// skipped items, each with the indices of those items in the array, in every reading.
    ///
    pub(crate) null_kids: Vec<(usize, Vec<usize>)>,
    /// A view rebuilt after an edit with an item the view before it did not have gives that
    /// refusal; empty under the gs reading.
    ///
    ///
    pub(crate) null_kids_refusals: Vec<(usize, Error)>,
}

impl Tree {
    /// Whether the attribute `key` of the page object `record` differs on its paths.
    pub(crate) fn differs(&self, record: usize, key: usize) -> bool {
        self.repeats
            .get(&record)
            .and_then(|repeat| repeat.keys.get(key))
            .is_some_and(|differs| *differs)
    }

    /// The link of the entry that holds the MediaBox or CropBox `key` the page `entry` reads
    /// ([`PageEntry::read`]), past passed entries.
    pub(crate) fn holding(&self, entry: &PageEntry, key: usize) -> Option<&Link> {
        let chain = entry.read.get(key).copied().flatten()?;
        let held = self.links.get(chain)?.held?;
        self.links.get(held)
    }

    /// The first item that Ghostscript reads as no number in the direct rectangle `key` (MediaBox
    /// or CropBox) of the entry `record`: a direct `null`, or a reference to an undefined object
    /// with no cross-reference entry or with one and no object. Judged from the open view, no
    /// object read. `None` for any other shape: a rectangle by reference, not of 4 items, an item
    /// of another type or generation, an item above `/Size` (missing by ISO 32000-2 Table 15, as
    /// one of another generation), or no such item.
    pub(crate) fn gs_null_item(&self, store: &Store, record: usize, key: usize) -> Option<usize> {
        let own = self.records.get(record)?;
        let Some(Raw::Value(Object::Array(items))) = own.attrs.get(key) else {
            return None;
        };
        if items.len() != 4 {
            return None;
        }
        let nulls = own.nulls.get(key).copied().unwrap_or(0);
        let mut first = None;
        for (index, item) in items.iter().enumerate() {
            let null = match item {
                Object::Int(_) | Object::Real(_) => false,
                Object::Null if nulls & (1 << index) != 0 => true,
                Object::Ref(id) => match self.derefs.get(id)? {
                    Deref::Missing => match shape(store, *id) {
                        NullItem::Lost(_) | NullItem::Unlisted(_) => true,
                        _ => return None,
                    },
                    Deref::Object(Raw::Value(Object::Int(_) | Object::Real(_))) => false,
                    _ => return None,
                },
                _ => return None,
            };
            if null && first.is_none() {
                first = Some(index);
            }
        }
        first
    }

    /// The first item of the direct rectangle `key` of the entry `record` that refers to a
    /// reference chain that loops, and the object the loop comes back to: gs does not draw such a
    /// page. Judged from the open view, no object read. `None` for a rectangle by reference, not
    /// of 4 items, with an item that is neither a number, a reference to a number nor such a
    /// loop, or with no loop.
    pub(crate) fn gs_loop_item(&self, record: usize, key: usize) -> Option<(usize, ObjId)> {
        let own = self.records.get(record)?;
        let Some(Raw::Value(Object::Array(items))) = own.attrs.get(key) else {
            return None;
        };
        if items.len() != 4 {
            return None;
        }
        let mut first = None;
        for (index, item) in items.iter().enumerate() {
            match item {
                Object::Int(_) | Object::Real(_) => {}
                Object::Ref(id) => match target(&self.derefs, *id)? {
                    Target::Loop(at) => {
                        first.get_or_insert((index, at));
                    }
                    Target::At(_, Deref::Object(Raw::Value(Object::Int(_) | Object::Real(_)))) => {}
                    Target::At(..) => return None,
                },
                _ => return None,
            }
        }
        first
    }

    /// The first item of the direct rectangle `key` of the entry `record` that refers to a
    /// reference chain ending at an object-stream member that is a single reference, and that
    /// member: gs does not draw such a page. Judged from the open view, no object read; `None` as
    /// [`Tree::gs_loop_item`] gives it, with such a chain in place of a loop.
    pub(crate) fn gs_member_item(&self, record: usize, key: usize) -> Option<(usize, ObjId)> {
        let own = self.records.get(record)?;
        let Some(Raw::Value(Object::Array(items))) = own.attrs.get(key) else {
            return None;
        };
        if items.len() != 4 {
            return None;
        }
        let mut first = None;
        for (index, item) in items.iter().enumerate() {
            match item {
                Object::Int(_) | Object::Real(_) => {}
                Object::Ref(id) => match target(&self.derefs, *id)? {
                    Target::At(end, Deref::Failed(error))
                        if end != *id && error.is_single_reference() =>
                    {
                        first.get_or_insert((index, end));
                    }
                    Target::At(_, Deref::Object(Raw::Value(Object::Int(_) | Object::Real(_)))) => {}
                    _ => return None,
                },
                _ => return None,
            }
        }
        first
    }

    /// The gs rule for a repeated page object over the run `run`, the page numbers from 1 in
    /// drawing order: for each attribute that differs on the object's paths, the first occurrence
    /// in the run whose own path gives a value stores it, every later occurrence takes the stored
    /// value; an earlier one, and a page outside the run, takes its own path. Numbers outside the
    /// pages are ignored. Linear in the run plus the occurrences of the repeated objects; a tree
    /// without such an object returns at once. An occurrence whose `/MediaBox` differs is then
    /// judged a no-box page by the chain it reads.
    pub(crate) fn run(&mut self, run: impl IntoIterator<Item = usize>) {
        if self.repeats.is_empty() {
            return;
        }
        for repeat in self.repeats.values() {
            for &index in &repeat.occurrences {
                if let Some(entry) = self.pages.get_mut(index) {
                    entry.read = entry.chains;
                }
            }
        }
        // The chain whose value is stored, per page object and attribute.
        let mut stored: BTreeMap<(usize, usize), Option<usize>> = BTreeMap::new();
        for number in run {
            let Some(entry) = number
                .checked_sub(1)
                .and_then(|index| self.pages.get_mut(index))
            else {
                continue;
            };
            let Some(repeat) = self.repeats.get(&entry.record) else {
                continue;
            };
            for (key, differs) in repeat.keys.iter().enumerate() {
                if !differs {
                    continue;
                }
                let gives = entry.gives.get(key).copied().unwrap_or(false);
                match stored.get(&(entry.record, key)) {
                    Some(chain) => {
                        if let Some(slot) = entry.read.get_mut(key) {
                            *slot = *chain;
                        }
                    }
                    None if gives => {
                        let own = entry.chains.get(key).copied().flatten();
                        stored.insert((entry.record, key), own);
                    }
                    None => {}
                }
            }
        }
        self.repeated_gaps();
    }

    /// An occurrence whose `/MediaBox` differs on the paths is a no-box page when the chain it
    /// reads in the run holds no entry (L1), one of another type (L3), one that refers to a loop or
    /// to a chain that ends at a single-reference member; judged anew on each run.
    ///
    fn repeated_gaps(&mut self) {
        if !self.gs_reading {
            return;
        }
        for repeat in self.repeats.values() {
            if !repeat.keys.get(MEDIA).is_some_and(|differs| *differs) {
                continue;
            }
            for &index in &repeat.occurrences {
                let Some(entry) = self.pages.get(index) else {
                    continue;
                };
                let chain = entry.read.get(MEDIA).copied().flatten();
                let gap = media_gap(&self.records, &self.links, &self.derefs, chain, false);
                match gap {
                    Some(kind) => self.no_box.insert(index, kind),
                    None => self.no_box.remove(&index),
                };
            }
        }
    }

    /// The entry the page `entry` takes for the attribute `key` in the run ([`PageEntry::read`]),
    /// past passed entries.
    pub(crate) fn read_taken(&self, entry: &PageEntry, key: usize, store: &Store) -> Option<usize> {
        let chain = entry.read.get(key).copied().flatten();
        if key == RESOURCES {
            return taken(&self.records, &self.links, &self.derefs, store, chain, key);
        }
        held(&self.links, chain)
    }

    /// The entry the page `entry` takes for the attribute `key`, past passed entries.
    pub(crate) fn taken(&self, entry: &PageEntry, key: usize, store: &Store) -> Option<usize> {
        let chain = entry.chains.get(key).copied().flatten();
        if key == RESOURCES {
            return taken(&self.records, &self.links, &self.derefs, store, chain, key);
        }
        held(&self.links, chain)
    }
}

/// What `repeats` already knows about `/Resources`: the entry each walked link gives and how each
/// reference read counts.
#[derive(Default)]
struct Given {
    links: BTreeMap<usize, Option<usize>>,
    read: BTreeMap<ObjId, Pass>,
}

/// The `/Count` of a node as in the file.
#[derive(Clone, Copy, Debug)]
enum Count {
    Int(i64),
    Real(f64),
}

#[derive(Clone, Debug)]
enum Kind {
    Leaf,
    Node {
        kids: Vec<usize>,
        count: Count,
        /// Open — stands on the path from the root.
        open: bool,
        leaves: usize,
        /// A null `/Kids` item of any shape is skipped in the node's subtree: its `/Count` may
        /// exceed its leaves.
        skipped: bool,
        /// One of those items is an item gs stops at (not a number in use with another
        /// generation): a `/Count` above the leaves is then a hole in the gs numbering (D5).
        halted: bool,
        /// One of those items refers to a number in use with another generation: gs reads its
        /// object as a page, so no hole is opened at or above the node.
        generation: bool,
    },
}

/// A node on the walk path.
struct Frame {
    record: usize,
    /// The `/Kids` array; `None` — the node has no `/Kids`.
    kids: Option<Value>,
    len: usize,
    next: usize,
    /// The null items of the array under the gs reading.
    nulls: Nulls,
}

struct Builder<'r, 'd> {
    reader: &'r mut Reader<'d>,
    records: Vec<Record>,
    kinds: Vec<Kind>,
    by_id: BTreeMap<ObjId, usize>,
    /// The bound of the three counts with repeats ([`repeats_bound`]).
    bound: usize,
    /// `/Kids` items with repeats: at most `bound`.
    references: usize,
    /// A tree without pages is allowed.
    allow_empty: bool,
    /// A hole stands earlier in page order: a closed node with a skipped `/Kids` item gs stops
    /// at in its subtree, whose `/Count` is above its leaves found. gs numbers pages by
    /// `/Count`, so a page after the hole has another number there, or none.
    hole: bool,
    /// The nodes whose `/Kids` holds skipped items, with their indices ([`Tree::null_kids`]).
    null_kids: Vec<(usize, Vec<usize>)>,
    /// [`Tree::null_kids_refusals`].
    null_kids_refusals: Vec<(usize, Error)>,
    /// A page was found after a hole: the pages are numbered by the pages found (ISO 32000-2
    /// §7.7.3.1, §7.7.3.2), not as gs numbers them. One note per tree, at the root.
    past_hole: bool,
}

/// The bound of a count with repeats: references that repeat each other reach any count from a file
/// of a few hundred bytes, and each costs memory, so the count follows `live`, the objects there
/// are, and not `Limits::entries`.
pub(crate) fn repeats_bound(limits: &Limits, live: usize) -> usize {
    const REPEATS: usize = 100_000;
    limits.entries.min(live.max(REPEATS))
}

/// Read the page tree of the catalog. A tree without pages is a refusal (the gs rule), except
/// `allow_empty`: a document without an original, `Document::new`.
pub(crate) fn read(
    reader: &mut Reader<'_>,
    catalog: &Value,
    limits: &Limits,
    allow_empty: bool,
) -> Result<Tree, Error> {
    let mut builder = Builder {
        bound: repeats_bound(limits, reader.file().live()),
        reader,
        records: Vec::new(),
        kinds: Vec::new(),
        by_id: BTreeMap::new(),
        references: 0,
        allow_empty,
        hole: false,
        past_hole: false,
        null_kids: Vec::new(),
        null_kids_refusals: Vec::new(),
    };
    let (root, value) = builder.root(catalog)?;
    builder.walk(root, &value)?;
    // Before `expand` and `repeats`: they judge the passed entries by these objects.
    let derefs = derefs(builder.reader, &builder.records)?;
    let (mut pages, links) = builder.expand(root, &derefs)?;
    let repeats = builder.repeats(&mut pages, &links, &derefs)?;
    let no_box = if builder.reader.gs_reading {
        no_box(&builder.records, &pages, &links, &derefs, &repeats)
    } else {
        BTreeMap::new()
    };
    let mut null_kids = std::mem::take(&mut builder.null_kids);
    null_kids.sort_by_key(|(record, _)| *record);
    let null_kids_refusals = std::mem::take(&mut builder.null_kids_refusals);
    let kids = builder
        .kinds
        .into_iter()
        .map(|kind| match kind {
            Kind::Leaf => None,
            Kind::Node { kids, .. } => Some(kids),
        })
        .collect();
    let mut tree = Tree {
        records: builder.records,
        pages,
        derefs,
        links,
        kids,
        repeats,
        no_box,
        gs_reading: builder.reader.gs_reading,
        null_kids,
        null_kids_refusals,
    };
    // After open the run is all pages in order.
    let count = tree.pages.len();
    tree.run(1..=count);
    Ok(tree)
}

/// The pages that have no `/MediaBox` as Ghostscript reads it ([`NoBox`]), judged from the open
/// view: the chains' [`Link::held`] and the objects read at open, no object read. A page whose
/// `/MediaBox` differs on its paths is judged by [`Tree::run`].
fn no_box(
    records: &[Record],
    pages: &[PageEntry],
    links: &[Link],
    derefs: &BTreeMap<ObjId, Deref>,
    repeats: &BTreeMap<usize, Repeat>,
) -> BTreeMap<usize, NoBox> {
    let mut found = BTreeMap::new();
    for (index, entry) in pages.iter().enumerate() {
        let differs = repeats
            .get(&entry.record)
            .is_some_and(|repeat| repeat.keys.get(MEDIA).is_some_and(|differs| *differs));
        if differs {
            continue;
        }
        let chain = entry.chains.get(MEDIA).copied().flatten();
        if let Some(kind) = media_gap(records, links, derefs, chain, true) {
            found.insert(index, kind);
        }
    }
    found
}

/// How a page has no `/MediaBox` as Ghostscript reads it over the `/MediaBox` chain `chain`, from
/// the open view: no entry holds (L1); the entry it takes refers to a member that is a single
/// reference (L2: at a chain's end always, named by the entry itself only with `single`), is of
/// another type (L3) or refers to a loop. `None`: the page has a `/MediaBox` to read, or refuses.
///
fn media_gap(
    records: &[Record],
    links: &[Link],
    derefs: &BTreeMap<ObjId, Deref>,
    chain: Option<usize>,
    single: bool,
) -> Option<NoBox> {
    let Some(record) = held(links, chain) else {
        return Some(NoBox::Absent);
    };
    let raw = records.get(record)?.attrs.get(MEDIA)?;
    let Raw::Value(Object::Ref(id)) = raw else {
        return other_type(raw).map(NoBox::Other);
    };
    match target(derefs, *id)? {
        Target::Loop(at) => Some(NoBox::Loop(at)),
        Target::At(end, Deref::Failed(error)) if error.is_single_reference() => {
            (single || end != *id).then_some(NoBox::SingleReference(end))
        }
        Target::At(_, Deref::Stream) => Some(NoBox::Other(kind_of(None))),
        Target::At(_, Deref::Object(raw)) => other_type(raw).map(NoBox::Other),
        Target::At(..) => None,
    }
}

/// The references from the MediaBox, CropBox, `/Rotate` and `/UserUnit` of all entries, from a
/// page's own `/BleedBox`, `/TrimBox` and `/ArtBox` and from the items of these rectangles: one
/// `get` per object. A heavy object by reference from many pages is not re-read on each, even if
/// the cache evicted it. A reference to an object whose value is a reference is followed to the
/// chain's end, each chain walked once: every object on it and its end are here.
fn derefs(reader: &mut Reader<'_>, records: &[Record]) -> Result<BTreeMap<ObjId, Deref>, Error> {
    let mut derefs = BTreeMap::new();
    // Only the numbers of the items of a rectangle by reference, without a copy of the value: a
    // huge name by reference from many entries is not copied for each.
    //
    let elements = |deref: Option<&Deref>| -> Vec<ObjId> {
        match deref {
            Some(Deref::Object(Raw::Value(Object::Array(items)))) => {
                items.iter().filter_map(Object::as_ref_id).collect()
            }
            _ => Vec::new(),
        }
    };
    for record in records {
        let raws = [
            record.attrs.get(MEDIA),
            record.attrs.get(CROP),
            record.attrs.get(ROTATE),
            Some(&record.user_unit),
        ];
        for raw in raws.into_iter().flatten().chain(&record.boxes) {
            // A rectangle by reference: the items of the array at the chain's end too, one level.
            let ids = match raw {
                Raw::Value(Object::Ref(id)) => match walk(reader, &mut derefs, *id) {
                    Some(end) => elements(derefs.get(&end)),
                    None => Vec::new(),
                },
                Raw::Value(Object::Array(items)) => {
                    items.iter().filter_map(Object::as_ref_id).collect()
                }
                _ => Vec::new(),
            };
            for id in ids {
                walk(reader, &mut derefs, id);
            }
        }
    }
    Ok(derefs)
}

/// Read the object `id` into `derefs` and, if its value is a reference, its chain up to the end:
/// iteratively, with a set of the objects seen, stopping at an object already read. Every object
/// on the path records the end ([`Deref::Chain`]). The object at the end, `None` for a loop.
fn walk(reader: &mut Reader<'_>, derefs: &mut BTreeMap<ObjId, Deref>, id: ObjId) -> Option<ObjId> {
    let mut path = Vec::new();
    let mut seen = BTreeSet::new();
    let mut at = id;
    let end = loop {
        match derefs.get(&at) {
            Some(Deref::Chain(end)) => break *end,
            Some(_) => break End::At(at),
            None => {}
        }
        if !seen.insert(at) {
            break End::Loop(at);
        }
        match read_deref(reader, at) {
            Deref::Object(Raw::Value(Object::Ref(next))) => {
                path.push(at);
                at = next;
            }
            deref => {
                derefs.insert(at, deref);
                break End::At(at);
            }
        }
    };
    for link in path {
        derefs.insert(link, Deref::Chain(end));
    }
    match end {
        End::At(end) => Some(end),
        End::Loop(_) => None,
    }
}

impl Builder<'_, '_> {
    fn refuse(&self, object: Option<ObjId>, message: impl Into<String>) -> Error {
        malformed(self.reader.file(), object, message)
    }

    fn note(&mut self, object: Option<ObjId>, text: impl Into<String>) {
        let warning = warning(self.reader.file(), "pdf.page_tree", object, text);
        self.reader.warn(warning);
    }

    /// The root is the value of the catalog's `/Pages`: a reference or a direct dictionary (Table
    /// 28).
    fn root(&mut self, catalog: &Value) -> Result<(usize, Value), Error> {
        let at = Some(catalog.holder());
        let root = match self.reader.key(catalog, b"Pages")? {
            Got::Absent => return Err(self.refuse(at, "no /Pages in the catalog")),
            Got::Missing(target) => {
                return Err(self.refuse(
                    at,
                    format!("/Pages refers to a missing object {}", number(target)),
                ));
            }
            Got::Found(value) => value,
        };
        let place = Some(root.holder());
        if root.stream().is_some() {
            return Err(self.refuse(place, "page tree root is a stream"));
        }
        if root.dict().is_none() {
            return Err(self.refuse(
                place,
                format!(
                    "page tree root is not a dictionary: {}",
                    kind_of(root.object())
                ),
            ));
        }
        if root.id().is_none() {
            self.note(
                place,
                "catalog /Pages is a direct dictionary, not an indirect reference (Table 28)",
            );
        }
        // The root is always a node (Table 29).
        match self.type_of(&root)? {
            Some(TypeName::Pages) => {}
            None => self.note(place, "page tree root has no /Type"),
            Some(TypeName::Page) => self.note(place, "page tree root with /Type /Page"),
            Some(TypeName::Other) => {
                return Err(self.refuse(place, "page tree root /Type is not /Pages"));
            }
        }
        if root.dict().is_some_and(|dict| dict.contains_key(b"Parent")) {
            self.note(place, "page tree root has /Parent (Table 29)");
        }
        let record = self.record(&root, true);
        Ok((record, root))
    }

    fn type_of(&mut self, value: &Value) -> Result<Option<TypeName>, Error> {
        match self.reader.key(value, b"Type")? {
            Got::Absent => Ok(None),
            Got::Missing(target) => Err(self.refuse(
                Some(value.holder()),
                format!("/Type refers to a missing object {}", number(target)),
            )),
            Got::Found(found) => Ok(Some(match found.object().and_then(Object::as_name) {
                Some(b"Pages") => TypeName::Pages,
                Some(b"Page") => TypeName::Page,
                _ => TypeName::Other,
            })),
        }
    }

    /// A tree dictionary entry with its own raw attributes; `node` — a node (the root or `/Type
    /// /Pages`). The holder is pinned by the `Arc` of the value: this is an `Arc` of the build
    /// memory, because the holder here is a node, a `/Kids` array by reference or the catalog, not
    /// a leaf object.
    fn record(&mut self, value: &Value, node: bool) -> usize {
        let dict = value.dict();
        let raw = |key: usize| {
            let name = ATTRIBUTES.get(key).copied().unwrap_or_default();
            Raw::of(
                dict.and_then(|dict| dict.get(name.as_bytes())),
                key == RESOURCES,
            )
        };
        let attrs = [raw(RESOURCES), raw(MEDIA), raw(CROP), raw(ROTATE)];
        let mut nulls = [0u8; 4];
        for key in [MEDIA, CROP] {
            let name = ATTRIBUTES.get(key).copied().unwrap_or_default();
            if let Some(Object::Array(items)) = dict.and_then(|dict| dict.get(name.as_bytes()))
                && items.len() <= 4
                && let Some(slot) = nulls.get_mut(key)
            {
                for (index, item) in items.iter().enumerate() {
                    if matches!(item, Object::Null) {
                        *slot |= 1 << index;
                    }
                }
            }
        }
        let foreign = !value.path().is_empty();
        let own_resources = node && matches!(attrs.first(), Some(Raw::Holder));
        let own_box = |key: &[u8]| {
            if node {
                Raw::Absent
            } else {
                Raw::of(dict.and_then(|dict| dict.get(key)), false)
            }
        };
        let record = Record {
            holder: value.holder(),
            path: value.path().to_vec(),
            attrs,
            user_unit: Raw::of(dict.and_then(|dict| dict.get(b"UserUnit")), false),
            boxes: [
                own_box(b"BleedBox"),
                own_box(b"TrimBox"),
                own_box(b"ArtBox"),
            ],
            nulls,
            pinned: (foreign || own_resources).then(|| Pinned(value.parsed().clone())),
        };
        let index = self.records.len();
        if let Some(id) = value.id() {
            self.by_id.insert(id, index);
        }
        self.records.push(record);
        index
    }

    fn id(&self, record: usize) -> Option<ObjId> {
        self.records.get(record).and_then(Record::id)
    }

    fn holder(&self, record: usize) -> Option<ObjId> {
        self.records.get(record).map(|record| record.holder)
    }

    /// A node: `/Count` and `/Kids`. A root without `/Kids` — a refusal; another node without
    /// `/Kids`, with `null` or a reference to a missing object there (§7.3.7, §7.3.10) —
    /// `pdf.page_tree` and 0 leaves.
    fn node(&mut self, record: usize, value: &Value, root: bool) -> Result<Frame, Error> {
        let place = self.holder(record);
        let count = match self.reader.key(value, b"Count")? {
            Got::Absent => return Err(self.refuse(place, "page tree node has no /Count")),
            Got::Missing(target) => {
                return Err(self.refuse(
                    place,
                    format!("/Count refers to a missing object {}", number(target)),
                ));
            }
            Got::Found(found) => match found.object() {
                Some(Object::Int(count)) => Count::Int(*count),
                Some(Object::Real(count)) => Count::Real(count.value()),
                other => {
                    return Err(self.refuse(
                        place,
                        format!("node /Count is not a number: {}", kind_of(other)),
                    ));
                }
            },
        };
        if let Some(Kind::Node { count: slot, .. }) = self.kinds.get_mut(record) {
            *slot = count;
        }
        let kids = match self.reader.key(value, b"Kids")? {
            Got::Absent if root => {
                return Err(self.refuse(place, "page tree root has no /Kids"));
            }
            Got::Missing(target) if root => {
                return Err(self.refuse(
                    place,
                    format!("/Kids refers to a missing object {}", number(target)),
                ));
            }
            Got::Absent => {
                self.note(place, "/Pages node has no /Kids (Table 29)");
                None
            }
            Got::Missing(target) => {
                self.reader.missing(place, "/Kids", target, ABSENT);
                self.note(place, "/Pages node has no /Kids (Table 29)");
                None
            }
            Got::Found(found) if !root && matches!(found.object(), Some(Object::Null)) => {
                self.note(place, "/Pages node has no /Kids (Table 29)");
                None
            }
            Got::Found(found) => match found.object() {
                Some(Object::Array(_)) => Some(found),
                other => {
                    return Err(
                        self.refuse(place, format!("/Kids is not an array: {}", kind_of(other)))
                    );
                }
            },
        };
        // A node's `/Kids` by a reference chain (any node): gs reads no page, below the root
        // no page of this node.
        if let Some(Object::Ref(first)) = value.dict().and_then(|dict| dict.get(b"Kids"))
            && let Some(end) = kids.as_ref().and_then(Value::id)
            && end != *first
        {
            let note = warning(
                self.reader.file(),
                BY_STANDARD,
                place,
                format!(
                    "standard: /Kids refers to object {}, whose value is a reference: the value is \
                     object {} at the chain's end (§7.3.10)",
                    number(*first),
                    number(end)
                ),
            );
            self.reader.warn(note);
        }
        let len = match kids.as_ref().and_then(Value::object) {
            Some(Object::Array(items)) => items.len(),
            _ => 0,
        };
        if let Some(Kind::Node { open, .. }) = self.kinds.get_mut(record) {
            *open = true;
        }
        Ok(Frame {
            record,
            kids,
            len,
            next: 0,
            nulls: Nulls::read_past("/Kids"),
        })
    }

    /// A depth-first walk in `/Kids` order: entries, kinds, node leaves and `/Count`.
    fn walk(&mut self, root: usize, value: &Value) -> Result<(), Error> {
        self.kinds.push(Kind::Node {
            kids: Vec::new(),
            count: Count::Int(0),
            open: false,
            leaves: 0,
            skipped: false,
            halted: false,
            generation: false,
        });
        let frame = self.node(root, value, true)?;
        let mut stack = vec![frame];
        while let Some(frame) = stack.last_mut() {
            if frame.next >= frame.len {
                let Some(frame) = stack.pop() else {
                    break;
                };
                // The notes of the array read: one of each code per node.
                let own = frame.nulls.first().is_some();
                let halted = frame.nulls.halts_gs();
                let generation = frame.nulls.of_generation();
                let mut nulls = frame.nulls;
                let skipped = nulls.take_skipped();
                if !skipped.is_empty() {
                    self.null_kids.push((frame.record, skipped));
                }
                nulls.finish(self.reader, self.holder(frame.record), None);
                self.close(frame.record, own, halted, generation)?;
                continue;
            }
            let index = frame.next;
            frame.next += 1;
            let parent = frame.record;
            let Some(kids) = frame.kids.clone() else {
                continue;
            };
            let child = self.kid(parent, &kids, index, &mut frame.nulls)?;
            if let Some(child) = child {
                stack.push(child);
            }
        }
        let leaves = self.leaves(root);
        if leaves == 0 && !self.allow_empty {
            return Err(self.refuse(self.holder(root), "no pages in the page tree"));
        }
        if self.past_hole {
            let warning = warning(
                self.reader.file(),
                BEYOND_GS,
                self.holder(root),
                "page tree: pages follow a node whose /Count counts a skipped /Kids item: they \
                 are numbered by the pages found",
            );
            self.reader.warn(warning);
        }
        Ok(())
    }

    /// The item `index` of the `/Kids` array of the node `parent`. A new node is a frame for the
    /// walk. `nulls` — the null items of the array met so far: under the gs reading a null item
    /// is skipped wherever it stands and every other item is read as in the array without the
    /// null items; the collector is told of each item read.
    fn kid(
        &mut self,
        parent: usize,
        kids: &Value,
        index: usize,
        nulls: &mut Nulls,
    ) -> Result<Option<Frame>, Error> {
        let at = self.holder(parent);
        // Repeated references are counted equally with the first ones: without repeats, there are
        // no more `/Kids` items than tree dictionaries.
        self.references += 1;
        if self.references > self.bound {
            return Err(limit(
                self.reader.file(),
                at,
                "too many /Kids items in the page tree with repeats",
            ));
        }
        // A repeat is recognized by number before reading: a node on the path is a cycle, otherwise
        // the same pages again.
        let raw = match kids.object() {
            Some(Object::Array(items)) => items.get(index).and_then(Object::as_ref_id),
            _ => None,
        };
        if let Some(id) = raw
            && let Some(&known) = self.by_id.get(&id)
        {
            nulls.passed();
            return self.repeat(parent, id, known);
        }
        // An object by reference is charged to the build budget after `type_of`, and only for a
        // node: the build parses a leaf object once and does not hold it. An item of a `/Kids`
        // that gs reads as no value (any node), in every reading: skipped as a null item.
        //
        let got = match self.reader.kids_item_or_unusable(kids, index, false)? {
            Ok(got) => got,
            Err(unusable) => {
                let text = unusable.text("/Kids item");
                if self.reader.gs_stop {
                    return Err(self.refuse(at, format!("{text}{STOP}")));
                }
                if !self.reader.gs_reading
                    && let Some(error) = self.reader.kids_item_refusal(kids, index)
                {
                    self.null_kids_refusals.push((parent, error));
                }
                let note = warning(
                    self.reader.file(),
                    GS_REPAIR,
                    at,
                    format!("{text}: the item is skipped"),
                );
                self.reader.warn(note);
                nulls.add(
                    index,
                    match unusable {
                        Unusable::Member(member, reference) => NullItem::Member(member, reference),
                        Unusable::Loop(object) => NullItem::Loop(object),
                    },
                );
                return Ok(None);
            }
        };
        //
        //
        let mut tail = "";
        if let Some(item) = self.reader.kids_null_item(&got, raw.is_none()) {
            if !self.reader.stops(item) {
                if !self.reader.gs_reading {
                    let error = match &got {
                        Got::Missing(target) => self.refuse(
                            at,
                            format!("/Kids item refers to a missing object {}", number(*target)),
                        ),
                        _ => self.refuse(at, "/Kids item is not a dictionary: null"),
                    };
                    self.null_kids_refusals.push((parent, error));
                }
                nulls.add(index, item);
                return Ok(None);
            }
            tail = STOP;
        }
        nulls.passed();
        let value = match got {
            Got::Found(value) => value,
            Got::Missing(target) => {
                return Err(self.refuse(
                    at,
                    format!(
                        "/Kids item refers to a missing object {}{tail}",
                        number(target)
                    ),
                ));
            }
            Got::Absent => return Err(self.refuse(at, "no /Kids item")),
        };
        // An item of a `/Kids` that refers to a reference chain: gs reads neither it nor the items
        // after it (any node).
        if let (Some(first), Some(end)) = (raw, value.id())
            && first != end
        {
            nulls.chained(index, first, end);
        }
        // An item that refers to a reference chain: a repeat is recognized by the object at
        // its end.
        if let (Some(_), Some(end)) = (raw, value.id())
            && raw != Some(end)
            && let Some(&known) = self.by_id.get(&end)
        {
            return self.repeat(parent, end, known);
        }
        let place = Some(value.holder());
        if value.stream().is_some() {
            return Err(self.refuse(place, "/Kids item is a stream, not a dictionary"));
        }
        if value.dict().is_none() {
            return Err(self.refuse(
                at,
                format!(
                    "/Kids item is not a dictionary: {}{tail}",
                    kind_of(value.object())
                ),
            ));
        }
        if value.id().is_none() {
            self.note(
                place,
                "direct dictionary in /Kids instead of an indirect reference (Table 29)",
            );
        }
        let kind = self.type_of(&value)?;
        if let (Some(id), Some(TypeName::Pages)) = (value.id(), kind) {
            self.reader.settle(id, value.parsed())?;
        }
        self.parent(&value, self.id(parent));
        let record = self.record(&value, kind == Some(TypeName::Pages));
        self.push_kid(parent, record);
        match kind {
            Some(TypeName::Page) => {
                self.kinds.push(Kind::Leaf);
                self.after_hole();
                Ok(None)
            }
            Some(TypeName::Pages) => {
                self.kinds.push(Kind::Node {
                    kids: Vec::new(),
                    count: Count::Int(0),
                    open: false,
                    leaves: 0,
                    skipped: false,
                    halted: false,
                    generation: false,
                });
                let frame = self.node(record, &value, false)?;
                Ok(Some(frame))
            }
            None => Err(self.refuse(place, "/Kids item has no /Type")),
            Some(TypeName::Other) => {
                Err(self.refuse(place, "/Kids item /Type is neither /Page nor /Pages"))
            }
        }
    }

    /// The item `id` of the node `parent` stands in the tree already as the entry `known`: a node
    /// on the path is a cycle, otherwise the same pages again.
    fn repeat(&mut self, parent: usize, id: ObjId, known: usize) -> Result<Option<Frame>, Error> {
        let at = self.holder(parent);
        if matches!(self.kinds.get(known), Some(Kind::Node { open: true, .. })) {
            return Err(self.refuse(
                at,
                format!("cycle in /Kids: node {} stands on its own path", number(id)),
            ));
        }
        if self.leaves(known) > 0 {
            self.after_hole();
        }
        self.note(
            Some(id),
            format!(
                "object {} stands in the page tree more than once",
                number(id)
            ),
        );
        self.push_kid(parent, known);
        Ok(None)
    }

    /// A page is found at this place: after a hole it has another number in gs, or none
    /// there. Remembered for the one note of the tree.
    fn after_hole(&mut self) {
        self.past_hole |= self.hole;
    }

    /// A child's `/Parent` is a reference to the parent by `/Kids` (Tables 29, 30); otherwise
    /// `pdf.page_tree`. Inheritance does not read `/Parent`.
    fn parent(&mut self, value: &Value, parent: Option<ObjId>) {
        let Some(parent) = parent else {
            return;
        };
        let place = Some(value.holder());
        match value.dict().and_then(|dict| dict.get(b"Parent")) {
            Some(Object::Ref(id)) if *id == parent => {}
            None => self.note(place, "page tree item has no /Parent"),
            Some(_) => self.note(
                place,
                format!(
                    "page tree item /Parent does not point to its node {}",
                    number(parent)
                ),
            ),
        }
    }

    fn push_kid(&mut self, parent: usize, kid: usize) {
        if let Some(Kind::Node { kids, .. }) = self.kinds.get_mut(parent) {
            kids.push(kid);
        }
    }

    fn leaves(&self, record: usize) -> usize {
        match self.kinds.get(record) {
            Some(Kind::Leaf) => 1,
            Some(Kind::Node { leaves, .. }) => *leaves,
            None => 0,
        }
    }

    /// The node is passed: the number of leaves with repeats and the comparison with `/Count`
    /// (Table 29). `own` — null items of the node's own `/Kids` array are skipped; `halted` — one
    /// of them is an item gs stops at; `generation` — one of them refers to a number in use with
    /// another generation. At and above a node with a skipped item a whole `/Count` at or above
    /// the leaves found is accepted: the surplus is pages the file counts and does not give.
    ///
    fn close(
        &mut self,
        record: usize,
        own: bool,
        halted: bool,
        generation: bool,
    ) -> Result<(), Error> {
        let place = self.holder(record);
        let (kids, count) = match self.kinds.get(record) {
            Some(Kind::Node { kids, count, .. }) => (kids.clone(), *count),
            _ => return Ok(()),
        };
        let mut leaves = 0usize;
        let mut skipped = own;
        let mut halted = halted;
        let mut generation = generation;
        for kid in kids {
            if let Some(Kind::Node {
                skipped: below,
                halted: stopped,
                generation: other,
                ..
            }) = self.kinds.get(kid)
            {
                skipped |= *below;
                halted |= *stopped;
                generation |= *other;
            }
            leaves = leaves.saturating_add(self.leaves(kid));
            if leaves > self.bound {
                return Err(limit(
                    self.reader.file(),
                    place,
                    "too many pages in the tree with repeats",
                ));
            }
        }
        if let Some(Kind::Node {
            open,
            leaves: slot,
            skipped: any,
            halted: stopped,
            generation: other,
            ..
        }) = self.kinds.get_mut(record)
        {
            *open = false;
            *slot = leaves;
            *any = skipped;
            *stopped = halted;
            *other = generation;
        }
        if skipped && !matches!(count, Count::Real(real) if real.fract() != 0.0) {
            // The `/Count` as a whole number of pages.
            let (whole, shown) = match count {
                Count::Int(count) => (usize::try_from(count).ok(), count.to_string()),
                Count::Real(count) if count >= 0.0 => (Some(count as usize), count.to_string()),
                Count::Real(count) => (None, count.to_string()),
            };
            if !whole.is_some_and(|whole| whole >= leaves) {
                return Err(self.refuse(
                    place,
                    format!(
                        "node /Count {shown} is below the number of its leaves {leaves} (a /Kids \
                         item is skipped at or below the node)"
                    ),
                ));
            }
            // The surplus is a hole in the gs numbering, unless items of another generation stand
            // in the subtree: gs reads those objects as pages (D5).
            self.hole |= halted && !generation && whole.is_some_and(|whole| whole > leaves);
            if matches!(count, Count::Real(_)) {
                self.note(place, "node /Count is real, not integer (Table 29)");
            }
            return Ok(());
        }
        match count {
            Count::Int(count) if i64::try_from(leaves).is_ok_and(|leaves| leaves == count) => {
                Ok(())
            }
            Count::Real(count) if count == leaves as f64 => {
                self.note(place, "node /Count is real, not integer (Table 29)");
                Ok(())
            }
            Count::Int(count) => Err(self.refuse(
                place,
                format!("node /Count {count} is not equal to the number of its leaves {leaves}"),
            )),
            Count::Real(_) => Err(self.refuse(
                place,
                format!("real node /Count is not equal to the number of its leaves {leaves}"),
            )),
        }
    }

    /// The chains of `record` over the chains `up`: a new link for each key the entry holds. The
    /// entry's MediaBox, CropBox and `/Rotate` are judged here, once per link: every reference
    /// of these keys is in `derefs`, nothing is read.
    fn link(
        &self,
        links: &mut Vec<Link>,
        derefs: &BTreeMap<ObjId, Deref>,
        up: [Option<usize>; 4],
        record: usize,
    ) -> [Option<usize>; 4] {
        let mut chains = up;
        let Some(own) = self.records.get(record) else {
            return chains;
        };
        for (key, chain) in chains.iter_mut().enumerate() {
            let raw = match own.attrs.get(key) {
                None | Some(Raw::Absent) => continue,
                Some(raw) => raw,
            };
            let index = links.len();
            let mut link = Link {
                record,
                up: *chain,
                held: None,
                null: false,
                missing: None,
                missed: 0,
            };
            if key != RESOURCES {
                let above = chain.and_then(|above| links.get(above)).copied();
                let (held, null, missing, missed) = above.map_or((None, false, None, 0), |above| {
                    (above.held, above.null, above.missing, above.missed)
                });
                match judge(raw, derefs) {
                    Some(Pass::Null) => {
                        link.held = held;
                        link.null = true;
                        link.missing = missing;
                        link.missed = missed;
                    }
                    Some(Pass::Missing(_)) => {
                        link.held = held;
                        link.null = null;
                        link.missing = Some(index);
                        link.missed = missed.saturating_add(1);
                    }
                    _ => link.held = Some(index),
                }
            }
            links.push(link);
            *chain = Some(index);
        }
        chains
    }

    /// The pages in walk order with repeats and the chains of their attributes along the `/Kids`
    /// path (§7.7.3.4), with their links. Nodes with repeats — at most `bound`.
    fn expand(
        &self,
        root: usize,
        derefs: &BTreeMap<ObjId, Deref>,
    ) -> Result<(Vec<PageEntry>, Vec<Link>), Error> {
        let mut pages = Vec::new();
        let mut links = Vec::new();
        let chains = self.link(&mut links, derefs, [None; 4], root);
        let mut stack = vec![(root, 0usize, chains)];
        let mut visits = 1usize;
        while let Some((record, next, chains)) = stack.last_mut() {
            let kid = match self.kinds.get(*record) {
                Some(Kind::Node { kids, .. }) => kids.get(*next).copied(),
                _ => None,
            };
            let Some(kid) = kid else {
                stack.pop();
                continue;
            };
            *next += 1;
            let up = *chains;
            match self.kinds.get(kid) {
                Some(Kind::Leaf) => {
                    let chains = self.link(&mut links, derefs, up, kid);
                    pages.push(PageEntry {
                        record: kid,
                        chains,
                        read: chains,
                        gives: [false; 4],
                    });
                }
                Some(Kind::Node { .. }) => {
                    visits += 1;
                    if visits > self.bound {
                        return Err(limit(
                            self.reader.file(),
                            self.holder(kid),
                            "too many page tree nodes with repeats",
                        ));
                    }
                    let chains = self.link(&mut links, derefs, up, kid);
                    stack.push((kid, 0, chains));
                }
                None => {}
            }
        }
        Ok((pages, links))
    }

    /// A page repeat: the inheritable attributes on all its paths are equal — one taken entry or
    /// equal raw values. The entry a path gives is the one its page takes, past passed entries.
    /// A difference is no refusal, in every reading: the page object and the attribute are
    /// returned, with one `pdf.gs_repair` each, and each occurrence of the object learns whether
    /// its own path gives a value.
    fn repeats(
        &mut self,
        pages: &mut [PageEntry],
        links: &[Link],
        derefs: &BTreeMap<ObjId, Deref>,
    ) -> Result<BTreeMap<usize, Repeat>, Error> {
        let mut given = Given::default();
        let mut first: BTreeMap<usize, usize> = BTreeMap::new();
        let mut repeats: BTreeMap<usize, Repeat> = BTreeMap::new();
        // Pairs of entries whose attribute was already compared and is equal: a huge value is not
        // compared anew on each repeat.
        let mut equal: BTreeSet<(usize, usize, usize)> = BTreeSet::new();
        for (index, page) in pages.iter().enumerate() {
            let Some(known) = first.get(&page.record).and_then(|&at| pages.get(at)) else {
                first.insert(page.record, index);
                continue;
            };
            for (key, name) in ATTRIBUTES.iter().enumerate() {
                if repeats
                    .get(&page.record)
                    .and_then(|repeat| repeat.keys.get(key))
                    .is_some_and(|differs| *differs)
                {
                    continue;
                }
                let chains = [known, page].map(|entry| entry.chains.get(key).copied().flatten());
                if key == RESOURCES && alike(links, chains) {
                    continue;
                }
                let [a, b] = if key == RESOURCES {
                    chains.map(|chain| self.resources(links, derefs, &mut given, chain))
                } else {
                    chains.map(|chain| held(links, chain))
                };
                let pair = match (a, b) {
                    (Some(x), Some(y)) => Some((key, x.min(y), x.max(y))),
                    _ => None,
                };
                if pair.is_some_and(|pair| equal.contains(&pair)) {
                    continue;
                }
                if !self.same(key, a, b) {
                    let place = self.holder(page.record);
                    let shown = place.map(number).unwrap_or_default();
                    let warning = warning(
                        self.reader.file(),
                        GS_REPAIR,
                        place,
                        format!(
                            "page tree: object {shown} stands more than once and /{name} differs \
                             on its paths: each occurrence takes the value of the first occurrence \
                             in the run whose path gives one"
                        ),
                    );
                    self.reader.warn(warning);
                    let repeat = repeats.entry(page.record).or_default();
                    if let Some(slot) = repeat.keys.get_mut(key) {
                        *slot = true;
                    }
                    continue;
                }
                if let Some(pair) = pair {
                    equal.insert(pair);
                }
            }
        }
        if repeats.is_empty() {
            return Ok(repeats);
        }
        // Whether each occurrence's own path gives a value, per attribute that differs.
        for (index, page) in pages.iter_mut().enumerate() {
            let Some(repeat) = repeats.get_mut(&page.record) else {
                continue;
            };
            repeat.occurrences.push(index);
            for (key, differs) in repeat.keys.iter().enumerate() {
                if !differs {
                    continue;
                }
                let chain = page.chains.get(key).copied().flatten();
                let gives = if key == RESOURCES {
                    self.resources(links, derefs, &mut given, chain).is_some()
                } else {
                    held(links, chain).is_some()
                };
                if let Some(slot) = page.gives.get_mut(key) {
                    *slot = gives;
                }
            }
        }
        Ok(repeats)
    }

    /// The entry the chain `chain` gives for `/Resources`, past passed entries, for `repeats`. Each
    /// link is walked once and each reference is read once, by `Reader::get`: from the build memory
    /// and against its budget.
    fn resources(
        &mut self,
        links: &[Link],
        derefs: &BTreeMap<ObjId, Deref>,
        given: &mut Given,
        chain: Option<usize>,
    ) -> Option<usize> {
        let mut walked = Vec::new();
        let mut found = None;
        let mut at = chain;
        while let Some(index) = at {
            if let Some(known) = given.links.get(&index) {
                found = *known;
                break;
            }
            let Some(link) = links.get(index) else {
                break;
            };
            walked.push(index);
            let raw = self
                .records
                .get(link.record)
                .and_then(|own| own.attrs.get(RESOURCES));
            let pass = match raw {
                None => Pass::Absent,
                Some(raw) => match (judge(raw, derefs), raw) {
                    (Some(pass), _) => pass,
                    (None, Raw::Value(Object::Ref(id))) => match given.read.get(id) {
                        Some(pass) => *pass,
                        None => {
                            // Past a reference chain: its end counts.
                            let pass = match self.reader.reach(*id, true) {
                                Ok(Reach::At(end, parsed)) => read_pass(end, Ok(parsed)),
                                _ => Pass::Holds,
                            };
                            given.read.insert(*id, pass);
                            pass
                        }
                    },
                    (None, _) => Pass::Holds,
                },
            };
            if pass == Pass::Holds {
                found = Some(link.record);
                break;
            }
            at = link.up;
        }
        for index in walked {
            given.links.insert(index, found);
        }
        found
    }

    fn same(&self, key: usize, a: Option<usize>, b: Option<usize>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) if a == b => true,
            (Some(a), Some(b)) => {
                let raw = |record: usize| self.records.get(record).and_then(|r| r.attrs.get(key));
                matches!((raw(a), raw(b)), (Some(Raw::Value(x)), Some(Raw::Value(y))) if x == y)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TypeName {
    Pages,
    Page,
    Other,
}

#[cfg(test)]
mod tests;
