//! Marked content of level A: the content pass of a level A part keeps the marked-content
//! stack (`BMC`, `BDC`, `EMC`) and reads the property lists of `BDC` and `DP`, inline or
//! by name in `/Properties` of the current resource dictionary (ISO 32000-1, 14.6.2).
//! Level B and U passes build no stack.
//!
//! Facts: `/Lang` of property lists that is not a language identifier (6.7.4-1; part 1:
//! 6.8.4-1) and, per open sequence, whether an `/ActualText` covers the shown text (14.9.4):
//! of the property list, or of the structure element that owns the `/MCID` of the sequence
//! (`/StructParents` of the page or form → `/ParentTree` of the structure tree root, 14.7.4.4).
//!
//! A sequence ends with the stream that opened it: it "shall be entirely contained within a single
//! content stream" (14.6.1), of whatever kind. The interpreter keeps one that a form or a `d0` glyph
//! left open, for that is how it paints broken input; here the question is whether the text has an
//! `/ActualText` by the standard, so the two differ on purpose.
//!
//! Work is bounded (principle 7): `/ParentTree` is indexed once per document, one step per
//! node and per `/Kids` or `/Nums` entry, a cycle in `/Kids` ending at the visited set;
//! property lists are read in place, never copied, and a named one once per frame (an
//! indirect one once per document), one step per list and per started 64 bytes of its
//! `/Lang`.
use std::collections::{HashMap, HashSet};

use ifpdf_cos::{Dict, ObjId, Object};
use ifpdf_model::{Category, Document, Resources, Value};

use super::fonts::First;
use super::objects::no_value;
use crate::chain;

/// Facts of the level A pass.
#[derive(Debug, Default)]
pub(crate) struct Marked {
    /// The pass keeps the stack (a level A part).
    pub on: bool,
    /// First property list `/Lang` that is not a language identifier, its value and the
    /// count of such lists.
    pub lang: Option<(First, String)>,
    pub lang_count: u64,
    /// `/ParentTree` values by `/StructParents` key, indexed once (`None`: not yet read).
    tree: Option<HashMap<i64, Slot>>,
    /// `/ActualText` of the owner by (`/StructParents` key, `/MCID`).
    owners: HashMap<(i64, i64), bool>,
    /// Facts of indirect property lists.
    lists: HashMap<ObjId, List>,
    /// Steps spent on `/ParentTree` nodes, owners and property lists, not yet charged.
    pub steps: u64,
    /// Steps the pass may still spend; past it the facts are cut.
    pub allowance: u64,
    /// The marked-content facts were cut (budget): their rules are not checked.
    pub cut: Option<String>,
}

/// A `/ParentTree` value: in place in an indirect node, or copied from a node that lies
/// directly in the catalog (the copy charged by its entries).
#[derive(Debug)]
enum Slot {
    At(Value),
    Copy(Object),
}

/// What the pass needs of a property list.
#[derive(Clone, Debug, Default)]
struct List {
    /// `/Lang` that is not a language identifier, for a message.
    lang: Option<String>,
    /// The list has `/ActualText`.
    actual: bool,
    /// `/MCID`, an integer.
    mcid: Option<i64>,
}

/// An object in place: a direct one borrowed, or the indirect object a reference names.
enum Item<'a> {
    Here(&'a Object),
    There(Value),
}

impl Item<'_> {
    fn object(&self) -> Option<&Object> {
        match self {
            Self::Here(object) => Some(object),
            Self::There(value) => value.object(),
        }
    }

    fn dict(&self) -> Option<&Dict> {
        match self {
            Self::Here(object) => object.as_dict(),
            Self::There(value) => value.dict(),
        }
    }
}

/// `object` at the end of its references.
fn held<'a>(doc: &Document, object: &'a Object) -> Option<Item<'a>> {
    match object {
        Object::Ref(id) => chain::value(doc, *id).map(Item::There),
        other => Some(Item::Here(other)),
    }
}

/// `value` at the end of its references.
fn follow<'a>(doc: &Document, value: Value) -> Option<Item<'a>> {
    match value.object() {
        Some(Object::Ref(id)) => chain::value(doc, *id).map(Item::There),
        _ => Some(Item::There(value)),
    }
}

/// The value of `key` in the dictionary `item`, a reference followed.
fn key<'a>(doc: &Document, item: &Item<'a>, key: &[u8]) -> Option<Item<'a>> {
    match item {
        Item::Here(object) => held(doc, object.as_dict()?.get(key)?),
        Item::There(value) => follow(doc, value.key(key)?),
    }
}

/// Element `index` of the array `item`, a reference followed.
fn at<'a>(doc: &Document, item: &Item<'a>, index: usize) -> Option<Item<'a>> {
    match item {
        Item::Here(Object::Array(items)) => held(doc, items.get(index)?),
        Item::Here(_) => None,
        Item::There(value) => follow(doc, value.item(index)?),
    }
}

/// An integer, direct or by reference; anything else is `None`.
fn integer(doc: &Document, object: &Object) -> Option<i64> {
    held(doc, object)?.object()?.as_int()
}

/// Whether `dict` has an `/ActualText`; one without a value covers nothing.
fn has_text(doc: &Document, dict: &Dict) -> bool {
    let text = dict.get(b"ActualText");
    text.is_some_and(|text| !no_value(doc, text))
}

/// One open frame: its resources, `/StructParents` and the named property lists read.
struct Frame<'s> {
    /// How many of the open sequences are of the streams around: those an `EMC` here did not end.
    depth: usize,
    resources: Option<Resources<'s>>,
    parents: Option<i64>,
    lists: HashMap<Vec<u8>, Option<List>>,
}

/// The stack of one page run.
pub(crate) struct Stack<'s> {
    doc: &'s Document,
    number: u8,
    /// The page, then forms, patterns, glyphs.
    frames: Vec<Frame<'s>>,
    /// Open sequences: whether each carries an `/ActualText`.
    open: Vec<bool>,
    /// Open sequences with an `/ActualText`.
    covered: usize,
    pub facts: &'s mut Marked,
}

impl<'s> Stack<'s> {
    pub(crate) fn new(
        doc: &'s Document,
        number: u8,
        resources: &Resources<'s>,
        struct_parents: Option<i64>,
        facts: &'s mut Marked,
    ) -> Self {
        Self {
            doc,
            number,
            frames: vec![Frame {
                depth: 0,
                resources: Some(resources.clone()),
                parents: struct_parents,
                lists: HashMap::new(),
            }],
            open: Vec::new(),
            covered: 0,
            facts,
        }
    }

    /// Text shown now is inside a sequence with an `/ActualText`.
    pub(crate) fn covered(&self) -> bool {
        self.covered > 0
    }

    /// A frame with its own resources (`None`: those of the caller) is entered.
    pub(crate) fn enter(&mut self, holder: Option<&Value>) {
        let doc = self.doc;
        let own =
            holder.and_then(|holder| Resources::of(doc, holder).ok().and_then(|read| read.value));
        let caller = self.frames.last();
        let resources = own.or_else(|| caller.and_then(|frame| frame.resources.clone()));
        let parents = holder
            .and_then(Value::dict)
            .and_then(|dict| dict.get(b"StructParents"))
            .and_then(|key| integer(doc, key))
            .or_else(|| caller.and_then(|frame| frame.parents));
        self.frames.push(Frame {
            depth: self.open.len(),
            resources,
            parents,
            lists: HashMap::new(),
        });
    }

    /// The frame of an annotation is entered: the content of the page is over, and what it left open.
    pub(crate) fn annotation(&mut self) {
        let depth = self.frames.last().map_or(0, |frame| frame.depth);
        self.close(depth);
        self.enter(None);
    }

    /// The stream of the frame is over: its own sequences end, those of the streams around that it
    /// ended stay so.
    pub(crate) fn leave(&mut self) {
        if self.frames.len() > 1
            && let Some(frame) = self.frames.pop()
        {
            self.close(frame.depth);
            self.lower();
        }
    }

    /// End the open sequences above `depth`.
    fn close(&mut self, depth: usize) {
        while self.open.len() > depth {
            self.covered -= usize::from(self.open.pop() == Some(true));
        }
    }

    /// The current frame has no more sequences of the streams around than are open.
    fn lower(&mut self) {
        let open = self.open.len();
        if let Some(frame) = self.frames.last_mut() {
            frame.depth = frame.depth.min(open);
        }
    }

    /// A marked-content operator of the run.
    pub(crate) fn operator(&mut self, name: &[u8], operands: &[Object], first: First) {
        match name {
            b"BMC" => self.open.push(false),
            b"BDC" | b"DP" => {
                let list = operands.get(1).and_then(|list| self.list(list));
                if let Some(text) = list.as_ref().and_then(|list| list.lang.as_ref()) {
                    self.facts.lang_count += 1;
                    if self.facts.lang.is_none() {
                        self.facts.lang = Some((first, text.clone()));
                    }
                }
                if name == b"BDC" {
                    let cover = list.is_some_and(|list| {
                        list.actual || list.mcid.is_some_and(|mcid| self.owner_text(mcid))
                    });
                    self.covered += usize::from(cover);
                    self.open.push(cover);
                }
            }
            b"EMC" => {
                self.close(self.open.len().saturating_sub(1));
                self.lower();
            }
            _ => {}
        }
    }

    /// The property list of `BDC` or `DP`: inline, or by name in `/Properties`.
    fn list(&mut self, list: &Object) -> Option<List> {
        let name = match list {
            Object::Dict(dict) => return self.read(dict),
            Object::Name(name) => name.as_bytes(),
            _ => return None,
        };
        let frame = self.frames.last()?;
        if let Some(known) = frame.lists.get(name) {
            return known.clone();
        }
        let value = frame.resources.as_ref().and_then(|resources| {
            resources
                .lookup(Category::Properties, name)
                .ok()
                .and_then(|read| read.value)
        });
        let read = match value.as_ref().map(|value| (value.id(), value.dict())) {
            Some((Some(id), _)) if self.facts.lists.contains_key(&id) => {
                self.facts.lists.get(&id).cloned()
            }
            Some((id, Some(dict))) => {
                let read = self.read(dict);
                if let (Some(id), Some(read)) = (id, &read) {
                    self.facts.lists.insert(id, read.clone());
                }
                read
            }
            _ => None,
        };
        if let Some(frame) = self.frames.last_mut() {
            frame.lists.insert(name.to_vec(), read.clone());
        }
        read
    }

    /// The facts of a property list, read in place: one step, and one per started 64 bytes
    /// of a string `/Lang`; `None` past the allowance.
    fn read(&mut self, dict: &Dict) -> Option<List> {
        let doc = self.doc;
        let lang = dict.get(b"Lang").map(|lang| held(doc, lang));
        let bytes = match lang.as_ref().and_then(|lang| lang.as_ref()?.object()) {
            Some(Object::Str(bytes)) => u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            _ => 0,
        };
        if !self.charge(1 + bytes.div_ceil(64)) {
            return None;
        }
        Some(List {
            lang: lang
                .and_then(|lang| bad_language(lang.as_ref().and_then(Item::object), self.number)),
            actual: has_text(doc, dict),
            mcid: dict.get(b"MCID").and_then(|mcid| integer(doc, mcid)),
        })
    }

    /// `/ActualText` of the structure element that owns `mcid` in the current frame.
    fn owner_text(&mut self, mcid: i64) -> bool {
        let Some(key) = self.frames.last().and_then(|frame| frame.parents) else {
            return false;
        };
        if let Some(known) = self.facts.owners.get(&(key, mcid)) {
            return *known;
        }
        let found = self.owner(key, mcid);
        self.facts.owners.insert((key, mcid), found);
        found
    }

    fn owner(&mut self, key: i64, mcid: i64) -> bool {
        if self.facts.tree.is_none() {
            let tree = self.index();
            self.facts.tree = Some(tree);
        }
        if !self.charge(1) {
            return false;
        }
        let doc = self.doc;
        let Some(slot) = self.facts.tree.as_ref().and_then(|tree| tree.get(&key)) else {
            return false;
        };
        let owners = match slot {
            Slot::At(value) => follow(doc, value.clone()),
            Slot::Copy(object) => held(doc, object),
        };
        let Some(owner) = owners.and_then(|owners| {
            usize::try_from(mcid)
                .ok()
                .and_then(|index| at(doc, &owners, index))
        }) else {
            return false;
        };
        owner.dict().is_some_and(|element| has_text(doc, element))
    }

    /// `/ParentTree` of the structure tree root as a map from key to value (ISO 32000-1,
    /// 7.9.7): every node once, the first value of a key kept; cut past the allowance.
    fn index(&mut self) -> HashMap<i64, Slot> {
        let doc = self.doc;
        let mut map = HashMap::new();
        let Some(root) = doc
            .catalog()
            .get(b"StructTreeRoot")
            .and_then(|root| held(doc, root))
        else {
            return map;
        };
        let Some(tree) = key(doc, &root, b"ParentTree") else {
            return map;
        };
        let mut seen: HashSet<ObjId> = HashSet::new();
        if let Item::There(value) = &tree
            && let Some(id) = value.id()
        {
            seen.insert(id);
        }
        let mut nodes = vec![tree];
        while let Some(node) = nodes.pop() {
            if !self.charge(1) {
                break;
            }
            if let Some(nums) = key(doc, &node, b"Nums") {
                let Some(Object::Array(items)) = nums.object() else {
                    continue;
                };
                if !self.charge(u64::try_from(items.len() / 2).unwrap_or(u64::MAX)) {
                    break;
                }
                for (index, [at_key, value]) in items.as_chunks::<2>().0.iter().enumerate() {
                    let Object::Int(number) = at_key else {
                        continue;
                    };
                    if map.contains_key(number) {
                        continue;
                    }
                    let slot = match &nums {
                        Item::There(array) => array.item(2 * index + 1).map(Slot::At),
                        Item::Here(_) => {
                            let size = match value {
                                Object::Array(items) => items.len(),
                                _ => 1,
                            };
                            self.charge(u64::try_from(size).unwrap_or(u64::MAX))
                                .then(|| Slot::Copy(value.clone()))
                        }
                    };
                    if let Some(slot) = slot {
                        map.insert(*number, slot);
                    }
                }
                continue;
            }
            let Some(kids) = key(doc, &node, b"Kids") else {
                continue;
            };
            let Some(Object::Array(items)) = kids.object() else {
                continue;
            };
            if !self.charge(u64::try_from(items.len()).unwrap_or(u64::MAX)) {
                break;
            }
            // Reversed onto the stack: the first kid is read first, its keys win.
            for (index, kid) in items.iter().enumerate().rev() {
                if let Object::Ref(id) = kid {
                    // Another name of a node seen: a chain to it.
                    let first = seen.insert(*id)
                        && chain::id(doc, kid).is_some_and(|end| end == *id || seen.insert(end));
                    if !first {
                        continue;
                    }
                }
                if let Some(kid) = at(doc, &kids, index) {
                    nodes.push(kid);
                }
            }
        }
        map
    }

    /// `steps` of the marked-content facts; `false` past the allowance (the facts are cut).
    fn charge(&mut self, steps: u64) -> bool {
        match self.facts.steps.checked_add(steps) {
            Some(total) if total <= self.facts.allowance => {
                self.facts.steps = total;
                true
            }
            _ => {
                self.facts
                    .cut
                    .get_or_insert_with(|| "marked content: over the step budget".to_owned());
                false
            }
        }
    }
}

/// A `/Lang` value that is not the empty text string or a language identifier, for a
/// message (its first 64 characters); `None` when it is one. Parts 2 and 3: RFC 3066 as ISO
/// 32000-1, 14.9.2.1 reads it (primary subtag 1–8 letters, further subtags 1–8 letters or
/// digits); part 1: RFC 1766, section 2 (subtags of letters only). One pass, no copy.
pub(crate) fn bad_language(value: Option<&Object>, number: u8) -> Option<String> {
    let Some(Object::Str(bytes)) = value else {
        return Some("not a text string".to_owned());
    };
    let mut chars = 0usize;
    let mut len = 0usize;
    let mut primary = true;
    let fits = text_chars(bytes).all(|c| {
        chars += 1;
        if c == '-' {
            primary = false;
            std::mem::replace(&mut len, 0) >= 1
        } else {
            len += 1;
            len <= 8 && (c.is_ascii_alphabetic() || (!primary && number != 1 && c.is_ascii_digit()))
        }
    });
    let good = chars == 0 || (fits && (1..=8).contains(&len));
    (!good).then(|| {
        let mut shown: String = text_chars(bytes).take(64).collect();
        if text_chars(bytes).nth(64).is_some() {
            shown.push('…');
        }
        format!("({shown})")
    })
}

/// Characters of a text string: UTF-16BE with its byte order mark, else PDFDocEncoding (ISO
/// 32000-1, 7.9.2.2); bytes past ASCII that PDFDocEncoding maps elsewhere stay non-ASCII.
fn text_chars(bytes: &[u8]) -> impl Iterator<Item = char> + '_ {
    let wide = bytes.strip_prefix(&[0xFE, 0xFF]);
    let units = wide.unwrap_or_default().chunks(2).map(|pair| match pair {
        [high, low] => u16::from_be_bytes([*high, *low]),
        [only] => u16::from(*only),
        _ => 0,
    });
    let narrow = if wide.is_some() { &[][..] } else { bytes };
    char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .chain(narrow.iter().map(|&byte| {
            if byte.is_ascii() {
                char::from(byte)
            } else {
                char::REPLACEMENT_CHARACTER
            }
        }))
}
