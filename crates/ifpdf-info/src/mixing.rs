//! Mixing hints per ink (ISO 32000-2 §8.6.6.5, Tables 70 and 72; §14.11.5, Table 401): the
//! `/MixingHints` of the DeviceN and NChannel spaces installed on the pages and of the output
//! intents, read once per attributes dictionary, resolved per ink at the end of the call.
use std::collections::{BTreeMap, BTreeSet};

use ifpdf_content::{ColorSpace, Src, no_ink};
use ifpdf_model::{Document, Name, ObjId, Object, Value};

use crate::data::{DotGain, HintFrom, InkData, InkKind, MixingData, Pages, Solidity};
use crate::pages::{LIMIT, Sigs, push};
use crate::read::{Raw, Reader, VALUE};
use crate::{Sample, text};

/// Distinct attributes dictionaries read per call at most.
pub const MIXING_SPACES: usize = 4096;
/// Names of a `/PrintingOrder` kept at most.
pub const ORDER_NAMES: usize = 256;
/// Reads of the attributes of inline-image spaces per page at most.
const INLINE_PER_PAGE: usize = 256;

/// The identity of an attributes dictionary: its object, or its place in the object that holds it
/// (the value is kept, so the address is not reused).
#[derive(Clone, Debug)]
pub enum AttrKey {
    Object(ObjId),
    Inside {
        holder: ObjId,
        address: usize,
        _held: Value,
    },
}

impl AttrKey {
    fn rank(&self) -> (u8, u32, u16, usize) {
        match self {
            AttrKey::Object(id) => (0, id.num, id.r#gen, 0),
            AttrKey::Inside {
                holder, address, ..
            } => (1, holder.num, holder.r#gen, *address),
        }
    }
}

impl PartialEq for AttrKey {
    fn eq(&self, other: &AttrKey) -> bool {
        self.rank() == other.rank()
    }
}
impl Eq for AttrKey {}
impl PartialOrd for AttrKey {
    fn partial_cmp(&self, other: &AttrKey) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for AttrKey {
    fn cmp(&self, other: &AttrKey) -> std::cmp::Ordering {
        self.rank().cmp(&other.rank())
    }
}

/// A DeviceN space with attributes installed on a page: the attributes and the names.
#[derive(Debug)]
pub struct Installed {
    key: Option<AttrKey>,
    attributes: Src,
    names: Vec<Name>,
}

/// The DeviceN installations of one page, without repeats.
#[derive(Debug, Default)]
pub struct PageSpaces {
    pub list: Vec<Installed>,
    seen: BTreeSet<(AttrKey, Vec<Name>)>,
    inline: usize,
    pub inline_limited: bool,
}

impl PageSpaces {
    /// A DeviceN or NChannel space installed, itself or as the base of an Indexed or Pattern.
    pub fn track(&mut self, space: &ColorSpace) {
        let space = match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => &**base,
            other => other,
        };
        let ColorSpace::DeviceN {
            names,
            attributes: Some(attributes),
            ..
        } = space
        else {
            return;
        };
        let key = match attributes {
            Src::Value(value) => Some(match value.id() {
                Some(id) => AttrKey::Object(id),
                None => AttrKey::Inside {
                    holder: value.holder(),
                    address: value
                        .object()
                        .map_or(0, |object| std::ptr::from_ref(object) as usize),
                    _held: value.clone(),
                },
            }),
            Src::Inline(_) => None,
        };
        match &key {
            Some(key) => {
                if !self.seen.insert((key.clone(), names.clone())) {
                    return;
                }
            }
            None => {
                if self.inline >= INLINE_PER_PAGE {
                    self.inline_limited = true;
                    return;
                }
                self.inline += 1;
            }
        }
        self.list.push(Installed {
            key,
            attributes: attributes.clone(),
            names: names.clone(),
        });
    }
}

/// A value of a hint dictionary: in the file, or inline.
#[derive(Clone)]
enum Node {
    Value(Value),
    Direct(Object),
}

impl Node {
    fn object(&self) -> Option<&Object> {
        match self {
            Node::Value(value) => value.object(),
            Node::Direct(object) => Some(object),
        }
    }

    fn is_dict(&self) -> bool {
        match self {
            Node::Value(value) => value.dict().is_some(),
            Node::Direct(object) => object.as_dict().is_some(),
        }
    }
}

/// The hints of one source, read once.
#[derive(Debug, Default)]
struct Hints {
    /// `/Solidities`, a dictionary: name → the value (`None`: malformed).
    solidities: Option<BTreeMap<Vec<u8>, Option<f64>>>,
    /// `/PrintingOrder`, an array: its names (`None`: absent or malformed).
    order: Option<Vec<Vec<u8>>>,
    /// `/DotGain`, a dictionary: name → the samples.
    dot_gain: Option<BTreeMap<Vec<u8>, Option<Vec<f64>>>>,
}

/// The value of one source for one ink: the merge key of D2.
#[derive(Clone, Debug)]
struct Value4 {
    solidity: Option<Solidity>,
    order: Option<Vec<String>>,
    position: Option<u32>,
    dot_gain: Option<DotGain>,
}

impl Value4 {
    fn key(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match &self.solidity {
            Some(solidity) => {
                out.push(1 + solidity.from as u8);
                out.extend(solidity.value.to_bits().to_le_bytes());
            }
            None => out.push(0),
        }
        match &self.order {
            Some(order) => {
                out.push(1);
                out.extend((order.len() as u64).to_le_bytes());
                for name in order {
                    out.extend((name.len() as u64).to_le_bytes());
                    out.extend(name.as_bytes());
                }
            }
            None => out.push(0),
        }
        out.extend(self.position.map_or(u64::MAX, u64::from).to_le_bytes());
        match &self.dot_gain {
            Some(gain) => {
                out.push(1 + gain.from as u8);
                match &gain.samples {
                    Some(samples) => {
                        out.push(1);
                        for sample in samples {
                            out.extend(sample.to_bits().to_le_bytes());
                        }
                    }
                    None => out.push(0),
                }
            }
            None => out.push(0),
        }
        out
    }
}

/// A DeviceN source: the hints, the names of the space and its registration pages.
struct Space {
    hints: usize,
    names: Vec<Vec<u8>>,
    pages: Pages,
}

/// The mixing hints of a call.
#[derive(Default)]
pub struct Mixing {
    hints: Vec<Hints>,
    /// Attributes read → their hints (`None`: no `/MixingHints`).
    read: BTreeMap<AttrKey, Option<usize>>,
    spaces: Vec<Space>,
    by_space: BTreeMap<(usize, Vec<Vec<u8>>), usize>,
    intents: Vec<(u32, usize)>,
    /// Samples by function object.
    samples: BTreeMap<ObjId, Option<Vec<f64>>>,
    limited: bool,
}

impl Mixing {
    /// The `/MixingHints` of each output intent.
    pub fn intents(
        &mut self,
        doc: &Document,
        intents: &[ifpdf_model::OutputIntent],
        sample: Option<Sample>,
        sigs: &mut Sigs,
        notes: &mut Vec<Raw>,
    ) {
        let mut reader = Reader::new(doc);
        for (index, intent) in intents.iter().enumerate() {
            let what = format!("output intent {index} /MixingHints");
            let Some(found) = reader.get(&intent.value, b"MixingHints", &what) else {
                continue;
            };
            let hints = self.parse(&mut reader, Node::Value(found), &what, sample, sigs, true);
            if let Some(hints) = hints {
                self.hints.push(hints);
                self.intents.push((
                    u32::try_from(index).unwrap_or(u32::MAX),
                    self.hints.len() - 1,
                ));
            }
        }
        notes.append(&mut reader.notes);
    }

    /// The DeviceN installations of page `number`.
    pub fn page(
        &mut self,
        doc: &Document,
        number: u32,
        spaces: PageSpaces,
        sample: Option<Sample>,
        sigs: &mut Sigs,
        notes: &mut Vec<Raw>,
    ) {
        let mut reader = Reader::new(doc);
        if spaces.inline_limited {
            reader.note(
                LIMIT,
                format!(
                    "mixing hints: more than {INLINE_PER_PAGE} inline-image DeviceN spaces on the page; the further ones are not read"
                ),
            );
        }
        for installed in spaces.list {
            let hints = match &installed.key {
                Some(key) => match self.read.get(key) {
                    Some(found) => *found,
                    None => {
                        if self.read.len() >= MIXING_SPACES {
                            if !self.limited {
                                self.limited = true;
                                reader.note(
                                    LIMIT,
                                    format!(
                                        "mixing hints: more than {MIXING_SPACES} DeviceN attributes dictionaries in the call; the further ones are not read"
                                    ),
                                );
                            }
                            continue;
                        }
                        let found =
                            self.attributes(&mut reader, &installed.attributes, sample, sigs);
                        self.read.insert(key.clone(), found);
                        found
                    }
                },
                None => self.attributes(&mut reader, &installed.attributes, sample, sigs),
            };
            let Some(hints) = hints else {
                continue;
            };
            let names: Vec<Vec<u8>> = installed
                .names
                .iter()
                .map(|name| name.as_bytes().to_vec())
                .collect();
            let index = *self
                .by_space
                .entry((hints, names.clone()))
                .or_insert_with(|| {
                    self.spaces.push(Space {
                        hints,
                        names,
                        pages: Pages::new(),
                    });
                    self.spaces.len() - 1
                });
            if let Some(space) = self.spaces.get_mut(index) {
                push(&mut space.pages, number);
            }
        }
        notes.append(&mut reader.notes);
    }

    /// The hints of a DeviceN attributes dictionary; `None` without `/MixingHints`.
    fn attributes(
        &mut self,
        reader: &mut Reader<'_>,
        attributes: &Src,
        sample: Option<Sample>,
        sigs: &mut Sigs,
    ) -> Option<usize> {
        let what = "DeviceN attributes /MixingHints";
        let found = match attributes {
            Src::Value(value) => {
                let attributes = reader.deref(value.clone(), what)?;
                Node::Value(reader.get(&attributes, b"MixingHints", what)?)
            }
            Src::Inline(object) => Node::Direct(object.as_dict()?.get(b"MixingHints")?.clone()),
        };
        let hints = self.parse(reader, found, what, sample, sigs, false)?;
        self.hints.push(hints);
        Some(self.hints.len() - 1)
    }

    /// A `/MixingHints` dictionary; malformed: a note and an empty source.
    fn parse(
        &mut self,
        reader: &mut Reader<'_>,
        found: Node,
        what: &str,
        sample: Option<Sample>,
        sigs: &mut Sigs,
        intent: bool,
    ) -> Option<Hints> {
        if matches!(found.object(), Some(Object::Null)) {
            return None;
        }
        if !found.is_dict() {
            reader.note(VALUE, format!("{what}: not a dictionary"));
            return Some(Hints::default());
        }
        let mut hints = Hints::default();
        if let Some(solidities) = get(reader, &found, b"Solidities", what) {
            hints.solidities =
                entries(reader, &solidities, &format!("{what} /Solidities")).map(|list| {
                    list.into_iter()
                        .map(|(name, value)| {
                            let number = match value.object() {
                                Some(Object::Int(value)) => Some(*value as f64),
                                Some(Object::Real(value)) => Some(value.value()),
                                _ => None,
                            };
                            let number = number.filter(|number| (0.0..=1.0).contains(number));
                            if number.is_none() {
                                reader.note(
                                    VALUE,
                                    format!(
                                        "{what} /Solidities /{}: not a number in [0, 1]",
                                        text::name(&name)
                                    ),
                                );
                            }
                            (name, number)
                        })
                        .collect()
                });
        }
        if let Some(order) = get(reader, &found, b"PrintingOrder", what) {
            hints.order = names(reader, &order, &format!("{what} /PrintingOrder"));
        }
        if let Some(gain) = get(reader, &found, b"DotGain", what) {
            let place = format!("{what} /DotGain");
            if intent {
                reader.note(
                    VALUE,
                    format!(
                        "{place}: an output intent's /MixingHints shall not contain /DotGain (ISO 32000-2 §14.11.5, Table 401); read as given"
                    ),
                );
            }
            hints.dot_gain = entries(reader, &gain, &place).map(|list| {
                list.into_iter()
                    .map(|(name, function)| {
                        let samples = self.sample(reader, &function, sample, sigs);
                        if samples.is_none() && sample.is_some() {
                            reader.note(
                                VALUE,
                                format!(
                                    "{place} /{}: not sampled (not a 1 → 1 function, a parse error or the decompression budget)",
                                    text::name(&name)
                                ),
                            );
                        }
                        (name, samples)
                    })
                    .collect()
            });
        }
        Some(hints)
    }

    /// The samples of a function through the hook, cached by its object. The hook budget is gated
    /// as for the equivalents: when it runs out — `None` without a cache entry and a limit mark.
    fn sample(
        &mut self,
        reader: &mut Reader<'_>,
        function: &Node,
        sample: Option<Sample>,
        sigs: &mut Sigs,
    ) -> Option<Vec<f64>> {
        let hook = sample?;
        let Node::Value(function) = function else {
            return None;
        };
        let id = function.id();
        if let Some(id) = id
            && let Some(known) = self.samples.get(&id)
        {
            return known.clone();
        }
        if sigs.hook_work().left() == 0 {
            sigs.hook_limited = true;
            return None;
        }
        let found = hook(reader.doc, function, sigs.hook_work()).map(|values| {
            values
                .into_iter()
                .map(|value| (f64::from(value) * 10_000.0).round() / 10_000.0)
                .collect::<Vec<f64>>()
        });
        if found.is_none() && sigs.hook_work().left() == 0 {
            sigs.hook_limited = true;
            return None;
        }
        let found = found.filter(|values| values.len() == 256);
        if let Some(id) = id {
            self.samples.insert(id, found.clone());
        }
        found
    }

    /// The `mixing` of each spot and process ink of `inks` (the domain).
    pub fn apply(&self, inks: &mut [InkData]) {
        let domain: BTreeSet<Vec<u8>> = inks
            .iter()
            .filter(|ink| ink.kind != InkKind::All)
            .filter_map(|ink| crate::text::name_bytes(&ink.name).ok())
            .collect();
        for ink in inks.iter_mut() {
            if ink.kind == InkKind::All {
                continue;
            }
            let Ok(name) = crate::text::name_bytes(&ink.name) else {
                continue;
            };
            // (key, data, the lowest intent, the first page)
            let mut found: Vec<(Vec<u8>, MixingData, Option<u32>, u32)> = Vec::new();
            let mut add = |value: Value4, intent: Option<u32>, space: Option<&Space>| {
                let key = value.key();
                let at = match found.iter().position(|(known, ..)| *known == key) {
                    Some(at) => at,
                    None => {
                        found.push((
                            key,
                            MixingData {
                                intents: Vec::new(),
                                spaces: Vec::new(),
                                pages: Pages::new(),
                                solidity: value.solidity,
                                printing_order: value.order,
                                position: value.position,
                                dot_gain: value.dot_gain,
                            },
                            None,
                            u32::MAX,
                        ));
                        found.len() - 1
                    }
                };
                let Some((_, data, lowest, first)) = found.get_mut(at) else {
                    return;
                };
                if let Some(intent) = intent {
                    data.intents.push(intent);
                    *lowest = Some(lowest.map_or(intent, |known| known.min(intent)));
                }
                if let Some(space) = space {
                    let names: Vec<String> = space.names.iter().map(|n| text::name(n)).collect();
                    if !data.spaces.contains(&names) {
                        data.spaces.push(names);
                    }
                    for [from, to] in &space.pages {
                        for page in *from..=*to {
                            push(&mut data.pages, page);
                        }
                        *first = (*first).min(*from);
                    }
                }
            };
            for (intent, hints) in &self.intents {
                let Some(hints) = self.hints.get(*hints) else {
                    continue;
                };
                if let Some(value) = resolve(hints, &name, domain.contains(&name)) {
                    add(value, Some(*intent), None);
                }
            }
            for space in &self.spaces {
                let Some(hints) = self.hints.get(space.hints) else {
                    continue;
                };
                let scope = space
                    .names
                    .iter()
                    .any(|known| *known == name && !no_ink(known));
                if let Some(value) = resolve(hints, &name, scope) {
                    add(value, None, Some(space));
                }
            }
            found.sort_by_key(|(_, _, lowest, first)| match lowest {
                Some(intent) => (0, *intent, 0),
                None => (1, 0, *first),
            });
            ink.mixing = found.into_iter().map(|(_, data, ..)| data).collect();
        }
    }
}

/// The value one source gives an ink, if it reaches it (D2).
fn resolve(hints: &Hints, name: &[u8], scope: bool) -> Option<Value4> {
    let named = hints
        .solidities
        .as_ref()
        .is_some_and(|map| map.contains_key(name))
        || hints
            .dot_gain
            .as_ref()
            .is_some_and(|map| map.contains_key(name))
        || hints
            .order
            .as_ref()
            .is_some_and(|order| order.iter().any(|known| known == name));
    let default_gain = hints
        .dot_gain
        .as_ref()
        .and_then(|map| map.get(b"Default".as_slice()));
    let reached = scope && (hints.solidities.is_some() || default_gain.is_some());
    if !named && !reached {
        return None;
    }
    let solidity = hints
        .solidities
        .as_ref()
        .and_then(|map| match map.get(name) {
            Some(value) => value.map(|value| Solidity {
                value,
                from: HintFrom::Ink,
            }),
            None if scope => match map.get(b"Default".as_slice()) {
                Some(value) => value.map(|value| Solidity {
                    value,
                    from: HintFrom::Default,
                }),
                None => Some(Solidity {
                    value: 0.0,
                    from: HintFrom::Unspecified,
                }),
            },
            None => None,
        });
    let order = hints
        .order
        .as_ref()
        .map(|order| order.iter().map(|known| text::name(known)).collect());
    let position = hints.order.as_ref().and_then(|order| {
        order
            .iter()
            .position(|known| known == name)
            .and_then(|at| u32::try_from(at).ok())
    });
    let dot_gain = hints.dot_gain.as_ref().and_then(|map| match map.get(name) {
        Some(samples) => Some(DotGain {
            from: HintFrom::Ink,
            samples: samples.clone(),
        }),
        None if scope => map.get(b"Default".as_slice()).map(|samples| DotGain {
            from: HintFrom::Default,
            samples: samples.clone(),
        }),
        None => None,
    });
    Some(Value4 {
        solidity,
        order,
        position,
        dot_gain,
    })
}

/// A key of a hint dictionary, references resolved.
fn get(reader: &mut Reader<'_>, holder: &Node, key: &[u8], what: &str) -> Option<Node> {
    match holder {
        Node::Value(value) => reader.get(value, key, what).map(Node::Value),
        Node::Direct(object) => object.as_dict()?.get(key).cloned().map(Node::Direct),
    }
}

/// The entries of a dictionary, references resolved; not a dictionary: a note and `None`.
fn entries(reader: &mut Reader<'_>, dict: &Node, what: &str) -> Option<Vec<(Vec<u8>, Node)>> {
    let keys: Vec<Vec<u8>> = match dict {
        Node::Value(value) => value.dict().map(|dict| {
            dict.iter()
                .map(|(key, _)| key.as_bytes().to_vec())
                .collect()
        }),
        Node::Direct(object) => object.as_dict().map(|dict| {
            dict.iter()
                .map(|(key, _)| key.as_bytes().to_vec())
                .collect()
        }),
    }
    .or_else(|| {
        reader.note(VALUE, format!("{what}: not a dictionary"));
        None
    })?;
    let mut out = Vec::new();
    for key in keys {
        if let Some(found) = get(reader, dict, &key, what) {
            out.push((key, found));
        }
    }
    Some(out)
}

/// The names of an array, at most [`ORDER_NAMES`]; not an array: a note and `None`.
fn names(reader: &mut Reader<'_>, array: &Node, what: &str) -> Option<Vec<Vec<u8>>> {
    let count = match array.object() {
        Some(Object::Array(items)) => items.len(),
        _ => {
            reader.note(VALUE, format!("{what}: not an array"));
            return None;
        }
    };
    let mut out = Vec::new();
    for index in 0..count {
        let item = match array {
            Node::Value(value) => value
                .item(index)
                .and_then(|item| reader.deref(item, what))
                .map(Node::Value),
            Node::Direct(Object::Array(items)) => items.get(index).cloned().map(Node::Direct),
            Node::Direct(_) => None,
        };
        match item.as_ref().and_then(Node::object) {
            Some(Object::Name(name)) => {
                if out.len() >= ORDER_NAMES {
                    reader.note(
                        LIMIT,
                        format!("{what}: more than {ORDER_NAMES} names; the further ones are cut"),
                    );
                    break;
                }
                out.push(name.as_bytes().to_vec());
            }
            _ => reader.note(
                VALUE,
                format!("{what}: element {index} is not a name, skipped"),
            ),
        }
    }
    Some(out)
}
