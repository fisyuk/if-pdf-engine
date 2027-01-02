//! Reading of one step: dereferencing references, the warnings of the objects read, the place of
//! errors and warnings.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ifpdf_cos::{
    Body, Error, ErrorKind, File, ObjId, Object, Parsed, Repair, RepairKind, Store, Warning,
};

use crate::Read;
use crate::tree::{End, PassedLinks};
use crate::value::{Step, Value};

/// A value by key or index after dereferencing.
pub(crate) enum Got {
    /// There is no key.
    Absent,
    /// A reference to a missing or free object (§7.3.10).
    Missing(ObjId),
    Found(Value),
}

/// What a reference gives past a reference chain (ISO 32000-2 §7.3.10): the object at the chain's
/// end (the reference's own object when it is no chain) with its number, `None` for an undefined
/// one; or the object a loop comes back to.
pub(crate) enum Reach {
    At(ObjId, Option<Arc<Parsed>>),
    Loop(ObjId),
}

/// A value under the gs reading that Ghostscript reads as no value: a reference to a compressed
/// object that is a single reference, or to a reference chain that loops.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Unusable {
    /// The member, named by the reference itself, and the reference it holds.
    Member(ObjId, ObjId),
    /// The object the loop comes back to.
    Loop(ObjId),
}

impl Unusable {
    /// The start of its note and refusal: `what` names the key or item (D5).
    pub(crate) fn text(self, what: &str) -> String {
        match self {
            Unusable::Member(member, reference) => format!(
                "{what} refers to object {}, a compressed object that is a single reference to {}",
                number(member),
                number(reference)
            ),
            Unusable::Loop(at) => format!(
                "{what} refers to a reference chain that loops at object {}",
                number(at)
            ),
        }
    }
}

/// The end memo of reference chains of one document: every object on a walked path, whose value
/// is a reference, by where its chain ends. A loop is named as a fresh walk names it: each object
/// of the cycle by itself, each object before it by the first cycle object it reaches. Emptied by
/// every edit ([`crate::Document::batch`]) and on its rollback.
///
/// With it the memo of the `/Resources` entries above a link of the page tree: their references
/// are judged by the same objects.
#[derive(Debug, Default)]
pub(crate) struct Ends {
    chains: Mutex<BTreeMap<ObjId, End>>,
    passed: Mutex<PassedLinks>,
}

impl Ends {
    fn get(&self, id: ObjId) -> Option<End> {
        locked(&self.chains).get(&id).copied()
    }

    fn put(&self, entries: impl IntoIterator<Item = (ObjId, End)>) {
        locked(&self.chains).extend(entries);
    }

    /// The memo of the passed `/Resources` links.
    pub(crate) fn passed(&self) -> MutexGuard<'_, PassedLinks> {
        locked(&self.passed)
    }

    /// Forget every walk: the objects may have changed.
    pub(crate) fn clear(&self) {
        locked(&self.chains).clear();
        self.forget_links();
    }

    /// Forget the links: the page tree is another one.
    pub(crate) fn forget_links(&self) {
        *self.passed() = PassedLinks::default();
    }
}

/// The value behind `memo`, also after a panic in another thread: a memo holds whole entries only.
pub(crate) fn locked<T>(memo: &Mutex<T>) -> MutexGuard<'_, T> {
    memo.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A value where it lies: in its holder, or the whole object a reference led to. Nothing of it is
/// copied, however many references lead there.
pub(crate) enum Held<'v> {
    Here(&'v Object),
    Read(Arc<Parsed>),
}

impl Held<'_> {
    /// The value; a stream is none: null.
    pub(crate) fn object(&self) -> &Object {
        match self {
            Held::Here(object) => object,
            Held::Read(parsed) => match &parsed.body {
                Body::Object(object) => object,
                Body::Stream(_) => &Object::Null,
            },
        }
    }
}

/// The object at the end of a reference chain: its number, and `None` for an undefined one.
type Ended = (ObjId, Option<Arc<Parsed>>);

/// The number of the object [`reach_in`] gives, with its errors; a heavy one is not read.
pub(crate) fn end_in(
    store: &Store,
    ends: &Ends,
    id: ObjId,
    place: Option<ObjId>,
    what: &str,
) -> Result<ObjId, Error> {
    match Reader::new(store, None, ends).end(id)? {
        End::At(end) => Ok(end),
        End::Loop(at) => Err(loop_refusal(store, place, what, at)),
    }
}

/// The object by the reference `id` in `store` past a reference chain (ISO 32000-2 §7.3.10),
/// walked with the memo `ends`: the end's number and its object, `None` for an undefined one; a
/// chain that loops refuses in `place`, naming `what`.
pub(crate) fn reach_in(
    store: &Store,
    ends: &Ends,
    id: ObjId,
    place: Option<ObjId>,
    what: &str,
) -> Result<(ObjId, Option<Arc<Parsed>>), Error> {
    let mut reader = Reader::new(store, None, ends);
    match reader.reach(id, false)? {
        Reach::At(end, parsed) => Ok((end, parsed)),
        Reach::Loop(at) => Err(loop_refusal(store, place, what, at)),
    }
}

/// The refusal of a reference chain that loops at the object `at` (ISO 32000-2 §7.3.10): `what`
/// names the key or item, `place` the object that holds it.
///
/// The error is `Malformed` with object `place` and offset `file.offset_of(place)` (see
/// [`Store::offset_of`]), and the text `{what} refers to a reference chain that loops at object
/// N G`, where `N G` is the [`Display`](std::fmt::Display) of `at`. Pass the store of the document
/// that holds `place` ([`Document::store`](crate::Document::store), or
/// [`Batch::store`](crate::Batch::store) inside a batch).
pub fn loop_refusal(file: &Store, place: Option<ObjId>, what: &str, at: ObjId) -> Error {
    malformed(
        file,
        place,
        format!(
            "{what} refers to a reference chain that loops at object {}",
            number(at)
        ),
    )
}

/// The warning code of a reference to an undefined object read as null.
pub(crate) const MISSING_OBJECT: &str = "pdf.missing_object";

/// The tail of a `pdf.missing_object` text where the key then counts as absent.
pub(crate) const ABSENT: &str = ", the key is absent";

/// The tail where a null item is skipped (N3).
pub(crate) const SKIPPED: &str = ", the item is skipped";

/// The warning code of a kind read as Ghostscript reads it.
pub(crate) const GS_REPAIR: &str = "pdf.gs_repair";

/// The warning code of a kind read by the standard where Ghostscript reads it otherwise.
pub(crate) const BY_STANDARD: &str = "pdf.by_standard";

/// The warning code of damaged input read past the place where Ghostscript stops
/// reading.
pub(crate) const BEYOND_GS: &str = "pdf.beyond_gs";

/// The tail of a refusal of a null item under the stop variant of the gs reading, and of every
/// refusal of that variant; exported as [`crate::GS_STOP`].
pub const STOP: &str = "; under -dPDFSTOPONERROR reading stops here";

/// The tail of the drawn note of a fault where gs ends the page content under the stop variant
/// (inside a text object of the page or of a form XObject, or in a Type 3 glyph procedure);
/// exported as [`crate::GS_CUT`].
pub const CUT: &str = "; under -dPDFSTOPONERROR the page ends here";

/// A null item of an array: a direct `null` or a reference to an undefined object, null by
/// §7.3.10.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NullItem {
    /// A direct `null`.
    Direct,
    /// A reference to a number that has a cross-reference entry and no object: a free entry or a
    /// lost member of an object stream.
    Lost(ObjId),
    /// A reference to a number with no cross-reference entry.
    Unlisted(ObjId),
    /// A reference to a number in use with another generation.
    Generation(ObjId),
    /// Under the gs reading, an item of the root's `/Kids` or of `/Contents` that refers to a
    /// compressed object that is a single reference: the member and its reference.
    Member(ObjId, ObjId),
    /// Under the gs reading, an item of the root's `/Kids` that refers to a reference chain that
    /// loops at this object.
    Loop(ObjId),
    /// A reference to a number with an in-use cross-reference entry above `/Size`: missing by ISO
    /// 32000-2 Table 15, where Ghostscript reads the object.
    AboveSize(ObjId),
    /// An item of a `/Kids` that is no null and gives no page.
    Odd(Odd),
}

/// What a skipped `/Kids` item is that is no null: Ghostscript reads neither it nor the items after
/// it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Odd {
    /// A value of this kind, neither a dictionary nor a stream.
    Kind(&'static str),
    /// A dictionary or a stream (the word) without a `/Type` name.
    NoType(&'static str),
    /// An object that does not read, where [`Reader::unread`] lets it go.
    Unread(ObjId),
    /// A node that stands on its own path.
    Cycle(ObjId),
}

impl Odd {
    /// The kind for the note of the array.
    fn text(self) -> String {
        match self {
            Odd::Kind(kind) => String::from(kind),
            Odd::NoType(what) => format!("a {what} without a /Type name"),
            Odd::Unread(id) => format!("object {}, which does not read", number(id)),
            Odd::Cycle(id) => format!("a cycle, node {} stands on its own path", number(id)),
        }
    }
}

//
//
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Defect {
    /// A skipped `/Kids` item.
    Item,
    /// A `/Count` that does not fit.
    Count,
    /// A `/Kids` that is no array.
    Kids,
    /// The `/Type` of a page tree entry.
    Type,
    /// A page or node that is a stream.
    Stream,
    /// A tree without pages.
    Empty,
    /// The `/Type` of the catalog.
    Catalog,
    /// The trailer `/Info`.
    Info,
    /// The catalog's `/OutputIntents`.
    OutputIntents,
    /// The catalog's `/Version`.
    Version,
}

/// A defect the open view went past, with the refusal it had.
#[derive(Clone, Debug)]
pub(crate) struct Refusal {
    pub(crate) object: Option<ObjId>,
    pub(crate) defect: Defect,
    pub(crate) error: Error,
}

impl NullItem {
    fn target(self) -> Option<ObjId> {
        match self {
            NullItem::Direct | NullItem::Member(..) | NullItem::Loop(_) | NullItem::Odd(_) => None,
            NullItem::Lost(id)
            | NullItem::Unlisted(id)
            | NullItem::Generation(id)
            | NullItem::AboveSize(id) => Some(id),
        }
    }
}

/// A count of items and the index of the first of them.
#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    count: usize,
    first: Option<usize>,
}

impl Tally {
    fn add(&mut self, index: usize) {
        self.count += 1;
        self.first = Some(self.first.map_or(index, |first| first.min(index)));
    }

    fn join(&mut self, other: Tally) {
        self.count += other.count;
        self.first = match (self.first, other.first) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
}

/// The null items of one array read under the gs reading: counted item by item, written as at
/// most one note of each code at the end of the read, so a file cannot buy notes by items. In
/// `/Contents` and `/Kids` the items after a null item are read although gs reads none of them:
/// the note of such an array is `pdf.beyond_gs`, not `pdf.gs_repair`.
#[derive(Debug)]
pub(crate) struct Nulls {
    /// The array in the texts: "/Annots".
    array: &'static str,
    /// The first null item of any shape.
    first: Option<(usize, NullItem)>,
    /// The items read as gs reads them.
    as_gs: Tally,
    /// The items that refer to a number in use with another generation, read by the standard.
    generation: Tally,
    /// The items that refer to a number above `/Size`, missing by the standard, and the target
    /// of the first.
    above: Tally,
    above_target: Option<ObjId>,
    /// `/AS`: the items that refer to a number with no cross-reference entry and stand before a
    /// later entry, read by the standard.
    unlisted: Tally,
    /// `/AS`: such items with no later entry met so far.
    pending: Tally,
    /// The references to undefined objects and the target of the first.
    missing: usize,
    target: Option<ObjId>,
    /// `/AS`: gs applies no entry after an item with no cross-reference entry.
    stops_gs: bool,
    /// `/Contents` and `/Kids`: gs reads no item after a null item of `as_gs`, the engine does.
    beyond: bool,
    /// The items gs reads as no value: skipped, their notes written by the caller.
    unusable: Tally,
    /// The items of `/Kids` that are no null and give no page, and the first.
    odd: Tally,
    odd_first: Option<(usize, Odd)>,
    /// The items that refer to a reference chain: the first one's index, the object it names and
    /// the object at the end.
    chains: Tally,
    chain: Option<(usize, ObjId, ObjId)>,
    /// In such an array an item that is not a null item stood after the first item of `as_gs`.
    past: bool,
    /// The indices of the null items, in the order met: `/Kids` records them for
    /// `Document::drop_null_kids`.
    skipped: Vec<usize>,
}

impl Nulls {
    pub(crate) fn new(array: &'static str) -> Nulls {
        Nulls {
            array,
            first: None,
            as_gs: Tally::default(),
            generation: Tally::default(),
            above: Tally::default(),
            above_target: None,
            unlisted: Tally::default(),
            pending: Tally::default(),
            missing: 0,
            target: None,
            stops_gs: false,
            beyond: false,
            past: false,
            unusable: Tally::default(),
            odd: Tally::default(),
            odd_first: None,
            chains: Tally::default(),
            chain: None,
            skipped: Vec::new(),
        }
    }

    /// The `/Contents` and `/Kids` collector: the items after a null item are read, where gs
    /// reads none of them.
    pub(crate) fn read_past(array: &'static str) -> Nulls {
        Nulls {
            beyond: true,
            ..Nulls::new(array)
        }
    }

    /// The `/AS` collector: an item with no cross-reference entry followed by an entry is read by
    /// the standard.
    pub(crate) fn of_as() -> Nulls {
        Nulls {
            stops_gs: true,
            ..Nulls::new("/AS")
        }
    }

    /// The null item at `index`.
    pub(crate) fn add(&mut self, index: usize, item: NullItem) {
        if self.first.is_none() {
            self.first = Some((index, item));
        }
        self.skipped.push(index);
        if let Some(target) = item.target() {
            self.missing += 1;
            self.target.get_or_insert(target);
        }
        match item {
            NullItem::Member(..) | NullItem::Loop(_) => self.unusable.add(index),
            NullItem::Odd(odd) => {
                self.odd_first.get_or_insert((index, odd));
                self.odd.add(index);
            }
            // gs reads the object by its number in each of the five arrays.
            NullItem::Generation(_) => self.generation.add(index),
            // gs reads the object above `/Size` and never stops on it.
            NullItem::AboveSize(target) => {
                self.above_target.get_or_insert(target);
                self.above.add(index);
            }
            NullItem::Unlisted(_) if self.stops_gs => self.pending.add(index),
            _ => self.as_gs.add(index),
        }
    }

    /// An item that is not a null item stands at this place: the `/AS` items waiting for a later
    /// entry have one.
    pub(crate) fn followed(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        self.unlisted.join(pending);
    }

    /// An item that is not a null item is read at this place of a `/Contents` or `/Kids` array.
    /// After a null item gs stops at, the array is read beyond gs. An item of another generation
    /// is not such an item: gs reads its object and goes on.
    pub(crate) fn passed(&mut self) {
        self.past |= self.beyond && self.halts_gs();
    }

    /// The item at `index` refers to the object `first`, whose value is a reference, and is read
    /// at the chain's end `end`: the note of the array names the first such item.
    pub(crate) fn chained(&mut self, index: usize, first: ObjId, end: ObjId) {
        if self.chain.is_none() {
            self.chain = Some((index, first, end));
        }
        self.chains.add(index);
    }

    /// The first null item met: its index and shape.
    pub(crate) fn first(&self) -> Option<(usize, NullItem)> {
        self.first
    }

    /// A null item gs stops at was met: any shape but a number in use with another generation or
    /// above `/Size`.
    pub(crate) fn halts_gs(&self) -> bool {
        self.as_gs.first.is_some() || self.unusable.first.is_some() || self.odd.first.is_some()
    }

    /// A null item that refers to a number in use with another generation was met: gs reads its
    /// object as a page, so the `/Count` it explains is no hole.
    pub(crate) fn of_generation(&self) -> bool {
        self.generation.first.is_some()
    }

    /// The indices of the null items met, in the order met; the list is left empty.
    pub(crate) fn take_skipped(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.skipped)
    }

    /// The references of the array to objects the file does not have, with the one note
    /// [`Nulls::finish`] gives for them in `object`; `None` where there is none.
    pub(crate) fn absent(&self, file: &Store, object: Option<ObjId>) -> Option<AbsentItems> {
        let first = self.target?;
        let tail = match self.missing - 1 {
            0 => String::from(SKIPPED),
            1 => format!("{SKIPPED}; 1 more item of the array refers to a missing object"),
            more => format!("{SKIPPED}; {more} more items of the array refer to missing objects"),
        };
        Some(AbsentItems {
            count: self.missing,
            first,
            note: missing_note(file, object, &format!("{} item", self.array), first, &tail),
        })
    }

    /// The notes of the array read, in `object`: one `pdf.missing_object`, one `pdf.by_standard`
    /// per cause, and one `pdf.gs_repair` or, where an item was read after a null item gs stops
    /// at, one `pdf.beyond_gs` in its place. `gs_text` gives the `pdf.gs_repair` text from the
    /// count and the first index; `None` — the text of a skip.
    pub(crate) fn finish(
        mut self,
        reader: &mut Reader<'_>,
        object: Option<ObjId>,
        gs_text: Option<&dyn Fn(usize, usize) -> String>,
    ) {
        let file = reader.file();
        let array = self.array;
        // The items still waiting stand before no entry: gs agrees on them.
        let pending = std::mem::take(&mut self.pending);
        self.as_gs.join(pending);
        if let Some(absent) = self.absent(file, object) {
            reader.warn(absent.note);
        }
        if let Some(first) = self.generation.first {
            let items = match self.generation.count {
                1 => String::from("1 item refers"),
                count => format!("{count} items refer"),
            };
            reader.warn(warning(
                file,
                BY_STANDARD,
                object,
                format!(
                    "standard: {array}: {items} to an object number in use with another \
                     generation, the first at index {first}: null (ISO 32000-2 §7.3.10), skipped"
                ),
            ));
        }
        if let Some(first) = self.above.first {
            let items = match self.above.count {
                1 => String::from("1 item refers"),
                count => format!("{count} items refer"),
            };
            // The first item is a compressed object of an object stream above `/Size`, its
            // own number below it.
            let stream = self.above_target.and_then(|target| {
                file.file()
                    .and_then(|source| source.above_size_stream(target.num))
            });
            let text = match stream {
                Some(stream) => format!(
                    "standard: {array}: {items} to an object above /Size or in an object stream \
                     above it, the first at index {first} (object stream {stream}): missing \
                     (ISO 32000-2 Table 15), skipped"
                ),
                None => format!(
                    "standard: {array}: {items} to an object number above /Size, the first at \
                     index {first}: missing (ISO 32000-2 Table 15), skipped"
                ),
            };
            reader.warn(warning(file, BY_STANDARD, object, text));
        }
        if let Some(first) = self.unlisted.first {
            reader.warn(warning(
                file,
                BY_STANDARD,
                object,
                format!(
                    "standard: {array} item {first} refers to a number with no cross-reference \
                     entry: null (ISO 32000-2 §7.3.10), the later entries apply"
                ),
            ));
        }
        if let Some((index, first, end)) = self.chain {
            // Noted for the arrays where gs reads otherwise (`docs/guide/compatibility.md`).
            let noted = matches!(array, "/Kids" | "/Contents");
            let more = match self.chains.count - 1 {
                0 => String::new(),
                1 => String::from("; 1 more item refers to a reference chain"),
                more => format!("; {more} more items refer to reference chains"),
            };
            if noted {
                reader.warn(warning(
                    file,
                    BY_STANDARD,
                    object,
                    format!(
                        "standard: {array} item {index} refers to object {}, whose value is a \
                         reference: the value is object {} at the chain's end (§7.3.10){more}",
                        number(first),
                        number(end)
                    ),
                ));
            }
        }
        // Where an item of the array is no null, the kind of the first is named.
        let kind = |first: usize| match self.odd_first {
            Some((index, odd)) if index == first => format!(": {}", odd.text()),
            Some(_) => String::from(": null"),
            None => String::new(),
        };
        let mut halted = self.as_gs;
        halted.join(self.unusable);
        halted.join(self.odd);
        if self.past
            && let Some(first) = halted.first
        {
            let items = match (self.unusable.count + self.odd.count, halted.count) {
                (0, count) => null_items(count),
                (_, count) => items(count),
            };
            // An unusable item has its own note.
            let kind = match self.unusable.first {
                Some(index) if index == first => String::new(),
                _ => kind(first),
            };
            reader.warn(warning(
                file,
                BEYOND_GS,
                object,
                format!(
                    "{array}: {items} skipped, the first at index {first}{kind}; the items after \
                     it are read"
                ),
            ));
            return;
        }
        let mut repaired = self.as_gs;
        repaired.join(self.odd);
        if let Some(first) = repaired.first {
            let count = repaired.count;
            let text = match (gs_text, self.odd.count) {
                (Some(text), _) => text(count, first),
                (None, 0) => format!(
                    "{array}: {} skipped, the first at index {first}",
                    null_items(count)
                ),
                (None, _) => format!(
                    "{array}: {} skipped, the first at index {first}{}",
                    items(count),
                    kind(first)
                ),
            };
            reader.warn(warning(file, GS_REPAIR, object, text));
        }
    }
}

/// The items of an array that refer to an object the file does not have ([`Nulls::absent`]).
pub(crate) struct AbsentItems {
    pub(crate) count: usize,
    /// The object the first of them refers to.
    pub(crate) first: ObjId,
    /// The one note of them all.
    pub(crate) note: Warning,
}

/// The `pdf.missing_object` of [`Reader::missing`].
pub(crate) fn missing_note(
    file: &Store,
    object: Option<ObjId>,
    what: &str,
    target: ObjId,
    tail: &str,
) -> Warning {
    warning(
        file,
        MISSING_OBJECT,
        object,
        format!(
            "{what} refers to a missing object {}: null (§7.3.10){tail}",
            number(target)
        ),
    )
}

/// "1 item" or "N items".
fn items(count: usize) -> String {
    match count {
        1 => String::from("1 item"),
        count => format!("{count} items"),
    }
}

/// "1 null item" or "N null items".
pub(crate) fn null_items(count: usize) -> String {
    match count {
        1 => String::from("1 null item"),
        count => format!("{count} null items"),
    }
}

/// The context of one step. At open it collects the numbers of the objects read; a lazy step skips
/// the warnings of the objects read at open.
pub(crate) struct Reader<'d> {
    file: &'d Store,
    skip: Option<&'d BTreeSet<ObjId>>,
    /// The gs reading of the document: the null items of the five arrays are read as Ghostscript
    /// reads them. Off — every such item but a `/Kids` one, which every reading reads so, is a
    /// refusal.
    pub(crate) gs_reading: bool,
    /// The stop variant of the gs reading.
    pub(crate) gs_stop: bool,
    pub(crate) seen: BTreeSet<ObjId>,
    pub(crate) warnings: Vec<Warning>,
    /// The step's own warnings: a repeat is looked up in a set, not by scanning `warnings` — the
    /// check is not quadratic in their number. The order is set by `warnings`.
    own: BTreeSet<OwnKey>,
    /// The open view build: memory and budget. For lazy steps — `None`.
    build: Option<Build>,
    /// The document's end memo of reference chains.
    ends: &'d Ends,
    /// The objects of the reference chains this step walked, the ends included: the open view
    /// watches their numbers.
    pub(crate) chained: BTreeSet<ObjId>,
    //
    //
    pub(crate) refusals: Vec<Refusal>,
}

/// What tells one own warning of a step from another.
type OwnKey = (&'static str, String, Option<ObjId>, Option<usize>);

fn own_key(warning: &Warning) -> OwnKey {
    (
        warning.code,
        warning.text.clone(),
        warning.object,
        warning.offset,
    )
}

/// The state of the open view build, or of a call with a budget of its own ([`Reader::counting`]).
/// The memory holds the `Arc` of each object read within the budget, except the objects of leaf
/// pages, until the end of the build: a repeat of a number — the same `Arc` without `File::get`, at
/// any `cache_items`. The budget is the sum of `Parsed::items` of each logical read that returned
/// an object, from memory, cache or with a parse; the limit is `Limits::open_items`.
///
struct Build {
    memo: BTreeMap<ObjId, Arc<Parsed>>,
    used: usize,
    limit: usize,
    /// Whose reads the budget bounds and the name of the limit, for the text of the overflow.
    over: (&'static str, &'static str),
    /// The first overflow: the caller may have swallowed the error (`tree::derefs`), the build will
    /// return it anyway. After it the build reads nothing more: each read is this same overflow.
    ///
    overflow: Option<Error>,
}

impl<'d> Reader<'d> {
    pub(crate) fn new(file: &'d Store, skip: Option<&'d BTreeSet<ObjId>>, ends: &'d Ends) -> Self {
        Self {
            file,
            skip,
            gs_reading: false,
            gs_stop: false,
            seen: BTreeSet::new(),
            warnings: Vec::new(),
            own: BTreeSet::new(),
            build: None,
            ends,
            chained: BTreeSet::new(),
            refusals: Vec::new(),
        }
    }

    /// The open view build context: the build memory and the budget `limit`.
    pub(crate) fn building(file: &'d Store, limit: usize, ends: &'d Ends) -> Self {
        Self::new(file, None, ends).counting(limit, ("document view", "Limits::open_items"))
    }

    /// This context with a memory and the budget `limit` of its own; `over` names in the text of
    /// the overflow whose reads they are and the limit.
    pub(crate) fn counting(self, limit: usize, over: (&'static str, &'static str)) -> Self {
        Self {
            build: Some(Build {
                memo: BTreeMap::new(),
                used: 0,
                limit,
                over,
                overflow: None,
            }),
            ..self
        }
    }

    /// The first overflow of the build budget, if any.
    pub(crate) fn take_overflow(&mut self) -> Option<Error> {
        self.build.as_mut().and_then(|build| build.overflow.take())
    }

    /// A context of the same document for a walk whose warnings are not given.
    pub(crate) fn aside(&self) -> Self {
        Self::new(self.file, self.skip, self.ends)
    }

    /// The document change layer: reading is as `File`'s, with edits.
    pub(crate) fn file(&self) -> &'d Store {
        self.file
    }

    pub(crate) fn ends(&self) -> &'d Ends {
        self.ends
    }

    /// `Store::get`; the value warnings — once per object per step. In an open view build — from
    /// its memory and counted against its budget.
    pub(crate) fn get(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        let parsed = self.load(id)?;
        if let Some(parsed) = &parsed {
            self.settle(id, parsed)?;
        }
        Ok(parsed)
    }

    /// A read without charging: the build memory, then `Store::get`; warnings as for `get`. Charged
    /// later by `settle` — or by no one, if it is a leaf object. After the build budget overflow —
    /// at once it, without reading: a swallowed error does not let reading and holding go on.
    ///
    fn load(&mut self, id: ObjId) -> Result<Option<Arc<Parsed>>, Error> {
        if let Some(overflow) = self.build.as_ref().and_then(|build| build.overflow.clone()) {
            return Err(overflow);
        }
        let memo = self.build.as_ref().and_then(|build| build.memo.get(&id));
        let parsed = match memo {
            Some(parsed) => Some(parsed.clone()),
            None => self.file.get(id)?,
        };
        if let Some(parsed) = &parsed {
            let skipped = self.skip.is_some_and(|skip| skip.contains(&id));
            if !skipped && self.seen.insert(id) {
                self.warnings.extend(parsed.warnings.iter().cloned());
            }
        }
        Ok(parsed)
    }

    /// Charge a logical read to the build budget and remember the object in its memory, if the sum
    /// is within the limit. A sum beyond the limit — `Limit`, the object is not remembered; the
    /// first overflow is remembered. Outside a build — nothing.
    pub(crate) fn settle(&mut self, id: ObjId, parsed: &Arc<Parsed>) -> Result<(), Error> {
        self.charge(parsed.items, Some(id))?;
        if let Some(build) = &mut self.build {
            build.memo.entry(id).or_insert_with(|| parsed.clone());
        }
        Ok(())
    }

    /// Charge `items` to the build budget; beyond the limit `Limit` in `object`, the first one
    /// remembered. Outside a build — nothing.
    pub(crate) fn charge(&mut self, items: usize, object: Option<ObjId>) -> Result<(), Error> {
        let Some(build) = &mut self.build else {
            return Ok(());
        };
        build.used = build.used.saturating_add(items);
        if build.used <= build.limit {
            return Ok(());
        }
        let (whose, name) = build.over;
        let error = limit(
            self.file,
            object,
            format!(
                "{whose} read more than {} object items ({name})",
                build.limit
            ),
        );
        if build.overflow.is_none() {
            build.overflow = Some(error.clone());
        }
        Err(error)
    }

    /// An indirect object as a value.
    pub(crate) fn value(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        Ok(self.get(id)?.map(|parsed| Value::whole(parsed, id)))
    }

    /// A reference is dereferenced past a reference chain, a direct value is taken along the path
    /// without a copy. `raw` — `None` if there is no value; `Some(Some(id))` for a reference.
    /// `settle` — charge the object at the chain's end at once. A chain that loops refuses in
    /// `place`, `what` naming the key or item (D4).
    fn follow(
        &mut self,
        raw: Option<Option<ObjId>>,
        direct: impl FnOnce() -> Value,
        settle: bool,
        place: Option<ObjId>,
        what: &dyn Fn() -> String,
    ) -> Result<Got, Error> {
        match raw {
            None => Ok(Got::Absent),
            Some(Some(id)) => self.chain(id, settle, place, &what()),
            Some(None) => Ok(Got::Found(direct())),
        }
    }

    /// What the reference `id` gives past a reference chain: the object read; if its value is a
    /// reference, the end of its chain by the document's end memo, walked once per document.
    /// `settle` — charge the end at once; every link of a walk is charged in a build.
    pub(crate) fn reach(&mut self, id: ObjId, settle: bool) -> Result<Reach, Error> {
        let Some(parsed) = self.load(id)? else {
            return Ok(Reach::At(id, None));
        };
        let Body::Object(Object::Ref(next)) = &parsed.body else {
            if settle {
                self.settle(id, &parsed)?;
            }
            return Ok(Reach::At(id, Some(parsed)));
        };
        let next = *next;
        self.settle(id, &parsed)?;
        self.chained.insert(id);
        match self.walk(id, next)? {
            End::Loop(at) => Ok(Reach::Loop(at)),
            End::At(end) => {
                self.chained.insert(end);
                let parsed = if settle {
                    self.get(end)?
                } else {
                    self.load(end)?
                };
                Ok(Reach::At(end, parsed))
            }
        }
    }

    /// Where [`Reader::reach`] of `id` ends, without the read of a heavy object
    /// ([`Store::heavy`]). Any other end is read, as its failure is the answer.
    pub(crate) fn end(&mut self, id: ObjId) -> Result<End, Error> {
        if self.file.heavy(id) {
            return Ok(End::At(id));
        }
        let next = match self.load(id)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(Object::Ref(next))) => *next,
            _ => return Ok(End::At(id)),
        };
        let end = self.walk(id, next)?;
        if let End::At(end) = end
            && !self.file.heavy(end)
        {
            self.load(end)?;
        }
        Ok(end)
    }

    /// The object at the end of the chain of `id`, `None` in the pair for an undefined one; `None`
    /// for a chain that loops and for a heavy end, which is not read: it is no null.
    pub(crate) fn light(&mut self, id: ObjId) -> Result<Option<Ended>, Error> {
        if self.file.heavy(id) {
            return Ok(None);
        }
        let parsed = self.load(id)?;
        let Some(Body::Object(Object::Ref(next))) = parsed.as_deref().map(|parsed| &parsed.body)
        else {
            return Ok(Some((id, parsed)));
        };
        match self.walk(id, *next)? {
            End::At(end) if !self.file.heavy(end) => Ok(Some((end, self.load(end)?))),
            _ => Ok(None),
        }
    }

    /// The end of the chain of `start`, whose value is the reference `next`: from the end memo,
    /// else walked link by link up to an object in the memo, an object whose value is no
    /// reference, an undefined one, one whose read fails or one met a second time; every object of
    /// the path is then in the memo.
    fn walk(&mut self, start: ObjId, next: ObjId) -> Result<End, Error> {
        if let Some(end) = self.ends.get(start) {
            return Ok(end);
        }
        let mut path = vec![start];
        let mut places = BTreeMap::from([(start, 0usize)]);
        let mut at = next;
        let end = loop {
            if let Some(end) = self.ends.get(at) {
                break end;
            }
            if let Some(&first) = places.get(&at) {
                // A cycle: its objects name themselves, the objects before it its first one.
                let entries = path.iter().enumerate().map(|(index, id)| {
                    let named = if index < first { at } else { *id };
                    (*id, End::Loop(named))
                });
                self.ends.put(entries.collect::<Vec<_>>());
                return Ok(End::Loop(if first == 0 { start } else { at }));
            }
            // A heavy object is no reference; the callers that need it read it.
            if self.file.heavy(at) {
                break End::At(at);
            }
            let parsed = match self.load(at) {
                Ok(parsed) => parsed,
                // A build budget overflow says nothing of the object: no memo.
                Err(error) if self.build.as_ref().is_some_and(|b| b.overflow.is_some()) => {
                    return Err(error);
                }
                // The read of the end refuses again, for every caller.
                Err(_) => break End::At(at),
            };
            match parsed.as_deref().map(|parsed| &parsed.body) {
                Some(Body::Object(Object::Ref(link))) => {
                    let link = *link;
                    if let Some(parsed) = &parsed {
                        self.settle(at, parsed)?;
                    }
                    self.chained.insert(at);
                    places.insert(at, path.len());
                    path.push(at);
                    at = link;
                }
                _ => break End::At(at),
            }
        };
        self.ends
            .put(path.into_iter().map(|id| (id, end)).collect::<Vec<_>>());
        Ok(end)
    }

    /// The value of a key of the dictionary (or stream dictionary) `base`, past a reference chain.
    pub(crate) fn key(&mut self, base: &Value, key: &[u8]) -> Result<Got, Error> {
        let raw = base
            .dict()
            .and_then(|dict| dict.get(key))
            .map(Object::as_ref_id);
        let what = || format!("/{}", String::from_utf8_lossy(key));
        self.follow(
            raw,
            || base.child(Step::key(base.dict(), key)),
            true,
            Some(base.holder()),
            &what,
        )
    }

    /// The object by the reference `id`, past a reference chain, charged; `what` names the key or
    /// item in the refusal of a loop, held by `place`.
    pub(crate) fn reference(
        &mut self,
        id: ObjId,
        place: Option<ObjId>,
        what: &str,
    ) -> Result<Got, Error> {
        self.chain(id, true, place, what)
    }

    /// [`Reader::reach`] as a value; a loop refuses (D4).
    fn chain(
        &mut self,
        id: ObjId,
        settle: bool,
        place: Option<ObjId>,
        what: &str,
    ) -> Result<Got, Error> {
        Ok(match self.reach(id, settle)? {
            Reach::At(end, Some(parsed)) => Got::Found(Value::whole(parsed, end)),
            Reach::At(end, None) => Got::Missing(end),
            Reach::Loop(at) => return Err(loop_refusal(self.file, place, what, at)),
        })
    }

    /// An item of the array `base`.
    pub(crate) fn item(&mut self, base: &Value, index: usize) -> Result<Got, Error> {
        self.element(base, index, true)
    }

    //
    //
    pub(crate) fn kids_item_refusal(&mut self, base: &Value, index: usize) -> Option<Error> {
        self.element(base, index, false).err()
    }

    fn element(&mut self, base: &Value, index: usize, settle: bool) -> Result<Got, Error> {
        let raw = match base.object() {
            Some(Object::Array(items)) => items.get(index).map(Object::as_ref_id),
            _ => None,
        };
        let what = || String::from("an array item");
        self.follow(
            raw,
            || base.child(Step::Index(index)),
            settle,
            Some(base.holder()),
            &what,
        )
    }

    //
    //
    //
    pub(crate) fn tolerate(
        &mut self,
        object: Option<ObjId>,
        defect: Defect,
        mut error: Error,
    ) -> Result<(), Error> {
        if self.gs_stop {
            error.message.push_str(STOP);
            return Err(error);
        }
        self.remember(object, defect, error);
        Ok(())
    }

    /// [`Reader::tolerate`] of a defect the stop variant goes past too.
    pub(crate) fn remember(&mut self, object: Option<ObjId>, defect: Defect, error: Error) {
        if !self.gs_reading {
            self.refusals.push(Refusal {
                object,
                defect,
                error,
            });
        }
    }

    /// The error of an object that does not read, where the reading may go on without the object:
    /// only with the repair kinds `body` or `objstm`, since the loss of an object stays behind
    /// `--repair`. Otherwise, and for a limit, an encryption or a feature that is not supported,
    /// the error is given back as the refusal.
    pub(crate) fn unread(&self, error: Error) -> Result<Error, Error> {
        let repair = self.file.file().map_or(Repair::off(), File::repair);
        let lets = repair.contains(RepairKind::Body) || repair.contains(RepairKind::Objstm);
        if lets && error.kind == ErrorKind::Malformed {
            Ok(error)
        } else {
            Err(error)
        }
    }

    /// Its own warning; a repeat of the same one — once per step.
    pub(crate) fn warn(&mut self, warning: Warning) {
        if self.own.insert(own_key(&warning)) {
            self.warnings.push(warning);
        }
    }

    /// The place of the next warning, for [`Reader::warn_at`].
    pub(crate) fn mark(&self) -> usize {
        self.warnings.len()
    }

    /// [`Reader::warn`] at the place `mark`, before the warnings given since.
    pub(crate) fn warn_at(&mut self, mark: usize, warning: Warning) {
        if self.own.insert(own_key(&warning)) {
            self.warnings.insert(mark.min(self.warnings.len()), warning);
        }
    }

    /// Whether the object `id`, read as `parsed`, has warnings that this step gives.
    pub(crate) fn tells(&self, id: ObjId, parsed: &Parsed) -> bool {
        !parsed.warnings.is_empty() && !self.skip.is_some_and(|skip| skip.contains(&id))
    }

    /// The warnings so far, each with whether it is the step's own, not one of an object read. Both
    /// are forgotten; the objects read stay seen.
    pub(crate) fn take_warnings(&mut self) -> Vec<(Warning, bool)> {
        let own = std::mem::take(&mut self.own);
        std::mem::take(&mut self.warnings)
            .into_iter()
            .map(|warning| {
                let own = own.contains(&own_key(&warning));
                (warning, own)
            })
            .collect()
    }

    /// A reference to an undefined object read as null (§7.3.10): one `pdf.missing_object` in
    /// `object`. `what` names the key or item; `tail` says what the reader then does (", the key
    /// is absent", ", the item is skipped" or nothing for a null rule).
    pub(crate) fn missing(&mut self, object: Option<ObjId>, what: &str, target: ObjId, tail: &str) {
        let file = self.file;
        self.warn(missing_note(file, object, what, target, tail));
    }

    /// `got` with null and a reference to an undefined object as `Absent` (§7.3.7, §7.3.10), the
    /// missing one with `pdf.missing_object` in `object`.
    pub(crate) fn absent(&mut self, got: Got, object: Option<ObjId>, what: &str) -> Got {
        match got {
            Got::Missing(target) => {
                self.missing(object, what, target, ABSENT);
                Got::Absent
            }
            Got::Found(found) if matches!(found.object(), Some(Object::Null)) => Got::Absent,
            other => other,
        }
    }

    /// The null item `got` is, if the document has the gs reading: a direct `null` (`direct`: the
    /// item is not a reference) or a reference to an undefined object, with its shape. `None` — a
    /// value, or the default reading: the caller then refuses as before.
    pub(crate) fn null_item(&self, got: &Got, direct: bool) -> Option<NullItem> {
        if !self.gs_reading {
            return None;
        }
        self.kids_null_item(got, direct)
    }

    /// [`Reader::null_item`] of a `/Kids` item, in every reading: the default reading skips
    /// it as the gs reading does.
    pub(crate) fn kids_null_item(&self, got: &Got, direct: bool) -> Option<NullItem> {
        match got {
            Got::Found(found) if direct && matches!(found.object(), Some(Object::Null)) => {
                Some(NullItem::Direct)
            }
            Got::Missing(target) => Some(self.shape(*target)),
            _ => None,
        }
    }

    /// Whether the null item `item` of `/Contents`, `/Annots` or `/Kids` refuses under the stop
    /// variant of the gs reading: a direct `null`, or a reference with no object (not one of
    /// another generation). The caller refuses as the default reading does, with [`STOP`] after
    /// the text.
    pub(crate) fn stops(&self, item: NullItem) -> bool {
        self.gs_stop
            && matches!(
                item,
                NullItem::Direct | NullItem::Lost(_) | NullItem::Unlisted(_)
            )
    }

    /// Whether the key read as `got` refuses under the stop variant of the gs reading: gs exits 1
    /// and writes no page on a direct `null`, a reference to a null object or to a number with no
    /// cross-reference entry, and, if `free`, on a reference to a free entry or a lost member of
    /// an object stream. A number in use with another generation is not measured and does not
    /// stop, as for the items, nor does a number above `/Size`, which gs reads. The caller refuses
    /// with [`Reader::stop_error`].
    ///
    pub(crate) fn stop_got(&self, got: &Got, free: bool) -> bool {
        self.gs_stop
            && match got {
                Got::Found(found) => matches!(found.object(), Some(Object::Null)),
                Got::Missing(target) => match self.shape(*target) {
                    NullItem::Lost(_) => free,
                    NullItem::Unlisted(_) => true,
                    NullItem::Direct
                    | NullItem::Generation(_)
                    | NullItem::AboveSize(_)
                    | NullItem::Member(..)
                    | NullItem::Loop(_)
                    | NullItem::Odd(_) => false,
                },
                Got::Absent => false,
            }
    }

    /// The refusal of [`Reader::stop_got`] in `object`: `what` names the key, [`STOP`] ends the
    /// text.
    pub(crate) fn stop_error(&self, got: &Got, object: Option<ObjId>, what: &str) -> Error {
        let detail = match got {
            Got::Missing(target) => format!("refers to a missing object {}", number(*target)),
            _ => String::from("is null"),
        };
        malformed(self.file, object, format!("{what} {detail}{STOP}"))
    }

    /// [`Reader::present`] that refuses first by [`Reader::stop_got`].
    pub(crate) fn present_or_stop(
        &mut self,
        base: &Value,
        key: &[u8],
        object: Option<ObjId>,
        what: &str,
        free: bool,
    ) -> Result<Option<Value>, Error> {
        let got = self.key(base, key)?;
        self.present_or_stop_got(got, object, what, free)
    }

    /// [`Reader::present_or_stop`] of a key read as `got`.
    pub(crate) fn present_or_stop_got(
        &mut self,
        got: Got,
        object: Option<ObjId>,
        what: &str,
        free: bool,
    ) -> Result<Option<Value>, Error> {
        if self.stop_got(&got, free) {
            return Err(self.stop_error(&got, object, what));
        }
        Ok(match self.absent(got, object, what) {
            Got::Found(found) => Some(found),
            _ => None,
        })
    }

    //
    //
    //
    pub(crate) fn key_or_unusable(
        &mut self,
        base: &Value,
        key: &[u8],
    ) -> Result<Result<Got, Unusable>, Error> {
        match base.dict().and_then(|dict| dict.get(key)) {
            Some(Object::Ref(id)) if self.gs_reading => self.usable(*id, true),
            _ => self.key(base, key).map(Ok),
        }
    }

    /// [`Reader::key_or_unusable`] in every reading.
    pub(crate) fn key_usable(
        &mut self,
        base: &Value,
        key: &[u8],
    ) -> Result<Result<Got, Unusable>, Error> {
        match base.dict().and_then(|dict| dict.get(key)) {
            Some(Object::Ref(id)) => self.usable(*id, true),
            _ => self.key(base, key).map(Ok),
        }
    }

    /// [`Reader::key_or_unusable`] for the item `index` of the array `base`; `settle`: an object
    /// by reference is charged here, else by the caller when it learns the kind (a `/Kids` item: a
    /// node — yes, a leaf — no). The links of a reference chain are charged.
    ///
    pub(crate) fn item_or_unusable(
        &mut self,
        base: &Value,
        index: usize,
        settle: bool,
    ) -> Result<Result<Got, Unusable>, Error> {
        let gs_reading = self.gs_reading;
        self.item_or_unusable_if(base, index, settle, gs_reading)
    }

    /// [`Reader::item_or_unusable`] of an item of a `/Kids`, in every reading (any node).
    ///
    pub(crate) fn kids_item_or_unusable(
        &mut self,
        base: &Value,
        index: usize,
        settle: bool,
    ) -> Result<Result<Got, Unusable>, Error> {
        self.item_or_unusable_if(base, index, settle, true)
    }

    /// [`Reader::item_or_unusable`] where `unusable` gives the gs reading's path.
    fn item_or_unusable_if(
        &mut self,
        base: &Value,
        index: usize,
        settle: bool,
        unusable: bool,
    ) -> Result<Result<Got, Unusable>, Error> {
        match base.object() {
            Some(Object::Array(items)) if unusable => match items.get(index) {
                Some(Object::Ref(id)) => self.usable(*id, settle),
                _ => self.element(base, index, settle).map(Ok),
            },
            _ => self.element(base, index, settle).map(Ok),
        }
    }

    /// What the reference `id` gives under the gs reading: a member it names itself that is a
    /// single reference, or a chain that loops, is `Err(Unusable)`.
    pub(crate) fn usable(
        &mut self,
        id: ObjId,
        settle: bool,
    ) -> Result<Result<Got, Unusable>, Error> {
        match self.reach(id, settle) {
            Ok(Reach::At(end, Some(parsed))) => Ok(Ok(Got::Found(Value::whole(parsed, end)))),
            Ok(Reach::At(end, None)) => Ok(Ok(Got::Missing(end))),
            Ok(Reach::Loop(at)) => Ok(Err(Unusable::Loop(at))),
            Err(error) if error.is_single_reference() => match self.file.single_reference(id) {
                Some(reference) => Ok(Err(Unusable::Member(id, reference))),
                None => Err(error),
            },
            Err(error) => Err(error),
        }
    }

    /// Under the stop variant of the gs reading, the refusal of a key or item that gs follows past
    /// a reference chain with an error: `raw` is the reference read, `end` the object reached;
    /// `what` names the key or item in `place`.
    pub(crate) fn chain_stop(
        &self,
        raw: Option<ObjId>,
        end: Option<ObjId>,
        place: Option<ObjId>,
        what: &str,
    ) -> Result<(), Error> {
        match raw {
            Some(raw) if self.gs_stop && end != Some(raw) => Err(malformed(
                self.file,
                place,
                format!(
                    "{what} refers to object {}, whose value is a reference{STOP}",
                    number(raw)
                ),
            )),
            _ => Ok(()),
        }
    }

    /// The shape of a reference to the undefined object `target`.
    fn shape(&self, target: ObjId) -> NullItem {
        shape(self.file, target)
    }

    /// The value of a key where null and a reference to an undefined object are the absent key
    /// (§7.3.7, §7.3.10): `None` for these three, the missing one with `pdf.missing_object` in
    /// `object`. `what` names the key in the warning.
    pub(crate) fn present(
        &mut self,
        base: &Value,
        key: &[u8],
        object: Option<ObjId>,
        what: &str,
    ) -> Result<Option<Value>, Error> {
        let got = self.key(base, key)?;
        Ok(match self.absent(got, object, what) {
            Got::Found(found) => Some(found),
            _ => None,
        })
    }

    pub(crate) fn finish<T>(self, value: T) -> Read<T> {
        Read {
            value,
            warnings: self.warnings,
        }
    }
}

/// The shape of a reference to the undefined object `target` in `file`: by the cross-reference
/// index, no object read. A number with an in-use entry above `/Size` is missing by ISO 32000-2
/// Table 15.
pub(crate) fn shape(file: &Store, target: ObjId) -> NullItem {
    match file.live_gen(target.num) {
        Some(live) if live != target.r#gen => NullItem::Generation(target),
        Some(_) => NullItem::Lost(target),
        None if file.above_size(target.num) => NullItem::AboveSize(target),
        None => {
            let listed = file
                .file()
                .is_some_and(|source| source.index().entries.contains_key(&target.num));
            if listed {
                NullItem::Lost(target)
            } else {
                NullItem::Unlisted(target)
            }
        }
    }
}

/// A `Malformed` refusal in the object `object`.
pub(crate) fn malformed(file: &Store, object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Malformed,
        message: message.into(),
        object,
        offset: object.and_then(|id| file.offset_of(id)),
    }
}

/// The bytes of names and strings that the call result copies from the file into its items: in
/// total at most `Limits::file_bytes`, otherwise `Limit`. Otherwise a reference of many items to
/// one name or string the length of the file multiplies the copy by the number of items.
pub(crate) struct Copies {
    used: usize,
    limit: usize,
}

impl Copies {
    pub(crate) fn new(limit: usize) -> Self {
        Self { used: 0, limit }
    }

    pub(crate) fn spend(
        &mut self,
        file: &Store,
        object: Option<ObjId>,
        bytes: usize,
        what: &str,
    ) -> Result<(), Error> {
        self.used = self.used.saturating_add(bytes);
        if self.used > self.limit {
            return Err(limit(
                file,
                object,
                format!("too many bytes in copies of names and strings {what}"),
            ));
        }
        Ok(())
    }
}

/// A `Limit` refusal in the object `object`.
pub(crate) fn limit(file: &Store, object: Option<ObjId>, message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Limit,
        ..malformed(file, object, message)
    }
}

/// A warning in the object `object`.
pub(crate) fn warning(
    file: &Store,
    code: &'static str,
    object: Option<ObjId>,
    text: impl Into<String>,
) -> Warning {
    Warning {
        code,
        text: text.into(),
        object,
        offset: object.and_then(|id| file.offset_of(id)),
    }
}

/// The value type for texts: without file content.
pub(crate) fn kind_of(object: Option<&Object>) -> &'static str {
    match object {
        None => "stream",
        Some(Object::Null) => "null",
        Some(Object::Bool(_)) => "boolean",
        Some(Object::Int(_)) => "integer",
        Some(Object::Real(_)) => "real",
        Some(Object::Str(_)) => "string",
        Some(Object::Name(_)) => "name",
        Some(Object::Array(_)) => "array",
        Some(Object::Dict(_)) => "dictionary",
        Some(Object::Ref(_)) => "reference",
    }
}

/// The object number for texts: the `Display` of [`ObjId`].
pub(crate) fn number(id: ObjId) -> String {
    id.to_string()
}
