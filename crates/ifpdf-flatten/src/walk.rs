//! Traversal of the objects reachable from a page or an annotation, and the ISO 15930-4 §6.16
//! transparency keys in them (T2): for `ExtGState` — `/CA`, `/ca` not 1, `/BM` neither `Normal`
//! nor `Compatible`, `/SMask` not `/None`; for an image — `/SMask` not `/None`, `SMaskInData` not
//! 0 of a JPX (the key has no meaning for another filter, ISO 32000-2 Table 87); for a form —
//! `/Group` with `/S /Transparency`; for an annotation dictionary — `/CA`, `/ca`, `/BM` (ISO
//! 32000-2 Table 166).
//!
//! The traversal covers the resources (`/ExtGState`, `/XObject`, `/Pattern`, `/Font`) in depth:
//! forms and their resources, patterns (tiling — `/Resources`, shading pattern — `/ExtGState`,
//! Table 75), Type 3 fonts (`/Resources`), the `/Font` font of an ExtGState, `/AP` streams (`/N`,
//! `/R`, `/D`, all states). A soft mask (`/SMask` of an ExtGState, of an image) is not traversed:
//! its key is removed. The same traversal judges 'by presence' the appearance streams that the
//! renderer does not draw (T10): a stream is transparent if the traversal finds at least one edit
//! in it.
//!
//! Every value is read at the end of its references ([`crate::read`]), and an edit stands in the
//! dictionary that names it: the object a reference leads to is not touched, others may use it.
//!
//! An edit is a place (the holder — an indirect object, the path to a direct value in it), a key
//! and a new value; the object is edited in place, the number stays. No recursion: a work queue,
//! each place with a role — once; the limit — elements of dictionaries (and pairs of `/AP` state
//! dictionaries) per document. The 'by presence' judgements of one document share one limit and
//! skip the places already passed by a clean traversal ([`Walker::known`]): a common clean subtree
//! is traversed once. An object by reference is not copied: only what is needed is taken from it.
//! The work bound is that of the field `Limits::walk`.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_model::{Body, Dict, Document, Name, ObjId, Object, Parsed};

use crate::error::{Error, LIMIT, NOT_READY};
use crate::read::{Held, held, readable, set};

/// A path step inside an indirect object: a dictionary key (for a stream — of its dictionary) or an
/// array element number.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Step {
    Key(Vec<u8>),
    Index(usize),
}

/// What lies in a traversal place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Role {
    Resources,
    ExtGState,
    /// An `/XObject` entry: an image or a form by `/Subtype`.
    XObject,
    Form,
    Pattern,
    Font,
    /// An annotation dictionary: `/CA`, `/ca`, `/BM` and the `/AP` streams.
    Annotation,
}

/// An edit of a dictionary key at place `path` of the holder: `Some` — the new value, `None` — the
/// key is removed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    pub(crate) path: Vec<Step>,
    pub(crate) key: &'static [u8],
    pub(crate) value: Option<Object>,
}

struct Item {
    role: Role,
    parsed: Arc<Parsed>,
    holder: ObjId,
    path: Vec<Step>,
}

/// A traversal place: the holder, the path in it, the role.
pub(crate) type Place = (ObjId, Vec<Step>, Role);

/// Traversal with edits.
pub(crate) struct Walker<'d> {
    doc: &'d Document,
    /// The places of this traversal.
    pub(crate) seen: BTreeSet<Place>,
    /// Places whose subtree has already been passed without edits (earlier clean traversals):
    /// skipped.
    pub(crate) known: BTreeSet<Place>,
    queue: Vec<Item>,
    budget: usize,
    spent: usize,
    /// The limit `Limits::walk` — for the refusal text (for 'by presence' judgements `budget` is
    /// its remainder).
    pub(crate) limit: usize,
    /// For a 'by presence' judgement: the traversal ends at the first edit.
    first_only: bool,
    /// Edits by holders; inside — in order of finding.
    pub(crate) changes: BTreeMap<ObjId, Vec<Change>>,
}

/// The number equals 1 (integer or real).
fn is_one(value: &Object) -> bool {
    match value {
        Object::Int(1) => true,
        Object::Real(real) => real.value() == 1.0,
        _ => false,
    }
}

fn is_name(value: &Object, name: &[u8]) -> bool {
    value.as_name() == Some(name)
}

/// The path from the object body; `None` — there is no path. A stream: an empty path is its
/// dictionary.
pub(crate) enum Target<'p> {
    Object(&'p Object),
    Stream(&'p Dict),
}

pub(crate) fn navigate<'p>(parsed: &'p Parsed, path: &[Step]) -> Option<Target<'p>> {
    let mut steps = path.iter();
    let mut current = match &parsed.body {
        Body::Object(object) => object,
        Body::Stream(stream) => match steps.next() {
            None => return Some(Target::Stream(&stream.dict)),
            Some(Step::Key(key)) => stream.dict.get(key)?,
            Some(Step::Index(_)) => return None,
        },
    };
    for step in steps {
        current = match (step, current) {
            (Step::Key(key), Object::Dict(dict)) => dict.get(key)?,
            (Step::Index(index), Object::Array(items)) => items.get(*index)?,
            _ => return None,
        };
    }
    Some(Target::Object(current))
}

impl<'p> Target<'p> {
    pub(crate) fn dict(&self) -> Option<&'p Dict> {
        match self {
            Target::Object(object) => object.as_dict(),
            Target::Stream(dict) => Some(dict),
        }
    }
}

impl<'d> Walker<'d> {
    pub(crate) fn new(doc: &'d Document, budget: usize, first_only: bool) -> Walker<'d> {
        Walker {
            doc,
            seen: BTreeSet::new(),
            known: BTreeSet::new(),
            queue: Vec::new(),
            budget,
            spent: 0,
            limit: budget,
            first_only,
            changes: BTreeMap::new(),
        }
    }

    /// Start of the traversal: the value of `role` at place `path` of object `holder`; with an
    /// empty path the object at the end of the references of `holder`.
    pub(crate) fn root(&mut self, role: Role, holder: ObjId, path: Vec<Step>) -> Result<(), Error> {
        let (holder, parsed) = if path.is_empty() {
            match held(self.doc, Some(&Object::Ref(holder)))? {
                Some(Held::At(id, parsed)) => (id, parsed),
                _ => return Ok(()),
            }
        } else {
            match self.doc.get(holder)? {
                Some(parsed) => (holder, parsed),
                None => return Ok(()),
            }
        };
        let place = (holder, path, role);
        if !self.known.contains(&place) && self.seen.insert(place.clone()) {
            let (holder, path, role) = place;
            self.queue.push(Item {
                role,
                parsed,
                holder,
                path,
            });
        }
        Ok(())
    }

    /// Dictionary elements viewed.
    pub(crate) fn spent(&self) -> usize {
        self.spent
    }

    /// Whether an edit was found.
    pub(crate) fn found(&self) -> bool {
        !self.changes.is_empty()
    }

    /// Traverse everything in the queue.
    pub(crate) fn run(&mut self) -> Result<(), Error> {
        while let Some(item) = self.queue.pop() {
            if self.first_only && self.found() {
                self.queue.clear();
                break;
            }
            self.process(&item)?;
        }
        Ok(())
    }

    fn spend(&mut self, count: usize) -> Result<(), Error> {
        self.spent = self.spent.saturating_add(count);
        if self.spent > self.budget {
            return Err(Error::new(LIMIT, self.exhausted()));
        }
        Ok(())
    }

    /// The refusal text on the limit: which count is exhausted.
    fn exhausted(&self) -> String {
        let what = if self.first_only {
            "'by presence' judgement of appearance streams"
        } else {
            "neutralisation walk"
        };
        format!(
            "{what}: more than {} dictionary items per document (Limits::walk)",
            self.limit
        )
    }

    /// Put into the queue the value `value` lying in `item` at step `step`: a reference — the whole
    /// object, a direct one — a path in the same holder. A missing object — none.
    fn push(&mut self, role: Role, value: &Object, item: &Item, step: Step) -> Result<(), Error> {
        match value {
            Object::Ref(id) => self.root(role, *id, Vec::new()),
            Object::Dict(_) | Object::Array(_) => {
                let mut path = item.path.clone();
                path.push(step);
                let place = (item.holder, path, role);
                if !self.known.contains(&place) && self.seen.insert(place.clone()) {
                    let (_, path, _) = place;
                    self.queue.push(Item {
                        role,
                        parsed: item.parsed.clone(),
                        holder: item.holder,
                        path,
                    });
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn change(&mut self, item: &Item, key: &'static [u8], value: Option<Object>) {
        self.changes.entry(item.holder).or_default().push(Change {
            path: item.path.clone(),
            key,
            value,
        });
    }

    /// The `/Font [font size]` font of a state (Table 57; an array direct or by reference): the
    /// first element without copying the array.
    fn font_of(&self, value: &Object) -> Result<Option<ObjId>, Error> {
        let font = held(self.doc, Some(value))?;
        Ok(match font.as_ref().and_then(Held::object) {
            Some(Object::Array(items)) => items.first().and_then(Object::as_ref_id),
            _ => None,
        })
    }

    /// The `/Group` of a form with `/S /Transparency` (a dictionary direct or by reference): only
    /// `/S`, without copying the dictionary.
    fn transparency_group(&self, value: Option<&Object>) -> Result<bool, Error> {
        let Some(group) = held(self.doc, value)? else {
            return Ok(false);
        };
        let dict = group.dict().or(group.stream().map(|(_, dict)| dict));
        self.is(dict.and_then(|dict| dict.get(b"S")), b"Transparency")
    }

    /// Whether a value is the name `name`; one that cannot be read is not.
    fn is(&self, value: Option<&Object>, name: &[u8]) -> Result<bool, Error> {
        let value = readable(held(self.doc, value))?;
        Ok(value.as_ref().and_then(Held::name) == Some(name))
    }

    /// The last filter of an image is `JPXDecode`.
    fn jpx(&self, dict: &Dict) -> Result<bool, Error> {
        let filter = readable(held(self.doc, dict.get(b"Filter")))?;
        let last = match filter.as_ref().and_then(Held::object) {
            Some(Object::Array(items)) => items.last(),
            filter => filter,
        };
        self.is(last, b"JPXDecode")
    }

    fn process(&mut self, item: &Item) -> Result<(), Error> {
        let parsed = item.parsed.clone();
        let Some(target) = navigate(&parsed, &item.path) else {
            return Ok(());
        };
        let stream = matches!(target, Target::Stream(_));
        let Some(dict) = target.dict() else {
            return Ok(());
        };
        self.spend(dict.len().max(1))?;
        match item.role {
            Role::Resources => {
                for (key, role) in [
                    (&b"ExtGState"[..], Role::ExtGState),
                    (b"XObject", Role::XObject),
                    (b"Pattern", Role::Pattern),
                    (b"Font", Role::Font),
                ] {
                    if let Some(value) = dict.get(key) {
                        self.category(value, item, key, role)?;
                    }
                }
            }
            Role::ExtGState => {
                self.alpha_blend(dict, item)?;
                if self.masked(dict)? {
                    self.change(item, b"SMask", Some(Object::Name(Name::new("None"))));
                }
                // `/Font [font size]` (Table 57): a Type 3 font carries resources.
                if let Some(font) = dict.get(b"Font")
                    && let Some(id) = self.font_of(font)?
                {
                    self.root(Role::Font, id, Vec::new())?;
                }
            }
            Role::XObject if stream => {
                let kind = readable(held(self.doc, dict.get(b"Subtype")))?;
                match kind.as_ref().and_then(Held::name) {
                    Some(b"Image") => {
                        if self.masked(dict)? {
                            self.change(item, b"SMask", None);
                        }
                        let zero = |flag: &Object| *flag == Object::Int(0);
                        if set(self.doc, dict.get(b"SMaskInData"), zero)? && self.jpx(dict)? {
                            self.change(item, b"SMaskInData", Some(Object::Int(0)));
                        }
                    }
                    Some(b"Form") | None => self.form(dict, item)?,
                    Some(_) => {}
                }
            }
            Role::Form if stream => self.form(dict, item)?,
            Role::XObject | Role::Form => {}
            Role::Pattern => {
                let kind = readable(held(self.doc, dict.get(b"PatternType")))?;
                match kind
                    .as_ref()
                    .and_then(Held::object)
                    .and_then(Object::as_int)
                {
                    Some(1) if stream => {
                        if let Some(resources) = dict.get(b"Resources") {
                            self.push(Role::Resources, resources, item, key(b"Resources"))?;
                        }
                    }
                    Some(2) => {
                        if let Some(state) = dict.get(b"ExtGState") {
                            self.push(Role::ExtGState, state, item, key(b"ExtGState"))?;
                        }
                    }
                    _ => {}
                }
            }
            Role::Font => {
                if self.is(dict.get(b"Subtype"), b"Type3")?
                    && let Some(resources) = dict.get(b"Resources")
                {
                    self.push(Role::Resources, resources, item, key(b"Resources"))?;
                }
            }
            Role::Annotation => {
                self.alpha_blend(dict, item)?;
                if let Some(ap) = dict.get(b"AP") {
                    let (streams, viewed) = appearance_streams(self.doc, ap)?;
                    self.spend(viewed)?;
                    for stream in streams {
                        self.root(Role::Form, stream, Vec::new())?;
                    }
                }
            }
        }
        Ok(())
    }

    /// `/CA`, `/ca`, `/BM` of a dictionary (ExtGState, annotation).
    fn alpha_blend(&mut self, dict: &Dict, item: &Item) -> Result<(), Error> {
        for (name, value) in alpha_blend(self.doc, dict)? {
            self.change(item, name, Some(value));
        }
        Ok(())
    }

    /// `/SMask` of a dictionary (ExtGState, image) other than `/None`.
    fn masked(&self, dict: &Dict) -> Result<bool, Error> {
        let none = |mask: &Object| is_name(mask, b"None");
        Ok(set(self.doc, dict.get(b"SMask"), none)?)
    }

    /// A form: `/Group /S /Transparency` is removed, `/Resources` goes into the traversal.
    fn form(&mut self, dict: &Dict, item: &Item) -> Result<(), Error> {
        if self.transparency_group(dict.get(b"Group"))? {
            self.change(item, b"Group", None);
        }
        if let Some(resources) = dict.get(b"Resources") {
            self.push(Role::Resources, resources, item, key(b"Resources"))?;
        }
        Ok(())
    }

    /// A resource category subdictionary: each value goes into the traversal with role `role`.
    fn category(
        &mut self,
        value: &Object,
        item: &Item,
        name: &[u8],
        role: Role,
    ) -> Result<(), Error> {
        let (parsed, holder, path) = match held(self.doc, Some(value))? {
            Some(Held::At(id, parsed)) => (parsed, id, Vec::new()),
            Some(Held::Here(Object::Dict(_))) => {
                let mut path = item.path.clone();
                path.push(key(name));
                (item.parsed.clone(), item.holder, path)
            }
            _ => return Ok(()),
        };
        let Some(Target::Object(Object::Dict(entries))) = navigate(&parsed, &path) else {
            return Ok(());
        };
        self.spend(entries.len())?;
        let sub = Item {
            role,
            parsed: parsed.clone(),
            holder,
            path,
        };
        for (entry, value) in entries.iter() {
            self.push(role, value, &sub, Step::Key(entry.as_bytes().to_vec()))?;
        }
        Ok(())
    }
}

fn key(name: &[u8]) -> Step {
    Step::Key(name.to_vec())
}

/// The keys `/CA`, `/ca`, `/BM` of a dictionary (ExtGState, annotation) that hold transparency, each
/// with its neutral value. A `/BM` array is one whatever its names are.
pub(crate) fn alpha_blend(
    doc: &Document,
    dict: &Dict,
) -> Result<Vec<(&'static [u8], Object)>, Error> {
    const ALPHA: [&[u8]; 2] = [b"CA", b"ca"];
    let mut out = Vec::new();
    for name in ALPHA {
        if set(doc, dict.get(name), is_one)? {
            out.push((name, Object::Int(1)));
        }
    }
    let normal = |blend: &Object| is_name(blend, b"Normal") || is_name(blend, b"Compatible");
    if set(doc, dict.get(b"BM"), normal)? {
        out.push((b"BM", Object::Name(Name::new("Normal"))));
    }
    Ok(out)
}

/// The `/AP` streams (`/N`, `/R`, `/D`; a stream or a state dictionary) in order, without repeats,
/// and the number of elements viewed (the `/AP` dictionary — 1, a state dictionary — its pairs): it
/// goes into the count of the caller's limit. Dictionaries are not copied.
///
pub(crate) fn appearance_streams(
    doc: &Document,
    ap: &Object,
) -> Result<(Vec<ObjId>, usize), Error> {
    let mut out: Vec<ObjId> = Vec::new();
    let mut known: BTreeSet<ObjId> = BTreeSet::new();
    let ap = held(doc, Some(ap))?;
    let Some(dict) = ap.as_ref().and_then(Held::dict) else {
        return Ok((out, 0));
    };
    let mut viewed = 1usize;
    for name in [&b"N"[..], b"R", b"D"] {
        let Some(value) = held(doc, dict.get(name))? else {
            continue;
        };
        let mut push = |value: &Held<'_>| {
            let stream = value.stream().map(|(id, _)| id);
            out.extend(stream.filter(|id| known.insert(*id)));
        };
        push(&value);
        if let Some(states) = value.dict() {
            viewed = viewed.saturating_add(states.len());
            for (_, state) in states.iter() {
                if let Some(state) = held(doc, Some(state))? {
                    push(&state);
                }
            }
        }
    }
    Ok((out, viewed))
}

/// Takes `count` of `left`, the remainder of the elements the searches for places of direct
/// dictionaries may view per document (common to all of them).
fn take(left: &mut usize, count: usize) -> Result<(), Error> {
    *left = left.checked_sub(count).ok_or_else(|| {
        Error::new(
            LIMIT,
            "search for the place of a direct dictionary: items per document limit",
        )
    })?;
    Ok(())
}

/// Whether two dictionaries are equal; those of one length take it of `left` before they are
/// compared.
pub(crate) fn same(dict: &Dict, target: &Dict, left: &mut usize) -> Result<bool, Error> {
    if dict.len() != target.len() {
        return Ok(false);
    }
    take(left, target.len())?;
    Ok(dict == target)
}

/// The path to direct dictionary `target` inside object `holder` (a search by equality, the first
/// in order): the place of a direct dictionary of a page or of resources when the model does not
/// name it. `left` — the remainder of the viewing elements per document (common to all searches);
/// the elements of a value take of it before they are listed.
pub(crate) fn locate(
    doc: &Document,
    holder: ObjId,
    target: &Dict,
    left: &mut usize,
) -> Result<Vec<Step>, Error> {
    let not_found = || {
        Error::new(
            NOT_READY,
            format!(
                "place of a direct dictionary in object {} {} not found",
                holder.num, holder.r#gen
            ),
        )
    };
    let Some(parsed) = doc.get(holder)? else {
        return Err(not_found());
    };
    let mut stack: Vec<(Vec<Step>, &Object)> = Vec::new();
    match &parsed.body {
        Body::Object(object) => {
            take(left, 1)?;
            stack.push((Vec::new(), object));
        }
        Body::Stream(stream) => {
            take(left, stream.dict.len())?;
            for (name, value) in stream.dict.iter() {
                stack.push((vec![Step::Key(name.as_bytes().to_vec())], value));
            }
        }
    }
    while let Some((path, object)) = stack.pop() {
        match object {
            Object::Dict(dict) => {
                if same(dict, target, left)? {
                    return Ok(path);
                }
                take(left, dict.len())?;
                for (name, value) in dict.iter().collect::<Vec<_>>().into_iter().rev() {
                    let mut next = path.clone();
                    next.push(Step::Key(name.as_bytes().to_vec()));
                    stack.push((next, value));
                }
            }
            Object::Array(items) => {
                take(left, items.len())?;
                for (index, value) in items.iter().enumerate().rev() {
                    let mut next = path.clone();
                    next.push(Step::Index(index));
                    stack.push((next, value));
                }
            }
            _ => {}
        }
    }
    Err(not_found())
}

/// Apply the edits to the holder's value: direct values along the path are edited in place, without
/// a copy (key order is kept, `Dict::insert`).
pub(crate) fn apply(put: &mut ifpdf_model::Put, change: &Change) -> bool {
    match put {
        ifpdf_model::Put::Object(object) => apply_object(object, &change.path, change),
        ifpdf_model::Put::Stream { dict, .. } => apply_dict(dict, &change.path, change),
    }
}

fn apply_dict(dict: &mut Dict, path: &[Step], change: &Change) -> bool {
    match path.split_first() {
        None => {
            match &change.value {
                Some(value) => {
                    dict.insert(Name::new(change.key), value.clone());
                }
                None => {
                    dict.remove(change.key);
                }
            }
            true
        }
        Some((Step::Key(name), rest)) => {
            // The value is taken without a copy (for the time of the edit in its place — `null`)
            // and returned to the same place: a copy of an intermediate value per edit would cost k
            // × n.
            if !dict.contains_key(name) {
                return false;
            }
            let key = Name::new(name.clone());
            let Some(mut child) = dict.insert(key.clone(), Object::Null) else {
                return false;
            };
            let done = apply_object(&mut child, rest, change);
            dict.insert(key, child);
            done
        }
        Some((Step::Index(_), _)) => false,
    }
}

fn apply_object(object: &mut Object, path: &[Step], change: &Change) -> bool {
    match (object, path.split_first()) {
        (Object::Dict(dict), _) => apply_dict(dict, path, change),
        (Object::Array(items), Some((Step::Index(index), rest))) => match items.get_mut(*index) {
            Some(child) => apply_object(child, rest, change),
            None => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_model::{Bytes, Limits};

    use super::*;

    /// A comparison costs what it reads: dictionaries as long as the one searched for, different in
    /// the last key alone, take their lengths. Catches: a comparison that costs 1.
    #[test]
    fn a_comparison_takes_the_length_of_the_dictionary() {
        const KEYS: usize = 50;
        const NEAR: usize = 20;
        let dict = |last: usize| {
            let keys: String = (1..KEYS).map(|key| format!("/K{key:02} 0 ")).collect();
            format!("<< {keys} /Last {last} >>")
        };
        let near: String = (1..=NEAR).map(dict).collect();
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 0 /Kids [] >>".to_vec(),
            format!("[{near} {}]", dict(0)).into_bytes(),
        ];
        let file = ifpdf_cos::testing::document(&objects);
        let doc = Document::open(Bytes::from(file), &Limits::default()).expect("opens");
        let holder = ObjId::new(3, 0);
        let parsed = doc.get(holder).expect("read").expect("an object");
        let Some(Target::Object(Object::Dict(target))) = navigate(&parsed, &[Step::Index(NEAR)])
        else {
            panic!("the last item is a dictionary");
        };
        let mut left = 1 << 20;
        let path = locate(&doc, holder, target, &mut left).expect("found");
        assert_eq!(path, [Step::Index(NEAR)]);
        // The array and its items, then each comparison and the entries of those passed.
        assert_eq!(
            (1 << 20) - left,
            1 + (NEAR + 1) + (NEAR + 1) * KEYS + NEAR * KEYS
        );
    }
}
