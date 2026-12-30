//! The pages of a document for its linearized save (ISO 32000-2, F.3.7): the page objects, the
//! attributes they inherit and the page the document opens at. The document in memory is not
//! edited.
use std::cell::Cell;
use std::collections::BTreeMap;

use ifpdf_cos::{
    Body, Dict, Error, ErrorKind, Inherited, Linear, LinearPage, LinearShared, Name, ObjId, Object,
};

use crate::document::Document;
use crate::page_tree::{Inheritable, TreeEntry};

const ATTRIBUTES: [Inheritable; 4] = [
    Inheritable::Resources,
    Inheritable::MediaBox,
    Inheritable::CropBox,
    Inheritable::Rotate,
];

/// The plan, or why the document cannot be linearized.
pub(crate) fn plan(doc: &Document) -> Result<Result<Linear, String>, Error> {
    match pages(doc) {
        Ok(linear) => Ok(Ok(linear)),
        // A page that stands in the tree more than once or is direct in `/Kids`.
        Err(error) if error.kind == ErrorKind::Unsupported => Ok(Err(error.message)),
        Err(error) => Err(error),
    }
}

fn pages(doc: &Document) -> Result<Linear, Error> {
    let tree = doc.page_tree();
    let mut linear = Linear::default();
    // The values by their nodes: each is read once, however many pages take it.
    let mut known: BTreeMap<(TreeEntry, &str), Option<Inherited>> = BTreeMap::new();
    let mut numbers = BTreeMap::new();
    for number in 1..=doc.page_count() {
        let (leaf, id) = tree.page(number)?;
        let mut inherited = Vec::new();
        for key in ATTRIBUTES {
            let Some(holder) = tree.source(leaf, key).filter(|holder| *holder != leaf) else {
                continue;
            };
            let value = match known.get(&(holder, key.name())) {
                Some(value) => value.clone(),
                None => {
                    let value = tree.value(holder, key)?.map(|value| {
                        if small(&value) {
                            return Inherited::Value(value);
                        }
                        linear.shared.push(LinearShared {
                            node: tree.node_id(holder).ok(),
                            key: Name::new(key.name()),
                            value,
                        });
                        Inherited::Shared(linear.shared.len() - 1)
                    });
                    known.insert((holder, key.name()), value.clone());
                    value
                }
            };
            inherited.extend(value.map(|value| (Name::new(key.name()), value)));
        }
        numbers.insert(id, number - 1);
        linear.pages.push(LinearPage { id, inherited });
    }
    let opening = Opening {
        doc,
        left: Cell::new(doc.store().limits().open_items),
    };
    linear.first = opens_at(&opening, &numbers).unwrap_or(0);
    Ok(linear)
}

/// A value each page may repeat: a box, a rotation, a reference. Any other is written once and
/// referred to, so the output does not grow as pages times the length of a value.
fn small(value: &Object) -> bool {
    let atom = |value: &Object| match value {
        Object::Null | Object::Bool(_) | Object::Int(_) | Object::Ref(_) => true,
        Object::Real(real) => real.lexeme().len() <= 32,
        _ => false,
    };
    match value {
        Object::Array(items) => items.len() <= 4 && items.iter().all(atom),
        value => atom(value),
    }
}

/// The document while the page it opens at is looked for. The items of every object read are
/// counted, a repeat included: names and nodes may all lead to one large object. Past
/// [`ifpdf_cos::Limits::open_items`] no page is found, and the file begins with the first.
struct Opening<'a> {
    doc: &'a Document,
    left: Cell<usize>,
}

/// The value of an indirect object; the reader's own limit bounds the chain.
fn resolved(opening: &Opening<'_>, value: &Object) -> Option<Object> {
    let mut value = value.clone();
    for _ in 0..32 {
        let Object::Ref(id) = value else {
            return Some(value);
        };
        let parsed = opening.doc.get(id).ok()??;
        let left = opening.left.get().checked_sub(parsed.items + 1);
        opening.left.set(left.unwrap_or(0));
        left?;
        value = match &parsed.body {
            Body::Object(object) => object.clone(),
            Body::Stream(_) => return None,
        };
    }
    None
}

fn dict(doc: &Opening<'_>, value: Option<&Object>) -> Option<Dict> {
    match resolved(doc, value?)? {
        Object::Dict(dict) => Some(dict),
        _ => None,
    }
}

/// The page of the explicit destination of `/OpenAction`, by itself or in a `GoTo` action, a named
/// one by its name (F.3.7). `None`: another action, or no such page.
fn opens_at(doc: &Opening<'_>, pages: &BTreeMap<ObjId, usize>) -> Option<usize> {
    let catalog = doc.doc.catalog();
    let mut destination = resolved(doc, catalog.get(b"OpenAction")?)?;
    if let Object::Dict(action) = &destination {
        let kind = resolved(doc, action.get(b"S")?)?;
        if kind.as_name() != Some(b"GoTo") {
            return None;
        }
        destination = resolved(doc, action.get(b"D")?)?;
    }
    let named = match &destination {
        Object::Name(name) => {
            let names = dict(doc, catalog.get(b"Dests"))?;
            Some(resolved(doc, names.get(name.as_bytes())?)?)
        }
        Object::Str(name) => {
            let names = dict(doc, catalog.get(b"Names"))?;
            Some(in_name_tree(doc, names.get(b"Dests")?, name)?)
        }
        _ => None,
    };
    destination = named.unwrap_or(destination);
    if let Object::Dict(holder) = &destination {
        destination = resolved(doc, holder.get(b"D")?)?;
    }
    match destination {
        Object::Array(items) => match items.first() {
            Some(Object::Ref(id)) => pages.get(id).copied(),
            _ => None,
        },
        _ => None,
    }
}

/// The value of `name` in a name tree (7.9.6): the leaves are read in order, a node once.
fn in_name_tree(doc: &Opening<'_>, root: &Object, name: &[u8]) -> Option<Object> {
    let mut seen = std::collections::BTreeSet::new();
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        if let Object::Ref(id) = node
            && !seen.insert(id)
        {
            continue;
        }
        let Some(node) = dict(doc, Some(&node)) else {
            continue;
        };
        if let Some(Object::Array(pairs)) =
            node.get(b"Names").and_then(|names| resolved(doc, names))
        {
            for [key, value] in pairs.as_chunks::<2>().0 {
                if doc.left.get() == 0 {
                    return None;
                }
                if matches!(resolved(doc, key), Some(Object::Str(key)) if key == name) {
                    return resolved(doc, value);
                }
            }
        }
        if let Some(Object::Array(mut kids)) =
            node.get(b"Kids").and_then(|kids| resolved(doc, kids))
        {
            kids.reverse();
            stack.append(&mut kids);
        }
    }
    None
}
