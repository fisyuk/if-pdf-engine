//! The linearized save (ISO 32000-2, Annex F): every object gets a new number, and the file is
//! laid out from known lengths, then written strictly forward. The bodies are composed twice by
//! the same code: the first time only for their lengths and the digest of `/ID`, which stand at
//! the front of the file.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use sha2::Digest as _;

use crate::bytes::Bytes;
use crate::error::{Error, ErrorKind, Warning, limit, unsupported};
use crate::ledger::{self, Ledger};
use crate::object::{Body, Dict, Name, ObjId, Object, Parsed, Version};
use crate::store::{Change, Store, StreamData};
use crate::write::{Spool, Spools};

use super::full::{self, Plan};
use super::hint::{self, FileFacts, GroupFacts, PageFacts, ThumbFacts, Together};
use super::verify::{self, Expect, Kind};
use super::{
    Expected, Layout, Output, SaveOptions, Saved, Summary, effective_version, file_id_of, first16,
    internal, output_version, pack, trailer, with_length,
};

/// The pages of a document for its linearized save, which this crate does not know.
#[derive(Clone, Debug, Default)]
pub struct Linear {
    /// The pages in page order.
    pub pages: Vec<LinearPage>,
    /// Direct values of page tree nodes that the pages do not repeat: each becomes an object that
    /// the node and its pages refer to.
    pub shared: Vec<LinearShared>,
    /// The index of the page the document opens at.
    pub first: usize,
}

/// A page object and the attributes it inherits.
#[derive(Clone, Debug)]
pub struct LinearPage {
    pub id: ObjId,
    pub inherited: Vec<(Name, Inherited)>,
}

/// The value of an inherited attribute.
#[derive(Clone, Debug)]
pub enum Inherited {
    /// As it stands in the node, written into each page: a small value.
    Value(Object),
    /// An index in [`Linear::shared`].
    Shared(usize),
}

/// A direct value of a page tree node.
#[derive(Clone, Debug)]
pub struct LinearShared {
    /// The node, if it is an object of its own.
    pub node: Option<ObjId>,
    pub key: Name,
    pub value: Object,
}

/// Positions of a linearized file: what 32 bits hold (Tables F.3 to F.12).
const POSITIONS: usize = u32::MAX as usize;
/// The numbers of the front of the file that are known last are padded to this width.
const WIDTH: usize = 10;

/// Why there is no linearized file.
enum Stop {
    /// The document is written as an ordinary file, with this reason.
    Ordinary(String),
    Error(Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

/// The save with `SaveOptions::linearized`; `pages` or why the document cannot be linearized.
pub(crate) fn save(
    store: &Store,
    options: &SaveOptions,
    pages: Result<&Linear, String>,
    spools: Option<&dyn Spools>,
) -> Result<Saved, Error> {
    if options.layout == Layout::Compact {
        return Err(unsupported(
            "a linearized file is written with classic tables, not in the compact layout",
        ));
    }
    full::required_fits(store)?;
    let reason = match pages {
        Ok(pages) => match linearized(store, options, pages, spools) {
            Ok(saved) => return Ok(saved),
            Err(Stop::Error(error)) => return Err(error),
            Err(Stop::Ordinary(reason)) => reason,
        },
        Err(reason) => reason,
    };
    let options = SaveOptions {
        linearized: false,
        ..*options
    };
    let mut saved = full::save(store, &options, spools)?;
    saved.warnings.push(Warning::new(
        "pdf.linearization",
        format!("the file is written without linearization: {reason}"),
    ));
    Ok(saved)
}

/// How an object is reached; the keys its walk leaves out follow from it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Role {
    Plain,
    Page,
    /// The value of `/Annots`, an annotation in it.
    Annots,
    Annot,
    /// The value of `/B`, a bead in it.
    Beads,
    Bead,
    Contents,
    FontFile,
    /// What `/EF` or `/RF` of a file specification names.
    Embedded,
    /// A thread dictionary: its `/F` is a bead.
    Thread,
    /// An outline item: the links between items are not followed.
    Item,
}

#[derive(Clone, Copy, Debug)]
struct Edge {
    to: u32,
    role: Role,
    /// From `/Contents` or `/Resources` of a page.
    drawn: bool,
}

/// What an object refers to, and what it is.
#[derive(Default)]
struct Node {
    edges: Vec<Edge>,
    stream: bool,
    image: bool,
}

/// An object a page reaches.
#[derive(Clone, Copy)]
struct Met {
    number: u32,
    /// Its place in the order of F.3.7.
    group: u8,
    drawn: bool,
}

/// The group of the content streams in the order of F.3.7.
const CONTENTS: u8 = 4;

/// The document with the values the linearized file has.
struct Source<'a> {
    store: &'a Store,
    plan: Plan<'a>,
    /// Objects the source does not have: the shared values of nodes.
    extra: BTreeMap<u32, Object>,
    /// Entries set in dictionaries of the source: the inherited attributes of pages, the shared
    /// values of nodes, `/T` of beads.
    set: BTreeMap<u32, Vec<(Name, Object)>>,
    /// New streams under Flate.
    packed: BTreeMap<u32, Vec<u8>>,
    nodes: RefCell<BTreeMap<(u32, Role), Rc<Node>>>,
}

impl Source<'_> {
    /// The object a reference names, if there is one.
    fn live(&self, id: ObjId) -> Option<u32> {
        let extra = id.r#gen == 0 && self.extra.contains_key(&id.num);
        (extra || self.plan.id(id.num) == Some(id)).then_some(id.num)
    }

    fn read(&self, number: u32) -> Result<Arc<Parsed>, Stop> {
        if let Some(value) = self.extra.get(&number) {
            return Ok(plain(value.clone(), 1));
        }
        let parsed = match self.plan.parsed(number) {
            Ok(parsed) => parsed,
            // An ordinary save writes the bytes of such an object as they are.
            Err(error) if error.kind == ErrorKind::Limit => return Err(error.into()),
            Err(error) => {
                return Err(Stop::Ordinary(format!(
                    "object {number} cannot be read: {error}"
                )));
            }
        };
        if let (Some(set), Body::Object(Object::Dict(dict))) = (self.set.get(&number), &parsed.body)
        {
            let mut dict = dict.clone();
            for (key, value) in set {
                dict.insert(key.clone(), value.clone());
            }
            return Ok(plain(Object::Dict(dict), parsed.items + set.len()));
        }
        Ok(parsed)
    }

    /// The dictionary a value is or refers to.
    fn dict(&self, value: Option<&Object>) -> Result<Option<Dict>, Stop> {
        Ok(match self.resolved(value)? {
            Some(Object::Dict(dict)) => Some(dict),
            _ => None,
        })
    }

    /// The value behind a reference; the references of a chain are followed as far as they are new.
    fn resolved(&self, value: Option<&Object>) -> Result<Option<Object>, Stop> {
        let mut value = value.cloned();
        let mut seen = BTreeSet::new();
        while let Some(Object::Ref(id)) = value {
            value = match self.live(id).filter(|number| seen.insert(*number)) {
                Some(number) => match &self.read(number)?.body {
                    Body::Object(object) => Some(object.clone()),
                    Body::Stream(_) => None,
                },
                None => None,
            };
        }
        Ok(value)
    }

    fn node(&self, number: u32, role: Role) -> Result<Rc<Node>, Stop> {
        if let Some(node) = self.nodes.borrow().get(&(number, role)) {
            return Ok(Rc::clone(node));
        }
        let parsed = self.read(number)?;
        let mut node = Node::default();
        match &parsed.body {
            Body::Object(object) => self.edges(object, role, &mut node.edges),
            Body::Stream(stream) => {
                node.stream = true;
                node.image =
                    stream.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image");
                // The output has a direct `/Length`.
                let mut dict = stream.dict.clone();
                dict.remove(b"Length");
                self.entries(&dict, Role::Plain, &mut node.edges);
            }
        }
        let node = Rc::new(node);
        self.nodes
            .borrow_mut()
            .insert((number, role), Rc::clone(&node));
        Ok(node)
    }

    /// The references of `value`, which is reached as `role`, in the order they stand in it.
    fn edges(&self, value: &Object, role: Role, out: &mut Vec<Edge>) {
        match value {
            Object::Ref(id) => out.extend(self.live(*id).map(|to| Edge {
                to,
                role,
                drawn: false,
            })),
            Object::Array(items) => {
                let role = match role {
                    Role::Annots | Role::Annot => Role::Annot,
                    Role::Beads | Role::Bead => Role::Bead,
                    Role::Contents | Role::Embedded => role,
                    _ => Role::Plain,
                };
                for item in items {
                    self.edges(item, role, out);
                }
            }
            Object::Dict(dict) => self.entries(dict, role, out),
            _ => {}
        }
    }

    fn entries(&self, dict: &Dict, role: Role, out: &mut Vec<Edge>) {
        let specification = is_file_specification(dict);
        for (key, value) in dict.iter() {
            let next = match (role, key.as_bytes()) {
                (Role::Page, b"Thumb")
                | (Role::Annots | Role::Annot, b"Parent")
                | (Role::Beads | Role::Bead, b"N" | b"V" | b"T" | b"P")
                | (Role::Thread, b"F")
                | (Role::Item, b"First" | b"Last" | b"Next" | b"Prev" | b"Parent") => continue,
                (Role::Page, b"Annots") => Role::Annots,
                (Role::Page, b"B") => Role::Beads,
                (Role::Page, b"Contents") => Role::Contents,
                (_, b"FontFile" | b"FontFile2" | b"FontFile3") => Role::FontFile,
                (_, b"EF" | b"RF") if specification => Role::Embedded,
                (Role::Embedded, _) => Role::Embedded,
                _ => Role::Plain,
            };
            let start = out.len();
            self.edges(value, next, out);
            if role == Role::Page && matches!(key.as_bytes(), b"Contents" | b"Resources") {
                for edge in out.iter_mut().skip(start) {
                    edge.drawn = true;
                }
            }
        }
    }

    /// Goes from `start` over references in preorder; `meet` tells whether to go on from an object.
    fn walk(
        &self,
        start: Vec<Edge>,
        mut meet: impl FnMut(Edge) -> Result<bool, Stop>,
    ) -> Result<(), Stop> {
        let mut stack = start;
        stack.reverse();
        while let Some(edge) = stack.pop() {
            if meet(edge)? {
                let node = self.node(edge.to, edge.role)?;
                stack.extend(node.edges.iter().rev().map(|next| Edge {
                    drawn: edge.drawn || next.drawn,
                    ..*next
                }));
            }
        }
        Ok(())
    }

    /// The objects reached from `value` by `keys` alone, through arrays, in preorder; `stop` are
    /// not entered.
    fn closure(
        &self,
        value: Option<&Object>,
        keys: &[&[u8]],
        stop: &BTreeSet<u32>,
    ) -> Result<Vec<u32>, Stop> {
        let mut seen = BTreeSet::new();
        let mut found = Vec::new();
        let mut stack: Vec<Object> = value.cloned().into_iter().collect();
        while let Some(value) = stack.pop() {
            match value {
                Object::Ref(id) => {
                    let Some(number) = self.live(id).filter(|number| !stop.contains(number)) else {
                        continue;
                    };
                    if !seen.insert(number) {
                        continue;
                    }
                    found.push(number);
                    if let Body::Object(object) = &self.read(number)?.body {
                        stack.push(object.clone());
                    }
                }
                Object::Array(mut items) => {
                    items.reverse();
                    stack.append(&mut items);
                }
                Object::Dict(dict) => {
                    stack.extend(keys.iter().rev().filter_map(|key| dict.get(key).cloned()));
                }
                _ => {}
            }
        }
        Ok(found)
    }

    /// `/T` of the beads that have none (F.3.7 b): the thread of `/Threads` whose ring they stand
    /// in, else the `/T` of another bead of the ring.
    fn beads(&mut self, threads: &[u32], pages: &[u32]) -> Result<(), Stop> {
        let mut starts = Vec::new();
        for &thread in threads {
            let first = match self
                .dict_of(thread)?
                .and_then(|dict| dict.get(b"F").cloned())
            {
                Some(Object::Ref(id)) => self.live(id),
                _ => None,
            };
            starts.extend(first.map(|first| (first, Some(ObjId::new(thread, 0)))));
        }
        // An array of beads that many pages name is read once.
        let mut arrays = BTreeSet::new();
        for &page in pages {
            let node = self.node(page, Role::Page)?;
            let named = node.edges.iter().filter(|edge| edge.role == Role::Beads);
            for edge in named.filter(|edge| arrays.insert(edge.to)) {
                let beads = self.node(edge.to, Role::Beads)?;
                let items = beads.edges.iter().filter(|edge| edge.role == Role::Bead);
                starts.extend(items.map(|edge| (edge.to, None)));
            }
            let direct = node.edges.iter().filter(|edge| edge.role == Role::Bead);
            starts.extend(direct.map(|edge| (edge.to, None)));
        }
        let mut seen = BTreeSet::new();
        for (start, thread) in starts {
            // With the generation of the source: `read` gives the value before the renumbering.
            let mut thread = thread.and_then(|thread| self.plan.id(thread.num));
            let mut without = Vec::new();
            let mut next = Some(start);
            while let Some(bead) = next.filter(|bead| seen.insert(*bead)) {
                let Some(dict) = self.dict_of(bead)? else {
                    break;
                };
                match dict.get(b"T") {
                    Some(Object::Ref(id)) if self.live(*id).is_some() => {
                        thread = thread.or(Some(*id));
                    }
                    Some(_) => {}
                    None => without.push(bead),
                }
                next = match dict.get(b"N") {
                    Some(Object::Ref(id)) => self.live(*id),
                    _ => None,
                };
            }
            if let Some(thread) = thread {
                for bead in without {
                    self.set
                        .entry(bead)
                        .or_default()
                        .push((Name::new("T"), Object::Ref(thread)));
                }
            }
        }
        // The values of the beads have changed.
        self.nodes.borrow_mut().clear();
        Ok(())
    }

    fn dict_of(&self, number: u32) -> Result<Option<Dict>, Stop> {
        Ok(match &self.read(number)?.body {
            Body::Object(Object::Dict(dict)) => Some(dict.clone()),
            _ => None,
        })
    }

    /// The outline items in the order of F.3.10: as displayed, then those of closed items.
    fn items(&self, root: Option<&Object>) -> Result<Vec<u32>, Stop> {
        let Some(outlines) = self.dict(root)? else {
            return Ok(Vec::new());
        };
        let link = |dict: &Dict, key: &[u8]| match dict.get(key) {
            Some(Object::Ref(id)) => self.live(*id),
            _ => None,
        };
        let mut seen = BTreeSet::new();
        let (mut shown, mut hidden) = (Vec::new(), Vec::new());
        if let Some(Object::Ref(id)) = root {
            shown.extend(self.live(*id));
            seen.extend(&shown);
        }
        let mut stack: Vec<(u32, bool)> = Vec::new();
        stack.extend(link(&outlines, b"First").map(|first| (first, true)));
        while let Some((number, open)) = stack.pop() {
            if !seen.insert(number) {
                continue;
            }
            let Some(item) = self.dict_of(number)? else {
                continue;
            };
            if open { &mut shown } else { &mut hidden }.push(number);
            let closed = item
                .get(b"Count")
                .and_then(Object::as_int)
                .is_some_and(|count| count < 0);
            stack.extend(link(&item, b"Next").map(|next| (next, open)));
            stack.extend(link(&item, b"First").map(|first| (first, open && !closed)));
        }
        shown.append(&mut hidden);
        Ok(shown)
    }

    /// The value with the numbers of the output; a reference to no object is `null` (7.3.10).
    fn mapped(&self, value: &Object, numbers: &BTreeMap<u32, u32>) -> Result<Object, Error> {
        Ok(match value {
            Object::Ref(id) => self
                .live(*id)
                .and_then(|number| numbers.get(&number))
                .map_or(Object::Null, |number| Object::Ref(ObjId::new(*number, 0))),
            Object::Array(items) => Object::Array(
                items
                    .iter()
                    .map(|item| self.mapped(item, numbers))
                    .collect::<Result<_, _>>()?,
            ),
            Object::Dict(dict) => Object::Dict(self.mapped_dict(dict, numbers)?),
            other => other.clone(),
        })
    }

    fn mapped_dict(&self, dict: &Dict, numbers: &BTreeMap<u32, u32>) -> Result<Dict, Error> {
        let mut pairs = Vec::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            pairs.push((key.clone(), self.mapped(value, numbers)?));
        }
        Dict::from_pairs(pairs)
    }

    /// Writes an object under its new number.
    fn write(
        &self,
        out: &mut Output,
        number: u32,
        numbers: &BTreeMap<u32, u32>,
        composed: Option<&mut Vec<(ObjId, Expected)>>,
    ) -> Result<(), Stop> {
        let id = new_id(number, numbers)?;
        let parsed = self.read(number)?;
        let expected = match &parsed.body {
            Body::Object(object) => {
                let value = self.mapped(object, numbers)?;
                out.value(id, &value)?;
                Expected::Object(plain(value, parsed.items))
            }
            Body::Stream(stream) => {
                let edit = match self.store.changes.get(&number) {
                    Some(Change::Value(value)) => value.data.as_ref(),
                    _ => None,
                };
                let mut dict = self.mapped_dict(&stream.dict, numbers)?;
                let data: &[u8] = match (edit, self.packed.get(&number)) {
                    (Some(StreamData::Plain(_)), Some(packed)) => {
                        dict.insert(Name::new("Filter"), Object::Name(Name::new("FlateDecode")));
                        packed
                    }
                    (Some(StreamData::Plain(bytes)), None) => bytes,
                    (Some(StreamData::Encoded(slice)), _) => slice,
                    (None, _) => &stream.data,
                };
                let dict = with_length(&dict, data.len())?;
                out.stream(id, &dict, data)?;
                Expected::Stream {
                    dict: Box::new(dict),
                    length: data.len(),
                }
            }
        };
        if let Some(composed) = composed {
            composed.push((id, expected));
        }
        out.settle()?;
        Ok(())
    }
}

fn plain(object: Object, items: usize) -> Arc<Parsed> {
    Arc::new(Parsed {
        body: Body::Object(object),
        warnings: Vec::new(),
        items,
    })
}

fn new_id(number: u32, numbers: &BTreeMap<u32, u32>) -> Result<ObjId, Error> {
    numbers
        .get(&number)
        .map(|number| ObjId::new(*number, 0))
        .ok_or_else(|| internal(format!("object {number} has no place in the file")))
}

/// A file specification dictionary (7.11.3): a font or an image may have the name `/EF` too.
fn is_file_specification(dict: &Dict) -> bool {
    matches!(
        dict.get(b"Type").and_then(Object::as_name),
        Some(b"Filespec" | b"F")
    ) || matches!(dict.get(b"F"), Some(Object::Str(_)))
        || matches!(dict.get(b"UF"), Some(Object::Str(_)))
}

/// A run of [`Order::objects`].
type Run = std::ops::Range<usize>;

/// The objects in the order of the file, and what the hint tables tell of them.
#[derive(Default)]
struct Order {
    objects: Vec<u32>,
    claimed: BTreeSet<u32>,
    /// Objects of part 4 and of part 6.
    document: usize,
    first_end: usize,
    /// The first page, then the others in page order.
    pages: Vec<PageRun>,
    /// Objects of part 6 that count as shared.
    first_shared: BTreeSet<u32>,
    shared: Run,
    thumbs: Vec<(u64, Run)>,
    thumbs_shared: Run,
    generic: Vec<(&'static str, Run)>,
    files: Vec<Run>,
}

struct PageRun {
    run: Run,
    /// The first and the last of its own content streams.
    contents: Option<(u32, u32)>,
    /// Objects of parts 6 and 8 it reaches; whether its contents or resources do.
    shared: Vec<(u32, bool)>,
}

impl Order {
    fn push(&mut self, number: u32) -> bool {
        let new = self.claimed.insert(number);
        if new {
            self.objects.push(number);
        }
        new
    }

    fn at(&self) -> usize {
        self.objects.len()
    }

    /// Everything unclaimed that `start` reaches. `stop` is not entered, and embedded file streams
    /// go to `files`.
    fn claim(
        &mut self,
        source: &Source<'_>,
        start: Vec<Edge>,
        stop: &[&BTreeSet<u32>],
        files: &mut Vec<u32>,
    ) -> Result<(), Stop> {
        source.walk(start, |edge| {
            if self.claimed.contains(&edge.to) || stop.iter().any(|stop| stop.contains(&edge.to)) {
                return Ok(false);
            }
            if edge.role == Role::Embedded && source.node(edge.to, edge.role)?.stream {
                files.push(edge.to);
                return Ok(false);
            }
            Ok(self.push(edge.to))
        })
    }
}

/// The objects of the document outside the pages by what they are.
struct Parts {
    catalog: Dict,
    root: u32,
    /// Part 4.
    document: Vec<u32>,
    nodes: Vec<u32>,
    threads: Vec<u32>,
    document_parts: Vec<u32>,
    structure: Vec<u32>,
    items: Vec<u32>,
    /// `/PageMode /UseOutlines`: the outline stands in part 6.
    open_outline: bool,
}

/// The edges of one entry of a dictionary.
fn entry(source: &Source<'_>, dict: Option<&Dict>, key: &[u8]) -> Vec<Edge> {
    let mut edges = Vec::new();
    if let Some(value) = dict.and_then(|dict| dict.get(key)) {
        source.edges(value, Role::Plain, &mut edges);
    }
    edges
}

fn parts(source: &mut Source<'_>, pages: &[u32]) -> Result<Parts, Stop> {
    let root = source.plan.root()?.num;
    let Some(catalog) = source.dict_of(root)? else {
        return Err(Stop::Ordinary(String::from("the catalog is no dictionary")));
    };
    let own: BTreeSet<u32> = pages.iter().copied().chain([root]).collect();
    let nodes = source.closure(catalog.get(b"Pages"), &[b"Kids"], &own)?;
    let document_parts = source.closure(
        catalog.get(b"DPartRoot"),
        &[b"DPartRootNode", b"DParts"],
        &own,
    )?;
    let mut threads = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(Object::Array(items)) = source.resolved(catalog.get(b"Threads"))? {
        for item in items {
            if let Object::Ref(id) = item
                && let Some(number) = source.live(id)
                && seen.insert(number)
                && source.dict_of(number)?.is_some()
            {
                threads.push(number);
            }
        }
    }
    source.beads(&threads, pages)?;
    let other: BTreeSet<u32> = own
        .iter()
        .chain(&nodes)
        .chain(&document_parts)
        .copied()
        .collect();
    let mut document = vec![root];
    let entries: [&[u8]; 5] = [
        b"ViewerPreferences",
        b"PageMode",
        b"Threads",
        b"OpenAction",
        b"AcroForm",
    ];
    for key in entries {
        if let Some(Object::Ref(id)) = catalog.get(key) {
            document.extend(source.live(*id));
        }
        if key == b"Threads" {
            document.extend(&threads);
        }
    }
    let mut seen = BTreeSet::new();
    document.retain(|number| seen.insert(*number) && (*number == root || !other.contains(number)));
    let page_mode = source.resolved(catalog.get(b"PageMode"))?;
    Ok(Parts {
        root,
        document,
        nodes,
        threads,
        document_parts,
        structure: source.closure(catalog.get(b"StructTreeRoot"), &[b"K"], &own)?,
        items: source.items(catalog.get(b"Outlines"))?,
        open_outline: page_mode.as_ref().and_then(Object::as_name) == Some(b"UseOutlines"),
        catalog,
    })
}

/// The references the walks of the pages may still take: a page goes through what it shares with
/// others again, so their work grows as pages times references.
struct Budget {
    left: usize,
    most: usize,
}

impl Budget {
    fn new(most: usize) -> Self {
        Self { left: most, most }
    }

    fn take(&mut self, references: usize) -> Result<(), Stop> {
        self.left = self.left.checked_sub(references).ok_or_else(|| {
            Stop::Ordinary(format!(
                "the pages lead over more than {} references, those of shared objects counted for each page",
                self.most
            ))
        })?;
        Ok(())
    }
}

/// How many pages reach an object, and which was the last.
struct Reach {
    pages: usize,
    last: usize,
    /// Whether a page other than the first one reaches it.
    other: bool,
}

/// The objects of every page in the order of the walk, and who reaches each object.
type Reached = (Vec<Vec<Met>>, BTreeMap<u32, Reach>);

/// What every page reaches (F.3.7).
fn reached(
    source: &Source<'_>,
    pages: &[u32],
    first: usize,
    closed: &BTreeSet<u32>,
    budget: &mut Budget,
) -> Result<Reached, Stop> {
    let mut reach: BTreeMap<u32, Reach> = BTreeMap::new();
    let mut met = Vec::with_capacity(pages.len());
    for (index, &page) in pages.iter().enumerate() {
        let node = source.node(page, Role::Page)?;
        // An annotation or a bead reached by another way first keeps its rules.
        let mut roles = BTreeMap::new();
        for edge in &node.edges {
            let inner = match edge.role {
                Role::Annot | Role::Bead => {
                    roles.insert(edge.to, edge.role);
                    continue;
                }
                Role::Annots | Role::Beads => source.node(edge.to, edge.role)?,
                _ => continue,
            };
            budget.take(inner.edges.len())?;
            let items = inner.edges.iter();
            roles.extend(
                items
                    .filter(|edge| edge.role != Role::Plain)
                    .map(|edge| (edge.to, edge.role)),
            );
        }
        let mut start = node.edges.clone();
        start.sort_by_key(|edge| !edge.drawn);
        let mut own = Vec::new();
        source.walk_as(start, &roles, budget, |edge, node| {
            if closed.contains(&edge.to) {
                return false;
            }
            match reach.get_mut(&edge.to) {
                Some(reach) if reach.last == index => return false,
                Some(reach) => {
                    reach.pages += 1;
                    reach.last = index;
                    reach.other |= index != first;
                }
                None => {
                    reach.insert(
                        edge.to,
                        Reach {
                            pages: 1,
                            last: index,
                            other: index != first,
                        },
                    );
                }
            }
            let group = match edge.role {
                Role::Annots | Role::Annot => 1,
                Role::Beads | Role::Bead => 2,
                Role::Contents => CONTENTS,
                Role::FontFile => 6,
                _ if node.image => 5,
                _ => 3,
            };
            own.push(Met {
                number: edge.to,
                group,
                drawn: edge.drawn,
            });
            true
        })?;
        own.sort_by_key(|met| met.group);
        met.push(own);
    }
    Ok((met, reach))
}

impl Source<'_> {
    /// [`Source::walk`] over the objects of a page: `roles` go before the role of a reference,
    /// `meet` sees the object, and every reference is taken from `budget`.
    fn walk_as(
        &self,
        start: Vec<Edge>,
        roles: &BTreeMap<u32, Role>,
        budget: &mut Budget,
        mut meet: impl FnMut(Edge, &Node) -> bool,
    ) -> Result<(), Stop> {
        let mut stack = start;
        stack.reverse();
        while let Some(mut edge) = stack.pop() {
            budget.take(1)?;
            if let Some(role) = roles.get(&edge.to) {
                edge.role = *role;
            }
            let node = self.node(edge.to, edge.role)?;
            if meet(edge, &node) {
                stack.extend(node.edges.iter().rev().map(|next| Edge {
                    drawn: edge.drawn,
                    ..*next
                }));
            }
        }
        Ok(())
    }
}

//
fn order(
    source: &Source<'_>,
    parts: &Parts,
    pages: &[u32],
    first: usize,
    strip: bool,
    trailer: &Dict,
) -> Result<Order, Stop> {
    let set = |numbers: &[u32]| -> BTreeSet<u32> { numbers.iter().copied().collect() };
    let mut closed: BTreeSet<u32> = pages.iter().copied().collect();
    closed.extend(&parts.nodes);
    closed.extend(&parts.document_parts);
    // What a page may show of part 4 is entered from it; the form, the threads and the catalog lead
    // to the whole document.
    let mut shut = closed.clone();
    shut.insert(parts.root);
    shut.extend(&parts.threads);
    for key in [&b"Threads"[..], b"AcroForm"] {
        if let Some(Object::Ref(id)) = parts.catalog.get(key) {
            shut.extend(source.live(*id));
        }
    }
    let mut budget = Budget::new(source.store.limits.chain_entries);
    let (met, reach) = reached(source, pages, first, &shut, &mut budget)?;
    let structure = set(&parts.structure);
    let items = set(&parts.items);
    let mut files = Vec::new();
    let mut order = Order::default();
    for &number in &parts.document {
        order.push(number);
    }
    order.document = order.at();

    // Part 6.
    let outline = |order: &mut Order, files: &mut Vec<u32>| -> Result<Run, Stop> {
        let start = order.at();
        for &item in &parts.items {
            if order.push(item) {
                let edges = source.node(item, Role::Item)?.edges.clone();
                order.claim(source, edges, &[&closed, &structure, &items], files)?;
            }
        }
        Ok(start..order.at())
    };
    let missing = || internal("no such page");
    let first_page = *pages.get(first).ok_or_else(missing)?;
    let first_met = met.get(first).ok_or_else(missing)?;
    order.push(first_page);
    for one in first_met {
        order.push(one.number);
    }
    if parts.open_outline {
        let run = outline(&mut order, &mut files)?;
        order.generic.push(("O", run));
    }
    order.first_end = order.at();
    let first_run = order.document..order.first_end;
    let shared = |number: &u32| pages.len() == 1 || reach.get(number).is_some_and(|one| one.other);
    let part = order.objects.get(first_run.clone()).unwrap_or_default();
    order.first_shared = part
        .iter()
        .copied()
        .filter(|number| shared(number))
        .collect();
    let first_objects = set(part);
    let contents = |order: &Order, run: &Run, met: &[Met]| -> Result<Option<(u32, u32)>, Stop> {
        let own = set(order.objects.get(run.clone()).unwrap_or_default());
        let mut streams = Vec::new();
        for one in met.iter().filter(|one| one.group == CONTENTS) {
            if own.contains(&one.number) && source.node(one.number, Role::Contents)?.stream {
                streams.push(one.number);
            }
        }
        Ok(streams.first().copied().zip(streams.last().copied()))
    };
    order.pages.push(PageRun {
        contents: contents(&order, &first_run, first_met)?,
        run: first_run,
        shared: Vec::new(),
    });

    // Part 7.
    for (&page, met) in pages
        .iter()
        .zip(&met)
        .enumerate()
        .filter_map(|(index, page)| (index != first).then_some(page))
    {
        let start = order.at();
        order.push(page);
        let mut shared = Vec::new();
        for one in met {
            let several = reach.get(&one.number).is_some_and(|one| one.pages > 1);
            if first_objects.contains(&one.number)
                || several && !order.claimed.contains(&one.number)
            {
                shared.push((one.number, one.drawn));
            } else {
                order.push(one.number);
            }
        }
        let run = start..order.at();
        order.pages.push(PageRun {
            contents: contents(&order, &run, met)?,
            run,
            shared,
        });
    }

    // Part 8.
    let start = order.at();
    for one in met.iter().flatten() {
        order.push(one.number);
    }
    order.shared = start..order.at();
    drop(met);

    // Part 9.
    let stop = [&closed, &structure, &items];
    for &node in &parts.nodes {
        if order.push(node) {
            let edges = source.node(node, Role::Plain)?.edges.clone();
            order.claim(source, edges, &stop, &mut files)?;
        }
    }
    thumbnails(source, &mut order, pages, &stop, &mut files, &mut budget)?;
    if !parts.open_outline {
        let run = outline(&mut order, &mut files)?;
        order.generic.push(("O", run));
    }
    let names = source.dict(parts.catalog.get(b"Names"))?;
    let catalog = Some(&parts.catalog);
    let mut information = Vec::new();
    for &thread in &parts.threads {
        information.extend(source.node(thread, Role::Thread)?.edges.iter().copied());
    }
    let mut destinations = entry(source, catalog, b"Dests");
    destinations.extend(entry(source, names.as_ref(), b"Dests"));
    let mut fields = Vec::new();
    match catalog.and_then(|catalog| catalog.get(b"AcroForm")) {
        Some(Object::Ref(id)) => {
            if let Some(form) = source.live(*id) {
                fields.extend(source.node(form, Role::Plain)?.edges.iter().copied());
            }
        }
        Some(form) => source.edges(form, Role::Plain, &mut fields),
        None => {}
    }
    for (key, start) in [
        ("A", information),
        ("E", destinations),
        ("I", entry(source, Some(trailer), b"Info")),
        ("V", fields),
    ] {
        let at = order.at();
        order.claim(source, start, &stop, &mut files)?;
        order.generic.push((key, at..order.at()));
    }
    let at = order.at();
    for &element in &parts.structure {
        if order.push(element) {
            let edges = source.node(element, Role::Plain)?.edges.clone();
            order.claim(source, edges, &[&closed, &structure], &mut files)?;
        }
    }
    order.generic.push(("C", at..order.at()));
    let at = order.at();
    let renditions = entry(source, names.as_ref(), b"Renditions");
    order.claim(source, renditions, &[&closed], &mut files)?;
    order.generic.push(("R", at..order.at()));

    // The categories after the embedded files tell of more of them, so they are claimed first.
    let before = order.at();
    order.claim(
        source,
        entry(source, catalog, b"PageLabels"),
        &[&closed],
        &mut files,
    )?;
    let labels = order.at();
    for &part in &parts.document_parts {
        if order.push(part) {
            let edges = source.node(part, Role::Plain)?.edges.clone();
            order.claim(source, edges, &[&closed], &mut files)?;
        }
    }
    let mut rest = Vec::new();
    source.edges(&Object::Dict(trailer.clone()), Role::Plain, &mut rest);
    for &number in &parts.document {
        rest.extend(source.node(number, Role::Plain)?.edges.iter().copied());
    }
    order.claim(source, rest, &[], &mut files)?;
    let mut later = order.objects.split_off(before);
    let labels = labels - before;
    let mut next = 0;
    while let Some(&file) = files.get(next) {
        next += 1;
        let start = order.at();
        if order.push(file) {
            let edges = source.node(file, Role::Embedded)?.edges.clone();
            order.claim(source, edges, &[], &mut files)?;
            order.files.push(start..order.at());
        }
    }
    let at = order.at();
    order.generic.push(("L", at..at + labels));
    order.objects.append(&mut later);
    if !strip {
        let unreached: Vec<u32> = source
            .plan
            .numbers()
            .chain(source.extra.keys().copied())
            .collect();
        for number in unreached {
            order.push(number);
        }
    }
    order.generic.retain(|(_, run)| !run.is_empty());
    Ok(order)
}

/// The thumbnails by page, then what several of them reach.
fn thumbnails(
    source: &Source<'_>,
    order: &mut Order,
    pages: &[u32],
    stop: &[&BTreeSet<u32>],
    files: &mut Vec<u32>,
    budget: &mut Budget,
) -> Result<(), Stop> {
    let mut found: Vec<(u64, Vec<u32>)> = Vec::new();
    let mut count: BTreeMap<u32, usize> = BTreeMap::new();
    let mut without = 0;
    for &page in pages {
        let start = entry(source, source.dict_of(page)?.as_ref(), b"Thumb");
        if start.is_empty() {
            without += 1;
            continue;
        }
        let mut own = Vec::new();
        let mut seen = BTreeSet::new();
        source.walk(start, |edge| {
            budget.take(1)?;
            let new = !order.claimed.contains(&edge.to)
                && !stop.iter().any(|stop| stop.contains(&edge.to))
                && seen.insert(edge.to);
            if new && edge.role == Role::Embedded && source.node(edge.to, edge.role)?.stream {
                files.push(edge.to);
                return Ok(false);
            }
            if new {
                own.push(edge.to);
                *count.entry(edge.to).or_default() += 1;
            }
            Ok(new)
        })?;
        found.push((without, own));
        without = 0;
    }
    let several = |number: &u32| count.get(number).is_some_and(|count| *count > 1);
    for (gap, own) in &found {
        let start = order.at();
        for number in own.iter().filter(|number| !several(number)) {
            order.push(*number);
        }
        order.thumbs.push((*gap, start..order.at()));
    }
    let start = order.at();
    for number in found.iter().flat_map(|(_, own)| own) {
        order.push(*number);
    }
    order.thumbs_shared = start..order.at();
    Ok(())
}

/// The first pass has only a length and a digest.
struct Nowhere;

impl Spools for Nowhere {
    fn create(&self) -> std::io::Result<Box<dyn Spool>> {
        Ok(Box::new(Self))
    }
}

impl Spool for Nowhere {
    fn append(&mut self, _: &[u8]) -> std::io::Result<()> {
        Ok(())
    }

    fn finish(&mut self) -> std::io::Result<Bytes> {
        Ok(Bytes::from(Vec::new()))
    }
}

/// Where the objects lie, the hint stream not counted: the position of the first object and the
/// lengths before every object, with the whole length at the end.
struct Lay {
    front: usize,
    starts: Vec<usize>,
    /// The new number of the first object of part 4 and of parts 7 to 9.
    document: u32,
    first_end: usize,
}

impl Lay {
    fn at(&self, index: usize) -> usize {
        let start = self.starts.get(index).or(self.starts.last());
        self.front + start.copied().unwrap_or(0)
    }

    fn length(&self, run: &Run) -> u64 {
        (self.at(run.end) - self.at(run.start)) as u64
    }

    /// The new number of the object at `index` of the order.
    fn number(&self, index: usize) -> u32 {
        let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        if index < self.first_end {
            self.document.saturating_add(count(index))
        } else {
            count(index - self.first_end).saturating_add(1)
        }
    }

    /// The four numbers of Table F.9; none for no objects.
    fn together(&self, run: &Run) -> Together {
        if run.is_empty() {
            return Together::default();
        }
        Together {
            first: self.number(run.start).into(),
            at: self.at(run.start) as u64,
            objects: run.len() as u64,
            length: self.length(run),
        }
    }
}

/// The numbers of the hint tables (F.4).
fn facts(source: &Source<'_>, order: &Order, lay: &Lay) -> Result<hint::Facts, Stop> {
    // The entries of the shared object table: the first page in runs, part 8 object by object.
    let mut groups: Vec<Run> = Vec::new();
    let mut entries: BTreeMap<u32, u64> = BTreeMap::new();
    let mut open = false;
    for index in order.document..order.first_end {
        let number = order.objects.get(index).copied().unwrap_or_default();
        let shared = order.first_shared.contains(&number);
        match groups.last_mut() {
            Some(group) if open && !shared => group.end = index + 1,
            _ => groups.push(index..index + 1),
        }
        open = !shared;
        entries.insert(number, groups.len() as u64 - 1);
    }
    let first_groups = groups.len();
    for index in order.shared.clone() {
        groups.push(index..index + 1);
        let number = order.objects.get(index).copied().unwrap_or_default();
        entries.insert(number, groups.len() as u64 - 1);
    }

    let mut pages = Vec::with_capacity(order.pages.len());
    for page in &order.pages {
        let own = order.objects.get(page.run.clone()).unwrap_or_default();
        let index = |number: u32| own.iter().position(|one| *one == number);
        let content = page
            .contents
            .and_then(|(first, last)| index(first).zip(index(last)))
            .map_or((0, 0), |(first, last)| {
                let run = page.run.start + first..page.run.start + last + 1;
                (lay.length(&(page.run.start..run.start)), lay.length(&run))
            });
        let mut shared: Vec<(u64, u64)> = page
            .shared
            .iter()
            .filter_map(|(number, drawn)| Some((*entries.get(number)?, if *drawn { 0 } else { 2 })))
            .collect();
        shared.sort_unstable();
        pages.push(PageFacts {
            objects: page.run.len() as u64,
            length: lay.length(&page.run),
            content,
            shared,
        });
    }

    let mut generic = Vec::new();
    for (key, run) in &order.generic {
        let shared = if matches!(*key, "V" | "C" | "R") {
            let mut found = BTreeSet::new();
            for number in order.objects.get(run.clone()).unwrap_or_default() {
                let node = source.node(*number, Role::Plain)?;
                let first = order.objects.get(order.document);
                let targets = node.edges.iter().filter(|edge| Some(&edge.to) != first);
                found.extend(targets.filter_map(|edge| entries.get(&edge.to).copied()));
            }
            Some(found.into_iter().collect())
        } else {
            None
        };
        generic.push((*key, lay.together(run), shared));
    }
    let shared = lay.together(&order.shared);
    let thumbs = (!order.thumbs.is_empty()).then(|| {
        let first = order.thumbs.first().map_or(0, |(_, run)| run.start);
        ThumbFacts {
            first: lay.number(first).into(),
            at: lay.at(first) as u64,
            pages: order
                .thumbs
                .iter()
                .map(|(gap, run)| (*gap, run.len() as u64, lay.length(run)))
                .collect(),
            shared: lay.together(&order.thumbs_shared),
        }
    });
    let files = order.files.first().map(|first| {
        let groups = order.files.iter().map(|run| FileFacts {
            stream: lay.number(run.start).into(),
            objects: run.len() as u64,
            length: lay.length(run),
        });
        (lay.at(first.start) as u64, groups.collect())
    });
    Ok(hint::Facts {
        pages,
        first_page: lay.at(order.document) as u64,
        groups: groups
            .iter()
            .map(|run| GroupFacts {
                objects: run.len() as u64,
                length: lay.length(run),
            })
            .collect(),
        first_groups,
        shared: (shared.first, shared.at),
        thumbs,
        generic,
        files,
    })
}

/// The front of the file, parts 1 to 3: its length does not depend on the positions.
struct Front<'a> {
    version: Version,
    lin: ObjId,
    first_page: u32,
    pages: usize,
    first: usize,
    /// The first trailer without `/Prev`.
    trailer: &'a Dict,
    rows: usize,
}

/// The positions the front tells.
#[derive(Default)]
struct Positions {
    length: usize,
    hint: (usize, usize),
    first_end: usize,
    /// The white space before the first row of the main table, and its `xref`.
    main_rows: usize,
    main: usize,
    /// The objects of the first table after the linearization dictionary.
    rows: Vec<usize>,
}

impl Front<'_> {
    /// The parts 1 to 3 and the position of the first table.
    fn write(&self, at: &Positions) -> Result<(Vec<u8>, usize), Error> {
        let mut out = Output::new(usize::MAX);
        out.header(self.version);
        let lin = out.begin(self.lin);
        let page = if self.first == 0 {
            String::new()
        } else {
            format!(" /P {}", self.first)
        };
        out.bytes.extend_from_slice(
            format!(
                "<< /Linearized 1 /L {:<WIDTH$} /H [{:<WIDTH$} {:<WIDTH$}] /O {} /E {:<WIDTH$} /N {} /T {:<WIDTH$}{page} >>\nendobj\n",
                at.length, at.hint.0, at.hint.1, self.first_page, at.first_end, self.pages, at.main_rows,
            )
            .as_bytes(),
        );
        let table = out.length();
        out.bytes
            .extend_from_slice(format!("xref\n{} {}\n", self.lin.num, self.rows + 1).as_bytes());
        for index in 0..=self.rows {
            let row = match index.checked_sub(1) {
                None => lin,
                Some(index) => at.rows.get(index).copied().unwrap_or(0),
            };
            out.bytes
                .extend_from_slice(format!("{row:010} 00000 n \n").as_bytes());
        }
        out.bytes.extend_from_slice(b"trailer\n");
        crate::write::dict(&mut out.bytes, self.trailer)?;
        if !out.bytes.ends_with(b">>") {
            return Err(internal("a trailer without its end"));
        }
        out.bytes.truncate(out.bytes.len() - 2);
        out.bytes
            .extend_from_slice(format!("\n/Prev {:<WIDTH$} >>\n", at.main).as_bytes());
        out.tail(0);
        Ok((out.bytes, table))
    }
}

/// The document with its new entries and objects.
fn source<'a>(
    store: &'a Store,
    options: &SaveOptions,
    linear: &Linear,
    compress: bool,
    warnings: &mut Vec<Warning>,
) -> Result<(Source<'a>, Vec<u32>), Stop> {
    let plan = Plan::prepared(store, options.strip_unreachable, warnings)?;
    let mut pages = Vec::with_capacity(linear.pages.len());
    let mut seen = BTreeSet::new();
    for page in &linear.pages {
        if plan.id(page.id.num) != Some(page.id) {
            return Err(
                internal(format!("page {} is no object of the output", page.id.num)).into(),
            );
        }
        if !seen.insert(page.id.num) {
            return Err(Stop::Ordinary(format!(
                "the page object {} stands in the page tree more than once",
                page.id.num
            )));
        }
        pages.push(page.id.num);
    }
    if linear.first >= pages.len() {
        return Err(Stop::Ordinary(String::from(
            "the document has no first page",
        )));
    }
    // After every number of the source and every number it refers to.
    let last = plan.numbers().last().unwrap_or(0);
    let base = [
        last.saturating_add(1),
        store.next_number(),
        store
            .referenced_above()
            .map_or(0, |number| number.saturating_add(1)),
    ]
    .into_iter()
    .max()
    .unwrap_or(1);
    let mut extra = BTreeMap::new();
    let mut set: BTreeMap<u32, Vec<(Name, Object)>> = BTreeMap::new();
    let mut ids = Vec::with_capacity(linear.shared.len());
    for (shared, number) in linear.shared.iter().zip(base..u32::MAX) {
        let reference = Object::Ref(ObjId::new(number, 0));
        extra.insert(number, shared.value.clone());
        if let Some(node) = shared.node {
            set.entry(node.num)
                .or_default()
                .push((shared.key.clone(), reference.clone()));
        }
        ids.push(reference);
    }
    if ids.len() < linear.shared.len() {
        return Err(limit("the object numbers of the output are outside u32").into());
    }
    for page in &linear.pages {
        for (key, value) in &page.inherited {
            let value = match value {
                Inherited::Value(value) => value.clone(),
                Inherited::Shared(index) => ids
                    .get(*index)
                    .cloned()
                    .ok_or_else(|| internal("no such shared value of a node"))?,
            };
            set.entry(page.id.num)
                .or_default()
                .push((key.clone(), value));
        }
    }
    let mut packed = BTreeMap::new();
    if compress {
        for number in plan.numbers() {
            if let Some(Change::Value(value)) = store.changes.get(&number)
                && let Some(StreamData::Plain(bytes)) = &value.data
            {
                packed.insert(number, pack::flate(bytes)?);
            }
        }
    }
    let source = Source {
        store,
        plan,
        extra,
        set,
        packed,
        nodes: RefCell::default(),
    };
    Ok((source, pages))
}

fn linearized(
    store: &Store,
    options: &SaveOptions,
    linear: &Linear,
    spools: Option<&dyn Spools>,
) -> Result<Saved, Stop> {
    let version = output_version(store, None);
    let effective = effective_version(store, version);
    let compress = options.compress && effective >= pack::FLATE;
    let mut warnings = Vec::new();
    let (mut source, pages) = source(store, options, linear, compress, &mut warnings)?;
    let parts = parts(&mut source, &pages)?;
    let old_trailer = trailer(store, 0)?;
    let order = order(
        &source,
        &parts,
        &pages,
        linear.first,
        options.strip_unreachable,
        &old_trailer,
    )?;

    // Numbers (F.3.1): parts 7 to 9 from 1, then the linearization dictionary, parts 4 and 6 and
    // the hint stream.
    let count = |value: usize| {
        u32::try_from(value).map_err(|_| limit("object numbers of the output outside u32"))
    };
    let second = order.at() - order.first_end;
    let size = order.at() + 3;
    if size > store.limits.entries {
        return Err(limit("/Size of the output exceeds the section entry limit").into());
    }
    let lin = ObjId::new(count(second + 1)?, 0);
    let hint_id = ObjId::new(count(size - 1)?, 0);
    let mut lay = Lay {
        front: 0,
        starts: Vec::with_capacity(order.at() + 1),
        document: count(second + 2)?,
        first_end: order.first_end,
    };
    let numbers: BTreeMap<u32, u32> = order
        .objects
        .iter()
        .enumerate()
        .map(|(index, number)| (*number, lay.number(index)))
        .collect();

    // The first pass: lengths and the digest.
    let mut measure = Output::of(store.limits.file_bytes, Some(&Nowhere))?;
    for &number in &order.objects {
        lay.starts.push(measure.length());
        source.write(&mut measure, number, &numbers, None)?;
    }
    lay.starts.push(measure.length());
    let mut head = source.mapped_dict(&trailer(store, count(size)?)?, &numbers)?;
    let mut digest = measure.digest();
    let mut without_id = Vec::new();
    crate::write::dict(&mut without_id, &head)?;
    digest.update(&without_id);
    let id = file_id_of(store, None, effective, first16(digest), &mut warnings);
    head.insert(Name::new("ID"), id);

    let front = Front {
        version,
        lin,
        first_page: lay.number(order.document),
        pages: pages.len(),
        first: linear.first,
        trailer: &head,
        rows: order.first_end + 1,
    };
    lay.front = front.write(&Positions::default())?.0.len();
    // Every position of the tables is below the length of the file.
    if lay.at(order.at()) > POSITIONS {
        return Err(too_long());
    }
    let (data, keys) = hint::tables(&facts(&source, &order, &lay)?);
    let hint_data = if compress { pack::flate(&data)? } else { data };
    let mut pairs = vec![(Name::new("Length"), Object::Int(0))];
    if compress {
        pairs.push((Name::new("Filter"), Object::Name(Name::new("FlateDecode"))));
    }
    for (key, at) in keys {
        let at = i64::try_from(at).map_err(|_| limit("a hint table outside i64"))?;
        pairs.push((Name::new(key), Object::Int(at)));
    }
    let hint_dict = with_length(&Dict::from_pairs(pairs)?, hint_data.len())?;
    let mut hint_stream = Output::new(usize::MAX);
    hint_stream.stream(hint_id, &hint_dict, &hint_data)?;
    let hint_length = hint_stream.length();
    let position = |index: usize| {
        lay.at(index)
            + if index >= order.document {
                hint_length
            } else {
                0
            }
    };
    let main = position(order.at());
    let opening = format!("xref\n0 {}\n", second + 1);
    let mut end = Output::new(usize::MAX);
    end.bytes.extend_from_slice(opening.as_bytes());
    end.bytes.extend_from_slice(b"0000000000 65535 f \n");
    for index in order.first_end..order.at() {
        let row = format!("{:010} 00000 n \n", position(index));
        end.bytes.extend_from_slice(row.as_bytes());
    }
    end.bytes
        .extend_from_slice(format!("trailer\n<< /Size {} >>\n", second + 1).as_bytes());
    let table = front.write(&Positions::default())?.1;
    end.tail(table);
    let length = main + end.bytes.len();
    if length > POSITIONS {
        return Err(too_long());
    }
    let hint_at = lay.at(order.document);
    let positions = Positions {
        length,
        hint: (hint_at, hint_length),
        first_end: position(order.first_end),
        main_rows: main + opening.len() - 1,
        main,
        rows: (0..order.first_end)
            .map(position)
            .chain([hint_at])
            .collect(),
    };

    // The second pass.
    let mut out = Output::of(store.limits.file_bytes, spools)?;
    let (bytes, _) = front.write(&positions)?;
    out.bytes.extend_from_slice(&bytes);
    out.settle()?;
    let mut composed = Vec::with_capacity(order.at() + 1);
    for (index, &number) in order.objects.iter().enumerate() {
        if index == order.document {
            out.bytes.append(&mut hint_stream.bytes);
            out.settle()?;
        }
        if out.length() != position(index) {
            return Err(internal(format!("object {number} is not where it was laid out")).into());
        }
        source.write(&mut out, number, &numbers, Some(&mut composed))?;
    }
    composed.push((
        hint_id,
        Expected::Stream {
            dict: Box::new(hint_dict),
            length: hint_data.len(),
        },
    ));
    for rows in end.bytes.chunks(super::ROWS) {
        out.bytes.extend_from_slice(rows);
        out.settle()?;
    }
    if out.length() != length {
        return Err(internal("the output is not as long as it was laid out").into());
    }
    let ledger = Ledger::new(&store.limits, length);
    ledger.charge(ledger::ROW, size, table)?;
    ledger.charge(ledger::BODY, size - 1, table)?;

    let (added, freed) = source.plan.added_and_freed();
    let left = source
        .plan
        .numbers()
        .filter(|number| !numbers.contains_key(number))
        .count();
    let root = new_id(parts.root, &numbers)?;
    let mut dropped = source.plan.into_dropped();
    dropped.unreachable += left;
    let summary = Summary {
        layout: Layout::Classic,
        version: effective,
        raw: 0,
        rewritten: order.at(),
        added,
        freed,
        dropped,
        object_streams: 0,
    };
    drop(source.nodes);
    drop(source.packed);
    let bytes = out.finish()?;
    if options.verify {
        let expect = Expect {
            size: count(size)?,
            root,
            entries: (1..count(size)?)
                .map(|number| (number, (0, Kind::Direct)))
                .collect(),
            sections: vec![table, main],
            composed,
            previous: Some(main),
        };
        verify::check(store, &bytes, &expect)?;
    }
    Ok(Saved {
        bytes,
        warnings,
        summary,
    })
}

fn too_long() -> Stop {
    Stop::Ordinary(format!(
        "a position in the file is above {POSITIONS}, the most the hint tables hold"
    ))
}
