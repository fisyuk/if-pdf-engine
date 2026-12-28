//! The forms and images that no content paints: every form and image XObject that a walked resource
//! dictionary names is converted, or left out of the output, or refused with its name. The walked
//! dictionaries are those of the pages, of every stream the pass entered (forms, tiling patterns,
//! Type 3 fonts, groups of soft masks) and of every stream the lexical walk reads.
//!
//! An entry whose object the pass did not get and no walk read is a candidate. If a `Do` of a
//! stream where its dictionary is in force names it (a content that stopped before it, an image
//! whose own `/OC` is off), it is converted as a called one, or stays as written if only the group
//! of a soft mask names it. The same holds for a `Do` that does not find the name in the `/XObject`
//! of its own stream or Type 3 font: such a name is looked up in the resources of the page and of
//! the callers (ISO 32000-2, 7.8.3). Read for it are the walked streams, and the glyphs, tiling
//! patterns and groups of soft masks that a walked dictionary names, shown or not, with what these
//! name in turn, and what a viewer can paint besides the pages: the current appearances of
//! annotations that a layer hides, button icons, the overlays of redactions and named appearances.
//! Such a content can also share its `/XObject` with a walked dictionary: a name that it finds there
//! counts too. In a document with template pages, which no pass reads, every name counts. The rest is
//! painted by nothing (8.10.1): the entry is removed, unless another object of the document refers
//! to the form or the image.
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ifpdf_content::Interpreter;
use ifpdf_content::edit::{OpTarget, each_operator, resolve_dict};
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, Page};

use crate::pass::{Collected, Colors, Pass, ResDict, Unit, at_end, decode_cost, end_of, last};
use crate::report::Report;
use crate::{Error, Limits, code, lexical};

/// An `/XObject` dictionary: the object that holds it and the keys that lead to it there.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct At {
    pub holder: ObjId,
    pub path: Vec<Name>,
}

/// The entries removed from one `/XObject` dictionary.
pub(crate) type Left = BTreeMap<At, Vec<Name>>;

/// A content where a resource dictionary is in force.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Page(usize),
    Stream(ObjId),
}

/// An appearance stream of an annotation.
pub(crate) struct View {
    pub id: ObjId,
    /// `as`, `down`, `roll`; `unp`: of an annotation that does not print.
    pub kind: &'static str,
    /// The appearance that the pass paints, unless a layer that is off hides the annotation.
    pub current: bool,
}

/// The appearance streams of the page's annotations: the roots of the walks of streams without
/// calls, the conversion's and the black paint's. `each` sees the dictionary of every annotation.
/// An error of the list is an error here: a skip would leave the `/D`, `/R` and other-state `/N`
/// streams of the annotations beside it unwalked, in silence (the page run leaves out an entry
/// without `/Subtype`).
pub(crate) fn views(
    doc: &Document,
    page: &Page<'_>,
    each: &mut dyn FnMut(&Dict),
) -> Result<Vec<View>, Error> {
    let mut views = Vec::new();
    for annotation in &page.annotations()?.value {
        let dict = annotation.dict();
        each(dict);
        let selected = match annotation.appearance() {
            ifpdf_model::Appearance::Stream(value) => value.id(),
            _ => None,
        };
        let printed = annotation.printed();
        let Some(ap) = dict
            .get(b"AP")
            .and_then(|ap| resolve_dict(doc, ap).ok().flatten())
        else {
            continue;
        };
        for (key, kind) in [(&b"N"[..], "as"), (&b"D"[..], "down"), (&b"R"[..], "roll")] {
            for id in appearance_streams(doc, &ap, key) {
                views.push(View {
                    id,
                    kind: if printed { kind } else { "unp" },
                    current: printed && kind == "as" && Some(id) == selected,
                });
            }
        }
    }
    Ok(views)
}

/// The streams that an annotation holds beside its `/AP`: the icons of a button (ISO 32000-2,
/// Table 192) and the overlay of a redaction (Table 195).
pub(crate) fn icons(doc: &Document, annotation: &Dict, ids: &mut BTreeSet<ObjId>) {
    let mut add = |dict: &Dict, keys: &[&[u8]]| {
        let values = keys.iter().filter_map(|key| dict.get(key));
        ids.extend(values.filter_map(|value| end_of(doc, value)));
        Some(())
    };
    add(annotation, &[b"RO"]);
    if let Some(mk) = annotation.get(b"MK") {
        at_end(doc, mk, |mk| add(mk.as_dict()?, &[b"I", b"RI", b"IX"]));
    }
}

/// The streams of an `/AP` entry `key`: a stream or a dictionary of states.
fn appearance_streams(doc: &Document, ap: &Dict, key: &[u8]) -> Vec<ObjId> {
    let Some(entry) = ap.get(key) else {
        return Vec::new();
    };
    if let Some(id) = entry.as_ref_id()
        && doc
            .get(id)
            .ok()
            .flatten()
            .is_some_and(|p| matches!(p.body, Body::Stream(_)))
    {
        return vec![id];
    }
    let Some(states) = resolve_dict(doc, entry).ok().flatten() else {
        return Vec::new();
    };
    let mut ids: Vec<ObjId> = states.iter().filter_map(|(_, v)| v.as_ref_id()).collect();
    ids.sort();
    ids
}

/// An `/XObject` dictionary with what the walk knows of it.
#[derive(Default)]
struct Node {
    /// The forms and images it names; `true`: a form.
    entries: BTreeMap<Name, (ObjId, bool)>,
    /// The contents where it is in force; `true`: in a soft mask or a kept unit.
    sources: Vec<(Source, bool)>,
    known: BTreeSet<(Source, bool)>,
    /// The sources already read.
    read: usize,
    /// The names of `entries` that a `Do` names, outside masks and in them.
    done: [BTreeSet<Name>; 2],
    /// A source that cannot be read: it may name any entry.
    unread: [bool; 2],
    /// The signatures of the `/Default*` of the pages that reach it.
    signatures: BTreeSet<usize>,
    /// `/DefaultGray`, `/DefaultRGB`, `/DefaultCMYK` beside it.
    defaults: [bool; 3],
}

impl Node {
    fn add(&mut self, sources: &[(Source, bool)], signature: usize) {
        self.signatures.insert(signature);
        for source in sources {
            if self.known.insert(*source) {
                self.sources.push(*source);
            }
        }
    }
}

/// The pages by the signature of their `/Default*`: the signature and the first page of each.
#[derive(Default)]
pub(crate) struct Signatures {
    known: BTreeMap<Vec<String>, usize>,
    first: Vec<(bool, usize)>,
}

impl Signatures {
    pub(crate) fn of(&mut self, signature: Vec<String>, page: usize) -> usize {
        let defaults = !signature.is_empty();
        let next = self.first.len();
        let index = *self.known.entry(signature).or_insert(next);
        if index == next {
            self.first.push((defaults, page));
        }
        index
    }
}

pub(crate) struct Calls<'a, 'c, 'd> {
    pub doc: &'d Document,
    pub interpreter: &'a Interpreter<'d>,
    pub colors: &'a mut Colors<'c>,
    pub out: &'a mut Collected,
    pub report: &'a mut Report,
    pub limits: &'a Limits,
    pub seen: &'a mut lexical::Seen,
    pub signatures: &'a Signatures,
    /// The streams of annotations that a viewer can paint and neither the pass nor a walk reads:
    /// the current appearances under a layer that is off, and [`icons`]. They stay as written, what
    /// they paint from a dictionary of the page does not go out of the output.
    pub unentered: BTreeSet<ObjId>,
}

#[derive(Default)]
struct State {
    nodes: BTreeMap<At, Node>,
    /// Dictionaries with entries or contents that were not looked at.
    fresh: BTreeSet<At>,
    called: BTreeSet<ObjId>,
    /// The `/XObject` of each resource dictionary already read.
    read: BTreeMap<ResDict, Option<At>>,
    outside: Outside,
}

/// The names after `Do` that a content looks up outside its own `/XObject`. In pairs: outside masks
/// and kept units, and in them.
#[derive(Default)]
struct Outside {
    names: [BTreeSet<Name>; 2],
    /// The names that such a content finds in its own `/XObject`, by that dictionary. A stream or a
    /// font that no walk reads can share it with the page, now or once a walk reaches it.
    inside: [BTreeMap<At, BTreeSet<Name>>; 2],
    /// A content that cannot be read: it may name any entry.
    unread: [bool; 2],
    /// The contents not read yet: the stream, the `/XObject` of its own or of its font, whether it
    /// is in a mask or a kept unit.
    next: Vec<(ObjId, Own, bool)>,
    /// The contents and the `/CharProcs` already looked at.
    contents: BTreeSet<(ObjId, Own, bool)>,
    /// The resource dictionaries not looked at; the first flag as in `next`, the second: no walk
    /// reads it, so its forms are looked at here.
    dicts: Vec<(Names, bool, bool)>,
    /// What was already looked at, by its part.
    known: BTreeSet<(&'static str, ObjId, bool)>,
}

/// The `/XObject` where a content looks first; `None`: there is none, or it has no place of its own.
type Own = Option<Rc<At>>;

/// A resource dictionary: its place, or a copy of one that has none.
enum Names {
    At(ResDict),
    Here(Dict),
}

/// The categories of a resource dictionary with contents, by the parts of [`Outside::known`]: of the
/// category and of its entry.
const PARTS: [(&[u8], &str, &str); 4] = [
    (b"Font", "fonts", FONT),
    (b"ExtGState", "states", STATE),
    (b"Pattern", "patterns", PATTERN),
    (b"XObject", "forms", FORM),
];
const FONT: &str = "font";
const STATE: &str = "state";
const PATTERN: &str = "pattern";
const FORM: &str = "form";

impl Outside {
    /// Whether `id` is new as `part`: what was seen outside masks is not looked at again in one.
    fn once(&mut self, part: &'static str, id: ObjId, masked: bool) -> bool {
        !self.known.contains(&(part, id, false)) && self.known.insert((part, id, masked))
    }

    /// The same for a content or a `/CharProcs`: one seen without an `/XObject` named all it can.
    fn unread_yet(&mut self, id: ObjId, own: &Own, masked: bool) -> bool {
        let seen = |own: Own, masked: bool| self.contents.contains(&(id, own, masked));
        !(seen(None, false) || seen(None, masked) || seen(own.clone(), false))
            && self.contents.insert((id, own.clone(), masked))
    }

    fn content(&mut self, id: ObjId, own: Own, masked: bool) {
        if self.unread_yet(id, &own, masked) {
            self.next.push((id, own, masked));
        }
    }

    /// A content of `slot` cannot be read: every name counts as named already.
    fn all(&self, slot: usize) -> bool {
        self.unread.get(slot) == Some(&true)
    }

    /// Whether a content names the entry `name` of the dictionary `at`.
    fn names(&self, at: &At, name: &Name, slot: usize) -> bool {
        let inside = || self.inside.get(slot)?.get(at);
        self.all(slot)
            || self
                .names
                .get(slot)
                .is_some_and(|names| names.contains(name))
            || inside().is_some_and(|names| names.contains(name))
    }
}

impl<'c, 'd> Calls<'_, 'c, 'd>
where
    'd: 'c,
{
    /// After the walks of the appearances and the hidden forms. The removals go to
    /// [`Collected::left`].
    pub(crate) fn finish(mut self, pages: &[usize]) -> Result<(), Error> {
        self.settle(pages)?;
        // A walk names the stream where it passed the limit.
        if self.over() && !self.out.refusals.contains_key(code::LIMIT) {
            return Err(Error::new(code::LIMIT, "work limit exceeded"));
        }
        Ok(())
    }

    fn settle(&mut self, pages: &[usize]) -> Result<(), Error> {
        let mut state = State::default();
        state.called.extend(self.out.entered.iter().copied());
        state
            .called
            .extend(self.out.hidden.iter().map(|(id, ..)| *id));
        state.called.extend(self.out.seen_images.iter().copied());
        for (index, signature) in pages.iter().enumerate() {
            let Some(page) = self.doc.page(index + 1) else {
                continue;
            };
            if let Some(dict) = ResDict::of(page?.resources()) {
                let source = [(Source::Page(index + 1), false)];
                self.resources(&mut state, dict, &source, *signature);
            }
        }
        for (id, font, masked, signature) in std::mem::take(&mut self.out.scopes) {
            if self.over() {
                return Ok(());
            }
            if font {
                self.font(&mut state, id, masked, signature);
            } else {
                // The group of a soft mask is called, though no `Do` names it.
                state.called.insert(id);
                self.stream(&mut state, id, masked, signature);
            }
        }
        self.drain(&mut state);
        self.named(&mut state);
        for id in std::mem::take(&mut self.unentered) {
            self.spend(1);
            // Read as a pattern is: whether it has a `/Subtype` or not.
            self.entry(&mut state, PATTERN, &Object::Ref(id), false);
        }
        loop {
            while let Some(at) = state.fresh.pop_first() {
                self.look(&mut state, &at)?;
                self.drain(&mut state);
                if self.over() {
                    return Ok(());
                }
            }
            if !self.outside(&mut state) {
                break;
            }
        }
        let left = self.open(&state);
        if left.is_empty() || self.over() {
            return Ok(());
        }
        let ids: BTreeSet<ObjId> = left
            .iter()
            .flat_map(|(at, names)| names.iter().map(move |name| (at, name)))
            .filter_map(|(at, name)| Some(state.nodes.get(at)?.entries.get(name)?.0))
            .collect();
        let (reached, masks) = self.reached(&left);
        if self.over() {
            return Ok(());
        }
        for (at, names) in &left {
            for name in names {
                self.held(&mut state, at, name, &masks, |id| reached.contains(&id))?;
            }
        }
        self.drain(&mut state);
        // What such a form names is reached through it.
        while let Some(at) = state.fresh.pop_first() {
            let names: Vec<Name> = state
                .nodes
                .get(&at)
                .map(|node| node.entries.keys().cloned().collect())
                .unwrap_or_default();
            self.spend(names.len() as u64);
            if self.over() {
                return Ok(());
            }
            for name in names {
                self.held(&mut state, &at, &name, &masks, |id| {
                    reached.contains(&id) || !ids.contains(&id)
                })?;
            }
            self.drain(&mut state);
        }
        self.out.left = self.open(&state);
        let mut gone: BTreeMap<ObjId, bool> = BTreeMap::new();
        for (at, names) in &self.out.left {
            if let Some(node) = state.nodes.get(at) {
                gone.extend(
                    names
                        .iter()
                        .filter_map(|name| node.entries.get(name).copied()),
                );
            }
        }
        self.report.uncalled.left_forms = gone.values().filter(|form| **form).count();
        self.report.uncalled.left_images = gone.len() - self.report.uncalled.left_forms;
        self.out.left_places = gone.keys().map(|id| place(*id)).collect();
        Ok(())
    }

    /// What the `/Names` of the catalog leads a viewer to (ISO 32000-2, Table 32): the streams of
    /// `/AP` are read as those of annotations; a page of `/Templates`, with its annotations, may name
    /// any entry.
    fn named(&mut self, state: &mut State) {
        let doc = self.doc;
        let of = |key: &[u8]| {
            let names = doc.catalog().get(b"Names")?;
            at_end(doc, names, |names| names.as_dict()?.get(key).cloned())
        };
        let templates = of(b"Templates");
        if templates
            .is_some_and(|tree| at_end(doc, &tree, |tree| tree.as_dict().map(|_| ())).is_some())
        {
            state.outside.unread[0] = true;
        }
        let mut next: Vec<Object> = of(b"AP").into_iter().collect();
        let mut known: BTreeSet<ObjId> = BTreeSet::new();
        while let Some(node) = next.pop() {
            self.spend(1);
            if self.over() {
                return;
            }
            if end_of(doc, &node).is_some_and(|id| !known.insert(id)) {
                continue;
            }
            for key in [&b"Kids"[..], b"Names"] {
                let Some(list) = at_end(doc, &node, |node| node.as_dict()?.get(key).cloned())
                else {
                    continue;
                };
                // Many nodes can share one array.
                if end_of(doc, &list).is_some_and(|id| !known.insert(id)) {
                    continue;
                }
                let Some(items) = at_end(doc, &list, |list| match list {
                    Object::Array(items) => Some(items.to_vec()),
                    _ => None,
                }) else {
                    continue;
                };
                self.spend(items.len() as u64);
                match key {
                    b"Kids" => next.extend(items),
                    // The keys between the values are strings.
                    _ => self
                        .unentered
                        .extend(items.iter().filter_map(|value| end_of(doc, value))),
                }
            }
        }
    }

    fn spend(&mut self, units: u64) {
        self.out.work = self.out.work.saturating_add(units);
    }

    /// Past the limit of work: the run ends with `pdf.limit` ([`crate::run`]).
    fn over(&self) -> bool {
        self.out.work > self.limits.work
    }

    /// The streams that a walk read since the last call.
    fn drain(&mut self, state: &mut State) {
        state
            .called
            .extend(std::mem::take(&mut self.out.lexical_images));
        for (id, signature) in std::mem::take(&mut self.out.walked) {
            state.called.insert(id);
            self.stream(state, id, false, signature);
        }
    }

    /// The resource dictionary of the stream `id`.
    fn stream(&mut self, state: &mut State, id: ObjId, masked: bool, signature: usize) {
        self.spend(1);
        let own = stream_of(self.doc, id, |dict| xobjects_of(self.doc, Some(id), dict));
        state.outside.content(id, own.map(Rc::new), masked);
        // Its dictionary is walked: [`Calls::scan`] has nothing to look for below it.
        state.outside.once(PATTERN, id, masked);
        state.outside.once(FORM, id, masked);
        if let Some(dict) = own_resources(self.doc, id) {
            self.resources(state, dict, &[(Source::Stream(id), masked)], signature);
        }
    }

    /// The resource dictionary of the Type 3 font `id`: in force in all its glyphs.
    fn font(&mut self, state: &mut State, id: ObjId, masked: bool, signature: usize) {
        self.spend(1);
        let Some(font) = dict_of(self.doc, id) else {
            return;
        };
        self.glyphs_outside(state, Some(id), &font, masked);
        state.outside.once(FONT, id, masked);
        if let Some(dict) = own_resources(self.doc, id) {
            let glyphs = self.glyphs(&font, masked);
            self.resources(state, dict, &glyphs, signature);
        }
    }

    /// The glyphs of the Type 3 font `font`, the object `id` or a dictionary without a number.
    fn glyphs_outside(&mut self, state: &mut State, id: Option<ObjId>, font: &Dict, masked: bool) {
        let mut own: Own = xobjects_of(self.doc, id, font).map(Rc::new);
        let procs = font.get(b"CharProcs");
        if let Some(procs) = procs.and_then(|procs| end_of(self.doc, procs)) {
            if !state.outside.unread_yet(procs, &own, masked) {
                return;
            }
            // Many fonts can share the glyphs, each with an `/XObject` of its own: from the second
            // font on every name of the glyphs counts, and they are gone through no more.
            if own.is_some() && !state.outside.once("procs", procs, masked) {
                own = None;
                if !state.outside.unread_yet(procs, &own, masked) {
                    return;
                }
            }
        }
        for (glyph, _) in self.glyphs(font, masked) {
            if let Source::Stream(id) = glyph {
                state.outside.content(id, own.clone(), masked);
            }
        }
    }

    /// The contents that the resource dictionaries of [`Outside::dicts`] name, whether anything
    /// shows them or not, with what these name in turn; each once.
    fn scan(&mut self, state: &mut State) {
        while let Some((names, masked, forms)) = state.outside.dicts.pop() {
            self.spend(1);
            let found = match names {
                Names::At(dict) => resources_of(self.doc, dict),
                Names::Here(dict) => Some(dict),
            };
            let Some(found) = found else { continue };
            for (key, part, entry) in PARTS {
                let Some(value) = found.get(key).filter(|_| forms || entry != FORM) else {
                    continue;
                };
                if end_of(self.doc, value).is_some_and(|id| !state.outside.once(part, id, masked)) {
                    continue;
                }
                let entries = at_end(self.doc, value, |object| object.as_dict().cloned());
                let entries = entries.unwrap_or_default();
                self.spend(entries.len() as u64);
                for (_, value) in entries.iter() {
                    if self.over() {
                        return;
                    }
                    self.entry(state, entry, value, masked);
                }
            }
        }
    }

    /// An entry of a resource dictionary, by its part in [`PARTS`].
    fn entry(&mut self, state: &mut State, part: &'static str, value: &Object, masked: bool) {
        let doc = self.doc;
        let id = end_of(doc, value);
        if id.is_some_and(|id| !state.outside.once(part, id, masked)) {
            return;
        }
        match (part, id) {
            (FONT, _) => {
                let font = at_end(doc, value, |font| {
                    let font = font.as_dict()?;
                    is_name(doc, font.get(b"Subtype")?, b"Type3").then(|| font.clone())
                });
                if let Some(font) = font {
                    self.glyphs_outside(state, id, &font, masked);
                    self.below(state, id, &font, masked);
                }
            }
            (STATE, _) => {
                let of =
                    |key: &[u8]| at_end(doc, value, |state| state.as_dict()?.get(key).cloned());
                // `/Font` is an array of the font and its size (ISO 32000-2, Table 57).
                if let Some(pair) = of(b"Font")
                    && end_of(doc, &pair).is_none_or(|id| state.outside.once("pair", id, masked))
                    && let Some(font) = at_end(doc, &pair, |pair| match pair {
                        Object::Array(pair) => pair.first().cloned(),
                        _ => None,
                    })
                {
                    self.entry(state, FONT, &font, masked);
                }
                if let Some(mask) = of(b"SMask")
                    && let Some(group) =
                        at_end(doc, &mask, |mask| mask.as_dict()?.get(b"G")?.as_ref_id())
                {
                    self.entry(state, FORM, &Object::Ref(group), true);
                }
            }
            (_, Some(id)) if part != FORM || is_form(doc, id) == Some(true) => {
                if let Some(dict) = stream_of(doc, id, |dict| Some(dict.clone())) {
                    let own = xobjects_of(doc, Some(id), &dict);
                    state.outside.content(id, own.map(Rc::new), masked);
                    self.below(state, Some(id), &dict, masked);
                }
            }
            _ => {}
        }
    }

    /// The `/Resources` of `owner`, a stream or a font that no walk reads.
    fn below(&mut self, state: &mut State, id: Option<ObjId>, owner: &Dict, masked: bool) {
        let names = match owner.get(b"Resources") {
            Some(Object::Dict(dict)) => match id {
                Some(holder) if !state.outside.once("own below", holder, masked) => return,
                _ => Names::Here(dict.clone()),
            },
            Some(value) => match end_of(self.doc, value) {
                Some(holder) if state.outside.once("below", holder, masked) => Names::At(ResDict {
                    holder,
                    indirect: true,
                }),
                _ => return,
            },
            None => return,
        };
        state.outside.dicts.push((names, masked, true));
    }

    /// Reads the contents that may look up a name outside their own `/XObject`, each once and only
    /// if an entry is left that nothing called. The dictionaries with a new name are to be looked at
    /// again; `false`: there is none.
    fn outside(&mut self, state: &mut State) -> bool {
        if state.outside.next.is_empty() && state.outside.dicts.is_empty()
            || self.open(state).is_empty()
        {
            return false;
        }
        self.scan(state);
        let mut new: BTreeSet<Name> = BTreeSet::new();
        let mut all = false;
        for (id, own, masked) in std::mem::take(&mut state.outside.next) {
            let slot = usize::from(masked);
            if state.outside.all(slot) {
                continue;
            }
            self.decoding(id);
            if self.over() {
                return false;
            }
            let (work, limit) = (&mut self.out.work, self.limits.work);
            let mut found: BTreeSet<Name> = BTreeSet::new();
            let read = each_operator(self.doc, OpTarget::Stream(id), &mut |record| {
                *work = work.saturating_add(1);
                if record.name.as_slice() == b"Do"
                    && let Some(name) = record.operands.first().and_then(Object::as_name)
                {
                    found.insert(Name::new(name));
                }
                *work <= limit
            });
            if let Some(own) = &own {
                let inside: BTreeSet<Name>;
                (inside, found) = found
                    .into_iter()
                    .partition(|name| holds(self.doc, own, name));
                if !inside.is_empty()
                    && let Some(known) = state.outside.inside.get_mut(slot)
                {
                    let known = known.entry(At::clone(own)).or_default();
                    let before = known.len();
                    known.extend(inside);
                    if known.len() > before && state.nodes.contains_key(&**own) {
                        state.fresh.insert(At::clone(own));
                    }
                }
            }
            let names = state.outside.names.get_mut(slot);
            if let Some(names) = names {
                new.extend(found.iter().filter(|name| !names.contains(*name)).cloned());
                names.extend(found);
            }
            if read.is_err()
                && let Some(unread) = state.outside.unread.get_mut(slot)
            {
                all |= !*unread;
                *unread = true;
            }
            if self.over() {
                return false;
            }
        }
        let mut cost = 0u64;
        for (at, node) in &state.nodes {
            let few = new.len().min(node.entries.len());
            cost = cost.saturating_add(1 + few as u64);
            let named = match few == new.len() {
                true => new.iter().any(|name| node.entries.contains_key(name)),
                false => node.entries.keys().any(|name| new.contains(name)),
            };
            if all || named {
                state.fresh.insert(at.clone());
            }
        }
        self.spend(cost);
        !state.fresh.is_empty()
    }

    /// The decoded bytes of the stream `id`, which is read next.
    fn decoding(&mut self, id: ObjId) {
        let left = self.limits.work.saturating_sub(self.out.work);
        self.spend(decode_cost(self.doc, id, left));
    }

    fn glyphs(&mut self, font: &Dict, masked: bool) -> Vec<(Source, bool)> {
        let read = |procs: &Object| {
            let procs = procs.as_dict()?;
            let ends = procs
                .iter()
                .filter_map(|(_, glyph)| end_of(self.doc, glyph));
            let glyphs = ends.map(|glyph| (Source::Stream(glyph), masked)).collect();
            Some((procs.len() as u64, glyphs))
        };
        let procs = font.get(b"CharProcs");
        let (count, glyphs): (u64, Vec<_>) = procs
            .and_then(|procs| at_end(self.doc, procs, read))
            .unwrap_or_default();
        self.spend(count);
        glyphs
    }

    fn resources(
        &mut self,
        state: &mut State,
        dict: ResDict,
        sources: &[(Source, bool)],
        signature: usize,
    ) {
        let masked = sources.iter().all(|(_, masked)| *masked);
        let part = if dict.indirect { "resources" } else { "holder" };
        if state.outside.once(part, dict.holder, masked) {
            state.outside.dicts.push((Names::At(dict), masked, false));
        }
        // Many pages and streams share a dictionary: it is read once.
        if let Some(at) = state.read.get(&dict).cloned() {
            self.spend(1 + sources.len() as u64);
            if let Some(at) = at
                && let Some(node) = state.nodes.get_mut(&at)
            {
                node.add(sources, signature);
                state.fresh.insert(at);
            }
            return;
        }
        state.read.insert(dict, None);
        let Some(found) = resources_of(self.doc, dict) else {
            return;
        };
        let mut path = Vec::new();
        if !dict.indirect {
            path.push(Name::new(&b"Resources"[..]));
        }
        let at = self.names(state, dict.holder, &path, &found, sources, signature);
        state.read.insert(dict, at);
        // A painted Type 3 font written in the resource dictionary itself.
        let holder = match found.get(b"Font") {
            Some(Object::Dict(_)) => Some(dict.holder),
            Some(value) => end_of(self.doc, value),
            None => None,
        };
        let Some(holder) = holder else { return };
        let Some(masked) = self.out.direct_fonts.get(&holder).copied() else {
            return;
        };
        let fonts = match found.get(b"Font") {
            Some(Object::Dict(fonts)) => {
                path.push(Name::new(&b"Font"[..]));
                fonts.clone()
            }
            _ => {
                path.clear();
                dict_of(self.doc, holder).unwrap_or_default()
            }
        };
        self.spend(fonts.iter().count() as u64);
        for (name, font) in fonts.iter() {
            let Some(font) = font
                .as_dict()
                .filter(|font| font.get(b"Subtype").and_then(Object::as_name) == Some(b"Type3"))
            else {
                continue;
            };
            let glyphs = self.glyphs(font, masked);
            let mut path = path.clone();
            path.push(name.clone());
            path.push(Name::new(&b"Resources"[..]));
            match font.get(b"Resources") {
                Some(Object::Dict(own)) => {
                    self.names(state, holder, &path, own, &glyphs, signature);
                }
                Some(own) => {
                    if let Some(id) = end_of(self.doc, own)
                        && let Some(own) = dict_of(self.doc, id)
                    {
                        self.names(state, id, &[], &own, &glyphs, signature);
                    }
                }
                None => {}
            }
        }
    }

    /// The `/XObject` of the resource dictionary `found`, which lies at `path` of `holder`.
    fn names(
        &mut self,
        state: &mut State,
        holder: ObjId,
        path: &[Name],
        found: &Dict,
        sources: &[(Source, bool)],
        signature: usize,
    ) -> Option<At> {
        let at = xobjects_at(self.doc, Some(holder), path, found)?;
        let mut cost = 1 + sources.len() as u64;
        let node = match state.nodes.entry(at.clone()) {
            std::collections::btree_map::Entry::Occupied(node) => node.into_mut(),
            std::collections::btree_map::Entry::Vacant(node) => {
                let shared = match found.get(b"XObject") {
                    Some(Object::Dict(_)) => None,
                    _ => dict_of(self.doc, at.holder),
                };
                let dict = shared
                    .as_ref()
                    .or_else(|| found.get(b"XObject").and_then(Object::as_dict));
                let mut entries = BTreeMap::new();
                for (name, value) in dict.into_iter().flat_map(|dict| dict.iter()) {
                    cost += 1;
                    if let Some(id) = end_of(self.doc, value)
                        && let Some(form) = is_form(self.doc, id)
                    {
                        entries.insert(name.clone(), (id, form));
                    }
                }
                node.insert(Node {
                    entries,
                    ..Node::default()
                })
            }
        };
        let spaces = found.get(b"ColorSpace");
        spaces.and_then(|spaces| {
            at_end(self.doc, spaces, |spaces| {
                let spaces = spaces.as_dict()?;
                let [gray, rgb, cmyk] = &mut node.defaults;
                *gray |= spaces.get(b"DefaultGray").is_some();
                *rgb |= spaces.get(b"DefaultRGB").is_some();
                *cmyk |= spaces.get(b"DefaultCMYK").is_some();
                Some(())
            })
        });
        node.add(sources, signature);
        state.fresh.insert(at.clone());
        self.spend(cost);
        Some(at)
    }

    /// The entries of `at` that nothing called: a `Do` that names one converts it, or keeps it as
    /// written if it stands in a soft mask alone.
    fn look(&mut self, state: &mut State, at: &At) -> Result<(), Error> {
        let Some(node) = state.nodes.get_mut(at) else {
            return Ok(());
        };
        self.out.work = self.out.work.saturating_add(node.entries.len() as u64);
        let open: Vec<(Name, ObjId, bool)> = node
            .entries
            .iter()
            .filter(|(_, (id, _))| !state.called.contains(id))
            .map(|(name, (id, form))| (name.clone(), *id, *form))
            .collect();
        if open.is_empty() {
            return Ok(());
        }
        self.read(node);
        let node = &*node;
        let named = |name: &Name, masked: usize| {
            node.unread.get(masked) == Some(&true)
                || node
                    .done
                    .get(masked)
                    .is_some_and(|names| names.contains(name))
                || state.outside.names(at, name, masked)
        };
        let open: Vec<(ObjId, bool, bool)> = open
            .into_iter()
            .filter_map(
                |(name, id, form)| match (named(&name, 0), named(&name, 1)) {
                    (true, _) => Some((id, form, false)),
                    (false, true) => Some((id, form, true)),
                    _ => None,
                },
            )
            .collect();
        let (signatures, defaults) = (node.signatures.clone(), node.defaults);
        for (id, form, masked) in open {
            if !state.called.insert(id) {
                continue;
            }
            match (masked, form) {
                (true, true) => {
                    self.out.mask_streams.insert(id);
                    self.out.mask_objs.insert(id);
                    let own = stream_of(self.doc, id, |dict| xobjects_of(self.doc, Some(id), dict));
                    state.outside.content(id, own.map(Rc::new), true);
                }
                (true, false) => {
                    self.out.mask_images.insert(id);
                }
                (false, true) => self.walk(id, &signatures),
                (false, false) => self.image(id, &signatures, defaults)?,
            }
            if self.over() {
                break;
            }
        }
        Ok(())
    }

    /// The names after `Do` in the contents where the dictionary is in force, with the forms called
    /// from there that have no `/Resources`; each content once.
    fn read(&mut self, node: &mut Node) {
        while let Some((source, masked)) = node.sources.get(node.read).copied() {
            node.read += 1;
            // A page is read once more than the pass read it, a stream for each dictionary.
            if let Source::Stream(id) = source {
                self.decoding(id);
                if self.over() {
                    return;
                }
            }
            let mut nested: Vec<ObjId> = Vec::new();
            let mut names: BTreeSet<Name> = BTreeSet::new();
            let (work, limit) = (&mut self.out.work, self.limits.work);
            let (doc, entries) = (self.doc, &node.entries);
            let mut visit = |record: ifpdf_content::edit::OpRecord| {
                *work = work.saturating_add(1);
                if record.name.as_slice() == b"Do"
                    && let Some(name) = record.operands.first().and_then(Object::as_name)
                    && let Some((id, form)) = entries.get(&Name::new(name))
                    && names.insert(Name::new(name))
                    && *form
                    && dict_of(doc, *id).is_some_and(|dict| dict.get(b"Resources").is_none())
                {
                    nested.push(*id);
                }
                *work <= limit
            };
            let read = match source {
                Source::Stream(id) => each_operator(doc, OpTarget::Stream(id), &mut visit).is_ok(),
                Source::Page(number) => match doc.page(number) {
                    Some(Ok(page)) => each_operator(doc, OpTarget::Page(&page), &mut visit).is_ok(),
                    _ => true,
                },
            };
            let slot = usize::from(masked);
            if let Some(unread) = node.unread.get_mut(slot) {
                *unread |= !read;
            }
            if let Some(done) = node.done.get_mut(slot) {
                done.extend(names);
            }
            for id in nested {
                let source = (Source::Stream(id), masked);
                if node.known.insert(source) {
                    node.sources.push(source);
                }
            }
            if self.out.work > limit {
                return;
            }
        }
    }

    /// The entry `name` of `at` stays if another object refers to it: a form is walked, an image
    /// that masks an image stays as it is, any other is converted.
    fn held(
        &mut self,
        state: &mut State,
        at: &At,
        name: &Name,
        masks: &BTreeSet<ObjId>,
        reached: impl Fn(ObjId) -> bool,
    ) -> Result<(), Error> {
        let Some(node) = state.nodes.get(at) else {
            return Ok(());
        };
        let Some((id, form)) = node.entries.get(name).copied() else {
            return Ok(());
        };
        if !reached(id) || !state.called.insert(id) || self.over() {
            return Ok(());
        }
        let (signatures, defaults) = (node.signatures.clone(), node.defaults);
        if form {
            self.walk(id, &signatures);
        } else if !masks.contains(&id) {
            self.image(id, &signatures, defaults)?;
        }
        Ok(())
    }

    /// Today's walk of a form without a call.
    fn walk(&mut self, id: ObjId, signatures: &BTreeSet<usize>) {
        if signatures.len() > 1 {
            self.out.refuse(
                code::CONTEXT,
                "uncalled stream under different /Default*",
                place(id),
                Unit::Stream(id),
            );
            return;
        }
        let Some(signature) = signatures.first().copied() else {
            return;
        };
        let (defaults, page) = self
            .signatures
            .first
            .get(signature)
            .copied()
            .unwrap_or_default();
        self.report.uncalled.unused_forms += 1;
        self.out.extra.push((page, id));
        self.out.signature = signature;
        lexical::walk(
            self.doc,
            self.colors,
            self.out,
            id,
            Name::new(&b"RelativeColorimetric"[..]),
            lexical::Caller::default(),
            None,
            defaults,
            0,
            self.limits,
            self.seen,
        );
    }

    /// An image that the pass did not get, converted as a called one: with its own `/Intent`, else
    /// that of its `Do`, else RelativeColorimetric.
    fn image(
        &mut self,
        id: ObjId,
        signatures: &BTreeSet<usize>,
        defaults: [bool; 3],
    ) -> Result<(), Error> {
        if self.out.unconverted.object(id) {
            self.out.mask_images.insert(id);
            return Ok(());
        }
        let dict = dict_of(self.doc, id).unwrap_or_default();
        if dict
            .get(b"ImageMask")
            .is_some_and(|mask| is_true(self.doc, mask))
        {
            return Ok(());
        }
        let space = dict.get(b"ColorSpace");
        // The space is read again for each image that names it.
        let left = self.limits.work.saturating_sub(self.out.work);
        let weight = space.map_or(1, |space| weight(self.doc, space, left));
        self.spend(weight.saturating_add(16));
        if self.over() {
            return Ok(());
        }
        let mut used = [space.is_none(); 3];
        if let Some(space) = space {
            devices(self.doc, space, 0, &mut used);
        }
        if used
            .iter()
            .zip(defaults)
            .any(|(used, found)| *used && found)
        {
            self.out.refuse(
                code::NOT_READY,
                "unpainted image under /Default*",
                place(id),
                Unit::Object(id),
            );
            return Ok(());
        }
        let page = signatures
            .first()
            .and_then(|signature| self.signatures.first.get(*signature))
            .and_then(|(_, page)| self.doc.page(*page));
        let (Some(page), Ok(Some(value))) = (page, self.doc.value(id)) else {
            return Ok(());
        };
        match self.interpreter.image(&page?, &value) {
            Ok(image) => {
                let intent = self.out.do_intents.get(&id).cloned();
                let intent = intent.unwrap_or_else(|| Name::new(&b"RelativeColorimetric"[..]));
                let mut pass = Pass::new(self.colors, self.limits.work, self.limits.memory);
                pass.out = std::mem::take(self.out);
                pass.unpainted(&image, &intent, place(id));
                let (stopped, memory) = (pass.stopped, pass.memory_out);
                *self.out = std::mem::take(&mut pass.out);
                if stopped && memory {
                    return Err(Error::new(code::LIMIT, "memory limit exceeded"));
                }
            }
            // An image that cannot be read stays as it is only in a space that is not converted.
            Err(text) => {
                if space.is_none_or(|space| lexical::translatable(self.doc, self.colors, space, 0))
                {
                    self.out.refuse(
                        code::NOT_READY,
                        &format!("unpainted image: {text}"),
                        place(id),
                        Unit::Object(id),
                    );
                }
            }
        }
        Ok(())
    }

    /// The entries whose object nothing called.
    fn open(&mut self, state: &State) -> Left {
        let mut left = Left::new();
        for (at, node) in &state.nodes {
            self.spend(node.entries.len() as u64);
            let names: Vec<Name> = node
                .entries
                .iter()
                .filter(|(_, (id, _))| !state.called.contains(id))
                .map(|(name, _)| name.clone())
                .collect();
            if !names.is_empty() {
                left.insert(at.clone(), names);
            }
        }
        left
    }

    /// The objects that the trailer reaches without the entries `left`, and those among them that an
    /// image names as its `/SMask` or `/Mask`.
    fn reached(&mut self, left: &Left) -> (BTreeSet<ObjId>, BTreeSet<ObjId>) {
        let by = removals(left);
        let (mut reached, mut masks) = (BTreeSet::new(), BTreeSet::new());
        let mut next: Vec<ObjId> = Vec::new();
        for (_, value) in self.doc.store().trailer().iter() {
            self.out.work = self.out.work.saturating_add(references(value, &mut next));
        }
        while let Some(id) = next.pop() {
            if !reached.insert(id) {
                continue;
            }
            if self.over() {
                break;
            }
            let Ok(Some(parsed)) = self.doc.get(id) else {
                continue;
            };
            let dict = match &parsed.body {
                Body::Stream(stream) => &stream.dict,
                Body::Object(Object::Dict(dict)) => dict,
                Body::Object(object) => {
                    let visited = references(object, &mut next);
                    self.spend(visited);
                    continue;
                }
            };
            if dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image") {
                let of = |key: &[u8]| dict.get(key).and_then(|value| end_of(self.doc, value));
                masks.extend(of(b"SMask"));
                masks.extend(of(b"Mask"));
            }
            let mut visited = 0u64;
            match by.get(&id) {
                None => {
                    for (_, value) in dict.iter() {
                        visited = visited.saturating_add(references(value, &mut next));
                    }
                }
                Some(removal) => {
                    // Here and when the document is written.
                    self.spend(removal.entries(dict).saturating_mul(2));
                    if self.over() {
                        break;
                    }
                    let dict = removal.apply(dict, &mut 0);
                    for (_, value) in dict.iter() {
                        visited = visited.saturating_add(references(value, &mut next));
                    }
                }
            }
            self.spend(visited.saturating_add(1));
        }
        (reached, masks)
    }
}

/// The entries to remove from a dictionary and from the dictionaries written in it.
#[derive(Default)]
pub(crate) struct Removal {
    names: BTreeSet<Name>,
    inner: BTreeMap<Name, Removal>,
}

/// The removals of `left` by the object that holds them.
pub(crate) fn removals(left: &Left) -> BTreeMap<ObjId, Removal> {
    let mut by: BTreeMap<ObjId, Removal> = BTreeMap::new();
    for (at, names) in left {
        let mut removal = by.entry(at.holder).or_default();
        for key in &at.path {
            removal = removal.inner.entry(key.clone()).or_default();
        }
        removal.names.extend(names.iter().cloned());
    }
    by
}

impl Removal {
    /// The entries that [`Removal::apply`] passes in `dict`.
    fn entries(&self, dict: &Dict) -> u64 {
        self.inner
            .iter()
            .fold(dict.len() as u64, |sum, (key, inner)| {
                let child = dict.get(key.as_bytes()).and_then(Object::as_dict);
                sum.saturating_add(child.map_or(0, |child| inner.entries(child)))
            })
    }

    /// `dict` without the entries: one pass over each dictionary that loses some; `passed` counts
    /// the entries passed.
    pub(crate) fn apply(&self, dict: &Dict, passed: &mut u64) -> Dict {
        let mut pairs = Vec::with_capacity(dict.len());
        for (name, value) in dict.iter() {
            *passed = passed.saturating_add(1);
            if self.names.contains(name) {
                continue;
            }
            let value = match (self.inner.get(name), value) {
                (Some(inner), Object::Dict(child)) => Object::Dict(inner.apply(child, passed)),
                _ => value.clone(),
            };
            pairs.push((name.clone(), value));
        }
        // The keys are those of `dict`: none repeats.
        Dict::from_pairs(pairs).unwrap_or_else(|_| dict.clone())
    }
}

fn place(id: ObjId) -> String {
    format!("obj {} {}", id.num, id.r#gen)
}

/// The references in `object` go to `next`; the number of values visited, a string by its length
/// in units of 64 bytes.
fn references(object: &Object, next: &mut Vec<ObjId>) -> u64 {
    match object {
        Object::Ref(id) => {
            next.push(*id);
            1
        }
        Object::Array(items) => items.iter().fold(1u64, |visited, item| {
            visited.saturating_add(references(item, next))
        }),
        Object::Dict(dict) => dict.iter().fold(1u64, |visited, (_, value)| {
            visited.saturating_add(references(value, next))
        }),
        Object::Str(text) => 1 + text.len() as u64 / 64,
        _ => 1,
    }
}

/// The dictionary of an object: a dictionary or a stream dictionary.
fn dict_of(doc: &Document, id: ObjId) -> Option<Dict> {
    let parsed = doc.get(id).ok()??;
    match &parsed.body {
        Body::Object(Object::Dict(dict)) => Some(dict.clone()),
        Body::Stream(stream) => Some(stream.dict.clone()),
        Body::Object(_) => None,
    }
}

/// The resource dictionary that the object `id` names in its `/Resources`.
fn own_resources(doc: &Document, id: ObjId) -> Option<ResDict> {
    match dict_of(doc, id)?.get(b"Resources")? {
        Object::Dict(_) => Some(ResDict {
            holder: id,
            indirect: false,
        }),
        value => Some(ResDict {
            holder: end_of(doc, value)?,
            indirect: true,
        }),
    }
}

/// The resource dictionary `dict`.
fn resources_of(doc: &Document, dict: ResDict) -> Option<Dict> {
    let found = dict_of(doc, dict.holder)?;
    match dict.indirect {
        true => Some(found),
        false => found.get(b"Resources")?.as_dict().cloned(),
    }
}

/// What `read` finds in the dictionary of the stream `id`.
fn stream_of<T>(doc: &Document, id: ObjId, read: impl FnOnce(&Dict) -> Option<T>) -> Option<T> {
    match &doc.get(id).ok()??.body {
        Body::Stream(stream) => read(&stream.dict),
        Body::Object(_) => None,
    }
}

/// The place of the `/XObject` of the resource dictionary `found`, which lies at `path` of `holder`;
/// `None`: there is no `/XObject`, or it lies in an object without a number.
fn xobjects_at(doc: &Document, holder: Option<ObjId>, path: &[Name], found: &Dict) -> Option<At> {
    match found.get(b"XObject")? {
        Object::Dict(_) => {
            let mut path = path.to_vec();
            path.push(Name::new(&b"XObject"[..]));
            let holder = holder?;
            Some(At { holder, path })
        }
        value => Some(At {
            holder: end_of(doc, value)?,
            path: Vec::new(),
        }),
    }
}

/// The same of the `/Resources` of `owner`, a stream or a font, which is the object `id`.
fn xobjects_of(doc: &Document, id: Option<ObjId>, owner: &Dict) -> Option<At> {
    match owner.get(b"Resources")? {
        Object::Dict(found) => xobjects_at(doc, id, &[Name::new(&b"Resources"[..])], found),
        value => at_end(doc, value, |found| {
            xobjects_at(doc, end_of(doc, value), &[], found.as_dict()?)
        }),
    }
}

/// Whether the `/XObject` dictionary `at` has a form or an image of this name.
fn holds(doc: &Document, at: &At, name: &Name) -> bool {
    let find = || {
        let parsed = doc.get(at.holder).ok()??;
        let mut dict = match &parsed.body {
            Body::Stream(stream) => &stream.dict,
            Body::Object(object) => object.as_dict()?,
        };
        for key in &at.path {
            dict = dict.get(key.as_bytes())?.as_dict()?;
        }
        is_form(doc, end_of(doc, dict.get(name.as_bytes())?)?)
    };
    find().is_some()
}

fn is_name(doc: &Document, value: &Object, name: &[u8]) -> bool {
    at_end(doc, value, |value| Some(value.as_name() == Some(name))) == Some(true)
}

fn is_true(doc: &Document, value: &Object) -> bool {
    at_end(doc, value, |value| Some(*value == Object::Bool(true))) == Some(true)
}

/// Whether an XObject is a form or an image; `None`: another object.
fn is_form(doc: &Document, id: ObjId) -> Option<bool> {
    stream_of(doc, id, |dict| {
        at_end(doc, dict.get(b"Subtype")?, |kind| match kind.as_name() {
            Some(b"Form") => Some(true),
            Some(b"Image") => Some(false),
            _ => None,
        })
    })
}

/// The nesting of a colour space that is followed.
const NESTING: usize = 8;

/// The values and the data, in units of 64 bytes, that reading a colour space or a group goes
/// through: each
/// object once, [`NESTING`] references deep. Past `left` the walk stops: the sum is over it then.
pub(crate) fn weight(doc: &Document, space: &Object, left: u64) -> u64 {
    let mut next = Vec::new();
    let mut weight = references(space, &mut next);
    let mut seen = BTreeSet::new();
    for _ in 0..NESTING {
        for id in std::mem::take(&mut next) {
            if weight > left {
                return weight;
            }
            if !seen.insert(id) {
                continue;
            }
            let Ok(Some(parsed)) = doc.get(id) else {
                continue;
            };
            weight = weight.saturating_add(match &parsed.body {
                Body::Stream(stream) => 1 + stream.data.len() as u64 / 64,
                Body::Object(object) => references(object, &mut next),
            });
        }
    }
    weight
}

/// The Device spaces that `value` is or is built on: gray, RGB, CMYK.
fn devices(doc: &Document, value: &Object, depth: usize, used: &mut [bool; 3]) {
    if depth > NESTING {
        *used = [true; 3];
        return;
    }
    let [gray, rgb, cmyk] = used;
    match last(doc, value) {
        Some(Object::Name(name)) => match name.as_bytes() {
            b"DeviceGray" | b"G" => *gray = true,
            b"DeviceRGB" | b"RGB" => *rgb = true,
            b"DeviceCMYK" | b"CMYK" => *cmyk = true,
            _ => {}
        },
        Some(Object::Array(items)) => {
            let base = match items.first().and_then(Object::as_name) {
                Some(b"Indexed" | b"I") => items.get(1),
                Some(b"Separation" | b"DeviceN") => items.get(2),
                Some(b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK") => items.first(),
                _ => None,
            };
            if let Some(base) = base {
                devices(doc, base, depth + 1, used);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ifpdf_model::{Bytes, Limits as OpenLimits};

    pub(crate) fn document(objects: &[String]) -> Document {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for (at, body) in objects.iter().enumerate() {
            table.push_str(&format!("{:010} 00000 n \n", out.len()));
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", at + 1).as_bytes());
        }
        let start = out.len();
        out.extend_from_slice(table.as_bytes());
        let size = objects.len() + 1;
        out.extend_from_slice(
            format!("trailer<</Size {size}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n").as_bytes(),
        );
        Document::open(Bytes::from(out), &OpenLimits::default()).expect("open")
    }

    /// Arrays that name one shared array many times at every level: twice the names, no more than
    /// twice the work. The walk stops at the work that is left.
    #[test]
    fn shared_arrays_of_a_space_are_weighed_once() {
        let space = |names: usize| {
            let mut objects = vec!["<</Type/Catalog/Pages 2 0 R>>".to_string()];
            objects.push("<</Type/Pages/Kids[9 0 R]/Count 1>>".to_string());
            for level in 0..5 {
                objects.push(format!("[{}]", format!("{} 0 R ", level + 4).repeat(names)));
            }
            objects.push("[/DeviceCMYK]".to_string());
            objects.push("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]>>".to_string());
            document(&objects)
        };
        let root = Object::Ref(ObjId { num: 3, r#gen: 0 });
        let of = |names: usize, left: u64| weight(&space(names), &root, left);
        let (one, two) = (of(10, u64::MAX), of(20, u64::MAX));
        assert!(one > 50 && two <= 2 * one, "{one} and {two}");
        assert!(of(20, 30) < 60, "{}", of(20, 30));
    }

    /// Many fonts, forms and image masks whose key leads to one large array: it is not copied for
    /// each of them.
    #[test]
    fn a_shared_type_is_not_copied() {
        const COUNT: usize = 100;
        let builtin = ifpdf_color::Profiles::builtin();
        let profile = |bytes: &[u8]| std::sync::Arc::<[u8]>::from(bytes);
        let gray = profile(ifpdf_color::transform_api::gray(&builtin));
        let rgb = profile(ifpdf_color::transform_api::rgb(&builtin));
        let cmyk = profile(ifpdf_color::transform_api::output(&builtin));
        let mut target = crate::ColorTarget::new(rgb.clone(), crate::Sources::new(gray, rgb, cmyk));
        target.model = crate::Model::Rgb;
        let plan = crate::Plan {
            colors: Some(target),
            ..crate::Plan::default()
        };
        let taken = |category: &str, object: &str, calls: bool, size: usize| {
            let mut names = [String::new(), "/I 5 0 R".to_string()];
            let mut content = String::new();
            let mut objects = vec![
                "<</Type/Catalog/Pages 2 0 R/OCProperties<</OCGs[7 0 R]/D<</OFF[7 0 R]>>>>>>"
                    .to_string(),
                "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
            ];
            let of = names
                .get_mut(usize::from(category == "XObject"))
                .expect("category");
            for i in 0..COUNT {
                of.push_str(&format!("/N{i} {} 0 R", 8 + i));
                if calls {
                    content.push_str(&format!("/N{i} Do "));
                }
            }
            let [fonts, xobjects] = &names;
            objects.push(format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Contents 4 0 R\
                 /Resources<</Font<<{fonts}>>/XObject<<{xobjects}>>>>>>"
            ));
            let stream = |dict: &str, data: &str| {
                let size = data.len();
                format!("<<{dict}/Length {size}>>\nstream\n{data}\nendstream")
            };
            objects.push(stream("", &content));
            let image = "/Subtype/Image/Width 1/Height 1/BitsPerComponent 8/ColorSpace/DeviceGray";
            objects.push(stream(image, "0"));
            objects.push(format!("[{}]", "0 ".repeat(size)));
            objects.push("<</Type/OCG/Name(layer)>>".to_string());
            objects.extend((0..COUNT).map(|_| match category {
                "Font" => format!("<<{object}>>"),
                _ => stream(object, "0"),
            }));
            let mut doc = document(&objects);
            crate::rows::tests::heap::taken(|| {
                crate::run(&mut doc, &plan, &Limits::default()).expect("run");
            })
        };
        let mask = "/Subtype/Image/Width 1/Height 1/ImageMask 6 0 R/OC 7 0 R/BitsPerComponent 8\
                    /ColorSpace/DeviceGray";
        let size = 5_000;
        for (category, object, calls) in [
            ("Font", "/Type/Font/Subtype 6 0 R", false),
            ("XObject", "/Subtype 6 0 R", false),
            ("XObject", mask, true),
        ] {
            let [small, large] = [1, size].map(|size| taken(category, object, calls, size));
            let copies = large.saturating_sub(small) / (size * size_of::<Object>());
            assert!(copies < COUNT / 4, "{object}: {copies} copies");
        }
    }

    /// Names removed from one dictionary, and from many dictionaries in one: twice the entries, no
    /// more than twice the entries passed; the charge is what is passed.
    #[test]
    fn entries_are_removed_in_one_pass() {
        let name = |text: String| Name::new(text.as_bytes());
        let dict = |keys: usize, value: &dyn Fn(usize) -> Object| {
            let pairs = (0..keys).map(|i| (name(format!("K{i}")), value(i)));
            Dict::from_pairs(pairs.collect()).expect("dictionary")
        };
        let holder = ObjId { num: 1, r#gen: 0 };
        let wide = |size: usize| {
            let left: Vec<Name> = (0..size)
                .step_by(2)
                .map(|i| name(format!("K{i}")))
                .collect();
            let at = At {
                holder,
                path: vec![name("X".to_string())],
            };
            let own = Object::Dict(dict(size, &|_| Object::Null));
            let outer = Dict::from_pairs(vec![(name("X".to_string()), own)]).expect("dictionary");
            (outer, Left::from([(at, left)]))
        };
        let deep = |size: usize| {
            let left = (0..size).map(|i| {
                let path = vec![name(format!("K{i}"))];
                (At { holder, path }, vec![name("K1".to_string())])
            });
            let inner = |_| Object::Dict(dict(2, &|_| Object::Null));
            (dict(size, &inner), left.collect::<Left>())
        };
        let passed = |(dict, left): (Dict, Left)| {
            let removal = &removals(&left)[&holder];
            let mut passed = 0;
            let kept = removal.apply(&dict, &mut passed);
            assert_eq!(removal.entries(&dict), passed);
            for (at, names) in &left {
                let inner = kept.get(at.path[0].as_bytes()).and_then(Object::as_dict);
                let inner = inner.expect("dictionary");
                assert_eq!(inner.len() + names.len(), {
                    let before = dict.get(at.path[0].as_bytes()).and_then(Object::as_dict);
                    before.expect("dictionary").len()
                });
                assert!(
                    names
                        .iter()
                        .all(|name| !inner.contains_key(name.as_bytes()))
                );
            }
            passed
        };
        for (what, one, two) in [
            ("one dictionary", passed(wide(200)), passed(wide(400))),
            ("many dictionaries", passed(deep(200)), passed(deep(400))),
        ] {
            assert!(two <= 2 * one, "{what}: {one} and {two}");
        }
    }
}
