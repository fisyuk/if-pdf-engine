//! Raw object trees: an object as stored, references followed at every occurrence within bounds,
//! for the private data of the catalog, the output intents, the page `/PieceInfo` and the
//! halftones. The builder writes a canonical record as it builds: its SHA-256 tells equal trees
//! apart without a second walk.
use std::borrow::Cow;

use ifpdf_model::{Dict, Document, ObjId, Object, Value};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};
use sha2::{Digest, Sha256};

use crate::pages::LIMIT;
use crate::pages::NOTE_NAME;
use crate::read::Raw;
use crate::text;

/// Nodes of one tree at most; the node where the bound is hit is `cut`.
pub const TREE_NODES: usize = 65_536;
/// Bytes of names and strings of one tree at most.
pub const TREE_BYTES: usize = 4 << 20;
/// Levels of one tree at most (a container or a followed reference is a level).
pub const TREE_DEPTH: usize = 64;
/// Nodes of all trees of one call at most, the halftone trees included.
pub const CALL_NODES: usize = 1 << 20;
/// Bytes of names and strings of all trees of one call at most.
pub const CALL_BYTES: usize = 64 << 20;

/// A PDF object as stored. A reference is followed at every occurrence: a reference to an object
/// on the current path (a cycle), or one the builder must not follow, is a `ref` leaf; a
/// reference to a missing object is `null` (ISO 32000-2 §7.3.10).
#[derive(Clone, Debug, PartialEq)]
pub enum Tree {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    /// A name in the spelling of the other names of the data (reversible).
    Name(String),
    /// A string: its bytes (hex in JSON).
    String(Vec<u8>),
    Array(Vec<Tree>),
    /// A dictionary: keys sorted by their bytes.
    Dict(Vec<(String, Tree)>),
    /// A stream: its dictionary only; the data is never decoded.
    Stream(Vec<(String, Tree)>),
    /// A reference not followed: `[number, generation]`.
    Ref([u32; 2]),
    /// A bound was hit here, or the object could not be read.
    Cut,
}

/// A dictionary as a JSON object.
struct Entries<'a>(&'a [(String, Tree)]);

impl Serialize for Entries<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

impl Serialize for Tree {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        fn one<S: Serializer, V: Serialize + ?Sized>(
            serializer: S,
            tag: &str,
            value: &V,
        ) -> Result<S::Ok, S::Error> {
            let mut map = serializer.serialize_map(Some(1))?;
            map.serialize_entry(tag, value)?;
            map.end()
        }
        match self {
            Tree::Null => serializer.serialize_str("null"),
            Tree::Cut => serializer.serialize_str("cut"),
            Tree::Bool(value) => one(serializer, "bool", value),
            Tree::Int(value) => one(serializer, "int", value),
            Tree::Real(value) => one(serializer, "real", value),
            Tree::Name(value) => one(serializer, "name", value),
            Tree::String(bytes) => one(serializer, "string", &text::hex(bytes)),
            Tree::Array(items) => one(serializer, "array", items),
            Tree::Dict(entries) => one(serializer, "dict", &Entries(entries)),
            Tree::Stream(entries) => one(serializer, "stream", &Entries(entries)),
            Tree::Ref(id) => one(serializer, "ref", id),
        }
    }
}

impl JsonSchema for Tree {
    fn schema_name() -> Cow<'static, str> {
        "Tree".into()
    }

    fn inline_schema() -> bool {
        true
    }

    /// Written by hand: the type is recursive, and the schema of the data holds no
    /// `$ref`. The nested values are any JSON.
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        fn tagged(tag: &str, value: Schema) -> Schema {
            json_schema!({
                "type": "object",
                "properties": { tag: value },
                "required": [tag],
                "additionalProperties": false
            })
        }
        let variants = [
            json_schema!({
                "description": "`null`: a null object or a reference to a missing object; `cut`: a bound was hit here or the object could not be read.",
                "type": "string",
                "enum": ["null", "cut"]
            }),
            tagged("bool", json_schema!({"type": "boolean"})),
            tagged("int", json_schema!({"type": "integer"})),
            tagged("real", json_schema!({"type": "number"})),
            tagged(
                "name",
                json_schema!({"type": "string", "description": "A name, spelled as the other names of the data."}),
            ),
            tagged(
                "string",
                json_schema!({"type": "string", "description": "The bytes of a string in lower-case hex."}),
            ),
            tagged(
                "array",
                json_schema!({"type": "array", "description": "The elements, each a tree."}),
            ),
            tagged(
                "dict",
                json_schema!({"type": "object", "description": "The keys and their trees, keys sorted by their bytes."}),
            ),
            tagged(
                "stream",
                json_schema!({"type": "object", "description": "The stream dictionary; the data is not decoded."}),
            ),
            tagged(
                "ref",
                json_schema!({
                    "type": "array",
                    "description": "A reference not followed (a cycle, or a structural key of the catalog): [number, generation].",
                    "items": {"type": "integer", "minimum": 0},
                    "minItems": 2,
                    "maxItems": 2
                }),
            ),
        ];
        json_schema!({
            "description": "A PDF object as stored: a one-key object naming its kind, or the string `null` or `cut`.",
            "oneOf": variants
        })
    }
}

/// The node and byte budget of all the trees of one call.
#[derive(Debug)]
pub struct Budget {
    nodes: usize,
    bytes: usize,
    max_nodes: usize,
    max_bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Budget::with(CALL_NODES, CALL_BYTES)
    }
}

impl Budget {
    pub fn with(max_nodes: usize, max_bytes: usize) -> Budget {
        Budget {
            nodes: 0,
            bytes: 0,
            max_nodes,
            max_bytes,
        }
    }
}

/// A built tree: the tree, the SHA-256 of its canonical record and whether it holds a `cut`.
#[derive(Debug)]
pub struct Built {
    pub tree: Tree,
    pub digest: [u8; 32],
    pub cut: bool,
}

/// The keys of the catalog (ISO 32000-2 Table 29) whose values are the document's structure,
/// given elsewhere in the data: below them no reference is followed. `PieceInfo` is not among
/// them: its content is application data (§14.5).
const STRUCTURE: &[&[u8]] = &[
    b"AA",
    b"AF",
    b"AcroForm",
    b"Collection",
    b"DPartRoot",
    b"DSS",
    b"Dests",
    b"Extensions",
    b"Lang",
    b"Legal",
    b"MarkInfo",
    b"Metadata",
    b"Names",
    b"NeedsRendering",
    b"OCProperties",
    b"OpenAction",
    b"Outlines",
    b"OutputIntents",
    b"PageLabels",
    b"PageLayout",
    b"PageMode",
    b"Pages",
    b"Perms",
    b"Requirements",
    b"SpiderInfo",
    b"StructTreeRoot",
    b"Threads",
    b"Type",
    b"URI",
    b"Version",
    b"ViewerPreferences",
];

/// The tree of the catalog: the values of the [`STRUCTURE`] keys are not followed through
/// references.
pub fn catalog(doc: &Document, budget: &mut Budget, notes: &mut Vec<Raw>) -> Built {
    let mut walk = Walk::new(doc, budget);
    let tree = walk.dict(doc.catalog(), 0, true, true);
    walk.finish(tree, "catalog", notes)
}

/// The tree of a value read through a reference or lying in one (an output intent, a halftone).
pub fn value(
    doc: &Document,
    budget: &mut Budget,
    value: &Value,
    what: &str,
    notes: &mut Vec<Raw>,
) -> Built {
    let mut walk = Walk::new(doc, budget);
    if let Some(id) = value.id() {
        walk.path.push(id);
    }
    let tree = walk.value(value, 0);
    walk.finish(tree, what, notes)
}

/// The tree of a direct object (a key of a page dictionary).
pub fn object(
    doc: &Document,
    budget: &mut Budget,
    object: &Object,
    what: &str,
    notes: &mut Vec<Raw>,
) -> Built {
    let mut walk = Walk::new(doc, budget);
    let tree = walk.object(object, 0, true);
    walk.finish(tree, what, notes)
}

/// One tree being built.
struct Walk<'a> {
    doc: &'a Document,
    budget: &'a mut Budget,
    nodes: usize,
    bytes: usize,
    /// The first bound hit in this tree.
    hit: Option<&'static str>,
    /// A node or byte bound was hit: the containers add no further children.
    spent: bool,
    cut: bool,
    /// The references followed on the current path.
    path: Vec<ObjId>,
    record: Sha256,
    errors: Vec<Raw>,
}

impl<'a> Walk<'a> {
    fn new(doc: &'a Document, budget: &'a mut Budget) -> Walk<'a> {
        Walk {
            doc,
            budget,
            nodes: 0,
            bytes: 0,
            hit: None,
            spent: false,
            cut: false,
            path: Vec::new(),
            record: Sha256::new(),
            errors: Vec::new(),
        }
    }

    fn finish(self, tree: Tree, what: &str, notes: &mut Vec<Raw>) -> Built {
        notes.extend(self.errors);
        if let Some(bound) = self.hit {
            notes.push((
                LIMIT,
                format!("{what}: the raw tree is cut at the {bound} bound"),
            ));
        }
        Built {
            tree,
            digest: self.record.finalize().into(),
            cut: self.cut,
        }
    }

    /// A cut leaf where `bound` is hit.
    fn cut(&mut self, bound: Option<&'static str>) -> Tree {
        if let Some(bound) = bound
            && self.hit.is_none()
        {
            self.hit = Some(bound);
        }
        self.cut = true;
        self.record.update(b"x");
        Tree::Cut
    }

    /// Charges one node and `bytes`: `Some(bound)` when a bound is hit.
    fn charge(&mut self, bytes: usize) -> Option<&'static str> {
        self.take(1, bytes)
    }

    /// Charges `nodes` and `bytes`, as [`Self::charge`].
    fn take(&mut self, nodes: usize, bytes: usize) -> Option<&'static str> {
        let bound = if self.nodes + nodes > TREE_NODES {
            Some("tree node")
        } else if self.budget.nodes + nodes > self.budget.max_nodes {
            Some("call node")
        } else if self.bytes.saturating_add(bytes) > TREE_BYTES {
            Some("tree byte")
        } else if self.budget.bytes.saturating_add(bytes) > self.budget.max_bytes {
            Some("call byte")
        } else {
            None
        };
        if bound.is_some() {
            self.spent = true;
        } else {
            self.nodes += nodes;
            self.budget.nodes += nodes;
            self.bytes += bytes;
            self.budget.bytes += bytes;
        }
        bound
    }

    fn bytes(&mut self, tag: &[u8], bytes: &[u8]) {
        self.record.update(tag);
        self.record.update((bytes.len() as u64).to_le_bytes());
        self.record.update(bytes);
    }

    fn value(&mut self, value: &Value, depth: usize) -> Tree {
        match (value.stream(), value.object()) {
            (Some(stream), _) => {
                if let Some(bound) = self.charge(0) {
                    return self.cut(Some(bound));
                }
                self.record.update(b"s");
                Tree::Stream(self.entries(&stream.dict, depth, true, false))
            }
            (None, Some(object)) => self.object(object, depth, true),
            (None, None) => self.cut(None),
        }
    }

    fn object(&mut self, object: &Object, depth: usize, follow: bool) -> Tree {
        if depth > TREE_DEPTH {
            // A leaf of the result, so a node of it.
            let bound = self.charge(0).unwrap_or("depth");
            return self.cut(Some(bound));
        }
        let bytes = match object {
            Object::Str(bytes) => bytes.len(),
            Object::Name(name) => name.as_bytes().len(),
            _ => 0,
        };
        if let Some(bound) = self.charge(bytes) {
            return self.cut(Some(bound));
        }
        match object {
            Object::Null => {
                self.record.update(b"n");
                Tree::Null
            }
            Object::Bool(value) => {
                self.record.update(if *value { b"T" } else { b"F" });
                Tree::Bool(*value)
            }
            Object::Int(value) => {
                self.record.update(b"i");
                self.record.update(value.to_le_bytes());
                Tree::Int(*value)
            }
            Object::Real(value) => {
                let value = value.value();
                self.record.update(b"r");
                self.record.update(value.to_bits().to_le_bytes());
                Tree::Real(value)
            }
            Object::Str(bytes) => {
                self.bytes(b"t", bytes);
                Tree::String(bytes.clone())
            }
            Object::Name(name) => {
                self.bytes(b"m", name.as_bytes());
                Tree::Name(text::name(name.as_bytes()))
            }
            Object::Array(items) => {
                self.record.update(b"a");
                let mut out = Vec::new();
                for item in items {
                    if self.spent {
                        break;
                    }
                    out.push(self.object(item, depth + 1, follow));
                }
                self.record.update(b"]");
                Tree::Array(out)
            }
            Object::Dict(dict) => {
                self.record.update(b"d");
                Tree::Dict(self.entries(dict, depth, follow, false))
            }
            Object::Ref(id) => self.reference(*id, depth, follow),
        }
    }

    fn reference(&mut self, id: ObjId, depth: usize, follow: bool) -> Tree {
        if !follow || self.path.contains(&id) {
            self.record.update(b"R");
            self.record.update(id.num.to_le_bytes());
            self.record.update(id.r#gen.to_le_bytes());
            return Tree::Ref([id.num, u32::from(id.r#gen)]);
        }
        match self.doc.value(id) {
            Ok(None) => {
                self.record.update(b"n");
                Tree::Null
            }
            Ok(Some(found)) => {
                self.path.push(id);
                let tree = match (found.stream(), found.object()) {
                    (Some(stream), _) => {
                        if depth + 1 > TREE_DEPTH {
                            self.path.pop();
                            return self.cut(Some("depth"));
                        }
                        if let Some(bound) = self.charge(0) {
                            self.path.pop();
                            return self.cut(Some(bound));
                        }
                        self.record.update(b"s");
                        Tree::Stream(self.entries(&stream.dict, depth + 1, true, false))
                    }
                    // A followed reference is a level.
                    (None, Some(object)) => self.object(object, depth + 1, true),
                    (None, None) => self.cut(None),
                };
                self.path.pop();
                tree
            }
            Err(error) => {
                self.errors.push((
                    error.code(),
                    format!("raw tree: object {} {}: {error}", id.num, id.r#gen),
                ));
                self.cut(None)
            }
        }
    }

    /// The entries of a dictionary sorted by key bytes; `catalog`: the [`STRUCTURE`] keys are not
    /// followed. A key past the length of a name in the standard is charged with its bytes; shorter
    /// ones the nodes bound.
    fn entries(
        &mut self,
        dict: &Dict,
        depth: usize,
        follow: bool,
        catalog: bool,
    ) -> Vec<(String, Tree)> {
        let mut keys: Vec<_> = dict.iter().collect();
        keys.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        let mut out = Vec::with_capacity(keys.len().min(64));
        for (key, value) in keys {
            if self.spent {
                break;
            }
            let long = key.as_bytes().len();
            if long > NOTE_NAME
                && let Some(bound) = self.take(0, long)
            {
                self.cut(Some(bound));
                break;
            }
            let follow = follow && !(catalog && STRUCTURE.contains(&key.as_bytes()));
            self.bytes(b"k", key.as_bytes());
            out.push((
                text::name(key.as_bytes()),
                self.object(value, depth + 1, follow),
            ));
        }
        self.record.update(b"}");
        out
    }

    /// The catalog or another dictionary at the root.
    fn dict(&mut self, dict: &Dict, depth: usize, follow: bool, catalog: bool) -> Tree {
        if let Some(bound) = self.charge(0) {
            return self.cut(Some(bound));
        }
        self.record.update(b"d");
        Tree::Dict(self.entries(dict, depth, follow, catalog))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_model::Bytes;

    fn doc() -> Document {
        let bytes = ifpdf_cos::testing::document(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            ifpdf_cos::testing::page("[]", ""),
        ]);
        Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).expect("document")
    }

    /// U1: the call bound is carried between trees: a first tree of 10 nodes spends a call
    /// bound of 10, and the second tree is `cut` with one note.
    #[test]
    fn call_bound_spans_trees() {
        let doc = doc();
        let mut budget = Budget::with(10, CALL_BYTES);
        let mut notes = Vec::new();
        let ten = Object::Array((0..9).map(Object::Int).collect());
        let first = object(&doc, &mut budget, &ten, "first", &mut notes);
        assert!(!first.cut);
        assert!(notes.is_empty(), "{notes:?}");
        let second = object(&doc, &mut budget, &Object::Int(1), "second", &mut notes);
        assert_eq!(second.tree, Tree::Cut);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(notes.first().map(|note| note.0), Some(LIMIT));
    }

    fn leaves(tree: &Tree) -> usize {
        match tree {
            Tree::Array(items) => items.iter().map(leaves).sum(),
            Tree::Dict(entries) | Tree::Stream(entries) => {
                entries.iter().map(|(_, tree)| leaves(tree)).sum()
            }
            _ => 1,
        }
    }

    /// The leaves past the depth are nodes as the others.
    #[test]
    fn leaves_past_the_depth_are_charged() {
        let doc =
            crate::pages::tests::file(&[(10, format!("[{}]", "7 ".repeat(1_000)).into_bytes())]);
        let ten = Object::Ref(ObjId::new(10, 0));
        // The items of object 10 are at `TREE_DEPTH` + 1.
        let mut nest = Object::Array(vec![ten; 50]);
        for _ in 0..TREE_DEPTH - 2 {
            nest = Object::Array(vec![nest]);
        }
        let mut budget = Budget::default();
        let built = object(&doc, &mut budget, &nest, "nest", &mut Vec::new());
        assert!(built.cut);
        let leaves = leaves(&built.tree);
        assert!(leaves <= budget.nodes, "{leaves} of {}", budget.nodes);
    }

    /// The bytes of the keys of 100 references to a dictionary with one key of `length` bytes, and
    /// the bytes charged.
    fn keys(length: usize, max: usize) -> (usize, usize) {
        let doc = crate::pages::tests::file(&[(
            10,
            format!("<</{} 1>>", "k".repeat(length)).into_bytes(),
        )]);
        let all = Object::Array(vec![Object::Ref(ObjId::new(10, 0)); 100]);
        let mut budget = Budget::with(CALL_NODES, max);
        let built = object(&doc, &mut budget, &all, "keys", &mut Vec::new());
        let Tree::Array(items) = built.tree else {
            panic!("an array");
        };
        let keys = items.iter().filter_map(|item| match item {
            Tree::Dict(entries) => Some(entries.iter().map(|(key, _)| key.len()).sum::<usize>()),
            _ => None,
        });
        (keys.sum(), budget.bytes)
    }

    /// T5: the keys of a dictionary count in the bytes of the call.
    #[test]
    fn long_keys_are_charged() {
        let (keys, _) = keys(10_000, 200_000);
        assert!(keys <= 200_000, "{keys}");
    }

    /// T5, guard: a key of 127 bytes takes none.
    #[test]
    fn short_keys_are_free() {
        assert_eq!(keys(127, 200_000), (12_700, 0));
    }
}
