//! Marked content by the walker (ISO 32000-2, 14.6): the run-wide `BMC`/`BDC` stack mirrored from
//! the operator events, the distinct levels some object is painted under, and the raw trees of
//! their property lists.
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use ifpdf_content::{Operator, Pos};
use ifpdf_model::{Dict, Document, ObjId, Object, Step, Value, Warning};

use crate::{Error, Marked, MarkedLimits, Node, Properties};

/// The most levels a tree walk takes, whatever `MarkedLimits::depth` says: the walk recurses per
/// level, as the `/PieceInfo` tree walk does.
const MAX_DEPTH: usize = 256;

/// The property operand of an operator place, interned once per place (D7).
#[derive(Clone, Debug)]
enum Operand {
    /// `BMC`.
    Absent,
    /// An inline operand, held once per place.
    Inline(Arc<Object>),
    /// A name: its interned id.
    Name(u32),
}

/// What an operator place gives each level it opens: the interned tag and property operand.
#[derive(Clone, Debug)]
struct Site {
    tag: Option<u32>,
    operand: Operand,
}

/// The pending property of an open level, read when an object is first painted under it.
#[derive(Debug)]
enum Pending {
    Absent,
    /// An inline operand and its `BDC`'s place (its identity).
    Inline(Pos, Arc<Object>),
    /// A name and the entry its `/Properties` search found.
    Named(u32, Option<Value>),
}

/// An open level of the run-wide stack. The stack is a persistent list: a push shares its tail.
#[derive(Debug)]
struct Level {
    below: Option<Rc<Level>>,
    tag: Option<u32>,
    pending: Pending,
    /// The level's index in the table, set when an object is first painted under it.
    index: Cell<Option<u32>>,
}

/// A long stack is released by a loop, not by recursion: 100 000 nested `BMC` (the interpreter's
/// depth limit) do not overflow the stack (principle 7).
impl Drop for Level {
    fn drop(&mut self) {
        let mut next = self.below.take();
        while let Some(level) = next {
            next = match Rc::try_unwrap(level) {
                Ok(mut level) => level.below.take(),
                Err(_) => None,
            };
        }
    }
}

/// The identity of a property list's entry, which its tree is shared by (D7).
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Entry {
    /// An inline operand: the place of its `BDC`.
    Inline(Pos),
    /// An object.
    Object(ObjId),
    /// A direct value: its holder and its place in it.
    Direct(ObjId, Vec<Step>),
}

/// The property identity of a level (D7).
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Identity {
    Absent,
    Inline(Pos),
    /// A name with its entry; `None`: not found or not read.
    Named(u32, Option<Entry>),
}

/// The marked-content state of the walk: the stack, the interned strings and the table.
pub(crate) struct Marks<'d> {
    doc: &'d Document,
    limits: MarkedLimits,
    cancel: ifpdf_host::Cancel,
    top: Option<Rc<Level>>,
    /// The interned tag and operand by operator place: a place's bytes are hashed once.
    sites: HashMap<Pos, Site>,
    /// The interned strings (tags and names) by bytes, and by id.
    ids: HashMap<Arc<[u8]>, u32>,
    strings: Vec<Arc<[u8]>>,
    /// The table index by (the level below, the tag, the property identity).
    keys: HashMap<(Option<u32>, Option<u32>, Identity), u32>,
    /// The trees by entry identity.
    trees: HashMap<Entry, Arc<Node>>,
    table: Vec<Marked>,
    /// The page's nodes and bytes of the trees.
    nodes: usize,
    bytes: usize,
    /// The bounds hit: one warning each.
    hit: BTreeSet<&'static str>,
    pub(crate) warnings: Vec<Warning>,
}

fn warning(code: &'static str, text: String) -> Warning {
    Warning {
        code,
        text,
        object: None,
        offset: None,
    }
}

impl<'d> Marks<'d> {
    pub(crate) fn new(
        doc: &'d Document,
        limits: MarkedLimits,
        cancel: ifpdf_host::Cancel,
    ) -> Marks<'d> {
        Marks {
            doc,
            limits,
            cancel,
            top: None,
            sites: HashMap::new(),
            ids: HashMap::new(),
            strings: Vec::new(),
            keys: HashMap::new(),
            trees: HashMap::new(),
            table: Vec::new(),
            nodes: 0,
            bytes: 0,
            hit: BTreeSet::new(),
            warnings: Vec::new(),
        }
    }

    /// The interned id of `bytes`.
    fn intern(&mut self, bytes: &[u8]) -> u32 {
        if let Some(&id) = self.ids.get(bytes) {
            return id;
        }
        let id = u32::try_from(self.strings.len()).unwrap_or(u32::MAX);
        let held: Arc<[u8]> = Arc::from(bytes);
        self.strings.push(Arc::clone(&held));
        self.ids.insert(held, id);
        id
    }

    fn string(&self, id: u32) -> Option<Arc<[u8]>> {
        self.strings.get(usize::try_from(id).ok()?).cloned()
    }

    /// The site of a `BMC` or `BDC` at its first run: the tag and the property operand as the
    /// interpreter takes them, the last one of `BMC` and the last two of `BDC` (D2).
    fn site(&mut self, op: &Operator<'_>) -> Site {
        if let Some(site) = self.sites.get(&op.span.from) {
            return site.clone();
        }
        let (tag, operand) = match (op.name, op.operands) {
            (b"BDC", [.., tag, property]) => {
                let operand = match property {
                    Object::Name(name) => Operand::Name(self.intern(name.as_bytes())),
                    other => Operand::Inline(Arc::new(other.clone())),
                };
                (Some(tag), operand)
            }
            (_, [.., tag]) => (Some(tag), Operand::Absent),
            (_, []) => (None, Operand::Absent),
        };
        let tag = match tag {
            Some(Object::Name(name)) => Some(self.intern(name.as_bytes())),
            _ => None,
        };
        let site = Site { tag, operand };
        self.sites.insert(op.span.from, site.clone());
        site
    }

    /// `BMC`, `BDC`: pushes a level; `found` is the last `/Properties` search, its name and what
    /// it found, taken for a `BDC` whose property operand is that name.
    pub(crate) fn push(&mut self, op: &Operator<'_>, found: Option<&(Vec<u8>, Option<Value>)>) {
        let site = self.site(op);
        let pending = match site.operand {
            Operand::Absent => Pending::Absent,
            Operand::Inline(operand) => Pending::Inline(op.span.from, operand),
            Operand::Name(id) => {
                let entry = match (found, self.strings.get(id as usize)) {
                    (Some((searched, entry)), Some(name)) if searched.as_slice() == &name[..] => {
                        entry.clone()
                    }
                    _ => None,
                };
                Pending::Named(id, entry)
            }
        };
        let below = self.top.take();
        self.top = Some(Rc::new(Level {
            below,
            tag: site.tag,
            pending,
            index: Cell::new(None),
        }));
    }

    /// `EMC`: pops the top level, whichever stream pushed it; nothing on an empty stack (D2).
    pub(crate) fn pop(&mut self) {
        if let Some(top) = self.top.take() {
            self.top = top.below.clone();
        }
    }

    /// The innermost level in effect at a paint, interned at the first paint under it: the walk
    /// goes down only to the first level that has an index, then interns upward (D7).
    pub(crate) fn current(&mut self) -> Result<Option<u32>, Error> {
        let Some(top) = &self.top else {
            return Ok(None);
        };
        if let Some(index) = top.index.get() {
            return Ok(Some(index));
        }
        let mut new = Vec::new();
        let mut below = None;
        let mut next = Some(Rc::clone(top));
        while let Some(level) = next {
            if let Some(index) = level.index.get() {
                below = Some(index);
                break;
            }
            next = level.below.clone();
            new.push(level);
        }
        while let Some(level) = new.pop() {
            let index = self.level(below, &level)?;
            level.index.set(Some(index));
            below = Some(index);
        }
        Ok(below)
    }

    /// The table index of `level` over `below`: a new entry for a new key (D7).
    fn level(&mut self, below: Option<u32>, level: &Level) -> Result<u32, Error> {
        let identity = match &level.pending {
            Pending::Absent => Identity::Absent,
            Pending::Inline(place, _) => Identity::Inline(*place),
            Pending::Named(name, entry) => Identity::Named(*name, entry.as_ref().map(entry_of)),
        };
        let key = (below, level.tag, identity);
        if let Some(&index) = self.keys.get(&key) {
            return Ok(index);
        }
        let limit = self.limits.levels;
        let index = u32::try_from(self.table.len()).unwrap_or(u32::MAX);
        if index >= limit {
            return Err(Error::Limit {
                what: String::from("marked-content levels of the page"),
                need: u64::from(index) + 1,
                limit: u64::from(limit),
            });
        }
        let properties = match &level.pending {
            Pending::Absent => Properties::Absent,
            Pending::Inline(place, operand) => {
                Properties::Inline(self.tree(Entry::Inline(*place), operand)?)
            }
            Pending::Named(name, entry) => {
                let entry = match entry {
                    Some(value) => {
                        // As stored: a reference is `Node::Object`. A direct value is lent, not
                        // copied: the levels of a page may share one.
                        let own = value.id().map_or(Object::Null, Object::Ref);
                        let root = match value.id() {
                            Some(_) => &own,
                            None => value.object().unwrap_or(&own),
                        };
                        Some(self.tree(entry_of(value), root)?)
                    }
                    None => None,
                };
                let name = self.string(*name).unwrap_or_else(|| Arc::from(&b""[..]));
                Properties::Named { name, entry }
            }
        };
        let tag = level.tag.and_then(|id| self.string(id));
        self.table.push(Marked {
            below,
            tag,
            properties,
        });
        self.keys.insert(key, index);
        Ok(index)
    }

    /// The tree of the entry `entry` whose root is `root`, built once per page (D6): the root is
    /// one node, a container is charged all its items on entry, a followed reference one node.
    fn tree(&mut self, entry: Entry, root: &Object) -> Result<Arc<Node>, Error> {
        if let Some(tree) = self.trees.get(&entry) {
            return Ok(Arc::clone(tree));
        }
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let mut tree = Tree {
            marks: self,
            seen: BTreeSet::new(),
            nodes: 0,
        };
        let node = match tree.charge(1, 0) {
            Some(bound) => tree.cut(bound),
            None => tree.object(root, 0),
        };
        let node = Arc::new(node);
        self.trees.insert(entry, Arc::clone(&node));
        Ok(node)
    }

    /// The table and the warnings of the trees.
    pub(crate) fn finish(self) -> (Vec<Marked>, Vec<Warning>) {
        (self.table, self.warnings)
    }
}

/// The identity of a found entry: its object, or its holder and place when direct.
fn entry_of(value: &Value) -> Entry {
    match value.id() {
        Some(id) => Entry::Object(id),
        None => Entry::Direct(value.holder(), value.path().to_vec()),
    }
}

/// One tree under construction: its own `Seen` set and node count, the page's bounds.
struct Tree<'m, 'd> {
    marks: &'m mut Marks<'d>,
    seen: BTreeSet<ObjId>,
    nodes: usize,
}

impl Tree<'_, '_> {
    /// A bound is hit: one `geometry.tree_cut` per bound and page.
    fn cut(&mut self, bound: &'static str) -> Node {
        if self.marks.hit.insert(bound) {
            self.marks.warnings.push(warning(
                "geometry.tree_cut",
                format!(
                    "the raw tree of a marked-content property list is cut at the MarkedLimits::{bound} bound"
                ),
            ));
        }
        Node::Cut
    }

    /// Charges `nodes` nodes and `bytes` bytes at once: `Some(bound)` when one would be passed,
    /// and then nothing is charged.
    fn charge(&mut self, nodes: usize, bytes: usize) -> Option<&'static str> {
        let limits = &self.marks.limits;
        if self.nodes.saturating_add(nodes) > limits.tree_nodes {
            return Some("tree_nodes");
        }
        if self.marks.nodes.saturating_add(nodes) > limits.nodes {
            return Some("nodes");
        }
        if self.marks.bytes.saturating_add(bytes) > limits.bytes {
            return Some("bytes");
        }
        self.nodes += nodes;
        self.marks.nodes += nodes;
        self.marks.bytes += bytes;
        None
    }

    /// The node of `object`, already charged as a node; `depth`: the levels above it.
    fn object(&mut self, object: &Object, depth: usize) -> Node {
        let deep = depth >= self.marks.limits.depth.min(MAX_DEPTH);
        match object {
            Object::Null => Node::Null,
            Object::Bool(v) => Node::Bool(*v),
            Object::Int(v) => Node::Int(*v),
            Object::Real(v) => Node::Real(v.value()),
            Object::Str(v) => match self.charge(0, v.len()) {
                Some(bound) => self.cut(bound),
                None => Node::String(v.clone()),
            },
            Object::Name(v) => match self.charge(0, v.as_bytes().len()) {
                Some(bound) => self.cut(bound),
                None => Node::Name(v.as_bytes().to_vec()),
            },
            Object::Array(_) | Object::Dict(_) | Object::Ref(_) if deep => self.cut("depth"),
            Object::Array(items) => {
                if let Some(bound) = self.charge(items.len(), 0) {
                    return self.cut(bound);
                }
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.object(item, depth + 1));
                }
                Node::Array(out)
            }
            Object::Dict(dict) => match self.entries(dict, depth) {
                Some(entries) => Node::Dict(entries),
                None => Node::Cut,
            },
            Object::Ref(id) => self.reference(*id, depth),
        }
    }

    /// The entries of a dictionary, keys in byte order, charged on entry: `None` when they do not
    /// fit (the dictionary is cut whole, its warning given).
    fn entries(&mut self, dict: &Dict, depth: usize) -> Option<Vec<(Vec<u8>, Node)>> {
        let keys: usize = dict
            .iter()
            .fold(0, |sum, (key, _)| sum.saturating_add(key.as_bytes().len()));
        if let Some(bound) = self.charge(dict.len(), keys) {
            self.cut(bound);
            return None;
        }
        let mut pairs: Vec<_> = dict.iter().collect();
        pairs.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        let mut out = Vec::with_capacity(pairs.len());
        for (key, value) in pairs {
            let node = self.object(value, depth + 1);
            out.push((key.as_bytes().to_vec(), node));
        }
        Some(out)
    }

    /// A reference: followed at its first occurrence in the tree, `Seen` at every later one; the
    /// object it gives is one node more. A missing object is null (ISO 32000-2, 7.3.10); a stream
    /// gives its dictionary only (D6).
    fn reference(&mut self, id: ObjId, depth: usize) -> Node {
        let pair = [id.num, u32::from(id.r#gen)];
        if !self.seen.insert(id) {
            return Node::Seen(pair);
        }
        if let Some(bound) = self.charge(1, 0) {
            return self.cut(bound);
        }
        let value = match self.marks.doc.value(id) {
            Ok(Some(value)) => value,
            Ok(None) => return Node::Null,
            Err(error) => {
                self.marks.warnings.push(warning(
                    error.kind.code(),
                    format!(
                        "marked-content property list: object {} {}: {error}",
                        id.num, id.r#gen
                    ),
                ));
                return Node::Cut;
            }
        };
        let node = match (value.stream(), value.object()) {
            (Some(_), _) if depth + 1 >= self.marks.limits.depth.min(MAX_DEPTH) => {
                self.cut("depth")
            }
            (Some(stream), _) => match self.entries(&stream.dict, depth + 1) {
                Some(dict) => Node::Stream {
                    dict,
                    data: None,
                    form: None,
                },
                None => Node::Cut,
            },
            (None, Some(object)) => self.object(object, depth + 1),
            (None, None) => Node::Cut,
        };
        Node::Object {
            id: pair,
            node: Box::new(node),
        }
    }
}
