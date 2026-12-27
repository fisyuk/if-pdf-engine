//! One digest of the graph of a value: equal digests are one value in two files. References count
//! as the order of their first meeting, streams by their raw bytes and their dictionary without
//! `/Length` (direct in one file, by reference in another) and `/StructParent(s)`.
//!
use std::collections::BTreeMap;

use ifpdf_model::{Body, Dict, Document, Error, ObjId, Object};
use sha2::{Digest, Sha256};

pub(crate) type Sum = [u8; 32];

/// The digests of one input.
pub(crate) struct Digests<'a> {
    doc: &'a Document,
    /// The raw bytes of each stream are hashed once.
    streams: BTreeMap<ObjId, Sum>,
    /// The digests of values given by reference: many names may lead to one object.
    known: BTreeMap<ObjId, Option<Sum>>,
    /// The size of each object visited, in units of [`UNIT`].
    sizes: BTreeMap<ObjId, usize>,
    /// What the digests of this input may still visit: an object counts as one, and at every visit
    /// after its first also as its size. So the work is the size of the input and this bound.
    left: usize,
}

/// The bytes hashed that count as one more object (D13).
const UNIT: usize = 256;

impl<'a> Digests<'a> {
    /// `bound`: other than that of D13, which is linear in the live objects of the input.
    pub fn new(doc: &'a Document, bound: Option<usize>) -> Digests<'a> {
        let left = bound.unwrap_or_else(|| doc.store().live().saturating_mul(4).max(100_000));
        Digests {
            doc,
            streams: BTreeMap::new(),
            known: BTreeMap::new(),
            sizes: BTreeMap::new(),
            left,
        }
    }

    /// The digest of `value`; `None` past the bound or for a graph that does not read: such a value
    /// counts as different.
    pub fn of(&mut self, value: &Object) -> Option<Sum> {
        if let Object::Ref(id) = value
            && let Some(known) = self.known.get(id)
        {
            return *known;
        }
        let sum = self.walk(value).ok().flatten();
        if let Object::Ref(id) = value {
            self.known.insert(*id, sum);
        }
        sum
    }

    /// Count a visit of the object; `false`: past the bound.
    fn visit(&mut self, id: ObjId) -> bool {
        let again = self.sizes.get(&id).copied().unwrap_or(0);
        match self.left.checked_sub(again.saturating_add(1)) {
            Some(left) => {
                self.left = left;
                true
            }
            None => false,
        }
    }

    fn walk(&mut self, value: &Object) -> Result<Option<Sum>, Error> {
        let mut sum = Sha256::new();
        let mut met: BTreeMap<ObjId, usize> = BTreeMap::new();
        let mut queue: Vec<ObjId> = Vec::new();
        hash(&mut sum, value, &mut met, &mut queue);
        let mut at = 0;
        while let Some(id) = queue.get(at).copied() {
            at += 1;
            if !self.visit(id) {
                return Ok(None);
            }
            let Some(parsed) = self.doc.get(id)? else {
                sum.update(b"?");
                continue;
            };
            self.sizes.entry(id).or_insert_with(|| {
                let bytes = match &parsed.body {
                    Body::Object(object) => size(object),
                    Body::Stream(stream) => pairs(&stream.dict),
                };
                bytes / UNIT
            });
            match &parsed.body {
                Body::Object(object) => hash(&mut sum, object, &mut met, &mut queue),
                Body::Stream(stream) => {
                    sum.update(b"s");
                    let own: Vec<_> = stream
                        .dict
                        .iter()
                        .filter(|(key, _)| {
                            !matches!(
                                key.as_bytes(),
                                b"Length" | b"StructParent" | b"StructParents"
                            )
                        })
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect();
                    let own = Object::Dict(Dict::from_pairs(own)?);
                    hash(&mut sum, &own, &mut met, &mut queue);
                    let data = &stream.data;
                    let raw = self
                        .streams
                        .entry(id)
                        .or_insert_with(|| Sha256::digest(&data[..]).into());
                    sum.update(&raw[..]);
                }
            }
        }
        Ok(Some(sum.finalize().into()))
    }
}

/// About the bytes that [`hash`] takes of a direct value.
fn size(value: &Object) -> usize {
    16 + match value {
        Object::Name(n) => n.as_bytes().len(),
        Object::Str(s) => s.len(),
        Object::Array(items) => items.iter().map(size).sum(),
        Object::Dict(dict) => pairs(dict),
        _ => 0,
    }
}

/// [`size`] of the keys and values of a dictionary, of a stream too.
fn pairs(dict: &Dict) -> usize {
    let pairs = dict.iter();
    pairs.map(|(k, v)| 16 + k.as_bytes().len() + size(v)).sum()
}

/// A direct value: a tag, a length, the content.
fn hash(
    sum: &mut Sha256,
    value: &Object,
    met: &mut BTreeMap<ObjId, usize>,
    queue: &mut Vec<ObjId>,
) {
    let mut part = |tag: &[u8], bytes: &[u8]| {
        sum.update(tag);
        sum.update(bytes.len().to_be_bytes());
        sum.update(bytes);
    };
    match value {
        Object::Name(n) => part(b"n", n.as_bytes()),
        Object::Str(s) => part(b"t", s),
        Object::Array(items) => {
            part(b"a", &items.len().to_be_bytes());
            items.iter().for_each(|item| hash(sum, item, met, queue));
        }
        Object::Dict(dict) => {
            part(b"d", &dict.len().to_be_bytes());
            for (key, value) in dict.iter() {
                hash(sum, &Object::Name(key.clone()), met, queue);
                hash(sum, value, met, queue);
            }
        }
        Object::Ref(id) => {
            let next = met.len();
            let order = *met.entry(*id).or_insert_with(|| {
                queue.push(*id);
                next
            });
            part(b"r", &order.to_be_bytes());
        }
        plain => part(b"p", format!("{plain:?}").as_bytes()),
    }
}
