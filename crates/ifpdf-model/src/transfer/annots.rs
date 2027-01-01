//! The set 'annotations and field nodes of the source' and the actions that a page transfer
//! removes.
//!
//! The set is built once per registry from raw references: the `/Annots` arrays of pages, the
//! descent along the `/Kids` of the `/AcroForm /Fields` tree, the ascent along the `/Parent` of
//! widgets. Broken things (a non-dictionary, a dangling reference, depth) are skipped without an
//! error: errors are only for transferred pages and widgets. The objects of the set are not walked
//! by `walk`, the copies are built by `pages` (annotations) or by the caller's step in the same
//! session, the references to them are led by `Rewriter` by the key (object, k).
//!
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use ifpdf_cos::{Body, Dict, ObjId, Object, Parsed};

use super::elements::Elements;
use crate::document::{Chain, Document};
use crate::value::Value;

/// The R4 set and the source information that `pages` needs. A member is known by the end of its
/// reference chain (ISO 32000-2 §7.3.10).
#[derive(Debug, Default)]
pub(crate) struct Members {
    /// The `/Annots` annotations of all pages, except widgets.
    pub(crate) annots: BTreeSet<ObjId>,
    /// Widgets and field nodes.
    pub(crate) form: BTreeSet<ObjId>,
    /// The source page object → the tree entry.
    pub(crate) page_ids: BTreeMap<ObjId, usize>,
    /// The source's `/StructTreeRoot`.
    pub(crate) structure: bool,
    /// The members that numbers outside the sets lead to, `None` for no member: every answer once
    /// asked for. [`Document::follow`] remembers links only, and objects heavier together than
    /// `Limits::cache_items` would be parsed at every reference to them.
    links: Mutex<BTreeMap<ObjId, Option<Member>>>,
}

/// Which copies a member has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// An annotation, not a widget.
    Annot,
    /// A widget or a field node.
    Form,
}

/// An object of the R4 set: its kind and its number.
pub(crate) type Member = (Kind, ObjId);

impl Members {
    /// An object of the set by its own number.
    pub(crate) fn own(&self, id: ObjId) -> Option<Member> {
        if self.form.contains(&id) {
            Some((Kind::Form, id))
        } else if self.annots.contains(&id) {
            Some((Kind::Annot, id))
        } else {
            None
        }
    }

    /// The member that the reference `id` leads to, whichever link of a chain it names; `source` is
    /// the document of the set. A loop and a read error — no member.
    pub(crate) fn end(&self, source: &Document, id: ObjId) -> Option<Member> {
        if let Some(own) = self.own(id) {
            return Some(own);
        }
        let known = |links: &Mutex<BTreeMap<_, _>>| {
            let links = links.lock().unwrap_or_else(PoisonError::into_inner);
            links.get(&id).copied()
        };
        if let Some(known) = known(&self.links) {
            return known;
        }
        let member = end_of(source, id).and_then(|end| self.own(end));
        let mut links = self.links.lock().unwrap_or_else(PoisonError::into_inner);
        links.insert(id, member);
        member
    }

    /// [`Members::end`] of a reference in a copied value: a link that `Transfer::objects` of the
    /// same registry copied before, in its map `copied`, keeps that copy and is no member.
    pub(crate) fn referred(
        &self,
        source: &Document,
        id: ObjId,
        copied: &BTreeMap<ObjId, ObjId>,
    ) -> Option<Member> {
        match self.own(id) {
            None if copied.contains_key(&id) => None,
            None => self.end(source, id),
            own => own,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The work of the build: objects read, items stepped over, items cloned by `deref`.
    pub(crate) static WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count work of the build (the test hook).
#[cfg_attr(not(test), allow(unused_variables))]
fn work(amount: usize) {
    #[cfg(test)]
    WORK.with(|cell| cell.set(cell.get() + amount));
}

/// The end of the reference chain of `id` (ISO 32000-2 §7.3.10); a chain that loops or an error —
/// `None`: the scan skips broken things (the module rule above), and a transferred page's items
/// are read by `Page::annotations`, which refuses a loop outside the gs reading.
fn end_of(doc: &Document, id: ObjId) -> Option<ObjId> {
    match doc.follow(id).ok()? {
        Chain::End(end) => Some(end),
        Chain::Loop(_) => None,
    }
}

/// The object `id`; a missing one or an error — `None`.
fn read(doc: &Document, id: ObjId) -> Option<Arc<Parsed>> {
    work(1);
    doc.get(id).ok().flatten()
}

/// The object `id` with its number, a reference chain to its end; a missing one or an error —
/// `None`. An object that is no link is read once.
fn resolve(doc: &Document, id: ObjId) -> Option<(ObjId, Arc<Parsed>)> {
    let parsed = read(doc, id)?;
    if !link(&parsed) {
        return Some((id, parsed));
    }
    let end = end_of(doc, id)?;
    Some((end, read(doc, end)?))
}

/// An object whose value is a reference.
pub(crate) fn link(parsed: &Parsed) -> bool {
    matches!(parsed.body, Body::Object(Object::Ref(_)))
}

/// A copy of a value by reference, a reference chain to its end; a missing one or an error —
/// `None`.
pub(crate) fn deref(doc: &Document, object: Option<&Object>) -> Option<Object> {
    match object? {
        Object::Ref(id) => {
            let (_, parsed) = resolve(doc, *id)?;
            work(parsed.items);
            match &parsed.body {
                Body::Object(object) => Some(object.clone()),
                Body::Stream(_) => None,
            }
        }
        other => Some(other.clone()),
    }
}

/// The value of `key` in the dictionary `holder`, a reference chain to its end; no copy.
pub(super) fn behind(doc: &Document, holder: &Value, key: &[u8]) -> Option<Value> {
    let value = holder.key(key)?;
    match value.object() {
        Some(Object::Ref(id)) => resolve(doc, *id).map(|(end, parsed)| Value::whole(parsed, end)),
        _ => Some(value),
    }
}

fn present(dict: &Dict, key: &[u8]) -> bool {
    dict.get(key)
        .is_some_and(|value| !matches!(value, Object::Null))
}

/// The widgets among annotation dictionaries: `/Subtype` is read through references (ISO 32000-2
/// §7.3.10), an object behind it once.
#[derive(Default)]
pub(crate) struct Widgets(BTreeMap<ObjId, bool>);

impl Widgets {
    pub(crate) fn contains(&mut self, doc: &Document, dict: &Dict) -> bool {
        match dict.get(b"Subtype") {
            Some(Object::Ref(id)) => *self.0.entry(*id).or_insert_with(|| {
                resolve(doc, *id).is_some_and(
                    |(_, parsed)| matches!(&parsed.body, Body::Object(object) if is_widget(object)),
                )
            }),
            Some(object) => is_widget(object),
            None => false,
        }
    }
}

/// A `/Subtype` read: the name of a widget.
fn is_widget(subtype: &Object) -> bool {
    subtype.as_name() == Some(WIDGET)
}

/// The `/Subtype` of a field widget (Table 171).
pub(crate) const WIDGET: &[u8] = b"Widget";

/// What a number led the build to, in 16 bytes: there is one for each annotation and field of the
/// file.
#[derive(Clone, Copy, Default)]
struct Seen {
    parent: u32,
    at: u32,
    parent_gen: u16,
    at_gen: u16,
    what: What,
    widget: bool,
    /// The descent was here.
    visited: bool,
    /// In [`Members::annots`] and in [`Members::form`]: the sets are made at the end, full.
    annot: bool,
    form: bool,
}

/// What a [`Seen`] object is.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum What {
    /// No dictionary.
    #[default]
    Other,
    /// A reference; the end of its chain is at `at`.
    Link,
    /// A dictionary without `/Kids`.
    Leaf,
    /// A dictionary with an array of `/Kids` in itself.
    Kids,
    /// A dictionary whose `/Kids` is the reference at `at`.
    KidsAt,
}

impl Seen {
    fn at(mut self, id: ObjId) -> Seen {
        (self.at, self.at_gen) = (id.num, id.r#gen);
        self
    }

    fn end(self) -> ObjId {
        ObjId::new(self.at, self.at_gen)
    }

    /// The `/Parent`; object 0 is none (ISO 32000-2 §7.5.4: it is always free).
    fn parent(self) -> Option<ObjId> {
        (self.parent != 0).then(|| ObjId::new(self.parent, self.parent_gen))
    }
}

/// The reads of a build: each object once.
struct Scan<'s> {
    source: &'s Document,
    /// One entry an object: a hash table is one block of memory, which goes back whole after the
    /// build; nothing depends on its order.
    seen: HashMap<ObjId, Seen>,
    widgets: Widgets,
}

/// Indirect arrays that a walk entered, by every number that led to them.
type Entered = BTreeSet<ObjId>;

impl Scan<'_> {
    /// The dictionary that `id` leads to: its number, what the build needs of it and, if it was
    /// read just now, the object.
    fn node(&mut self, id: ObjId) -> Option<(ObjId, Seen, Option<Arc<Parsed>>)> {
        let mut end = id;
        if !self.seen.contains_key(&end) {
            let mut parsed = read(self.source, id);
            if parsed.as_deref().is_some_and(link) {
                end = end_of(self.source, id).unwrap_or(id);
                let link = Seen {
                    what: What::Link,
                    ..Seen::default()
                };
                self.seen.insert(id, link.at(end));
                parsed = match self.seen.contains_key(&end) {
                    true => None,
                    false => read(self.source, end),
                };
            }
            if !self.seen.contains_key(&end) {
                let node = parsed.as_deref().map(|parsed| self.look(parsed));
                let node = node.unwrap_or_default();
                self.seen.insert(end, node);
                return (node.what != What::Other).then_some((end, node, parsed));
            }
        }
        let mut node = *self.seen.get(&end)?;
        if node.what == What::Link {
            end = node.end();
            node = *self.seen.get(&end)?;
        }
        (!matches!(node.what, What::Other | What::Link)).then_some((end, node, None))
    }

    /// Mark the visit of the descent; whether it is the first.
    fn visit(&mut self, id: ObjId) -> bool {
        self.seen
            .get_mut(&id)
            .is_some_and(|node| !std::mem::replace(&mut node.visited, true))
    }

    /// Put an object into a set; whether it was not there.
    fn join(&mut self, id: ObjId, kind: Kind) -> bool {
        self.seen.get_mut(&id).is_some_and(|node| {
            let mark = match kind {
                Kind::Annot => &mut node.annot,
                Kind::Form => &mut node.form,
            };
            !std::mem::replace(mark, true)
        })
    }

    /// What the build needs of an object.
    fn look(&mut self, parsed: &Parsed) -> Seen {
        let Body::Object(Object::Dict(dict)) = &parsed.body else {
            return Seen::default();
        };
        let parent = dict.get(b"Parent").and_then(Object::as_ref_id);
        let node = Seen {
            parent: parent.map_or(0, |id| id.num),
            parent_gen: parent.map_or(0, |id| id.r#gen),
            what: What::Leaf,
            widget: self.widgets.contains(self.source, dict),
            ..Seen::default()
        };
        match dict.get(b"Kids") {
            Some(Object::Ref(id)) => Seen {
                what: What::KidsAt,
                ..node.at(*id)
            },
            Some(Object::Array(_)) => Seen {
                what: What::Kids,
                ..node
            },
            _ => node,
        }
    }

    /// The array under `key` of the dictionary `holder`; one by reference only the first time.
    fn list(&self, entered: &mut Entered, holder: &Value, key: &[u8]) -> Option<Value> {
        match holder.dict()?.get(key)? {
            Object::Ref(id) => self.enter(entered, *id),
            Object::Array(_) => holder.key(key),
            _ => None,
        }
    }

    /// The array that `id` leads to, the first time.
    fn enter(&self, entered: &mut Entered, id: ObjId) -> Option<Value> {
        if !entered.insert(id) {
            return None;
        }
        let (end, parsed) = resolve(self.source, id)?;
        if end != id && !entered.insert(end) {
            return None;
        }
        let value = Value::whole(parsed, end);
        matches!(value.object(), Some(Object::Array(_))).then_some(value)
    }

    /// The `/Kids` array of the node `id` to descend into.
    fn kids(
        &self,
        entered: &mut Entered,
        id: ObjId,
        node: Seen,
        parsed: Option<Arc<Parsed>>,
    ) -> Option<Value> {
        match node.what {
            What::KidsAt => self.enter(entered, node.end()),
            What::Kids => {
                let parsed = parsed.or_else(|| read(self.source, id))?;
                Value::whole(parsed, id).key(b"Kids")
            }
            _ => None,
        }
    }
}

/// The items of an array value from `at`.
fn items(list: &Value, at: usize) -> &[Object] {
    match list.object() {
        Some(Object::Array(items)) => items.get(at..).unwrap_or_default(),
        _ => &[],
    }
}

impl Members {
    /// The build: without recursion, linear in the length of the file. An object is read once, and
    /// an array behind a reference is entered once by the walk of `/Annots` and once by the
    /// descent, for one array may be `/Annots` and `/Fields`; a direct one belongs to its
    /// dictionary.
    pub(crate) fn build(source: &Document) -> Members {
        let mut members = Members::default();
        let mut scan = Scan {
            source,
            seen: HashMap::new(),
            widgets: Widgets::default(),
        };
        let mut widgets = Vec::new();
        let mut records = BTreeSet::new();
        let mut entered = Entered::new();
        for number in 1..=source.page_count() {
            let Some(entry) = source.tree.pages.get(number - 1) else {
                continue;
            };
            if let Some(id) = source.tree.records.get(entry.record).and_then(|r| r.id()) {
                members.page_ids.entry(id).or_insert(entry.record);
            }
            if !records.insert(entry.record) {
                continue;
            }
            let Some(Ok(page)) = source.page(number) else {
                continue;
            };
            let Some(list) = scan.list(&mut entered, page.value(), b"Annots") else {
                continue;
            };
            for item in items(&list, 0) {
                work(1);
                let Some((id, node, _)) = item.as_ref_id().and_then(|id| scan.node(id)) else {
                    continue;
                };
                if !node.widget {
                    scan.join(id, Kind::Annot);
                } else if scan.join(id, Kind::Form) {
                    widgets.push(id);
                }
            }
        }
        let catalog = source.catalog_value();
        members.structure = source.catalog().contains_key(b"StructTreeRoot");
        // The descent along `/Kids` from `/Fields`: the arrays entered and the next item of each.
        let mut entered = Entered::new();
        let mut frames: Vec<(Value, usize)> = behind(source, catalog, b"AcroForm")
            .filter(|form| matches!(form.object(), Some(Object::Dict(_))))
            .and_then(|form| scan.list(&mut entered, &form, b"Fields"))
            .map(|fields| (fields, 0))
            .into_iter()
            .collect();
        while let Some((list, next)) = frames.last_mut() {
            let mut inner = None;
            for item in items(list, *next) {
                work(1);
                *next += 1;
                let Some((id, node, parsed)) = item.as_ref_id().and_then(|id| scan.node(id)) else {
                    continue;
                };
                if !scan.visit(id) {
                    continue;
                }
                scan.join(id, Kind::Form);
                inner = scan.kids(&mut entered, id, node, parsed);
                if inner.is_some() {
                    break;
                }
            }
            match inner {
                Some(kids) => frames.push((kids, 0)),
                None => {
                    frames.pop();
                }
            }
        }
        // The ascent along the `/Parent` of widgets: nodes outside `/Fields` (orphans) are in the
        // set too.
        let mut climbed = BTreeSet::new();
        for widget in widgets {
            let mut current = scan.node(widget);
            let mut level = 0usize;
            while let Some(parent) = current.and_then(|(_, node, _)| node.parent()) {
                level += 1;
                if level > source.limits.depth {
                    break;
                }
                current = scan.node(parent);
                let Some((id, ..)) = current else {
                    break;
                };
                if !climbed.insert(id) {
                    break;
                }
                scan.join(id, Kind::Form);
            }
        }
        drop((climbed, entered));
        let of = |is: fn(&Seen) -> bool| {
            let nodes = scan.seen.iter().filter(|(_, node)| is(node));
            nodes.map(|(id, _)| *id).collect()
        };
        members.annots = of(|node| node.annot);
        members.form = of(|node| node.form);
        members
    }
}

/// Why an action is removed whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Death {
    /// `GoTo` without a destination: the count `page_refs`.
    Page,
    /// A required key is a reference to an annotation or a field without a copy: `annot_refs`.
    Annot,
    /// `Thread` with a reference to an article: `document_refs`.
    Document,
}

/// The action type of a dictionary: `/S` from the known ones that the rules remove or fix.
pub(crate) fn action(dict: &Dict) -> Option<&[u8]> {
    let kind = dict.get(b"S").and_then(Object::as_name)?;
    matches!(
        kind,
        b"GoTo" | b"Thread" | b"Hide" | b"GoTo3DView" | b"Movie" | b"Rendition" | b"JavaScript"
    )
    .then_some(kind)
}

/// Whether an action is removed whole: `member(id)` — `Some(whether there is a copy)` for an object
/// of the set, `None` — not an object of the set; `gone(id)` — a reference to a page without a
/// copy. A destination on a structure element is one on its page.
pub(crate) fn dead(
    dict: &Dict,
    elements: &Elements<'_>,
    member: &dyn Fn(ObjId) -> Option<bool>,
    gone: &dyn Fn(ObjId) -> bool,
) -> Option<Death> {
    let missing =
        |key: &[u8]| dict.get(key).and_then(Object::as_ref_id).and_then(member) == Some(false);
    match action(dict)? {
        b"GoTo" => {
            let value = dict.get(b"D")?;
            let own = elements.destination(value);
            match own.as_ref().unwrap_or(value) {
                Object::Array(items)
                    if items.iter().any(|item| item.as_ref_id().is_some_and(gone)) =>
                {
                    Some(Death::Page)
                }
                _ => None,
            }
        }
        b"Thread" => matches!(dict.get(b"D"), Some(Object::Ref(_))).then_some(Death::Document),
        // `T` is required (Table 210): an array all of whose items were removed is like a single
        // reference without a copy.
        b"Hide" => match dict.get(b"T") {
            Some(Object::Array(items)) => (!items.is_empty()
                && items
                    .iter()
                    .all(|item| item.as_ref_id().and_then(member) == Some(false)))
            .then_some(Death::Annot),
            _ => missing(b"T").then_some(Death::Annot),
        },
        b"GoTo3DView" => missing(b"TA").then_some(Death::Annot),
        b"Movie" => (missing(b"Annotation") && !present(dict, b"T")).then_some(Death::Annot),
        b"Rendition" => (missing(b"AN")
            && dict
                .get(b"OP")
                .and_then(Object::as_int)
                .is_some_and(|op| (0..=4).contains(&op)))
        .then_some(Death::Annot),
        _ => None,
    }
}

/// A key removed without a walk (R5): `/SD` of `GoTo`, `/B` by reference of `Thread`.
pub(crate) fn document_key(dict: &Dict, key: &[u8], value: &Object) -> bool {
    match action(dict) {
        Some(b"GoTo") => key == b"SD",
        Some(b"Thread") => key == b"B" && matches!(value, Object::Ref(_)),
        _ => false,
    }
}

/// The references of a direct value for the walk of the `pages` mode: without the removable actions
/// and keys.
pub(crate) fn collect_live(
    object: &Object,
    elements: &Elements<'_>,
    out: &mut Vec<ObjId>,
    member: &dyn Fn(ObjId) -> Option<bool>,
    gone: &dyn Fn(ObjId) -> bool,
) {
    // The value itself is a removable action (`/A`, `/PA` of a dictionary): its subgraph is not
    // walked, as for removable items of arrays and dictionary values below (R5, R12).
    if let Object::Dict(dict) = object
        && dead(dict, elements, member, gone).is_some()
    {
        return;
    }
    enum Step<'o> {
        Value(&'o Object),
        /// The references of a destination array that is not in the value.
        Refs(Vec<ObjId>),
    }
    // Without recursion: the value depth is limited by the parse, but the stack is explicit.
    let mut stack = vec![Step::Value(object)];
    while let Some(step) = stack.pop() {
        let object = match step {
            Step::Value(object) => object,
            Step::Refs(refs) => {
                out.extend(refs);
                continue;
            }
        };
        match object {
            Object::Ref(id) => out.push(*id),
            Object::Array(items) => {
                for item in items.iter().rev() {
                    if let Object::Dict(dict) = item
                        && dead(dict, elements, member, gone).is_some()
                    {
                        continue;
                    }
                    stack.push(Step::Value(item));
                }
            }
            Object::Dict(dict) => {
                let mut items = Vec::new();
                for (key, value) in dict.iter() {
                    if document_key(dict, key.as_bytes(), value) {
                        continue;
                    }
                    if let Object::Dict(inner) = value
                        && dead(inner, elements, member, gone).is_some()
                    {
                        continue;
                    }
                    items.push(match elements.entry(dict, key.as_bytes(), value) {
                        Some(own) => {
                            let mut refs = Vec::new();
                            collect_live(&own, elements, &mut refs, member, gone);
                            Step::Refs(refs)
                        }
                        None => Step::Value(value),
                    });
                }
                stack.extend(items.into_iter().rev());
            }
            _ => {}
        }
    }
}
