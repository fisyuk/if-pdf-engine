//! Name and number trees (ISO 32000-2 §7.9.6, §7.9.7) read once a node and written anew; the
//! destinations of an input by name (§12.3.2.4).
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_model::{Batch, Body, Chain, Dict, Document, Error, Name, ObjId, Object, Put, Store};

/// Entries of a leaf, and kids of a node, of a tree written here.
const FANOUT: usize = 64;

/// Array items and dictionary entries that a test sees cloned or compared (D13).
#[cfg(test)]
pub(crate) mod steps {
    use std::cell::Cell;

    thread_local!(static COUNT: Cell<usize> = const { Cell::new(0) });

    pub(crate) fn add(n: usize) {
        COUNT.set(COUNT.get() + n);
    }

    /// The items of `value` are cloned.
    pub(crate) fn cloned(value: &super::Object) {
        add(match value {
            super::Object::Array(items) => items.len(),
            super::Object::Dict(dict) => dict.iter().count(),
            _ => 0,
        });
    }

    /// The bytes of the name or the string `value` are cloned or looked up.
    pub(crate) fn bytes(value: &super::Object) {
        add(match value {
            super::Object::Name(name) => name.as_bytes().len(),
            super::Object::Str(string) => string.len(),
            _ => 0,
        });
    }

    /// The count since the last call.
    pub(crate) fn take() -> usize {
        COUNT.replace(0)
    }
}

/// The value `object` is or refers to; `null`, a stream, a loop and a missing object give none.
pub(crate) fn deref(doc: &Document, object: Option<&Object>) -> Result<Option<Object>, Error> {
    let read = |value: &Object| {
        #[cfg(test)]
        steps::cloned(value);
        (!matches!(value, Object::Null)).then(|| value.clone())
    };
    Ok(look(doc, object, read)?.flatten())
}

/// The dictionary `object` is or refers to; another value is not cloned.
pub(crate) fn dict(doc: &Document, object: Option<&Object>) -> Result<Option<Dict>, Error> {
    let read = |value: &Object| {
        #[cfg(test)]
        steps::add(value.as_dict().map_or(0, Dict::len));
        value.as_dict().cloned()
    };
    Ok(look(doc, object, read)?.flatten())
}

/// The items of the array `object` is or refers to, none for another value; `None`: its object is
/// in `seen` already, and nothing is cloned (D13).
pub(crate) fn once(
    doc: &Document,
    object: Option<&Object>,
    seen: &mut BTreeSet<ObjId>,
) -> Result<Option<Vec<Object>>, Error> {
    let at = object.map(|object| end(doc, object)).transpose()?.flatten();
    if at.is_some_and(|id| !seen.insert(id)) {
        return Ok(None);
    }
    let read = |value: &Object| match value {
        Object::Array(items) => {
            #[cfg(test)]
            steps::add(items.len());
            items.clone()
        }
        _ => Vec::new(),
    };
    Ok(Some(look(doc, object, read)?.unwrap_or_default()))
}

/// The entries of a tree in the order of the walk.
#[derive(Debug, Default)]
pub(crate) struct Leaves {
    pub pairs: Vec<(Object, Object)>,
    /// Something is met twice, or does not read: it is left out.
    pub broken: bool,
    /// The first read error of what is left out.
    pub error: Option<Error>,
    /// The indirect objects opened, for the bound of D13.
    #[cfg(test)]
    pub steps: usize,
}

impl Leaves {
    /// The value of `object`, if it is met for the first time and reads.
    fn open(
        &mut self,
        doc: &Document,
        object: Option<&Object>,
        seen: &mut BTreeSet<ObjId>,
    ) -> Option<Object> {
        // The end of the chain is looked up before the read: an array many nodes share by
        // different references is opened once.
        if let Some(Object::Ref(id)) = object {
            match doc.follow(*id) {
                Ok(Chain::End(end)) if seen.insert(end) => {}
                Ok(_) => {
                    self.broken = true;
                    return None;
                }
                Err(e) => {
                    self.fail(e);
                    return None;
                }
            }
            #[cfg(test)]
            {
                self.steps += 1;
            }
        }
        match deref(doc, object) {
            Ok(value) => value,
            Err(e) => {
                self.fail(e);
                None
            }
        }
    }

    fn fail(&mut self, e: Error) {
        self.broken = true;
        self.error.get_or_insert(e);
    }
}

/// The entries of the tree `root`: leaves `key` (`/Names`, `/Nums`), nodes `/Kids`. An explicit
/// stack; each indirect node and array is opened once.
pub(crate) fn leaves(doc: &Document, root: Option<Object>, key: &[u8]) -> Leaves {
    let mut out = Leaves::default();
    let mut seen = BTreeSet::new();
    let mut stack: Vec<Object> = root.into_iter().collect();
    while let Some(node) = stack.pop() {
        let Some(Object::Dict(node)) = out.open(doc, Some(&node), &mut seen) else {
            continue;
        };
        if let Some(Object::Array(items)) = out.open(doc, node.get(key), &mut seen) {
            let mut items = items.into_iter();
            while let (Some(k), Some(v)) = (items.next(), items.next()) {
                out.pairs.push((k, v));
            }
        }
        if let Some(Object::Array(kids)) = out.open(doc, node.get(b"Kids"), &mut seen) {
            stack.extend(kids.into_iter().rev());
        }
    }
    out
}

/// The tree under `key` of the catalog `/Names`; nothing of it if `/Names` does not read.
pub(crate) fn named(doc: &Document, key: &[u8]) -> Leaves {
    match dict(doc, doc.catalog().get(b"Names")) {
        Ok(all) => leaves(doc, all.and_then(|d| d.get(key).cloned()), b"Names"),
        Err(e) => {
            let mut out = Leaves::default();
            out.fail(e);
            out
        }
    }
}

/// The string keys of a name tree with their values; of a repeated key the first.
pub(crate) fn strings(pairs: Vec<(Object, Object)>) -> BTreeMap<Vec<u8>, Object> {
    let mut map = BTreeMap::new();
    for (key, value) in pairs {
        if let Object::Str(key) = key {
            map.entry(key).or_insert(value);
        }
    }
    map
}

/// Write the tree of `pairs`, sorted by the caller: leaves of at most [`FANOUT`] entries with
/// `/Limits`, none in the root (Tables 36 and 37). The result is the root dictionary.
pub(crate) fn write(
    batch: &mut Batch<'_>,
    key: &str,
    pairs: Vec<(Object, Object)>,
) -> Result<Dict, Error> {
    let one = |key: &str, items: Vec<Object>| {
        let mut d = Dict::default();
        d.insert(Name::new(key), Object::Array(items));
        d
    };
    let flat = |pairs: &[(Object, Object)]| -> Vec<Object> {
        pairs
            .iter()
            .flat_map(|(k, v)| [k.clone(), v.clone()])
            .collect()
    };
    if pairs.len() <= FANOUT {
        return Ok(one(key, flat(&pairs)));
    }
    let mut node = |mut d: Dict, first: &Object, last: &Object| -> Result<_, Error> {
        let limits = vec![first.clone(), last.clone()];
        d.insert(Name::new("Limits"), Object::Array(limits));
        let id = batch.add(Put::Object(Object::Dict(d)))?;
        Ok((id, first.clone(), last.clone()))
    };
    let mut level = Vec::new();
    for leaf in pairs.chunks(FANOUT) {
        if let (Some((first, _)), Some((last, _))) = (leaf.first(), leaf.last()) {
            level.push(node(one(key, flat(leaf)), first, last)?);
        }
    }
    while level.len() > FANOUT {
        let mut above = Vec::new();
        for kids in level.chunks(FANOUT) {
            if let (Some((_, first, _)), Some((_, _, last))) = (kids.first(), kids.last()) {
                let refs = kids.iter().map(|(id, _, _)| Object::Ref(*id)).collect();
                above.push(node(one("Kids", refs), first, last)?);
            }
        }
        level = above;
    }
    let refs = level.iter().map(|(id, _, _)| Object::Ref(*id)).collect();
    Ok(one("Kids", refs))
}

/// The value `object` is or refers to in the transaction; none, a stream or a loop: `null`.
pub(crate) fn value_in(batch: &Batch<'_>, object: Option<&Object>) -> Result<Object, Error> {
    let mut value = object.cloned().unwrap_or(Object::Null);
    for _ in 0..batch.store().limits().depth {
        let Object::Ref(id) = value else {
            return Ok(value);
        };
        value = match batch.get(id)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(object)) => object.clone(),
            _ => Object::Null,
        };
    }
    Ok(Object::Null)
}

/// Put `value` under `key` of the catalog's dictionary `holder` (`/Names`), `None` removes it; the
/// dictionary goes with its last key.
pub(crate) fn set_in(
    batch: &mut Batch<'_>,
    holder: &str,
    key: &str,
    value: Option<Object>,
) -> Result<(), Error> {
    let (id, mut d) = catalog_dict(batch.store(), holder)?;
    match value {
        Some(value) => {
            d.insert(Name::new(key), value);
        }
        None => {
            d.remove(key.as_bytes());
        }
    }
    let empty = d.is_empty();
    match id {
        Some(id) if !empty => batch.put(id, Put::Object(Object::Dict(d))),
        _ => set_catalog(batch, holder, (!empty).then_some(Object::Dict(d))),
    }
}

/// The dictionary under `key` of the catalog and its number; an empty one if there is none.
pub(crate) fn catalog_dict(store: &Store, key: &str) -> Result<(Option<ObjId>, Dict), Error> {
    let Some(root) = store.root() else {
        return Ok((None, Dict::default()));
    };
    let object = |id: ObjId| -> Result<Object, Error> {
        Ok(match store.get(id)?.as_deref().map(|parsed| &parsed.body) {
            Some(Body::Object(object)) => object.clone(),
            _ => Object::Null,
        })
    };
    let mut value = match object(root)? {
        Object::Dict(d) => d.get(key.as_bytes()).cloned().unwrap_or(Object::Null),
        _ => Object::Null,
    };
    let mut at = None;
    // The chain of references, as long as everywhere here.
    for _ in 0..32 {
        let Object::Ref(id) = value else { break };
        at = Some(id);
        value = object(id)?;
    }
    Ok(match value {
        Object::Dict(d) => (at, d),
        _ => (None, Dict::default()),
    })
}

/// Set or remove a key of the catalog.
pub(crate) fn set_catalog(
    batch: &mut Batch<'_>,
    key: &str,
    value: Option<Object>,
) -> Result<(), Error> {
    let Some(root) = batch.store().root() else {
        return Ok(());
    };
    batch.edit(root, |put| {
        if let Put::Object(Object::Dict(d)) = put {
            match value {
                Some(value) => {
                    d.insert(Name::new(key), value);
                }
                None => {
                    d.remove(key.as_bytes());
                }
            }
        }
        Ok(())
    })
}

/// The strings of a name tree, whether something of it is left out and the error of that.
pub(crate) type Tree = (BTreeMap<Vec<u8>, Object>, bool, Option<Error>);

/// Destinations of a document by name.
pub(crate) struct Names {
    /// The catalog `/Dests`: name → destination.
    pub dests: Dict,
    /// `/Names /Dests`: string → destination; built on the first request.
    tree: Option<Tree>,
    /// What [`Names::head`] found, by the kind of the key (a name) and its bytes.
    heads: BTreeMap<(bool, Vec<u8>), Option<Vec<Object>>>,
}

impl Names {
    pub fn new(doc: &Document) -> Result<Names, Error> {
        Ok(Names {
            dests: dict(doc, doc.catalog().get(b"Dests"))?.unwrap_or_default(),
            tree: None,
            heads: BTreeMap::new(),
        })
    }

    /// The `/Names /Dests` tree, whether something of it is left out and the error of that.
    pub fn tree(&mut self, doc: &Document) -> Result<&Tree, Error> {
        if self.tree.is_none() {
            let read = named(doc, b"Dests");
            self.tree = Some((strings(read.pairs), read.broken, read.error));
        }
        Ok(self.tree.get_or_insert_with(Default::default))
    }

    /// An explicit destination by [`Names::value`], cut by [`head`]: an array or a dictionary with
    /// `/D` (§12.3.2.4), otherwise `None`. Read once a name, for many links may use it.
    pub fn head(&mut self, doc: &Document, key: &Object) -> Result<Option<Vec<Object>>, Error> {
        let at = match key {
            Object::Name(n) => (true, n.as_bytes().to_vec()),
            Object::Str(s) => (false, s.clone()),
            _ => return Ok(None),
        };
        if let Some(known) = self.heads.get(&at) {
            return Ok(known.clone());
        }
        let items = head(doc, self.value(doc, key)?)?;
        self.heads.insert(at, items.clone());
        Ok(items)
    }

    /// The value of a name (the catalog `/Dests`) or a string (`/Names /Dests`), as it stands; as in
    /// readers, on a miss in the second place. A name the part of the tree that reads does not
    /// have, with another part that does not: the error of that part.
    pub fn value(&mut self, doc: &Document, key: &Object) -> Result<Option<&Object>, Error> {
        let (bytes, name) = match key {
            Object::Name(n) => (n.as_bytes(), true),
            Object::Str(s) => (s.as_slice(), false),
            _ => return Ok(None),
        };
        let in_dests = self.dests.contains_key(bytes);
        if !(name && in_dests) {
            let (tree, _, error) = self.tree(doc)?;
            match (tree.contains_key(bytes), error) {
                (true, _) => return Ok(self.tree(doc)?.0.get(bytes)),
                (false, Some(e)) if !in_dests => return Err(e.clone()),
                _ => {}
            }
        }
        Ok(self.dests.get(bytes))
    }
}

/// `read` of the value `object` is or refers to, which is not cloned; a stream, a loop and a
/// missing object: `None`.
pub(crate) fn look<T>(
    doc: &Document,
    object: Option<&Object>,
    read: impl FnOnce(&Object) -> T,
) -> Result<Option<T>, Error> {
    let id = match object {
        None => return Ok(None),
        Some(Object::Ref(id)) => *id,
        Some(direct) => return Ok(Some(read(direct))),
    };
    let Chain::End(end) = doc.follow(id)? else {
        return Ok(None);
    };
    Ok(doc.value(end)?.and_then(|value| value.object().map(read)))
}

/// The object at the end of the reference `object`; `None` for a direct value and a loop.
pub(crate) fn end(doc: &Document, object: &Object) -> Result<Option<ObjId>, Error> {
    Ok(match object {
        Object::Ref(id) => match doc.follow(*id)? {
            Chain::End(end) => Some(end),
            Chain::Loop(_) => None,
        },
        _ => None,
    })
}

/// The name or the string `object` is or refers to; another value is not cloned.
pub(crate) fn atom(doc: &Document, object: Option<&Object>) -> Result<Option<Object>, Error> {
    let read = |value: &Object| match value {
        Object::Name(_) | Object::Str(_) => Some(value.clone()),
        _ => None,
    };
    Ok(look(doc, object, read)?.flatten())
}

/// The integer `object` is or refers to.
pub(crate) fn int(doc: &Document, object: Option<&Object>) -> Result<Option<i64>, Error> {
    Ok(look(doc, object, Object::as_int)?.flatten())
}

/// The value is or refers to the name `name`.
pub(crate) fn is(doc: &Document, object: Option<&Object>, name: &[u8]) -> Result<bool, Error> {
    Ok(look(doc, object, |value| value.as_name() == Some(name))?.unwrap_or(false))
}

/// The `/S` of an action or a label; a name longer than that of any action (§12.6.4) is none.
pub(crate) fn kind(doc: &Document, action: &Dict) -> Result<Option<Name>, Error> {
    let read = |value: &Object| match value {
        Object::Name(name) if name.as_bytes().len() <= 127 => Some(name.clone()),
        _ => None,
    };
    Ok(look(doc, action.get(b"S"), read)?.flatten())
}

/// The items of a destination array written out for a link or a name: at most six (Table 149 has
/// no longer one), strings, arrays, dictionaries and names over 127 bytes among them as `null`
/// (D13). The rest is not cloned: many links may refer to one long array.
pub(crate) fn short(dest: &Object) -> Option<Vec<Object>> {
    let Object::Array(items) = dest else {
        return None;
    };
    let item = |item: &Object| match item {
        Object::Str(_) | Object::Array(_) | Object::Dict(_) => Object::Null,
        Object::Name(name) if name.as_bytes().len() > 127 => Object::Null,
        item => item.clone(),
    };
    Some(items.iter().take(6).map(item).collect())
}

/// The array of a destination value, an array or a dictionary with `/D`, cut by [`short`].
pub(crate) fn head(doc: &Document, value: Option<&Object>) -> Result<Option<Vec<Object>>, Error> {
    let items = look(doc, value, |value| match value {
        Object::Dict(d) => Ok(look(doc, d.get(b"D"), short)?.flatten()),
        value => Ok(short(value)),
    })?;
    Ok(items.transpose()?.flatten())
}
