//! A layer configuration, `/D` or an entry of `/Configs`, as file information for a viewer's layer panel (ISO 32000-2
//! §8.11.4.3, Table 99): `/Name`, `/Order`, `/RBGroups` and `/Locked`. They change no drawing, so a
//! wrong part is skipped with a `pdf.oc` note, not refused, in every reading; Ghostscript reads
//! none of them.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_cos::{Error, Limits, ObjId, Object};

use super::{Layers, Of, Wrong};
use crate::Read;
use crate::read::{Got, Reader, SKIPPED, kind_of, limit, number, warning};
use crate::value::Value;

/// The layer configuration of `/D` ([`Layers::config`]). Indices are into [`Layers::groups`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LayerConfiguration {
    /// `/Name`: a text string as written.
    pub name: Option<Vec<u8>>,
    /// `/Order`: the tree listed in pre-order with levels. An entry's children are the entries
    /// that follow it with level + 1, up to the next entry whose level is at most its own.
    pub order: Vec<LayerOrder>,
    /// `/RBGroups`: the radio-button groups in order, each an OCG set listed once per OCG.
    pub rb_groups: Vec<Vec<usize>>,
    /// `/Locked`: the locked OCGs, each listed once.
    pub locked: Vec<usize>,
}

/// An entry of `/Order` ([`LayerConfiguration::order`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LayerOrder {
    /// The nesting level: 0 for the elements of `/Order` itself.
    pub level: usize,
    pub item: LayerItem,
}

/// What an `/Order` entry shows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LayerItem {
    /// An OCG, by its index into [`Layers::groups`].
    Group(usize),
    /// The text string that opens a nested array, as written: a label of the entries that follow
    /// it with level + 1.
    Label(Vec<u8>),
}

/// The keys of a configuration whose elements are counted and skipped.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Key {
    Order,
    RbGroups,
    Locked,
}

impl Key {
    fn name(self) -> &'static str {
        match self {
            Key::Order => "/Order",
            Key::RbGroups => "/RBGroups",
            Key::Locked => "/Locked",
        }
    }
}

/// Why an element is skipped (D4, D5).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Reason {
    /// An OCG that is not in `/OCGs`, a direct dictionary included.
    Outside,
    /// A text string that does not open a nested array.
    Text,
    /// An element of another kind.
    Kind,
    /// An indirect array already on the walk's path.
    Loop,
    /// An item of `/RBGroups` that is not an array.
    NotArray,
    /// An empty inner array of `/RBGroups`.
    Empty,
}

impl Reason {
    /// The `many` and `one` parts of [`Wrong::text`] and the clause.
    fn texts(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Reason::Outside => (
                "items are not OCGs of /OCGs",
                "item is not an OCG of /OCGs",
                "ISO 32000-2 Table 98: every OCG shall be included in /OCGs",
            ),
            Reason::Text => (
                "items are text strings that do not open a nested array",
                "item is a text string that does not open a nested array",
                "Table 99: only a nested array may start with a text string",
            ),
            Reason::Kind => (
                "items are of another kind",
                "item is of another kind",
                "Table 99",
            ),
            Reason::Loop => (
                "items are arrays that contain themselves",
                "item is an array that contains itself",
                "a loop",
            ),
            Reason::NotArray => (
                "items are not arrays",
                "item is not an array",
                "Table 99: an array of arrays",
            ),
            Reason::Empty => (
                "inner arrays are empty",
                "inner array is empty",
                "Table 99 as amended: no inner array shall be empty",
            ),
        }
    }
}

/// The place of a skipped element: the object that holds its array and its index there.
type At = (ObjId, usize);

/// The walk of one configuration dictionary, `/D` ([`Layers::config`]) or an entry of `/Configs`
/// ([`Layers::alternates`]): the reader, the OCG indices, the counts and the skips.
pub(super) struct Walk<'r, 'd> {
    reader: &'r mut Reader<'d>,
    index: &'r BTreeMap<ObjId, usize>,
    /// Which dictionary it is: an alternate counts its elements in the budget of the reader.
    of: Of,
    /// The dictionary's object: the place of the notes and refusals.
    place: Option<ObjId>,
    /// The elements of `/D` visited, against `Limits::items`.
    visited: usize,
    items: usize,
    depth: usize,
    /// The bytes of the labels taken, against `Limits::file_bytes`; in an alternate those of the
    /// names too, over the whole call.
    pub(super) bytes: usize,
    file_bytes: usize,
    skips: BTreeMap<(Key, Reason), Wrong<At>>,
}

/// What a dictionary holds; `None` where `/Order` or `/RBGroups` is absent.
pub(super) struct Walked {
    pub(super) name: Option<Vec<u8>>,
    pub(super) order: Option<Vec<LayerOrder>>,
    pub(super) rb_groups: Option<Vec<Vec<usize>>>,
    pub(super) locked: Vec<usize>,
}

/// An element of `/Order` or of a list of OCGs.
enum Met {
    /// An OCG of `/OCGs`, by its index.
    Group(usize),
    Other(Value),
}

/// An array of the `/Order` walk: its elements from `next`, at `level`.
struct Frame {
    array: Value,
    id: Option<ObjId>,
    level: usize,
    next: usize,
    len: usize,
    /// The previous element gave a layer entry.
    after_group: bool,
}

pub(super) fn length(value: &Value) -> usize {
    match value.object() {
        Some(Object::Array(items)) => items.len(),
        _ => 0,
    }
}

impl<'r, 'd> Walk<'r, 'd> {
    /// `index` gives the OCGs of `/OCGs` by number, `bytes` the bytes counted before this walk.
    pub(super) fn new(
        reader: &'r mut Reader<'d>,
        index: &'r BTreeMap<ObjId, usize>,
        of: Of,
        limits: &Limits,
        bytes: usize,
    ) -> Self {
        Walk {
            reader,
            index,
            of,
            place: None,
            visited: 0,
            items: limits.items,
            depth: limits.depth,
            bytes,
            file_bytes: limits.file_bytes,
            skips: BTreeMap::new(),
        }
    }

    /// The four keys of the dictionary `config`.
    pub(super) fn read(&mut self, config: &Value) -> Result<Walked, Error> {
        self.place = Some(config.holder());
        let name = self.name(config)?;
        let order = self.order(config)?;
        let rb_groups = self.rb_groups(config)?;
        let locked = match self.array(config, Key::Locked)? {
            Some(locked) => self.members(&locked, Key::Locked, &mut BTreeSet::new())?,
            None => Vec::new(),
        };
        self.finish();
        Ok(Walked {
            name,
            order,
            rb_groups,
            locked,
        })
    }

    fn note(&mut self, text: String) {
        let file = self.reader.file();
        self.reader.warn(warning(file, "pdf.oc", self.place, text));
    }

    /// One more element visited; beyond `Limits::items` a refusal (D4).
    fn visit(&mut self) -> Result<(), Error> {
        if self.of != Of::Default {
            return self.reader.charge(1, self.place);
        }
        self.visited += 1;
        if self.visited > self.items {
            return Err(limit(
                self.reader.file(),
                self.place,
                "too many elements of /Order, /RBGroups and /Locked in /D",
            ));
        }
        Ok(())
    }

    fn skip(&mut self, key: Key, reason: Reason, at: At, kind: &'static str) {
        self.skips.entry((key, reason)).or_default().add(at, kind);
    }

    /// The array of `key` in `config`: none where the key is absent (null or a missing object
    /// included, §7.3.7, §7.3.10) or, with a note, of another kind.
    fn array(&mut self, config: &Value, key: Key) -> Result<Option<Value>, Error> {
        let name = &key.name()[1..];
        let got = self.reader.key(config, name.as_bytes())?;
        let what = format!("{} in {}", key.name(), self.of);
        match self.reader.absent(got, self.place, &what) {
            Got::Found(found) if matches!(found.object(), Some(Object::Array(_))) => {
                Ok(Some(found))
            }
            Got::Found(found) => {
                let kind = kind_of(found.object());
                self.note(format!(
                    "{what} is not an array ({kind}): the key has no effect"
                ));
                Ok(None)
            }
            Got::Absent | Got::Missing(_) => Ok(None),
        }
    }

    /// Item `index` of `array` past its reference chain; none for a null or a missing object,
    /// the latter with `pdf.missing_object`.
    fn item(&mut self, array: &Value, index: usize, key: Key) -> Result<Option<Value>, Error> {
        match self.reader.item(array, index)? {
            Got::Found(found) if matches!(found.object(), Some(Object::Null)) => Ok(None),
            Got::Found(found) => Ok(Some(found)),
            Got::Missing(target) => {
                let what = format!("{} item", key.name());
                self.reader
                    .missing(Some(array.holder()), &what, target, SKIPPED);
                Ok(None)
            }
            Got::Absent => Ok(None),
        }
    }

    /// [`Walk::item`] with an OCG of `/OCGs` told by its number. In an alternate an element that
    /// names it itself is taken without a read, as `references` does it.
    fn met(&mut self, array: &Value, index: usize, key: Key) -> Result<Option<Met>, Error> {
        if self.of != Of::Default
            && let Some(Object::Array(items)) = array.object()
            && let Some(id) = items.get(index).and_then(Object::as_ref_id)
            && let Some(&group) = self.index.get(&id)
        {
            return Ok(Some(Met::Group(group)));
        }
        let found = self.item(array, index, key)?;
        Ok(found.map(|found| match self.group(&found) {
            Some(group) => Met::Group(group),
            None => Met::Other(found),
        }))
    }

    /// Count `bytes` of a label or a name; beyond `Limits::file_bytes` a refusal.
    fn copied(&mut self, bytes: usize) -> Result<(), Error> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > self.file_bytes {
            return Err(limit(
                self.reader.file(),
                self.place,
                format!(
                    "the labels of /Order in {} are longer than the file limit",
                    self.of
                ),
            ));
        }
        Ok(())
    }

    /// The OCG index of `found`, if it is listed in `/OCGs`.
    fn group(&self, found: &Value) -> Option<usize> {
        found.id().and_then(|id| self.index.get(&id).copied())
    }

    /// The label of a nested array: its first element past its reference chain, if it is a text
    /// string. Its bytes count against `Limits::file_bytes`: a shared string cannot be copied per
    /// entry without bound.
    fn label(&mut self, array: &Value) -> Result<Option<Vec<u8>>, Error> {
        if length(array) == 0 {
            return Ok(None);
        }
        let Got::Found(first) = self.reader.item(array, 0)? else {
            return Ok(None);
        };
        let Some(Object::Str(bytes)) = first.object() else {
            return Ok(None);
        };
        self.copied(bytes.len())?;
        Ok(Some(bytes.clone()))
    }

    /// `/Order` (D4): the tree in pre-order with levels, walked with an explicit stack; `None`
    /// where the key is absent.
    fn order(&mut self, config: &Value) -> Result<Option<Vec<LayerOrder>>, Error> {
        let mut out = Vec::new();
        let Some(top) = self.array(config, Key::Order)? else {
            return Ok(None);
        };
        let mut stack = vec![Frame {
            id: top.id(),
            len: length(&top),
            array: top,
            level: 0,
            next: 0,
            after_group: false,
        }];
        while let Some(frame) = stack.last_mut() {
            if frame.next >= frame.len {
                stack.pop();
                continue;
            }
            let index = frame.next;
            frame.next += 1;
            let level = frame.level;
            let after_group = std::mem::replace(&mut frame.after_group, false);
            let at = (frame.array.holder(), index);
            let array = frame.array.clone();
            self.visit()?;
            let found = match self.met(&array, index, Key::Order)? {
                None => continue,
                Some(Met::Group(group)) => {
                    out.push(LayerOrder {
                        level,
                        item: LayerItem::Group(group),
                    });
                    if let Some(frame) = stack.last_mut() {
                        frame.after_group = true;
                    }
                    continue;
                }
                Some(Met::Other(found)) => found,
            };
            match found.object() {
                Some(Object::Array(_)) => {
                    let id = found.id();
                    if id.is_some() && stack.iter().any(|frame| frame.id == id) {
                        self.skip(Key::Order, Reason::Loop, at, "array");
                        continue;
                    }
                    if stack.len() + 1 > self.depth {
                        return Err(limit(
                            self.reader.file(),
                            self.place,
                            format!(
                                "/Order in {}: arrays nested deeper than {} levels",
                                self.of, self.depth
                            ),
                        ));
                    }
                    let (level, next) = match self.label(&found)? {
                        // Example 1: a label at this level, the rest of the array below it.
                        Some(label) => {
                            self.visit()?;
                            out.push(LayerOrder {
                                level,
                                item: LayerItem::Label(label),
                            });
                            (level + 1, 1)
                        }
                        // Example 2: the sublayers of the layer before it.
                        None if after_group => (level + 1, 0),
                        // Its elements stand beside its siblings.
                        None => (level, 0),
                    };
                    stack.push(Frame {
                        id,
                        len: length(&found),
                        array: found,
                        level,
                        next,
                        after_group: false,
                    });
                }
                Some(Object::Dict(_)) => self.skip(Key::Order, Reason::Outside, at, "dictionary"),
                Some(Object::Str(_)) => self.skip(Key::Order, Reason::Text, at, "text string"),
                other => self.skip(Key::Order, Reason::Kind, at, kind_of(other)),
            }
        }
        Ok(Some(out))
    }

    /// The OCGs of `array` listed in `/OCGs`, each once (`seen`); others skipped with a note.
    fn members(
        &mut self,
        array: &Value,
        key: Key,
        seen: &mut BTreeSet<usize>,
    ) -> Result<Vec<usize>, Error> {
        let mut out = Vec::new();
        for index in 0..length(array) {
            self.visit()?;
            let at = (array.holder(), index);
            match self.met(array, index, key)? {
                None => {}
                Some(Met::Group(group)) => {
                    if seen.insert(group) {
                        out.push(group);
                    }
                }
                Some(Met::Other(found)) => match found.object() {
                    Some(Object::Dict(_)) => self.skip(key, Reason::Outside, at, "dictionary"),
                    other => self.skip(key, Reason::Kind, at, kind_of(other)),
                },
            }
        }
        Ok(out)
    }

    /// `/RBGroups` (D5): the inner arrays in order; an empty one, or one that skipping leaves
    /// empty, is not listed. `None` where the key is absent.
    fn rb_groups(&mut self, config: &Value) -> Result<Option<Vec<Vec<usize>>>, Error> {
        let mut out = Vec::new();
        let Some(array) = self.array(config, Key::RbGroups)? else {
            return Ok(None);
        };
        for index in 0..length(&array) {
            self.visit()?;
            let at = (array.holder(), index);
            let Some(found) = self.item(&array, index, Key::RbGroups)? else {
                continue;
            };
            match found.object() {
                Some(Object::Array(items)) if items.is_empty() => {
                    self.skip(Key::RbGroups, Reason::Empty, at, "array");
                }
                Some(Object::Array(_)) => {
                    let group = self.members(&found, Key::RbGroups, &mut BTreeSet::new())?;
                    if !group.is_empty() {
                        out.push(group);
                    }
                }
                other => self.skip(Key::RbGroups, Reason::NotArray, at, kind_of(other)),
            }
        }
        Ok(Some(out))
    }

    /// `/Name` (D5): a text string; another kind gives none, with a note.
    fn name(&mut self, config: &Value) -> Result<Option<Vec<u8>>, Error> {
        let got = self.reader.key(config, b"Name")?;
        let what = format!("/Name in {}", self.of);
        match self.reader.absent(got, self.place, &what) {
            Got::Found(found) => match found.object() {
                Some(Object::Str(bytes)) => {
                    if self.of != Of::Default {
                        self.copied(bytes.len())?;
                    }
                    Ok(Some(bytes.clone()))
                }
                other => {
                    let kind = kind_of(other);
                    self.note(format!("{what} is not a text string ({kind}): no name"));
                    Ok(None)
                }
            },
            Got::Absent | Got::Missing(_) => Ok(None),
        }
    }

    /// The notes of the skips: one per key and reason, with the count and the first place.
    fn finish(&mut self) {
        let skips = std::mem::take(&mut self.skips);
        let of = self.of;
        for ((key, reason), wrong) in skips {
            let (many, one, clause) = reason.texts();
            let place = |(holder, index): At| {
                format!("at index {index} of an array in object {}", number(holder))
            };
            if let Some(text) = wrong.text(many, one, place, |part, _| {
                format!("{} in {of}: {part}: skipped ({clause})", key.name())
            }) {
                self.note(text);
            }
        }
    }
}

impl Layers<'_> {
    /// The layer configuration of `/D` (ISO 32000-2 §8.11.4.3, Table 99) for a viewer's layer
    /// panel: `/Name`, `/Order` as a flat list with levels, `/RBGroups` and `/Locked`. Empty where
    /// the reading has no `/D` dictionary or no `/OCProperties`.
    ///
    /// The `/Order` walk: an OCG listed in `/OCGs` is a layer entry at the current level; a nested
    /// array that opens with a text string is a label entry at the current level, its other
    /// elements one level below (Example 1); another array right after a layer entry holds that
    /// layer's sublayers one level below (Example 2), any other array stands at its own level. A
    /// repeated OCG or array is listed at each place. An OCG not in `/OCGs`, a text string that
    /// does not open a nested array, an element of another kind and an array that contains itself
    /// are skipped with one `pdf.oc` note per key and reason. These keys change no drawing, so a
    /// wrong part is skipped, not refused, in every reading.
    ///
    /// `Err` (`pdf.limit`) where the arrays of `/Order` nest deeper than `Limits::depth`, where
    /// the elements of `/Order`, `/RBGroups` and `/Locked` visited, repeats included, are more
    /// than `Limits::items`, or where the labels' bytes are more than `Limits::file_bytes`; and a
    /// refusal of a reference chain that loops.
    pub fn config(&self) -> Result<Read<LayerConfiguration>, Error> {
        let mut reader = self.doc.reader();
        let mut out = LayerConfiguration::default();
        let Some(config) = self.config.as_ref().filter(|_| self.declared) else {
            return Ok(reader.finish(out));
        };
        let index = self.indices();
        let walked =
            Walk::new(&mut reader, &index, Of::Default, &self.doc.limits, 0).read(config)?;
        out.name = walked.name;
        out.order = walked.order.unwrap_or_default();
        out.rb_groups = walked.rb_groups.unwrap_or_default();
        out.locked = walked.locked;
        Ok(reader.finish(out))
    }

    /// The OCGs of [`Layers::groups`] by number.
    pub(super) fn indices(&self) -> BTreeMap<ObjId, usize> {
        self.groups
            .iter()
            .enumerate()
            .map(|(index, id)| (*id, index))
            .collect()
    }
}
