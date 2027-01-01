//! A list of chosen shows: the outcome of each over all runs of its stream, the text objects that
//! hold one, and what is written for them. A text object whose shows all turn is written whole, any
//! other is split at each show that turns and around the pairs that hold one.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::edit::Selection;
use ifpdf_content::{GState, Pos, Span, StreamRef};
use ifpdf_model::{Chain, Document, ObjId, Object, Page, Step};

use super::{Form, PIECE, Piece, Site, invert, known, weight};
use crate::write::{StateFont, Write, agreed};
use crate::{Error, Item, Outcome, Place, Report, codes};

/// An operator: the object of its stream and its offset there.
pub(crate) type Key = (ObjId, u64);

pub(crate) fn key(span: &Span) -> Key {
    (span.from.stream.id(), span.from.offset)
}

/// What stands at one offset of a stream, in the order of writing: where an operator ends and the
/// next begins, what goes behind the first is before what goes in front of the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    Behind,
    Before,
    Operator,
}

/// A place of a stream in the run with a list.
pub(crate) type At = (ObjId, u64, Rank);

/// The counts of [`Report`] that an item or a text object brings if it is written.
#[derive(Debug, Default)]
pub(crate) struct Counts {
    shows: u64,
    glyphs: BTreeMap<(String, u8), u64>,
    dropped: u64,
    degenerate: u64,
    in_place: u64,
    clips: u64,
    knockout_groups: u64,
}

impl Counts {
    pub fn of(report: Report) -> Counts {
        Counts {
            shows: report.shows,
            glyphs: report.glyphs,
            dropped: report.dropped,
            degenerate: report.degenerate,
            in_place: report.in_place,
            clips: report.clips,
            knockout_groups: report.knockout_groups,
        }
    }

    pub fn grouped(&mut self, groups: u64) {
        self.knockout_groups += groups;
    }

    /// Bytes beside the counts themselves.
    fn size(&self) -> usize {
        let names: usize = self.glyphs.keys().map(|(kind, _)| kind.len()).sum();
        names + self.glyphs.len() * size_of::<((String, u8), u64)>()
    }

    /// The bytes more that `self` holds.
    fn add(&mut self, other: Counts) -> usize {
        let before = self.size();
        for (glyph, n) in other.glyphs {
            *self.glyphs.entry(glyph).or_default() += n;
        }
        self.shows += other.shows;
        self.dropped += other.dropped;
        self.degenerate += other.degenerate;
        self.in_place += other.in_place;
        self.clips += other.clips;
        self.knockout_groups += other.knockout_groups;
        self.size() - before
    }

    fn give(self, report: &mut Report) {
        for (glyph, n) in self.glyphs {
            *report.glyphs.entry(glyph).or_default() += n;
        }
        report.shows += self.shows;
        report.dropped += self.dropped;
        report.degenerate += self.degenerate;
        report.in_place += self.in_place;
        report.clips += self.clips;
        report.knockout_groups += self.knockout_groups;
    }
}

/// An item of the list, over all its runs.
#[derive(Default)]
struct Known {
    pages: Vec<usize>,
    /// It ran outside a text object.
    outside: bool,
    /// A run gives a replacement; a run keeps its bytes, since it draws nothing there.
    turned: bool,
    unchanged: bool,
    /// The first reason met.
    left: Option<(&'static str, Arc<str>)>,
    /// The text objects it ran in.
    objects: BTreeSet<usize>,
    counts: Counts,
}

/// A text object with an item, known by its `BT`, over all its runs.
struct TextRun {
    whole: bool,
    /// Those that are not left yet; what leaves them takes them out.
    items: BTreeSet<Key>,
    runs: u64,
    counts: Counts,
    /// Something is inserted at a pair of it.
    paired: bool,
    /// The later parts of `/Contents` it goes into.
    heads: Vec<ObjId>,
    /// Of a whole object: its items are left.
    left: bool,
}

/// What a part of `/Contents` begins inside of: the text objects that an earlier part opens.
#[derive(Default)]
struct Head {
    users: BTreeSet<usize>,
    /// Also one without an item, whose operators stay.
    kept: bool,
    /// All of them are left. None joins later: the pages are run when [`Chosen::spread`] begins.
    spread: bool,
}

/// Whose a place is.
enum Owner {
    /// The item at the place.
    Item,
    /// `BT`, `ET`, the positioning of whole text objects, or an insertion of split ones.
    Objects(BTreeSet<usize>),
}

struct Spot {
    /// The span met first: a stream can be another part of `/Contents` on another page.
    span: Span,
    variants: Vec<Site>,
    owner: Owner,
    /// What is written ([`Chosen::settle`]).
    pieces: Option<Vec<Piece>>,
}

/// The list and what the pass found for it.
pub(crate) struct Chosen {
    items: BTreeMap<Key, Known>,
    objects: Vec<TextRun>,
    by_begin: BTreeMap<Key, usize>,
    places: BTreeMap<ObjId, BTreeMap<(u64, Rank), Spot>>,
    heads: BTreeMap<ObjId, Head>,
    /// Pages on which a show that stays runs outside a text object.
    outside: BTreeSet<usize>,
    /// The whole text objects of each page.
    whole_on: BTreeMap<usize, BTreeSet<usize>>,
    /// The texts of the reasons, each once ([`Chosen::text`]).
    texts: BTreeSet<Arc<str>>,
    /// Items left that the others were not asked for yet ([`Chosen::spread`]).
    fresh: Vec<Key>,
    /// The number of items left.
    left: usize,
    /// Streams whose items [`Chosen::leave_on`] has left.
    named: BTreeSet<ObjId>,
    /// Items gone over: the calls of [`Chosen::leave`], and what [`Chosen::settle`] takes from a text
    /// object.
    #[cfg(test)]
    pub asked: usize,
    /// Calls of [`Chosen::leave_object`].
    #[cfg(test)]
    pub objects_asked: usize,
    /// Type 3 fonts that a `gs` has set and that are no objects.
    pub state_fonts: BTreeSet<StateFont>,
    /// Objects reached from the pages that failed.
    walked: BTreeSet<ObjId>,
    /// Where those pages begin: what is taken from it in part, or is no object.
    seeds: BTreeSet<(Seed, ObjId, Vec<Step>)>,
    /// Values gone over from those pages.
    pub visited: usize,
    /// The page that runs: its number, the parts of its `/Contents`, its items, the ranges of its text
    /// objects with an item (from a place up to an offset).
    page: usize,
    parts: Vec<ObjId>,
    here: BTreeSet<Key>,
    ranges: BTreeMap<Key, (u64, Vec<usize>)>,
}

/// What a page that failed gives to the walk ([`Chosen::failed`]), each once.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Seed {
    /// The page object: its `/Contents` and its `/Annots`.
    Page,
    /// Resources written in the object that holds them, the page or a node above it.
    Resources,
    /// An array of annotations, for its elements; an annotation, for its `/AP`.
    Annotations,
    Annotation,
}

/// Whether `/Type` names a page or a node of the page tree. One that is a reference is not followed: the
/// object is then walked as any other.
fn in_tree(object: &Object) -> bool {
    let Object::Dict(dict) = object else {
        return false;
    };
    let kind = dict.get(b"Type").and_then(Object::as_name);
    matches!(kind, Some(b"Page" | b"Pages"))
}

/// Bytes of an entry of a table with the keys `K`.
const fn entry<K, V>() -> usize {
    size_of::<K>() + size_of::<V>()
}

impl Chosen {
    /// The list and the bytes it holds.
    pub fn new(list: &Selection) -> (Chosen, usize) {
        let items: BTreeMap<Key, Known> = list
            .operators()
            .map(|key| (key, Known::default()))
            .collect();
        let bytes = items.len() * entry::<Key, Known>();
        let chosen = Chosen {
            items,
            objects: Vec::new(),
            by_begin: BTreeMap::new(),
            places: BTreeMap::new(),
            heads: BTreeMap::new(),
            outside: BTreeSet::new(),
            whole_on: BTreeMap::new(),
            texts: BTreeSet::new(),
            fresh: Vec::new(),
            left: 0,
            named: BTreeSet::new(),
            #[cfg(test)]
            asked: 0,
            #[cfg(test)]
            objects_asked: 0,
            state_fonts: BTreeSet::new(),
            walked: BTreeSet::new(),
            seeds: BTreeSet::new(),
            visited: 0,
            page: 0,
            parts: Vec::new(),
            here: BTreeSet::new(),
            ranges: BTreeMap::new(),
        };
        (chosen, bytes)
    }

    /// The page `number` with the parts `parts` begins; the bytes that the last one gives back.
    pub fn begin(&mut self, number: usize, parts: Vec<ObjId>) -> usize {
        self.page = number;
        self.parts = parts;
        let held = self.here.len() * size_of::<Key>()
            + self.ranges.len() * entry::<Key, (u64, Vec<usize>)>();
        self.here.clear();
        self.ranges.clear();
        held
    }

    /// Whether the operator is an item that is not left yet.
    pub fn open(&self, key: &Key) -> bool {
        self.items.get(key).is_some_and(|item| item.left.is_none())
    }

    pub fn has(&self, key: &Key) -> bool {
        self.items.contains_key(key)
    }

    /// A show that stays ran outside a text object.
    pub fn stays_outside(&mut self) {
        self.outside.insert(self.page);
    }

    /// An item runs; the bytes more.
    pub fn runs(&mut self, key: Key, outside: bool) -> usize {
        let mut bytes = 0;
        if let Some(item) = self.items.get_mut(&key) {
            item.outside |= outside;
            if item.pages.last() != Some(&self.page) {
                item.pages.push(self.page);
                bytes += size_of::<usize>();
            }
        }
        if self.here.insert(key) {
            bytes += size_of::<Key>();
        }
        bytes
    }

    /// The text of a reason, one for all that have it, and the bytes more.
    pub fn text(&mut self, text: &str) -> (Arc<str>, usize) {
        if let Some(text) = self.texts.get(text) {
            return (text.clone(), 0);
        }
        let text: Arc<str> = text.into();
        self.texts.insert(text.clone());
        let counts = 2 * size_of::<usize>();
        let bytes = text.len() + counts + size_of::<Arc<str>>();
        (text, bytes)
    }

    /// The item is left, if it is not yet; the bytes more, here and in all that leave.
    #[must_use]
    pub fn leave(&mut self, key: Key, error: &Error) -> usize {
        #[cfg(test)]
        {
            self.asked += 1;
        }
        if !self.open(&key) {
            return 0;
        }
        let (text, bytes) = self.text(&error.text);
        if let Some(item) = self.items.get_mut(&key) {
            item.left = Some((error.code, text));
            self.fresh.push(key);
            self.left += 1;
        }
        bytes
    }

    #[must_use]
    fn leave_all(&mut self, keys: impl IntoIterator<Item = Key>, error: &Error) -> usize {
        keys.into_iter().map(|key| self.leave(key, error)).sum()
    }

    /// All items of a text object are left.
    #[must_use]
    pub fn leave_object(&mut self, object: usize, error: &Error) -> usize {
        #[cfg(test)]
        {
            self.objects_asked += 1;
        }
        let object = self.objects.get_mut(object);
        let items = object.map(|object| std::mem::take(&mut object.items));
        self.leave_all(items.unwrap_or_default(), error)
    }

    /// A run of the item gives a replacement; the bytes more.
    pub fn turned(&mut self, key: Key, counts: Counts) -> usize {
        let Some(item) = self.items.get_mut(&key) else {
            return 0;
        };
        item.turned = true;
        item.counts.add(counts)
    }

    /// A run keeps the bytes of the item.
    pub fn unchanged(&mut self, key: Key) {
        if let Some(item) = self.items.get_mut(&key) {
            item.unchanged = true;
        }
    }

    /// The ranges of a text object from its `BT` to `to`, or to the end of the stream or the page: one
    /// in each part of `/Contents` it goes into.
    fn spans(&self, from: Pos, to: Option<Pos>) -> Vec<(ObjId, u64, u64)> {
        let end = to.map_or(u64::MAX, |to| to.offset);
        let StreamRef::Contents { part: first, .. } = from.stream else {
            return vec![(from.stream.id(), from.offset, end)];
        };
        let first = first as usize;
        let last = match to.map(|to| to.stream) {
            Some(StreamRef::Contents { part, .. }) => part as usize,
            _ => self.parts.len().saturating_sub(1).max(first),
        };
        (first..=last)
            .filter_map(|k| {
                let id = if k == first {
                    from.stream.id()
                } else {
                    *self.parts.get(k)?
                };
                Some((
                    id,
                    if k == first { from.offset } else { 0 },
                    if k == last { end } else { u64::MAX },
                ))
            })
            .collect()
    }

    /// The end of a text object that begins at `from`, with the items `items`: its record and the bytes
    /// more; `None` for one without an item, which leaves nothing.
    pub fn object(
        &mut self,
        from: Pos,
        to: Option<Pos>,
        items: &[Key],
        whole: bool,
        paired: bool,
    ) -> (Option<usize>, usize) {
        let ranges = self.spans(from, to);
        let later = || ranges.iter().skip(1).map(|range| range.0);
        let mut bytes = 0;
        if items.is_empty() {
            for id in later() {
                if !self.heads.contains_key(&id) {
                    bytes += entry::<ObjId, Head>();
                }
                self.heads.entry(id).or_default().kept = true;
            }
            return (None, bytes);
        }
        let begin = (from.stream.id(), from.offset);
        let index = match self.by_begin.get(&begin) {
            Some(index) => *index,
            None => {
                let index = self.objects.len();
                self.by_begin.insert(begin, index);
                self.objects.push(TextRun {
                    whole,
                    items: BTreeSet::new(),
                    runs: 0,
                    counts: Counts::default(),
                    paired: false,
                    heads: Vec::new(),
                    left: false,
                });
                bytes += entry::<Key, usize>() + size_of::<TextRun>();
                index
            }
        };
        let Some(object) = self.objects.get_mut(index) else {
            return (None, bytes);
        };
        let mixed = object.whole != whole;
        object.runs += 1;
        object.paired |= paired;
        for item in items {
            let Some(known) = self.items.get_mut(item) else {
                continue;
            };
            if known.left.is_none() && object.items.insert(*item) {
                bytes += size_of::<Key>();
            }
            if known.objects.insert(index) {
                bytes += size_of::<usize>();
            }
        }
        for id in later() {
            if !self.heads.contains_key(&id) {
                bytes += entry::<ObjId, Head>();
            }
            if self.heads.entry(id).or_default().users.insert(index) {
                object.heads.push(id);
                bytes += size_of::<usize>() + size_of::<ObjId>();
            }
        }
        if whole && self.whole_on.entry(self.page).or_default().insert(index) {
            bytes += entry::<usize, usize>();
        }
        for (id, from, to) in &ranges {
            let (end, objects) = self.ranges.entry((*id, *from)).or_insert_with(|| {
                bytes += entry::<Key, (u64, Vec<usize>)>();
                (*to, Vec::new())
            });
            *end = (*end).max(*to);
            // One met again further back stays twice, and is left once.
            if objects.last() != Some(&index) {
                objects.push(index);
            }
        }
        if mixed {
            let error = Error::new(
                codes::CONTEXT,
                "stream is executed in different contexts: its text object is converted whole in one \
                 and in parts in another",
            );
            bytes += self.leave_object(index, &error);
        }
        (Some(index), bytes)
    }

    /// What a text object as a whole counts.
    pub fn count(&mut self, object: usize, counts: Counts) -> usize {
        self.objects
            .get_mut(object)
            .map_or(0, |object| object.counts.add(counts))
    }

    /// What a run writes at a place: of the item there, or of the text object `object`; the bytes more.
    pub fn place(
        &mut self,
        span: Span,
        rank: Rank,
        object: Option<usize>,
        site: Site,
        compared: &mut usize,
    ) -> usize {
        let (stream, offset) = key(&span);
        let mut bytes = 0;
        let places = self.places.entry(stream).or_default();
        let spot = places.entry((offset, rank)).or_insert_with(|| {
            bytes += entry::<(u64, Rank), Spot>();
            Spot {
                span,
                variants: Vec::new(),
                owner: match object {
                    Some(_) => Owner::Objects(BTreeSet::new()),
                    None => Owner::Item,
                },
                pieces: None,
            }
        });
        if let (Owner::Objects(objects), Some(object)) = (&mut spot.owner, object)
            && objects.insert(object)
        {
            bytes += size_of::<usize>();
        }
        if !known(&spot.variants, &site, compared) {
            bytes += weight(&site.pieces) + PIECE;
            spot.variants.push(site);
        }
        bytes
    }

    /// A repair on the page: the items of the text object it lies in are left; where its place is not
    /// known, all that ran on the page.
    #[must_use]
    pub fn repaired(&mut self, warning: &ifpdf_model::Warning) -> usize {
        let error = Error::new(
            codes::REPAIR,
            format!("repair inside a text object: {}", warning.text),
        );
        let (Some(id), Some(at)) = (warning.object, warning.offset) else {
            return self.leave_all(self.here.clone(), &error);
        };
        let at = at as u64;
        let found = self.ranges.range(..=(id, at)).next_back();
        if let Some(((stream, _), (to, objects))) = found
            && *stream == id
            && at < *to
        {
            let objects = objects.clone();
            return self.leave_objects(objects, &error);
        }
        0
    }

    #[must_use]
    fn leave_objects(&mut self, all: impl IntoIterator<Item = usize>, error: &Error) -> usize {
        let objects = all.into_iter();
        objects.map(|object| self.leave_object(object, error)).sum()
    }

    /// A page that does not open: what it reaches cannot be told, all items are left.
    #[must_use]
    pub fn leave_every(&mut self, error: &Error) -> usize {
        if self.left == self.items.len() {
            return 0;
        }
        self.leave_all(self.items.keys().copied().collect::<Vec<_>>(), error)
    }

    /// A page whose run failed with `error`: the items that ran on it are left, and those of the
    /// streams that its content, its resources and its appearances reach. What pages share is walked
    /// once over all such pages, and the values in it are at most `limit`. The bytes more.
    pub fn failed(
        &mut self,
        doc: &Document,
        page: &Page<'_>,
        error: &Error,
        limit: usize,
    ) -> Result<usize, Error> {
        let mut bytes = self.leave_all(self.here.clone(), error);
        for part in self.parts.iter().skip(1) {
            if !self.heads.contains_key(part) {
                bytes += entry::<ObjId, Head>();
            }
            self.heads.entry(*part).or_default().kept = true;
        }
        let mut queue = Vec::new();
        let resources = page.resources();
        match (resources.id(), resources.holder()) {
            (Some(id), _) => queue.push(Object::Ref(id)),
            (None, Some(holder)) => {
                let seed = (Seed::Resources, holder, resources.path().to_vec());
                if self.seeds.insert(seed) {
                    queue.push(Object::Dict(resources.dict().clone()));
                }
            }
            (None, None) => {}
        }
        let first = |id| self.seeds.insert((Seed::Page, id, Vec::new()));
        if page.id().is_none_or(first) {
            queue.extend(page.dict().get(b"Contents").cloned());
            let annotations = page.dict().get(b"Annots");
            let annotations = annotations.and_then(|o| self.first(doc, Seed::Annotations, o));
            if let Some(Object::Array(all)) = annotations {
                for annotation in &all {
                    self.visit(limit)?;
                    let annotation = self.first(doc, Seed::Annotation, annotation);
                    if let Some(Object::Dict(annotation)) = annotation {
                        queue.extend(annotation.get(b"AP").cloned());
                    }
                }
            }
        }
        while let Some(value) = queue.pop() {
            self.visit(limit)?;
            match value {
                Object::Ref(id) if self.walked.insert(id) => {
                    let items: Vec<Key> = self
                        .items
                        .range((id, 0)..=(id, u64::MAX))
                        .map(|(key, _)| *key)
                        .collect();
                    bytes += self.leave_all(items, error);
                    match doc.get(id).ok().flatten().map(|parsed| parsed.body.clone()) {
                        // Behind a page or a node stands what this page does not reach.
                        Some(ifpdf_model::Body::Object(object)) if !in_tree(&object) => {
                            queue.push(object);
                        }
                        Some(ifpdf_model::Body::Stream(stream)) => {
                            queue.push(Object::Dict(stream.dict));
                        }
                        _ => {}
                    }
                }
                Object::Array(all) => queue.extend(all),
                Object::Dict(dict) => queue.extend(dict.iter().map(|(_, value)| value.clone())),
                _ => {}
            }
        }
        Ok(bytes)
    }

    /// A value more from the pages that failed: an object or a direct one.
    fn visit(&mut self, limit: usize) -> Result<(), Error> {
        self.visited += 1;
        if self.visited > limit {
            return Err(Error::limit("reachable", limit as u64));
        }
        Ok(())
    }

    /// What `o` is, past its references; `None` also for an object that a page before gave as `seed`.
    fn first(&mut self, doc: &Document, seed: Seed, o: &Object) -> Option<Object> {
        let Object::Ref(id) = o else {
            return Some(o.clone());
        };
        let Ok(Chain::End(end)) = doc.follow(*id) else {
            return None;
        };
        let first = self.seeds.insert((seed, end, Vec::new()));
        first
            .then(|| ifpdf_content::edit::resolve(doc, &Object::Ref(end)).ok()?)
            .flatten()
    }

    /// The items that the pass has not met have to be shows of the document, and an object is none.
    pub fn check(&self, doc: &Document, list: &Selection) -> Result<(), Error> {
        let bad = |text: String, stream, offset| {
            let place = Place {
                stream,
                offset,
                ..Place::default()
            };
            Error::at(codes::PLAN, text, place)
        };
        if let Some(id) = list.objects().next() {
            let text = "an object in the list, which takes only operators that show text";
            return Err(bad(text.to_owned(), Some(id), None));
        }
        let mut unmet = Selection::default();
        for ((stream, offset), _) in self.items.iter().filter(|(_, i)| i.pages.is_empty()) {
            let at = Pos {
                stream: StreamRef::Object(*stream),
                offset: *offset,
            };
            unmet.add_operator(Span { from: at, to: at });
        }
        unmet
            .check_operators(doc, &[b"Tj", b"TJ", b"'", b"\""])
            .map_err(|e| match e.kind {
                ifpdf_model::ErrorKind::Limit => Error::model(&e),
                _ => bad(e.message, e.object, e.offset.map(|at| at as u64)),
            })
    }

    /// One outcome for all runs of a stream (D6): the replacements of a place agree, and what an item
    /// that is left takes with it is left too. The bytes more.
    pub fn settle(&mut self, forms: &[Form], compared: &mut usize) -> Result<usize, Error> {
        let context = Error::new(
            codes::CONTEXT,
            "stream is executed in different contexts: different replacements",
        );
        // A part of `/Contents` behind different parts: its operators stand in several text objects.
        let mut apart: BTreeSet<Key> = BTreeSet::new();
        for head in self.heads.values() {
            if head.users.len() + usize::from(head.kept) < 2 {
                continue;
            }
            let object = |o: &usize| self.objects.get(*o);
            let goes = !head.kept && head.users.iter().filter_map(object).all(|o| o.whole);
            for user in &head.users {
                let object = self.objects.get_mut(*user);
                let torn = object.filter(|o| if o.whole { !goes } else { o.paired });
                let Some(object) = torn else {
                    continue;
                };
                #[cfg(test)]
                {
                    self.asked += object.items.len();
                }
                apart.extend(std::mem::take(&mut object.items));
            }
        }
        let mut bytes = self.leave_all(apart, &context);
        let mut differ: Vec<At> = Vec::new();
        for (stream, places) in &mut self.places {
            let variants = places.values().flat_map(|spot| &spot.variants);
            let m = variants.fold(0.0f64, |m, site| m.max(site.ctm));
            for ((offset, rank), spot) in places {
                let variants = std::mem::take(&mut spot.variants);
                match agreed(&variants, m, forms, compared)? {
                    Some(pieces) => {
                        spot.variants = vec![Site {
                            pieces: Vec::new(),
                            ctm: m,
                        }];
                        spot.pieces = Some(pieces);
                    }
                    None => differ.push((*stream, *offset, *rank)),
                }
            }
        }
        for at in &differ {
            bytes += self.refused(at, false, &context);
        }
        let both: Vec<Key> = self
            .items
            .iter()
            .filter(|(_, item)| item.turned && item.unchanged)
            .map(|(key, _)| *key)
            .collect();
        bytes += self.leave_all(both, &context);
        for page in std::mem::take(&mut self.outside) {
            bytes += self.outside_on(page);
        }
        Ok(bytes + self.spread())
    }

    /// A show outside a text object stays on `page`: it begins where the last text object ended.
    #[must_use]
    fn outside_on(&mut self, page: usize) -> usize {
        if !self.outside.insert(page) {
            return 0;
        }
        let error = Error::new(
            codes::REPAIR,
            format!(
                "a show outside a text object stays on page {page}: it begins where the last text \
                 object ended"
            ),
        );
        let objects = self.whole_on.get(&page).cloned().unwrap_or_default();
        self.leave_objects(objects, &error)
    }

    /// What an item that is left takes with it, until nothing more is left.
    #[must_use]
    pub fn spread(&mut self) -> usize {
        let mut bytes = 0;
        let stays = Error::new(
            codes::CONTEXT,
            "stream is executed in different contexts: a text object that stays goes into it",
        );
        while let Some(key) = self.fresh.pop() {
            let Some(item) = self.items.get(&key) else {
                continue;
            };
            let Some((code, text)) = item.left.clone() else {
                continue;
            };
            let pages = if item.outside {
                item.pages.clone()
            } else {
                Vec::new()
            };
            let error = Error::new(
                code,
                format!(
                    "{text}: the show at offset {} of stream {} {}, in the same text object",
                    key.1, key.0.num, key.0.r#gen
                ),
            );
            for index in item.objects.clone() {
                let Some(object) = self.objects.get_mut(index) else {
                    continue;
                };
                if !object.whole || std::mem::replace(&mut object.left, true) {
                    continue;
                }
                let heads = object.heads.clone();
                bytes += self.leave_object(index, &error);
                for id in heads {
                    let head = self.heads.get_mut(&id).filter(|head| !head.spread);
                    let Some(head) = head else {
                        continue;
                    };
                    head.spread = true;
                    for user in head.users.clone() {
                        if self.objects.get(user).is_some_and(|o| o.whole) {
                            bytes += self.leave_object(user, &stays);
                        }
                    }
                }
            }
            for page in pages {
                bytes += self.outside_on(page);
            }
        }
        bytes
    }

    /// What cannot be written at a place: its item or the items of its text objects are left; for an
    /// edit that is given back those of every text object that has the place.
    #[must_use]
    pub fn refused(&mut self, at: &At, edit: bool, error: &Error) -> usize {
        let (stream, offset, rank) = *at;
        let spot = self.places.get(&stream);
        let Some(spot) = spot.and_then(|places| places.get(&(offset, rank))) else {
            return 0;
        };
        let mut bytes = 0;
        let objects = match &spot.owner {
            Owner::Objects(objects) => objects.clone(),
            Owner::Item => {
                let item = self.items.get(&(stream, offset)).filter(|_| edit);
                let objects = item.map(|item| item.objects.clone());
                bytes += self.leave((stream, offset), error);
                objects.unwrap_or_default()
            }
        };
        bytes + self.leave_objects(objects, error)
    }

    /// What is written on a page cannot be named: the items whose stream ran there are left.
    #[must_use]
    pub fn leave_on(&mut self, streams: &BTreeSet<ObjId>, error: &Error) -> usize {
        let of = |id: &ObjId| self.items.range((*id, 0)..=(*id, u64::MAX));
        let first = streams.iter().filter(|id| self.named.insert(**id));
        let ran = first.flat_map(of);
        let ran = ran.filter(|(_, item)| !item.pages.is_empty());
        let items: Vec<Key> = ran.map(|(key, _)| *key).collect();
        self.leave_all(items, error)
    }

    /// The items that are left.
    pub fn left(&self) -> usize {
        self.left
    }

    fn changed(item: &Known) -> bool {
        item.turned && item.left.is_none()
    }

    /// Whether an item of the text object is written.
    fn written(&self, object: &TextRun) -> bool {
        let mut items = object.items.iter().filter_map(|key| self.items.get(key));
        items.any(Chosen::changed)
    }

    /// What is written, in the order of the streams and their places.
    pub fn writes(&self) -> (Vec<Write>, Vec<At>) {
        let mut writes = Vec::new();
        let mut places = Vec::new();
        let written: Vec<bool> = self.objects.iter().map(|o| self.written(o)).collect();
        for (stream, spots) in &self.places {
            for ((offset, rank), spot) in spots {
                let goes = match &spot.owner {
                    Owner::Item => {
                        let item = self.items.get(&(*stream, *offset));
                        item.is_some_and(Chosen::changed)
                    }
                    Owner::Objects(objects) => objects
                        .iter()
                        .any(|object| written.get(*object).is_some_and(|written| *written)),
                };
                let (true, Some(pieces)) = (goes, &spot.pieces) else {
                    continue;
                };
                writes.push(Write {
                    stream: *stream,
                    span: spot.span,
                    m: spot.variants.first().map_or(0.0, |site| site.ctm),
                    pieces: pieces.clone(),
                });
                places.push((*stream, *offset, *rank));
            }
        }
        (writes, places)
    }

    /// The outcomes, and the counts of what is written in `report`.
    pub fn finish(mut self, report: &mut Report) -> Vec<Item> {
        for object in std::mem::take(&mut self.objects) {
            if self.written(&object) {
                report.text_objects += object.runs;
                object.counts.give(report);
            }
        }
        self.items
            .into_iter()
            .map(|((stream, offset), item)| {
                let outcome = match item.left {
                    Some((code, text)) => Outcome::Left { code, text },
                    None if item.turned => {
                        item.counts.give(report);
                        Outcome::Changed
                    }
                    None if item.unchanged => Outcome::Unchanged,
                    None => Outcome::NotPainted,
                };
                Item {
                    stream,
                    offset,
                    pages: item.pages,
                    outcome,
                }
            })
            .collect()
    }
}

/// Where the text stands behind an operator, and what a number of `TJ` moves it by (9.4.4).
#[derive(Clone, Copy)]
pub(super) struct Stand {
    line: [f64; 6],
    text: [f64; 6],
    known: bool,
    size: f64,
    /// `Tz` / 100.
    scale: f64,
    vertical: bool,
}

const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

impl Stand {
    pub fn of(state: &GState<'_>) -> Stand {
        let text = &state.text;
        Stand {
            line: text.line.exact,
            text: text.matrix.exact,
            known: text.known,
            size: text.size,
            scale: text.scale / 100.0,
            vertical: text.font.as_ref().is_some_and(|font| font.vertical()),
        }
    }

    /// Whether nothing shown here can draw: no size, no width, or a line matrix without an inverse.
    pub fn draws_nothing(&self) -> bool {
        self.size == 0.0 || self.scale == 0.0 || invert(&self.line).is_none()
    }

    /// The operators that bring the text here (D4), behind a `BT` of their own if `begin`: the line
    /// matrix, and the number that moves the text matrix alone. `None`: it cannot be written.
    pub fn operators(&self, begin: bool) -> Option<Vec<u8>> {
        if !self.known {
            return None;
        }
        let number = |out: &mut Vec<u8>, v: f64| ifpdf_cos::write::content::number(out, v).ok();
        let mut out = Vec::new();
        if begin {
            out.extend_from_slice(b"BT\n");
        }
        if !begin || self.line != IDENTITY {
            for v in self.line {
                number(&mut out, v)?;
                out.push(b' ');
            }
            out.extend_from_slice(b"Tm\n");
        }
        if self.text != self.line {
            out.push(b'[');
            number(&mut out, self.number()?)?;
            out.extend_from_slice(b"] TJ\n");
        }
        Some(out)
    }

    /// The number of `TJ` from the line matrix to the text matrix; `None` where none gives it to
    /// within 10⁻⁶ of the font size.
    fn number(&self) -> Option<f64> {
        let back = invert(&self.line)?;
        let (dx, dy) = (self.text[4] - self.line[4], self.text[5] - self.line[5]);
        let (x, y) = (dx * back[0] + dy * back[2], dx * back[1] + dy * back[3]);
        let (along, across, unit) = if self.vertical {
            (y, x, self.size)
        } else {
            (x, y, self.size * self.scale)
        };
        let number = -1000.0 * along / unit;
        let near = 1e-6 * self.size.abs();
        let moved = -number / 1000.0 * unit;
        (number.is_finite() && (moved - along).abs() <= near && across.abs() <= near)
            .then_some(number)
    }
}

/// A show that waits for `ET`: its counts, the head of its pieces that stays in the text object, and
/// what stands behind it if the object is split.
pub(super) struct Turn {
    pub counts: Counts,
    pub head: usize,
    pub tail: Option<Vec<u8>>,
    /// It draws nothing and keeps its bytes in a split object.
    pub unchanged: bool,
    /// It lies under `TK` and transparency: a group can take it.
    pub groups: bool,
}

impl Turn {
    /// Bytes held until `ET`.
    pub fn size(&self) -> usize {
        size_of::<Turn>() + self.counts.size() + self.tail.as_ref().map_or(0, Vec::len)
    }
}

/// An open `BMC`, `BDC` or `q` of a text object.
struct Pair {
    marked: bool,
    span: Span,
    stand: Stand,
    turns: usize,
}

/// The open text object of a run with a list.
pub(super) struct Listed {
    pub begin: Pos,
    /// A show of it stays: it cannot go whole.
    pub stays: bool,
    /// A clipping mode was in force; `TK` was true; a paint is transparent.
    pub clips: bool,
    pub knocks: bool,
    pub transparent: bool,
    pub refused: Option<Error>,
    pub items: Vec<Key>,
    /// `BT`, `TD` and the like, for an object that goes whole.
    pub moves: Vec<(Span, Vec<Piece>)>,
    pub turns: usize,
    pairs: Vec<Pair>,
    /// What is inserted at the ends of the pairs that hold a show that turns.
    pub ends: Vec<(Pos, Rank, Option<Vec<u8>>)>,
    /// Bytes of `moves` and `ends` beside their records.
    bytes: usize,
}

impl Listed {
    pub fn new(begin: Pos) -> Listed {
        Listed {
            begin,
            stays: false,
            clips: false,
            knocks: false,
            transparent: false,
            refused: None,
            items: Vec::new(),
            moves: Vec::new(),
            turns: 0,
            pairs: Vec::new(),
            ends: Vec::new(),
            bytes: 0,
        }
    }

    /// Bytes held until `ET`.
    pub fn held(&self) -> usize {
        size_of::<Listed>()
            + self.items.len() * size_of::<Key>()
            + self.moves.len() * size_of::<(Span, Vec<Piece>)>()
            + self.pairs.len() * size_of::<Pair>()
            + self.ends.len() * size_of::<(Pos, Rank, Option<Vec<u8>>)>()
            + self.bytes
    }

    /// A show of the object stays: its positioning operators keep their bytes.
    pub fn stay(&mut self) {
        self.stays = true;
        for (_, pieces) in std::mem::take(&mut self.moves) {
            self.bytes -= weight(&pieces);
        }
    }

    pub fn push_move(&mut self, span: Span, pieces: Vec<Piece>) {
        if !self.stays {
            self.bytes += weight(&pieces);
            self.moves.push((span, pieces));
        }
    }

    /// The pairs: `BMC`, `BDC` with `EMC` (14.6.1), `q` with `Q` (9.4.1). A closing operator takes
    /// the last one if it is of its kind.
    pub fn pair(&mut self, name: &[u8], span: Span, state: &GState<'_>) {
        let marked = matches!(name, b"BMC" | b"BDC" | b"EMC");
        match name {
            b"BMC" | b"BDC" | b"q" => self.pairs.push(Pair {
                marked,
                span,
                stand: Stand::of(state),
                turns: self.turns,
            }),
            b"EMC" | b"Q" => {
                if self.pairs.last().is_none_or(|pair| pair.marked != marked) {
                    return;
                }
                let Some(pair) = self.pairs.pop().filter(|pair| pair.turns < self.turns) else {
                    return;
                };
                for (span, stand) in [(pair.span, pair.stand), (span, Stand::of(state))] {
                    let tail = stand.operators(true);
                    self.bytes += 3 + tail.as_ref().map_or(0, Vec::len);
                    self.ends
                        .push((span.from, Rank::Before, Some(b"ET\n".to_vec())));
                    self.ends.push((span.to, Rank::Behind, tail));
                }
            }
            _ => {}
        }
    }
}

/// Whether the operand of a show has a code.
pub(super) fn codes_in(operands: &[Object]) -> bool {
    operands.iter().any(|operand| match operand {
        Object::Str(string) => !string.is_empty(),
        Object::Array(items) => codes_in(items),
        _ => false,
    })
}
