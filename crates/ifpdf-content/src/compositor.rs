//! Whether the gs compositor is on for a page: before the page runs, its resources are
//! looked through with nothing executed or decoded. The compositor is on when a
//! transparency sign lies in the resources, whether the content uses it or not.
//!
//!
//! The walk covers `/Resources` of the page and, recursively, the resources of forms, of
//! patterns (for a shading pattern its `/ExtGState`) and of Type 3 fonts; with
//! `annotations` other than [`AnnotationChoice::None`] also every annotation of the page, drawn by
//! that choice or not (subtype `/Highlight`; `/BM`, `/CA`, `/ca` of the dictionary), and the
//! resources of their appearance `/AP /N` (the `/Group` of the appearance is not a sign). Every
//! indirect object is visited once; every entry of the dictionaries is read. The page group is not
//! a sign (§1, last row of the table).
//!
//!
//! A broken entry is not a sign. A reference to an undefined object ends the walk of its
//! category sub-dictionary: the entries after it in file order are not read, those before it
//! and the other categories are (`/A 999 0 R` before `/G << /CA 0.5 >>` gives no compositor, after
//! it the compositor). A number or a `null` where a dictionary is needed does not stop the walk
//! (the same measurement). Work: the elements of the objects read count against `items`, the memory
//! of the set of visited objects against `held` of the interpreter limits.
//!
//! A value by a reference is the value (ISO 32000-2 §7.3.10): every key is read at the end of its
//! reference chain. gs passes two references at one place and not three, so the walk first reads
//! each key past two; only where it met a longer chain and no sign does it run again to the end of
//! every chain ([`signs_and_gs`]). That is gs with one chain on the path to the value. With two
//! chains of two on one path (category and entry, entry and `/ca`) gs finds no sign either, and it
//! passes three at the `/Resources` of the page (measure `s245_paths`); the first walk does not
//! know that.
//!
//! One implementation for the render (`ifpdf-render`, `gs_compositor::enabled`) and for the
//! transform (`ifpdf-transform`: whether the render honours the page group).
//!

use std::collections::BTreeSet;

use ifpdf_model::{
    Category, Chain, Dict, Document, Name, ObjId, Object, Page, Resources, Step, Value,
};

use crate::{AnnotationChoice, Feature, Limits};

/// The transparency sign in the resources of the page `page` (§1). `annotations`: with any choice
/// but [`AnnotationChoice::None`] every annotation of the page is looked through too, whether the
/// choice draws it or not, so a page is composed alike with its comments and without them.
/// `array_sign` (rollback A3, V8): `/BM` as an array is a sign.
///
pub fn signs(
    doc: &Document,
    page: &Page<'_>,
    annotations: AnnotationChoice,
    array_sign: bool,
    limits: &Limits,
) -> Result<Walked, Exceeded> {
    Ok(signs_and_gs(doc, page, annotations, array_sign, limits)?.0)
}

/// Whether the content run found a reason to compose the page that the walk of [`signs`] need not
/// find (`features` of the page's census): a blend mode, the transparency an annotation's
/// appearance paints, any other the content paints, wherever it stands in the resources. The
/// render and the transform ask it alike.
pub fn content_composes(features: &BTreeSet<Feature>) -> bool {
    [
        Feature::BlendMode,
        Feature::AnnotationComposes,
        Feature::ContentComposes,
    ]
    .iter()
    .any(|feature| features.contains(feature))
}

/// [`signs`] and whether gs finds a sign too: `false` beside a found one where each sign of the
/// page lies past a reference chain longer than gs follows. The page composes there by the
/// standard, and gs paints it opaque.
#[doc(hidden)]
pub fn signs_and_gs(
    doc: &Document,
    page: &Page<'_>,
    annotations: AnnotationChoice,
    array_sign: bool,
    limits: &Limits,
) -> Result<(Walked, bool), Exceeded> {
    let mut walk = Walk {
        doc,
        seen: BTreeSet::new(),
        items: 0,
        limits,
        array_sign,
        blend: None,
    };
    let gs = walk.page(page, annotations)?;
    let mut walked = Walked {
        found: gs,
        items: walk.items,
        held: walk.held(),
    };
    if !gs && walk.seen.contains(&Seen::Far) {
        // A walk of its own under the same limits: the work returned is the larger.
        (walk.seen, walk.items) = (BTreeSet::from([Seen::Whole]), 0);
        walked.found = walk.page(page, annotations)?;
        walked.items = walked.items.max(walk.items);
        walked.held = walked.held.max(walk.held());
    }
    Ok((walked, gs))
}

/// The transparency sign in the own resources of a tiling pattern cell, at any depth, used or
/// not: by it gs places the images of the cell (the rule of the page, the place of a reference to
/// an undefined object included). A cell without `/Resources` has none. With `blend`: whether gs
/// meets a blend mode among the signs (measure `s243_mask`): it reads on past a sign, but after
/// one in a sub-dictionary no ExtGState of it, a shading pattern's either. The items count from 0
/// for every cell, and a walk over a limit finds none: the answer depends on no other cell. Beside
/// it, the elements the walk read, for the caller's own count.
#[doc(hidden)]
pub fn cell_sign(doc: &Document, cell: &Value, blend: bool, limits: &Limits) -> (bool, usize) {
    let mut walk = Walk {
        doc,
        seen: BTreeSet::new(),
        items: 0,
        limits,
        array_sign: false,
        blend: blend.then_some(false),
    };
    let found = walk.own_resources(cell);
    let found = found.is_ok_and(|found| walk.blend.unwrap_or(found));
    (found, walk.items)
}

/// Outcome of the walk: the sign and the work (`items`, `held`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Walked {
    /// A transparency sign lies in the resources.
    pub found: bool,
    /// Elements of the objects read.
    pub items: usize,
    /// Bytes of the set of visited objects.
    pub held: usize,
}

/// The walk went over a limit of the interpreter: `what` is `items` or `held`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exceeded {
    /// Name of the limit.
    pub what: &'static str,
    /// What the walk needed.
    pub need: u64,
    /// The limit.
    pub limit: u64,
}

/// The object at the end of the reference chain of `id` ([`Walk::end`]).
fn chain_end(doc: &Document, id: ObjId) -> Option<Value> {
    match doc.follow(id) {
        Ok(Chain::End(end)) => doc.value(end).ok().flatten(),
        _ => None,
    }
}

/// The place, in file order, of the first entry of a resource sub-dictionary that refers to an
/// undefined object: gs reads no entry after it; by the standard it is null, as if absent, and the
/// others apply (ISO 32000-2 7.3.10, 7.3.7).
fn first_missing(doc: &Document, sub: &Dict) -> Option<usize> {
    sub.iter().position(|(_, object)| {
        let value = object.as_ref_id().map(|id| doc.value(id));
        matches!(value, Some(Ok(None)))
    })
}

struct Walk<'d, 'l> {
    doc: &'d Document,
    /// The objects visited and the marks of the reading.
    seen: BTreeSet<Seen>,
    items: usize,
    limits: &'l Limits,
    /// Rollback A3 (V8): `/BM` as an array is a sign.
    array_sign: bool,
    /// The walk reads on past a sign: whether it met a blend mode ([`cell_sign`]).
    blend: Option<bool>,
}

/// The names of a sub-dictionary that a walk reads ([`Walk::names`]).
enum Names {
    /// Every name, or there is no sub-dictionary.
    All,
    Only(BTreeSet<Name>),
    /// None: the sub-dictionary lies past a chain this walk does not follow.
    Far,
}

/// What a walk has met.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Seen {
    /// A chain longer than [`GS_CHAIN`], not read: gs does not follow it.
    Far,
    /// Set before the walk: every chain is read to its end.
    Whole,
    /// An indirect object, visited.
    Object(ObjId),
}

/// The references gs passes from a key to its value: at a third one it reads no
/// value.
const GS_CHAIN: usize = 2;

/// Bytes per entry of the set of visited objects (an estimate of a `BTreeSet` node).
const SEEN_BYTES: usize = 32;

impl Walk<'_, '_> {
    fn held(&self) -> usize {
        self.seen.len().saturating_mul(SEEN_BYTES)
    }

    /// Counts the elements of a value; over the limit — [`Exceeded`] `items`.
    fn count(&mut self, n: usize) -> Result<(), Exceeded> {
        self.items = self.items.saturating_add(n.max(1));
        if self.items > self.limits.items {
            return Err(Exceeded {
                what: "items",
                need: self.items as u64,
                limit: self.limits.items as u64,
            });
        }
        Ok(())
    }

    /// An indirect object for the first time: `false` — seen already. The memory of the set
    /// counts in `held`.
    fn first(&mut self, value: &Value) -> Result<bool, Exceeded> {
        let Some(id) = value.id() else {
            return Ok(true);
        };
        if !self.seen.insert(Seen::Object(id)) {
            return Ok(false);
        }
        if self.held() > self.limits.held {
            return Err(Exceeded {
                what: "held",
                need: self.held() as u64,
                limit: self.limits.held as u64,
            });
        }
        Ok(true)
    }

    /// The signs of the page: its resources, then its annotations.
    fn page(&mut self, page: &Page<'_>, annotations: AnnotationChoice) -> Result<bool, Exceeded> {
        Ok(self.resources(page.resources())?
            || (annotations != AnnotationChoice::None && self.annotations(page, annotations)?))
    }

    /// Whether this walk reads what `raw` refers to: a chain longer than [`GS_CHAIN`] only under
    /// [`Seen::Whole`], else it is noted as [`Seen::Far`].
    fn follows(&mut self, raw: &Object) -> bool {
        let mut next = raw.as_ref_id();
        for _ in 0..GS_CHAIN {
            let Some(id) = next else {
                return true;
            };
            let value = self.doc.value(id).ok().flatten();
            next = value.and_then(|value| value.object().and_then(Object::as_ref_id));
        }
        if next.is_none() || self.seen.contains(&Seen::Whole) {
            return true;
        }
        self.seen.insert(Seen::Far);
        false
    }

    /// The object at the end of the reference chain of `id` (§7.3.10); a chain that loops, a
    /// missing object — `None`.
    fn end(&self, id: ObjId) -> Option<Value> {
        chain_end(self.doc, id)
    }

    /// The value behind a reference, or the value itself; no value there, or one this walk does
    /// not follow to ([`Walk::follows`]) — `None`.
    fn resolve(&mut self, value: Value) -> Option<Value> {
        let Some(raw @ Object::Ref(id)) = value.object() else {
            return Some(value);
        };
        let first = self.doc.value(*id).ok().flatten()?;
        if !matches!(first.object(), Some(Object::Ref(_))) {
            return Some(first);
        }
        if self.follows(raw) {
            self.end(*id)
        } else {
            None
        }
    }

    /// The value of a key of `holder`, past a reference ([`Walk::resolve`]).
    fn key(&mut self, holder: &Value, key: &[u8]) -> Option<Value> {
        let value = holder.key(key)?;
        self.resolve(value)
    }

    /// The number of a key of `holder`.
    fn number(&mut self, holder: &Value, key: &[u8]) -> Option<f64> {
        self.key(holder, key)?
            .object()
            .and_then(crate::read::number)
    }

    /// Whether the name of a key of `holder` is `name`.
    fn is(&mut self, holder: &Value, key: &[u8], name: &[u8]) -> bool {
        self.key(holder, key)
            .is_some_and(|value| value.object().and_then(Object::as_name) == Some(name))
    }

    fn resources(&mut self, resources: &Resources<'_>) -> Result<bool, Exceeded> {
        self.count(resources.dict().len())?;
        let mut any = false;
        for category in [
            Category::ExtGState,
            Category::XObject,
            Category::Pattern,
            Category::Font,
        ] {
            // Counted as written, before the model resolves the entries: it skips one that refers
            // to an undefined object, and many holders can share the sub-dictionary. gs reads no
            // entry after such a one.
            let names = match self.names(resources, category)? {
                Names::Far => continue,
                Names::All => None,
                Names::Only(names) => Some(names),
            };
            let Ok(entries) = resources.entries(category) else {
                continue;
            };
            let read = entries
                .value
                .into_iter()
                .filter(|(name, _)| names.as_ref().is_none_or(|names| names.contains(name)));
            let mut signed = false;
            for (_, value) in read {
                signed |= match category {
                    Category::ExtGState => !signed && self.ext_gstate(&value)?,
                    Category::XObject => self.xobject(&value)?,
                    Category::Pattern if signed && value.stream().is_none() => false,
                    Category::Pattern => self.pattern(&value)?,
                    _ => self.font(&value)?,
                };
                if signed && self.blend.is_none() {
                    return Ok(true);
                }
            }
            any |= signed;
        }
        Ok(any)
    }

    /// The names of the `category` sub-dictionary this walk reads: before its first entry that
    /// refers to an undefined object, in file order, without those it does not follow
    /// ([`Walk::follows`]). The entries of the sub-dictionary are counted.
    fn names(&mut self, resources: &Resources<'_>, category: Category) -> Result<Names, Exceeded> {
        let key: &[u8] = match category {
            Category::ExtGState => b"ExtGState",
            Category::XObject => b"XObject",
            Category::Pattern => b"Pattern",
            Category::Font => b"Font",
            _ => return Ok(Names::All),
        };
        let held;
        let sub = match resources.dict().get(key) {
            Some(raw @ Object::Ref(id)) => {
                if !self.follows(raw) {
                    return Ok(Names::Far);
                }
                held = self.end(*id);
                held.as_ref().and_then(Value::dict)
            }
            Some(Object::Dict(dict)) => Some(dict),
            _ => None,
        };
        let Some(sub) = sub else {
            return Ok(Names::All);
        };
        self.count(sub.len())?;
        let mut names = BTreeSet::new();
        let missing = first_missing(self.doc, sub);
        let mut all = missing.is_none();
        for (name, object) in sub.iter().take(missing.unwrap_or(usize::MAX)) {
            let value = object.as_ref_id().map(|id| self.doc.value(id));
            let chain = matches!(&value, Some(Ok(Some(value))) if matches!(value.object(), Some(Object::Ref(_))));
            if chain && !self.follows(object) {
                all = false;
            } else {
                names.insert(name.clone());
            }
        }
        Ok(if all { Names::All } else { Names::Only(names) })
    }

    /// Own resources of a holder (form, pattern cell, Type 3 font).
    fn own_resources(&mut self, holder: &Value) -> Result<bool, Exceeded> {
        let raw = holder.dict().and_then(|dict| dict.get(b"Resources"));
        if raw.is_some_and(|raw| !self.follows(raw)) {
            return Ok(false);
        }
        if let Some(own) = self.key(holder, b"Resources")
            && !self.first(&own)?
        {
            return Ok(false);
        }
        match Resources::of(self.doc, holder) {
            Ok(read) => match read.value {
                Some(resources) => self.resources(&resources),
                None => Ok(false),
            },
            Err(_) => Ok(false),
        }
    }

    /// `ExtGState` (§1): `/BM` — a name other than Normal and Compatible; `/SMask` — a
    /// dictionary or a name other than `/None`; `/CA`, `/ca` — a number other than 1
    /// (compared in `f64`).
    fn ext_gstate(&mut self, value: &Value) -> Result<bool, Exceeded> {
        if !self.first(value)? && self.blend.is_none() {
            return Ok(false);
        }
        let Some(dict) = value.dict() else {
            return Ok(false);
        };
        self.count(dict.len())?;
        match self.key(value, b"BM").as_ref().and_then(Value::object) {
            Some(Object::Name(name)) if !matches!(name.as_bytes(), b"Normal" | b"Compatible") => {
                self.blend = self.blend.map(|_| true);
                return Ok(true);
            }
            Some(Object::Array(_)) if self.array_sign => return Ok(true),
            _ => {}
        }
        match self.key(value, b"SMask").as_ref().and_then(Value::object) {
            Some(Object::Name(name)) if name.as_bytes() != b"None" => return Ok(true),
            Some(Object::Dict(_)) => return Ok(true),
            _ => {}
        }
        Ok(self.alpha(value))
    }

    /// `/CA` or `/ca` of `holder` is a number other than 1.
    fn alpha(&mut self, holder: &Value) -> bool {
        [&b"CA"[..], b"ca"]
            .into_iter()
            .any(|key| self.number(holder, key).is_some_and(|n| n != 1.0))
    }

    /// Form: the key `/Group` with a dictionary of any `/S`; otherwise its resources. Image:
    /// the key `/SMask` of any value, or `/SMaskInData` ≠ 0.
    fn xobject(&mut self, value: &Value) -> Result<bool, Exceeded> {
        if !self.first(value)? {
            return Ok(false);
        }
        let Some(dict) = value.dict() else {
            return Ok(false);
        };
        self.count(dict.len())?;
        let kind = self.key(value, b"Subtype");
        match kind
            .as_ref()
            .and_then(Value::object)
            .and_then(Object::as_name)
        {
            Some(b"Form") => {
                let group = self.key(value, b"Group");
                let group = group.is_some_and(|g| matches!(g.object(), Some(Object::Dict(_))));
                if group && self.blend.is_none() {
                    return Ok(true);
                }
                Ok(self.own_resources(value)? || group)
            }
            Some(b"Image") => {
                if dict.get(b"SMask").is_some() {
                    return Ok(true);
                }
                Ok(self.number(value, b"SMaskInData").is_some_and(|n| n != 0.0))
            }
            _ => Ok(false),
        }
    }

    /// Pattern: a tiling cell — its resources; a shading pattern — its `/ExtGState`.
    fn pattern(&mut self, value: &Value) -> Result<bool, Exceeded> {
        if !self.first(value)? {
            return Ok(false);
        }
        if value.stream().is_some() {
            return self.own_resources(value);
        }
        match self.key(value, b"ExtGState") {
            Some(ext) => self.ext_gstate(&ext),
            None => Ok(false),
        }
    }

    /// Type 3 font: its resources.
    fn font(&mut self, value: &Value) -> Result<bool, Exceeded> {
        if !self.first(value)? {
            return Ok(false);
        }
        if !self.is(value, b"Subtype", b"Type3") {
            return Ok(false);
        }
        self.own_resources(value)
    }

    /// Annotations — every entry of `/Annots`, flags not read: `/Highlight`; `/BM` other
    /// than Normal, `/CA` or `/ca` ≠ 1 in the dictionary; the resources of the stream
    /// `/AP /N` (its `/Group` is not a sign).
    fn annotations(&mut self, page: &Page<'_>, choice: AnnotationChoice) -> Result<bool, Exceeded> {
        // The page run's list: an entry without `/Subtype` stays in it, marked, where the page
        // draws, so a sibling's sign is still found. Read with the choice, a broken comment it does
        // not draw hides no sibling either.
        let Ok((read, _)) = page.annotations_chosen(choice) else {
            return Ok(false);
        };
        for annotation in read.value {
            self.count(annotation.dict().len())?;
            let value = &annotation.value;
            if annotation.subtype.as_bytes() == b"Highlight"
                && self.is(value, b"Subtype", b"Highlight")
            {
                return Ok(true);
            }
            let blend = self.key(value, b"BM");
            if blend
                .as_ref()
                .and_then(Value::object)
                .and_then(Object::as_name)
                .is_some_and(|name| name != b"Normal")
            {
                return Ok(true);
            }
            if self.alpha(value) {
                return Ok(true);
            }
            // Only the resources of `/AP /N`, and only of a stream: gs does not look at a
            // dictionary of states, at `/R`, `/D`, or at the `/Group` of the appearance itself
            // (measurement `z2_view.py`, `group_only`).
            let normal = self.key(value, b"AP").and_then(|ap| self.key(&ap, b"N"));
            if let Some(normal) = normal
                && normal.stream().is_some()
                && self.first(&normal)?
                && self.own_resources(&normal)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Where [`overprint`] found its sign.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Overprint {
    /// The first page with it, from 1.
    pub page: usize,
    /// No state was met: the resources of the page went over a limit, and the sign is taken as
    /// present.
    pub limit: bool,
}

/// The overprint sign of a document: a graphics state dictionary with `/OP true` or `/op true` that
/// can be reached from the resources of a page, through forms, patterns, Type 3 fonts, the groups
/// of soft masks and the appearances of its annotations, used by the content or not.
///
///
/// A walk of its own beside [`Walk`], which follows gs: here an entry past a missing one is read,
/// every reference chain to its end and every state of `/AP /N` (ISO 32000-2, 7.3.7, 7.3.10). Each
/// object is visited once in the document for each use it is met in ([`States::first`]), so that
/// pages sharing it add nothing: `Limits::items` counts anew on each page and `Limits::held` over
/// the document. What cannot be read gives no sign and no
/// error: the render reports it.
#[doc(hidden)]
pub fn overprint(doc: &Document, limits: &Limits) -> Option<Overprint> {
    let mut walk = States {
        doc,
        limits,
        seen: BTreeSet::new(),
        items: 0,
        holders: Vec::new(),
    };
    (1..=doc.page_count()).find_map(|page| {
        let met = walk.page(page);
        met.unwrap_or(true).then_some(Overprint {
            page,
            limit: met.is_none(),
        })
    })
}

/// The walk of [`overprint`]. `None` of its steps: over a limit.
struct States<'d, 'l> {
    doc: &'d Document,
    limits: &'l Limits,
    seen: BTreeSet<(ObjId, &'static [u8])>,
    items: usize,
    /// Forms, cells, fonts and appearances whose `/Resources` are still to be read. A list, not a
    /// recursion: a file can nest them without end.
    holders: Vec<Value>,
}

impl States<'_, '_> {
    fn page(&mut self, number: usize) -> Option<bool> {
        self.items = 0;
        self.holders.clear();
        let Some(Ok(page)) = self.doc.page(number) else {
            return Some(false);
        };
        if let Some(resources) = self.of_page(page.resources())
            && self.first(&resources, b"Resources")?
            && self.resources(&resources)?
        {
            return Some(true);
        }
        // Not `Page::annotations_chosen`: it gives none at all for one broken item.
        let page = self.doc.page_value(number).and_then(Result::ok);
        if let Some(annotations) = page.and_then(|page| self.key(&page, b"Annots"))
            && self.first(&annotations, b"Annots")?
        {
            for item in (0..).map_while(|index| annotations.item(index)) {
                self.count(1)?;
                if let Some(annotation) = self.end(item) {
                    self.count(annotation.dict().map_or(1, Dict::len))?;
                    self.appearance(&annotation)?;
                }
            }
        }
        while let Some(holder) = self.holders.pop() {
            if let Some(resources) = self.key(&holder, b"Resources")
                && self.first(&resources, b"Resources")?
                && self.resources(&resources)?
            {
                return Some(true);
            }
        }
        Some(false)
    }

    /// The resource dictionary of a page: its object, or the way to it inside that of the holder.
    fn of_page(&self, resources: &Resources<'_>) -> Option<Value> {
        let mut value = self.doc.value(resources.holder()?).ok().flatten()?;
        for step in resources.path() {
            value = match step {
                Step::Key(key) => value.key(key.name().as_bytes())?,
                Step::Index(index) => value.item(*index)?,
            };
        }
        Some(value)
    }

    fn count(&mut self, n: usize) -> Option<()> {
        self.items = self.items.saturating_add(n.max(1));
        (self.items <= self.limits.items).then_some(())
    }

    /// The object is met for the first time in the document in the use of `key`; a direct one
    /// always. By use, since one dictionary can stand under two keys and is read in two ways.
    fn first(&mut self, value: &Value, key: &'static [u8]) -> Option<bool> {
        let Some(id) = value.id() else {
            return Some(true);
        };
        if !self.seen.insert((id, key)) {
            return Some(false);
        }
        let held = self.seen.len().saturating_mul(SEEN_BYTES);
        (held <= self.limits.held).then_some(true)
    }

    /// The value of a key past every reference.
    fn key(&self, holder: &Value, key: &[u8]) -> Option<Value> {
        self.end(holder.key(key)?)
    }

    fn end(&self, value: Value) -> Option<Value> {
        match value.object() {
            Some(Object::Ref(id)) => chain_end(self.doc, *id),
            _ => Some(value),
        }
    }

    fn is(&self, holder: &Value, key: &[u8], name: &[u8]) -> bool {
        self.key(holder, key)
            .is_some_and(|value| value.object().and_then(Object::as_name) == Some(name))
    }

    /// Every entry of a dictionary, past references.
    fn entries(&mut self, dict: &Value) -> Option<Vec<Value>> {
        let names: Vec<Name> = match dict.dict() {
            Some(dict) => dict.iter().map(|(name, _)| name.clone()).collect(),
            None => Vec::new(),
        };
        self.count(names.len())?;
        let value = |name: &Name| self.key(dict, name.as_bytes());
        Some(names.iter().filter_map(value).collect())
    }

    fn resources(&mut self, resources: &Value) -> Option<bool> {
        for category in [&b"ExtGState"[..], b"XObject", b"Pattern", b"Font"] {
            let Some(sub) = self.key(resources, category) else {
                continue;
            };
            if !self.first(&sub, category)? {
                continue;
            }
            for value in self.entries(&sub)? {
                // A state the content sets by `gs`, or that of a shading pattern.
                let state = match category {
                    b"ExtGState" => Some(value),
                    b"Pattern" if value.stream().is_none() => self.key(&value, b"ExtGState"),
                    b"XObject" if !self.is(&value, b"Subtype", b"Form") => None,
                    b"Font" if !self.is(&value, b"Subtype", b"Type3") => None,
                    _ => {
                        self.hold(value)?;
                        None
                    }
                };
                if let Some(state) = state
                    && self.state(&state)?
                {
                    return Some(true);
                }
            }
        }
        Some(false)
    }

    /// A holder of resources, once.
    fn hold(&mut self, holder: Value) -> Option<()> {
        if self.first(&holder, b"Holder")? {
            self.count(holder.dict().map_or(1, Dict::len))?;
            self.holders.push(holder);
        }
        Some(())
    }

    fn state(&mut self, state: &Value) -> Option<bool> {
        if !self.first(state, b"State")? {
            return Some(false);
        }
        self.count(state.dict().map_or(1, Dict::len))?;
        let group = self
            .key(state, b"SMask")
            .and_then(|mask| self.key(&mask, b"G"));
        if let Some(group) = group {
            self.hold(group)?;
        }
        Some([&b"OP"[..], b"op"].into_iter().any(|key| {
            let value = self.key(state, key);
            matches!(
                value.as_ref().and_then(Value::object),
                Some(Object::Bool(true))
            )
        }))
    }

    /// `/AP /N` of an annotation: a stream, or a dictionary of the streams of its states.
    fn appearance(&mut self, annotation: &Value) -> Option<()> {
        let normal = self
            .key(annotation, b"AP")
            .and_then(|appearances| self.key(&appearances, b"N"));
        let Some(normal) = normal else {
            return Some(());
        };
        if normal.stream().is_some() {
            return self.hold(normal);
        }
        if !self.first(&normal, b"AP")? {
            return Some(());
        }
        for state in self.entries(&normal)? {
            if state.stream().is_some() {
                self.hold(state)?;
            }
        }
        Some(())
    }
}
