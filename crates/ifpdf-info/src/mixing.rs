//! Mixing hints per ink (ISO 32000-2 §8.6.6.5, Tables 70 and 72; §14.11.5, Table 401): the
//! `/MixingHints` of the DeviceN and NChannel spaces installed on the pages and of the output
//! intents, read once per attributes dictionary, resolved per ink at the end of the call.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Src, no_ink};
use ifpdf_host::Cancel;
use ifpdf_model::{Document, Name, ObjId, Object, Step, Value};

use crate::data::{DotGain, HintFrom, InkData, InkKind, MixingData, Pages, Solidity};
use crate::pages::{LIMIT, Sigs, note_name, push};
use crate::read::{Raw, Reader, VALUE};
use crate::texts::{PRICE, Texts};
use crate::values::{name_units, units};
use crate::{Sample, text};

/// Distinct attributes dictionaries read per call at most.
pub const MIXING_SPACES: usize = 4096;
/// What the hints of a call are read from at most: the dictionaries, the entries of
/// `/Solidities` and `/DotGain` and the names of the spaces by their `units`, the elements
/// of `/PrintingOrder`, [`SAMPLES`] for each function sampled.
pub const HINT_ITEMS: usize = 1 << 20;
/// The samples of a `/DotGain` function.
const SAMPLES: usize = 256;
/// Names of a `/PrintingOrder` kept at most.
pub const ORDER_NAMES: usize = 256;
/// Reads of the attributes of inline-image spaces per page at most.
const INLINE_PER_PAGE: usize = 256;

/// The identity of an attributes dictionary: its object, or its place in the object that holds it.
/// An address would not do: an object parsed again would be read, and paid, again.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum AttrKey {
    Object(ObjId),
    Inside { holder: ObjId, path: Vec<Step> },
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
                    path: value.path().to_vec(),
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

/// The hints of one source, read once. Orders and samples are numbers of [`Mixing::orders`] and
/// [`Mixing::gains`]: equal ones have one number.
#[derive(Debug, Default)]
struct Hints {
    /// `/Solidities`, a dictionary: name → the value (`None`: malformed).
    solidities: Option<BTreeMap<Name, Option<f64>>>,
    /// `/PrintingOrder`, an array (`None`: absent or malformed).
    order: Option<usize>,
    /// `/DotGain`, a dictionary: name → the samples.
    dot_gain: Option<BTreeMap<Name, Option<usize>>>,
    /// What the `/Default` entries say.
    default: Named,
}

/// A `/PrintingOrder`.
#[derive(Debug)]
struct Order {
    names: Vec<Name>,
    /// Name → its first index.
    positions: BTreeMap<Name, u32>,
    /// What the names take in the texts of the report.
    price: usize,
}

/// The names of a space and what they take in the texts of the report.
struct List {
    names: Vec<Name>,
    price: usize,
}

/// What the hints of a source say of one ink by its name.
#[derive(Clone, Copy, Debug, Default)]
struct Named {
    solidity: Option<Option<f64>>,
    position: Option<u32>,
    dot_gain: Option<Option<usize>>,
}

/// The value of one source for one ink; by [`Reached::key`] sources are merged (D2).
#[derive(Clone, Copy, Debug)]
struct Reached {
    solidity: Option<Solidity>,
    order: Option<usize>,
    position: Option<u32>,
    dot_gain: Option<(HintFrom, Option<usize>)>,
}

/// The solidity, the order, the position and the samples of a value.
type MergeKey = (
    Option<(u8, u64)>,
    Option<usize>,
    Option<u32>,
    Option<(u8, Option<usize>)>,
);

impl Reached {
    fn key(&self) -> MergeKey {
        (
            self.solidity
                .map(|solidity| (solidity.from as u8, solidity.value.to_bits())),
            self.order,
            self.position,
            self.dot_gain.map(|(from, samples)| (from as u8, samples)),
        )
    }
}

/// A DeviceN source: the hints, the number of its list of names and its registration pages.
struct Space {
    hints: usize,
    names: usize,
    pages: Pages,
}

/// The records of one ink while the sources are applied.
#[derive(Default)]
struct Records {
    /// Key → the index in `list`.
    known: BTreeMap<MergeKey, usize>,
    list: Vec<Record>,
}

struct Record {
    data: MixingData,
    /// The numbers of the lists in `data.spaces`.
    spaces: BTreeSet<usize>,
    /// The lowest intent and the first page.
    lowest: Option<u32>,
    first: u32,
}

/// The mixing hints of a call.
pub struct Mixing {
    hints: Vec<Hints>,
    orders: Vec<Order>,
    order_numbers: BTreeMap<Vec<Name>, usize>,
    /// Samples of `/DotGain` by their bits, and their numbers: one copy for both.
    gains: Vec<Arc<[u64]>>,
    gain_numbers: BTreeMap<Arc<[u64]>, usize>,
    /// Lists of names of spaces.
    lists: Vec<List>,
    list_numbers: BTreeMap<Vec<Name>, usize>,
    /// Attributes read → their hints (`None`: no `/MixingHints`).
    read: BTreeMap<AttrKey, Option<usize>>,
    spaces: Vec<Space>,
    /// The hints and the list of names → the space.
    by_space: BTreeMap<(usize, usize), usize>,
    intents: Vec<(u32, usize)>,
    /// Samples by function object.
    samples: BTreeMap<ObjId, Option<usize>>,
    /// What is left of [`HINT_ITEMS`].
    left: usize,
    limited: bool,
}

/// The bound of the hints was met: the dictionary is not read.
struct Past;

/// The number of `value` in `all`: that of an equal one, if there is one.
fn numbered<K: Ord, V>(
    numbers: &mut BTreeMap<K, usize>,
    all: &mut Vec<V>,
    key: K,
    value: impl FnOnce(&K) -> V,
) -> usize {
    if let Some(known) = numbers.get(&key) {
        return *known;
    }
    all.push(value(&key));
    numbers.insert(key, all.len() - 1);
    all.len() - 1
}

/// What a list of names takes in the texts of the report.
fn listed(names: &[Name]) -> usize {
    names.iter().fold(0, |sum: usize, name| {
        sum.saturating_add(PRICE.saturating_add(name.as_bytes().len()))
    })
}

/// What [`HINT_ITEMS`] counts of a hint dictionary: its keys.
fn keys_units(dict: &Node) -> usize {
    let dict = match dict {
        Node::Value(value) => value.dict(),
        Node::Direct(object) => object.as_dict(),
    };
    dict.map_or(0, |dict| {
        dict.iter().fold(0, |sum: usize, (key, _)| {
            sum.saturating_add(units(key.as_bytes()))
        })
    })
}

impl Mixing {
    /// `items` — [`HINT_ITEMS`].
    pub fn new(items: usize) -> Mixing {
        Mixing {
            hints: Vec::new(),
            orders: Vec::new(),
            order_numbers: BTreeMap::new(),
            gains: Vec::new(),
            gain_numbers: BTreeMap::new(),
            lists: Vec::new(),
            list_numbers: BTreeMap::new(),
            read: BTreeMap::new(),
            spaces: Vec::new(),
            by_space: BTreeMap::new(),
            intents: Vec::new(),
            samples: BTreeMap::new(),
            left: items,
            limited: false,
        }
    }

    /// Pays for what is walked next.
    fn pay(&mut self, items: usize) -> Result<(), Past> {
        self.left = self.left.checked_sub(items).ok_or(Past)?;
        Ok(())
    }

    /// A bound of the call is met: no hints are read after it. One note.
    fn end(&mut self, reader: &mut Reader<'_>) {
        if !self.limited {
            self.limited = true;
            reader.note(
                LIMIT,
                format!(
                    "mixing hints: more than {MIXING_SPACES} DeviceN attributes dictionaries, or more than {HINT_ITEMS} entries of hints, names of their spaces and samples of their functions, in the call; the further ones are not read"
                ),
            );
        }
    }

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
            let Ok(hints) = hints else {
                self.end(&mut reader);
                break;
            };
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
            let known = installed.key.as_ref().and_then(|key| self.read.get(key));
            let hints = match known {
                Some(found) => *found,
                None => {
                    if self.limited {
                        continue;
                    }
                    if installed.key.is_some() && self.read.len() >= MIXING_SPACES {
                        self.end(&mut reader);
                        continue;
                    }
                    let found = self.attributes(&mut reader, &installed.attributes, sample, sigs);
                    let Ok(found) = found else {
                        self.end(&mut reader);
                        continue;
                    };
                    if let Some(key) = installed.key {
                        self.read.insert(key, found);
                    }
                    found
                }
            };
            let Some(hints) = hints else {
                continue;
            };
            let known = (self.list_numbers.get(&installed.names))
                .and_then(|list| self.by_space.get(&(hints, *list)));
            let index = match known {
                Some(index) => *index,
                None => {
                    if self.limited {
                        continue;
                    }
                    if self.pay(name_units(&installed.names)).is_err() {
                        self.end(&mut reader);
                        continue;
                    }
                    let (numbers, lists) = (&mut self.list_numbers, &mut self.lists);
                    let names = numbered(numbers, lists, installed.names, |names| List {
                        price: listed(names),
                        names: names.clone(),
                    });
                    self.spaces.push(Space {
                        hints,
                        names,
                        pages: Pages::new(),
                    });
                    self.by_space.insert((hints, names), self.spaces.len() - 1);
                    self.spaces.len() - 1
                }
            };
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
    ) -> Result<Option<usize>, Past> {
        let what = "DeviceN attributes /MixingHints";
        let found = match attributes {
            Src::Value(value) => reader
                .deref(value.clone(), what)
                .and_then(|attributes| reader.get(&attributes, b"MixingHints", what))
                .map(Node::Value),
            Src::Inline(object) => (object.as_dict())
                .and_then(|dict| dict.get(b"MixingHints"))
                .map(|found| Node::Direct(found.clone())),
        };
        let Some(found) = found else {
            return Ok(None);
        };
        let hints = self.parse(reader, found, what, sample, sigs, false)?;
        Ok(hints.map(|hints| {
            self.hints.push(hints);
            self.hints.len() - 1
        }))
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
    ) -> Result<Option<Hints>, Past> {
        if matches!(found.object(), Some(Object::Null)) {
            return Ok(None);
        }
        self.pay(1)?;
        if !found.is_dict() {
            reader.note(VALUE, format!("{what}: not a dictionary"));
            return Ok(Some(Hints::default()));
        }
        let mut hints = Hints::default();
        if let Some(solidities) = get(reader, &found, b"Solidities", what) {
            self.pay(keys_units(&solidities))?;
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
                                        note_name(name.as_bytes())
                                    ),
                                );
                            }
                            (name, number)
                        })
                        .collect()
                });
        }
        if let Some(order) = get(reader, &found, b"PrintingOrder", what) {
            if let Some(Object::Array(items)) = order.object() {
                self.pay(items.len())?;
            }
            hints.order = names(reader, &order, &format!("{what} /PrintingOrder")).map(|names| {
                let (numbers, orders) = (&mut self.order_numbers, &mut self.orders);
                numbered(numbers, orders, names, |names| {
                    let mut positions = BTreeMap::new();
                    for (at, name) in (0u32..).zip(names) {
                        positions.entry(name.clone()).or_insert(at);
                    }
                    Order {
                        price: listed(names),
                        names: names.clone(),
                        positions,
                    }
                })
            });
        }
        if let Some(gain) = get(reader, &found, b"DotGain", what) {
            self.pay(keys_units(&gain))?;
            let place = format!("{what} /DotGain");
            if intent {
                reader.note(
                    VALUE,
                    format!(
                        "{place}: an output intent's /MixingHints shall not contain /DotGain (ISO 32000-2 §14.11.5, Table 401); read as given"
                    ),
                );
            }
            if let Some(list) = entries(reader, &gain, &place) {
                let mut gains = BTreeMap::new();
                for (name, function) in list {
                    let samples = self.sample(reader, &function, sample, sigs)?;
                    if samples.is_none() && sample.is_some() {
                        reader.note(
                            VALUE,
                            format!(
                                "{place} /{}: not sampled (not a 1 → 1 function, a parse error or the decompression budget)",
                                note_name(name.as_bytes())
                            ),
                        );
                    }
                    gains.insert(name, samples);
                }
                hints.dot_gain = Some(gains);
            }
        }
        let default = Name::new(*b"Default");
        hints.default = Named {
            solidity: (hints.solidities.as_ref()).and_then(|map| map.get(&default).copied()),
            position: None,
            dot_gain: (hints.dot_gain.as_ref()).and_then(|map| map.get(&default).copied()),
        };
        Ok(Some(hints))
    }

    /// The number of the samples of a function through the hook, cached by its object. The hook budget is gated
    /// as for the equivalents: when it runs out — `None` without a cache entry and a limit mark.
    /// A function not in the cache pays for its samples before they are made.
    fn sample(
        &mut self,
        reader: &mut Reader<'_>,
        function: &Node,
        sample: Option<Sample>,
        sigs: &mut Sigs,
    ) -> Result<Option<usize>, Past> {
        let (Some(hook), Node::Value(function)) = (sample, function) else {
            return Ok(None);
        };
        let id = function.id();
        if let Some(id) = id
            && let Some(known) = self.samples.get(&id)
        {
            return Ok(*known);
        }
        if sigs.hook_work().left() == 0 {
            sigs.hook_limited = true;
            return Ok(None);
        }
        self.pay(SAMPLES)?;
        let found = hook(reader.doc, function, sigs.hook_work()).map(|values| {
            values
                .into_iter()
                .map(|value| ((f64::from(value) * 10_000.0).round() / 10_000.0).to_bits())
                .collect::<Arc<[u64]>>()
        });
        if found.is_none() && sigs.hook_work().left() == 0 {
            sigs.hook_limited = true;
            return Ok(None);
        }
        let found = found
            .filter(|values| values.len() == SAMPLES)
            .map(|values| {
                let (numbers, gains) = (&mut self.gain_numbers, &mut self.gains);
                numbered(numbers, gains, values, Arc::clone)
            });
        if let Some(id) = id {
            self.samples.insert(id, found);
        }
        Ok(found)
    }

    /// The `mixing` of each spot and process ink of `inks` (the domain): one pass over the
    /// sources, each given to the inks it reaches. A source that `texts` cannot pay is given to
    /// none, and so are those after it. The caller looks at `cancel` after it.
    pub fn apply(&self, inks: &mut [InkData], texts: &mut Texts, cancel: &Cancel) {
        let mut domain: BTreeMap<Name, Vec<usize>> = BTreeMap::new();
        for (index, ink) in inks.iter().enumerate() {
            if ink.kind != InkKind::All
                && let Ok(name) = text::name_bytes(&ink.name)
            {
                domain.entry(Name::new(name)).or_default().push(index);
            }
        }
        let every: Vec<usize> = domain.values().flatten().copied().collect();
        let mut named: BTreeMap<usize, BTreeMap<usize, Named>> = BTreeMap::new();
        let mut scopes: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        let mut records: Vec<Records> = Vec::new();
        records.resize_with(inks.len(), Records::default);
        let intents = self
            .intents
            .iter()
            .map(|(at, hints)| (*hints, Some(*at), None));
        let spaces = self
            .spaces
            .iter()
            .map(|space| (space.hints, None, Some(space)));
        let count = self.intents.len() + self.spaces.len();
        for (done, (number, intent, space)) in intents.chain(spaces).enumerate() {
            if cancel.is_cancelled() {
                return;
            }
            let Some(hints) = self.hints.get(number) else {
                continue;
            };
            let named = named
                .entry(number)
                .or_insert_with(|| self.named(hints, &domain));
            let defaults = hints.solidities.is_some() || hints.default.dot_gain.is_some();
            // The inks a source reaches: by their names in the hints, and those in its scope.
            let mut reached: Vec<(usize, Reached)> = Vec::new();
            let scope = space.map(|space| {
                &*scopes
                    .entry(space.names)
                    .or_insert_with(|| self.scope(space.names, &domain))
            });
            for (index, by_name) in named.iter() {
                let inside = scope.is_none_or(|scope| scope.contains(index));
                reached.push((*index, self.resolve(hints, by_name, inside)));
            }
            if defaults {
                let mut rest = |index: &usize| {
                    if !named.contains_key(index) {
                        let value = self.resolve(hints, &Named::default(), true);
                        reached.push((*index, value));
                    }
                };
                match scope {
                    Some(scope) => scope.iter().for_each(&mut rest),
                    None => every.iter().for_each(&mut rest),
                }
            }
            #[cfg(test)]
            looked(2 * reached.len());
            let price = reached.iter().fold(0, |sum: usize, (index, value)| {
                let known = records
                    .get(*index)
                    .and_then(|all| all.list.get(*all.known.get(&value.key())?));
                sum.saturating_add(self.price(value, known, space))
            });
            if !texts.sources(price, count - done) {
                break;
            }
            for (index, value) in reached {
                if let Some(records) = records.get_mut(index) {
                    self.add(records, &value, intent, space);
                }
            }
        }
        for (ink, mut found) in inks.iter_mut().zip(records) {
            found.list.sort_by_key(|record| match record.lowest {
                Some(intent) => (0, intent, 0),
                None => (1, 0, record.first),
            });
            ink.mixing = found.list.into_iter().map(|record| record.data).collect();
        }
    }

    /// What `hints` say of the inks they name.
    fn named(&self, hints: &Hints, domain: &BTreeMap<Name, Vec<usize>>) -> BTreeMap<usize, Named> {
        let mut named: BTreeMap<usize, Named> = BTreeMap::new();
        let mut say = |name: &Name, set: &dyn Fn(&mut Named)| {
            #[cfg(test)]
            looked(1);
            for index in domain.get(name).into_iter().flatten() {
                set(named.entry(*index).or_default());
            }
        };
        for (name, solidity) in hints.solidities.iter().flatten() {
            say(name, &|named| named.solidity = Some(*solidity));
        }
        for (name, samples) in hints.dot_gain.iter().flatten() {
            say(name, &|named| named.dot_gain = Some(*samples));
        }
        let order = hints.order.and_then(|order| self.orders.get(order));
        for (name, position) in order.iter().flat_map(|order| &order.positions) {
            say(name, &|named| named.position = Some(*position));
        }
        named
    }

    /// The inks that the list `names` of a space names.
    fn scope(&self, names: usize, domain: &BTreeMap<Name, Vec<usize>>) -> BTreeSet<usize> {
        let names = (self.lists.get(names)).map_or(&[][..], |list| &list.names);
        #[cfg(test)]
        looked(names.len());
        names
            .iter()
            .filter(|name| !no_ink(name.as_bytes()))
            .filter_map(|name| domain.get(name))
            .flatten()
            .copied()
            .collect()
    }

    /// The value one source gives an ink it reaches (D2). `scope` — the source is an output intent
    /// or its space names the ink: then the defaults hold too.
    fn resolve(&self, hints: &Hints, named: &Named, scope: bool) -> Reached {
        let solidity = hints.solidities.as_ref().and_then(|_| {
            let (value, from) = match named.solidity {
                Some(value) => (value, HintFrom::Ink),
                None if scope => match hints.default.solidity {
                    Some(value) => (value, HintFrom::Default),
                    None => (Some(0.0), HintFrom::Unspecified),
                },
                None => (None, HintFrom::Unspecified),
            };
            value.map(|value| Solidity { value, from })
        });
        let dot_gain = match named.dot_gain {
            Some(samples) => Some((HintFrom::Ink, samples)),
            None if scope => (hints.default.dot_gain).map(|samples| (HintFrom::Default, samples)),
            None => None,
        };
        Reached {
            solidity,
            order: hints.order,
            position: named.position,
            dot_gain,
        }
    }

    /// What a source adds to the texts of the report with one ink: `known` — the record it joins.
    fn price(&self, value: &Reached, known: Option<&Record>, space: Option<&Space>) -> usize {
        let mut price = match space {
            Some(space) => PRICE.saturating_mul(space.pages.len()),
            None => PRICE,
        };
        if known.is_none() {
            let order = value.order.and_then(|order| self.orders.get(order));
            let samples = (value.dot_gain)
                .and_then(|(_, samples)| self.gains.get(samples?))
                .map_or(0, |samples| samples.len());
            price = price
                .saturating_add(order.map_or(0, |order| order.price))
                .saturating_add(PRICE.saturating_mul(samples));
        }
        if let Some(space) = space
            && known.is_none_or(|known| !known.spaces.contains(&space.names))
        {
            price = price.saturating_add(self.lists.get(space.names).map_or(0, |list| list.price));
        }
        price
    }

    /// Gives the value of a paid source to an ink: a record of its own, or one joined.
    fn add(
        &self,
        records: &mut Records,
        value: &Reached,
        intent: Option<u32>,
        space: Option<&Space>,
    ) {
        let spelled = |names: &[Name]| -> Vec<String> {
            names
                .iter()
                .map(|name| text::name(name.as_bytes()))
                .collect()
        };
        let Records { known, list } = records;
        let at = *known.entry(value.key()).or_insert_with(|| {
            let order = value.order.and_then(|order| self.orders.get(order));
            list.push(Record {
                data: MixingData {
                    intents: Vec::new(),
                    spaces: Vec::new(),
                    pages: Pages::new(),
                    solidity: value.solidity,
                    printing_order: order.map(|order| spelled(&order.names)),
                    position: value.position,
                    dot_gain: value.dot_gain.map(|(from, samples)| DotGain {
                        from,
                        samples: samples
                            .and_then(|samples| self.gains.get(samples))
                            .map(|samples| samples.iter().copied().map(f64::from_bits).collect()),
                    }),
                },
                spaces: BTreeSet::new(),
                lowest: None,
                first: u32::MAX,
            });
            list.len() - 1
        });
        let Some(record) = list.get_mut(at) else {
            return;
        };
        if let Some(intent) = intent {
            record.data.intents.push(intent);
            record.lowest = Some(record.lowest.map_or(intent, |known| known.min(intent)));
        }
        let Some(space) = space else {
            return;
        };
        if record.spaces.insert(space.names)
            && let Some(names) = self.lists.get(space.names)
        {
            record.data.spaces.push(spelled(&names.names));
        }
        for [from, to] in &space.pages {
            // As page by page: the first one joins the last range or begins one, the rest extend it.
            push(&mut record.data.pages, *from);
            if let Some([_, last]) = record.data.pages.last_mut() {
                *last = *to;
            }
            record.first = record.first.min(*from);
        }
    }
}

/// Names, spaces and inks looked at in [`Mixing::apply`].
#[cfg(test)]
fn looked(more: usize) {
    crate::texts::count::add(crate::texts::count::Kind::Mixed, more);
}

/// A key of a hint dictionary, references resolved.
fn get(reader: &mut Reader<'_>, holder: &Node, key: &[u8], what: &str) -> Option<Node> {
    match holder {
        Node::Value(value) => reader.get(value, key, what).map(Node::Value),
        Node::Direct(object) => object.as_dict()?.get(key).cloned().map(Node::Direct),
    }
}

/// The entries of a dictionary, references resolved; not a dictionary: a note and `None`.
fn entries(reader: &mut Reader<'_>, dict: &Node, what: &str) -> Option<Vec<(Name, Node)>> {
    let keys: Vec<Name> = match dict {
        Node::Value(value) => value
            .dict()
            .map(|dict| dict.iter().map(|(key, _)| key.clone()).collect()),
        Node::Direct(object) => object
            .as_dict()
            .map(|dict| dict.iter().map(|(key, _)| key.clone()).collect()),
    }
    .or_else(|| {
        reader.note(VALUE, format!("{what}: not a dictionary"));
        None
    })?;
    let mut out = Vec::new();
    for key in keys {
        if let Some(found) = get(reader, dict, key.as_bytes(), what) {
            out.push((key, found));
        }
    }
    Some(out)
}

/// The names of an array, at most [`ORDER_NAMES`]; not an array: a note and `None`.
fn names(reader: &mut Reader<'_>, array: &Node, what: &str) -> Option<Vec<Name>> {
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
                out.push(name.clone());
            }
            _ => reader.note(
                VALUE,
                format!("{what}: element {index} is not a name, skipped"),
            ),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::tests::{paged, paged_bytes, report, stream};
    use crate::texts::Bounds;
    use crate::texts::count::{Kind, take};
    use crate::{Report, Request};

    const TINT: &str = "<</FunctionType 2 /Domain [0 1] /N 1>>";

    /// 100 spaces of 8 names of their own with one attributes dictionary.
    #[test]
    fn shared_hints_are_applied_once() {
        let order: String = (0..64).map(|at| format!("/Ink{at} ")).collect();
        let mut objects = vec![
            (6, TINT.as_bytes().to_vec()),
            (
                7,
                format!(
                    "<</MixingHints <</Solidities <</Default 0.5>> /PrintingOrder [{order}]>>>>"
                )
                .into_bytes(),
            ),
        ];
        let (mut spaces, mut content) = (String::new(), String::new());
        for at in 0..100 {
            let names: String = (0..8)
                .map(|name| format!("/Ink{} ", at * 8 + name))
                .collect();
            objects.push((
                100 + at,
                format!("[/DeviceN [{names}] /DeviceGray 6 0 R 7 0 R]").into_bytes(),
            ));
            spaces.push_str(&format!("/S{at} {} 0 R ", 100 + at));
            content.push_str(&format!("/S{at} cs "));
        }
        objects.push((4, stream("", &content)));
        let keys = format!("/Contents 4 0 R /Resources <</ColorSpace <<{spaces}>>>>");
        let doc = paged(&[keys], &objects);
        take(Kind::Mixed);
        let report = report(&doc, &Request::default());
        let mixed = take(Kind::Mixed);
        assert_eq!(report.data.inks.len(), 800);
        // An ink of the order has one record of its own space and one of the others.
        let mixing: usize = report.data.inks.iter().map(|ink| ink.mixing.len()).sum();
        assert_eq!(mixing, 800 + 64);
        assert!(mixed <= 40_000, "{mixed}");
    }

    /// `spaces` of one name each, `/Ink0` on, over the attributes `attributes` gives by the index;
    /// every page of `pages` installs all of them.
    fn spaces(pages: usize, spaces: u32, attributes: impl Fn(u32) -> String) -> Vec<u8> {
        let mut objects = vec![(6, TINT.as_bytes().to_vec())];
        let entries: String = (0..100).map(|at| format!("/E{at} 0.5 ")).collect();
        objects.push((7, format!("<<{entries}>>").into_bytes()));
        let (mut keys, mut content) = (String::new(), String::new());
        for at in 0..spaces {
            keys.push_str(&format!(
                "/S{at} [/DeviceN [/Ink{at}] /DeviceGray 6 0 R {}] ",
                attributes(at)
            ));
            content.push_str(&format!("/S{at} cs "));
        }
        objects.push((4, stream("", &content)));
        objects.push((5, format!("<</ColorSpace <<{keys}>>>>").into_bytes()));
        paged_bytes(
            &vec!["/Contents 4 0 R /Resources 5 0 R".to_string(); pages],
            &objects,
        )
    }

    fn opened(bytes: Vec<u8>, limits: &ifpdf_model::Limits) -> Document {
        Document::open(ifpdf_model::Bytes::from(bytes), limits).expect("open")
    }

    fn hinted(doc: &Document, bounds: &Bounds) -> (Report, usize) {
        let request = Request::default();
        let report = crate::gather_within(doc, &request, &Cancel::new(), bounds).expect("info");
        let reached = report.data.inks.iter().filter(|ink| !ink.mixing.is_empty());
        let reached = reached.count();
        (report, reached)
    }

    fn told(report: &Report, start: &str) -> usize {
        let notes = report.notes.iter();
        notes.filter(|note| note.text.contains(start)).count()
    }

    /// T4: 50 attributes dictionaries on one `/Solidities` of 100 entries, each paid: 1 for the
    /// dictionary, 100 for the entries, 1 for the name of the space.
    #[test]
    fn hints_past_the_items_are_not_read() {
        let bounds = Bounds {
            hints: 1_000,
            ..Bounds::default()
        };
        let own = |_| "<</MixingHints <</Solidities 7 0 R>>>>".to_string();
        let doc = opened(spaces(1, 50, own), &Default::default());
        let (report, reached) = hinted(&doc, &bounds);
        assert_eq!((report.data.inks.len(), reached), (50, 9));
        assert_eq!(told(&report, "mixing hints: more than"), 1);
    }

    /// T4: a direct attributes dictionary is known by its place in each parse of its object.
    #[test]
    fn direct_hints_are_read_once_without_a_cache() {
        let bounds = Bounds {
            hints: 1_000,
            ..Bounds::default()
        };
        let own = |_| "<</MixingHints <</Solidities 7 0 R>>>>".to_string();
        let limits = ifpdf_model::Limits {
            cache_items: 0,
            ..Default::default()
        };
        let doc = opened(spaces(20, 1, own), &limits);
        let (report, reached) = hinted(&doc, &bounds);
        assert_eq!(reached, 1);
        assert_eq!(told(&report, "mixing hints: more than"), 0);
        assert_eq!(report.data.inks[0].mixing[0].pages, [[1, 20]]);
    }

    /// T4: a source is given to all the inks it reaches or to none, and none comes after it. The
    /// first source pays 100, 16 of them for its page; the second reaches three inks.
    #[test]
    fn a_source_past_the_texts_reaches_no_ink() {
        let own = |at: u32| match at {
            1 => "<</MixingHints <</Solidities <</Ink0 1 /Ink1 1 /Ink2 1>>>>>>".to_string(),
            _ => format!("<</MixingHints <</Solidities <</Ink{at} 0.5>>>>>>"),
        };
        let doc = opened(spaces(1, 4, own), &Default::default());
        // A source pays for each ink the name of its space, 4 and 16, and 16 for its page.
        let one = PRICE + 4 + PRICE;
        for (texts, records, last) in [
            (6 * one, 6, None),
            (4 * one, 4, Some("the mixing hints of the last 2 sources")),
            (3 * one, 1, Some("the mixing hints of the last 3 sources")),
        ] {
            let bounds = Bounds {
                texts,
                ..Bounds::default()
            };
            let (report, _) = hinted(&doc, &bounds);
            let found: usize = report.data.inks.iter().map(|ink| ink.mixing.len()).sum();
            assert_eq!(found, records, "{texts}: {:?}", report.notes);
            let note = report
                .notes
                .iter()
                .find(|note| note.text.starts_with("texts"));
            assert_eq!(
                note.and_then(|note| note.text.split("left out: ").nth(1)),
                last
            );
        }
    }

    /// T4: the flag set while the sources are applied stops them.
    #[test]
    fn a_set_flag_stops_the_sources() {
        let mut mixing = Mixing::new(HINT_ITEMS);
        mixing.hints.push(Hints {
            solidities: Some(BTreeMap::new()),
            ..Hints::default()
        });
        mixing.intents.push((0, 0));
        let own = |_| "<<>>".to_string();
        let doc = opened(spaces(1, 1, own), &Default::default());
        let mut inks = report(&doc, &Request::default()).data.inks;
        let cancel = Cancel::new();
        for (set, records) in [(false, 1), (true, 0)] {
            if set {
                cancel.cancel();
            }
            inks[0].mixing.clear();
            mixing.apply(&mut inks, &mut Texts::new(1_000), &cancel);
            assert_eq!(inks[0].mixing.len(), records);
        }
    }

    /// The first of the samples, by `/N` of the function.
    fn samples(
        _: &ifpdf_model::Document,
        function: &ifpdf_model::Value,
        _: &mut ifpdf_model::filter::Work,
    ) -> Option<Vec<f32>> {
        let end = function.dict()?.get(b"N")?.as_int()?;
        Some(vec![end as f32 / 8.0; 256])
    }

    /// The samples of the functions of `/DotGain` are paid before they are made, and kept once: of
    /// 20 functions, each with a value of its own, under one dictionary for each.
    #[test]
    fn samples_are_paid_before_they_are_made() {
        let gains: String = (0..20)
            .map(|at| format!("<</DotGain <</G <</FunctionType 2 /Domain [0 1] /N {at}>>>>>> "))
            .collect();
        let doc = paged(&[String::new()], &[(5, format!("[{gains}]").into_bytes())]);
        // A dictionary pays 1, its entry 1, the function 256: three fit in 1,000.
        let mut mixing = Mixing::new(1_000);
        let list = (doc.value(ObjId { num: 5, r#gen: 0 }))
            .expect("read")
            .expect("the list");
        let mut reader = Reader::new(&doc);
        let mut sigs = Sigs::default();
        let mut read = 0;
        for at in 0..20 {
            let found = Node::Value(list.item(at).expect("a dictionary"));
            let hints = mixing.parse(&mut reader, found, "", Some(samples), &mut sigs, false);
            if hints.is_err() {
                break;
            }
            read += 1;
        }
        let mut kept: BTreeMap<*const u64, usize> = BTreeMap::new();
        for samples in mixing.gains.iter().chain(mixing.gain_numbers.keys()) {
            kept.insert(samples.as_ptr(), samples.len());
        }
        assert_eq!((read, kept.values().sum()), (3, 3 * SAMPLES));
    }

    /// T4, guard: the hints of two intents, one malformed, and of spaces on interleaved pages, as
    /// the engine wrote them before the pass over the sources.
    #[test]
    fn mixing_of_many_sources_stays() {
        let gain = |n: u32| format!("<</FunctionType 2 /Domain [0 1] /N {n}>>");
        let order = "/PrintingOrder [/A /B /C]";
        let hints = [
            // Two dictionaries with equal values, and one of other gains.
            format!("<</MixingHints <</Solidities <</A 0.5 /D 1>> {order}>>>>"),
            format!("<</MixingHints <</Solidities <</A 0.5 /D 1>> {order}>>>>"),
            format!(
                "<</MixingHints <</DotGain <</B {} /Default {}>>>>>>",
                gain(1),
                gain(2)
            ),
        ];
        let intents = [
            format!(
                "<</Solidities <</Default 0.25>> /DotGain <</Default {}>>>>",
                gain(3)
            ),
            "<</Solidities <</A 7 /B 0.75>>>>".to_string(),
        ];
        let intents: String = intents
            .iter()
            .map(|hints| {
                format!("<</S /GTS_PDFX /OutputConditionIdentifier (X) /MixingHints {hints}>> ")
            })
            .collect();
        let mut objects = vec![
            (
                1,
                format!("<</Type /Catalog /Pages 2 0 R /OutputIntents [{intents}]>>").into_bytes(),
            ),
            (6, TINT.as_bytes().to_vec()),
        ];
        let names = ["/A /B", "/B /C", "/A /D"];
        for (at, (hints, names)) in (0u32..).zip(hints.iter().zip(names)) {
            objects.push((10 + at, hints.clone().into_bytes()));
            let space = format!("[/DeviceN [{names}] /DeviceGray 6 0 R {} 0 R]", 10 + at);
            objects.push((20 + at, space.into_bytes()));
        }
        let mut pages = Vec::new();
        for (at, set) in (100u32..).zip(["/S0", "/S1", "/S2 cs /S0", "/S1", "/S0"]) {
            objects.push((at, stream("", &format!("{set} cs"))));
            pages.push(format!(
                "/Contents {at} 0 R /Resources <</ColorSpace <</S0 20 0 R /S1 21 0 R /S2 22 0 R>>>>"
            ));
        }
        let doc = paged(&pages, &objects);
        let request = Request {
            sample: Some(samples),
            ..Request::default()
        };
        let report = report(&doc, &request);
        let found: Vec<String> = report
            .data
            .inks
            .iter()
            .flat_map(|ink| ink.mixing.iter().map(|mixing| (&ink.name, mixing)))
            .map(|(name, mixing)| {
                let gain = mixing.dot_gain.as_ref();
                let first = gain.map(|gain| (gain.from, gain.samples.as_ref().map(|all| all[0])));
                format!(
                    "{name} {:?} {:?} {:?} {:?} {:?} {:?} {first:?}",
                    mixing.intents,
                    mixing.spaces,
                    mixing.pages,
                    mixing
                        .solidity
                        .as_ref()
                        .map(|found| (found.value, found.from)),
                    mixing.printing_order,
                    mixing.position,
                )
            })
            .collect();
        assert_eq!(found, MIXED);
    }

    const MIXED: [&str; 16] = [
        "A [0] [] [] Some((0.25, Default)) None None Some((Default, Some(0.375)))",
        "A [1] [] [] None None None None",
        "A [] [[\"A\", \"B\"], [\"B\", \"C\"]] [[1, 1], [3, 3], [5, 5], [2, 2], [4, 4]] Some((0.5, Ink)) Some([\"A\", \"B\", \"C\"]) Some(0) None",
        "A [] [[\"A\", \"D\"]] [[3, 3]] None None None Some((Default, Some(0.25)))",
        "B [0] [] [] Some((0.25, Default)) None None Some((Default, Some(0.375)))",
        "B [1] [] [] Some((0.75, Ink)) None None None",
        "B [] [[\"A\", \"B\"], [\"B\", \"C\"]] [[1, 1], [3, 3], [5, 5], [2, 2], [4, 4]] Some((0.0, Unspecified)) Some([\"A\", \"B\", \"C\"]) Some(1) None",
        "B [] [[\"A\", \"D\"]] [[3, 3]] None None None Some((Ink, Some(0.125)))",
        "C [0] [] [] Some((0.25, Default)) None None Some((Default, Some(0.375)))",
        "C [1] [] [] Some((0.0, Unspecified)) None None None",
        "C [] [[\"A\", \"B\"]] [[1, 1], [3, 3], [5, 5]] None Some([\"A\", \"B\", \"C\"]) Some(2) None",
        "C [] [[\"B\", \"C\"]] [[2, 2], [4, 4]] Some((0.0, Unspecified)) Some([\"A\", \"B\", \"C\"]) Some(2) None",
        "D [0] [] [] Some((0.25, Default)) None None Some((Default, Some(0.375)))",
        "D [1] [] [] Some((0.0, Unspecified)) None None None",
        "D [] [[\"A\", \"B\"], [\"B\", \"C\"]] [[1, 1], [3, 3], [5, 5], [2, 2], [4, 4]] Some((1.0, Ink)) Some([\"A\", \"B\", \"C\"]) None None",
        "D [] [[\"A\", \"D\"]] [[3, 3]] None None None Some((Default, Some(0.25)))",
    ];
}
