//! The pages of a document for its linearized save (ISO 32000-2, F.3.7): the page objects, the
//! attributes they inherit and the page the document opens at. The document in memory is not
//! edited.
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_cos::{
    Body, Error, ErrorKind, Inherited, Linear, LinearPage, LinearShared, Name, ObjId, Object,
    Parsed,
};

use crate::document::Document;
use crate::page_tree::{Inheritable, TreeEntry};
use crate::value::{Step, Value};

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

pub(crate) fn pages(doc: &Document) -> Result<Linear, Error> {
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

/// The value of an indirect object where it lies, as every value below; the reader's own limit
/// bounds the chain. Nothing is copied: a name and an array may be the value of any number of keys
/// and nodes.
fn resolved(opening: &Opening<'_>, value: Value) -> Option<Value> {
    let Object::Ref(id) = value.object()? else {
        return Some(value);
    };
    let mut id = *id;
    for _ in 0..31 {
        let parsed = opening.read(id)?;
        match &parsed.body {
            Body::Object(Object::Ref(next)) => id = *next,
            Body::Object(_) => return Some(Value::whole(parsed, id)),
            Body::Stream(_) => return None,
        }
    }
    opening.read(id)?;
    None
}

impl Opening<'_> {
    /// The object `id`, counted.
    fn read(&self, id: ObjId) -> Option<Arc<Parsed>> {
        let parsed = self.doc.get(id).ok()??;
        self.charge(parsed.items + 1)?;
        Some(parsed)
    }

    /// Count `items`; `None`: more than is left, and nothing is.
    fn charge(&self, items: usize) -> Option<()> {
        let left = self.left.get().checked_sub(items);
        self.left.set(left.unwrap_or(0));
        left.map(|_| ())
    }
}

/// The dictionary `value` is or refers to.
fn dict(doc: &Opening<'_>, value: Option<Value>) -> Option<Value> {
    resolved(doc, value?).filter(|value| value.dict().is_some())
}

/// The page of the explicit destination of `/OpenAction`, by itself or in a `GoTo` action, a named
/// one by its name (F.3.7). `None`: another action, or no such page.
fn opens_at(doc: &Opening<'_>, pages: &BTreeMap<ObjId, usize>) -> Option<usize> {
    let catalog = doc.doc.catalog_value();
    let mut destination = resolved(doc, catalog.key(b"OpenAction")?)?;
    if destination.dict().is_some() {
        let kind = resolved(doc, destination.key(b"S")?)?;
        if kind.object().and_then(Object::as_name) != Some(b"GoTo") {
            return None;
        }
        destination = resolved(doc, destination.key(b"D")?)?;
    }
    let named = match destination.object()? {
        Object::Name(name) => {
            let names = dict(doc, catalog.key(b"Dests"))?;
            Some(resolved(doc, names.key(name.as_bytes())?)?)
        }
        Object::Str(name) => {
            let names = dict(doc, catalog.key(b"Names"))?;
            Some(in_name_tree(doc, names.key(b"Dests")?, name)?)
        }
        _ => None,
    };
    destination = named.unwrap_or(destination);
    if destination.dict().is_some() {
        destination = resolved(doc, destination.key(b"D")?)?;
    }
    match destination.object()? {
        Object::Array(items) => match items.first() {
            Some(Object::Ref(id)) => pages.get(id).copied(),
            _ => None,
        },
        _ => None,
    }
}

/// The value of `name` in a name tree (7.9.6): the leaves are read in order, a node once.
///
/// An array of pairs is gone through once, and a key behind a reference is compared once, by the
/// object at the end of its chain. What a repeat would read is counted all the same: the search ends
/// where it ended without this memory.
fn in_name_tree(doc: &Opening<'_>, root: Value, name: &[u8]) -> Option<Value> {
    let mut seen = BTreeSet::new();
    // The keys that are not the name, and the arrays without it, by their place in the object
    // that holds them, with what their keys cost.
    let mut others = BTreeSet::new();
    let mut passed: BTreeMap<(ObjId, Vec<Step>), usize> = BTreeMap::new();
    let mut next = Some(root);
    // The `/Kids` arrays, each with the number of its next item.
    let mut stack: Vec<(Value, usize)> = Vec::new();
    loop {
        let Some(node) = next.take() else {
            let (kids, index) = stack.last_mut()?;
            next = kids.item(*index);
            *index += 1;
            if next.is_none() {
                stack.pop();
            }
            continue;
        };
        if let Some(Object::Ref(id)) = node.object()
            && !seen.insert(*id)
        {
            continue;
        }
        let Some(node) = dict(doc, Some(node)) else {
            continue;
        };
        if let Some(array) = node.key(b"Names").and_then(|names| resolved(doc, names))
            && let Some(Object::Array(pairs)) = array.object()
        {
            let place = (array.holder(), array.path().to_vec());
            if let Some(cost) = passed.get(&place) {
                doc.charge(*cost);
                if doc.left.get() == 0 {
                    return None;
                }
            } else {
                let before = doc.left.get();
                for index in (0..pairs.len() / 2).map(|pair| 2 * pair) {
                    if doc.left.get() == 0 {
                        return None;
                    }
                    let Some(key) = resolved(doc, array.item(index)?) else {
                        continue;
                    };
                    let end = key.id();
                    if end.is_some_and(|end| others.contains(&end)) {
                        continue;
                    }
                    if let Some(Object::Str(key)) = key.object() {
                        #[cfg(test)]
                        crate::steps::copied(key.len());
                        if key == name {
                            return resolved(doc, array.item(index + 1)?);
                        }
                    }
                    others.extend(end);
                }
                passed.insert(place, before - doc.left.get());
            }
        }
        if let Some(kids) = node.key(b"Kids").and_then(|kids| resolved(doc, kids)) {
            stack.push((kids, 0));
        }
    }
}

#[cfg(test)]
mod tests;
