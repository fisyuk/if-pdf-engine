//! The interpreter pass (targets, T8) and the walk of the document from the trailer (back
//! references — T7).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    Flow, Font, FontKind, Glyph, Interpreter, Options, Paint, PaintKind, Sink, Substitute,
};
use ifpdf_model::{
    Annotation, Appearance, Body, Chain, Dict, Document, ObjId, Object, Page, Parsed, Resources,
    Step, Value,
};

use super::Error;
use super::budget::Budget;

/// A Type0 string code before the CMap: the value and the length in bytes.
pub(crate) type Raw = (u64, u8);

/// Where a font dictionary lies: an object of its own, or a direct dictionary by its holder and the
/// path in it. The order is that of the targets: the objects first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum At {
    Object(ObjId),
    Direct(ObjId, Vec<Step>),
}

impl At {
    pub(crate) fn of(value: &Value) -> Self {
        match value.id() {
            Some(id) => At::Object(id),
            None => At::Direct(value.holder(), value.path().to_vec()),
        }
    }

    /// The number of the font dictionary; a direct one has none.
    pub(crate) fn id(&self) -> Option<ObjId> {
        match self {
            At::Object(id) => Some(*id),
            At::Direct(..) => None,
        }
    }
}

/// The bytes of a kept code of a simple font, of a kept pair of a CID and a string code, and of a CID
/// picked on the current page.
const CODE: usize = 16;
const PAIR: usize = 64;
const PICKED: usize = 32;

/// A font met by the pass: its dictionary and the codes used (for Type0, the CID).
#[derive(Clone)]
pub(crate) struct Seen {
    pub font: Arc<Font>,
    pub codes: BTreeSet<u32>,
    /// Type0: the CIDs with all their string codes (`ToUnicode`, T6), and whether the code was the
    /// first of the CID on a page for its `Arc<Font>`; by those the renderer picks the CID glyph to
    /// the end of the page (`Fonts::cid_code`).
    pub raws: BTreeMap<(u32, Raw), bool>,
}

impl Seen {
    fn new(font: Arc<Font>) -> Self {
        Seen {
            font,
            codes: BTreeSet::new(),
            raws: BTreeMap::new(),
        }
    }

    /// A shown code of a simple font.
    fn code(&mut self, code: u32, budget: &mut Budget, id: Option<ObjId>) -> Result<(), Error> {
        if !self.codes.contains(&code) {
            budget.charge(CODE, id)?;
            self.codes.insert(code);
        }
        Ok(())
    }

    /// A shown CID with its string code, the `first` of it on a page or not.
    fn raw(
        &mut self,
        (cid, raw): (u32, Raw),
        first: bool,
        budget: &mut Budget,
        id: Option<ObjId>,
    ) -> Result<(), Error> {
        if let Some(known) = self.raws.get_mut(&(cid, raw)) {
            *known |= first;
            return Ok(());
        }
        budget.charge(PAIR, id)?;
        self.codes.insert(cid);
        self.raws.insert((cid, raw), first);
        Ok(())
    }

    /// The string codes of `cid`, ascending.
    pub fn raws_of(&self, cid: u32) -> impl Iterator<Item = Raw> {
        let all = (cid, (0, 0))..=(cid, (u64::MAX, u8::MAX));
        self.raws.range(all).map(|(&(_, raw), _)| raw)
    }

    /// What a copy of the codes is charged.
    fn copied(&self) -> usize {
        // A CID is charged with its string codes.
        match self.raws.len() {
            0 => CODE * self.codes.len(),
            raws => PAIR * raws,
        }
    }
}

/// Result of the pass: the font dictionaries by place.
#[derive(Clone, Default)]
pub(crate) struct Pass {
    pub fonts: BTreeMap<At, Seen>,
    #[cfg(test)]
    _held: held::Held,
}

/// The passes that live at once, for the test of the memory of [`pass`].
#[cfg(test)]
pub(crate) mod held {
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<usize> = const { Cell::new(0) };
        static MOST: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) struct Held;

    impl Held {
        fn new() -> Self {
            NOW.with(|now| now.set(now.get() + 1));
            MOST.with(|most| most.set(most.get().max(NOW.with(Cell::get))));
            Held
        }
    }

    impl Default for Held {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Clone for Held {
        fn clone(&self) -> Self {
            Self::new()
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            NOW.with(|now| now.set(now.get() - 1));
        }
    }

    /// The most passes that lived at once on this thread since the last call.
    pub(crate) fn most() -> usize {
        MOST.with(|most| most.replace(NOW.with(Cell::get)))
    }
}

struct Collect<'a> {
    pass: &'a mut Pass,
    /// CIDs already picked on the current page, by the address of the `Arc<Font>`, which is held with
    /// them: the render's pick memory (`Fonts` per page, state by font address).
    page: BTreeMap<usize, (Arc<Font>, BTreeSet<u32>)>,
    picked: usize,
    budget: &'a mut Budget,
    /// The parts of the kept fonts that are charged ([`Font::kept`]).
    known: &'a mut BTreeSet<usize>,
    /// The first error of the budget: a sink cannot return it.
    failed: Option<Error>,
}

impl<'a> Collect<'a> {
    fn new(pass: &'a mut Pass, budget: &'a mut Budget, known: &'a mut BTreeSet<usize>) -> Self {
        Collect {
            pass,
            page: BTreeMap::new(),
            picked: 0,
            budget,
            known,
            failed: None,
        }
    }

    /// The end of the page: its picks are given back; the error of the budget, if there was one.
    fn end(self) -> Result<(), Error> {
        self.budget.release(PICKED * self.picked);
        self.failed.map_or(Ok(()), Err)
    }

    /// Keep what the plan reads of a showing: not a font that has its program, not the codes of a
    /// Type0 font that no program is made for.
    fn keep(&mut self, font: &Arc<Font>, glyphs: &[Glyph]) -> Result<(), Error> {
        if font.kind == FontKind::Type3 || font.embedded {
            return Ok(());
        }
        let at = At::of(&font.value);
        let id = at.id();
        let seen = match self.pass.fonts.entry(at) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => {
                self.budget.charge(font.kept(self.known), id)?;
                new.insert(Seen::new(Arc::clone(font)))
            }
        };
        if font.single_byte() {
            return glyphs
                .iter()
                .try_for_each(|glyph| seen.code(glyph.code, self.budget, id));
        }
        if !matches!(font.substitute, Some(Substitute::Cjk)) {
            return Ok(());
        }
        let key = Arc::as_ptr(font).addr();
        let (_, page) = self
            .page
            .entry(key)
            .or_insert_with(|| (Arc::clone(font), BTreeSet::new()));
        for glyph in glyphs {
            let first = !page.contains(&glyph.code);
            if first {
                self.budget.charge(PICKED, id)?;
                self.picked += 1;
                page.insert(glyph.code);
            }
            let raw = (glyph.code, (glyph.raw, glyph.len));
            seen.raw(raw, first, self.budget, id)?;
        }
        Ok(())
    }
}

impl Sink for Collect<'_> {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        // Text events come also with `visible = false` (T8).
        // The font of a `Tf` whose name is not found is no font of the document.
        if let PaintKind::Text { font, glyphs } = &paint.kind
            && !font.stands_in()
            && self.failed.is_none()
        {
            self.failed = self.keep(font, glyphs).err();
        }
        match self.failed {
            Some(_) => Flow::Stop,
            None => Flow::Continue,
        }
    }
}

fn model_error(e: &ifpdf_model::Error) -> Error {
    let code = if e.kind == ifpdf_model::ErrorKind::Limit {
        super::LIMIT
    } else {
        super::PDF
    };
    Error::new(code, e.to_string(), Vec::new())
}

impl Pass {
    /// The fonts of a run over what is not shown, added by place: a font has another `Arc` in each
    /// run. The first codes, by which the glyph is picked, only for the CIDs that `shown` uses nowhere:
    /// the glyph of a shown CID stays. What is new is charged; `known` as in [`Collect`].
    fn add(
        &mut self,
        other: Pass,
        shown: &Pass,
        budget: &mut Budget,
        known: &mut BTreeSet<usize>,
    ) -> Result<(), Error> {
        for (at, seen) in other.fonts {
            let codes = shown.fonts.get(&at).map(|first| &first.codes);
            let id = at.id();
            let mine = match self.fonts.entry(at) {
                Entry::Occupied(mine) => mine.into_mut(),
                Entry::Vacant(new) => {
                    budget.charge(seen.font.kept(known), id)?;
                    new.insert(Seen::new(seen.font))
                }
            };
            if seen.raws.is_empty() {
                for code in seen.codes {
                    mine.code(code, budget, id)?;
                }
            }
            for (raw, first) in seen.raws {
                let first = first && codes.is_none_or(|codes| !codes.contains(&raw.0));
                mine.raw(raw, first, budget, id)?;
            }
        }
        Ok(())
    }

    /// What a copy of the pass is charged: the fonts are shared.
    fn copied(&self) -> usize {
        self.fonts.values().map(Seen::copied).sum()
    }
}

/// A pass over all pages with printable annotations (T8). With `unshown` the pages that hide
/// something, or have a state of an annotation that is not in effect, are run again with all of it
/// shown. The answer: the shown content alone, if such a run added a font or a code; everything;
/// and what `budget` was charged for the second beside the first.
///
/// What is kept is paid from `budget`. Shown content that is over it is an error; hidden content
/// that is over it is dropped, all of it, with what it was charged.
pub(crate) fn pass(
    doc: &Document,
    limits: &ifpdf_content::Limits,
    unshown: bool,
    budget: &mut Budget,
) -> Result<(Option<Pass>, Pass, usize), Error> {
    let options = Options {
        limits: *limits,
        annotations: ifpdf_model::AnnotationChoice::Print,
        ..Options::default()
    };
    let interpreter = Interpreter::new(doc, options)
        .map_err(|e| model_error(&e))?
        .value;
    let mut pass = Pass::default();
    let mut known = BTreeSet::new();
    let mut again = Vec::new();
    for number in 1..=doc.page_count() {
        let Some(page) = doc.page(number) else {
            continue;
        };
        let page = page.map_err(|e| model_error(&e))?;
        let mut collect = Collect::new(&mut pass, budget, &mut known);
        let nulls = has_nulls(doc, &page);
        let outcome = if nulls {
            let list = listed(&page, nulls).map_err(|e| model_error(&e))?;
            let result = interpreter.census_measured_with(&page, Arc::new(list), &mut collect);
            result.0
        } else {
            interpreter.run(&page, &mut collect)
        };
        collect.end()?;
        let outcome = outcome.map_err(|e| model_error(&e))?;
        if unshown && (outcome.hidden_oc || page.dict().get(b"Annots").is_some()) {
            again.push((page, outcome.hidden_oc, nulls));
        }
    }
    let all_shown = Interpreter::with_layers(doc, doc.layers_absent(), options);
    let mut states = UnshownStates::default();
    // The steps of the search for states, over all pages.
    let mut left = u64::try_from(limits.items).unwrap_or(u64::MAX);
    let shown = budget.used();
    let mut all: Option<Pass> = None;
    for (page, layers, nulls) in &again {
        // What cannot be read adds nothing.
        let mut list = listed(page, *nulls).unwrap_or_default();
        let more = unshown_of(doc, page, &list, &mut states, &mut left).unwrap_or_default();
        if !layers && more.is_empty() {
            continue;
        }
        let given = *nulls || !more.is_empty();
        list.extend(more);
        let before = budget.used();
        let mut found = Pass::default();
        let mut parts = BTreeSet::new();
        let mut collect = Collect::new(&mut found, budget, &mut parts);
        let result = if given {
            all_shown.census_measured_with(page, Arc::new(list), &mut collect)
        } else {
            all_shown.census_measured(page, &mut collect)
        };
        let mut kept = collect.end();
        budget.release(budget.used() - before);
        // What cannot be read or is over a limit adds nothing. A page is merged before the next one.
        if kept.is_ok() && result.0.is_ok() {
            kept = merge(&mut all, found, &pass, budget, &mut known);
        }
        if kept.is_err() {
            budget.release(budget.used() - shown);
            return Ok((None, pass, 0));
        }
    }
    Ok(match all {
        Some(all) => (Some(pass), all, budget.used() - shown),
        None => (None, pass, 0),
    })
}

/// [`Pass::add`] to `all`, which begins as a copy of the pass over what is `shown`.
fn merge(
    all: &mut Option<Pass>,
    found: Pass,
    shown: &Pass,
    budget: &mut Budget,
    known: &mut BTreeSet<usize>,
) -> Result<(), Error> {
    let all = match all {
        Some(all) => all,
        None => {
            budget.charge(shown.copied(), None)?;
            all.insert(shown.clone())
        }
    };
    all.add(found, shown, budget, known)
}

/// Whether an item of `/Annots` is null or refers to no object, as a deleted annotation leaves it: the
/// interpreter's own reading refuses such a list. An item that many places name is looked at once.
fn has_nulls(doc: &Document, page: &Page<'_>) -> bool {
    let mut held = None;
    let Ok(Some(Object::Array(items))) = entry(doc, page.dict(), b"Annots", &mut held) else {
        return false;
    };
    let mut seen = BTreeSet::new();
    items.iter().any(|item| {
        let fresh = item.as_ref_id().is_none_or(|id| seen.insert(id));
        fresh && matches!(reach(doc, item, &mut None), Ok(None))
    })
}

/// The annotations of `page`; with `nulls` ([`has_nulls`]) without the null items, as the PDF/A check
/// reads the page.
fn listed(page: &Page<'_>, nulls: bool) -> Result<Vec<Annotation>, ifpdf_model::Error> {
    if nulls {
        let read = page.annotations_without_nulls(ifpdf_model::Purpose::Print)?;
        return Ok(read.value);
    }
    if page.dict().get(b"Annots").is_none() {
        return Ok(Vec::new());
    }
    Ok(page.annotations_omitted()?.0.value)
}

/// One annotation for each state that a printed one of `list`, the annotations of `page`, does not show
/// and no run has met; `None`: `left` is spent.
fn unshown_of(
    doc: &Document,
    page: &Page<'_>,
    list: &[Annotation],
    states: &mut UnshownStates,
    left: &mut u64,
) -> Option<Vec<Annotation>> {
    let mut spend = |steps: u64| {
        let rest = left.checked_sub(steps);
        *left = rest.unwrap_or(0);
        rest.is_some()
    };
    let mut more = Vec::new();
    for annotation in list.iter().filter(|annotation| annotation.shown()) {
        // What cannot be read adds nothing.
        let found = states.next(doc, page.resources(), annotation, &mut spend);
        more.append(&mut found.unwrap_or_else(|_| Some(Vec::new()))?);
    }
    Some(more)
}

/// The resource dictionary of a page: its holder, number and path.
type PageResources = (Option<ObjId>, Option<ObjId>, Vec<Step>);

/// The states of annotations that are not shown and went through a run: a form that can call no
/// further stream once in a document, any other once for each resource dictionary of the pages,
/// which a form without `/Resources` takes. The embedding with [`super::Embed::with_unshown`] and
/// the PDF/A check go by it, so what the check judges is what the embedding ran.
#[derive(Debug, Default)]
pub struct UnshownStates {
    /// The number of each resource dictionary of the pages.
    pages: BTreeMap<PageResources, usize>,
    /// The forms that were given, with the resources of the page for one that takes them.
    met: BTreeSet<(ObjId, Option<usize>)>,
    /// The dictionaries of states that were read, by place and page resources, and the form that was
    /// not given then: the one its annotation shows.
    read: BTreeMap<(ObjId, Vec<Step>, usize), Option<ObjId>>,
    /// Whether a form can call no further stream, by its number; the same of a resource dictionary and
    /// of a `/Font` category: many forms can share one.
    forms: BTreeMap<ObjId, bool>,
    resources: BTreeMap<ObjId, bool>,
    fonts: BTreeMap<ObjId, bool>,
}

impl UnshownStates {
    /// The states of `annotation`, on a page of `resources`, that no call has given yet
    /// ([`Annotation::unshown_states`]). A dictionary of states that many annotations name is read once
    /// for the resources of a page, and once more if another annotation shows another state. `spend` is
    /// asked for each step before it is made: an entry of a dictionary of states or of fonts.
    /// `Ok(None)`: it refused.
    pub fn next(
        &mut self,
        doc: &Document,
        resources: &Resources<'_>,
        annotation: &Annotation,
        spend: &mut dyn FnMut(u64) -> bool,
    ) -> Result<Option<Vec<Annotation>>, ifpdf_model::Error> {
        let path = resources.path().to_vec();
        let fresh = self.pages.len();
        let page = (resources.holder(), resources.id(), path);
        let page = *self.pages.entry(page).or_insert(fresh);
        let shown = match annotation.appearance() {
            Appearance::Stream(stream) => stream.id(),
            _ => None,
        };
        let mut spent = false;
        let mut entered = None;
        let states = annotation.unshown_states(doc, &mut |states| {
            let place = (states.holder(), states.path().to_vec(), page);
            let left = match self.read.get(&place) {
                Some(None) => return false,
                Some(left) if *left == shown => return false,
                // All but `left` were given; it is now, and the one shown was.
                Some(_) => None,
                None => shown,
            };
            let entries = states.dict().map_or(0, Dict::len);
            spent = !spend(u64::try_from(entries).unwrap_or(u64::MAX));
            entered = (!spent).then_some((place, left));
            !spent
        })?;
        if spent {
            return Ok(None);
        }
        // Not after an error: the states it took are given to no one.
        self.read.extend(entered);
        let mut new = Vec::new();
        for state in states {
            let Some(stream) = &state.appearance else {
                continue;
            };
            let Some(id) = stream.id() else { continue };
            let closed = match self.forms.get(&id) {
                Some(&closed) => closed,
                None => {
                    let Some(closed) = self.closed(doc, stream, spend) else {
                        return Ok(None);
                    };
                    self.forms.insert(id, closed);
                    closed
                }
            };
            if self.met.insert((id, (!closed).then_some(page))) {
                new.push(state);
            }
        }
        Ok(Some(new))
    }

    /// Whether the form `stream` has its own `/Resources` and they can call no further stream: no
    /// `/XObject`, `/Pattern` and `/ExtGState`, no Type 3 font. What cannot be read says no; `None`:
    /// the steps are spent.
    fn closed(
        &mut self,
        doc: &Document,
        stream: &Value,
        spend: &mut dyn FnMut(u64) -> bool,
    ) -> Option<bool> {
        let read = Resources::of(doc, stream).ok();
        let Some(resources) = read.and_then(|read| read.value) else {
            return Some(false);
        };
        if let Some(known) = resources.id().and_then(|id| self.resources.get(&id)) {
            return Some(*known);
        }
        let dict = resources.dict();
        let calls = [&b"XObject"[..], b"Pattern", b"ExtGState"]
            .into_iter()
            .any(|key| !matches!(entry(doc, dict, key, &mut None), Ok(None)));
        let closed = !calls && self.plain(doc, dict, spend)?;
        if let Some(id) = resources.id() {
            self.resources.insert(id, closed);
        }
        Some(closed)
    }

    /// Whether the `/Font` of `resources` has no Type 3 font.
    fn plain(
        &mut self,
        doc: &Document,
        resources: &Dict,
        spend: &mut dyn FnMut(u64) -> bool,
    ) -> Option<bool> {
        let mut held = None;
        let fonts = match entry(doc, resources, b"Font", &mut held) {
            Ok(None) => return Some(true),
            Ok(Some(Object::Dict(fonts))) => fonts,
            _ => return Some(false),
        };
        let id = match resources.get(b"Font") {
            Some(Object::Ref(id)) => match doc.follow(*id) {
                Ok(Chain::End(end)) => Some(end),
                _ => return Some(false),
            },
            _ => None,
        };
        if let Some(known) = id.and_then(|id| self.fonts.get(&id)) {
            return Some(*known);
        }
        let mut plain = true;
        for (_, font) in fonts.iter() {
            if !spend(1) {
                return None;
            }
            let mut held = None;
            plain = match reach(doc, font, &mut held) {
                Ok(None) => true,
                Ok(Some(Object::Dict(font))) => {
                    matches!(entry(doc, font, b"Subtype", &mut None),
                        Ok(Some(Object::Name(name))) if name.as_bytes() != b"Type3")
                }
                _ => false,
            };
            if !plain {
                break;
            }
        }
        if let Some(id) = id {
            self.fonts.insert(id, plain);
        }
        Some(plain)
    }
}

/// `object` at the end of its references, kept in `held`: `Ok(None)` for null and for no object (ISO
/// 32000-1, 7.3.7, 7.3.10), an error for a stream, a loop and what cannot be read.
fn reach<'o>(
    doc: &Document,
    object: &'o Object,
    held: &'o mut Option<Value>,
) -> Result<Option<&'o Object>, ()> {
    let object = match object {
        Object::Ref(id) => {
            let Ok(Chain::End(end)) = doc.follow(*id) else {
                return Err(());
            };
            *held = doc.value(end).map_err(|_| ())?;
            match held {
                Some(value) => value.object().ok_or(())?,
                None => return Ok(None),
            }
        }
        object => object,
    };
    Ok(Some(object).filter(|object| !matches!(object, Object::Null)))
}

/// [`reach`] of the value of `key` in `dict`.
fn entry<'o>(
    doc: &Document,
    dict: &'o Dict,
    key: &[u8],
    held: &'o mut Option<Value>,
) -> Result<Option<&'o Object>, ()> {
    match dict.get(key) {
        Some(object) => reach(doc, object, held),
        None => Ok(None),
    }
}

/// A walk from the trailer: each indirect object once.
#[derive(Default)]
pub(crate) struct Graph {
    /// Object → the objects whose values refer to it.
    pub parents: BTreeMap<ObjId, BTreeSet<ObjId>>,
    /// Subset tags of the `/BaseFont` and `/FontName` names of the document (T5).
    pub tags: BTreeSet<[u8; 6]>,
}

fn refs(object: &Object, out: &mut BTreeSet<ObjId>, names: &mut Vec<Vec<u8>>) {
    match object {
        Object::Ref(id) => {
            out.insert(*id);
        }
        Object::Array(items) => items.iter().for_each(|o| refs(o, out, names)),
        Object::Dict(dict) => refs_in(dict, out, names),
        _ => {}
    }
}

fn refs_in(dict: &Dict, out: &mut BTreeSet<ObjId>, names: &mut Vec<Vec<u8>>) {
    for (key, value) in dict.iter() {
        if matches!(key.as_bytes(), b"BaseFont" | b"FontName")
            && let Some(name) = value.as_name()
        {
            names.push(name.to_vec());
        }
        refs(value, out, names);
    }
}

/// What the object `id` refers to, each once; the tagged names go to `names`.
fn children(doc: &Document, id: ObjId, names: &mut Vec<Vec<u8>>) -> Result<BTreeSet<ObjId>, Error> {
    let mut children = BTreeSet::new();
    if let Some(parsed) = doc.get(id).map_err(|e| model_error(&e))? {
        match &parsed.body {
            Body::Object(object) => refs(object, &mut children, names),
            Body::Stream(stream) => refs_in(&stream.dict, &mut children, names),
        }
    }
    Ok(children)
}

/// `lost` with everything that only the lost hold, up to the fixed point. Each lost object lowers
/// once the count of the owners of what it refers to; at 0 that is lost too. A ring that nothing
/// else holds is not found.
pub(crate) fn with_held(
    doc: &Document,
    graph: &Graph,
    mut lost: BTreeSet<ObjId>,
) -> Result<BTreeSet<ObjId>, Error> {
    let mut left: BTreeMap<ObjId, usize> = BTreeMap::new();
    let mut work: Vec<ObjId> = lost.iter().copied().collect();
    while let Some(id) = work.pop() {
        for child in children(doc, id, &mut Vec::new())? {
            #[cfg(test)]
            crate::steps::add(crate::steps::Step::Owners, 1);
            let owners = graph.parents.get(&child).map_or(0, BTreeSet::len);
            let left = left.entry(child).or_insert(owners);
            *left = left.saturating_sub(1);
            if *left == 0 && lost.insert(child) {
                work.push(child);
            }
        }
    }
    Ok(lost)
}

pub(crate) fn walk(doc: &Document) -> Result<Graph, Error> {
    let mut graph = Graph::default();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut names = Vec::new();
    let mut start = BTreeSet::new();
    refs(
        &Object::Dict(doc.store().trailer().clone()),
        &mut start,
        &mut names,
    );
    let mut stack: Vec<ObjId> = start.into_iter().rev().collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        for child in children(doc, id, &mut names)?.into_iter().rev() {
            graph.parents.entry(child).or_default().insert(id);
            if !seen.contains(&child) {
                stack.push(child);
            }
        }
    }
    for name in names {
        if ifpdf_content::substitute::subset_prefix(&name)
            && let Some(tag) = name.get(..6).and_then(|t| <[u8; 6]>::try_from(t).ok())
        {
            graph.tags.insert(tag);
        }
    }
    Ok(graph)
}

/// A value of the document, not copied.
pub(crate) enum Lies<'a> {
    Here(&'a Object),
    There(Arc<Parsed>),
}

impl Lies<'_> {
    /// The value; a stream is none.
    pub fn object(&self) -> Option<&Object> {
        match self {
            Lies::Here(object) => Some(object),
            Lies::There(parsed) => match &parsed.body {
                Body::Object(object) => Some(object),
                Body::Stream(_) => None,
            },
        }
    }

    /// The dictionary, that of a stream too.
    pub fn dict(&self) -> Option<&Dict> {
        match self {
            Lies::Here(object) => object.as_dict(),
            Lies::There(parsed) => match &parsed.body {
                Body::Object(object) => object.as_dict(),
                Body::Stream(stream) => Some(&stream.dict),
            },
        }
    }
}

/// The value behind a reference (one step).
pub(crate) fn resolve<'a>(doc: &Document, object: &'a Object) -> Option<Lies<'a>> {
    match object {
        Object::Ref(id) => object_of(doc, *id),
        other => Some(Lies::Here(other)),
    }
}

/// The value of the object `id`.
pub(crate) fn object_of(doc: &Document, id: ObjId) -> Option<Lies<'static>> {
    Some(Lies::There(doc.get(id).ok()??))
}

/// Font dictionaries of `/AcroForm /DR /Font`.
pub(crate) fn acroform(doc: &Document) -> BTreeSet<At> {
    let next = |value: &Value, key: &[u8]| -> Option<Value> {
        let value = value.key(key)?;
        match value.object().and_then(Object::as_ref_id) {
            Some(id) => doc.value(id).ok()?,
            None => Some(value),
        }
    };
    let fonts = || -> Option<BTreeSet<At>> {
        let root = doc.store().trailer().get(b"Root")?.as_ref_id()?;
        let form = next(&doc.value(root).ok()??, b"AcroForm")?;
        let fonts = next(&next(&form, b"DR")?, b"Font")?;
        let keys = fonts.dict()?.iter().map(|(key, _)| key);
        Some(
            keys.filter_map(|key| next(&fonts, key.as_bytes()))
                .map(|value| At::of(&value))
                .collect(),
        )
    };
    fonts().unwrap_or_default()
}
