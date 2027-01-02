//! The taken resource names of the pages (decision 2026-11-28): the names of the active
//! `/Resources`, the name operands of the content, and the names that the streams reachable from
//! the page take from it, being absent from the stream's own `/Resources`.
use std::cell::{Cell, RefCell};
use std::collections::btree_map;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem::size_of;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use ifpdf_model::{
    Body, Category, Dict, Document, Error, ErrorKind, Name, ObjId, Object, Page, Resources, Step,
    Stream, Value,
};

use super::scan::{Scan, scan_content};
use super::{
    Budget, CATEGORIES, Frame, Held, Lookup, STEPS, Steps, category_key, end_of, inline_components,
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
    /// The whole object `id`.
    fn object(id: ObjId) -> Place {
        Place {
            holder: id,
            path: Vec::new(),
        }
    }

    /// The place of the value `object` of `key` in the dictionary at `holder` and `path`: the object
    /// at the end of its references, which is not read, or the way one step further. A chain that
    /// loops has none.
    fn of(
        doc: &Document,
        object: &Object,
        holder: ObjId,
        path: &[Step],
        key: &[u8],
    ) -> Result<Option<Place>, Error> {
        Ok(match object {
            Object::Ref(id) => end_of(doc, *id)?.map(Place::object),
            _ => Some(Place {
                holder,
                path: path
                    .iter()
                    .cloned()
                    .chain([Step::Key(Name::new(key).into())])
                    .collect(),
            }),
        })
    }

    /// The value of `key` in the dictionary of `page` and its place; no value and a chain that loops
    /// give `None`, and a direct value of a page that is a direct dictionary in `/Kids` has no place.
    fn on_page<'p>(
        doc: &Document,
        page: &'p Page<'_>,
        key: &[u8],
    ) -> Result<Option<(&'p Object, Option<Place>)>, Error> {
        let Some(object) = page.dict().get(key) else {
            return Ok(None);
        };
        let place = match (object, page.id()) {
            (Object::Ref(id), _) => end_of(doc, *id)?.map(Place::object),
            (_, Some(holder)) => Place::of(doc, object, holder, &[], key)?,
            (_, None) => return Ok(Some((object, None))),
        };
        Ok(place.map(|place| (object, Some(place))))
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
/// An object behind a reference costs the steps of its items.
fn stand<'r>(
    doc: &Document,
    object: &'r Object,
    held: &mut Held,
) -> Result<Option<Stand<'r>>, Error> {
    let found = match object {
        Object::Ref(id) => {
            let Some(end) = end_of(doc, *id)? else {
                return Ok(None);
            };
            let value = held.value(doc, end)?;
            value.map(|value| Stand::Object(end, value))
        }
        other => Some(Stand::Direct(other)),
    };
    Ok(found.filter(|found| !matches!(found.object(), Some(Object::Null))))
}

/// The value of `key` in `dict`, as [`stand`] reads it; no key gives `None`.
fn entry<'r>(
    doc: &Document,
    dict: &'r Dict,
    key: &[u8],
    held: &mut Held,
) -> Result<Option<Stand<'r>>, Error> {
    match dict.get(key) {
        Some(object) => stand(doc, object, held),
        None => Ok(None),
    }
}

/// The kinds of the lists of streams, by the dictionary a list is read from: the forms of an
/// `/XObject` dictionary, the streams of a `/Pattern` one, the soft mask groups of an `/ExtGState`
/// one, the Type 3 fonts of a `/Font` one, the glyph procedures of one such font; and the
/// appearances of the annotations of an `/Annots` array.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
    Forms,
    Patterns,
    Masks,
    Fonts,
    Glyphs,
    Looks,
}

/// The lists that the resources of a stream give, in the order the walk takes them.
const KINDS: [(Kind, &[u8]); 4] = [
    (Kind::Forms, b"XObject"),
    (Kind::Patterns, b"Pattern"),
    (Kind::Masks, b"ExtGState"),
    (Kind::Fonts, b"Font"),
];

/// The number of a list in [`Lists`].
type ListId = u32;

/// The list of the appearances that only the page being walked has: [`Lists::looks`].
const LOOKS: ListId = 0;

/// The lists of one `/Resources` by [`KINDS`].
type Four = [Option<ListId>; 4];

/// An entry of a list: a stream, or in the list of a `/Font` dictionary the list of the glyph
/// procedures of a font.
#[derive(Clone, Copy, Debug)]
enum Entry {
    Stream(Child),
    Font(ListId),
}

/// The number of a list of parts in [`Lists`].
pub(crate) type PartsId = u32;

/// The parts of one `/Contents`, and those that stand there more than once, ascending.
struct Parts {
    ids: Arc<[ObjId]>,
    twice: Box<[ObjId]>,
}

/// The lists that a page starts from: those of its resources and its appearances.
pub(crate) type Roots = [Option<ListId>; 5];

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
/// charged to `held`. A place is looked up before what stands there is read.
pub(crate) struct Lists {
    held: Held,
    /// `None`: no dictionary stands there, or none with entries of the kind.
    places: BTreeMap<(Kind, Place), Option<ListId>>,
    /// The first is [`LOOKS`].
    lists: Vec<Box<[Entry]>>,
    /// Whether a category dictionary of a page that is a reference is one; `None` is no value.
    stands: BTreeMap<ObjId, Option<bool>>,
    /// The places of `/Annots` that stand with more than one page of the call.
    annots: BTreeSet<Place>,
    /// The lists of parts by the place of `/Contents`, equal ones as one; the error of a place that
    /// cannot be read.
    contents: BTreeMap<Place, Result<PartsId, Error>>,
    parts: Vec<Parts>,
    equal: BTreeMap<Arc<[ObjId]>, PartsId>,
    /// How many pages of [`page_streams`] have walked a list, at most two; no number is none.
    walked: Vec<u8>,
    /// The lists of the own resources of a holder, for [`page_streams`].
    own: BTreeMap<ObjId, Result<Four, Error>>,
    /// The entries read for the lists, and those the walks of the pages passed.
    read: Count,
    passed: Count,
}

impl Lists {
    pub(crate) fn within(held: Held) -> Lists {
        Lists {
            held,
            places: BTreeMap::new(),
            lists: vec![Box::default()],
            stands: BTreeMap::new(),
            annots: BTreeSet::new(),
            contents: BTreeMap::new(),
            parts: Vec::new(),
            equal: BTreeMap::new(),
            walked: Vec::new(),
            own: BTreeMap::new(),
            read: Count::default(),
            passed: Count::default(),
        }
    }

    /// The budget of the call.
    pub(crate) fn held(&mut self) -> &mut Held {
        &mut self.held
    }

    /// The parts of `/Contents` of `page`, read once for a place.
    pub(crate) fn parts(&mut self, doc: &Document, page: &Page<'_>) -> Result<PartsId, Error> {
        // What cannot be followed is an error of `contents`.
        let place = Place::on_page(doc, page, b"Contents").ok().flatten();
        let place = place.and_then(|(_, place)| place);
        if let Some(known) = place.as_ref().and_then(|place| self.contents.get(place)) {
            return known.clone();
        }
        let found = match page.contents() {
            Ok(read) => Ok(self.keep_parts(parts_of(&read.value), page.id())?),
            Err(error) => Err(error),
        };
        if let Some(place) = place {
            self.contents.insert(place, found.clone());
        }
        found
    }

    /// The number of the list of the parts `ids`, charged if it is new.
    fn keep_parts(&mut self, ids: Vec<ObjId>, page: Option<ObjId>) -> Result<PartsId, Error> {
        self.read.add(ids.len());
        if let Some(known) = self.equal.get(ids.as_slice()) {
            return Ok(*known);
        }
        let size = size_of_val(ids.as_slice());
        self.held.charge(size.saturating_add(64), page)?;
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        let pairs = sorted.windows(2).filter(|pair| pair.first() == pair.last());
        let mut twice: Vec<ObjId> = pairs.filter_map(|pair| pair.first().copied()).collect();
        twice.dedup();
        self.held.charge(size_of_val(twice.as_slice()), page)?;
        let id = PartsId::try_from(self.parts.len())
            .map_err(|_| Error::new(ErrorKind::Limit, "too many lists of parts"))?;
        let ids: Arc<[ObjId]> = ids.into();
        self.equal.insert(Arc::clone(&ids), id);
        self.parts.push(Parts {
            ids,
            twice: twice.into_boxed_slice(),
        });
        Ok(id)
    }

    /// The parts of the list `id`.
    pub(crate) fn part_ids(&self, id: PartsId) -> &Arc<[ObjId]> {
        static NONE: LazyLock<Arc<[ObjId]>> = LazyLock::new(|| Arc::new([]));
        self.parts
            .get(id as usize)
            .map_or(&NONE, |parts| &parts.ids)
    }

    /// Every place of the parts `ids` in the lists of parts, ascending.
    pub(crate) fn places_of(
        &mut self,
        ids: &BTreeSet<ObjId>,
    ) -> Result<Vec<(ObjId, PartsId, u32)>, Error> {
        let mut out = Vec::new();
        for (list, parts) in (0..).zip(&self.parts) {
            self.passed.add(parts.ids.len());
            self.held.work(parts.ids.len())?;
            for (at, id) in (0..).zip(parts.ids.iter()) {
                if ids.contains(id) {
                    self.held
                        .charge(size_of::<(ObjId, PartsId, u32)>(), Some(*id))?;
                    out.push((*id, list, at));
                }
            }
        }
        out.sort_unstable();
        Ok(out)
    }

    /// Whether `part` stands in the list `id` more than once.
    pub(crate) fn twice(&self, id: PartsId, part: ObjId) -> bool {
        let parts = self.parts.get(id as usize);
        parts.is_some_and(|parts| parts.twice.binary_search(&part).is_ok())
    }

    /// The steps of a pass over `entries` entries.
    pub(crate) fn pass(&mut self, entries: usize) -> Result<(), Error> {
        self.passed.add(entries);
        self.held.work(entries)
    }

    /// Two pages have walked the list `id`: each stream behind it has two users and a link, so a
    /// third page finds nothing new there.
    fn closed(&self, id: ListId) -> bool {
        self.walked.get(id as usize).is_some_and(|pages| *pages > 1)
    }

    /// The lists that lead to one of the streams `ids`: those that have it, then those that lead to
    /// them, over the reversed edges. One pass over all entries.
    pub(crate) fn leading(&mut self, ids: &BTreeSet<ObjId>) -> Result<Vec<bool>, Error> {
        let count = self.lists.len();
        let entries: usize = self.lists.iter().map(|list| list.len()).sum();
        let edges = entries.saturating_add(4 * self.own.len());
        self.pass(edges)?;
        // The lists, then the holders; an edge is (to, from).
        let nodes = count.saturating_add(self.own.len());
        let charge = size_of::<(ListId, ListId)>()
            .saturating_mul(edges)
            .saturating_add(size_of::<(ObjId, usize)>().saturating_mul(nodes));
        self.held.charge(charge, None)?;
        let holders: Vec<ObjId> = self.own.keys().copied().collect();
        let mut back: Vec<(ListId, ListId)> = Vec::with_capacity(edges);
        // A list and a holder are charged far above a byte each: their sum fits.
        let number = |at: usize| ListId::try_from(at).unwrap_or(ListId::MAX);
        let mut marked = vec![false; nodes];
        let mut todo = Vec::new();
        for (from, list) in self.lists.iter().enumerate() {
            for entry in list {
                match entry {
                    Entry::Font(glyphs) => back.push((*glyphs, number(from))),
                    Entry::Stream(child) => {
                        if ids.contains(&child.id) {
                            todo.push(number(from));
                        }
                        let holder = child.holder.map(|holder| holders.binary_search(&holder));
                        if let Some(Ok(at)) = holder {
                            back.push((number(count + at), number(from)));
                        }
                    }
                }
            }
        }
        for (at, four) in self.own.values().enumerate() {
            back.extend(
                four.iter()
                    .flatten()
                    .flatten()
                    .map(|to| (*to, number(count + at))),
            );
        }
        back.sort_unstable();
        todo.dedup();
        while let Some(at) = todo.pop() {
            match marked.get_mut(at as usize) {
                Some(mark) if !*mark => *mark = true,
                _ => continue,
            }
            let first = back.partition_point(|(to, _)| *to < at);
            let edges = back.iter().skip(first).take_while(|(to, _)| *to == at);
            todo.extend(edges.map(|(_, from)| *from));
        }
        marked.truncate(count);
        self.held.release(charge);
        Ok(marked)
    }

    /// The entries read for the lists and passed by the walks together.
    #[cfg(test)]
    pub(crate) fn steps(&self) -> usize {
        self.read.0.get() + self.passed.0.get()
    }

    fn list(&self, id: ListId) -> &[Entry] {
        self.lists.get(id as usize).map_or(&[], |list| list)
    }

    /// The lists of the streams that `resources` reach; no resources give none.
    fn four(&mut self, doc: &Document, resources: Option<&Resources<'_>>) -> Result<Four, Error> {
        let mut four = [None; 4];
        let Some((resources, holder)) = resources.and_then(|own| Some((own, own.holder()?))) else {
            return Ok(four);
        };
        for (slot, (kind, key)) in four.iter_mut().zip(KINDS) {
            let Some(object @ (Object::Ref(_) | Object::Dict(_))) = resources.dict().get(key)
            else {
                continue;
            };
            let Some(place) = Place::of(doc, object, holder, resources.path(), key)? else {
                continue;
            };
            let at = (kind, place);
            *slot = match self.places.get(&at) {
                Some(known) => *known,
                None => {
                    let found = stand(doc, object, &mut self.held)?;
                    let list = match found.as_ref().and_then(Stand::dict) {
                        Some(dict) => self.build(doc, kind, &at.1, dict)?,
                        None => Vec::new(),
                    };
                    self.keep(at, list)
                }
            };
        }
        Ok(four)
    }

    /// The lists of the own `/Resources` of `holder`, read once per call.
    fn own(&mut self, doc: &Document, holder: Option<ObjId>) -> Result<Four, Error> {
        let Some(holder) = holder else {
            return Ok(Four::default());
        };
        if let Some(known) = self.own.get(&holder) {
            return known.clone();
        }
        let own = own_resources(doc, Some(holder));
        let four = own.and_then(|own| self.four(doc, own.as_ref()));
        self.own.insert(holder, four.clone());
        four
    }

    /// Keep the whole list `list` of what stands at `at`; an empty one is no list.
    fn keep(&mut self, at: (Kind, Place), list: Vec<Entry>) -> Option<ListId> {
        let id = self.push_list(list);
        self.places.insert(at, id);
        id
    }

    fn push_list(&mut self, list: Vec<Entry>) -> Option<ListId> {
        let id = ListId::try_from(self.lists.len()).ok()?;
        (!list.is_empty()).then(|| {
            self.lists.push(list.into_boxed_slice());
            id
        })
    }

    /// The appearances of the annotations of `page` as a list. It stays where `all` lists do and
    /// where its place stands with several pages of the call; that of one page is [`LOOKS`] until
    /// [`Lists::leave_looks`].
    fn looks(
        &mut self,
        doc: &Document,
        page: &Page<'_>,
        all: bool,
    ) -> Result<Option<ListId>, Error> {
        let Some((annots, place)) = Place::on_page(doc, page, b"Annots")? else {
            return Ok(None);
        };
        let at = place.map(|place| (Kind::Looks, place));
        if let Some(known) = at.as_ref().and_then(|at| self.places.get(at)) {
            return Ok(*known);
        }
        let list = appearances(doc, annots, page.id(), self)?;
        match at {
            Some(at) if all || self.annots.contains(&at.1) => Ok(self.keep(at, list)),
            None if all => Ok(self.push_list(list)),
            _ if list.is_empty() => Ok(None),
            _ => {
                if let Some(slot) = self.lists.get_mut(LOOKS as usize) {
                    *slot = list.into_boxed_slice();
                }
                Ok(Some(LOOKS))
            }
        }
    }

    /// Give the appearances of the page just walked back with their charge.
    fn leave_looks(&mut self) {
        if let Some(list) = self.lists.get_mut(LOOKS as usize).map(std::mem::take) {
            self.held.release(size_of_val(&*list));
        }
    }

    /// The places of the category dictionaries of `resources`, and whether they are a key. A page
    /// with a category that is present and no dictionary has none: the lookup of a name stops there,
    /// while past an absent category it goes on to the callers.
    fn key_of(&mut self, doc: &Document, resources: &Resources<'_>) -> Result<(Key, bool), Error> {
        let mut key = Key::default();
        let mut whole = true;
        let Some(holder) = resources.holder() else {
            return Ok((key, whole));
        };
        for (slot, (_, category)) in key.iter_mut().zip(CATEGORIES) {
            let Some(object) = resources.dict().get(category) else {
                continue;
            };
            let Some(place) = Place::of(doc, object, holder, resources.path(), category)? else {
                // A chain that loops has no value either, but the lookup of a name refuses it.
                whole = false;
                continue;
            };
            let found = match object {
                Object::Ref(_) => match self.stands.get(&place.holder) {
                    Some(known) => *known,
                    None => {
                        let at = stand(doc, object, &mut self.held)?;
                        let found = at.map(|at| at.dict().is_some());
                        self.stands.insert(place.holder, found);
                        found
                    }
                },
                Object::Null => None,
                other => Some(other.as_dict().is_some()),
            };
            match found {
                Some(true) => *slot = Some(place),
                Some(false) => whole = false,
                None => {}
            }
        }
        Ok((key, whole))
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
                Kind::Forms => stream_at(doc, value, &mut self.held, |stream, held| {
                    let found = subtype(doc, &stream.dict, held)?;
                    Ok(found.as_deref() == Some(b"Form"))
                })?
                .map(|id| own_child(id, false)),
                Kind::Patterns => stream_at(doc, value, &mut self.held, |_, _| Ok(true))?
                    .map(|id| own_child(id, true)),
                Kind::Masks => {
                    mask_group(doc, value, &mut self.held)?.map(|id| own_child(id, true))
                }
                // The glyph procedures are the list of the font, built by `glyphs`; the
                // appearances, by `appearances`.
                Kind::Glyphs | Kind::Looks => None,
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
        let place = Place::of(doc, value, fonts.holder, &fonts.path, name.as_bytes())?;
        let Some(place) = place else {
            return Ok(None);
        };
        let key = (Kind::Glyphs, place);
        if let Some(known) = self.places.get(&key) {
            return Ok(*known);
        }
        let at = stand(doc, value, &mut self.held)?;
        let Some(font) = at.as_ref().and_then(Stand::dict) else {
            return Ok(self.keep(key, Vec::new()));
        };
        let procs = match subtype(doc, font, &mut self.held)?.as_deref() {
            Some(b"Type3") => entry(doc, font, b"CharProcs", &mut self.held)?,
            _ => None,
        };
        let Some(procs) = procs.as_ref().and_then(Stand::dict) else {
            return Ok(self.keep(key, Vec::new()));
        };
        // The resources of the glyph procedures are the `/Resources` of the font (§9.6.5); a direct
        // font dictionary has no holder object.
        let holder = at.as_ref().and_then(Stand::id);
        let mut list = Vec::new();
        self.read.add(procs.iter().count());
        for (_, glyph) in procs.iter() {
            if let Some(id) = target(doc, glyph)? {
                let glyph = Entry::Stream(Child {
                    id,
                    holder,
                    bound: true,
                });
                self.push(&mut list, glyph, &key.1)?;
            }
        }
        Ok(self.keep(key, list))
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
///
/// A glyph procedure may stand in two Type 3 fonts, and its names are looked up in the resources of
/// the font (ISO 32000-2, 9.6.4). So a further holder of a stream already visited waits until no
/// list is left, and its lists are walked then: the first paths stay what they are.
struct Walk<H> {
    stack: Vec<(ListId, H)>,
    left: BTreeMap<ListId, usize>,
    seen: BTreeSet<ObjId>,
    /// The fonts whose lists the walk has, and the streams visited by another holder than
    /// themselves: their own lists it has not.
    fonts: BTreeSet<ObjId>,
    foreign: BTreeSet<ObjId>,
    late: VecDeque<(Child, H)>,
}

/// A stream that a [`Walk`] gives: visited for the first time, or a further holder of one.
struct Visit<H> {
    child: Child,
    hand: H,
    further: bool,
}

impl<H: Clone> Walk<H> {
    /// The walk from the lists `page` of the page resources and the appearances `looks` of its
    /// annotations.
    fn new(page: Four, looks: Option<ListId>, hand: H) -> Walk<H> {
        let mut walk = Walk {
            stack: Vec::new(),
            left: BTreeMap::new(),
            seen: BTreeSet::new(),
            fonts: BTreeSet::new(),
            foreign: BTreeSet::new(),
            late: VecDeque::new(),
        };
        walk.push(page.into_iter().chain([looks]), hand);
        walk
    }

    /// The children of the stream just visited.
    fn push(&mut self, lists: impl IntoIterator<Item = Option<ListId>>, hand: H) {
        for list in lists.into_iter().flatten() {
            self.stack.push((list, hand.clone()));
        }
    }

    /// Whether the walk has the lists of the holder of `child`, a stream it has visited.
    fn has(&self, child: &Child) -> bool {
        match child.holder {
            None => true,
            Some(holder) if holder == child.id => !self.foreign.contains(&holder),
            Some(holder) => self.fonts.contains(&holder),
        }
    }

    /// The walk takes the lists of the holder of `child`.
    fn take(&mut self, child: &Child) {
        match child.holder {
            Some(holder) if holder == child.id => {
                self.foreign.remove(&holder);
            }
            Some(font) => {
                self.fonts.insert(font);
            }
            None => {}
        }
    }

    /// The next stream of the page not visited yet, and what its caller hands to it; then the
    /// further holders of those visited.
    fn next(&mut self, lists: &mut Lists) -> Result<Option<Visit<H>>, Error> {
        loop {
            let Some((id, hand)) = self.stack.last() else {
                let Some((child, hand)) = self.late.pop_front() else {
                    return Ok(None);
                };
                if self.has(&child) {
                    continue;
                }
                self.take(&child);
                return Ok(Some(Visit {
                    child,
                    hand,
                    further: true,
                }));
            };
            if lists.closed(*id) {
                self.stack.pop();
                continue;
            }
            let list = lists.list(*id);
            let left = self.left.entry(*id).or_insert(list.len());
            let next = left.checked_sub(1).and_then(|last| list.get(last)).copied();
            let Some(next) = next else {
                self.stack.pop();
                continue;
            };
            if let Entry::Font(glyphs) = next
                && !lists.closed(glyphs)
            {
                let count = lists.list(glyphs).len();
                if self.left.get(&glyphs).map_or(count, |left| *left) > 0 {
                    let hand = hand.clone();
                    self.stack.push((glyphs, hand));
                    continue;
                }
            }
            lists.pass(1)?;
            if let Some(left) = self.left.get_mut(id) {
                *left -= 1;
            }
            let Entry::Stream(child) = next else {
                continue;
            };
            let hand = hand.clone();
            if self.seen.insert(child.id) {
                if child.holder != Some(child.id) {
                    self.foreign.insert(child.id);
                }
                self.take(&child);
                return Ok(Some(Visit {
                    child,
                    hand,
                    further: false,
                }));
            }
            if !self.has(&child) {
                self.late.push_back((child, hand));
            }
        }
    }
}

/// The places of the seven category dictionaries of a page, `None` for an absent one: the names of
/// the page's dictionaries and those that the streams reached from them borrow depend on these
/// alone.
type Key = [Option<Place>; 7];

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
/// have are a kept set: `names` is its place in `Taken::results`, and `own` is empty.
#[derive(Clone)]
pub(crate) struct Pass {
    pub(crate) scan: Rc<Scan>,
    own: Rc<Names>,
    names: Option<usize>,
}

/// The union of the taken names of the pages `pages` (numbers from 1). A number out of range is
/// `edit.argument`; a page that cannot be read gives its error. The decompression budget is per
/// page, the stream cache and the bound of what the call keeps (`Limits::held`) per call.
pub fn taken_names(doc: &Document, pages: &[usize]) -> Result<BTreeSet<(Category, Name)>, Error> {
    Taken::new(doc, pages, true)?.union(pages)
}

/// The taken names of each page of `pages` in the categories `of` that begin with `prefix`, in the
/// order of `pages`. Pages with the same names share one set. The sets and what the walk keeps take at
/// most `held` bytes; beyond it, `Limit`.
///
/// A page has the names, and may take the steps and the reads, of a call of [`taken_names`] for it
/// alone; what several pages have is read once. What a comparison of pages costs is bounded for the
/// call ([`STEPS`]), and beyond that a page is read by itself.
pub fn taken_by_page(
    doc: &Document,
    pages: &[usize],
    of: &'static [Category],
    prefix: &[u8],
    held: usize,
) -> Result<Vec<Arc<BTreeSet<Name>>>, Error> {
    let limits = crate::Limits {
        held,
        ..limits(doc)
    };
    Taken::apart(doc, pages, prefix, limits, STEPS)?.each(pages, of)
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
    /// The lists of parts that stand with several pages of the call, and their passes.
    shared: BTreeMap<PartsId, Vec<(Pass, Answers)>>,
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
    /// For [`taken_by_page`]: each page is a call of its own but for what it finds read, and these are
    /// the steps left for the comparisons of the whole call. `None`: one counter for the pages, and out
    /// of steps is an error.
    apart: Option<u64>,
    /// The names of [`Taken::avoid`] are those that begin so.
    prefix: Vec<u8>,
    /// The answers compared.
    compared: Count,
}

/// Whether the frame `frame` gives the answers `answers`. The lookups take the steps of the call; of a
/// walk apart ([`Taken::apart`]) those of its comparisons: one that they cut off is no match.
fn fits(
    doc: &Document,
    frame: &Frame<'_>,
    answers: &Answers,
    apart: &mut Option<u64>,
    compared: &Count,
) -> Result<bool, Error> {
    let steps = &frame.steps;
    let Some(left) = apart else {
        let same = same_answers(doc, frame, answers, false, compared);
        steps.check()?;
        return Ok(same);
    };
    if *left == 0 {
        return Ok(false);
    }
    let own = (steps.left.replace(*left), steps.over.replace(false));
    let same = same_answers(doc, frame, answers, true, compared);
    *left = steps.left.replace(own.0);
    let over = steps.over.replace(own.1);
    if over {
        *left = 0;
    }
    Ok(same && !over)
}

impl<'d> Taken<'d> {
    /// The walk of [`taken_by_page`], with `steps` for its comparisons.
    fn apart(
        doc: &'d Document,
        pages: &[usize],
        prefix: &[u8],
        limits: crate::Limits,
        steps: u64,
    ) -> Result<Taken<'d>, Error> {
        let mut walk = Taken::building(doc, pages, true, limits, Held::new(&limits), true)?;
        walk.apart = Some(steps);
        walk.prefix = prefix.to_vec();
        Ok(walk)
    }

    /// [`Taken::avoid`] for each page of `pages` as a call of its own: steps and work start anew, and a
    /// stream read for another page is no repeat. The answers that the steps remember go with them: they
    /// have no other bound.
    fn each(&mut self, pages: &[usize], of: &'static [Category]) -> Result<Vec<Forms>, Error> {
        let mut out = Vec::with_capacity(pages.len());
        for &number in pages {
            self.steps = Steps::new();
            self.lists.held.work = self.limits.work;
            out.push(self.avoid(number, of)?);
        }
        Ok(out)
    }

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
        Taken::spending(doc, pages, names, limits, Held::new(&limits))
    }

    /// [`Taken::within`] on what `held` has left: the call has kept something before its walk.
    pub(crate) fn spending(
        doc: &'d Document,
        pages: &[usize],
        names: bool,
        limits: crate::Limits,
        held: Held,
    ) -> Result<Taken<'d>, Error> {
        Taken::building(doc, pages, names, limits, held, false)
    }

    /// [`Taken::spending`]; `apart`: the work starts anew for each page.
    fn building(
        doc: &'d Document,
        pages: &[usize],
        names: bool,
        limits: crate::Limits,
        held: Held,
        apart: bool,
    ) -> Result<Taken<'d>, Error> {
        let mut lists = Lists::within(held);
        let mut annots: BTreeMap<Place, usize> = BTreeMap::new();
        let mut count: BTreeMap<PartsId, usize> = BTreeMap::new();
        let mut keys: BTreeMap<u64, usize> = BTreeMap::new();
        for &number in pages {
            let Some(Ok(page)) = doc.page(number) else {
                continue;
            };
            if apart {
                lists.held.work = limits.work;
            }
            if names {
                match lists.key_of(doc, page.resources()) {
                    Ok((key, whole)) => {
                        let whole = whole.then(|| hash_of(&key));
                        for hash in dictionaries_of(key).map(|at| hash_of(&at)).chain(whole) {
                            *keys.entry(hash).or_default() += 1;
                        }
                    }
                    Err(error) if lists.held.over() => return Err(error),
                    Err(_) => {}
                }
                if let Ok(Some((_, Some(place)))) = Place::on_page(doc, &page, b"Annots") {
                    *annots.entry(place).or_default() += 1;
                }
            }
            match lists.parts(doc, &page) {
                Ok(parts) if lists.part_ids(parts).is_empty() => {}
                Ok(parts) => *count.entry(parts).or_default() += 1,
                Err(error) if lists.held.over() => return Err(error),
                Err(_) => {}
            }
        }
        let annots = annots.into_iter().filter(|(_, pages)| *pages > 1);
        lists.annots = annots.map(|(place, _)| place).collect();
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
            apart: None,
            prefix: Vec::new(),
            compared: Count::default(),
        })
    }

    /// The budget of what the call keeps.
    pub(crate) fn held(&mut self) -> &mut Held {
        &mut self.lists.held
    }

    /// `count` names go into a set of a page or of the call.
    fn count_names(&mut self, count: usize) -> Result<(), Error> {
        self.names.add(count);
        self.lists.held.work(count)
    }

    /// A scanner pass over the content of the page `page` (the page frame); a shared set of parts
    /// comes from the cache of the call with the same answers. Unpacking is charged to the page
    /// budget `budget`.
    pub(crate) fn content(&mut self, page: &Page<'d>, budget: &mut Budget) -> Result<Pass, Error> {
        let doc = self.doc;
        let frame = Frame::page(page, &self.steps);
        let parts = self.lists.parts(doc, page)?;
        if let Some(variants) = self.shared.get(&parts) {
            for (pass, answers) in variants {
                if fits(doc, &frame, answers, &mut self.apart, &self.compared)? {
                    return Ok(pass.clone());
                }
            }
        }
        // Out of comparisons a content is read for its page alone.
        let keeps = self.apart != Some(0);
        let content = page_content(doc, page, budget)?;
        let found = scan_in(doc, &content, &frame, &self.limits, &mut self.lists.held);
        self.steps.check()?;
        let (scan, names, answers) = found?;
        let Some(variants) = self.shared.get_mut(&parts).filter(|_| keeps) else {
            return Ok(Pass {
                scan: Rc::new(scan),
                own: Rc::new(names),
                names: None,
            });
        };
        // A page alone reads its content once.
        if !variants.is_empty() && self.apart.is_none() {
            self.repeat.charge(content.bytes.len(), None)?;
        }
        // What the edit needs stays: the end and isolation classes, and the names.
        self.names.add(names.len());
        self.lists.held.work(names.len())?;
        let names = self.lists.held.pairs(names, page.id())?;
        let weight = pass_weight(std::iter::empty(), &answers);
        self.lists.held.charge(weight, page.id())?;
        let pass = Pass {
            scan: Rc::new(scan),
            own: Rc::default(),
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
            .filter(|(category, name)| {
                of.contains(category)
                    && name.as_bytes().starts_with(&self.prefix)
                    && !base.contains(name)
            })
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
        let sets: Vec<Arc<Names>> = dicts
            .iter()
            .filter_map(|at| Some(Arc::clone(&kept.get(*at)?.1)))
            .collect();
        for set in sets {
            self.count_names(set.len())?;
            let these = set
                .iter()
                .filter(|(_, name)| name.as_bytes().starts_with(&self.prefix));
            names.extend(these.map(|(_, name)| name.clone()));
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
        if let Some(Some(set)) = self.results.get(at).cloned() {
            self.count_names(set.len())?;
            let these = set.iter().filter(|(category, name)| {
                of.contains(category) && name.as_bytes().starts_with(&self.prefix)
            });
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
        self.count_names(base.len().saturating_add(more.len()))?;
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
        let (key, whole) = self.lists.key_of(self.doc, resources)?;
        let mut dicts = Vec::new();
        for at in dictionaries_of(key.clone()) {
            if let Some(known) = self.places.get(&at) {
                dicts.push(*known);
                continue;
            }
            let names = self.dict_names(resources.dict(), at.0)?;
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

    /// The names of the category `category` in a `/Resources` dictionary.
    fn dict_names(&mut self, resources: &Dict, category: Category) -> Result<Names, Error> {
        let mut names = Names::new();
        let key = category_key(category);
        if let Some(at) = entry(self.doc, resources, key, &mut self.lists.held)?
            && let Some(entries) = at.dict()
        {
            self.count_names(entries.iter().count())?;
            names.extend(entries.iter().map(|(name, _)| (category, name.clone())));
        }
        Ok(names)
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
        own.extend(pass.own.iter().cloned());
        let looks = self.lists.looks(self.doc, page, false)?;
        // The order of the walk decides the frame of a stream reached both ways, so a page with
        // appearances is walked by itself.
        let whole = shared.filter(|_| looks.is_none());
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
    /// the appearances `looks` of its annotations, which leave where no other page has them.
    fn borrowed(
        &mut self,
        page: &Page<'d>,
        looks: Option<ListId>,
        budget: &mut Budget,
    ) -> Result<Names, Error> {
        let doc = self.doc;
        let mut taken = Names::new();
        // Each stream has the caller's frame (the lookup of the inline image space name).
        let page_frame = Rc::new(Frame::page(page, &self.steps));
        let lists = self.lists.four(doc, Some(page.resources()))?;
        let mut walk = Walk::new(lists, looks, page_frame);
        // By stream: the further holders come last and are left, as the order decides the frames.
        while let Some(Visit {
            child,
            hand: caller,
            further: false,
        }) = walk.next(&mut self.lists)?
        {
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
                let mut found = None;
                for (reached, answers) in variants {
                    if fits(doc, &frame, answers, &mut self.apart, &self.compared)? {
                        found = Some(Rc::clone(reached));
                        break;
                    }
                }
                hit = found.map(|reached| (reached, frame));
            }
            let (reached, frame) = match hit {
                Some(found) => found,
                None => {
                    let own = own_resources(doc, child.holder)?;
                    let frame = Frame::called(own, child.bound, &caller, &self.limits)?;
                    // A page alone reads a stream once.
                    let repeat = repeated && self.apart.is_none();
                    let repeat = repeat.then_some(&mut self.repeat);
                    let lists = &mut self.lists;
                    let Some((reached, answers)) =
                        reach(doc, child, &frame, &self.limits, budget, repeat, lists)?
                    else {
                        continue;
                    };
                    self.steps.check()?;
                    let reached = Rc::new(reached);
                    // Out of comparisons a stream is read for its page alone.
                    if self.apart != Some(0) {
                        let names = reached.borrowed.iter().map(|(_, name)| name);
                        let weight = pass_weight(names, &answers);
                        self.lists.held.charge(weight, Some(child.id))?;
                        let variants = self.cache.entry(key).or_default();
                        variants.push((Rc::clone(&reached), answers));
                    }
                    (reached, frame)
                }
            };
            // A name costs its copy and its place in the set.
            self.lists.held.work(2 * reached.borrowed.len())?;
            taken.extend(reached.borrowed.iter().cloned());
            walk.push(reached.lists, Rc::new(frame));
        }
        self.lists.leave_looks();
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

/// The numbers of the `/Contents` parts (a direct part is the holder's number).
fn parts_of(parts: &[ifpdf_model::Value]) -> Vec<ObjId> {
    parts
        .iter()
        .map(|part| part.id().unwrap_or_else(|| part.holder()))
        .collect()
}

/// The answers `answers` in the frame `frame` are the same. At a page each takes the steps of one
/// frame, or the pages of a shared content times its names would have no bound; at a stream the
/// lookup through the callers takes them, but for a name they remember: `each` takes them there too.
/// Out of steps is `false`: the caller checks them.
fn same_answers(
    doc: &Document,
    frame: &Frame<'_>,
    answers: &Answers,
    each: bool,
    compared: &Count,
) -> bool {
    let lookup = Lookup::Frame(frame);
    let each = each || frame.caller.is_none();
    answers.iter().all(|(name, components)| {
        if each && !frame.steps.take(name_steps(name.len())) {
            return false;
        }
        compared.add(1);
        inline_components(doc, &lookup, &Object::Name(Name::new(name.clone()))) == *components
    })
}

/// A scanner pass over `content` in the frame `frame`: the scan, its distinct names and the lookup
/// answers at the callers.
fn scan_in(
    doc: &Document,
    content: &Content,
    frame: &Frame<'_>,
    limits: &crate::Limits,
    held: &mut Held,
) -> Result<(Scan, Names, Answers), Error> {
    let held = RefCell::new(held);
    let answers = RefCell::new(Answers::new());
    let weight = Cell::new(0usize);
    let refused = RefCell::new(None);
    let lookup = Lookup::Frame(frame);
    let space = |object: &Object| {
        let before = frame.borrowed.replace(false);
        let components = inline_components(doc, &lookup, object);
        if frame.borrowed.get()
            && let Object::Name(name) = object
        {
            let mut answers = answers.borrow_mut();
            let size = name_weight(name.as_bytes().len());
            if !answers.contains_key(name.as_bytes()) && refused.borrow().is_none() {
                match held.borrow_mut().charge(size, None) {
                    Ok(()) => {
                        weight.set(weight.get() + size);
                        answers.insert(name.as_bytes().to_vec(), components);
                    }
                    Err(failure) => *refused.borrow_mut() = Some(failure),
                }
            }
        }
        frame.borrowed.set(before || frame.borrowed.get());
        components
    };
    let scan = scan_content(content, &limits.operands, &space, &held);
    held.borrow_mut().release(weight.get());
    match refused.into_inner() {
        Some(failure) => Err(failure),
        None => {
            let (scan, names) = scan?;
            Ok((scan, names, answers.into_inner()))
        }
    }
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
    let (_, names, answers) = scan_in(doc, &content, frame, limits, &mut lists.held)?;
    let own = frame.resources.clone();
    let mut borrowed = BTreeSet::new();
    for (category, name) in names {
        let present = match &own {
            Some(own) => own.lookup(category, name.as_bytes())?.value.is_some(),
            None => false,
        };
        if !present {
            borrowed.insert((category, name));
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
    held: &mut Held,
    take: impl Fn(&Stream, &mut Held) -> Result<bool, Error>,
) -> Result<Option<ObjId>, Error> {
    let Some(at) = stand(doc, value, held)? else {
        return Ok(None);
    };
    Ok(match at.stream() {
        Some(stream) if take(stream, held)? => at.id(),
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
fn mask_group(doc: &Document, state: &Object, held: &mut Held) -> Result<Option<ObjId>, Error> {
    let Some(state) = stand(doc, state, held)? else {
        return Ok(None);
    };
    let Some(state) = state.dict() else {
        return Ok(None);
    };
    let Some(mask) = entry(doc, state, b"SMask", held)? else {
        return Ok(None);
    };
    match mask.dict().and_then(|mask| mask.get(b"G")) {
        Some(group) => target(doc, group),
        None => Ok(None),
    }
}

/// The name `/Subtype` of `dict`, through a reference as the interpreter reads it. An object read
/// before that is large (`Store::heavy`) is no name.
fn subtype(doc: &Document, dict: &Dict, held: &mut Held) -> Result<Option<Vec<u8>>, Error> {
    if let Some(Object::Ref(id)) = dict.get(b"Subtype")
        && let Some(end) = end_of(doc, *id)?
        && doc.store().heavy(end)
    {
        return Ok(None);
    }
    let found = entry(doc, dict, b"Subtype", held)?;
    Ok(found
        .as_ref()
        .and_then(Stand::object)
        .and_then(Object::as_name)
        .map(<[u8]>::to_vec))
}

/// The `/AP` appearances of the annotations of the array `annots` of the page `id` (`/N`, `/R`,
/// `/D`, all states), each charged.
fn appearances(
    doc: &Document,
    annots: &Object,
    id: Option<ObjId>,
    lists: &mut Lists,
) -> Result<Vec<Entry>, Error> {
    let mut out = Vec::new();
    let Lists { held, read, .. } = lists;
    let Some(annots) = stand(doc, annots, held)? else {
        return Ok(out);
    };
    let Some(Object::Array(annots)) = annots.object() else {
        return Ok(out);
    };
    read.add(annots.len());
    let mut push = |look: ObjId, held: &mut Held| -> Result<(), Error> {
        held.charge(size_of::<Entry>(), id)?;
        out.push(own_child(look, true));
        Ok(())
    };
    for annot in annots {
        let Some(annot) = stand(doc, annot, held)? else {
            continue;
        };
        let Some(annot) = annot.dict() else {
            continue;
        };
        let Some(ap) = entry(doc, annot, b"AP", held)? else {
            continue;
        };
        let Some(ap) = ap.dict() else {
            continue;
        };
        for key in [&b"N"[..], b"R", b"D"] {
            let Some(view) = entry(doc, ap, key, held)? else {
                continue;
            };
            if let (Some(_), Some(id)) = (view.stream(), view.id()) {
                push(id, held)?;
                continue;
            }
            let Some(states) = view.dict() else {
                continue;
            };
            for (_, state) in states.iter() {
                if let Some(id) = stream_at(doc, state, held, |_, _| Ok(true))? {
                    push(id, held)?;
                }
            }
        }
    }
    Ok(out)
}

/// The first path to a stream in the by-span edit index: the page where it was found first (by
/// ascending numbers), the holder of its resources, whether the frame is bound, and the calling
/// stream (`None` is the page). The chain of callers ends at this page: the caller was found
/// earlier on the same page. And the second page that reaches the stream; 0 is none.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    pub(crate) page: u32,
    pub(crate) second: u32,
    pub(crate) holder: Option<ObjId>,
    pub(crate) bound: bool,
    pub(crate) caller: Option<ObjId>,
}

/// The streams reachable from the page `number` through its resources and the `/AP` of its
/// annotations (forms, patterns, soft mask groups, Type 3 glyph procedures, annotation appearances
/// and their forms), without the `/Contents` parts: the 'stream → pages' index of the by-span edit
/// (R14). Without recursion; `lists` holds the lists of streams, shared by all pages; `links` gets
/// the first path to each stream (the name lookup at the callers) and its first two pages. The
/// result is where the page starts. The pages come in ascending order, and a list that two of them
/// have walked is not walked again.
pub(crate) fn page_streams(
    doc: &Document,
    number: u32,
    page: &Page<'_>,
    lists: &mut Lists,
    links: &mut BTreeMap<ObjId, Link>,
) -> Result<Roots, Error> {
    let [forms, patterns, masks, fonts] = lists.four(doc, Some(page.resources()))?;
    let looks = lists.looks(doc, page, true)?;
    let mut walk = Walk::new([forms, patterns, masks, fonts], looks, None);
    let mut met = Vec::new();
    while let Some(visit) = walk.next(lists)? {
        walk.push(lists.own(doc, visit.child.holder)?, Some(visit.child.id));
        if !visit.further {
            met.push((visit.child, visit.hand));
        }
    }
    // The page is read: an error before this leaves no trace of it.
    for (child, caller) in met {
        match links.entry(child.id) {
            btree_map::Entry::Occupied(mut link) => {
                let link = link.get_mut();
                if link.page != number && link.second == 0 {
                    link.second = number;
                }
            }
            btree_map::Entry::Vacant(link) => {
                let size = size_of::<(ObjId, Link)>();
                lists.held.charge(size, Some(child.id))?;
                link.insert(Link {
                    page: number,
                    second: 0,
                    holder: child.holder,
                    bound: child.bound,
                    caller,
                });
            }
        }
    }
    lists.walked.resize(lists.lists.len(), 0);
    for list in walk.left.keys() {
        if let Some(pages) = lists.walked.get_mut(*list as usize) {
            *pages = pages.saturating_add(1);
        }
    }
    Ok([forms, patterns, masks, fonts, looks])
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
    let Some(page) = doc.page(first.page as usize).transpose()? else {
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
    use std::collections::BTreeSet;
    use std::mem::size_of;

    use ifpdf_model::{Category, Document, Error, ErrorKind, Name, ObjId, Warning};

    use super::super::files::{document, document_within, form, least, stream};
    use super::super::place::{PagePlan, plans};
    use super::{Entry, Lists, Names, Taken, page_streams};

    /// What a row of T2 runs: the plans of all pages without or with the taken names, their union,
    /// or an edit by span.
    #[derive(Clone, Copy)]
    enum Run {
        Scan,
        Plan,
        Union,
        /// An edit in place of the bytes 3…5 of a stream: a part, or a form.
        Part(u32),
        Form(u32),
    }

    fn run(doc: &Document, what: Run, pages: &[usize], held: usize) -> Result<(), Error> {
        let limits = crate::Limits {
            held,
            ..super::limits(doc)
        };
        if let Run::Part(id) | Run::Form(id) = what {
            let id = super::ObjId::new(id, 0);
            let stream = match what {
                Run::Form(_) => crate::events::StreamRef::Object(id),
                _ => crate::events::StreamRef::Contents { part: 1, id },
            };
            let at = |offset| crate::events::Pos { stream, offset };
            let span = crate::events::Span {
                from: at(3),
                to: at(5),
            };
            let mut edit = super::super::Rewrite::new();
            edit.replace(super::super::Scope::Object, span, b"TJ".to_vec());
            return edit.prepare_within(doc, &limits, false).map(|_| ());
        }
        let mut walk = Taken::within(doc, pages, !matches!(what, Run::Scan), limits)?;
        match what {
            Run::Part(_) | Run::Form(_) => Ok(()),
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
        // What stays is told from what the scan of one stream holds for its time: two streams have
        // a half each, and two pages share each of them.
        let state = |k: usize| format!("/{} gs\n", short(k));
        let halves = |make: &dyn Fn(&str, &str) -> String, text: &dyn Fn(usize) -> String| {
            [0, M / 2].map(|from| make("", &each(M / 2, |k| text(from + k))))
        };
        let two = "/Resources << /XObject << /X 3 0 R /Y 4 0 R >> >>";
        let shared = [3, 3, 4, 4].map(|part| format!("/Contents {part} 0 R"));
        let look = "<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP << /N 3 0 R >> >>";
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
                document(&halves(&form, &image), &one(two)),
                Run::Plan,
                2 * M * LONG,
            ),
            (
                "answers of a shared content",
                document(&halves(&stream, &image), &shared),
                Run::Scan,
                2 * M * LONG,
            ),
            (
                "borrowed names of a stream",
                document(&halves(&form, &state), &one(two)),
                Run::Plan,
                M * 100,
            ),
            (
                "names of a shared content",
                document(&halves(&stream, &state), &shared),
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
                // A page's own names are dropped with it: the scan alone charges them.
                "names of a scan",
                document(&[stream("", &each(M, state))], &one("/Contents 3 0 R")),
                Run::Scan,
                M * 100,
            ),
            (
                "names of inline image spaces",
                document(&[stream("", &each(M, image))], &one("/Contents 3 0 R")),
                Run::Scan,
                2 * M * LONG,
            ),
            (
                "appearances of several pages",
                document(
                    &[
                        form("", ""),
                        look.into(),
                        format!("[{}]", "4 0 R ".repeat(M)),
                    ],
                    &vec!["/Annots 5 0 R".to_string(); 2],
                ),
                Run::Union,
                M * size_of::<Entry>(),
            ),
            (
                "parts of an index",
                document(
                    &vec![stream("", "() Tj"); M],
                    &one(&format!(
                        "/Contents [{}]",
                        each(M, |k| format!("{} 0 R ", 3 + k))
                    )),
                ),
                Run::Part(4),
                // The list and the users.
                M * (8 + 16),
            ),
            (
                "places and borders of a part",
                document(
                    &[
                        stream("", "x) Tj (y"),
                        stream("", "(y"),
                        stream("", "x) Tj"),
                    ],
                    &one(&format!("/Contents [4 0 R {} 5 0 R]", "3 0 R ".repeat(M))),
                ),
                Run::Part(3),
                // The list, the places and the borders.
                M * (8 + 16 + 16),
            ),
            (
                "links of an index",
                document(
                    &[
                        vec![format!(
                            "<< {} >>",
                            each(M, |k| format!("/{k} {} 0 R ", 4 + k))
                        )],
                        vec![form("", "() Tj"); M],
                    ]
                    .concat(),
                    &one("/Resources << /XObject 3 0 R >>"),
                ),
                Run::Form(4),
                M * (size_of::<Entry>() + size_of::<(super::ObjId, super::Link)>()),
            ),
            (
                "pages of an index",
                document(
                    &[form("", "() Tj")],
                    &vec!["/Resources << /XObject << /X 3 0 R >> >>".to_string(); M],
                ),
                Run::Form(3),
                // A page and its list; the edges to it.
                M * (size_of::<super::Roots>()
                    + size_of::<Option<ObjId>>()
                    + size_of::<super::PartsId>()
                    + size_of::<Entry>()
                    + 8),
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
        // The names of a scan are given back with it: 100 pages of their own names pass under what
        // two such pages weigh.
        let content = |page| {
            let names = each(M, |k| format!("/P{page}N{k:0100} gs "));
            stream("", &names)
        };
        let own = document(
            &(0..100).map(content).collect::<Vec<_>>(),
            &(0..100)
                .map(|page| format!("/Contents {} 0 R", 3 + page))
                .collect::<Vec<_>>(),
        );
        let need = least(|held| run(&own, Run::Scan, &[100], held).is_ok());
        assert!(need >= M * 100, "names of a page: {need}");
        let pages: Vec<usize> = (1..=100).collect();
        run(&own, Run::Scan, &pages, 2 * need).expect("names of 100 pages");
        // The appearances of a page are given back: two pages need what one needs.
        let annots = format!("/Annots [{}]", "4 0 R ".repeat(M));
        let doc = document(&[form("", ""), look.into()], &vec![annots; 2]);
        let need = |pages: &[usize]| least(|held| run(&doc, Run::Union, pages, held).is_ok());
        let single = need(&[1]);
        assert!(single >= M * size_of::<Entry>(), "appearances: {single}");
        assert_eq!(need(&[1, 2]), single, "appearances of the second page");
    }

    /// What stays a product has a price: the walks of pages that are not alike over one list, the
    /// names that one form lends to each of them, the annotations over one `/AP` of many states,
    /// and two large objects that take turns in the cache. Less work than the product is `Limit`.
    ///
    #[test]
    fn a_product_costs_work() {
        const P: usize = 100;
        const N: usize = 1_000;
        let unlike = |objects: &[String]| {
            let page = |k| format!("/Resources << /XObject 4 0 R /Font << /F{k} null >> >>");
            document(objects, &(0..P).map(page).collect::<Vec<_>>())
        };
        let walks = unlike(&[
            form("", ""),
            format!("<< {} >>", each(N, |k| format!("/X{k} 3 0 R "))),
        ]);
        let page = |k| format!("/Resources << /ColorSpace 3 0 R /Font << /F{k} null >> >>");
        let sets = document(
            &[format!(
                "<< {} >>",
                each(N, |k| format!("/C{k} /DeviceGray "))
            )],
            &(0..P).map(page).collect::<Vec<_>>(),
        );
        let names = each(N, |k| format!("/N{k} gs "));
        let loans = unlike(&[form("", &names), "<< /X 3 0 R >>".into()]);
        let annot = "<< /Type /Annot /Subtype /Stamp /AP 4 0 R >> ";
        let states = document(
            &[
                form("", ""),
                "<< /N 5 0 R >>".into(),
                format!("<< {} >>", each(N, |k| format!("/S{k} 3 0 R "))),
            ],
            &[format!("/Annots [{}]", annot.repeat(P))],
        );
        const ITEMS: usize = 1_500;
        let large = form(&format!("/Z [{}]", "0 ".repeat(ITEMS)), "");
        let turns = document_within(
            &[
                large.clone(),
                large,
                format!("<< {} >>", each(N, |k| format!("/X{k} {} 0 R ", 3 + k % 2))),
            ],
            &["/Resources << /XObject 5 0 R >>".into()],
            &ifpdf_model::Limits {
                cache_items: 2_000,
                ..ifpdf_model::Limits::default()
            },
        );
        type Ask = fn(&mut Taken<'_>, &[usize]) -> Result<(), Error>;
        let union: Ask = |taken, pages| taken.union(pages).map(drop);
        // Each page has a set of its own: the shared names and its font.
        let apart: Ask = |taken, pages| {
            let of = &[Category::ColorSpace, Category::Font];
            pages
                .iter()
                .try_for_each(|page| taken.avoid(*page, of).map(drop))
        };
        // The appearances are passed once each and read at three steps and more.
        let rows = [
            ("walks", union, walks, P * N),
            ("sets", apart, sets, P * N),
            ("loans", union, loans, 2 * P * N),
            ("states", union, states, 3 * P * N),
            ("turns", union, turns, N * ITEMS),
        ];
        for (label, ask, doc, product) in rows {
            let pages: Vec<usize> = (1..=doc.page_count()).collect();
            let run = |work| {
                let limits = crate::Limits {
                    work,
                    ..super::limits(&doc)
                };
                ask(&mut Taken::within(&doc, &pages, true, limits)?, &pages)
            };
            let error = run(product as u64 - 1).expect_err(label);
            assert_eq!(error.kind, ErrorKind::Limit, "{label}: {error}");
            assert!(error.message.contains("work"), "{label}: {error}");
            run(crate::Limits::default().work).expect(label);
        }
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
    type Path = (ObjId, u32, Option<ObjId>, bool, Option<ObjId>);

    /// The streams of the page 1 and the paths to them.
    fn streams(doc: &Document, held: usize) -> Result<(Vec<ObjId>, Vec<Path>), Error> {
        let page = doc.page(1).unwrap().unwrap();
        let mut links = std::collections::BTreeMap::new();
        let limits = crate::Limits {
            held,
            ..super::limits(doc)
        };
        let mut memo = Lists::within(super::Held::new(&limits));
        page_streams(doc, 1, &page, &mut memo, &mut links)?;
        let seen = links.keys().copied().collect();
        let links = links
            .iter()
            .map(|(id, link)| (*id, link.page, link.holder, link.bound, link.caller))
            .collect();
        Ok((seen, links))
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
        let annots = format!("[{}]", "4 0 R ".repeat(M));
        let rows: [Row<'_>; 7] = [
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
                leaf.clone(),
                forms.clone(),
                "/Annots [4 0 R] /Resources << /XObject ",
                " >>",
            ),
            (
                // Annotations without a drawing are no appearances to walk.
                "/XObject with links",
                leaf.clone(),
                forms.clone(),
                "/Annots [<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] >>] /Resources << /XObject ",
                " >>",
            ),
            ("one /Annots", leaf, annots, "/Annots ", ""),
        ];
        for (label, leaf, dict, before, after) in rows {
            let file = |pages: usize, shared: bool| {
                let value = if shared { "5 0 R" } else { &dict };
                document(
                    &[leaf.clone(), look.to_string(), dict.clone()],
                    &vec![format!("{before}{value}{after}"); pages],
                )
            };
            // The entries read and passed, those of the dictionaries of the pages alone, the names,
            // and the entries read for the lists.
            let read = |doc: &Document| {
                let pages: Vec<usize> = (1..=doc.page_count()).collect();
                let mut walk = Taken::new(doc, &pages, true).unwrap();
                let names = walk.union(&pages).unwrap();
                let names_read = walk.names.0.get();
                let lists = &walk.lists;
                let all = names_read + lists.read.0.get() + lists.passed.0.get();
                (all, names_read, names, lists.read.0.get())
            };
            let (ten, twenty) = (read(&file(10, true)), read(&file(20, true)));
            assert!(twenty.1 + twenty.3 >= 1, "{label}");
            if label == "one /Annots" {
                // Each page walks the appearances, and none reads them again.
                assert_eq!((ten.3, twenty.3), (M, M), "{label}");
            } else if label == "/XObject with an appearance" {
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

    /// The `/XObject` names that begin with `prefix` of each page of `doc` alone, by [`taken_names`].
    fn alone(doc: &Document, prefix: &[u8]) -> Vec<BTreeSet<Name>> {
        let names = |number| {
            let names = super::taken_names(doc, &[number]).unwrap();
            let these = names.into_iter().filter(|(category, name)| {
                *category == Category::XObject && name.as_bytes().starts_with(prefix)
            });
            these.map(|(_, name)| name).collect()
        };
        (1..=doc.page_count()).map(names).collect()
    }

    /// The walk of [`taken_by_page`](super::taken_by_page) over all pages of `doc`, and what it gives.
    fn apart<'d>(
        doc: &'d Document,
        prefix: &[u8],
        limits: crate::Limits,
        steps: u64,
    ) -> Result<(Taken<'d>, Vec<super::Forms>), Error> {
        let pages: Vec<usize> = (1..=doc.page_count()).collect();
        let mut walk = Taken::apart(doc, &pages, prefix, limits, steps)?;
        let names = walk.each(&pages, &[Category::XObject])?;
        Ok((walk, names))
    }

    fn same(names: &[super::Forms], alone: &[BTreeSet<Name>]) -> bool {
        names.len() == alone.len() && names.iter().zip(alone).all(|(one, other)| **one == *other)
    }

    /// Each page has the names it has alone, whatever it shares; equal names are one set; what the walk
    /// reads does not grow with the pages.
    #[test]
    fn the_names_by_page_are_those_of_each_page_alone() {
        let shared = each(200, |k| format!("/Im{k} 6 0 R /TPs{k} 6 0 R "));
        let objects = [
            stream("", "/TPcontent Do /X Do /Y Do"),
            stream("", "/TPother Do"),
            // It has no `/Resources` and borrows.
            form("", "/TPborrowed Do"),
            form("/Resources << >>", "q Q"),
            format!("<< {shared} /X 5 0 R >>"),
        ];
        let own = |k: usize| format!("/Resources << /XObject << /TPown{k} 6 0 R /Y 5 0 R >> >>");
        let pages = |more: usize| {
            let mut pages = vec![
                "/Contents 3 0 R /Resources << /XObject 7 0 R >>".to_owned(),
                format!("/Contents 3 0 R {}", own(1)),
                format!("/Contents 4 0 R {}", own(2)),
                "/Contents 4 0 R /Resources << /XObject 7 0 R >>".to_owned(),
                "/Contents 4 0 R".to_owned(),
            ];
            let same = "/Contents 3 0 R /Resources << /XObject 7 0 R >>".to_owned();
            pages.extend(std::iter::repeat_n(same, more));
            pages
        };
        let mut read = Vec::new();
        for more in [1, 101] {
            let doc = document(&objects, &pages(more));
            for prefix in [&b"TP"[..], b""] {
                let limits = super::limits(&doc);
                let (walk, names) = apart(&doc, prefix, limits, super::STEPS).unwrap();
                assert!(same(&names, &alone(&doc, prefix)), "{prefix:?}");
                assert!(std::sync::Arc::ptr_eq(&names[0], &names[5]));
                let public =
                    super::taken_by_page(&doc, &[3, 1], &[Category::XObject], prefix, 1 << 28);
                assert_eq!(public.unwrap(), [names[2].clone(), names[0].clone()]);
                read.push(walk.lists.read.0.get() + walk.names.0.get());
            }
        }
        assert_eq!(read[..2], read[2..]);
    }

    /// A stream that another page has read is no repeat: a budget of repeats for the call would refuse
    /// these pages, each of which reads the form once more.
    #[test]
    fn a_page_reads_again_what_another_has_read() {
        let image = "BI /W 1 /H 1 /CS /N /BPC 8 ID a EI /TPx Do";
        let objects = [
            form("", &format!("{image}{}", " ".repeat(10_000))),
            stream("", "/X Do"),
        ];
        let page = |space: &str| {
            format!(
                "/Contents 4 0 R /Resources << /XObject << /X 3 0 R >> /ColorSpace << {space} >> >>"
            )
        };
        let spaces = ["", "/N /DeviceGray", "/N /DeviceRGB", "/N /DeviceCMYK"];
        let doc = document(&objects, &spaces.map(page));
        let limits = crate::Limits {
            decoded: 15_000,
            ..super::limits(&doc)
        };
        let (walk, names) = apart(&doc, b"TP", limits, super::STEPS).unwrap();
        assert!(same(&names, &alone(&doc, b"TP")));
        let variants: Vec<usize> = walk.cache.values().map(Vec::len).collect();
        assert_eq!(variants, [4], "the form is read for each page");
    }

    /// The comparisons of pages have one bound for the call, past which a page is read by itself: no
    /// page is refused for them, and a lookup that they cut off is no answer.
    #[test]
    fn comparisons_of_pages_are_bounded() {
        // `/TP…` is a name of the content only where the space has three components.
        let images = |tag: &str| {
            let image = |k: usize| {
                let rest = match k {
                    95.. => format!("ID a EI (bcd EI /TP{tag}{k} Do % )"),
                    _ => "ID a EI".to_owned(),
                };
                format!("BI /W 3 /H 1 /CS /N{k:02} /BPC 8 {rest}\n")
            };
            each(100, image)
        };
        let objects = [stream("", &images("c")), form("", &images("f"))];
        let pages: Vec<String> = (0..20)
            .map(|page| {
                let bits = (95..100).filter(|k| page >> (k - 95) & 1 == 1);
                let spaces: String = bits.map(|k| format!("/N{k} /DeviceRGB ")).collect();
                format!(
                    "/Contents 3 0 R /Resources << /XObject << /X 4 0 R >> \
                     /ColorSpace << {spaces} >> >>"
                )
            })
            .collect();
        let doc = document(&objects, &pages);
        let limits = super::limits(&doc);
        let names_alone = alone(&doc, b"TP");
        assert_eq!(names_alone[3].len(), 4);
        let (walk, names) = apart(&doc, b"TP", limits, 1_000).unwrap();
        assert!(same(&names, &names_alone));
        let compared = walk.compared.0.get();
        assert!((500..=1_000).contains(&compared), "{compared} answers");

        // The space is none on page 1; on page 2 its read takes more steps than are left.
        let many = "0 ".repeat(3_000);
        let objects = [
            form(
                "/Resources << >>",
                "BI /W 4 /H 1 /CS /S /BPC 8 ID a EI /TP9 Do EI",
            ),
            format!("[/CalRGB << /WhitePoint [0.9505 1 1.089] /Z [{many}] >>]"),
            stream("", "q Q"),
            stream("", "q q Q Q"),
        ];
        let page = |content: u32, space: &str| {
            format!(
                "/Contents {content} 0 R /Resources << /XObject << /X 3 0 R >> \
                 /ColorSpace << {space} >> >>"
            )
        };
        let doc = document(&objects, &[page(5, ""), page(6, "/S 4 0 R")]);
        let names_alone = alone(&doc, b"TP");
        assert_eq!(
            names_alone.iter().map(BTreeSet::len).collect::<Vec<_>>(),
            [1, 0]
        );
        let (walk, names) = apart(&doc, b"TP", limits, 1_000).unwrap();
        assert!(same(&names, &names_alone));
        assert_eq!(walk.apart, Some(0), "the read has ended the counter");
    }

    /// What the walk keeps is in `held`, and the names that nobody asked for are not kept.
    #[test]
    fn the_names_by_page_are_held_within_the_limit() {
        let image = || {
            stream(
                "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1",
                "0",
            )
        };
        let held = |doc: &Document| {
            let pages: Vec<usize> = (1..=doc.page_count()).collect();
            super::taken_by_page(doc, &pages, &[Category::XObject], b"TP", 100_000)
        };
        let shared = each(2_000, |k| format!("/Im{k} 3 0 R "));
        let pages = ["/Resources << /XObject 4 0 R >>"; 2].map(str::to_owned);
        let doc = document(&[image(), format!("<< {shared} >>")], &pages);
        assert_eq!(held(&doc).unwrap_err().kind, ErrorKind::Limit);
        let own = |page: usize| {
            let names = each(1_000, |k| format!("/{page:0100}{k:0100} 3 0 R "));
            format!("/Resources << /XObject << {names} /TP{page} 3 0 R >> >>")
        };
        let doc = document(&[image()], &(0..10).map(own).collect::<Vec<_>>());
        let names = held(&doc).unwrap();
        assert!(names.iter().all(|names| names.len() == 1));
    }
}
