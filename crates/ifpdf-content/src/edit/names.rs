//! The taken resource names of the pages (decision 2026-11-28): the names of the active
//! `/Resources`, the name operands of the content, and the names that the streams reachable from
//! the page take from it, being absent from the stream's own `/Resources`.
#[cfg(test)]
use std::cell::Cell;
use std::cell::RefCell;
use std::collections::btree_map;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem::size_of;
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_model::{
    Body, Category, Dict, Document, Error, ErrorKind, Name, ObjId, Object, Page, Resources, Step,
    Stream, Value,
};

use super::scan::{Scan, scan_content};
use super::{
    Budget, CATEGORIES, Frame, Held, Lookup, Steps, category_key, end_of, inline_components,
    limits, name_steps, name_weight, page_content,
};
use crate::content::Content;
use crate::events::StreamRef;

/// The answers of the inline image space lookup beyond its own resources that the pass gave: the
/// `/CS` name → the number of components (`None` means not found, the data end is by `EI`). The
/// result of a pass fits another frame if the answers there are the same.
type Answers = BTreeMap<Vec<u8>, Option<usize>>;

/// Taken names with their categories.
type Names = BTreeSet<(Category, Name)>;

/// The results of a stream pass with their answers at the callers.
type Variants<'d> = Vec<(Rc<Reached<'d>>, Answers)>;

/// A stream reachable from the page: its names without its own resource, the lists of the streams
/// that it reaches by its own `/Resources`, and those resources themselves (the resources of the
/// frame of its children).
struct Reached<'d> {
    borrowed: Names,
    lists: Four,
    own: Option<Resources<'d>>,
}

/// A stream and the holder of its own `/Resources`: the stream itself (a form, a pattern, a mask
/// group, `/AP`) or a Type 3 font for a glyph procedure; `None` means the holder is a direct
/// dictionary (there are no own resources). `bound` is a bound frame of the interpreter (a pattern,
/// a glyph, a mask group, an annotation appearance): a name absent from its own resources is looked
/// up first at the page.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Child {
    pub(crate) id: ObjId,
    pub(crate) holder: Option<ObjId>,
    pub(crate) bound: bool,
}

/// Where a dictionary stands in the file: the indirect object that holds it and the way to it there,
/// empty for a whole object.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct Place {
    holder: ObjId,
    path: Vec<Step>,
}

impl Place {
    /// The place of the value of `key` in the dictionary at `holder` and `path`: the object it
    /// refers to, or the way one step further.
    fn of(at: &Stand<'_>, holder: ObjId, path: &[Step], key: &[u8]) -> Place {
        match at {
            Stand::Object(id, _) => Place {
                holder: *id,
                path: Vec::new(),
            },
            Stand::Direct(_) => Place {
                holder,
                path: path
                    .iter()
                    .cloned()
                    .chain([Step::Key(Name::new(key).into())])
                    .collect(),
            },
        }
    }
}

/// A value of the file: direct, or the object at the end of a reference chain (ISO 32000-2,
/// 7.3.10).
enum Stand<'r> {
    Direct(&'r Object),
    Object(ObjId, Value),
}

impl Stand<'_> {
    /// The object; `None` for a stream.
    fn object(&self) -> Option<&Object> {
        match self {
            Stand::Direct(object) => Some(object),
            Stand::Object(_, value) => value.object(),
        }
    }

    /// The dictionary; `None` for another value and for a stream.
    fn dict(&self) -> Option<&Dict> {
        self.object()?.as_dict()
    }

    fn stream(&self) -> Option<&Stream> {
        match self {
            Stand::Direct(_) => None,
            Stand::Object(_, value) => value.stream(),
        }
    }

    /// The number of the object; `None` for a direct value.
    fn id(&self) -> Option<ObjId> {
        match self {
            Stand::Direct(_) => None,
            Stand::Object(id, _) => Some(*id),
        }
    }
}

/// The value `object` of a dictionary or an array of the file; `None` for `null`, a missing object
/// and a chain that loops: an entry without a value does not take the edit from a page that draws.
fn stand<'r>(doc: &Document, object: &'r Object) -> Result<Option<Stand<'r>>, Error> {
    let found = match object {
        Object::Ref(id) => match end_of(doc, *id)? {
            Some(end) => doc.value(end)?.map(|value| Stand::Object(end, value)),
            None => None,
        },
        other => Some(Stand::Direct(other)),
    };
    Ok(found.filter(|found| !matches!(found.object(), Some(Object::Null))))
}

/// The value of `key` in `dict`, as [`stand`] reads it; no key gives `None`.
fn entry<'r>(doc: &Document, dict: &'r Dict, key: &[u8]) -> Result<Option<Stand<'r>>, Error> {
    match dict.get(key) {
        Some(object) => stand(doc, object),
        None => Ok(None),
    }
}

/// The kinds of the lists of streams, by the dictionary a list is read from: the forms of an
/// `/XObject` dictionary, the streams of a `/Pattern` one, the soft mask groups of an `/ExtGState`
/// one, the Type 3 fonts of a `/Font` one, the glyph procedures of one such font.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
    Forms,
    Patterns,
    Masks,
    Fonts,
    Glyphs,
}

/// The lists that the resources of a stream give, in the order the walk takes them.
const KINDS: [(Kind, &[u8]); 4] = [
    (Kind::Forms, b"XObject"),
    (Kind::Patterns, b"Pattern"),
    (Kind::Masks, b"ExtGState"),
    (Kind::Fonts, b"Font"),
];

/// The number of a list in [`Lists`].
type ListId = usize;

/// The lists of one `/Resources` by [`KINDS`].
type Four = [Option<ListId>; 4];

/// An entry of a list: a stream, or in the list of a `/Font` dictionary the list of the glyph
/// procedures of a font.
#[derive(Clone, Copy, Debug)]
enum Entry {
    Stream(Child),
    Font(ListId),
}

/// Entries counted in the unit tests: what the walk reads of the file is not to grow with the
/// pages.
#[derive(Default)]
struct Count(#[cfg(test)] Cell<usize>);

impl Count {
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    fn add(&self, _entries: usize) {
        #[cfg(test)]
        self.0.set(self.0.get() + _entries);
    }
}

/// The lists of streams of one call, each once by the place of its dictionary, so no list is
/// longer than its dictionary, however many streams and pages name it. They stay for the call,
/// charged to `held`.
pub(crate) struct Lists {
    held: Held,
    places: BTreeMap<(Kind, Place), ListId>,
    lists: Vec<Box<[Entry]>>,
    /// The lists of the own resources of a holder, for [`page_streams`].
    own: BTreeMap<ObjId, Four>,
    /// The entries read for the lists, and those the walks of the pages passed.
    read: Count,
    passed: Count,
}

/// The lists of the by-span edit index, shared by the pages of the document.
pub(crate) type StreamMemo = Lists;

impl Lists {
    pub(crate) fn new() -> Lists {
        Lists::within(crate::Limits::default().held)
    }

    fn within(held: usize) -> Lists {
        Lists {
            held: Held::new(held),
            places: BTreeMap::new(),
            lists: Vec::new(),
            own: BTreeMap::new(),
            read: Count::default(),
            passed: Count::default(),
        }
    }

    fn list(&self, id: ListId) -> &[Entry] {
        self.lists.get(id).map_or(&[], |list| list)
    }

    /// The lists of the streams that `resources` reach; no resources give none.
    fn four(&mut self, doc: &Document, resources: Option<&Resources<'_>>) -> Result<Four, Error> {
        let mut four = [None; 4];
        let Some((resources, holder)) = resources.and_then(|own| Some((own, own.holder()?))) else {
            return Ok(four);
        };
        for (slot, (kind, key)) in four.iter_mut().zip(KINDS) {
            let Some(at) = entry(doc, resources.dict(), key)? else {
                continue;
            };
            let Some(dict) = at.dict() else {
                continue;
            };
            let place = Place::of(&at, holder, resources.path(), key);
            *slot = Some(match self.places.get(&(kind, place.clone())) {
                Some(id) => *id,
                None => {
                    let list = self.build(doc, kind, &place, dict)?;
                    self.keep(kind, place, list)
                }
            });
        }
        Ok(four)
    }

    /// The lists of the own `/Resources` of `holder`, read once per call.
    fn own(&mut self, doc: &Document, holder: Option<ObjId>) -> Result<Four, Error> {
        if let Some(four) = holder.and_then(|holder| self.own.get(&holder)) {
            return Ok(*four);
        }
        let own = own_resources(doc, holder)?;
        let four = self.four(doc, own.as_ref())?;
        if let Some(holder) = holder {
            self.own.insert(holder, four);
        }
        Ok(four)
    }

    /// Keep the whole list `list` of the dictionary at `place`.
    fn keep(&mut self, kind: Kind, place: Place, list: Vec<Entry>) -> ListId {
        let id = self.lists.len();
        self.lists.push(list.into_boxed_slice());
        self.places.insert((kind, place), id);
        id
    }

    /// The entry `entry` for the list `list`, charged first.
    fn push(&mut self, list: &mut Vec<Entry>, entry: Entry, place: &Place) -> Result<(), Error> {
        self.held.charge(size_of::<Entry>(), Some(place.holder))?;
        list.push(entry);
        Ok(())
    }

    /// The list of the kind `kind` of the dictionary `dict` at `place`.
    fn build(
        &mut self,
        doc: &Document,
        kind: Kind,
        place: &Place,
        dict: &Dict,
    ) -> Result<Vec<Entry>, Error> {
        let mut list = Vec::new();
        self.read.add(dict.iter().count());
        for (name, value) in dict.iter() {
            let entry = match kind {
                Kind::Forms => stream_at(doc, value, |stream| {
                    subtype(doc, &stream.dict).map(|found| found.as_deref() == Some(b"Form"))
                })?
                .map(|id| own_child(id, false)),
                Kind::Patterns => {
                    stream_at(doc, value, |_| Ok(true))?.map(|id| own_child(id, true))
                }
                Kind::Masks => mask_group(doc, value)?.map(|id| own_child(id, true)),
                // The glyph procedures are the list of the font, built by `glyphs`.
                Kind::Glyphs => None,
                Kind::Fonts => self.glyphs(doc, place, name, value)?.map(Entry::Font),
            };
            if let Some(entry) = entry {
                self.push(&mut list, entry, place)?;
            }
        }
        Ok(list)
    }

    /// The list of the glyph procedures of the font `value`, the entry `name` of the `/Font`
    /// dictionary at `fonts`; another font than a Type 3 one with `/CharProcs` gives `None`.
    fn glyphs(
        &mut self,
        doc: &Document,
        fonts: &Place,
        name: &Name,
        value: &Object,
    ) -> Result<Option<ListId>, Error> {
        let Some(at) = stand(doc, value)? else {
            return Ok(None);
        };
        let Some(font) = at.dict() else {
            return Ok(None);
        };
        let place = Place::of(&at, fonts.holder, &fonts.path, name.as_bytes());
        let key = (Kind::Glyphs, place);
        if let Some(id) = self.places.get(&key) {
            return Ok(Some(*id));
        }
        if subtype(doc, font)?.as_deref() != Some(b"Type3") {
            return Ok(None);
        }
        let Some(procs) = entry(doc, font, b"CharProcs")? else {
            return Ok(None);
        };
        let Some(procs) = procs.dict() else {
            return Ok(None);
        };
        // The resources of the glyph procedures are the `/Resources` of the font (§9.6.5); a direct
        // font dictionary has no holder object.
        let holder = at.id();
        let place = key.1;
        let mut list = Vec::new();
        self.read.add(procs.iter().count());
        for (_, glyph) in procs.iter() {
            if let Some(id) = target(doc, glyph)? {
                let glyph = Entry::Stream(Child {
                    id,
                    holder,
                    bound: true,
                });
                self.push(&mut list, glyph, &place)?;
            }
        }
        Ok(Some(self.keep(Kind::Glyphs, place, list)))
    }
}

/// The stream `id` as the holder of its own resources.
fn own_child(id: ObjId, bound: bool) -> Entry {
    Entry::Stream(Child {
        id,
        holder: Some(id),
        bound,
    })
}

/// The walk of the streams that one page reaches, without recursion and without repeats: `H` is what
/// a stream hands to its children (the frame of the names, the number of the caller).
///
/// A list has one position on the page, counted down from its end: every stream above a position
/// was visited on this page, so a second visit of the list goes on where the first stands. The
/// position in the list of a `/Font` dictionary passes a font only when the list of its glyphs is at
/// its end: until then each visit pushes that list again, with its own hand.
struct Walk<H> {
    stack: Vec<(At, H)>,
    left: BTreeMap<ListId, usize>,
    /// The appearances of the page not visited yet.
    looks: Vec<Child>,
    seen: BTreeSet<ObjId>,
}

/// What a place of the stack of a [`Walk`] reads.
#[derive(Clone, Copy)]
enum At {
    List(ListId),
    Looks,
}

impl<H: Clone> Walk<H> {
    /// The walk from the lists `page` of the page resources and the appearances `looks` of its
    /// annotations.
    fn new(page: Four, looks: Vec<Child>, hand: H) -> Walk<H> {
        let mut walk = Walk {
            stack: Vec::new(),
            left: BTreeMap::new(),
            looks,
            seen: BTreeSet::new(),
        };
        walk.push(page, hand.clone());
        walk.stack.push((At::Looks, hand));
        walk
    }

    /// The children of the stream just visited.
    fn push(&mut self, lists: Four, hand: H) {
        for list in lists.into_iter().flatten() {
            self.stack.push((At::List(list), hand.clone()));
        }
    }

    /// The next stream of the page not visited yet, and what its caller hands to it.
    fn next(&mut self, lists: &Lists) -> Option<(Child, H)> {
        loop {
            let (at, hand) = self.stack.last()?;
            let (list, next) = match at {
                At::Looks => (None, self.looks.pop().map(Entry::Stream)),
                At::List(id) => {
                    let list = lists.list(*id);
                    let left = *self.left.entry(*id).or_insert(list.len());
                    let next = left.checked_sub(1).and_then(|last| list.get(last));
                    (Some(*id), next.copied())
                }
            };
            let Some(next) = next else {
                self.stack.pop();
                continue;
            };
            if let Entry::Font(glyphs) = next {
                let count = lists.list(glyphs).len();
                if self.left.get(&glyphs).map_or(count, |left| *left) > 0 {
                    let hand = hand.clone();
                    self.stack.push((At::List(glyphs), hand));
                    continue;
                }
            }
            lists.passed.add(1);
            if let Some(left) = list.and_then(|id| self.left.get_mut(&id)) {
                *left -= 1;
            }
            if let Entry::Stream(child) = next
                && self.seen.insert(child.id)
            {
                return Some((child, hand.clone()));
            }
        }
    }
}

/// The places of the seven category dictionaries of a page, `None` for an absent one: the names of
/// the page's dictionaries and those that the streams reached from them borrow depend on these
/// alone.
type Key = [Option<Place>; 7];

/// The places of the category dictionaries of `resources`, and whether they are a key. A page with a
/// category that is present and no dictionary has none: the lookup of a name stops there, while past
/// an absent category it goes on to the callers.
fn key_of(doc: &Document, resources: &Resources<'_>) -> Result<(Key, bool), Error> {
    let mut key = Key::default();
    let mut whole = true;
    let Some(holder) = resources.holder() else {
        return Ok((key, whole));
    };
    for (slot, (_, category)) in key.iter_mut().zip(CATEGORIES) {
        let Some(at) = entry(doc, resources.dict(), category)? else {
            // A chain that loops has no value either, but the lookup of a name refuses it.
            if let Some(Object::Ref(id)) = resources.dict().get(category)
                && end_of(doc, *id)?.is_none()
            {
                whole = false;
            }
            continue;
        };
        if at.dict().is_none() {
            whole = false;
            continue;
        }
        *slot = Some(Place::of(&at, holder, resources.path(), category));
    }
    Ok((key, whole))
}

fn hash_of(key: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// A kept set of names in the categories asked for.
type Forms = Arc<BTreeSet<Name>>;

/// The taken names of a page: the kept sets that it takes and its other names.
pub(crate) struct Found {
    /// The names of the dictionaries that several pages of the call have, by the place in
    /// `Taken::dicts`.
    dicts: Vec<usize>,
    /// The result of its key, if the page takes the borrowed names of it.
    borrowed: Option<usize>,
    /// The names of its content, if several pages of the call have it: the place in
    /// `Taken::results`.
    content: Option<usize>,
    own: Names,
}

/// A scanner pass over the content of a page. The names of a content that several pages of the call
/// have are a kept set: `names` is its place in `Taken::results`, and the scan has none.
#[derive(Clone)]
pub(crate) struct Pass {
    pub(crate) scan: Rc<Scan>,
    names: Option<usize>,
}

/// The union of the taken names of the pages `pages` (numbers from 1). A number out of range is
/// `edit.argument`; a page that cannot be read gives its error. The decompression budget is per
/// page, the stream cache and the bound of what the call keeps (`Limits::held`) per call.
pub fn taken_names(doc: &Document, pages: &[usize]) -> Result<BTreeSet<(Category, Name)>, Error> {
    Taken::new(doc, pages, true)?.union(pages)
}

/// The walk of the taken names of the pages of one call (`taken_names`, the isolation plan). The
/// cache per call (R12):
/// - of the streams `(stream, holder)`: the result of the pass with its lookup answers at the
///   callers ([`Answers`]); for another frame the result is taken if the answers are the same,
///   otherwise the stream is read again;
/// - of the page content with a shared set of `/Contents` parts (several pages of the call): the
///   same, by the answers at the page;
/// - a re-read of what the call has already read (the answers are different) is from the shared
///   budget of the call `Limits::decoded`; the first read is from the page budget. So a stream
///   shared by many pages is unpacked once, and the repeats are limited.
///
/// What the walk keeps by file data is charged to the budget of `lists`, shared by the call. A
/// category dictionary of several pages is read once, whatever else these pages have, and so is
/// what the streams reached from the same seven dictionaries borrow ([`Key`], D8).
///
pub(crate) struct Taken<'d> {
    pub(crate) doc: &'d Document,
    lists: Lists,
    pub(crate) limits: crate::Limits,
    steps: Rc<Steps>,
    cache: BTreeMap<(ObjId, Option<ObjId>), Variants<'d>>,
    /// The sets of parts that stand with several pages of the call, and their passes.
    shared: BTreeMap<Vec<ObjId>, Vec<(Pass, Answers)>>,
    /// The hashes of the dictionaries and of the keys that stand with several pages of the call.
    repeated: BTreeSet<u64>,
    /// The names of these dictionaries by the place in `dicts`.
    places: BTreeMap<(Category, Place), usize>,
    dicts: Vec<(Category, Arc<Names>)>,
    /// The results of these keys by the place in `results`: the names that the streams reached from
    /// the dictionaries borrow, once a page without appearances was walked. In `results` are also
    /// the names of each pass over a shared content ([`Pass`]).
    keys: BTreeMap<Key, usize>,
    results: Vec<Option<Arc<Names>>>,
    /// The names of several of `dicts` together, and those of a result in the categories asked for.
    bases: BTreeMap<Vec<usize>, Forms>,
    lent: BTreeMap<(usize, &'static [Category]), Forms>,
    /// The unions of two kept sets by their addresses: `lists` keeps each set for the call.
    joined: BTreeMap<(usize, usize), Forms>,
    /// The names read from the dictionaries and the contents of the pages and put into the sets of
    /// several pages.
    names: Count,
    repeat: Budget,
}

impl<'d> Taken<'d> {
    /// The walk of the pages `pages` (out-of-range numbers and unreadable pages are skipped here:
    /// their error comes from the walk of the page); `names`: their taken names are asked for.
    pub(crate) fn new(doc: &'d Document, pages: &[usize], names: bool) -> Result<Taken<'d>, Error> {
        Taken::within(doc, pages, names, limits(doc))
    }

    /// [`Taken::new`] with the limits `limits`.
    pub(crate) fn within(
        doc: &'d Document,
        pages: &[usize],
        names: bool,
        limits: crate::Limits,
    ) -> Result<Taken<'d>, Error> {
        Taken::spending(doc, pages, names, limits, Held::new(limits.held))
    }

    /// [`Taken::within`] on what `held` has left: the call has kept something before its walk.
    pub(crate) fn spending(
        doc: &'d Document,
        pages: &[usize],
        names: bool,
        limits: crate::Limits,
        held: Held,
    ) -> Result<Taken<'d>, Error> {
        let mut lists = Lists::within(0);
        lists.held = held;
        let mut count: BTreeMap<Vec<ObjId>, usize> = BTreeMap::new();
        let mut keys: BTreeMap<u64, usize> = BTreeMap::new();
        for &number in pages {
            let Some(Ok(page)) = doc.page(number) else {
                continue;
            };
            if names && let Ok((key, whole)) = key_of(doc, page.resources()) {
                let whole = whole.then(|| hash_of(&key));
                for hash in dictionaries_of(key).map(|at| hash_of(&at)).chain(whole) {
                    *keys.entry(hash).or_default() += 1;
                }
            }
            let Ok(parts) = page.contents() else {
                continue;
            };
            let parts = parts_of(&parts.value);
            if parts.is_empty() {
                continue;
            }
            match count.entry(parts) {
                btree_map::Entry::Occupied(mut entry) => *entry.get_mut() += 1,
                btree_map::Entry::Vacant(entry) => {
                    let size = size_of::<ObjId>().saturating_mul(entry.key().len());
                    lists.held.charge(size.saturating_add(64), page.id())?;
                    entry.insert(1);
                }
            }
        }
        let shared = count
            .into_iter()
            .filter(|(_, pages)| *pages > 1)
            .map(|(parts, _)| (parts, Vec::new()))
            .collect();
        Ok(Taken {
            doc,
            lists,
            limits,
            steps: Steps::new(),
            cache: BTreeMap::new(),
            shared,
            repeated: keys
                .into_iter()
                .filter(|(_, pages)| *pages > 1)
                .map(|(hash, _)| hash)
                .collect(),
            places: BTreeMap::new(),
            dicts: Vec::new(),
            keys: BTreeMap::new(),
            results: Vec::new(),
            bases: BTreeMap::new(),
            lent: BTreeMap::new(),
            joined: BTreeMap::new(),
            names: Count::default(),
            repeat: Budget::repeats(limits.decoded),
        })
    }

    /// The budget of what the call keeps.
    pub(crate) fn held(&mut self) -> &mut Held {
        &mut self.lists.held
    }

    /// A scanner pass over the content of the page `page` (the page frame); a shared set of parts
    /// comes from the cache of the call with the same answers. Unpacking is charged to the page
    /// budget `budget`.
    pub(crate) fn content(&mut self, page: &Page<'d>, budget: &mut Budget) -> Result<Pass, Error> {
        let doc = self.doc;
        let frame = Frame::page(page, &self.steps);
        let parts = parts_of(&page.contents()?.value);
        if let Some(variants) = self.shared.get(&parts) {
            for (pass, answers) in variants {
                let same = same_answers(doc, &frame, answers);
                self.steps.check()?;
                if same {
                    return Ok(pass.clone());
                }
            }
        }
        let content = page_content(doc, page, budget)?;
        let (mut scan, answers) = scan_in(doc, &content, &frame, &self.limits);
        self.steps.check()?;
        let Some(variants) = self.shared.get_mut(&parts) else {
            return Ok(Pass {
                scan: Rc::new(scan),
                names: None,
            });
        };
        if !variants.is_empty() {
            self.repeat.charge(content.bytes.len(), None)?;
        }
        // What the edit needs stays: the end and isolation classes, and the names without repeats
        // and places.
        scan.unknown = Vec::new();
        let names = std::mem::take(&mut scan.names);
        self.names.add(names.len());
        let names = names.into_iter().map(|used| (used.category, used.name));
        let names = self.lists.held.pairs(names.collect(), page.id())?;
        let weight = pass_weight(std::iter::empty(), &answers);
        self.lists.held.charge(weight, page.id())?;
        let pass = Pass {
            scan: Rc::new(scan),
            names: Some(self.results.len()),
        };
        self.results.push(Some(names));
        variants.push((pass.clone(), answers));
        Ok(pass)
    }

    /// The union of the taken names of the pages `pages` ([`taken_names`]).
    pub(crate) fn union(&mut self, pages: &[usize]) -> Result<Names, Error> {
        let doc = self.doc;
        let mut taken = Names::new();
        // The kept sets already in the union.
        let mut joined = BTreeSet::new();
        for &number in pages {
            let page = doc.page(number).ok_or_else(|| {
                Error::new(
                    ErrorKind::Argument,
                    format!("page number {number} is outside 1..={}", doc.page_count()),
                )
            })??;
            let mut budget = Budget::new(self.limits.decoded);
            let found = self.page(&page, None, &mut budget)?;
            let dicts = found.dicts.iter().filter_map(|at| {
                let (_, names) = self.dicts.get(*at)?;
                Some(((true, *at), Arc::clone(names)))
            });
            let results = found.borrowed.into_iter().chain(found.content);
            let results = results.filter_map(|at| {
                let names = self.results.get(at)?.clone()?;
                Some(((false, at), names))
            });
            let sets: Vec<_> = dicts.chain(results).collect();
            for (at, names) in sets {
                if joined.insert(at) {
                    self.join(&mut taken, names.iter().cloned(), page.id())?;
                }
            }
            self.join(&mut taken, found.own, page.id())?;
        }
        Ok(taken)
    }

    /// Add the names `names` of the page `id` to the union `taken` of the call.
    fn join(
        &mut self,
        taken: &mut Names,
        names: impl IntoIterator<Item = (Category, Name)>,
        id: Option<ObjId>,
    ) -> Result<(), Error> {
        for name in names {
            if !taken.contains(&name) {
                self.held()
                    .charge(name_weight(name.1.as_bytes().len()), id)?;
                taken.insert(name);
            }
        }
        Ok(())
    }

    /// The `/XObject` names of `found`, the taken names of the page `id`, as one set per distinct
    /// set of the call: that of its dictionaries where the page adds no name.
    pub(crate) fn forms(&mut self, found: Found, id: Option<ObjId>) -> Result<Forms, Error> {
        self.picked(found, &[Category::XObject], id)
    }

    /// The names that an edit of the page `number` must not take in the categories `of`, as one set
    /// per distinct set of the call.
    pub(crate) fn avoid(&mut self, number: usize, of: &'static [Category]) -> Result<Forms, Error> {
        let page = self.doc.page(number).ok_or_else(|| {
            Error::new(
                ErrorKind::Argument,
                format!("page number {number} is outside the range"),
            )
        })??;
        let mut budget = Budget::new(self.limits.decoded);
        let found = self.page(&page, None, &mut budget)?;
        self.picked(found, of, page.id())
    }

    /// The names of `found` in the categories `of`.
    fn picked(
        &mut self,
        found: Found,
        of: &'static [Category],
        id: Option<ObjId>,
    ) -> Result<Forms, Error> {
        let mut base = self.base(&found.dicts, of, id)?;
        for at in found.borrowed.into_iter().chain(found.content) {
            let lent = self.lent(at, of, id)?;
            base = self.both(base, lent, id)?;
        }
        let added: BTreeSet<Name> = found
            .own
            .into_iter()
            .filter(|(category, name)| of.contains(category) && !base.contains(name))
            .map(|(_, name)| name)
            .collect();
        if added.is_empty() {
            return Ok(base);
        }
        let added = self.lists.held.set(added, id)?;
        self.both(base, added, id)
    }

    /// The names of those of the kept dictionaries `dicts` that are of the categories `of`.
    fn base(
        &mut self,
        dicts: &[usize],
        of: &[Category],
        id: Option<ObjId>,
    ) -> Result<Forms, Error> {
        let kept = &self.dicts;
        let of_these = |at: &usize| kept.get(*at).is_some_and(|(each, _)| of.contains(each));
        let dicts: Vec<usize> = dicts.iter().copied().filter(of_these).collect();
        if dicts.is_empty() {
            return Ok(Forms::default());
        }
        if let Some(known) = self.bases.get(&dicts) {
            return Ok(Arc::clone(known));
        }
        let mut names = BTreeSet::new();
        for (_, set) in dicts.iter().filter_map(|at| kept.get(*at)) {
            self.names.add(set.len());
            names.extend(set.iter().map(|(_, name)| name.clone()));
        }
        let set = self.lists.held.set(names, id)?;
        self.bases.insert(dicts, Arc::clone(&set));
        Ok(set)
    }

    /// The names of the result `at` in the categories `of`.
    fn lent(
        &mut self,
        at: usize,
        of: &'static [Category],
        id: Option<ObjId>,
    ) -> Result<Forms, Error> {
        if let Some(known) = self.lent.get(&(at, of)) {
            return Ok(Arc::clone(known));
        }
        let mut names = BTreeSet::new();
        if let Some(Some(set)) = self.results.get(at) {
            self.names.add(set.len());
            let these = set.iter().filter(|(category, _)| of.contains(category));
            names.extend(these.map(|(_, name)| name.clone()));
        }
        let set = self.lists.held.set(names, id)?;
        self.lent.insert((at, of), Arc::clone(&set));
        Ok(set)
    }

    /// The union of the kept sets `base` and `more`, made once per call.
    fn both(&mut self, base: Forms, more: Forms, id: Option<ObjId>) -> Result<Forms, Error> {
        if more.is_empty() {
            return Ok(base);
        }
        if base.is_empty() {
            return Ok(more);
        }
        let key = (Arc::as_ptr(&base).addr(), Arc::as_ptr(&more).addr());
        if let Some(known) = self.joined.get(&key) {
            return Ok(Arc::clone(known));
        }
        self.names.add(base.len().saturating_add(more.len()));
        let set = self
            .lists
            .held
            .set(base.union(&more).cloned().collect(), id)?;
        self.joined.insert(key, Arc::clone(&set));
        Ok(set)
    }

    /// The names of the category dictionaries of the page `page`: the places in `dicts` of those that
    /// several pages of the call have, each read once; the names of the others go to `own`. With
    /// them the place of the result of the page's key, if several pages have it.
    fn dictionaries(
        &mut self,
        page: &Page<'d>,
        own: &mut Names,
    ) -> Result<(Vec<usize>, Option<usize>), Error> {
        let resources = page.resources();
        let (key, whole) = key_of(self.doc, resources)?;
        let mut dicts = Vec::new();
        for at in dictionaries_of(key.clone()) {
            if let Some(known) = self.places.get(&at) {
                dicts.push(*known);
                continue;
            }
            let names = dict_names(self.doc, resources.dict(), at.0, &self.names)?;
            if !self.repeated.contains(&hash_of(&at)) {
                own.extend(names);
                continue;
            }
            let names = self.lists.held.pairs(names, page.id())?;
            dicts.push(self.dicts.len());
            self.places.insert(at.clone(), self.dicts.len());
            self.dicts.push((at.0, names));
        }
        if !whole || !self.repeated.contains(&hash_of(&key)) {
            return Ok((dicts, None));
        }
        let next = self.results.len();
        let at = *self.keys.entry(key).or_insert(next);
        if at == next {
            self.results.push(None);
        }
        Ok((dicts, Some(at)))
    }

    /// The taken names of the page `page`; `known` is an already finished scanner pass over its
    /// content (the isolation plan scans it): it is not read a second time. Unpacking is charged to
    /// the page budget `budget`.
    pub(crate) fn page(
        &mut self,
        page: &Page<'d>,
        known: Option<&Pass>,
        budget: &mut Budget,
    ) -> Result<Found, Error> {
        let mut own = Names::new();
        let (dicts, shared) = self.dictionaries(page, &mut own)?;
        let read;
        let pass = match known {
            Some(pass) => pass,
            None => {
                read = self.content(page, budget)?;
                &read
            }
        };
        let names = pass.scan.names.iter();
        own.extend(names.map(|used| (used.category, used.name.clone())));
        let looks = appearances(self.doc, page, &mut self.lists.held)?;
        // The order of the walk decides the frame of a stream reached both ways, so a page with
        // appearances is walked by itself.
        let whole = shared.filter(|_| looks.is_empty());
        let known = whole.is_some_and(|at| matches!(self.results.get(at), Some(Some(_))));
        if !known {
            let names = self.borrowed(page, looks, budget)?;
            match whole.and_then(|at| self.results.get_mut(at)) {
                Some(result) => *result = Some(self.lists.held.pairs(names, page.id())?),
                None => own.extend(names),
            }
        }
        Ok(Found {
            dicts,
            borrowed: whole,
            content: pass.names,
            own,
        })
    }

    /// The names that the streams reached from the page `page` borrow: by its resources, then by
    /// the appearances `looks` of its annotations, whose charge is given back.
    fn borrowed(
        &mut self,
        page: &Page<'d>,
        looks: Vec<Child>,
        budget: &mut Budget,
    ) -> Result<Names, Error> {
        let doc = self.doc;
        let weight = looks_weight(looks.len());
        let mut taken = Names::new();
        // Each stream has the caller's frame (the lookup of the inline image space name).
        let page_frame = Rc::new(Frame::page(page, &self.steps));
        let lists = self.lists.four(doc, Some(page.resources()))?;
        let mut walk = Walk::new(lists, looks, page_frame);
        while let Some((child, caller)) = walk.next(&self.lists) {
            let key = (child.id, child.holder);
            let variants = self.cache.get(&key);
            let repeated = variants.is_some_and(|variants| !variants.is_empty());
            let mut hit = None;
            if let Some(variants) = variants {
                // The frame for checking the answers: its own resources are the same as the
                // variant's.
                let own = variants
                    .first()
                    .and_then(|(reached, _)| reached.own.clone());
                let frame = Frame::called(own, child.bound, &caller, &self.limits)?;
                hit = variants
                    .iter()
                    .find(|(_, answers)| same_answers(doc, &frame, answers))
                    .map(|(reached, _)| (Rc::clone(reached), frame));
                self.steps.check()?;
            }
            let (reached, frame) = match hit {
                Some(found) => found,
                None => {
                    let own = own_resources(doc, child.holder)?;
                    let frame = Frame::called(own, child.bound, &caller, &self.limits)?;
                    let repeat = repeated.then_some(&mut self.repeat);
                    let lists = &mut self.lists;
                    let Some((reached, answers)) =
                        reach(doc, child, &frame, &self.limits, budget, repeat, lists)?
                    else {
                        continue;
                    };
                    self.steps.check()?;
                    let names = reached.borrowed.iter().map(|(_, name)| name);
                    let weight = pass_weight(names, &answers);
                    self.lists.held.charge(weight, Some(child.id))?;
                    let reached = Rc::new(reached);
                    self.cache
                        .entry(key)
                        .or_default()
                        .push((Rc::clone(&reached), answers));
                    (reached, frame)
                }
            };
            taken.extend(reached.borrowed.iter().cloned());
            walk.push(reached.lists, Rc::new(frame));
        }
        self.lists.held.release(weight);
        Ok(taken)
    }
}

/// The charge of a kept pass: its names and the names of its answers.
fn pass_weight<'n>(names: impl Iterator<Item = &'n Name>, answers: &Answers) -> usize {
    let answers = answers.keys().map(Vec::len);
    names
        .map(|name| name.as_bytes().len())
        .chain(answers)
        .fold(128, |sum: usize, length| {
            sum.saturating_add(name_weight(length))
        })
}

/// The charge of `count` appearances of a page.
fn looks_weight(count: usize) -> usize {
    size_of::<Child>().saturating_mul(count)
}

/// The numbers of the `/Contents` parts (a direct part is the holder's number).
fn parts_of(parts: &[ifpdf_model::Value]) -> Vec<ObjId> {
    parts
        .iter()
        .map(|part| part.id().unwrap_or_else(|| part.holder()))
        .collect()
}

/// The answers `answers` in the frame `frame` are the same. At a page each takes the steps of one
/// frame, or the pages of a shared content times its names would have no bound; at a stream the
/// lookup through the callers takes them. Out of steps is `false`: the caller checks them.
fn same_answers(doc: &Document, frame: &Frame<'_>, answers: &Answers) -> bool {
    let lookup = Lookup::Frame(frame);
    let page = frame.caller.is_none();
    answers.iter().all(|(name, components)| {
        if page && !frame.steps.take(name_steps(name.len())) {
            return false;
        }
        inline_components(doc, &lookup, &Object::Name(Name::new(name.clone()))) == *components
    })
}

/// A scanner pass over `content` in the frame `frame` and the lookup answers at the callers.
fn scan_in(
    doc: &Document,
    content: &Content,
    frame: &Frame<'_>,
    limits: &crate::Limits,
) -> (Scan, Answers) {
    let answers = RefCell::new(Answers::new());
    let lookup = Lookup::Frame(frame);
    let space = |object: &Object| {
        let before = frame.borrowed.replace(false);
        let components = inline_components(doc, &lookup, object);
        if frame.borrowed.get()
            && let Object::Name(name) = object
        {
            answers
                .borrow_mut()
                .insert(name.as_bytes().to_vec(), components);
        }
        frame.borrowed.set(before || frame.borrowed.get());
        components
    };
    let scan = scan_content(content, &limits.operands, &space);
    (scan, answers.into_inner())
}

/// The holder's own `/Resources`; no holder or no resources gives `None`.
fn own_resources(doc: &Document, holder: Option<ObjId>) -> Result<Option<Resources<'_>>, Error> {
    Ok(match holder {
        Some(holder) => match doc.value(holder)? {
            Some(value) => Resources::of(doc, &value)?.value,
            None => None,
        },
        None => None,
    })
}

/// The dictionaries of the key `key` with their categories.
fn dictionaries_of(key: Key) -> impl Iterator<Item = (Category, Place)> {
    let places = CATEGORIES.into_iter().zip(key);
    places.filter_map(|((category, _), place)| Some((category, place?)))
}

/// The names of the category `category` in a `/Resources` dictionary; `count` counts them.
fn dict_names(
    doc: &Document,
    resources: &Dict,
    category: Category,
    count: &Count,
) -> Result<Names, Error> {
    let mut names = Names::new();
    if let Some(at) = entry(doc, resources, category_key(category))?
        && let Some(entries) = at.dict()
    {
        count.add(entries.iter().count());
        names.extend(entries.iter().map(|(name, _)| (category, name.clone())));
    }
    Ok(names)
}

/// The stream `child` in the frame `frame`: the scanner of its data, the names without its own
/// resource, the lists of its own resources, the lookup answers at the callers. Not a stream
/// gives `None`. Unpacking is charged to the page budget `budget` and, if the call has already read
/// this stream, also to the repeat budget `repeat`.
fn reach<'d>(
    doc: &'d Document,
    child: Child,
    frame: &Frame<'d>,
    limits: &crate::Limits,
    budget: &mut Budget,
    repeat: Option<&mut Budget>,
    lists: &mut Lists,
) -> Result<Option<(Reached<'d>, Answers)>, Error> {
    let Some(parsed) = doc.get(child.id)? else {
        return Ok(None);
    };
    let Body::Stream(stream) = &parsed.body else {
        return Ok(None);
    };
    let bytes = budget.decode(doc, stream, child.id)?;
    if let Some(repeat) = repeat {
        repeat.charge(bytes.len(), Some(child.id))?;
    }
    let content = Content::single(bytes, StreamRef::Object(child.id));
    // The inline image space: its own resources, then the callers (decision 2026-11-28: the name is
    // taken from the calling streams, as in the interpreter).
    let (scan, answers) = scan_in(doc, &content, frame, limits);
    let own = frame.resources.clone();
    let mut borrowed = BTreeSet::new();
    for used in scan.names {
        let present = match &own {
            Some(own) => own
                .lookup(used.category, used.name.as_bytes())?
                .value
                .is_some(),
            None => false,
        };
        if !present {
            borrowed.insert((used.category, used.name));
        }
    }
    let lists = lists.four(doc, own.as_ref())?;
    Ok(Some((
        Reached {
            borrowed,
            lists,
            own,
        },
        answers,
    )))
}

/// The stream that `value` refers to, if `take` takes it.
fn stream_at(
    doc: &Document,
    value: &Object,
    take: impl Fn(&Stream) -> Result<bool, Error>,
) -> Result<Option<ObjId>, Error> {
    let Some(at) = stand(doc, value)? else {
        return Ok(None);
    };
    Ok(match at.stream() {
        Some(stream) if take(stream)? => at.id(),
        _ => None,
    })
}

/// The object at the end of the reference chain of `value`; `None` for a direct value and a chain
/// that loops.
fn target(doc: &Document, value: &Object) -> Result<Option<ObjId>, Error> {
    match value.as_ref_id() {
        Some(id) => end_of(doc, id),
        None => Ok(None),
    }
}

/// The soft mask group `/SMask … /G` of the graphics state `state`.
fn mask_group(doc: &Document, state: &Object) -> Result<Option<ObjId>, Error> {
    let Some(state) = stand(doc, state)? else {
        return Ok(None);
    };
    let Some(state) = state.dict() else {
        return Ok(None);
    };
    let Some(mask) = entry(doc, state, b"SMask")? else {
        return Ok(None);
    };
    match mask.dict().and_then(|mask| mask.get(b"G")) {
        Some(group) => target(doc, group),
        None => Ok(None),
    }
}

/// The name `/Subtype` of `dict`, through a reference as the interpreter reads it.
fn subtype(doc: &Document, dict: &Dict) -> Result<Option<Vec<u8>>, Error> {
    let found = entry(doc, dict, b"Subtype")?;
    Ok(found
        .as_ref()
        .and_then(Stand::object)
        .and_then(Object::as_name)
        .map(<[u8]>::to_vec))
}

/// The `/AP` appearances of the page annotations (`/N`, `/R`, `/D`, all states). Each is charged to
/// `held`; the caller gives the charge of the list back with the list.
fn appearances(doc: &Document, page: &Page<'_>, held: &mut Held) -> Result<Vec<Child>, Error> {
    let mut out = Vec::new();
    let Some(annots) = entry(doc, page.dict(), b"Annots")? else {
        return Ok(out);
    };
    let Some(Object::Array(annots)) = annots.object() else {
        return Ok(out);
    };
    for annot in annots {
        let Some(annot) = stand(doc, annot)? else {
            continue;
        };
        let Some(annot) = annot.dict() else {
            continue;
        };
        let Some(ap) = entry(doc, annot, b"AP")? else {
            continue;
        };
        let Some(ap) = ap.dict() else {
            continue;
        };
        let mut push = |id: ObjId| -> Result<(), Error> {
            held.charge(looks_weight(1), page.id())?;
            out.push(Child {
                id,
                holder: Some(id),
                bound: true,
            });
            Ok(())
        };
        for key in [&b"N"[..], b"R", b"D"] {
            let Some(view) = entry(doc, ap, key)? else {
                continue;
            };
            if let (Some(_), Some(id)) = (view.stream(), view.id()) {
                push(id)?;
                continue;
            }
            let Some(states) = view.dict() else {
                continue;
            };
            for (_, state) in states.iter() {
                if let Some(id) = stream_at(doc, state, |_| Ok(true))? {
                    push(id)?;
                }
            }
        }
    }
    Ok(out)
}

/// The first path to a stream in the by-span edit index: the page where it was found first (by
/// ascending numbers), the holder of its resources, whether the frame is bound, and the calling
/// stream (`None` is the page). The chain of callers ends at this page: the caller was found
/// earlier on the same page.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    pub(crate) page: usize,
    pub(crate) holder: Option<ObjId>,
    pub(crate) bound: bool,
    pub(crate) caller: Option<ObjId>,
}

/// The streams reachable from the page `number` through its resources and the `/AP` of its
/// annotations (forms, patterns, soft mask groups, Type 3 glyph procedures, annotation appearances
/// and their forms), without the `/Contents` parts: the 'stream → pages' index of the by-span edit
/// (R14). Without recursion; `memo` holds the lists of streams, shared by all pages; `links` holds the first path to each stream (the name lookup at the callers).
pub(crate) fn page_streams(
    doc: &Document,
    number: usize,
    page: &Page<'_>,
    memo: &mut StreamMemo,
    links: &mut BTreeMap<ObjId, Link>,
) -> Result<BTreeSet<ObjId>, Error> {
    let four = memo.four(doc, Some(page.resources()))?;
    let looks = appearances(doc, page, &mut memo.held)?;
    let weight = looks_weight(looks.len());
    let mut walk = Walk::new(four, looks, None);
    while let Some((child, caller)) = walk.next(memo) {
        links.entry(child.id).or_insert(Link {
            page: number,
            holder: child.holder,
            bound: child.bound,
            caller,
        });
        walk.push(memo.own(doc, child.holder)?, Some(child.id));
    }
    memo.held.release(weight);
    Ok(walk.seen)
}

/// The frame of the stream `id` by the first path of the index (`links`): the chain of callers up
/// to the page of the path; no path gives `None`. A path deeper than `limits.depth` gives `Limit`.
pub(crate) fn frame_of<'d>(
    doc: &'d Document,
    links: &BTreeMap<ObjId, Link>,
    id: ObjId,
    steps: &Rc<Steps>,
    limits: &crate::Limits,
) -> Result<Option<Frame<'d>>, Error> {
    let Some(first) = links.get(&id) else {
        return Ok(None);
    };
    // The path from a stream to a page; its length is at most the number of paths (protection
    // against a loop).
    let mut path = vec![*first];
    let mut at = first.caller;
    while let Some(caller) = at {
        let Some(link) = links.get(&caller) else {
            break;
        };
        if path.len() > links.len() {
            break;
        }
        path.push(*link);
        at = link.caller;
    }
    let Some(page) = doc.page(first.page).transpose()? else {
        return Ok(None);
    };
    let mut frame = Rc::new(Frame::page(&page, steps));
    let mut path = path.into_iter().rev().peekable();
    while let Some(link) = path.next() {
        let own = own_resources(doc, link.holder)?;
        let next = Frame::called(own, link.bound, &frame, limits)?;
        if path.peek().is_none() {
            return Ok(Some(next));
        }
        frame = Rc::new(next);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use ifpdf_model::{Category, Document, Error, ErrorKind, Name, ObjId, Warning};

    use super::super::files::{document, form, least, stream};
    use super::super::place::{PagePlan, plans};
    use super::{Child, Entry, Lists, Names, Taken, page_streams};

    /// What a row of T2 runs: the plans of all pages without or with the taken names, or their
    /// union.
    #[derive(Clone, Copy)]
    enum Run {
        Scan,
        Plan,
        Union,
    }

    fn run(doc: &Document, what: Run, pages: &[usize], held: usize) -> Result<(), Error> {
        let limits = crate::Limits {
            held,
            ..super::limits(doc)
        };
        let mut walk = Taken::within(doc, pages, !matches!(what, Run::Scan), limits)?;
        match what {
            Run::Scan => plans(&mut walk, pages, true, false).map(|_| ()),
            Run::Plan => plans(&mut walk, pages, true, true).map(|_| ()),
            Run::Union => walk.union(pages).map(|_| ()),
        }
    }

    /// `count` texts of `text(k)`.
    fn each(count: usize, text: impl Fn(usize) -> String) -> String {
        (0..count).map(text).collect()
    }

    /// T2: each thing that a call keeps by file data is charged. A row has M such things that
    /// outweigh all else the call keeps; a budget of their raw bytes less one is `Limit`, the
    /// default passes.
    #[test]
    fn each_kept_thing_is_charged() {
        const M: usize = 1_000;
        const LONG: usize = 1_000;
        let name = |k: usize| format!("{k:0LONG$}");
        let short = |k: usize| format!("{k:0100}");
        // The name of an answer is a name of the pass as well: the row keeps it twice, or the
        // charge of the names alone would meet the budget.
        let image = |k: usize| format!("BI /W 1 /H 1 /CS /{} /BPC 8 ID a EI\n", name(k));
        let one = |entries: &str| vec![entries.to_string()];
        let called = "/Resources << /XObject << /X 3 0 R >> >>";
        let warned = document(&[stream("", "q")], &vec!["/Contents 3 0 R".to_string(); M]);
        let pages: Vec<usize> = (1..=M).collect();
        let warning: usize = super::super::plan_pages(&warned, &pages, true, false)
            .unwrap()
            .iter()
            .flat_map(|plan| &plan.warnings)
            .map(|warning| size_of::<Warning>() + warning.text.len())
            .sum();
        let rows: Vec<(&str, Document, Run, usize)> = vec![
            (
                "plans",
                document(&[], &vec![String::new(); M]),
                Run::Scan,
                M * size_of::<PagePlan>(),
            ),
            ("warnings", warned, Run::Scan, warning),
            (
                "distinct sets",
                document(
                    &[],
                    &(0..M)
                        .map(|k| format!("/Resources << /XObject << /{} null >> >>", name(k)))
                        .collect::<Vec<_>>(),
                ),
                Run::Plan,
                M * LONG,
            ),
            (
                "part lists",
                document(
                    &vec![stream("", ""); M],
                    &(0..M)
                        .map(|k| format!("/Contents {} 0 R", 3 + k))
                        .collect::<Vec<_>>(),
                ),
                Run::Union,
                M * size_of::<super::ObjId>(),
            ),
            (
                "answers of a stream",
                document(&[form("", &each(M, image))], &one(called)),
                Run::Plan,
                2 * M * LONG,
            ),
            (
                "answers of a shared content",
                document(
                    &[stream("", &each(M, image))],
                    &vec!["/Contents 3 0 R".to_string(); 2],
                ),
                Run::Scan,
                2 * M * LONG,
            ),
            (
                "borrowed names of a stream",
                document(
                    &[form("", &each(M, |k| format!("/{} gs\n", short(k))))],
                    &one(called),
                ),
                Run::Plan,
                M * 100,
            ),
            (
                "names of a shared content",
                document(
                    &[stream("", &each(M, |k| format!("/{} gs\n", short(k))))],
                    &vec!["/Contents 3 0 R".to_string(); 2],
                ),
                Run::Scan,
                M * 100,
            ),
            (
                "names of a shared dictionary",
                document(
                    &[format!(
                        "<< {} >>",
                        each(M, |k| format!("/{} null ", short(k)))
                    )],
                    &vec!["/Resources << /ExtGState 3 0 R >>".to_string(); 2],
                ),
                Run::Plan,
                M * 100,
            ),
            (
                "entries of a list",
                document(
                    &[
                        form(
                            &format!(
                                "/Resources << /XObject << {} >> >>",
                                each(M, |k| format!("/{k} 4 0 R "))
                            ),
                            "",
                        ),
                        form("", ""),
                    ],
                    &one(called),
                ),
                Run::Plan,
                M * size_of::<Entry>(),
            ),
            (
                "union",
                document(
                    &[],
                    &one(&format!(
                        "/Resources << /ExtGState << {} >> >>",
                        each(M, |k| format!("/{} null ", short(k)))
                    )),
                ),
                Run::Union,
                M * 100,
            ),
        ];
        for (label, doc, what, raw) in &rows {
            let pages: Vec<usize> = (1..=doc.page_count()).collect();
            let error = run(doc, *what, &pages, raw - 1).expect_err(label);
            assert_eq!(error.kind, ErrorKind::Limit, "{label}: {error}");
            assert_eq!(
                error.message, "edit plan memory limit exceeded",
                "{label}: {error}"
            );
            run(doc, *what, &pages, crate::Limits::default().held)
                .unwrap_or_else(|error| panic!("{label}: {error}"));
        }
        // The appearances of a page are given back: two pages need what one needs.
        let look = format!("/Annots [{}]", "4 0 R ".repeat(M));
        let doc = document(
            &[
                form("", ""),
                "<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP << /N 3 0 R >> >>".into(),
            ],
            &vec![look; 2],
        );
        let need = |pages: &[usize]| least(|held| run(&doc, Run::Union, pages, held).is_ok());
        let single = need(&[1]);
        assert!(single >= M * size_of::<Child>(), "appearances: {single}");
        assert_eq!(need(&[1, 2]), single, "appearances of the second page");
    }

    /// A page takes the pass of a shared content only after a comparison of its answers, and pages
    /// times names are paid in steps: 1,000 names on the second and the third page each, none on
    /// the first, which reads the content.
    #[test]
    fn answers_compared_at_a_page_cost_steps() {
        let image = |k: usize| format!("BI /W 1 /H 1 /CS /N{k} /BPC 8 ID a EI\n");
        let content = stream("", &each(1_000, image));
        let doc = document(&[content], &vec!["/Contents 3 0 R".to_string(); 3]);
        let mut walk = Taken::new(&doc, &[1, 2, 3], false).unwrap();
        let mut left = vec![walk.steps.left.get()];
        for number in 1..=3 {
            plans(&mut walk, &[number], true, false).unwrap();
            left.push(walk.steps.left.get());
        }
        let spent: Vec<u64> = left.windows(2).map(|pair| pair[0] - pair[1]).collect();
        assert_eq!(spent, [0, 1_000, 1_000]);
    }

    fn union(doc: &Document, pages: &[usize], held: usize) -> Result<Names, Error> {
        let limits = crate::Limits {
            held,
            ..super::limits(doc)
        };
        Taken::within(doc, pages, true, limits)?.union(pages)
    }

    /// A path of the index: the stream, the page, the holder, whether bound, the caller.
    type Path = (ObjId, usize, Option<ObjId>, bool, Option<ObjId>);

    /// The streams of the page 1 and the paths to them.
    fn streams(doc: &Document, held: usize) -> Result<(Vec<ObjId>, Vec<Path>), Error> {
        let page = doc.page(1).unwrap().unwrap();
        let mut links = std::collections::BTreeMap::new();
        let mut memo = Lists::within(held);
        let seen = page_streams(doc, 1, &page, &mut memo, &mut links)?;
        let links = links
            .iter()
            .map(|(id, link)| (*id, link.page, link.holder, link.bound, link.caller))
            .collect();
        Ok((seen.into_iter().collect(), links))
    }

    const RGB: &str = "/ColorSpace << /CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >>";
    /// `/pdfe1` is a name only where `/CS0` has three components.
    const IMAGE: &str = "BI /W 3 /H 1 /CS /CS0 /BPC 8 ID a EI (bcd EI /pdfe1 Do";

    /// A list is held once by its dictionary, however many forms or names of a font lead to it: N
    /// forms over N others, and N names of a font of N glyphs, pass under a tenth of N² entries,
    /// with the names and the streams of the twin that has a dictionary per form.
    #[test]
    fn a_list_is_held_once() {
        const N: usize = 300;
        // The leaves 3…302 with ten different names, then the forms or the fonts 303…602.
        let leaves: Vec<String> = (0..N)
            .map(|k| form("", &format!("/L{} gs", k % 10)))
            .collect();
        let inner = each(N, |k| format!("/I{k} {} 0 R ", 3 + k));
        let outer = each(N, |k| format!("/O{k} {} 0 R ", 3 + N + k));
        let forms = |resources: &str, last: String| {
            let mut objects = leaves.clone();
            let own = format!("/Resources {resources}");
            objects.extend((0..N).map(|k| form(&own, &format!("/M{} gs", k % 10))));
            objects.push(last);
            document(
                &objects,
                &[format!("/Resources << /XObject << {outer} >> >>")],
            )
        };
        let fonts = |count: usize| {
            let mut objects = leaves.clone();
            objects
                .extend((0..count).map(|_| {
                    format!("<< /Type /Font /Subtype /Type3 /CharProcs << {inner} >> >>")
                }));
            let names = each(N, |k| format!("/O{k} {} 0 R ", 3 + N + k % count));
            document(&objects, &[format!("/Resources << /Font << {names} >> >>")])
        };
        let last = 3 + 2 * N;
        let copies = forms(&format!("<< /XObject << {inner} >> >>"), "null".into());
        let rows = [
            (
                "one /Resources",
                forms(
                    &format!("{last} 0 R"),
                    format!("<< /XObject << {inner} >> >>"),
                ),
                &copies,
                true,
            ),
            (
                "one /XObject",
                forms(
                    &format!("<< /XObject {last} 0 R >>"),
                    format!("<< {inner} >>"),
                ),
                &copies,
                true,
            ),
            ("one font", fonts(1), &fonts(N), false),
        ];
        let held = N * N * size_of::<Entry>() / 10;
        let whole = crate::Limits::default().held;
        for (label, doc, twin, links) in &rows {
            let names = union(doc, &[1], held).unwrap_or_else(|error| panic!("{label}: {error}"));
            assert_eq!(names, union(twin, &[1], whole).unwrap(), "{label}");
            assert!(names.contains(&(Category::ExtGState, Name::new("L9"))));
            let found = streams(doc, held).unwrap_or_else(|error| panic!("{label}: {error}"));
            let expected = streams(twin, whole).unwrap();
            assert_eq!(found.0, expected.0, "{label}");
            if *links {
                assert_eq!(found.1, expected.1, "{label}");
            }
        }
    }

    /// T4: a glyph whose form leads back to the same `/Font` gives the remaining glyphs its own
    /// frame. The glyph 5 is popped last; the only `/CS0` is that of the form 6, reached from the
    /// glyph 4 by the `/Resources` of the font.
    #[test]
    fn a_font_is_passed_with_its_last_glyph() {
        let doc = document(
            &[
                "<< /Type /Font /Subtype /Type3 /CharProcs << /a 5 0 R /b 4 0 R >> \
                 /Resources << /XObject << /X 6 0 R >> >> >>"
                    .into(),
                stream("", "/X Do"),
                stream("", IMAGE),
                form(&format!("/Resources << /Font 7 0 R {RGB} >>"), ""),
                "<< /T 3 0 R >>".into(),
            ],
            &["/Resources << /Font 7 0 R >>".into()],
        );
        let held = crate::Limits::default().held;
        let names = union(&doc, &[1], held).unwrap();
        assert!(
            names.contains(&(Category::XObject, Name::new("pdfe1"))),
            "{names:?}"
        );
        let (_, links) = streams(&doc, held).unwrap();
        let glyph = links
            .iter()
            .find(|link| link.0 == ObjId::new(5, 0))
            .unwrap();
        assert_eq!(glyph.4, Some(ObjId::new(6, 0)), "{links:?}");
    }

    /// What the pages of a call share is read once: ten more pages over one dictionary of 1,000
    /// entries read no entry of it again, and the names are those of the twin with a dictionary
    /// per page.
    #[test]
    fn a_shared_dictionary_is_read_once() {
        const M: usize = 1_000;
        let leaf = form("", "/L gs");
        let entries = |object: usize| each(M, |k| format!("/N{k} {object} 0 R "));
        // The objects before the dictionary, the dictionary, the page entries around `{}`, the
        // reference to it or itself.
        let forms = format!("<< {} >>", entries(3));
        let look = "<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP << /N 3 0 R >> >>";
        type Row<'r> = (&'r str, String, String, &'r str, &'r str);
        let rows: [Row<'_>; 5] = [
            (
                "/ColorSpace",
                "null".into(),
                format!("<< {} >>", each(M, |k| format!("/N{k} /DeviceRGB "))),
                "/Resources << /ColorSpace ",
                " >>",
            ),
            (
                "/XObject",
                leaf.clone(),
                format!("<< /XObject {forms} >>"),
                "/Resources ",
                "",
            ),
            (
                "/Font",
                stream("", "/L gs"),
                format!(
                    "<< /Font << /T << /Subtype /Type3 /CharProcs << {} >> >> >> >>",
                    entries(3)
                ),
                "/Resources ",
                "",
            ),
            (
                "/XObject of a direct /Resources",
                leaf.clone(),
                forms.clone(),
                "/Resources << /XObject ",
                " >>",
            ),
            (
                "/XObject with an appearance",
                leaf,
                forms,
                "/Annots [4 0 R] /Resources << /XObject ",
                " >>",
            ),
        ];
        for (label, leaf, dict, before, after) in rows {
            let file = |pages: usize, shared: bool| {
                let value = if shared { "5 0 R" } else { &dict };
                document(
                    &[leaf.clone(), look.to_string(), dict.clone()],
                    &vec![format!("{before}{value}{after}"); pages],
                )
            };
            // The entries read, those of the dictionaries of the pages alone, and the names.
            let read = |doc: &Document| {
                let pages: Vec<usize> = (1..=doc.page_count()).collect();
                let mut walk = Taken::new(doc, &pages, true).unwrap();
                let names = walk.union(&pages).unwrap();
                let names_read = walk.names.0.get();
                let lists = &walk.lists;
                let all = names_read + lists.read.0.get() + lists.passed.0.get();
                (all, names_read, names)
            };
            let (ten, twenty) = (read(&file(10, true)), read(&file(20, true)));
            assert!(twenty.1 >= 1, "{label}");
            if label == "/XObject with an appearance" {
                // The appearance decides the frames, so the lists are walked on each page.
                assert_eq!((ten.1, twenty.1), (M, M), "{label}");
            } else {
                assert!(twenty.0 < ten.0 + 200, "{label}: {} {}", ten.0, twenty.0);
            }
            assert_eq!(twenty.2, read(&file(20, false)).2, "{label}");
        }
    }

    /// The names of a content that several pages have are put into sets once, not once a page, and
    /// each page takes the names it takes alone, also beside pages with other contents.
    ///
    #[test]
    fn the_names_of_a_shared_content_are_one_set() {
        const NAMES: usize = 100;
        let file = |pages: usize| {
            let content = |from: usize| {
                let paint = |k: usize| format!("/N{} Do /G{k} gs ", from + k);
                stream("", &each(NAMES, paint))
            };
            let mut entries = vec!["/Contents 3 0 R".to_string(); pages];
            // Two pages share another content, and one has its own.
            entries.extend(["4 0 R", "4 0 R", "5 0 R"].map(|at| format!("/Contents {at}")));
            document(&[content(0), content(200), content(400)], &entries)
        };
        let read = |doc: &Document, isolate: bool| {
            let pages: Vec<usize> = (1..=doc.page_count()).collect();
            let mut walk = Taken::new(doc, &pages, true).unwrap();
            let plans = plans(&mut walk, &pages, isolate, true).unwrap();
            for plan in plans {
                let alone = Taken::new(doc, &[plan.page], true)
                    .and_then(|mut walk| walk.avoid(plan.page, &[Category::XObject]));
                assert_eq!(plan.taken, alone.unwrap(), "page {}", plan.page);
                assert_eq!(plan.taken.len(), NAMES);
            }
            let read = walk.names.0.get();
            let mut together = Names::new();
            for page in &pages {
                together.extend(union(doc, &[*page], usize::MAX).unwrap());
            }
            assert_eq!(union(doc, &pages, usize::MAX).unwrap(), together);
            read
        };
        for isolate in [true, false] {
            let three = read(&file(3), isolate);
            assert!(three >= 2 * NAMES, "{three}");
            assert_eq!(three, read(&file(30), isolate), "isolate: {isolate}");
        }
    }

    /// A dictionary of any category is read once for its names, whatever else its pages have: another
    /// dictionary each, or a category that is a number, so that no two pages are alike. Twice the
    /// pages read more by the pages, not by the pages times the entries, and the names are those of
    /// the twin with a dictionary per page.
    #[test]
    fn a_dictionary_of_unlike_pages_is_read_once() {
        const M: usize = 1_000;
        let dict = format!("<< {} >>", each(M, |k| format!("/N{k} null ")));
        for (category, key) in super::CATEGORIES {
            let key = String::from_utf8_lossy(key);
            let other = match category {
                Category::ExtGState => "ColorSpace",
                _ => "ExtGState",
            };
            for number in [false, true] {
                let file = |pages: usize, shared: bool| {
                    let value = if shared { "3 0 R" } else { &dict };
                    let page = |k: usize| match number {
                        true => format!("/Resources << /{key} {value} /{other} 7 >>"),
                        false => {
                            format!("/Resources << /{key} {value} /{other} << /P{k} null >> >>")
                        }
                    };
                    document(
                        std::slice::from_ref(&dict),
                        &(0..pages).map(page).collect::<Vec<_>>(),
                    )
                };
                let read = |doc: &Document| {
                    let pages: Vec<usize> = (1..=doc.page_count()).collect();
                    let mut walk = Taken::new(doc, &pages, true).unwrap();
                    let plans = plans(&mut walk, &pages, true, true).unwrap();
                    let planned = walk.names.0.get();
                    let taken: Vec<_> = plans.into_iter().map(|plan| plan.taken).collect();
                    let mut walk = Taken::new(doc, &pages, true).unwrap();
                    let union = walk.union(&pages).unwrap();
                    ([planned, walk.names.0.get()], taken, union)
                };
                let (ten, twenty) = (read(&file(10, true)), read(&file(20, true)));
                for (ten, twenty) in ten.0.into_iter().zip(twenty.0) {
                    assert!(ten >= M, "{key}: {ten}");
                    assert!(twenty < ten + 200, "{key}, {number}: {ten} {twenty}");
                }
                let twin = read(&file(20, false));
                assert_eq!((twenty.1, twenty.2), (twin.1, twin.2), "{key}, {number}");
            }
        }
    }

    /// T4a: the result of a key is not taken by a page with another colour space, nor by a page
    /// whose `/ColorSpace` is no dictionary: the lookup of `/CS0` stops there and goes on past an
    /// absent one.
    #[test]
    fn another_colour_space_is_another_key() {
        let held = crate::Limits::default().held;
        let gray = "/ColorSpace << /CS0 [/CalGray << /WhitePoint [0.9505 1 1.089] >>] >>";
        let page = |space: &str| format!("/Resources << /XObject 4 0 R {space} >>");
        let doc = document(
            &[
                form(
                    "/Resources << /ProcSet [/PDF] >>",
                    "BI /W 6 /H 1 /CS /CS0 /BPC 8 ID abcdef EI /F7 1 Tf EI",
                ),
                "<< /X1 3 0 R >>".into(),
            ],
            &[page(gray), page(RGB)],
        );
        let has = |pages: &[usize], name: &str| {
            union(&doc, pages, held)
                .unwrap()
                .contains(&(Category::Font, Name::new(name)))
        };
        assert!(has(&[1], "F7") && !has(&[2], "F7"));
        assert!(has(&[2, 1], "F7"));
        // The glyph 5 has the stream of the image; the form 3 has the only `/CS0`.
        let doc = document(
            &[
                form(&format!("/Resources << {RGB} /Font << /T 6 0 R >> >>"), ""),
                "<< /X1 3 0 R >>".into(),
                stream("", IMAGE),
                "<< /Type /Font /Subtype /Type3 /CharProcs << /a 5 0 R >> >>".into(),
            ],
            &[page(""), page("/ColorSpace 7")],
        );
        let taken = |pages: &[usize]| -> Vec<bool> {
            super::super::plan_pages(&doc, pages, true, true)
                .unwrap()
                .iter()
                .map(|plan| plan.taken.contains(&Name::new("pdfe1")))
                .collect()
        };
        assert_eq!((taken(&[1]), taken(&[2])), (vec![true], vec![false]));
        assert_eq!(taken(&[1, 2]), [true, false]);
    }
}
