//! The forms and images that no content paints: every form and image XObject that a walked resource
//! dictionary names is converted, or left out of the output, or refused with its name. The walked
//! dictionaries are those of the pages, of every stream the pass entered (forms, tiling patterns,
//! Type 3 fonts, groups of soft masks) and of every stream the lexical walk reads.
//!
//! An entry whose object the pass did not get and no walk read is a candidate. If a `Do` of a
//! stream where its dictionary is in force names it (a content that stopped before it), it is converted as a called one, or stays as written if only the group
//! of a soft mask names it. The same holds for a `Do` that does not find the name in the `/XObject`
//! of its own stream or Type 3 font: such a name is looked up in the resources of the page and of
//! the callers (ISO 32000-2, 7.8.3). Read for it are the walked streams, and the glyphs, tiling
//! patterns and groups of soft masks that a walked dictionary names, shown or not, with what these
//! name in turn, and what a viewer can paint besides the pages: the current appearances of
//! annotations of no width or height, button icons, the overlays of redactions and named appearances.
//! Such a content can also share its `/XObject` with a walked dictionary: a name that it finds there
//! counts too. In a document with template pages, which no pass reads, every name counts. The rest is
//! painted by nothing (8.10.1): the entry is removed, unless another object of the document refers
//! to the form or the image.
//!
//! What no page shows and stays in the output is converted in full, or stays as written and is named
//! in a warning; it refuses no file ([`Calls::unshown`]). A root of the walks, or an image beside
//! them, that cannot be converted in full is held: the round is made again without it
//! ([`Naming::held`]).
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_content::Interpreter;
use ifpdf_content::edit::{OpTarget, each_operator};
use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, Page, Step, Value};

use crate::pass::{
    Collected, Colors, Drawn, EntryDict, Held, KeepList, KeepMap, KeepSet, Lent, Originals, Pass,
    Places, ResDict, ShadingAt, Unit, ValueAt, at_end, decode_cost, dict_at, end_of, held_space,
    last, lent, lent_at, named, rect_key, space_objects,
};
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

impl Held for Source {}

/// The appearance streams of one entry of an annotation's `/AP`: one, or those of its states.
pub(crate) struct View {
    /// In order, each once.
    pub ids: Arc<[ObjId]>,
    /// The number of the dictionary of states in [`States`].
    list: Option<usize>,
    /// The annotation; one without an object of its own by what holds it and its rectangle, as the
    /// interpreter tells of it.
    pub annotation: (ObjId, Option<[u64; 4]>),
    /// `as`, `down`, `roll`; `unp`: of an annotation that does not print.
    pub kind: &'static str,
    /// The appearance among them that the pass paints, unless its `/BBox` has no width or height.
    pub current: Option<ObjId>,
}

/// The dictionaries of appearance states by where they stand, each read once: annotations can
/// share them.
#[derive(Default)]
pub(crate) struct States(BTreeMap<ValueAt, (usize, Arc<[ObjId]>)>);

impl Held for Arc<[ObjId]> {
    fn held(&self) -> usize {
        size_of_val::<[ObjId]>(self)
    }
}

/// The streams of a view that no earlier view of the same dictionary went through.
pub(crate) struct Fresh {
    ids: Arc<[ObjId]>,
    /// The current appearance, which the pass paints: not one of them.
    but: Option<ObjId>,
}

impl Fresh {
    fn of(view: &View) -> Fresh {
        Fresh {
            ids: view.ids.clone(),
            but: view.current,
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = ObjId> + '_ {
        let ids = self.ids.iter().copied();
        ids.filter(|id| Some(*id) != self.but)
    }
}

/// The dictionaries of states gone through under a `K`, each with the one stream left out then.
pub(crate) struct Passed<K>(BTreeMap<(usize, K), Option<ObjId>>);

impl<K> Default for Passed<K> {
    fn default() -> Self {
        Passed(BTreeMap::new())
    }
}

impl<K: Ord + Held> Passed<K> {
    /// What `view` adds under `key`: all its streams but the current one; of a dictionary already
    /// gone through, the one left out then, if this view has another current one.
    pub(crate) fn fresh(&mut self, view: &View, key: K, stored: &mut usize) -> Fresh {
        let Some(list) = view.list else {
            return Fresh::of(view);
        };
        let mut first = false;
        let left = self.0.keep_at((list, key), stored, || {
            first = true;
            view.current
        });
        if first {
            return Fresh::of(view);
        }
        let ids = match left.filter(|id| Some(*id) != view.current) {
            Some(id) => {
                *left = None;
                Arc::from([id])
            }
            None => Arc::from([]),
        };
        Fresh { ids, but: None }
    }
}

/// A signature, and the stream left out when a dictionary of states was gone through under it.
type Under = (usize, Option<ObjId>);

/// The signatures of the pages that lead to each stream without calls: one, or many.
#[derive(Default)]
pub(crate) struct Signed {
    /// `None`: many.
    of: BTreeMap<ObjId, Option<usize>>,
    /// The first two signatures under which each dictionary of states was gone through: after two
    /// its streams have many, but those left out.
    lists: BTreeMap<usize, [Option<Under>; 2]>,
}

impl Signed {
    pub(crate) fn many(&self, id: ObjId) -> bool {
        self.of.get(&id).is_some_and(Option::is_none)
    }

    fn sign(&mut self, id: ObjId, signature: usize, stored: &mut usize) {
        let known = self.of.keep_at(id, stored, || Some(signature));
        if *known != Some(signature) {
            *known = None;
        }
    }

    pub(crate) fn view(&mut self, view: &View, signature: usize, stored: &mut usize) {
        let mut left: [Option<ObjId>; 2] = [None; 2];
        let all = match view.list {
            None => true,
            Some(list) => {
                let known = self.lists.keep_at(list, stored, || [None; 2]);
                let under =
                    |slot: &&mut Option<Under>| slot.is_none_or(|(known, _)| known == signature);
                match known.iter_mut().find(under) {
                    Some(Some((_, out))) => {
                        left[0] = *out;
                        if *out != view.current {
                            *out = None;
                        }
                        false
                    }
                    Some(slot) => {
                        *slot = Some((signature, view.current));
                        true
                    }
                    None => {
                        left = known.map(|slot| slot?.1);
                        false
                    }
                }
            }
        };
        let more: &[ObjId] = if all { &view.ids } else { &[] };
        for id in more.iter().copied().chain(left.into_iter().flatten()) {
            if Some(id) != view.current {
                self.sign(id, signature, stored);
            }
        }
    }
}

impl Held for [Option<Under>; 2] {}

/// The names of the steps are those of the file.
impl Held for Vec<Step> {
    fn held(&self) -> usize {
        self.capacity() * size_of::<Step>()
    }
}

/// The value at the end of the references of `value`, not copied.
fn value_end(doc: &Document, value: Value) -> Option<Value> {
    match value.object() {
        Some(object @ Object::Ref(_)) => doc.value(end_of(doc, object)?).ok()?,
        _ => Some(value),
    }
}

/// The appearance streams of the page's annotations: the roots of the walks of streams without
/// calls, the conversion's and the black paint's. `each` sees the dictionary of every annotation.
/// An error of the list is an error here: a skip would leave the `/D`, `/R` and other-state `/N`
/// streams of the annotations beside it unwalked, in silence (the page run leaves out an entry
/// without `/Subtype`).
pub(crate) fn views(
    doc: &Document,
    page: &Page<'_>,
    states: &mut States,
    (work, stored): (&mut u64, &mut usize),
    each: &mut dyn FnMut(&Dict),
) -> Result<Vec<View>, Error> {
    let mut views = Vec::new();
    for annotation in &page.annotations()?.value {
        each(annotation.dict());
        let selected = match annotation.appearance() {
            ifpdf_model::Appearance::Stream(value) => value.id(),
            _ => None,
        };
        let printed = annotation.printed();
        let rect = annotation.rect.map(rect_key);
        let direct = (annotation.value.holder(), rect);
        let place = annotation.id.map_or(direct, |id| (id, None));
        let Some(ap) = (annotation.value.key(b"AP"))
            .and_then(|ap| value_end(doc, ap))
            .filter(|ap| ap.object().is_some())
        else {
            continue;
        };
        for (key, kind) in [(&b"N"[..], "as"), (&b"D"[..], "down"), (&b"R"[..], "roll")] {
            let Some((list, ids)) = states.of(doc, &ap, key, work, stored) else {
                continue;
            };
            let current = selected.filter(|id| printed && kind == "as" && ids.contains(id));
            views.push(View {
                ids,
                list,
                annotation: place,
                kind: if printed { kind } else { "unp" },
                current,
            });
        }
    }
    Ok(views)
}

/// Whether the interpreter left out the current appearance of a `view` of a page for a fault. One whose `/BBox`
/// has no width or height paints nothing (ISO 32000-2, 8.10.1), and no record tells of it.
pub(crate) fn left_out(doc: &Document, out: &Collected, view: &View) -> bool {
    let (id, rect) = view.annotation;
    let mut records = out
        .lost_annotations
        .range((id, None)..)
        .take_while(|(at, _)| *at == id);
    let told = match rect {
        Some(_) => [None, rect]
            .iter()
            .any(|rect| out.lost_annotations.contains(&(id, *rect))),
        None => records.next().is_some(),
    };
    let area = || {
        let sides = stream_of(doc, view.current?, |dict| last(doc, dict.get(b"BBox")?))?;
        let Object::Array(sides) = sides else {
            return None;
        };
        let side = |index: usize| crate::entries::number(&last(doc, sides.get(index)?)?);
        Some(side(0)? != side(2)? && side(1)? != side(3)?)
    };
    told && area() != Some(false)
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

impl States {
    /// The streams of the entry `key` of `ap`: a stream, or a dictionary of states with its number.
    fn of(
        &mut self,
        doc: &Document,
        ap: &Value,
        key: &[u8],
        work: &mut u64,
        stored: &mut usize,
    ) -> Option<(Option<usize>, Arc<[ObjId]>)> {
        let entry = ap.key(key)?;
        if let Some(id) = entry.object().and_then(Object::as_ref_id)
            && doc
                .get(id)
                .ok()
                .flatten()
                .is_some_and(|p| matches!(p.body, Body::Stream(_)))
        {
            return Some((None, Arc::from([id])));
        }
        let states = value_end(doc, entry)?;
        let Some(Object::Dict(dict)) = states.object() else {
            return None;
        };
        let next = self.0.len();
        let at = (states.holder(), states.path().to_vec());
        let (list, ids) = self.0.keep_at(at, stored, || {
            *work = work.saturating_add(dict.len() as u64);
            let mut ids: Vec<ObjId> = dict.iter().filter_map(|(_, v)| v.as_ref_id()).collect();
            ids.sort();
            ids.dedup();
            (next, ids.into())
        });
        Some((Some(*list), ids.clone()))
    }
}

/// An `/XObject` dictionary with what the walk knows of it.
#[derive(Default)]
struct Node {
    /// The forms and images it names; `true`: a form.
    entries: BTreeMap<Name, (ObjId, bool)>,
    /// The contents where it is in force; `true`: in a soft mask or a kept unit.
    sources: Vec<(Source, bool)>,
    /// Whether one of them is outside both.
    paged: bool,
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
    fn add(&mut self, sources: &[(Source, bool)], signature: usize, stored: &mut usize) {
        self.signatures.keep(signature, stored);
        for source in sources {
            self.paged |= !source.1;
            if self.known.keep(*source, stored) {
                self.sources.keep_last(*source, stored);
            }
        }
    }
}

/// The pages by the signature of their `/Default*`: whether there is any, and the first page of each.
#[derive(Default)]
pub(crate) struct Signatures {
    /// The signatures by the number of each of the three values.
    known: BTreeMap<[Option<usize>; 3], usize>,
    pub first: Vec<(bool, usize)>,
    /// The values by where they stand: each is read once.
    places: BTreeMap<ValueAt, usize>,
    /// Those of different content.
    values: Vec<Value>,
    /// Their numbers by a hash of the content: an equal hash is not an equal value yet.
    hashes: BTreeMap<u64, Vec<usize>>,
    /// What was read and compared, in units of 64 bytes of text.
    pub work: u64,
}

/// A hash of a text that is not stored, and its length.
struct TextHash(DefaultHasher, u64);

impl std::fmt::Write for TextHash {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.write(text.as_bytes());
        self.1 += text.len() as u64;
        Ok(())
    }
}

impl Signatures {
    /// The number of the signature of `page`, whose default colour spaces are `values` (ISO 32000-2,
    /// 8.6.5.6). Equal content under two objects is one signature.
    pub(crate) fn of(&mut self, values: [Option<Value>; 3], page: usize) -> usize {
        let key = values.map(|value| value.map(|value| self.value(value)));
        let next = self.first.len();
        let index = *self.known.entry(key).or_insert(next);
        if index == next {
            self.first.push((key.iter().any(Option::is_some), page));
        }
        index
    }

    fn value(&mut self, value: Value) -> usize {
        self.work += 1;
        let at = (value.holder(), value.path().to_vec());
        if let Some(number) = self.places.get(&at) {
            return *number;
        }
        let mut text = TextHash(DefaultHasher::new(), 0);
        // The writer never fails.
        let _ = write!(text, "{:?}", value.object());
        let size = text.1 / 64;
        self.work += size;
        let alike = self.hashes.entry(text.0.finish()).or_default();
        self.work += size * alike.len() as u64;
        let same = |number: &&usize| {
            let known = self.values.get(**number);
            known.is_some_and(|known| known.object() == value.object())
        };
        let number = alike.iter().find(same).copied().unwrap_or_else(|| {
            alike.push(self.values.len());
            self.values.push(value);
            self.values.len() - 1
        });
        self.places.insert(at, number);
        number
    }
}

pub(crate) struct Calls<'a, 'c, 'd> {
    pub doc: &'d Document,
    pub interpreter: &'a Interpreter<'d>,
    pub colors: &'a mut Colors<'c>,
    pub out: &'a mut Collected,
    pub report: &'a mut Report,
    pub limits: &'a Limits,
    /// The forms that a page calls and the interpreter did not enter, already walked.
    pub walked: Vec<ObjId>,
    pub seen: &'a mut lexical::Seen,
    pub signatures: &'a Signatures,
    /// The streams of annotations that a viewer can paint and neither the pass nor a walk reads:
    /// the current appearances whose `/BBox` has no width or height, [`icons`] and the appearances of
    /// `/Names /AP`. What they paint from a dictionary of the page does not go out of the output;
    /// [`Calls::unshown`] tries them.
    pub unentered: BTreeSet<ObjId>,
    /// The signatures of the pages whose annotations have a stream of `unentered`.
    pub shown_on: BTreeMap<ObjId, BTreeSet<usize>>,
    /// The resource dictionaries that the region walks, by signature: what they name and nothing
    /// paints is tried ([`Calls::unshown`]).
    pub dicts: BTreeSet<(ResDict, usize)>,
    /// The template pages.
    pub templates: BTreeSet<ObjId>,
    pub naming: Naming<'a>,
    /// The bound of [`Collected::work`] for the streams that no page shows, and whether what they
    /// reach was not read to the end within it.
    pub share: (u64, bool),
    /// The names of the Type 3 fonts met there, one copy of each.
    pub fonts: BTreeMap<ResDict, Rc<FontNames>>,
    pub once: Once,
}

/// What [`Calls::unshown`] does not read again for the same names and page.
#[derive(Default)]
pub(crate) struct Once {
    /// The categories and the lists of glyphs that many dictionaries can share, and how each was
    /// read: [`Once::adds`].
    lists: BTreeMap<(&'static str, ObjId), Reading>,
    /// The resource dictionaries of the template pages.
    templates: BTreeSet<ResDict>,
}

/// What a list is read for: the names of the font that has it, the signature of the page.
type ReadFor = (Option<ResDict>, usize);

/// How a list was read.
struct Reading {
    first: ReadFor,
    /// For another font or page too: no stream of it is alone then ([`Calls::attempt`]), and a third
    /// one changes nothing.
    other: bool,
    /// Its font is painted and lost.
    lost: bool,
}

impl Held for Reading {}

impl Once {
    /// Whether another reading of `list` can change what its streams become: past the share only
    /// such a one is made, three for a list at most.
    fn adds(
        &mut self,
        list: (&'static str, ObjId),
        by: ReadFor,
        lost: bool,
        stored: &mut usize,
    ) -> bool {
        let mut new = false;
        let known = self.lists.keep_at(list, stored, || {
            new = true;
            Reading {
                first: by,
                other: false,
                lost,
            }
        });
        let other = by != known.first;
        let adds = new || lost && !known.lost || other && !known.other;
        known.other |= other;
        known.lost |= lost;
        adds
    }
}

/// The names in force in the glyphs of a Type 3 font (9.6.4): one copy for all of them.
pub(crate) struct FontNames {
    pub dict: Option<ResDict>,
    pub names: Dict,
    /// The values in `names`: the work of a walk that reads them.
    pub size: u64,
}

/// The rounds of the streams that no page shows: `all` of them are named and none is tried, since
/// the round before ended in a refusal; `tried`: this round spent work on them.
#[derive(Clone, Copy)]
pub(crate) struct Naming<'a> {
    pub all: bool,
    pub tried: &'a Cell<bool>,
    /// The work of the rounds with `all`: it takes from the share of the next ones, and refuses
    /// nothing.
    pub used: &'a Cell<u64>,
    /// The roots of the walks and the images beside them that this round neither reads nor converts:
    /// they stay as written, with what they find, and are named.
    pub held: &'a BTreeSet<ObjId>,
}

/// A stream that no page shows.
struct Shy {
    id: ObjId,
    /// A page paints it, and the interpreter lost it: it is converted or refused.
    lost: bool,
    states: Vec<(Name, lexical::Caller)>,
    signatures: BTreeSet<usize>,
    /// Of a glyph: the names of its fonts by their place; `None`: a font has none.
    fonts: BTreeMap<Option<ResDict>, Rc<FontNames>>,
}

/// The streams to try, and those of them that a page paints.
#[derive(Default)]
struct Waiting {
    streams: BTreeMap<ObjId, Shy>,
    painted: BTreeSet<ObjId>,
}

impl Waiting {
    fn stream(&mut self, id: ObjId) -> &mut Shy {
        self.streams.entry(id).or_insert_with(|| Shy::new(id))
    }

    fn lost(&mut self, id: ObjId) {
        self.stream(id).lost = true;
        self.painted.insert(id);
    }

    /// The next ones, by number: as long as there are painted ones, only these. What they paint is
    /// known then before one that no page shows is tried.
    fn take(&mut self) -> Vec<Shy> {
        let painted = std::mem::take(&mut self.painted);
        if painted.is_empty() {
            return std::mem::take(&mut self.streams).into_values().collect();
        }
        let painted = painted.iter();
        painted.filter_map(|id| self.streams.remove(id)).collect()
    }
}

/// The names of a content, by category.
type Wanted = BTreeSet<(&'static [u8], Vec<u8>)>;
/// Streams whose originals stay, a glyph with the names of its font.
type Kept = Vec<(ObjId, Option<Rc<FontNames>>)>;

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
    /// The resource dictionaries that [`Calls::resources`] gave to `dicts`, as in `known`.
    given: BTreeSet<(ResDict, bool)>,
}

/// The `/XObject` where a content looks first; `None`: there is none, or it has no place of its own.
type Own = Option<Rc<At>>;
/// The signatures of the pages that reach an object, and whether a `/Default*` is in force there.
type Reach = BTreeMap<ObjId, (BTreeSet<usize>, bool)>;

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

    /// The same for a resource dictionary.
    fn dict_once(&mut self, dict: ResDict, masked: bool) -> bool {
        !self.given.contains(&(dict, false)) && self.given.insert((dict, masked))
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
        let mut state = State::default();
        self.settle(pages, &mut state)?;
        // A walk names the stream where it passed the limit.
        if self.over() {
            return self.past_limit();
        }
        self.drawn_images()?;
        if self.over() {
            return Ok(());
        }
        self.unshown(pages, &state)
    }

    /// The end of a round past a limit.
    fn past_limit(&self) -> Result<(), Error> {
        match self.out.refusals.contains_key(code::LIMIT) {
            true => Ok(()),
            false if self.out.stored > self.limits.memory => {
                Err(Error::new(code::LIMIT, "memory limit exceeded"))
            }
            false => Err(Error::new(code::LIMIT, "work limit exceeded")),
        }
    }

    /// The images that only the roots of the walks draw, each with the state at its `Do`.
    ///
    fn drawn_images(&mut self) -> Result<(), Error> {
        for (id, (drawn, signature)) in std::mem::take(&mut self.out.drawn_images) {
            self.spend(1);
            if self.over() {
                break;
            }
            let masked = self.out.mask_images.contains(&id);
            // One held or converted for the page needs nothing here.
            if self.naming.held.contains(&id)
                || self.out.images.contains_key(&id)
                || self.out.seen_images.contains(&id) && !masked
            {
                continue;
            }
            if masked {
                let before = self.out.refused;
                let (kind, unit) = (lexical::KEPT_BELOW, Unit::Object(id));
                self.out.refuse(code::NOT_READY, kind, place(id), unit);
                self.out.root(id, before, true);
                continue;
            }
            self.out.do_ways.insert(id, drawn);
            // Under a `/Default*` the walk refuses the stream.
            self.unnamed(id, &BTreeSet::from([signature]), [false; 3], true)?;
        }
        Ok(())
    }

    fn settle(&mut self, pages: &[usize], state: &mut State) -> Result<(), Error> {
        state.called.extend(self.out.entered.iter().copied());
        state.called.extend(self.walked.drain(..));
        state
            .called
            .extend(self.out.hidden.iter().map(|(id, ..)| *id));
        state.called.extend(self.out.seen_images.iter().copied());
        for (index, signature) in pages.iter().enumerate() {
            let Some(page) = self.doc.page(index + 1) else {
                continue;
            };
            if let Some(dict) = self.colors.places.of(page?.resources()) {
                let source = [(Source::Page(index + 1), false)];
                self.resources(state, dict, &source, *signature);
            }
        }
        for (id, font, masked, signature) in std::mem::take(&mut self.out.scopes) {
            if self.over() {
                return Ok(());
            }
            if !font && !masked {
                let read = self.out.read_on.entry(id).or_default();
                read.keep(signature, &mut self.out.stored);
                self.out.ran.insert(id);
            }
            if font {
                self.font(state, id, masked, signature);
            } else {
                // The group of a soft mask is called, though no `Do` names it.
                state.called.insert(id);
                self.stream(state, id, masked, signature);
            }
        }
        self.drain(state);
        self.named(state);
        let hidden: Vec<ObjId> = self.out.hidden.iter().map(|(id, ..)| *id).collect();
        for id in self
            .unentered
            .iter()
            .copied()
            .chain(hidden)
            .collect::<Vec<_>>()
        {
            self.spend(1);
            // Read as a pattern is: whether it has a `/Subtype` or not.
            self.entry(state, PATTERN, &Object::Ref(id), false);
        }
        // What only a held root draws stays in the output, in its source colours.
        for id in self.naming.held {
            self.spend(1);
            state.called.insert(*id);
            if is_form(self.doc, *id) != Some(false) {
                self.entry(state, PATTERN, &Object::Ref(*id), true);
            }
        }
        loop {
            while let Some(at) = state.fresh.pop_first() {
                self.look(state, &at)?;
                self.drain(state);
                if self.over() {
                    return Ok(());
                }
            }
            if !self.outside(state) {
                break;
            }
        }
        let left = self.open(state);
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
                self.held(state, at, name, &masks, |id| reached.contains(&id))?;
            }
        }
        self.drain(state);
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
                self.held(state, &at, &name, &masks, |id| {
                    reached.contains(&id) || !ids.contains(&id)
                })?;
            }
            self.drain(state);
        }
        self.out.left = self.open(state);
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
        if let Some(tree) = templates
            && at_end(doc, &tree, |tree| tree.as_dict().map(|_| ())).is_some()
        {
            state.outside.unread[0] = true;
            self.templates = self.leaves(tree);
        }
        if let Some(tree) = of(b"AP") {
            let leaves = self.leaves(tree);
            self.unentered.extend(leaves);
        }
    }

    /// The objects at the leaves of a name tree (7.9.6).
    fn leaves(&mut self, tree: Object) -> BTreeSet<ObjId> {
        let doc = self.doc;
        let mut leaves = BTreeSet::new();
        let mut next: Vec<Object> = vec![tree];
        let mut known: BTreeSet<ObjId> = BTreeSet::new();
        while let Some(node) = next.pop() {
            self.spend(1);
            if self.over() {
                return leaves;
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
                    _ => leaves.extend(items.iter().filter_map(|value| end_of(doc, value))),
                }
            }
        }
        leaves
    }

    fn spend(&mut self, units: u64) {
        self.out.work = self.out.work.saturating_add(units);
    }

    /// The look-ups and the new paths of [`Places`] count in the set at work.
    fn count_places(&mut self) {
        self.spend(self.colors.places.take_work());
        self.out.stored += self.colors.places.take_stored();
    }

    /// Past the limit of work or of memory: the run ends with `pdf.limit` ([`crate::run`]).
    fn over(&self) -> bool {
        self.out.work > self.limits.work || self.out.stored > self.limits.memory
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
        let Some(font) = lent_at(self.doc, id) else {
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
                Names::At(dict) => resources_of(self.doc, &self.colors.places, dict),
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
                let Some(entries) = lent(self.doc, value) else {
                    continue;
                };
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
                Some(holder) if state.outside.once("below", holder, masked) => {
                    Names::At(ResDict::object(holder))
                }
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
        if state.outside.next.is_empty() && state.outside.dicts.is_empty() || !self.uncalled(state)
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
                    && let Some(name) = named(b"Do", &record.operands)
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
        if !masked {
            (self.dicts).keep((dict, signature), &mut self.out.stored);
        }
        if state.outside.dict_once(dict, masked) {
            state.outside.dicts.push((Names::At(dict), masked, false));
        }
        // Many pages and streams share a dictionary: it is read once.
        if let Some(at) = state.read.get(&dict).cloned() {
            self.spend(1 + sources.len() as u64);
            if let Some(at) = at
                && let Some(node) = state.nodes.get_mut(&at)
            {
                node.add(sources, signature, &mut self.out.stored);
                state.fresh.insert(at);
            }
            return;
        }
        state.read.insert(dict, None);
        let Some(found) = resources_of(self.doc, &self.colors.places, dict) else {
            return;
        };
        // An array holds no resource dictionary that a walk of calls reads.
        let keys = self
            .colors
            .places
            .path(dict)
            .into_iter()
            .map(|step| match step {
                Step::Key(key) => Some(key.name().clone()),
                Step::Index(_) => None,
            });
        let Some(mut path) = keys.collect::<Option<Vec<Name>>>() else {
            return;
        };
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
                Lent::Here(fonts)
            }
            _ => {
                path.clear();
                lent_at(self.doc, holder).unwrap_or_default()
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
                        && let Some(own) = lent_at(self.doc, id)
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
                    _ => lent_at(self.doc, at.holder),
                };
                let dict = shared
                    .as_deref()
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
        node.add(sources, signature, &mut self.out.stored);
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
            .filter_map(|(name, id, form)| {
                // A dictionary in force in masks alone is not that of a content outside them: what a
                // page calls and nothing painted waits for the one of the page and its `/Default*`.
                let other = !node.paged && self.out.unread(id);
                match (named(&name, 0) && !other, named(&name, 1)) {
                    (true, _) => Some((id, form, false)),
                    (false, true) => Some((id, form, true)),
                    _ => None,
                }
            })
            .collect();
        let (signatures, defaults) = (node.signatures.clone(), node.defaults);
        for (id, form, masked) in open {
            // Nothing painted what a page calls: the claim of a mask that is read first leaves it
            // open for the dictionary of the page.
            let waits = masked && self.out.unread(id);
            if state.called.contains(&id) || !waits && !state.called.insert(id) {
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
                (false, false) => self.unnamed(id, &signatures, defaults, false)?,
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
                    && let Some(name) = named(b"Do", &record.operands)
                    && let Some((id, form)) = entries.get(&Name::new(name))
                    && names.insert(Name::new(name))
                    && *form
                    && dict_at(doc, *id, |dict| Some(dict.get(b"Resources").is_none()))
                        == Some(true)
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
                if node.known.keep(source, &mut self.out.stored) {
                    node.sources.keep_last(source, &mut self.out.stored);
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
            self.unnamed(id, &signatures, defaults, false)?;
        }
        Ok(())
    }

    /// An image beside the walks: a refusal holds it in the next round. `one_way`: that of
    /// [`Calls::image`].
    fn unnamed(
        &mut self,
        id: ObjId,
        signatures: &BTreeSet<usize>,
        defaults: [bool; 3],
        one_way: bool,
    ) -> Result<(), Error> {
        let before = self.out.refused;
        self.image(id, signatures, defaults, one_way, self.limits.work)?;
        self.out.root(id, before, false);
        Ok(())
    }

    /// Today's walk of a form without a call.
    fn walk(&mut self, id: ObjId, signatures: &BTreeSet<usize>) {
        walk(
            self.doc,
            self.colors,
            self.out,
            self.report,
            self.limits,
            self.seen,
            self.signatures,
            id,
            signatures,
        );
    }

    /// An image that the pass did not get, converted as a called one: with its own `/Intent`, else
    /// that of its `Do`, else RelativeColorimetric. `one_way`: a tint function that the run has in
    /// another way refuses it here. `limit`: that of the run or of a try.
    fn image(
        &mut self,
        id: ObjId,
        signatures: &BTreeSet<usize>,
        defaults: [bool; 3],
        one_way: bool,
        limit: u64,
    ) -> Result<(), Error> {
        if self.out.unconverted.object(id) {
            self.out.mask_images.insert(id);
            return Ok(());
        }
        let dict = lent_at(self.doc, id).unwrap_or_default();
        if dict
            .get(b"ImageMask")
            .is_some_and(|mask| is_true(self.doc, mask))
        {
            return Ok(());
        }
        // A null space is an absent one (ISO 32000-2 7.3.7).
        let space = (dict.get(b"ColorSpace")).filter(|space| {
            at_end(self.doc, space, |space| Some(*space != Object::Null)) == Some(true)
        });
        // The space is read again for each image that names it.
        let left = limit.saturating_sub(self.out.work);
        let weight = space.map_or(1, |space| weight(self.doc, space, left));
        self.spend(weight.saturating_add(16));
        if self.out.work > limit {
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
        // One whose page is not known is not passed over: it is refused as one that cannot be read.
        let read = match (page.transpose()?, self.doc.value(id)) {
            (Some(page), Ok(Some(value))) => self.interpreter.image(&page, &value),
            (None, _) => Err("its page is not known".to_string()),
            (_, Ok(None)) => Err("no object".to_string()),
            (_, Err(error)) => Err(error.to_string()),
        };
        match read {
            Ok(image) => {
                let drawn = self.out.do_ways.get(&id).cloned();
                let drawn =
                    drawn.unwrap_or_else(|| (Name::new(&b"RelativeColorimetric"[..]), None));
                let own = dict.get(b"Intent").and_then(Object::as_name).map(Name::new);
                let way = self.colors.way(own.as_ref().unwrap_or(&drawn.0), drawn.1);
                let mut fits = |space: &_| self.out.tint_fits(space, way, limit);
                if one_way && !image.space.as_deref().is_none_or(&mut fits) {
                    if self.out.work > limit {
                        return Ok(());
                    }
                    let unit = Unit::Object(id);
                    self.out
                        .refuse(code::NOT_READY, lexical::OTHER_WAY, place(id), unit);
                    return Ok(());
                }
                let mut pass = Pass::over(self.colors, self.out, limit, self.limits.memory);
                pass.unpainted(&image, &drawn, place(id));
                let (stopped, memory) = (pass.stopped, pass.memory_out);
                *self.out = pass.collected();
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

    /// Whether an entry is left whose object nothing called. One that a page calls and a mask alone
    /// has claimed is such: a content not read yet may call it for the page.
    fn uncalled(&mut self, state: &State) -> bool {
        state.nodes.values().any(|node| {
            self.spend(node.entries.len() as u64);
            let mut entries = node.entries.values();
            entries.any(|(id, _)| !state.called.contains(id))
        })
    }

    /// The entries whose object nothing called. One that a page calls and a mask alone has claimed is
    /// none: its name stays.
    fn open(&mut self, state: &State) -> Left {
        let mut left = Left::new();
        for (at, node) in &state.nodes {
            self.spend(node.entries.len() as u64);
            let names: Vec<Name> = node
                .entries
                .iter()
                .filter(|(_, (id, _))| {
                    let kept =
                        self.out.mask_images.contains(id) || self.out.mask_streams.contains(id);
                    !(state.called.contains(id) || kept && self.out.unread(*id))
                })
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

impl<'c, 'd> Calls<'_, 'c, 'd>
where
    'd: 'c,
{
    /// What no page shows and the output keeps: called forms and current appearances whose `/BBox`
    /// has no width or height, the streams of [`Calls::unentered`], the tiling patterns and glyphs
    /// that a walked dictionary names, the images of `/Alternates`. Each is tried: a walk into a
    /// [`Collected`] of its own, thrown away. What a try converts in full is walked again into that
    /// of the run; the rest stays as written and is named, with the objects it finds under its names
    /// ([`crate::pass::Originals`]). So are template pages and unpainted shading patterns.
    fn unshown(&mut self, pages: &[usize], state: &State) -> Result<(), Error> {
        let doc = self.doc;
        // Tries and second walks together: half of the work that is left.
        let start = self.out.work;
        let half = self.limits.work.saturating_sub(start) / 2;
        let end = start + half.saturating_sub(self.naming.used.get());
        self.share = (end, false);
        let mut got = lexical::Got::default();
        got.region.extend(&self.out.region_streams);
        got.region.extend(self.out.images.keys());
        got.region
            .extend(self.out.seen_images.difference(&self.out.mask_images));
        for (at, names) in &self.out.left {
            let entries = state.nodes.get(at).map(|node| &node.entries);
            let found = names.iter().filter_map(|name| Some(entries?.get(name)?.0));
            got.region.extend(found);
        }
        let masks = [
            &self.out.mask_streams,
            &self.out.mask_objs,
            &self.out.mask_images,
        ];
        for id in masks.into_iter().flatten() {
            if !got.region.contains(id) {
                got.masks.insert(*id);
            }
        }
        // Who draws a form of the page with a wrapper for the colour of another stream, or with a
        // name of other resources, would see that colour or miss the name.
        for (key, use_) in &self.out.dn {
            let whole = crate::run::in_place(self.out, key, use_);
            let place = self.out.places.get(key).filter(|_| whole);
            let own = place.map(|place| (key.stream(), key.stream(), place.dicts.as_slice()));
            let wraps = use_.wraps.iter().filter(|_| !whole);
            let wraps = wraps.map(|(before, _, dict)| {
                (
                    before.0.stream.id(),
                    key.stream(),
                    std::slice::from_ref(dict),
                )
            });
            for (stream, setting, dicts) in own.into_iter().chain(wraps) {
                let holder = lexical::res_holder(doc, stream);
                if stream != setting || dicts.iter().any(|dict| *dict != holder) {
                    got.devicen.insert(stream);
                }
            }
        }
        let mut kept = Kept::new();
        for id in self.naming.held {
            self.name(*id);
            if !got.region.contains(id) {
                got.masks.insert(*id);
            }
            match is_form(doc, *id) {
                Some(false) => self.original(b"XObject", &Object::Ref(*id), None, &mut kept),
                _ => kept.push((*id, None)),
            }
        }
        self.keep_all(kept);
        let mut bytes = 0usize;
        let relative = Name::new(&b"RelativeColorimetric"[..]);
        let mut waiting = Waiting::default();
        for (id, intent, page, caller) in std::mem::take(&mut self.out.hidden) {
            let shy = waiting.stream(id);
            let state = (Name::new(intent), caller);
            if !shy.states.contains(&state) {
                shy.states.keep_last(state, &mut self.out.stored);
                self.report.uncalled.hidden += 1;
            }
            let signature = page.checked_sub(1).and_then(|page| pages.get(page));
            if let Some(signature) = signature {
                shy.signatures.keep(*signature, &mut self.out.stored);
            }
        }
        for id in std::mem::take(&mut self.unentered) {
            if waiting.streams.contains_key(&id) {
                continue;
            }
            let shy = waiting.stream(id);
            shy.states.push((
                relative.clone(),
                lexical::Caller::initial(self.colors.target.model),
            ));
            match self.shown_on.get(&id) {
                Some(signatures) => shy.signatures.extend(signatures),
                None => shy.signatures.extend(pages.first()),
            }
            if self.out.lost.contains(&(id, Vec::new())) {
                waiting.lost(id);
            }
        }
        let mut read: BTreeSet<(ResDict, usize)> = BTreeSet::new();
        let mut shadings: BTreeSet<ObjId> = BTreeSet::new();
        loop {
            for shy in waiting.take() {
                self.attempt(shy, &mut got, &mut bytes)?;
            }
            while let Some((id, signature)) = self.out.lost_cells.pop_first() {
                // The run has it: what it paints is painted too.
                if got.region.contains(&id) {
                    self.out.signature = signature;
                    self.out.paint(id, self.limits.work);
                    continue;
                }
                // One tried before a painted stream was found to paint with it is walked for that.
                let shy = waiting.stream(id);
                let model = self.colors.target.model;
                shy.states = vec![(relative.clone(), lexical::Caller::initial(model))];
                shy.signatures.insert(signature);
                waiting.lost(id);
            }
            let dicts = std::mem::take(&mut self.dicts);
            for (dict, signature) in dicts {
                // Past the share each dictionary is read once more at most.
                let known = read.range((dict, 0)..=(dict, usize::MAX)).next().is_some();
                if !(known && self.spent()) && read.keep((dict, signature), &mut self.out.stored) {
                    self.gather(dict, signature, &mut waiting, &mut shadings);
                }
            }
            if waiting.streams.is_empty() {
                break;
            }
        }
        // Held, or refused beside the walks as one that no page shows.
        for id in std::mem::take(&mut self.out.painted_images) {
            if self.naming.held.contains(&id) || self.out.refused_roots.contains(&id) {
                self.out.refuse_lost(id, Unit::Object);
            }
        }
        for id in shadings {
            // A cell tried since then may paint it.
            let shading = dict_at(doc, id, |dict| end_of(doc, dict.get(b"Shading")?));
            let painted = |at: &ShadingAt| self.out.shadings.contains_key(at);
            if painted(&ShadingAt::Pattern(id))
                || shading.is_some_and(|shading| painted(&ShadingAt::Object(shading)))
            {
                continue;
            }
            if self.lost(&(id, Vec::new())) {
                continue;
            }
            self.name(id);
            let mut kept = Kept::new();
            self.original(b"Pattern", &Object::Ref(id), None, &mut kept);
        }
        self.alternates(state, &mut got, &mut bytes)?;
        let templates = std::mem::take(&mut self.templates);
        let mut shown: BTreeSet<ObjId> = BTreeSet::new();
        if !templates.is_empty() {
            let pages = (1..=doc.page_count()).filter_map(|number| doc.page(number)?.ok());
            shown.extend(pages.filter_map(|page| page.id()));
        }
        for id in templates {
            if !shown.contains(&id) && dict_at(doc, id, |_| Some(())).is_some() {
                self.name(id);
                self.template(id);
            }
        }
        // Part of the originals would mix two states of the file: all are edited in place then.
        if self.share.1 {
            self.out.originals = Originals::default();
            self.out.gave_up = true;
        }
        // The round that counts passes with the work it had before.
        if self.naming.all {
            // The share ends within the limit: only what a page paints goes past it, and then not
            // all of that was read.
            if self.over() {
                return self.past_limit();
            }
            let used = self.naming.used.get();
            self.naming.used.set(used + (self.out.work - start));
            self.out.work = start;
        } else if self.out.work > start {
            self.naming.tried.set(true);
        }
        // A walk of an appearance goes on past a name that its resources do not hold.
        self.out.named.extend(self.out.missing.iter().copied());
        Ok(())
    }

    /// [`Calls::spend`] within the share: what is past it is not read, and refuses nothing.
    fn charge(&mut self, units: u64) {
        let work = self.out.work;
        self.out.work = work.max(work.saturating_add(units).min(self.share.0));
    }

    fn spent(&self) -> bool {
        self.out.work >= self.share.0
    }

    /// [`Calls::decoding`] within the share.
    fn reading(&mut self, id: ObjId) {
        let left = self.share.0.saturating_sub(self.out.work);
        self.charge(decode_cost(self.doc, id, left));
    }

    /// Whether a page paints what is written at `at`, which the interpreter lost and no walk
    /// converts: it is refused.
    fn lost(&mut self, at: &ValueAt) -> bool {
        let lost = self.out.lost.contains(at);
        if lost {
            self.out.refuse_lost(at.0, Unit::Object);
        }
        lost
    }

    fn name(&mut self, id: ObjId) {
        self.out.named.insert(id);
    }

    /// The patterns and Type 3 fonts of the resource dictionary `dict`.
    fn gather(
        &mut self,
        dict: ResDict,
        signature: usize,
        waiting: &mut Waiting,
        shadings: &mut BTreeSet<ObjId>,
    ) {
        let (doc, places) = (self.doc, &self.colors.places.clone());
        let Some(found) = resources_of(doc, places, dict) else {
            return;
        };
        let relative = Name::new(&b"RelativeColorimetric"[..]);
        let mut add = |id: ObjId, lost: bool, font: Option<(Option<ResDict>, Rc<FontNames>)>| {
            let shy = waiting.stream(id);
            if shy.states.is_empty() {
                shy.states.push((
                    relative.clone(),
                    lexical::Caller::initial(self.colors.target.model),
                ));
            }
            shy.signatures.insert(signature);
            shy.fonts.extend(font);
            if lost {
                waiting.lost(id);
            }
        };
        let spent = self.out.work >= self.share.0;
        let mut of = |key: &'static str| {
            let value = found.get(key.as_bytes())?;
            let id = end_of(doc, value);
            // What a page lost stands in it whoever names it; the signature is that of the page.
            let (by, held) = ((None, signature), &mut self.out.stored);
            let known = id.is_some_and(|id| !self.once.adds((key, id), by, false, held));
            if known && spent {
                return None;
            }
            lent(doc, value)
        };
        let (patterns, states, named) = (of("Pattern"), of("ExtGState"), of("Font"));
        let mut cost = 1u64;
        // Many names can lead to one large object: it is read once.
        let mut seen: BTreeSet<ObjId> = BTreeSet::new();
        for (name, value) in patterns.iter().flat_map(|held| held.iter()) {
            cost += 1;
            let id = end_of(doc, value);
            if id.is_some_and(|id| !seen.insert(id)) {
                continue;
            }
            // An uncoloured cell sets no colour (8.7.3.3).
            let tiling = id.and_then(|id| {
                stream_of(doc, id, |dict| {
                    let paint = dict.get(b"PaintType").and_then(|kind| last(doc, kind));
                    Some(paint.as_ref().and_then(Object::as_int) != Some(2))
                })
            });
            match (id, tiling) {
                (Some(id), Some(true)) => {
                    add(id, self.out.lost.contains(&(id, Vec::new())), None);
                }
                (_, Some(_)) => {}
                (id, None) => {
                    let shading = at_end(doc, value, |value| {
                        value.as_dict()?.get(b"Shading").cloned()
                    });
                    let Some(shading) = shading else { continue };
                    let at = match id {
                        Some(id) => Some(ShadingAt::Pattern(id)),
                        None => entry_at(&found, dict, b"Pattern", name),
                    };
                    let painted = |at: &ShadingAt| {
                        self.out.shadings.contains_key(at) || self.out.mask_shadings.contains(at)
                    };
                    let known = at.as_ref().is_some_and(painted)
                        || end_of(doc, &shading).is_some_and(|id| painted(&ShadingAt::Object(id)));
                    if !known
                        && held_space(doc, &shading, |space| {
                            lexical::translatable(doc, self.colors, space, 0)
                        }) == Some(true)
                    {
                        match (id, sub_dict(&found, dict, b"Pattern")) {
                            (Some(id), _) => {
                                shadings.insert(id);
                            }
                            // Written directly: its holder is named. The holder is converted, and
                            // with it the objects that both refer to: no originals.
                            (None, EntryDict::Sub(holder)) => {
                                if !self
                                    .lost(&written_in(doc, places, &found, dict, b"Pattern", name))
                                {
                                    self.name(holder);
                                }
                            }
                            (None, EntryDict::Res(at)) => {
                                if !self
                                    .lost(&written_in(doc, places, &found, dict, b"Pattern", name))
                                {
                                    self.name(at.holder);
                                }
                            }
                        }
                    }
                }
            }
        }
        // `/Font` of a graphics state names its font by a reference (Table 57).
        let mut fonts: BTreeSet<ObjId> = BTreeSet::new();
        for (_, value) in states.iter().flat_map(|held| held.iter()) {
            cost += 1;
            let pair = at_end(doc, value, |state| font_of(doc, state));
            fonts.extend(pair.as_ref().and_then(Object::as_ref_id));
        }
        let fonts = fonts.into_iter().map(|id| (None, Object::Ref(id)));
        let named = named.unwrap_or_default();
        let named = named
            .iter()
            .map(|(name, value)| (Some(name.clone()), value.clone()));
        let mut seen: BTreeSet<ObjId> = BTreeSet::new();
        for (name, value) in named.chain(fonts) {
            cost += 1;
            let id = end_of(doc, &value);
            if id.is_some_and(|id| !seen.insert(id)) {
                continue;
            }
            // Not copied: the list of glyphs can be written in it.
            let Some(font) = lent(doc, &value) else {
                continue;
            };
            let kind = font.get(b"Subtype");
            if !kind.is_some_and(|kind| is_name(doc, kind, b"Type3")) {
                continue;
            }
            let procs = font.get(b"CharProcs").and_then(|procs| end_of(doc, procs));
            let at = match (id, &name) {
                (Some(id), _) => Some((id, Vec::new())),
                (None, Some(name)) => Some(written_in(doc, places, &found, dict, b"Font", name)),
                (None, None) => None,
            };
            let lost = at.as_ref().is_some_and(|at| self.out.lost.contains(at));
            let names = self.font_names(at, &font);
            // A list with no object of its own goes by its font.
            let list = (procs.map(|id| ("CharProcs", id))).or(id.map(|id| ("Type3", id)));
            let (by, held) = ((names.0, signature), &mut self.out.stored);
            if list.is_some_and(|list| !self.once.adds(list, by, lost, held) && spent) {
                continue;
            }
            for (glyph, _) in self.shy_glyphs(&font) {
                crate::rows::steps(1);
                if let Source::Stream(id) = glyph {
                    add(id, lost, Some(names.clone()));
                }
            }
        }
        crate::rows::steps(cost as usize);
        self.charge(cost);
    }

    /// One stream: tried, then converted or named.
    fn attempt(
        &mut self,
        shy: Shy,
        got: &mut lexical::Got,
        bytes: &mut usize,
    ) -> Result<(), Error> {
        let id = shy.id;
        if got.region.contains(&id) {
            if shy.lost {
                for signature in self.out.read_on.get(&id).cloned().unwrap_or_default() {
                    self.out.signature = signature;
                    self.out.paint(id, self.limits.work);
                }
            }
            return Ok(());
        }
        if got.masks.contains(&id) && !shy.lost
            || self.out.unconverted.stream(id)
            || !shy.fonts.is_empty() && self.uncoloured(id)
        {
            return Ok(());
        }
        let alone = shy.signatures.len() == 1 && shy.fonts.len() <= 1;
        let walk = |calls: &mut Self, limit: u64| calls.walk_shy(&shy, limit);
        // What a page paints is converted, or refuses the run as a painted object does.
        if shy.lost && (!alone || got.masks.contains(&id)) {
            self.out.refuse_lost(id, Unit::Stream);
            return Ok(());
        }
        if alone && (shy.lost || self.trial(got, bytes, &walk)?) {
            let (refused, missing) = (self.out.refused, self.out.missing.len());
            let before = self.out.walked.len();
            self.out.walk_shown = shy.lost;
            let merged = self.merge(got, &walk);
            self.out.walk_shown = false;
            merged?;
            if shy.lost {
                if self.out.missing.len() != missing {
                    self.out.refuse_lost(id, Unit::Stream);
                }
                self.out.page_refused |= self.out.refused != refused;
            }
            for (id, signature) in self.out.walked.iter().skip(before) {
                let own = match (*id == shy.id, shy.font()) {
                    (true, Some(font)) => font.dict,
                    _ => lexical::res_holder(self.doc, *id),
                };
                if let Some(dict) = own {
                    (self.dicts).keep((dict, *signature), &mut self.out.stored);
                }
            }
            return Ok(());
        }
        self.name(id);
        if shy.fonts.is_empty() {
            self.keep_all(vec![(id, None)]);
        }
        for font in shy.fonts.into_values() {
            // The same glyph with the names of each font.
            self.keep_all(vec![(id, Some(font))]);
        }
        Ok(())
    }

    /// The glyphs of `font`, whose list counts in the share.
    fn shy_glyphs(&mut self, font: &Dict) -> Vec<(Source, bool)> {
        let before = self.out.work;
        let glyphs = self.glyphs(font, false);
        let count = self.out.work.saturating_sub(before);
        self.out.work = before;
        self.charge(count);
        glyphs
    }

    /// The names of the Type 3 font `font`, which stands at `at`, and their place. They are copied
    /// once, and the copy counts in the share.
    fn font_names(&mut self, at: Option<ValueAt>, font: &Dict) -> (Option<ResDict>, Rc<FontNames>) {
        let doc = self.doc;
        let value = font.get(b"Resources");
        let dict = value.and_then(|value| match (end_of(doc, value), at) {
            (Some(id), _) => Some(ResDict::object(id)),
            (None, Some((holder, mut path))) => {
                path.push(Step::Key(Name::new(&b"Resources"[..]).into()));
                Some(self.colors.places.at(holder, &path))
            }
            (None, None) => None,
        });
        if let Some(names) = dict.and_then(|dict| self.fonts.get(&dict)) {
            return (dict, names.clone());
        }
        let names = value.and_then(|value| at_end(doc, value, |value| value.as_dict().cloned()));
        let names = names.unwrap_or_default();
        let size = names.iter().fold(0u64, |size, (_, value)| {
            size.saturating_add(references(value, &mut Vec::new()))
        });
        self.charge(size);
        let names = Rc::new(FontNames { dict, names, size });
        if let Some(dict) = dict {
            self.fonts.insert(dict, names.clone());
        }
        (dict, names)
    }

    /// A glyph whose first operator is `d1` sets no colour (9.6.4).
    fn uncoloured(&mut self, id: ObjId) -> bool {
        self.reading(id);
        if self.spent() {
            return false;
        }
        let mut first = None;
        let read = each_operator(self.doc, OpTarget::Stream(id), &mut |record| {
            first = Some(record.name.as_slice() == b"d1");
            false
        });
        read.is_ok() && first == Some(true)
    }

    /// Whether `walk` over a [`Collected`] of its own converts all it reads.
    fn trial(
        &mut self,
        got: &mut lexical::Got,
        bytes: &mut usize,
        walk: &dyn Fn(&mut Self, u64) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let end = self.share.0;
        if self.naming.all || self.spent() {
            return Ok(false);
        }
        // Work was spent on it, were it on the look-ups alone: these can go past the share.
        self.naming.tried.set(true);
        self.count_places();
        if self.spent() {
            return Ok(false);
        }
        let known = self.colors.places.bytes();
        // Its second walk takes as much.
        let limit = self.out.work + (end - self.out.work) / 2;
        let mut own = Collected::default();
        own.work = self.out.work;
        own.stored = self.out.stored;
        own.unconverted = std::mem::take(&mut self.out.unconverted);
        own.strict = Some(strict(got));
        let real = std::mem::replace(self.out, own);
        // The profiles that a try reads are told by its second walk.
        let damaged = self.colors.swap_damaged(Default::default());
        let walked = walk(self, limit);
        self.count_places();
        let mut own = std::mem::replace(self.out, real);
        // The run writes a shading and a tint function once. The comparisons are work of the try,
        // whether it holds or not.
        let mut whole = walked.is_ok() && converted(&own, limit);
        if whole {
            self.out.work = own.work;
            whole = self.out.fits(&own, limit);
            own.work = self.out.work;
        }
        if whole {
            let mut new: Vec<ObjId> = own.images.keys().copied().collect();
            new.retain(|id| !self.colors.converted.contains_key(id));
            let limits = Limits {
                work: limit,
                ..self.limits.clone()
            };
            let decided = crate::run::decide_try(self.doc, self.colors, &mut own, &limits);
            let held = |id: &ObjId| match self.colors.converted.get(id) {
                Some((_, _, Ok(image))) => image.bytes(),
                _ => 0,
            };
            *bytes = new.iter().map(held).fold(*bytes, usize::saturating_add);
            // No soft mask shares a dictionary that gets the name of a DeviceN space.
            let named = crate::run::devicen_fits(&own, &self.out.mask_dicts);
            whole =
                decided.is_ok() && named && converted(&own, limit) && *bytes <= self.limits.memory;
            if !whole {
                for id in new {
                    *bytes = bytes.saturating_sub(match self.colors.converted.remove(&id) {
                        Some((_, _, Ok(image))) => image.bytes(),
                        _ => 0,
                    });
                }
            }
        }
        self.colors.swap_damaged(damaged);
        self.out.tried = true;
        self.out.unconverted = own.unconverted;
        *got = own.strict.unwrap_or_default().got;
        // What a try did past its own limit counts too, to the end of the share; and the paths that
        // it met stay in the table.
        self.out.work = own.work.min(end);
        self.out.stored += self.colors.places.bytes() - known;
        self.colors.places.take_stored();
        Ok(whole)
    }

    /// The walk that a try passed, into the [`Collected`] of the run.
    fn merge(
        &mut self,
        got: &mut lexical::Got,
        walk: &dyn Fn(&mut Self, u64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let walked = self.out.walked.len();
        self.out.strict = Some(strict(got));
        let read = walk(self, self.limits.work);
        let strict = self.out.strict.take().unwrap_or_default();
        *got = strict.got;
        read?;
        // Only what this walk read is new.
        let region = &mut got.region;
        region.extend(self.out.walked.iter().skip(walked).map(|(id, _)| *id));
        region.extend(strict.images.known.keys());
        Ok(())
    }

    /// The walk of `shy` with the forms and images that it draws, then those that the `/XObject` of
    /// a walked stream names and none draws, in the initial state.
    fn walk_shy(&mut self, shy: &Shy, work: u64) -> Result<(), Error> {
        let doc = self.doc;
        let limits = Limits {
            work,
            ..self.limits.clone()
        };
        let signature = shy.signatures.first().copied().unwrap_or_default();
        let first = self.signatures.first.get(signature).copied();
        let page = first.is_some_and(|(defaults, _)| defaults);
        self.out.signature = signature;
        if let Some(strict) = &mut self.out.strict {
            strict.font = shy.font().cloned();
        }
        // Each walk of a glyph reads the names of its font again.
        let names = shy.font().map_or(0, |font| font.size);
        let mut seen = lexical::Seen::default();
        let from = self.out.walked.len();
        let mut walk = |calls: &mut Self, id, (intent, caller): (Name, lexical::Caller), depth| {
            lexical::walk(
                doc,
                calls.colors,
                calls.out,
                id,
                intent,
                caller,
                None,
                page,
                depth,
                &limits,
                &mut seen,
            );
        };
        for state in &shy.states {
            self.out.work = self.out.work.saturating_add(names);
            walk(self, shy.id, state.clone(), 0);
        }
        let relative = Name::new(&b"RelativeColorimetric"[..]);
        let mut defaults = page;
        let mut index = from;
        // The streams of `walked` from `from`, as a set, and how many of the list are in it.
        let (mut known, mut noted) = (BTreeSet::new(), from);
        while let Some((id, _)) = self.out.walked.get(index).copied() {
            index += 1;
            let read;
            let own = match (id == shy.id, shy.font()) {
                (true, Some(font)) => &font.names,
                _ => {
                    read = lexical::stream_resources(doc, id);
                    let Some(own) = &read else { continue };
                    own
                }
            };
            let of = |key: &[u8]| lent(doc, own.get(key)?);
            defaults |= of(b"ColorSpace").is_some_and(|spaces| {
                [&b"DefaultGray"[..], b"DefaultRGB", b"DefaultCMYK"]
                    .iter()
                    .any(|name| spaces.get(name).is_some())
            });
            let Some(objects) = of(b"XObject") else {
                continue;
            };
            self.out.work = self.out.work.saturating_add(objects.len() as u64);
            for (_, value) in objects.iter() {
                let Some((id, form)) =
                    end_of(doc, value).and_then(|id| Some((id, is_form(doc, id)?)))
                else {
                    continue;
                };
                let Some(strict) = &mut self.out.strict else {
                    continue;
                };
                if strict.got.region.contains(&id) || strict.got.masks.contains(&id) {
                    continue;
                }
                if !form {
                    if !strict.images.known.contains_key(&id) {
                        let drawn = (relative.clone(), None);
                        strict.images.push(id, drawn, &mut self.out.stored);
                    }
                    continue;
                }
                known.extend(self.out.walked.iter().skip(noted).map(|(form, _)| *form));
                noted = self.out.walked.len();
                if !known.contains(&id) {
                    let state = (
                        relative.clone(),
                        lexical::Caller::initial(self.colors.target.model),
                    );
                    walk(self, id, state, 1);
                }
            }
            if self.out.work > work {
                return Ok(());
            }
        }
        let strict = self.out.strict.as_mut();
        let images = strict.map(|strict| std::mem::take(&mut strict.images.list));
        for (id, drawn) in images.unwrap_or_default() {
            if self.out.work > work {
                break;
            }
            self.shy_image(id, drawn, &shy.signatures, defaults, work)?;
        }
        Ok(())
    }

    /// An image of a try, unless the page or the inks step has it.
    fn shy_image(
        &mut self,
        id: ObjId,
        drawn: Drawn,
        signatures: &BTreeSet<usize>,
        defaults: bool,
        limit: u64,
    ) -> Result<(), Error> {
        let (region, masks) = self.out.strict.as_ref().map_or((false, false), |strict| {
            (
                strict.got.region.contains(&id),
                strict.got.masks.contains(&id),
            )
        });
        let inks = self.colors.inks.as_ref();
        if region || inks.is_some_and(|inks| inks.image(id).is_some()) {
            return Ok(());
        }
        // What a page paints is kept beside it, as [`Calls::image`] keeps it.
        let refused = match self.out.unconverted.object(id) {
            true => !self.out.walk_shown,
            false => masks,
        };
        if refused {
            let (kind, unit) = (lexical::KEPT_BELOW, Unit::Object(id));
            self.out.refuse(code::NOT_READY, kind, place(id), unit);
            return Ok(());
        }
        self.out.do_ways.insert(id, drawn);
        self.image(id, signatures, [defaults; 3], false, limit)
    }

    /// The pages that reach each object of the walked `/XObject` dictionaries; `None` past the limit
    /// of work.
    fn reach(&mut self, state: &State) -> Option<Reach> {
        let mut reach = Reach::new();
        for node in state.nodes.values() {
            for (id, _) in node.entries.values() {
                self.spend(1 + node.signatures.len() as u64);
                if self.over() {
                    return None;
                }
                let (signatures, defaults) = reach.entry(*id).or_default();
                signatures.extend(&node.signatures);
                *defaults |= node.defaults.contains(&true);
            }
        }
        Some(reach)
    }

    /// Whether the image `id` has colours of its own that the run converts; the inks step writes
    /// its images itself.
    fn coloured(&mut self, id: ObjId) -> bool {
        let inks = self.colors.inks.as_ref();
        if inks.is_some_and(|inks| inks.image(id).is_some()) {
            return false;
        }
        let dict = lent_at(self.doc, id).unwrap_or_default();
        let (mask, space) = (dict.get(b"ImageMask"), dict.get(b"ColorSpace"));
        let space = space.filter(|space| last(self.doc, space) != Some(Object::Null));
        let left = self.limits.work.saturating_sub(self.out.work);
        self.spend(space.map_or(1, |space| weight(self.doc, space, left)));
        !mask.is_some_and(|mask| is_true(self.doc, mask))
            && space.is_none_or(|space| lexical::translatable(self.doc, self.colors, space, 0))
    }

    /// The images of `/Alternates` of the images that the region paints (8.9.5.4), with the state at
    /// the `Do` of their base.
    fn alternates(
        &mut self,
        state: &State,
        got: &mut lexical::Got,
        bytes: &mut usize,
    ) -> Result<(), Error> {
        let doc = self.doc;
        let relative = Name::new(&b"RelativeColorimetric"[..]);
        let mut reach: Option<Reach> = None;
        let mut bases = self.out.seen_images.clone();
        bases.extend(self.out.shown.keys());
        // The painted alternates that stand in a mask too: looked at once, whatever names them.
        let mut judged: BTreeSet<ObjId> = BTreeSet::new();
        for base in bases {
            self.charge(1);
            // One that a page calls too and nothing painted is the base of what the page paints.
            let masked = got.masks.contains(&base) && !self.out.unread(base);
            if masked || self.out.unconverted.object(base) {
                continue;
            }
            let list = stream_of(doc, base, |dict| dict.get(b"Alternates").cloned());
            let Some(Object::Array(list)) = list.and_then(|list| last(doc, &list)) else {
                continue;
            };
            // Many images may name one long list, and each goes through it.
            self.spend(list.len() as u64);
            if self.over() {
                return Ok(());
            }
            if reach.is_none() {
                reach = self.reach(state);
            }
            let Some(reach) = &reach else {
                return Ok(());
            };
            let (mut signatures, mut defaults) = reach.get(&base).cloned().unwrap_or_default();
            self.spend(signatures.len() as u64);
            // A base that only a walk of what a page paints found is in none of those dictionaries.
            for signature in self.out.shown.get(&base).cloned().unwrap_or_default() {
                self.spend(1);
                signatures.insert(signature);
                let first = self.signatures.first.get(signature);
                defaults |= first.is_some_and(|(defaults, _)| *defaults);
            }
            defaults |= self.out.shown_defaults.contains(&base);
            let drawn = self.out.do_ways.get(&base).cloned();
            let drawn = drawn.unwrap_or_else(|| (relative.clone(), None));
            for item in list.iter() {
                let id = at_end(doc, item, |item| {
                    end_of(doc, item.as_dict()?.get(b"Image")?)
                });
                // One painted in place of its base, which then was not, was read or is damaged.
                let printed = at_end(doc, item, |item| {
                    let printed = item.as_dict()?.get(b"DefaultForPrinting")?;
                    Some(is_true(doc, printed))
                });
                let painted = printed == Some(true) && !self.out.seen_images.contains(&base);
                // The interpreter paints any stream there, with a `/Subtype` or not.
                let image = |id: &ObjId| match painted {
                    true => stream_of(doc, *id, |_| Some(())).is_some(),
                    false => is_form(doc, *id) == Some(false),
                };
                let Some(id) = id.filter(image) else {
                    continue;
                };
                if got.region.contains(&id) {
                    continue;
                }
                if got.masks.contains(&id) {
                    // One that the page painted in a space to convert is in the region.
                    if painted && judged.insert(id) && self.coloured(id) {
                        self.out.refuse_lost(id, Unit::Object);
                    }
                    continue;
                }
                let walk = |calls: &mut Self, limit: u64| {
                    calls.shy_image(id, drawn.clone(), &signatures, defaults, limit)
                };
                if painted {
                    let before = self.out.refused;
                    self.out.walk_shown = true;
                    let walked = walk(self, self.limits.work);
                    self.out.walk_shown = false;
                    walked?;
                    self.out.page_refused |= self.out.refused != before;
                    got.region.insert(id);
                    self.out.region_objs.insert(base);
                    continue;
                }
                if signatures.len() == 1 && self.trial(got, bytes, &walk)? {
                    self.merge(got, &walk)?;
                    got.region.insert(id);
                    // The base holds it: a copy of the one is named by a copy of the other.
                    self.out.region_objs.insert(base);
                } else {
                    self.name(id);
                    self.original(b"XObject", &Object::Ref(id), None, &mut Kept::new());
                }
            }
        }
        Ok(())
    }

    /// A template page: all that its `/Resources` reaches, and its contents.
    fn template(&mut self, id: ObjId) {
        let doc = self.doc;
        let Some(page) = lent_at(doc, id) else { return };
        let mut kept = Kept::new();
        match page
            .get(b"Contents")
            .map(|value| (end_of(doc, value), last(doc, value)))
        {
            Some((_, Some(Object::Array(parts)))) => {
                let parts = parts.iter().filter_map(|part| end_of(doc, part));
                self.out.originals.streams.extend(parts);
            }
            Some((id, _)) => self.out.originals.streams.extend(id),
            None => {}
        }
        // Many template pages share a dictionary: it is gone through once.
        if let Some(dict) = own_resources(doc, id)
            && (self.once.templates).keep(dict, &mut self.out.stored)
            && let Some(names) = resources_of(doc, &self.colors.places, dict)
        {
            self.out.originals.dicts.insert(dict);
            for (key, entries) in names.iter() {
                let entries = lent(doc, entries);
                for (name, value) in entries.iter().flat_map(|held| held.iter()) {
                    crate::rows::steps(1);
                    self.charge(1);
                    let at = Some((&names, dict, name));
                    self.original(key.as_bytes(), value, at, &mut kept);
                }
            }
        }
        self.keep_all(kept);
    }

    /// The streams `next` as written, with what their operators find, at any depth.
    fn keep_all(&mut self, mut next: Kept) {
        let doc = self.doc;
        let mut fonts: BTreeSet<(ObjId, Option<ResDict>)> = BTreeSet::new();
        while let Some((id, font)) = next.pop() {
            if self.spent() {
                self.share.1 = true;
                return;
            }
            let own;
            let (dict, names) = match &font {
                Some(font) => (font.dict, &font.names),
                None => {
                    own = lexical::stream_resources(doc, id).unwrap_or_default();
                    (lexical::res_holder(doc, id), &own)
                }
            };
            if !self.out.originals.streams.insert(id) && !fonts.insert((id, dict)) {
                continue;
            }
            fonts.insert((id, dict));
            self.out.originals.dicts.extend(dict);
            self.reading(id);
            if self.spent() {
                self.share.1 = true;
                return;
            }
            let mut wanted = Wanted::new();
            let (work, end) = (&mut self.out.work, self.share.0);
            // What an unreadable stream names before the error counts.
            let _ = each_operator(doc, OpTarget::Stream(id), &mut |record| {
                *work = work.saturating_add(1);
                wanted.extend(lexical::lookup(record.name.as_slice(), &record));
                *work < end
            });
            if self.spent() {
                self.share.1 = true;
                return;
            }
            for (category, name) in wanted {
                let sub = names.get(category);
                let value =
                    sub.and_then(|sub| at_end(doc, sub, |sub| sub.as_dict()?.get(&name).cloned()));
                if let Some(value) = value {
                    let name = Name::new(name);
                    let at = dict.map(|dict| (names, dict, &name));
                    self.original(category, &value, at, &mut next);
                }
            }
        }
    }

    /// The entry `value` of a category, found by a named stream; `at`: the names, their place and
    /// the one of the entry, where a direct shading, shading pattern or font is written.
    fn original(
        &mut self,
        category: &[u8],
        value: &Object,
        at: Option<(&Dict, ResDict, &Name)>,
        next: &mut Kept,
    ) {
        let doc = self.doc;
        let id = end_of(doc, value);
        self.charge(1);
        let kept = &mut self.out.originals;
        let space = |spaces: &mut BTreeSet<ObjId>, holder: &Object| {
            held_space(doc, holder, |space| space_objects(doc, space, spaces));
        };
        match (category, id) {
            (b"ColorSpace", _) => {
                space_objects(doc, value, &mut kept.spaces);
            }
            (b"XObject", Some(id)) => match is_form(doc, id) {
                Some(true) => next.push((id, None)),
                Some(false) if kept.images.insert(id) => {
                    space(&mut kept.spaces, &Object::Ref(id));
                }
                _ => {}
            },
            (b"Pattern", Some(id)) if stream_of(doc, id, |_| Some(())).is_some() => {
                next.push((id, None));
            }
            (b"Pattern" | b"Shading", _) => {
                let shading = match category {
                    b"Pattern" => at_end(doc, value, |value| {
                        value.as_dict()?.get(b"Shading").cloned()
                    }),
                    _ => Some(value.clone()),
                };
                let own = match category {
                    b"Pattern" => id.map(ShadingAt::Pattern),
                    _ => id.map(ShadingAt::Object),
                };
                let shading_id = shading.as_ref().and_then(|value| end_of(doc, value));
                let written =
                    || at.and_then(|(names, dict, name)| entry_at(names, dict, category, name));
                kept.shadings.extend(own.or_else(written));
                kept.shadings.extend(shading_id.map(ShadingAt::Object));
                if let Some(shading) = shading {
                    space(&mut kept.spaces, &shading);
                }
            }
            (b"Font", _) => {
                let font = at_end(doc, value, |font| {
                    let font = font.as_dict()?;
                    is_name(doc, font.get(b"Subtype")?, b"Type3").then(|| font.clone())
                });
                if let Some(font) = font {
                    kept.objs.extend(id);
                    let at = match (id, at) {
                        (Some(id), _) => Some((id, Vec::new())),
                        (None, Some((names, dict, name))) => {
                            let places = &self.colors.places;
                            Some(written_in(doc, places, names, dict, b"Font", name))
                        }
                        (None, None) => None,
                    };
                    let (_, names) = self.font_names(at, &font);
                    for (glyph, _) in self.shy_glyphs(&font) {
                        if let Source::Stream(id) = glyph {
                            next.push((id, Some(names.clone())));
                        }
                    }
                }
            }
            (b"ExtGState", _) => {
                let of =
                    |key: &[u8]| at_end(doc, value, |state| state.as_dict()?.get(key).cloned());
                let group = of(b"SMask").and_then(|mask| {
                    at_end(doc, &mask, |mask| end_of(doc, mask.as_dict()?.get(b"G")?))
                });
                next.extend(group.map(|group| (group, None)));
                if let Some(font) = at_end(doc, value, |state| font_of(doc, state)) {
                    self.original(b"Font", &font, None, next);
                }
            }
            _ => {}
        }
    }
}

impl Shy {
    fn new(id: ObjId) -> Shy {
        Shy {
            id,
            lost: false,
            states: Vec::new(),
            signatures: BTreeSet::new(),
            fonts: BTreeMap::new(),
        }
    }

    /// The font of a glyph that has one.
    fn font(&self) -> Option<&Rc<FontNames>> {
        self.fonts.values().next()
    }
}

/// The font that `/Font` of a graphics state names (ISO 32000-2, Table 57), without a copy of the
/// array: many graphics states can share a large one.
pub(crate) fn font_of(doc: &Document, state: &Object) -> Option<Object> {
    at_end(doc, state.as_dict()?.get(b"Font")?, |pair| match pair {
        Object::Array(pair) => pair.first().cloned(),
        _ => None,
    })
}

/// For one walk, which gives `got` back.
fn strict(got: &mut lexical::Got) -> lexical::Strict {
    lexical::Strict {
        got: std::mem::take(got),
        ..lexical::Strict::default()
    }
}

/// The walk of a form that the interpreter did not enter.
#[allow(clippy::too_many_arguments)]
pub(crate) fn walk(
    doc: &Document,
    colors: &mut Colors<'_>,
    out: &mut Collected,
    report: &mut Report,
    limits: &Limits,
    seen: &mut lexical::Seen,
    known: &Signatures,
    id: ObjId,
    signatures: &BTreeSet<usize>,
) {
    let before = out.refused;
    if signatures.len() > 1 {
        out.refuse(
            code::CONTEXT,
            "uncalled stream under different /Default*",
            place(id),
            Unit::Stream(id),
        );
        out.root(id, before, true);
        return;
    }
    let Some(signature) = signatures.first().copied() else {
        return;
    };
    let (defaults, page) = known.first.get(signature).copied().unwrap_or_default();
    report.uncalled.unused_forms += 1;
    out.extra.keep_last((page, id), &mut out.stored);
    out.signature = signature;
    let answer = lexical::walk(
        doc,
        colors,
        out,
        id,
        Name::new(&b"RelativeColorimetric"[..]),
        lexical::Caller::initial(colors.target.model),
        None,
        defaults,
        0,
        limits,
        seen,
    );
    out.root(id, before, answer.refused);
}

/// Nothing of a try is refused, no name is missing, and it kept within `limit`.
fn converted(own: &Collected, limit: u64) -> bool {
    own.refusals.is_empty() && own.missing.is_empty() && own.pulled.is_empty() && own.work <= limit
}

/// The dictionary of a category of `names`, which stands at `dict`.
fn sub_dict(names: &Dict, dict: ResDict, category: &[u8]) -> EntryDict {
    match names.get(category) {
        Some(Object::Ref(id)) => EntryDict::Sub(*id),
        _ => EntryDict::Res(dict),
    }
}

/// Where the entry `name` of a category is written, unless it refers to an object.
fn written_in(
    doc: &Document,
    places: &Places,
    names: &Dict,
    dict: ResDict,
    category: &'static [u8],
    name: &Name,
) -> ValueAt {
    let sub = names.get(category).and_then(|value| end_of(doc, value));
    let (holder, mut path) = match sub {
        Some(id) => (id, Vec::new()),
        None => {
            let mut path = places.path(dict);
            path.push(Step::Key(Name::new(category).into()));
            (dict.holder, path)
        }
    };
    path.push(Step::Key(name.clone().into()));
    (holder, path)
}

/// Where a direct entry of `/Pattern` or `/Shading` is written.
pub(crate) fn entry_at(
    names: &Dict,
    dict: ResDict,
    category: &[u8],
    name: &Name,
) -> Option<ShadingAt> {
    let pattern = match category {
        b"Pattern" => true,
        b"Shading" => false,
        _ => return None,
    };
    let dict = sub_dict(names, dict, category);
    let name = name.clone();
    Some(ShadingAt::Entry {
        dict,
        pattern,
        name,
    })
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

/// The resource dictionary that the object `id` names in its `/Resources`.
fn own_resources(doc: &Document, id: ObjId) -> Option<ResDict> {
    dict_at(doc, id, |dict| match dict.get(b"Resources")? {
        Object::Dict(_) => Some(ResDict::own(id)),
        value => Some(ResDict::object(end_of(doc, value)?)),
    })
}

/// The resource dictionary `dict`.
fn resources_of(doc: &Document, places: &Places, dict: ResDict) -> Option<Dict> {
    places.read(doc, dict, |found| Some(found.clone()))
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

/// The refusal of what a page paints and neither the interpreter nor a walk can read.
pub(crate) const LOST: &str = "painted pattern, font or appearance unreadable";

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
        let plan = crate::Plan {
            colors: Some(target()),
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

    pub(crate) fn target() -> crate::ColorTarget {
        let builtin = ifpdf_color::Profiles::builtin();
        let profile = |bytes: &[u8]| std::sync::Arc::<[u8]>::from(bytes);
        let gray = profile(ifpdf_color::transform_api::gray(&builtin));
        let rgb = profile(ifpdf_color::transform_api::rgb(&builtin));
        let cmyk = profile(ifpdf_color::transform_api::output(&builtin));
        let mut target = crate::ColorTarget::new(rgb.clone(), crate::Sources::new(gray, rgb, cmyk));
        target.model = crate::Model::Rgb;
        target.image_encode = Some(crate::ImageEncode::Flate);
        target
    }

    fn stream(dict: &str, data: &str) -> String {
        let size = data.len();
        format!("<<{dict}/Length {size}>>\nstream\n{data}\nendstream")
    }

    /// One page with no content and these `resources`, then `objects` from 4.
    fn page(resources: &str, objects: Vec<String>) -> Document {
        let mut all = vec![
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
            format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<<{resources}>>>>"),
        ];
        all.extend(objects);
        document(&all)
    }

    /// The entries of a dictionary category: `count` names from `from`.
    fn entries(from: usize, count: usize) -> String {
        (from..from + count)
            .map(|num| format!("/N{num} {num} 0 R"))
            .collect()
    }

    /// The rounds of [`Calls::finish`] over the one page: the streams named in each, and the work of
    /// those with `all` after it.
    fn rounds(doc: &Document, work: u64, all: bool, count: usize) -> Vec<(usize, u64)> {
        let after = finished(doc, work, all, count, &[], false);
        let after = after.into_iter().map(|(out, used)| {
            assert!(out.refusals.is_empty(), "{:?}", out.refusals);
            (out.named.len(), used)
        });
        after.collect()
    }

    /// The same with what each round leaves. `lost`: the objects that a page paints with and the
    /// interpreter lost; `apart`: the pages after the first have a `/Default*`.
    fn finished(
        doc: &Document,
        work: u64,
        all: bool,
        count: usize,
        lost: &[u32],
        apart: bool,
    ) -> Vec<(Collected, u64)> {
        let target = target();
        let limits = Limits {
            work,
            ..Limits::default()
        };
        let options = ifpdf_color::Options::default();
        let planes = ifpdf_color::planes(&ifpdf_content::Inks::default(), &options.limits);
        let converter = ifpdf_color::Converter::new(doc, &planes.expect("planes"), &options)
            .expect("converter");
        let mut colors = Colors::new(doc, &target, converter);
        let interpreter = Interpreter::with_layers(doc, doc.layers_ignored(), Default::default());
        let mut signatures = Signatures::default();
        let mut pages = vec![signatures.of([None, None, None], 1); doc.page_count()];
        if apart {
            let space = doc.value(ObjId { num: 1, r#gen: 0 }).expect("value");
            pages[1..].fill(signatures.of([space, None, None], 2));
        }
        let (tried, used) = (Cell::new(false), Cell::new(0));
        let mut after = Vec::new();
        for _ in 0..count {
            let mut out = Collected::default();
            let lost = lost.iter().map(|num| ObjId {
                num: *num,
                r#gen: 0,
            });
            out.lost.extend(lost.map(|id| (id, Vec::new())));
            let calls = Calls {
                doc,
                interpreter: &interpreter,
                colors: &mut colors,
                out: &mut out,
                report: &mut Report::default(),
                limits: &limits,
                walked: Vec::new(),
                seen: &mut lexical::Seen::default(),
                signatures: &signatures,
                unentered: BTreeSet::new(),
                shown_on: BTreeMap::new(),
                dicts: BTreeSet::new(),
                templates: BTreeSet::new(),
                naming: Naming {
                    all,
                    tried: &tried,
                    used: &used,
                    held: &BTreeSet::new(),
                },
                share: (u64::MAX, false),
                fonts: BTreeMap::new(),
                once: Once::default(),
            };
            calls.finish(&pages).expect("no refusal");
            after.push((out, used.get()));
        }
        after
    }

    /// The glyphs of a Type 3 font with large `/Resources` that no text shows: the resources are not
    /// copied for each of them.
    #[test]
    fn resources_of_a_font_are_not_copied() {
        const COUNT: usize = 100;
        let taken = |size: usize| {
            let states: String = (0..size).map(|i| format!("/K{i} 0")).collect();
            let mut objects = vec![format!(
                "<</Type/Font/Subtype/Type3/CharProcs<<{}>>/Resources<</ExtGState<<{states}>>>>>>",
                entries(5, COUNT)
            )];
            objects.extend((0..COUNT).map(|_| stream("", "9 0 d0 0 1 0 0 k 0 0 1 1 re f")));
            let doc = page("/Font<</F 4 0 R>>", objects);
            crate::rows::tests::heap::taken(|| {
                assert_eq!(rounds(&doc, u64::MAX, false, 1), [(0, 0)]);
            })
        };
        let size = 5_000;
        let copies = taken(size).saturating_sub(taken(1)) / (size * size_of::<(Name, Object)>());
        assert!(copies < COUNT / 4, "{copies} copies");
    }

    /// Many graphics states that share one large `/Font` array, and many names of one pattern with a
    /// large shading written in it: neither is copied for each of them.
    #[test]
    fn shared_values_are_not_copied() {
        const COUNT: usize = 100;
        let names = |to: &dyn Fn(usize) -> usize| -> String {
            (0..COUNT).map(|i| format!("/K{i} {} 0 R", to(i))).collect()
        };
        let taken = |size: usize| {
            let rest = " 0".repeat(size);
            // The page is object 3: `/Font` array 4, pattern 5, graphics states from 6.
            let mut objects = vec![
                format!("[7000 0 R{rest}]"),
                format!(
                    "<</PatternType 2/Shading<</ShadingType 2/ColorSpace/DeviceGray/Own[{rest}]>>>>"
                ),
            ];
            objects.extend((0..COUNT).map(|_| "<</Font 4 0 R>>".to_owned()));
            let states = names(&|i| 6 + i);
            let patterns = names(&|_| 5);
            let doc = page(
                &format!("/ExtGState<<{states}>>/Pattern<<{patterns}>>"),
                objects,
            );
            crate::rows::tests::heap::taken(|| {
                rounds(&doc, u64::MAX, false, 1);
            })
        };
        let size = 5_000;
        let copies = taken(size).saturating_sub(taken(1)) / (size * size_of::<Object>());
        assert!(copies < COUNT / 4, "{copies} copies");
    }

    /// A try stops at its own limit, not at that of the run, and what it did past it counts.
    #[test]
    fn tries_stop_at_their_limits() {
        const COUNT: usize = 300;
        let own = format!("/Resources<</XObject<<{}>>>>", entries(6, COUNT));
        let tile = format!("/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]{own}");
        let image = "/Subtype/Image/Width 1/Height 1/BitsPerComponent 8/ColorSpace/DeviceCMYK";
        let small = || {
            let bare = tile.replace(&own, "/Resources<<>>");
            stream(&bare, "0 1 0 0 k 0 0 1 1 re f")
        };
        let mut objects = vec![stream(&tile, ""), small()];
        objects.extend((0..COUNT).map(|_| stream(image, "0123")));
        let doc = page(&format!("/Pattern<<{}>>", entries(4, 2)), objects);
        // An image counts 17 and its name 1, so the images of the first pattern take more than the
        // share. Its try stops at half of it and leaves room for the pattern after it.
        assert_eq!(rounds(&doc, 1 << 20, false, 1), [(0, 0)]);
        assert_eq!(rounds(&doc, 10_000, false, 1), [(1, 0)]);

        // What a try did past its limit counts: a space of more values than the share leaves nothing
        // for the pattern after it.
        let long = format!("[/DeviceCMYK {}]", "0 ".repeat(10_000));
        let dear = image.replace("/DeviceCMYK", &long);
        let doc = page(
            &format!("/Pattern<<{}>>", entries(4, 2)),
            vec![
                stream(
                    &tile.replace(&own, "/Resources<</XObject<</I 6 0 R>>>>"),
                    "",
                ),
                small(),
                stream(&dear, "0123"),
            ],
        );
        assert_eq!(rounds(&doc, 1 << 20, false, 1), [(0, 0)]);
        assert_eq!(rounds(&doc, 10_000, false, 1), [(2, 0)]);
    }

    /// The look-ups of a try that go past the share end it before its walk.
    #[test]
    fn look_ups_past_the_share_end_a_try() {
        // The font is written in the page: the way to its `/Resources` has a long name to count.
        let name = "F".repeat(20_000);
        let font = "<</Type/Font/Subtype/Type3/CharProcs<</a 4 0 R>>/Resources<<>>>>";
        let glyph = stream("", "9 0 d0 0 1 0 0 k 0 0 1 1 re f");
        let doc = page(&format!("/Font<</{name} {font}>>"), vec![glyph]);
        let id = ObjId { num: 4, r#gen: 0 };
        let found: Vec<(bool, bool)> = (1..=40)
            .map(|step| {
                let (out, _) = finished(&doc, 50 * step, false, 1, &[], false).remove(0);
                (out.named.contains(&id), out.walk_streams.contains(&id))
            })
            .collect();
        println!("{found:?}");
        // A larger limit never leaves as written what a smaller one converts.
        assert!(found.iter().all(|(named, read)| named != read), "{found:?}");
        assert!(found.is_sorted_by_key(|(_, read)| *read), "{found:?}");
        assert!(found.first() != found.last(), "{found:?}");
    }

    /// The rounds that name every stream: their work together keeps within one share, half of the
    /// work, and no round refuses the file.
    #[test]
    fn rounds_that_name_all_share_the_work() {
        const WORK: u64 = 10_000;
        let long = "0 1 0 0 k 0 0 1 1 re f ".repeat(100);
        let tile = "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/Resources<<>>";
        let doc = page(
            &format!("/Pattern<<{}>>", entries(4, 5)),
            vec![stream(tile, &long); 5],
        );
        let rounds = rounds(&doc, WORK, true, 4);
        assert!(rounds.iter().all(|(named, _)| *named == 5), "{rounds:?}");
        // One round alone is within the share, four are not.
        assert!(
            rounds[0].1 > WORK / 8 && rounds[0].1 < WORK / 2,
            "{rounds:?}"
        );
        assert!(rounds[3].1 <= WORK / 2, "{rounds:?}");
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

    /// A font that many names of one dictionary lead to is read once for it, and past the share a
    /// category or a list of glyphs that many dictionaries share, or the dictionary of many
    /// template pages, is not read again for the same names and page.
    #[test]
    fn a_font_of_many_names_is_read_once() {
        let idle = |from: usize, count: usize| -> String {
            (0..count).map(|i| format!("/N{i} {from} 0 R")).collect()
        };
        let fonts = |uses: usize, size: usize| {
            let font = format!(
                "<</Type/Font/Subtype/Type3/CharProcs<<{}>>>>",
                idle(5, size)
            );
            let glyph = stream("", "9 0 d0 0 1 0 0 k 0 0 1 1 re f");
            page(&format!("/Font<<{}>>", idle(4, uses)), vec![font, glyph])
        };
        // Pages from object 4 on, each with a dictionary of its own over the object 3.
        let shared = |category: &str, value: &str, uses: usize, size: usize| {
            let kids: String = (4..4 + uses).map(|i| format!("{i} 0 R ")).collect();
            let list = idle(4 + uses, size);
            let mut all = vec![
                "<</Type/Catalog/Pages 2 0 R>>".to_string(),
                format!("<</Type/Pages/Kids[{kids}]/Count {uses}>>"),
                format!("<<{list}>>"),
            ];
            let page =
                format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<</{category}>>>>");
            all.extend(vec![page; uses]);
            all.push(value.to_string());
            document(&all)
        };
        let glyphs = "Font<</F<</Type/Font/Subtype/Type3/CharProcs 3 0 R>>>>";
        let other = "Font<</F<</Type/Font/Subtype/Type3/CharProcs 3 0 R/Resources<</Font<<>>>>>>>>";
        // The list is written in the font, which each page names in a dictionary of its own.
        let written = |uses: usize, size: usize| {
            let kids: String = (5..5 + uses).map(|i| format!("{i} 0 R ")).collect();
            let list = idle(4, size);
            let mut all = vec![
                "<</Type/Catalog/Pages 2 0 R>>".to_string(),
                format!("<</Type/Pages/Kids[{kids}]/Count {uses}>>"),
                format!("<</Type/Font/Subtype/Type3/CharProcs<<{list}>>>>"),
                stream("", "9 0 d0 0 1 0 0 k 0 0 1 1 re f"),
            ];
            let names = "/Resources<</Font<</F 3 0 R>>>>";
            let page = format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]{names}>>");
            all.extend(vec![page; uses]);
            document(&all)
        };
        let templates = |uses: usize, size: usize| {
            let names: String = (0..uses)
                .map(|i| format!("(a{i:03}) {} 0 R ", 6 + i))
                .collect();
            let mut all = vec![
                format!("<</Type/Catalog/Pages 2 0 R/Names<</Templates<</Names[{names}]>>>>>>"),
                "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<<>>>>".to_string(),
                format!("<</ExtGState<<{}>>>>", idle(5, size)),
                "<<>>".to_string(),
            ];
            let template = "<</Type/Template/MediaBox[0 0 9 9]/Resources 4 0 R>>";
            all.extend(vec![template.to_string(); uses]);
            document(&all)
        };
        type File<'a> = Box<dyn Fn(usize, usize) -> Document + 'a>;
        let glyph = stream("", "9 0 d0 0 1 0 0 k 0 0 1 1 re f");
        let cell = stream("/PatternType 1/PaintType 2", "");
        // The share is half of the work: a whole one, and one that the first list spends.
        let rows: [(&str, u64, File<'_>); 9] = [
            ("one font", u64::MAX, Box::new(fonts)),
            ("one font, no share", 1_500, Box::new(fonts)),
            (
                "patterns",
                1_500,
                Box::new(|u, l| shared("Pattern 3 0 R", &cell, u, l)),
            ),
            (
                "states",
                1_500,
                Box::new(|u, l| shared("ExtGState 3 0 R", "<<>>", u, l)),
            ),
            (
                "fonts",
                1_500,
                Box::new(|u, l| shared("Font 3 0 R", "<</Subtype/Type1>>", u, l)),
            ),
            (
                "glyphs",
                1_500,
                Box::new(|u, l| shared(glyphs, &glyph, u, l)),
            ),
            ("glyphs of a font", 1_500, Box::new(written)),
            (
                "glyphs for other names",
                1_500,
                Box::new(|u, l| shared(other, &glyph, u, l)),
            ),
            ("templates", 1_500, Box::new(templates)),
        ];
        for (name, work, file) in rows {
            let of = |uses: usize| {
                let [short, long] = [1, 1_000].map(|size| {
                    let doc = file(uses, size);
                    crate::rows::tests::steps::taken(|| drop(rounds(&doc, work, true, 1)))
                });
                long.saturating_sub(short)
            };
            let (few, half, many) = (of(1), of(50), of(100));
            println!("{name}: {few} {half} {many}");
            assert!(few > 900, "{name}: {few} names are not read at all");
            assert!(many < 3 * few, "{name}: {few} {many}");
            assert!(2 * many < 3 * half, "{name}: {half} {many}");
            // Nor is it copied for each.
            let copied = |uses: usize| {
                let [short, long] = [1, 1_000].map(|size| {
                    let doc = file(uses, size);
                    crate::rows::tests::heap::taken(|| drop(rounds(&doc, work, true, 1)))
                });
                long.saturating_sub(short)
            };
            let (half, many) = (copied(50), copied(100));
            println!("{name}: {half} {many} bytes");
            assert!(2 * many < 3 * half, "{name}: {half} {many} bytes");
        }
    }

    /// What a page paints and the interpreter lost comes out past the share as within it, whatever
    /// of its list was read before: converted, or refused where a second font or page has the
    /// stream too.
    #[test]
    fn what_is_lost_is_read_past_the_share() {
        const COUNT: usize = 1_000;
        // Pages 4 and 5, each with a dictionary of its own; 3 is a list of one stream, 6.
        let file = |stream: &str, categories: [&str; 2], rest: &[&str]| {
            let list: String = (0..COUNT).map(|i| format!("/N{i} 6 0 R")).collect();
            let mut all = vec![
                "<</Type/Catalog/Pages 2 0 R>>".to_string(),
                "<</Type/Pages/Kids[4 0 R 5 0 R]/Count 2>>".to_string(),
                format!("<<{list}>>"),
            ];
            all.extend(categories.map(|names| {
                format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Resources<<{names}>>>>")
            }));
            all.push(stream.to_string());
            all.extend(rest.iter().map(|object| object.to_string()));
            document(&all)
        };
        let glyph = stream("", "9 0 d0 0 1 0 0 k 0 0 1 1 re f");
        let cell = "/PatternType 1/PaintType 1/TilingType 1/BBox[0 0 9 9]/Resources<<>>";
        let cell = stream(cell, "0 1 0 0 k 0 0 1 1 re f");
        let font = "<</Type/Font/Subtype/Type3/CharProcs 3 0 R>>";
        let named = "<</Type/Font/Subtype/Type3/CharProcs 3 0 R/Resources<</Font<<>>>>>>";
        let holder = "<</F 8 0 R>>";
        let fonts = ["/Font<</F 7 0 R>>", "/Font<</F 8 0 R>>"];
        let category = ["/Font 9 0 R"; 2];
        // The lost objects, `/Default*` of the second page, and whether the run is refused.
        type Row<'a> = (&'a str, Document, &'a [u32], bool, bool);
        let rows: [Row<'_>; 8] = [
            (
                "lost after",
                file(&glyph, fonts, &[font, font]),
                &[8],
                false,
                false,
            ),
            (
                "lost before",
                file(&glyph, fonts, &[font, font]),
                &[7],
                false,
                false,
            ),
            (
                "names after",
                file(&glyph, fonts, &[font, named]),
                &[8],
                false,
                true,
            ),
            (
                "names before",
                file(&glyph, fonts, &[font, named]),
                &[7],
                false,
                true,
            ),
            (
                "names, both",
                file(&glyph, fonts, &[named, named]),
                &[7, 8],
                false,
                true,
            ),
            (
                "a font of two pages",
                file(&glyph, [fonts[1]; 2], &[font, font]),
                &[8],
                true,
                true,
            ),
            (
                "a category of two pages",
                file(&glyph, category, &[font, font, holder]),
                &[8],
                true,
                true,
            ),
            (
                "patterns of two pages",
                file(&cell, ["/Pattern 3 0 R"; 2], &[]),
                &[6],
                true,
                true,
            ),
        ];
        for (name, doc, lost, apart, refused) in rows {
            // The first list, 1,000 names, spends the small share, half of the work.
            for work in [1 << 20, 1_500] {
                let (out, _) = finished(&doc, work, false, 1, lost, apart).remove(0);
                let refusals = out.refusals.get(code::NOT_READY);
                let told = refusals.is_some_and(|kinds| kinds.contains_key(LOST));
                let glyph = ObjId { num: 6, r#gen: 0 };
                let (named, read) = (
                    out.named.contains(&glyph),
                    out.walk_streams.contains(&glyph),
                );
                let found = (told, named, read);
                assert_eq!(found, (refused, false, !refused), "{name}, work {work}");
            }
        }
    }
}
