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
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::{Body, Dict, Error, ErrorKind, ObjId, Object};

use crate::document::{Chain, Document};

/// The R4 set and the source information that `pages` needs.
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
}

impl Members {
    pub(crate) fn contains(&self, id: &ObjId) -> bool {
        self.form.contains(id) || self.annots.contains(id)
    }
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

/// A value by reference, a reference chain to its end; a missing one or an error — `None`.
pub(crate) fn deref(doc: &Document, object: Option<&Object>) -> Option<Object> {
    match object? {
        Object::Ref(id) => match doc.get(end_of(doc, *id)?).ok().flatten()?.body.clone() {
            Body::Object(object) => Some(object),
            Body::Stream(_) => None,
        },
        other => Some(other.clone()),
    }
}

/// The dictionary of an indirect object `id`, a reference chain to its end; not a dictionary or
/// none — `None`.
pub(crate) fn dict_of(doc: &Document, id: ObjId) -> Option<Dict> {
    match &doc.get(end_of(doc, id)?).ok().flatten()?.body {
        Body::Object(Object::Dict(dict)) => Some(dict.clone()),
        _ => None,
    }
}

/// The references of an array (direct or by reference); not an array — empty.
pub(crate) fn refs_of(doc: &Document, object: Option<&Object>) -> Vec<ObjId> {
    match deref(doc, object) {
        Some(Object::Array(items)) => items.iter().filter_map(Object::as_ref_id).collect(),
        _ => Vec::new(),
    }
}

fn present(dict: &Dict, key: &[u8]) -> bool {
    dict.get(key)
        .is_some_and(|value| !matches!(value, Object::Null))
}

pub(crate) fn is_widget(dict: &Dict) -> bool {
    dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Widget")
}

fn limit(count: usize, limits: usize) -> Result<(), Error> {
    if count > limits {
        return Err(Error::new(
            ErrorKind::Limit,
            format!(
                "transfer: annotations and field nodes of the source exceed the limit {limits}"
            ),
        ));
    }
    Ok(())
}

impl Members {
    /// The build: without recursion, with a set of visited ones; more than `limits.entries` items
    /// — `Limit`; the references of `/Annots` are counted with repeats, so their bound follows
    /// the live objects, four times: pages may share one array.
    pub(crate) fn build(source: &Document) -> Result<Members, Error> {
        let limits = source.limits;
        let mut members = Members::default();
        let bound = crate::tree::repeats_bound(&limits, source.store.live().saturating_mul(4));
        let mut seen = 0usize;
        let mut widgets = Vec::new();
        let mut records = BTreeSet::new();
        // Each number is read once, whatever the count of references to it.
        let mut read = BTreeSet::new();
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
            for id in refs_of(source, page.dict().get(b"Annots")) {
                seen += 1;
                limit(seen, bound)?;
                if !read.insert(id) {
                    continue;
                }
                let Some(dict) = dict_of(source, id) else {
                    continue;
                };
                if is_widget(&dict) {
                    members.form.insert(id);
                    widgets.push(id);
                } else {
                    members.annots.insert(id);
                }
            }
        }
        let catalog = source.catalog();
        members.structure = catalog.contains_key(b"StructTreeRoot");
        if let Some(Object::Dict(acroform)) = deref(source, catalog.get(b"AcroForm")) {
            // The descent along `/Kids` from `/Fields`.
            let mut visited = BTreeSet::new();
            let mut stack = refs_of(source, acroform.get(b"Fields"));
            stack.reverse();
            while let Some(id) = stack.pop() {
                if !visited.insert(id) {
                    continue;
                }
                seen += 1;
                limit(seen, limits.entries)?;
                let Some(dict) = dict_of(source, id) else {
                    continue;
                };
                members.form.insert(id);
                stack.extend(refs_of(source, dict.get(b"Kids")).into_iter().rev());
            }
        }
        // The ascent along the `/Parent` of widgets: nodes outside `/Fields` (orphans) are in the
        // set too.
        let mut climbed = BTreeSet::new();
        for widget in widgets {
            let mut current = widget;
            let mut level = 0usize;
            while let Some(dict) = dict_of(source, current) {
                let Some(parent) = dict.get(b"Parent").and_then(Object::as_ref_id) else {
                    break;
                };
                level += 1;
                if level > limits.depth || !climbed.insert(parent) {
                    break;
                }
                if dict_of(source, parent).is_none() {
                    break;
                }
                seen += 1;
                limit(seen, limits.entries)?;
                members.form.insert(parent);
                current = parent;
            }
        }
        Ok(members)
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
/// copy.
pub(crate) fn dead(
    dict: &Dict,
    member: &dyn Fn(ObjId) -> Option<bool>,
    gone: &dyn Fn(ObjId) -> bool,
) -> Option<Death> {
    let missing =
        |key: &[u8]| dict.get(key).and_then(Object::as_ref_id).and_then(member) == Some(false);
    match action(dict)? {
        b"GoTo" => match dict.get(b"D") {
            Some(Object::Array(items))
                if items.iter().any(|item| item.as_ref_id().is_some_and(gone)) =>
            {
                Some(Death::Page)
            }
            _ => None,
        },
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
    out: &mut Vec<ObjId>,
    member: &dyn Fn(ObjId) -> Option<bool>,
    gone: &dyn Fn(ObjId) -> bool,
) {
    // The value itself is a removable action (`/A`, `/PA` of a dictionary): its subgraph is not
    // walked, as for removable items of arrays and dictionary values below (R5, R12).
    if let Object::Dict(dict) = object
        && dead(dict, member, gone).is_some()
    {
        return;
    }
    // Without recursion: the value depth is limited by the parse, but the stack is explicit.
    let mut stack = vec![object];
    while let Some(object) = stack.pop() {
        match object {
            Object::Ref(id) => out.push(*id),
            Object::Array(items) => {
                for item in items.iter().rev() {
                    if let Object::Dict(dict) = item
                        && dead(dict, member, gone).is_some()
                    {
                        continue;
                    }
                    stack.push(item);
                }
            }
            Object::Dict(dict) => {
                let mut items = Vec::new();
                for (key, value) in dict.iter() {
                    if document_key(dict, key.as_bytes(), value) {
                        continue;
                    }
                    if let Object::Dict(inner) = value
                        && dead(inner, member, gone).is_some()
                    {
                        continue;
                    }
                    items.push(value);
                }
                stack.extend(items.into_iter().rev());
            }
            _ => {}
        }
    }
}
