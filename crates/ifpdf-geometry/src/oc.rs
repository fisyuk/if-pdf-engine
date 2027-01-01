//! Optional content by the walker (D3; ISO 32000-2, 8.11.3, 14.6): the run-wide marked-content
//! stack mirrored from the operator events, the entries held by a frame (the `/OC` of a form or
//! image XObject, of an annotation), the interned membership lists and their visibility.
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ifpdf_model::{Document, ErrorKind, Layers, ObjId, Object, OcKind, Value, Warning};

use crate::{Error, OcEntry};

/// An entry of the run-wide stack: a membership entry (its index in [`Oc::entries`]) or a
/// neutral one. The stack is a persistent list: a push shares its tail.
#[derive(Debug)]
pub(crate) struct Mark {
    entry: Option<u32>,
    below: Option<Arc<Mark>>,
    /// The number of entries under this one.
    depth: usize,
    /// The nearest membership entry under this one: a walk of the stack skips neutral entries.
    near: Option<Arc<Mark>>,
    /// The id of the stack's membership entries up to this one (interned in [`Oc::trie`], 0:
    /// none), set at the push: a paint finds its list without a walk.
    list: u32,
}

/// A long stack is released by a loop, not by recursion: 100 000 nested `BDC` (the interpreter's
/// depth limit) do not overflow the stack (principle 7).
impl Drop for Mark {
    fn drop(&mut self) {
        // `near` points into `below`: dropping it first never releases a mark.
        self.near = None;
        let mut next = self.below.take();
        while let Some(mark) = next {
            next = match Arc::try_unwrap(mark) {
                Ok(mut mark) => {
                    mark.near = None;
                    mark.below.take()
                }
                Err(_) => None,
            };
        }
    }
}

/// The identity of an entry: its object, or the holder and place of a direct dictionary.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Key {
    Object(ObjId),
    Direct(ObjId, String),
}

/// The membership list of the stack's list id and the frame-held entries.
type Found = (Arc<[OcEntry]>, bool);

struct Memo {
    list: u32,
    held: Vec<(usize, u32)>,
    found: Found,
}

/// The elements of the `/OCGs` and `/VE` arrays the walk reads through the model, under
/// `Limits::content.items` as the interpreter's own reading is, in a count of its own.
struct Items {
    used: usize,
    limit: usize,
    /// The refusal of the count, kept beside the call: the model hands back an error of its own,
    /// whose code would be `pdf.limit`.
    refused: Option<Error>,
}

impl Items {
    /// `count` elements about to be read.
    fn spend(&mut self, count: usize) -> Result<(), ifpdf_model::Error> {
        let need = self.used.saturating_add(count);
        if need > self.limit {
            let what = String::from("elements of the optional content dictionaries");
            let refusal = ifpdf_model::Error {
                kind: ErrorKind::Limit,
                message: what.clone(),
                object: None,
                offset: None,
            };
            self.refused = Some(Error::Limit {
                what,
                need: need as u64,
                limit: self.limit as u64,
            });
            return Err(refusal);
        }
        self.used = need;
        Ok(())
    }

    /// The answer of a metered call: a refusal of this count goes first.
    fn answer<T>(&mut self, read: Result<T, ifpdf_model::Error>) -> Result<T, Error> {
        match self.refused.take() {
            Some(refused) => Err(refused),
            None => Ok(read?),
        }
    }
}

/// The marked-content state of the walk and the interned lists.
pub(crate) struct Oc<'d> {
    doc: &'d Document,
    layers: Layers<'d>,
    top: Option<Arc<Mark>>,
    /// Each entry, its visibility and its weight in `Limits::points` (one, and one per group of a
    /// membership dictionary).
    entries: Vec<(OcEntry, bool, u64)>,
    keys: BTreeMap<Key, u32>,
    /// The names of the groups by their object: one text for every entry and list that has it.
    names: HashMap<ObjId, Arc<str>>,
    lists: BTreeMap<Vec<u32>, Found>,
    /// The ids of the stacks' membership lists: (the id below, the entry) to the id.
    trie: HashMap<(u32, u32), u32>,
    /// The lists by the stack's list id and the frame-held entries: each is walked once.
    found: HashMap<(u32, Vec<(usize, u32)>), Found>,
    /// The last list by the stack's list id and the frame-held entries.
    memo: Option<Memo>,
    /// `Limits::points`: the interned entries alone may not pass it.
    limit: u64,
    items: Items,
    pub(crate) warnings: Vec<Warning>,
    /// Interned entries, counted in `Limits::points`.
    pub(crate) points: u64,
}

/// The value behind a chain of references; `None`: none, or it cannot be read.
pub(crate) fn resolve(doc: &Document, mut value: Value) -> Option<Value> {
    for _ in 0..8 {
        match value.object() {
            Some(Object::Ref(id)) => value = doc.value(*id).ok()??,
            _ => return Some(value),
        }
    }
    None
}

/// A text string (ISO 32000-2, 7.9.2.2) as text: UTF-16BE or UTF-8 by their marks, otherwise
/// each byte as its Latin-1 character.
fn text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair));
        return char::decode_utf16(units)
            .map(|unit| unit.unwrap_or('\u{FFFD}'))
            .collect();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

impl<'d> Oc<'d> {
    /// `limit` is `Limits::points`, `items` is `Limits::content.items`.
    pub(crate) fn new(doc: &'d Document, layers: Layers<'d>, limit: u64, items: usize) -> Oc<'d> {
        Oc {
            doc,
            layers,
            top: None,
            entries: Vec::new(),
            keys: BTreeMap::new(),
            names: HashMap::new(),
            lists: BTreeMap::new(),
            trie: HashMap::new(),
            found: HashMap::new(),
            memo: None,
            limit,
            items: Items {
                used: 0,
                limit: items,
                refused: None,
            },
            warnings: Vec::new(),
            points: 0,
        }
    }

    /// Charges `points` stored entries before they are made.
    fn charge(&mut self, points: u64) -> Result<(), Error> {
        let need = self.points.saturating_add(points);
        if need > self.limit {
            return Err(Error::Limit {
                what: String::from("points of the prepared page"),
                need,
                limit: self.limit,
            });
        }
        self.points = need;
        Ok(())
    }

    /// The number of entries of the stack.
    pub(crate) fn depth(&self) -> usize {
        self.top.as_ref().map_or(0, |mark| mark.depth + 1)
    }

    /// `BMC`, `BDC`: pushes `entry` (`None`: neutral).
    pub(crate) fn push(&mut self, entry: Option<u32>) {
        let depth = self.depth();
        let below = self.top.take();
        let (near, under) = below.as_ref().map_or((None, 0), |mark| {
            let near = if mark.entry.is_some() {
                Some(Arc::clone(mark))
            } else {
                mark.near.clone()
            };
            (near, mark.list)
        });
        let list = match entry {
            Some(entry) => {
                let next = u32::try_from(self.trie.len() + 1).unwrap_or(u32::MAX);
                *self.trie.entry((under, entry)).or_insert(next)
            }
            None => under,
        };
        self.top = Some(Arc::new(Mark {
            entry,
            below,
            depth,
            near,
            list,
        }));
    }

    /// `EMC`: pops the top entry, whichever stream pushed it; nothing on an empty stack.
    pub(crate) fn pop(&mut self) {
        if let Some(top) = self.top.take() {
            self.top = top.below.clone();
        }
    }

    /// The membership entry of the `/OC` value `found` (a dictionary that is not a stream), as
    /// the interpreter evaluates it; `None`: not a dictionary, the interpreter draws it.
    pub(crate) fn entry(&mut self, found: &Value) -> Result<Option<u32>, Error> {
        let Some(value) = resolve(self.doc, found.clone()) else {
            return Ok(None);
        };
        let Some(dict) = value.dict().filter(|_| value.stream().is_none()) else {
            return Ok(None);
        };
        let key = match value.id() {
            Some(id) => Key::Object(id),
            None => Key::Direct(value.holder(), format!("{:?}", value.path())),
        };
        if let Some(&at) = self.keys.get(&key) {
            return Ok(Some(at));
        }
        let raw = match value.id() {
            Some(id) => Object::Ref(id),
            None => value.object().cloned().unwrap_or(Object::Null),
        };
        let items = &mut self.items;
        let read = self
            .layers
            .visible_metered(&raw, &mut |count| items.spend(count));
        let read = items.answer(read)?;
        for warning in read.warnings {
            if !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
        }
        let ocmd = read.value.kind == Some(OcKind::Membership);
        let id_of = |id: ObjId| [id.num, u32::from(id.r#gen)];
        let groups = if ocmd {
            let named = self
                .layers
                .members_metered(&raw, &mut |count| items.spend(count));
            items.answer(named)?
        } else {
            Vec::new()
        };
        let weight = 1 + groups.len() as u64;
        self.charge(weight)?;
        let entry = if ocmd {
            let mut named = Vec::with_capacity(groups.len());
            for id in groups {
                named.push((id_of(id), self.group_name(id)?));
            }
            OcEntry::Membership {
                object: value.id().map(id_of),
                groups: named,
            }
        } else {
            let name = match value.id() {
                Some(id) => self.name(id, dict.get(b"Name"))?,
                None => self.held(dict.get(b"Name"))?,
            };
            OcEntry::Group {
                object: value.id().map_or([0, 0], id_of),
                name,
            }
        };
        let at = u32::try_from(self.entries.len()).unwrap_or(u32::MAX);
        self.entries.push((entry, read.value.visible, weight));
        self.keys.insert(key, at);
        Ok(Some(at))
    }

    /// The name of the group `id`, read once.
    fn group_name(&mut self, id: ObjId) -> Result<Arc<str>, Error> {
        if let Some(name) = self.names.get(&id) {
            return Ok(Arc::clone(name));
        }
        let value = self.doc.value(id).ok().flatten();
        let dict = value.as_ref().and_then(Value::dict);
        self.name(id, dict.and_then(|dict| dict.get(b"Name")))
    }

    /// The text of the group `id`, whose `/Name` is `name`.
    fn name(&mut self, id: ObjId, name: Option<&Object>) -> Result<Arc<str>, Error> {
        if let Some(name) = self.names.get(&id) {
            return Ok(Arc::clone(name));
        }
        let name = self.held(name)?;
        self.names.insert(id, Arc::clone(&name));
        Ok(name)
    }

    /// A name about to be held: each 16 bytes of its text count one, as those of an ink do.
    fn held(&mut self, name: Option<&Object>) -> Result<Arc<str>, Error> {
        let name = name_of(name);
        self.charge(name.len() as u64 / 16)?;
        Ok(Arc::from(name))
    }

    /// The membership list in effect with the frame-held entries `held` (each with the stack
    /// depth at its frame's entry), outermost first, and whether all of it is visible.
    pub(crate) fn list(&mut self, held: &[(usize, u32)]) -> Result<Found, Error> {
        let id = self.top.as_ref().map_or(0, |mark| mark.list);
        if let Some(memo) = &self.memo
            && memo.list == id
            && memo.held == held
        {
            return Ok(memo.found.clone());
        }
        let key = (id, held.to_vec());
        let found = match self.found.get(&key) {
            Some(found) => found.clone(),
            None => {
                let found = self.walk(held)?;
                self.found.insert(key, found.clone());
                found
            }
        };
        self.memo = Some(Memo {
            list: id,
            held: held.to_vec(),
            found: found.clone(),
        });
        Ok(found)
    }

    /// The list of [`Oc::list`] from the stack's membership entries.
    fn walk(&mut self, held: &[(usize, u32)]) -> Result<Found, Error> {
        let mut stack = Vec::new();
        let mut mark = self.top.as_deref().and_then(|top| {
            if top.entry.is_some() {
                Some(top)
            } else {
                top.near.as_deref()
            }
        });
        while let Some(at) = mark {
            if let Some(entry) = at.entry {
                stack.push((at.depth, entry));
            }
            mark = at.near.as_deref();
        }
        stack.reverse();
        // A frame-held entry stands after the stack entries pushed before its frame.
        let mut ids = Vec::with_capacity(stack.len() + held.len());
        let mut rest = held.iter().peekable();
        for (depth, entry) in stack {
            while let Some(&&(at, id)) = rest.peek() {
                if at > depth {
                    break;
                }
                ids.push(id);
                rest.next();
            }
            ids.push(entry);
        }
        ids.extend(rest.map(|&(_, id)| id));
        let found = match self.lists.get(&ids) {
            Some(found) => found.clone(),
            None => {
                let weight = ids
                    .iter()
                    .filter_map(|id| self.entries.get(*id as usize))
                    .map(|(_, _, weight)| *weight)
                    .fold(0u64, u64::saturating_add);
                self.charge(weight)?;
                let mut visible = true;
                let mut list = Vec::with_capacity(ids.len());
                for id in &ids {
                    if let Some((entry, shown, _)) = self.entries.get(*id as usize) {
                        list.push(entry.clone());
                        visible &= *shown;
                    }
                }
                let found = (Arc::from(list), visible);
                self.lists.insert(ids, found.clone());
                found
            }
        };
        Ok(found)
    }
}

fn name_of(name: Option<&Object>) -> String {
    match name {
        Some(Object::Str(bytes)) => text(bytes),
        _ => String::new(),
    }
}
