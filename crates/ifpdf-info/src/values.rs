//! The inks of a page by the values its paintings give them (`Data::ink_values`). The census sink
//! feeds it page by page, as it feeds the layer inks.
//!
//! A false `zero` hides an ink that prints: where a rule does not prove a value, the fact is
//! "unknown".

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    BlackPoint, Color, ColorSpace, GState, Operator, PROCESS_NAMES, Paint, PaintKind, Scope, Src,
    no_ink, process,
};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, Name, ObjId, Object, Resolve, Step, Value};

use crate::data::{InkKind, InkValue, LayerValue, LayerValues, Pages};
use crate::layered::LAYER_ITEMS;
use crate::pages::push;
use crate::place::{Around, BLACK, Compare, Leaf, Place, Tracker, leaf, unmarked};
use crate::sink::{Intent, sides};
use crate::text;
use crate::{Extent, White};

/// The facts of an ink as bits; of several paintings the highest one holds.
const ZERO: u8 = 1;
const UNKNOWN: u8 = 2;
const ABOVE: u8 = 4;

/// More components than this: a DeviceN the plates get through its alternate (D2).
const DEVICEN: usize = 31;

/// The bits of the word of an inherited state: the fill from bit 0, the stroke from bit 31, then
/// the places and the modes.
const STROKE: u32 = 31;
const OUTSIDE: u128 = 1 << 62;
const INSIDE: u128 = 1 << 63;
const NOT_GRAY: u128 = 1 << 64;
/// The first of the four bits of the modes ([`Around::modes`]).
const MODES: u32 = 65;

/// The four process inks of a colour drawn through its alternate: no component of its own.
const ALTERNATE: usize = usize::MAX;
const ALTERNATE_FILL: u32 = 69;

/// The state has a rendering intent, or a `/UseBlackPtComp`, that is not the initial one (gate G1).
const INTENT: u128 = 1 << 71;
const BLACK_POINT: u128 = 1 << 72;

/// The spaces whose white is asked in a call, at most: each can cost a colour link.
const WHITES: usize = 64;

/// The bytes of a table stream read for its colours, at most.
const TABLE_BYTES: usize = 1 << 20;

/// The names gone through in a call of the wide spaces that a run does not share.
const UNSHARED: usize = 1 << 20;

/// The names of the spaces kept in a run by address, at most ([`names_held`]): some 128 MiB; those
/// the ink lists keep are counted apart ([`crate::place::Held`]). The run itself releases a space it
/// replaces, so its own bound does not count what is kept here.
pub(crate) const HELD: usize = 1 << 20;

/// The bytes of a name that count as one more name against [`HELD`] and [`LAYER_ITEMS`].
pub(crate) const NAME_BYTES: usize = 64;

/// A white is asked where no key on the way to its dictionary is longer: the way is compared at
/// each painting in it.
const WAY_NAME: usize = 128;

/// What an object resolved takes from the work, and each of its items: as `READ_OBJECT` and
/// `READ_ITEM` of `ifpdf_color::function`, which this crate does not depend on.
const READ_OBJECT: usize = 1024;
const READ_ITEM: usize = 256;

/// The direct shadings kept for a page, at most: a further one is read at each painting.
const DIRECT: usize = 1024;

/// The values of a component: from `low` to `high`; `reached`: some place painted has each end.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reach {
    low: f64,
    high: f64,
    reached: bool,
}

/// What a painting tells of the components of its space.
#[derive(Clone, Copy, Debug)]
enum Source<'s> {
    /// A colour: one value for each.
    Point(&'s [f64]),
    /// The values of each; `None`: not known.
    Ranges(&'s [Option<Reach>]),
    /// Samples: nothing known.
    Unknown,
}

impl Source<'_> {
    /// The source with every component it lacks told: a colour with a component that is missing,
    /// beyond the space or not finite tells nothing (D2).
    fn of(self, components: usize) -> Self {
        match self {
            Source::Point(values)
                if values.len() != components || !values.iter().all(|v| v.is_finite()) =>
            {
                Source::Unknown
            }
            Source::Ranges(ranges) if ranges.len() != components => Source::Unknown,
            other => other,
        }
    }

    /// The fact of the component `index`, its amount 1 less the value with `inverse`.
    fn fact(self, index: usize, inverse: bool) -> u8 {
        let reach = match self {
            Source::Point(values) => values.get(index).map(|&value| Reach {
                low: value,
                high: value,
                reached: true,
            }),
            Source::Ranges(ranges) => ranges.get(index).copied().flatten(),
            Source::Unknown => None,
        };
        let Some(Reach { low, high, reached }) =
            reach.filter(|r| r.low.is_finite() && r.high.is_finite() && r.low <= r.high)
        else {
            return UNKNOWN;
        };
        let (low, high) = if inverse {
            (1.0 - high, 1.0 - low)
        } else {
            (low, high)
        };
        if high <= 0.0 {
            ZERO
        } else if low > 0.0 || reached {
            ABOVE
        } else {
            UNKNOWN
        }
    }
}

/// An ink a component of a colour goes to.
#[derive(Clone, Copy, Debug)]
enum Ink<'s> {
    Process(usize),
    Spot(&'s Name),
    All,
}

/// The facts of the inks of a page, or of the paintings of a page under one set of layers.
#[derive(Debug, Default)]
struct Marks {
    process: [u8; 4],
    all: u8,
    /// By the numbers of [`Names`].
    spots: BTreeMap<usize, u8>,
}

/// The spot names met on a page, a number for each distinct one: a painting finds its name by
/// the address of the shared bytes, however long the name is.
struct Names {
    numbers: BTreeMap<Name, usize>,
    /// The names in the order of their numbers.
    names: Vec<Name>,
    /// The name objects met, by the address of their bytes, each held, so that the address stays
    /// its own.
    met: BTreeMap<usize, (Name, usize)>,
    /// What `met` can still hold, by [`units`]: each inline image can bring a name object of its
    /// own. Past it a new name object is found by its bytes each time.
    room: usize,
    /// The names found by their bytes.
    #[cfg(test)]
    compared: usize,
}

impl Default for Names {
    fn default() -> Names {
        Names {
            numbers: BTreeMap::new(),
            names: Vec::new(),
            met: BTreeMap::new(),
            room: HELD,
            #[cfg(test)]
            compared: 0,
        }
    }
}

impl Names {
    fn number(&mut self, name: &Name) -> usize {
        let address = name.as_bytes().as_ptr() as usize;
        if let Some(&(_, number)) = self.met.get(&address) {
            return number;
        }
        #[cfg(test)]
        {
            self.compared += 1;
        }
        let number = match self.numbers.get(name) {
            Some(&number) => number,
            None => {
                let number = self.names.len();
                self.numbers.insert(name.clone(), number);
                self.names.push(name.clone());
                number
            }
        };
        if let Some(room) = self.room.checked_sub(units(name.as_bytes())) {
            self.room = room;
            self.met.insert(address, (name.clone(), number));
        }
        number
    }

    /// The numbers of those of the names `these` that the page met.
    fn among(&self, these: &[&[u8]]) -> BTreeSet<usize> {
        let these: BTreeSet<&[u8]> = these.iter().copied().collect();
        (self.numbers.iter())
            .filter(|(name, _)| these.contains(name.as_bytes()))
            .map(|(_, &number)| number)
            .collect()
    }
}

impl Marks {
    /// Joins the facts of a painting; the spot inks new here, as [`name_units`] counts them.
    fn join(&mut self, found: &Found<'_>, names: &mut Names) -> usize {
        for (held, fact) in self.process.iter_mut().zip(found.process) {
            *held |= fact;
        }
        self.all |= found.all;
        let mut new = 0;
        for &(name, fact) in &found.spots {
            match self.spots.entry(names.number(name)) {
                Entry::Occupied(mut held) => *held.get_mut() |= fact,
                Entry::Vacant(entry) => {
                    entry.insert(fact);
                    new += units(name.as_bytes());
                }
            }
        }
        new
    }

    fn merge(&mut self, other: Marks) {
        for (held, fact) in self.process.iter_mut().zip(other.process) {
            *held |= fact;
        }
        self.all |= other.all;
        for (name, fact) in other.spots {
            *self.spots.entry(name).or_default() |= fact;
        }
    }

    /// D3.3: a spot ink without a plate is drawn through its alternate. The search goes by the
    /// inks marked, which the page counts: a page has one `dropped` for all its sets of layers.
    fn dropped(&mut self, dropped: &BTreeSet<usize>) {
        if self.spots.keys().any(|number| dropped.contains(number)) {
            for held in &mut self.process {
                *held |= UNKNOWN;
            }
        }
    }

    /// The inks marked, each with its one fact.
    fn facts(self, names: &Names) -> impl Iterator<Item = ((InkKind, Vec<u8>), u8)> {
        let process = PROCESS_NAMES
            .iter()
            .zip(self.process)
            .map(|(name, bits)| ((InkKind::Process, name.to_vec()), bits));
        let all = std::iter::once(((InkKind::All, b"All".to_vec()), self.all));
        let spots = self
            .spots
            .into_iter()
            .filter_map(|(number, bits)| Some((names.names.get(number)?, bits)))
            .map(|(name, bits)| ((InkKind::Spot, name.as_bytes().to_vec()), bits));
        process
            .chain(all)
            .chain(spots)
            .filter(|(_, bits)| *bits != 0)
    }
}

/// The facts of one painting.
#[derive(Debug, Default)]
struct Found<'s> {
    process: [u8; 4],
    all: u8,
    spots: Vec<(&'s Name, u8)>,
    /// Some component goes to an ink here, not in the cell of a pattern.
    any: bool,
}

impl<'s> Found<'s> {
    fn add(&mut self, ink: Ink<'s>, fact: u8) {
        self.any = true;
        match ink {
            Ink::Process(plane) => {
                if let Some(held) = self.process.get_mut(plane) {
                    *held |= fact;
                }
            }
            Ink::Spot(name) => self.spots.push((name, fact)),
            Ink::All => self.all |= fact,
        }
    }

    /// The process inks by the place of the painting (D3.2) and by its mode (D3.1).
    fn place(&mut self, around: Around, mode: u8) {
        if self.any {
            match around.place {
                Place::Outside => {}
                Place::Gray => {
                    for held in &mut self.process {
                        *held = if *held == 0 { 0 } else { ZERO };
                    }
                    if let Some(black) = self.process.get_mut(BLACK) {
                        *black = UNKNOWN;
                    }
                }
                Place::Other => self.process = [UNKNOWN; 4],
            }
        }
        for (plane, held) in self.process.iter_mut().enumerate() {
            if mode & (1 << plane) != 0 {
                *held |= UNKNOWN;
            }
        }
    }
}

/// The pages of an ink by fact, for the call.
#[derive(Debug, Default)]
struct Lists {
    above: Pages,
    zero: Pages,
    unknown: Pages,
}

impl Lists {
    /// The list of the highest fact in `bits`.
    fn list(&mut self, bits: u8) -> &mut Pages {
        if bits & ABOVE != 0 {
            &mut self.above
        } else if bits & UNKNOWN != 0 {
            &mut self.unknown
        } else {
            &mut self.zero
        }
    }
}

/// An ink: its kind and the bytes of its name.
type Key = (InkKind, Vec<u8>);

/// The facts under each set of layers, for the call.
struct Layers {
    /// The layer index of each group (the first index for a repeat).
    index: BTreeMap<ObjId, usize>,
    sets: BTreeMap<Vec<usize>, BTreeMap<Key, Lists>>,
    /// As of [`LAYER_ITEMS`]: a set costs 1 and its length, an ink of it the [`units`] of its name,
    /// which each set holds anew, a page range 1.
    items: usize,
    /// Past the bound: nothing is told of any page (D8).
    limited: bool,
    /// The paintings of the page by the context of the run, whose `Arc` is held.
    page: BTreeMap<usize, (Arc<[ObjId]>, Marks)>,
    /// The entries `page` holds, an ink by the [`units`] of its name.
    held: usize,
}

impl Layers {
    fn end_page(&mut self, number: u32, dropped: &BTreeSet<usize>, names: &Names) {
        self.held = 0;
        let mut sets: BTreeMap<Vec<usize>, Marks> = BTreeMap::new();
        for (groups, marks) in std::mem::take(&mut self.page).into_values() {
            // As `layered.rs`: groups outside `layers` are not optional content.
            let mut set: Vec<usize> = (groups.iter())
                .filter_map(|group| self.index.get(group).copied())
                .collect();
            set.sort_unstable();
            set.dedup();
            sets.entry(set).or_default().merge(marks);
        }
        for (set, mut marks) in sets {
            marks.dropped(dropped);
            let new = 1 + set.len();
            let inks = match self.sets.entry(set) {
                Entry::Vacant(entry) => {
                    self.items = self.items.saturating_add(new);
                    entry.insert(BTreeMap::new())
                }
                Entry::Occupied(entry) => entry.into_mut(),
            };
            for (key, bits) in marks.facts(names) {
                let (known, name) = (inks.len(), units(&key.1));
                let lists = inks.entry(key).or_default();
                let pages = lists.list(bits);
                let ranges = pages.len();
                push(pages, number);
                let more = pages.len() - ranges;
                let name = if inks.len() > known { name } else { 0 };
                self.items = self.items.saturating_add(more.saturating_add(name));
            }
            if self.items > LAYER_ITEMS {
                self.limit();
                return;
            }
        }
    }

    fn limit(&mut self) {
        self.limited = true;
        self.sets.clear();
        self.page.clear();
    }
}

/// The colours of a shading, read once: a value for each component of its space at most, whatever
/// the file gives.
#[derive(Debug, Default)]
struct Shade {
    /// The values of each component; empty: not known.
    ranges: Box<[Option<Reach>]>,
    /// Empty: there, and not known.
    background: Option<Box<[f64]>>,
}

/// The reach of each component of a base space over an Indexed table.
type Table = Arc<[Option<Reach>]>;

/// A space whose white is asked: its family and where its dictionary lies in the file, the object
/// and the way in it; `None` for DeviceRGB. It holds nothing of the object.
type WhiteKey = (&'static str, Option<(ObjId, Vec<Step>)>);

/// The process inks a white leaves without ink; `None`: not known.
type Whites = Option<[bool; 4]>;

/// Where the names of a wide DeviceN ([`wide`]) were told in a run: one painting there tells what
/// every other does.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Spot {
    visible: bool,
    /// The address of the groups of [`Layers::page`]; 0 without them.
    context: usize,
    place: Place,
    mode: u8,
}

/// A wide DeviceN of a run.
struct Wide {
    /// The space that holds the names.
    _space: Arc<ColorSpace>,
    sets: Option<Sets>,
    told: BTreeSet<Spot>,
}

/// What the call has read of the spaces and the shadings.
#[derive(Default)]
struct Caches {
    /// The `/Range` of a profile is absent or 0 to 1 for each component.
    unit: BTreeMap<ObjId, bool>,
    /// Indexed tables of the run by the address of the space, which is held.
    tables: BTreeMap<usize, (Arc<ColorSpace>, Table)>,
    /// The wide spaces of the run by the address of their names.
    wide: BTreeMap<usize, Wide>,
    /// The names of wide spaces gone through for the painting at hand.
    walked: usize,
    /// Those of spaces the run does not share (`sh`, an inline image), in the call.
    unshared: usize,
    /// The names of the spaces in [`Caches::tables`] and [`Caches::wide`].
    held: usize,
    /// Past [`HELD`] on some page.
    overfull: bool,
    /// Past [`UNSHARED`] or [`HELD`] on the page: nothing is told of it.
    lost: bool,
    shades: BTreeMap<ObjId, Arc<Shade>>,
    /// Direct shadings of the page by the address of the object, which is held.
    direct: BTreeMap<usize, (Value, Arc<Shade>)>,
    /// At most [`WHITES`].
    whites: Vec<(WhiteKey, Whites)>,
}

impl Caches {
    /// The process inks a painting in `space` at `around` marks without overprint, those of its own
    /// components beside what the place gives; the names of a wide space are gone through once in a
    /// run. `None`: a space that is not shared in the run.
    fn sets(&mut self, space: &ColorSpace, hold: Option<&Arc<ColorSpace>>, around: Around) -> u8 {
        let none = (0, Leaf::Nothing);
        let (own, leaf) = match (wide(space), hold) {
            (Some(names), Some(hold)) => (self.wide(names, hold))
                .map_or(none, |held| *held.sets.get_or_insert_with(|| sets(space))),
            (Some(names), None) if !self.unshared(names) => none,
            _ => sets(space),
        };
        own | around.marks(leaf, 0).process
    }

    /// Whether there is room to go through the names of a wide space that the run does not share:
    /// its address can be used again, so that it is known by nothing else.
    fn unshared(&mut self, names: &[Name]) -> bool {
        self.unshared = self.unshared.saturating_add(names.len());
        self.lost |= self.unshared > UNSHARED;
        !self.lost
    }

    /// Whether there is room to keep `space` to the end of the run.
    fn keep(&mut self, space: &ColorSpace) -> bool {
        let held = self.held.saturating_add(names_held(space));
        if held > HELD {
            self.overfull = true;
            self.lost = true;
            return false;
        }
        self.held = held;
        true
    }

    /// `hold` is the space `names` is in; `None`: no room to keep it.
    fn wide(&mut self, names: &[Name], hold: &Arc<ColorSpace>) -> Option<&mut Wide> {
        let address = names.as_ptr() as usize;
        if !self.wide.contains_key(&address) && !self.keep(hold) {
            return None;
        }
        Some(self.wide.entry(address).or_insert_with(|| Wide {
            _space: hold.clone(),
            sets: None,
            told: BTreeSet::new(),
        }))
    }
}

/// For whom a colour is read.
#[derive(Clone, Copy, Debug)]
enum For {
    /// The word of D7.
    Word,
    /// A painting there.
    Paint(Spot),
}

/// The reading of a colour: the document, the budget of the page and what is read already.
struct Look<'x> {
    doc: &'x Document,
    intent: &'x mut Intent,
    caches: &'x mut Caches,
    reader: For,
    extent: Option<Extent>,
    white: Option<&'x (White, Arc<[u8]>)>,
}

/// The values of the inks of a call.
pub struct Values {
    extent: Option<Extent>,
    /// The hook of a white, with the output profile.
    white: Option<(White, Arc<[u8]>)>,
    inks: BTreeMap<Key, (Lists, Pages)>,
    layers: Option<Layers>,
    /// The pages past [`UNSHARED`] or [`HELD`].
    missing: Pages,
    missing_hidden: Pages,
    caches: Caches,
    page: u32,
    /// The run prints the page: its visible paintings are the facts of the page.
    printed: bool,
    marks: Marks,
    /// The spot names of the page, in both its runs.
    names: Names,
    /// The process inks the content sets (D6), as bits in [`PROCESS_NAMES`] order.
    set: u8,
    /// Where a painting stands by the output profile.
    place: Tracker,
}

/// `Data::ink_values` but for its `hidden_spots`.
pub struct Told {
    pub inks: Vec<InkValue>,
    pub layers: Option<Vec<LayerValues>>,
    pub missing: Pages,
    pub missing_hidden: Pages,
    /// The notes of [`LAYER_ITEMS`], [`UNSHARED`] and [`HELD`].
    pub notes: Vec<String>,
}

impl Values {
    /// The values of a call; `groups`: with `Request::layer_inks` those of `layers`, in order.
    pub fn new(
        extent: Option<Extent>,
        white: Option<(White, &[u8])>,
        groups: Option<&[ObjId]>,
    ) -> Values {
        Values {
            extent,
            white: white.map(|(white, output)| (white, output.into())),
            inks: BTreeMap::new(),
            layers: groups.map(|groups| {
                let mut index = BTreeMap::new();
                for (at, group) in groups.iter().enumerate() {
                    index.entry(*group).or_insert(at);
                }
                Layers {
                    index,
                    sets: BTreeMap::new(),
                    items: 0,
                    limited: false,
                    page: BTreeMap::new(),
                    held: 0,
                }
            }),
            missing: Pages::new(),
            missing_hidden: Pages::new(),
            caches: Caches::default(),
            page: 0,
            printed: true,
            marks: Marks::default(),
            names: Names::default(),
            set: 0,
            place: Tracker::new(Compare::Output),
        }
    }

    pub fn start_page(&mut self, number: u32) {
        self.page = number;
        self.marks = Marks::default();
        self.names = Names::default();
        self.set = 0;
        self.caches.direct.clear();
        self.caches.lost = false;
        self.run(true);
    }

    /// The run with every optional content shown follows: `layers` is told by it, `set` by both.
    pub fn start_shown(&mut self) {
        self.run(false);
    }

    fn run(&mut self, printed: bool) {
        self.printed = printed;
        self.place = Tracker::new(Compare::Output);
        // Their keys are addresses of what a run shares.
        self.caches.tables.clear();
        self.caches.wide.clear();
        self.caches.held = 0;
        if let Some(layers) = self.layers.as_mut() {
            layers.page.clear();
            layers.held = 0;
        }
    }

    /// The hidden content of the page was not read: no run, or one that failed.
    pub fn hidden_missing(&mut self) {
        push(&mut self.missing_hidden, self.page);
        self.run(false);
    }

    /// The end of a page that was read; `dropped`: its spot inks without a plate.
    pub fn end_page(&mut self, dropped: &[&[u8]]) {
        let number = self.page;
        let mut marks = std::mem::take(&mut self.marks);
        if self.caches.lost {
            push(&mut self.missing, number);
            return;
        }
        let names = std::mem::take(&mut self.names);
        let dropped = &names.among(dropped);
        marks.dropped(dropped);
        for (key, bits) in marks.facts(&names) {
            push(self.inks.entry(key).or_default().0.list(bits), number);
        }
        for (plane, name) in PROCESS_NAMES.iter().enumerate() {
            if self.set & (1 << plane) != 0 {
                let key = (InkKind::Process, name.to_vec());
                push(&mut self.inks.entry(key).or_default().1, number);
            }
        }
        if let Some(layers) = self.layers.as_mut().filter(|layers| !layers.limited) {
            layers.end_page(number, dropped, &names);
        }
    }

    /// `count`: the pages of the document; `unread`: those that were not read.
    pub fn finish(self, count: u32, unread: &Pages) -> Told {
        let inks = (self.inks.into_iter())
            .map(|((kind, name), (lists, set))| InkValue {
                name: text::name(&name),
                kind,
                above: lists.above,
                zero: lists.zero,
                unknown: lists.unknown,
                set: (kind == InkKind::Process).then_some(set),
            })
            .collect();
        let limited = self.layers.as_ref().is_some_and(|layers| layers.limited);
        let layers = self.layers.map(|layers| {
            (layers.sets.into_iter())
                .map(|(layers, inks)| LayerValues {
                    layers,
                    inks: (inks.into_iter())
                        .map(|((kind, name), lists)| LayerValue {
                            name: text::name(&name),
                            kind,
                            above: lists.above,
                            zero: lists.zero,
                            unknown: lists.unknown,
                        })
                        .collect(),
                })
                .filter(|set| !set.inks.is_empty())
                .collect()
        });
        Told {
            inks,
            layers,
            missing_hidden: match limited && count > 0 {
                true => vec![[1, count]],
                false => self.missing_hidden,
            },
            notes: [
                limited.then(|| {
                    format!(
                        "ink values: more than {LAYER_ITEMS} items (sets, inks, page ranges) in the call, a long name counted once more for each {NAME_BYTES} bytes; `ink_values.layers` is empty and tells nothing of any page"
                    )
                }),
                (self.caches.unshared > UNSHARED).then(|| {
                    format!(
                        "ink values: more than {UNSHARED} names of DeviceN spaces of over {DEVICEN} in shadings and inline images of the call; `ink_values` tells nothing of the pages after that which paint more of them (`missing`)"
                    )
                }),
                self.caches.overfull.then(|| {
                    format!(
                        "ink values: the colour spaces of one page hold more than {HELD} names, a long one counted once more for each {NAME_BYTES} bytes; `ink_values` tells nothing of such a page (`missing`)"
                    )
                }),
            ]
            .into_iter()
            .flatten()
            .collect(),
            missing: join(&self.missing, unread),
        }
    }

    /// The operator set a colour: the inks of its space, where it stands too (D6).
    pub fn operator(&mut self, op: &Operator<'_>) {
        let color = match op.name {
            b"k" | b"cs" | b"sc" | b"scn" | b"g" | b"rg" => &op.state.fill,
            b"K" | b"CS" | b"SC" | b"SCN" | b"G" | b"RG" => &op.state.stroke,
            _ => return,
        };
        if color.set_by == Some(op.span) {
            self.set |= color_sets(&mut self.caches, color, self.place.around());
        }
    }

    /// A region starts.
    pub fn enter(&mut self, doc: &Document, intent: &mut Intent, scope: &Scope<'_>) {
        self.place.enter(doc, Some(intent), scope);
    }

    pub fn leave(&mut self) {
        self.place.leave();
    }

    fn look<'x>(&'x mut self, doc: &'x Document, intent: &'x mut Intent, reader: For) -> Look<'x> {
        Look {
            doc,
            intent,
            caches: &mut self.caches,
            reader,
            extent: self.extent,
            white: self.white.as_ref(),
        }
    }

    /// The word of a state the region `scope` inherits (D7): a bit for each cause of ink that
    /// the region takes from outside.
    pub fn word(
        &mut self,
        doc: &Document,
        intent: &mut Intent,
        scope: &Scope<'_>,
        state: &GState<'_>,
    ) -> u128 {
        if matches!(scope, Scope::SoftMask { .. }) {
            return 0;
        }
        let around = self.place.inside(doc, Some(&mut *intent), scope);
        let outside = around.place == Place::Outside;
        let mut word = match around.place {
            Place::Outside => OUTSIDE,
            Place::Gray => INSIDE,
            Place::Other => INSIDE | NOT_GRAY,
        };
        word |= around.modes(state) << MODES;
        // A region can set one of the two back and inherit the other.
        if outside && self.white.is_some() {
            if !intent_initial(state) {
                word |= INTENT;
            }
            if !black_point_initial(state) {
                word |= BLACK_POINT;
            }
        }
        let mut look = self.look(doc, intent, For::Word);
        for (color, shift) in [(&state.fill, 0), (&state.stroke, STROKE)] {
            // A white counts as under the initial intent: the region can set that one back.
            look.color(color, true, 0, true, &mut |index, ink, fact| {
                if fact != ZERO && (outside || !matches!(ink, Ink::Process(_))) {
                    word |= 1
                        << match index {
                            ALTERNATE => ALTERNATE_FILL + u32::from(shift > 0),
                            index => index.min(DEVICEN - 1) as u32 + shift,
                        };
                }
            });
        }
        word
    }

    /// A painting outside soft masks; `hidden`: in a glyph shown in a mode that draws nothing.
    pub fn paint(&mut self, doc: &Document, intent: &mut Intent, paint: &Paint<'_>, hidden: bool) {
        let state = paint.state;
        let around = self.place.around();
        let (fill, stroke) = sides(paint);
        let mut painted = fill || stroke;
        if fill {
            self.set |= color_sets(&mut self.caches, &state.fill, around);
        }
        if stroke {
            self.set |= color_sets(&mut self.caches, &state.stroke, around);
        }
        match &paint.kind {
            PaintKind::Image(image) if !image.masks.stencil => {
                self.set |= (image.space.as_ref()).map_or(0, |space| {
                    self.caches.sets(space, image.held_space(), around)
                });
                painted = true;
            }
            PaintKind::Shading { space, .. } => {
                self.set |= self.caches.sets(space, None, around);
                painted = true;
            }
            _ => {}
        }
        if painted {
            self.set |= around.mode(state);
        }
        if hidden || !painted {
            return;
        }
        let groups = (paint.layers)
            .filter(|layers| layers.drawn)
            .filter(|_| self.layers.as_ref().is_some_and(|layers| !layers.limited))
            .map(|layers| layers.groups);
        let visible = self.printed && paint.visible;
        if !visible && groups.is_none() {
            return;
        }
        let overprint = &state.overprint;
        let mut found = Found::default();
        let initial = intent_initial(state) && black_point_initial(state);
        self.caches.walked = 0;
        let spot = Spot {
            visible,
            context: groups.map_or(0, |groups| Arc::as_ptr(groups).cast::<ObjId>() as usize),
            place: around.place,
            mode: around.mode(state),
        };
        let outside = around.place == Place::Outside;
        let mut look = self.look(doc, intent, For::Paint(spot));
        for (color, flag, used) in [
            (&state.fill, overprint.fill, fill),
            (&state.stroke, overprint.stroke, stroke),
        ] {
            if used {
                // The components overprint mode 1 leaves out, by the output profile (D2).
                let equal = flag && overprint.mode == 1 && look.native(&color.space);
                let skip = unmarked(color, flag, overprint.mode, outside, equal);
                look.color(color, false, skip, initial, &mut |_, ink, fact| {
                    found.add(ink, fact)
                });
            }
        }
        let mut add = |_: usize, ink, fact| found.add(ink, fact);
        match &paint.kind {
            PaintKind::Image(image) if !image.masks.stencil => match &image.space {
                Some(space) => {
                    look.parts(space, image.held_space(), Source::Unknown, &mut add);
                }
                // A JPEG 2000 image whose colour could not be read.
                None => (0..PROCESS_NAMES.len()).for_each(|i| add(i, Ink::Process(i), UNKNOWN)),
            },
            PaintKind::Shading { shading, space } => {
                let shade = look.shade(shading, space);
                look.parts(space, None, Source::Ranges(&shade.ranges), &mut add);
            }
            _ => {}
        }
        found.place(around, around.mode(state));
        if visible {
            self.marks.join(&found, &mut self.names);
        }
        if let (Some(groups), Some(layers)) = (groups, self.layers.as_mut()) {
            let context = Arc::as_ptr(groups).cast::<ObjId>() as usize;
            let (_, marks) = layers.page.entry(context).or_insert_with(|| {
                layers.held += 1;
                (groups.clone(), Marks::default())
            });
            // Gone through once more is work too, also where a wide space names no new ink.
            layers.held += marks.join(&found, &mut self.names).max(self.caches.walked);
            if layers.held > LAYER_ITEMS {
                layers.limit();
            }
        }
    }
}

impl Look<'_> {
    fn resolve(&mut self, value: Value) -> Option<Value> {
        resolve(self.doc, self.intent, value)
    }

    /// Reads the objects behind the references in `object`, down to `depth` levels in it, for the
    /// charge alone: those that `ifpdf-cos` resolves by itself to decode a stream, as
    /// `Reader::read_chain` of `ifpdf_color::function` does. Past the room nothing more is read.
    fn read_chain(&mut self, object: &Object, depth: usize) {
        match object {
            Object::Ref(id) => {
                let doc = self.doc;
                let read = self.intent.spend(|work| {
                    let found = doc.value(*id).ok().flatten();
                    pay(work, found.as_ref())?;
                    found
                });
                match read.as_ref().and_then(Value::object) {
                    Some(Object::Ref(_)) | None => {}
                    Some(object) => self.read_chain(object, depth),
                }
            }
            Object::Array(items) if depth > 0 => {
                (items.iter()).for_each(|item| self.read_chain(item, depth - 1));
            }
            Object::Dict(dict) if depth > 0 => {
                (dict.iter()).for_each(|(_, item)| self.read_chain(item, depth - 1));
            }
            _ => {}
        }
    }

    /// The value of a key, resolved; `None`: absent, null or a missing object.
    fn key(&mut self, holder: &Value, key: &[u8]) -> Option<Value> {
        self.resolve(holder.key(key)?)
            .filter(|value| !matches!(value.object(), Some(Object::Null)))
    }

    /// The numbers of an array; `None`: not an array of numbers.
    fn numbers(&mut self, value: &Value) -> Option<Vec<f64>> {
        let Some(Object::Array(items)) = value.object() else {
            return None;
        };
        (0..items.len().min(4 + 2 * 64))
            .map(|index| match self.resolve(value.item(index)?)?.object() {
                Some(Object::Int(number)) => Some(*number as f64),
                Some(Object::Real(number)) => Some(number.value()),
                _ => None,
            })
            .collect()
    }

    /// The profile of an ICCBased space of four components in the caller's output profile.
    fn output(&mut self, space: &ColorSpace) -> Option<Value> {
        crate::place::output(self.doc, self.intent, space)
    }

    /// The components reach the plates as those of DeviceCMYK: the output profile, and a `/Range`
    /// that moves no value (D2).
    fn native(&mut self, space: &ColorSpace) -> bool {
        let Some(profile) = self.output(space) else {
            return false;
        };
        let Some(id) = profile.id() else {
            return false;
        };
        if let Some(&known) = self.caches.unit.get(&id) {
            return known;
        }
        let unit = match self.key(&profile, b"Range") {
            None => true,
            Some(range) => (self.numbers(&range))
                .is_some_and(|range| range == [0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]),
        };
        self.caches.unit.insert(id, unit);
        unit
    }

    /// The table of D2 for a current colour. `word`: for the word of D7, all inks of the base of
    /// an uncoloured pattern; else those of a named base, since the cell paints the others.
    /// `skip`: the process components left out; `initial`: a white is asked, as under the initial
    /// intent and `/UseBlackPtComp`.
    fn color<'s>(
        &mut self,
        color: &'s Color<'_>,
        word: bool,
        skip: u8,
        initial: bool,
        out: &mut dyn FnMut(usize, Ink<'s>, u8),
    ) {
        let point = Source::Point(&color.components);
        let Some(pattern) = &color.pattern else {
            if !matches!(*color.space, ColorSpace::Pattern { .. }) {
                let skip = match skip != 0 && color.space.components() <= DEVICEN {
                    true if !matches!(point.of(color.space.components()), Source::Unknown) => skip,
                    _ => 0,
                };
                let whites = match initial {
                    true => self.white(&color.space, &color.components),
                    false => None,
                };
                let blank = |plane| whites.is_some_and(|w| w.get(plane) == Some(&true));
                self.parts(
                    &color.space,
                    Some(&color.space),
                    point,
                    &mut |i, ink, f| match ink {
                        Ink::Process(plane) if skip & (1 << plane) != 0 => {}
                        Ink::Process(plane) if blank(plane) => out(i, ink, ZERO),
                        ink => out(i, ink, f),
                    },
                );
            }
            return;
        };
        if let Some((space, _)) = &pattern.shading {
            let shade = match pattern.pattern.key(b"Shading") {
                Some(shading) => self.shade(&shading, space),
                None => Arc::default(),
            };
            self.parts(space, Some(space), Source::Ranges(&shade.ranges), out);
            if let Some(background) = &shade.background {
                self.parts(space, Some(space), Source::Point(background), out);
            }
        } else if pattern.uncolored
            && let ColorSpace::Pattern { base: Some(base) } = &*color.space
            && (word || crate::sink::named(base))
        {
            self.parts(base, Some(&color.space), point, out);
        }
    }

    /// The inks that the colour leaves empty where it is the white of a space that is converted
    /// (gate G1); asked once for a space, and not for an ICCBased one.
    fn white(&mut self, space: &Arc<ColorSpace>, components: &[f64]) -> Whites {
        let &(ask, ref output) = self.white?;
        let (white, dict): (&[f64], _) = match &**space {
            ColorSpace::DeviceRGB => (&[1.0; 3], None),
            ColorSpace::CalRGB(dict) => (&[1.0; 3], Some(dict)),
            ColorSpace::CalGray(dict) => (&[1.0], Some(dict)),
            ColorSpace::Lab(dict) => (&[100.0, 0.0, 0.0], Some(dict)),
            // An ICCBased one costs a colour link for each profile.
            _ => return None,
        };
        if components != white {
            return None;
        }
        // The dictionary, not the space: every page has a space of its own.
        let family = space.family();
        let place = match dict {
            // Only an inline image has a dictionary that is not in the file.
            Some(dict) => dict
                .value()
                .map(|dict| Some((dict.holder(), dict.path())))?,
            None => None,
        };
        let long =
            |step: &Step| matches!(step, Step::Key(key) if key.name().as_bytes().len() > WAY_NAME);
        if place.is_some_and(|(_, way)| way.iter().any(long)) {
            return None;
        }
        let known = (self.caches.whites.iter()).find(|((of, at), _)| {
            *of == family && at.as_ref().map(|(holder, way)| (*holder, way.as_slice())) == place
        });
        if let Some((_, known)) = known {
            return *known;
        }
        if self.caches.whites.len() >= WHITES {
            return None;
        }
        let doc = self.doc;
        let found = (self.intent).spend(|work| ask(doc, output, space, components, work));
        let key = (family, place.map(|(holder, way)| (holder, way.to_vec())));
        self.caches.whites.push((key, found));
        found
    }

    /// The one place where a value becomes a fact (D2): for each component of `space` its number,
    /// its ink and the fact. `hold`: `space` or the space it is in, where the run shares it.
    fn parts<'s>(
        &mut self,
        space: &'s ColorSpace,
        hold: Option<&Arc<ColorSpace>>,
        source: Source<'_>,
        out: &mut dyn FnMut(usize, Ink<'s>, u8),
    ) {
        let four = 0..PROCESS_NAMES.len();
        match space {
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => {
                let source = source.of(4);
                four.for_each(|i| out(i, Ink::Process(i), source.fact(i, false)));
            }
            ColorSpace::DeviceGray => {
                out(0, Ink::Process(BLACK), source.of(1).fact(0, true));
            }
            ColorSpace::Indexed {
                base,
                hival,
                lookup,
            } => {
                let table = self.table(space, hold, base, *hival, lookup);
                self.parts(base, hold, Source::Ranges(&table), out);
            }
            // An uncoloured pattern: the tints are of the base.
            ColorSpace::Pattern { base: Some(base) } => self.parts(base, hold, source, out),
            ColorSpace::Pattern { base: None } => {}
            ColorSpace::Separation { .. } if space.is_all() => {
                out(0, Ink::All, source.of(1).fact(0, false));
            }
            ColorSpace::DeviceN { .. } if space.is_all() => {
                out(0, Ink::All, source.of(1).fact(0, false));
            }
            ColorSpace::Separation { name, .. } => {
                self.named(space, hold, std::slice::from_ref(name), source, out);
            }
            ColorSpace::DeviceN { names, .. } => self.named(space, hold, names, source, out),
            _ if self.native(space) => {
                let source = source.of(4);
                four.for_each(|i| out(i, Ink::Process(i), source.fact(i, false)));
            }
            // A colour that is converted (D4).
            _ => four.for_each(|i| out(i, Ink::Process(i), UNKNOWN)),
        }
    }

    fn named<'s>(
        &mut self,
        space: &'s ColorSpace,
        hold: Option<&Arc<ColorSpace>>,
        names: &'s [Name],
        source: Source<'_>,
        out: &mut dyn FnMut(usize, Ink<'s>, u8),
    ) {
        // The names of `sink::inks`; what is drawn through the alternate marks the four too.
        let many = names.len() > DEVICEN;
        let source = match many {
            true => Source::Unknown,
            false => source.of(names.len()),
        };
        let mut alternate = many;
        let mut told = names.len();
        if many {
            match self.reader {
                // Whatever the colour, its facts are the same: the bits tell nothing more.
                For::Word => told = DEVICEN,
                For::Paint(spot) => {
                    let new = match hold {
                        Some(hold) => (self.caches.wide(names, hold))
                            .is_some_and(|held| held.told.insert(spot)),
                        None => self.caches.unshared(names),
                    };
                    if !new {
                        return;
                    }
                    self.caches.walked = self.caches.walked.saturating_add(names.len());
                }
            }
        }
        for (index, name) in names.iter().enumerate().take(told) {
            let ink = match space.process_plane(index) {
                Some(plane) => Ink::Process(plane),
                None if no_ink(name.as_bytes()) => {
                    alternate |= space.cut_name(index);
                    continue;
                }
                None if process(name.as_bytes()) => continue,
                None => Ink::Spot(name),
            };
            out(index, ink, source.fact(index, false));
        }
        if alternate {
            for plane in 0..PROCESS_NAMES.len() {
                out(ALTERNATE, Ink::Process(plane), UNKNOWN);
            }
        }
    }

    /// The amounts of a colour in `space` are its components: the spaces of D2 that are not
    /// converted.
    fn exact(&mut self, space: &ColorSpace) -> bool {
        match space {
            ColorSpace::DeviceCMYK
            | ColorSpace::CalCMYK(_)
            | ColorSpace::DeviceGray
            | ColorSpace::Separation { .. } => true,
            ColorSpace::DeviceN { names, .. } => names.len() <= DEVICEN,
            space => self.native(space),
        }
    }

    /// The least and the greatest entry of an Indexed table for each component of its base, of the
    /// entries 0 to `hival`: which of them are used is not known. Empty: the table is not read, or
    /// the base is one whose amounts are not known.
    fn table(
        &mut self,
        space: &ColorSpace,
        hold: Option<&Arc<ColorSpace>>,
        base: &ColorSpace,
        hival: u8,
        lookup: &Src,
    ) -> Table {
        let width = base.components();
        if !self.exact(base) || width == 0 || width > DEVICEN {
            return Arc::default();
        }
        let address = std::ptr::from_ref(space) as usize;
        if hold.is_some()
            && let Some((_, table)) = self.caches.tables.get(&address)
        {
            return table.clone();
        }
        let need = (usize::from(hival) + 1) * width;
        let read = match lookup.object() {
            Some(Object::Str(bytes)) => self.intent.spend(|work| {
                charge(work, need)?;
                Some(bytes.iter().copied().take(need).collect())
            }),
            _ => (lookup.value())
                .and_then(|value| self.resolve(value.clone()))
                .and_then(|value| self.stream(&value, need)),
        };
        let table: Arc<[Option<Reach>]> = read.map_or_else(Arc::default, |mut bytes: Vec<u8>| {
            // A byte the table lacks is 0, as the conversion takes it.
            bytes.resize(need, 0);
            (0..width)
                .map(|component| {
                    let column = || bytes.iter().skip(component).step_by(width);
                    let (low, high) = (column().min()?, column().max()?);
                    Some(Reach {
                        low: f64::from(*low) / 255.0,
                        high: f64::from(*high) / 255.0,
                        reached: false,
                    })
                })
                .collect()
        });
        // Kept only while the space that holds the address is.
        if let Some(hold) = hold.filter(|hold| self.caches.keep(hold)) {
            let entry = (hold.clone(), table.clone());
            self.caches.tables.insert(address, entry);
        }
        table
    }

    /// The first `need` bytes of a stream; `None`: not a stream, an error, or no room. What its
    /// decoding resolves is paid for first; with no room left for that it is not decoded.
    fn stream(&mut self, value: &Value, need: usize) -> Option<Vec<u8>> {
        let stream = value.stream()?;
        for part in [
            &b"Filter"[..],
            b"DecodeParms",
            b"F",
            b"FFilter",
            b"FDecodeParms",
        ] {
            if let Some(part) = stream.dict.get(part) {
                // An array of dictionaries whose values are references is the deepest chain.
                self.read_chain(part, 2);
            }
        }
        let doc = self.doc;
        self.intent.spend(|work| {
            charge(work, need)?;
            let mut bytes = Vec::new();
            doc.decode(stream, TABLE_BYTES, work, |chunk| {
                let left = need.saturating_sub(bytes.len());
                bytes.extend(chunk.iter().copied().take(left));
            })
            .ok()?;
            Some(bytes)
        })
    }

    /// The colours of a shading in `space`, once for the call (D5); a reference to one read before
    /// is not resolved. In a space that is converted, or an Indexed one, they tell nothing more:
    /// nothing is read.
    fn shade(&mut self, shading: &Value, space: &ColorSpace) -> Arc<Shade> {
        if !self.exact(space) {
            return Arc::default();
        }
        let id = match shading.object() {
            Some(Object::Ref(id)) => Some(*id),
            _ => shading.id(),
        };
        if let Some(id) = id {
            if let Some(known) = self.caches.shades.get(&id) {
                return known.clone();
            }
            let read = self.resolve(shading.clone());
            let shade = Arc::new(
                read.map_or_else(Shade::default, |shading| self.read_shade(&shading, space)),
            );
            self.caches.shades.insert(id, shade.clone());
            return shade;
        }
        let address = shading
            .object()
            .map_or(0, |object| std::ptr::from_ref(object) as usize);
        if let Some((_, known)) = self.caches.direct.get(&address) {
            return known.clone();
        }
        let shade = Arc::new(self.read_shade(shading, space));
        // The clone shares the object, so the address stays taken; one that does not is no key.
        let kept = shading.clone();
        let same =
            (kept.object()).is_some_and(|object| std::ptr::from_ref(object) as usize == address);
        if same && self.caches.direct.len() < DIRECT {
            self.caches.direct.insert(address, (kept, shade.clone()));
        }
        shade
    }

    fn read_shade(&mut self, shading: &Value, space: &ColorSpace) -> Shade {
        let components = space.components();
        // One that is there and cannot be read, or does not fit the space, is a colour with no
        // component: not known.
        let background = self.key(shading, b"Background").map(|found| {
            (self
                .numbers(&found)
                .filter(|values| values.len() == components))
            .map_or_else(Box::default, Vec::into_boxed_slice)
        });
        let ranges = (self.ranges(shading, components))
            .filter(|ranges| ranges.len() == components)
            .map_or_else(Box::default, Vec::into_boxed_slice);
        Shade { ranges, background }
    }

    /// The numbers of an array by its key; `None`: no such key.
    fn array(&mut self, holder: &Value, key: &[u8]) -> Option<Option<Vec<f64>>> {
        let found = self.key(holder, key)?;
        Some(self.numbers(&found))
    }

    fn ranges(&mut self, shading: &Value, components: usize) -> Option<Vec<Option<Reach>>> {
        let kind = match self.key(shading, b"ShadingType")?.object() {
            Some(Object::Int(kind)) => *kind,
            _ => return None,
        };
        let function = self.key(shading, b"Function");
        let pair = |numbers: &[f64], at: usize| -> Option<[f64; 2]> {
            let (a, b) = (*numbers.get(at)?, *numbers.get(at + 1)?);
            (a.is_finite() && b.is_finite()).then(|| [a.min(b), a.max(b)])
        };
        let mesh = matches!(kind, 4..=7);
        let interval: Vec<[f64; 2]> = match kind {
            1 => {
                let domain =
                    (self.array(shading, b"Domain")).unwrap_or(Some(vec![0.0, 1.0, 0.0, 1.0]))?;
                vec![pair(&domain, 0)?, pair(&domain, 2)?]
            }
            2 | 3 => {
                let domain = (self.array(shading, b"Domain")).unwrap_or(Some(vec![0.0, 1.0]))?;
                vec![pair(&domain, 0)?]
            }
            4..=7 => {
                let decode = self.array(shading, b"Decode")??;
                if function.is_none() {
                    return Some(
                        (0..components)
                            .map(|component| {
                                let [low, high] = pair(&decode, 4 + 2 * component)?;
                                Some(Reach {
                                    low,
                                    high,
                                    reached: false,
                                })
                            })
                            .collect(),
                    );
                }
                vec![pair(&decode, 4)?]
            }
            _ => return None,
        };
        let function = function?;
        // One function for each component, or one for all: another number tells nothing, and none
        // of them is read.
        if matches!(function.object(), Some(Object::Array(items)) if items.len() != components) {
            return None;
        }
        let (extent, doc) = (self.extent?, self.doc);
        let found = (self.intent).spend(|work| extent(doc, &function, &interval, work))?;
        Some(
            found
                .into_iter()
                .map(|ends| {
                    ends.map(|[low, high]| Reach {
                        low: f64::from(low),
                        high: f64::from(high),
                        reached: !mesh,
                    })
                })
                .collect(),
        )
    }
}

fn intent_initial(state: &GState<'_>) -> bool {
    state.intent.as_bytes() == b"RelativeColorimetric"
}

fn black_point_initial(state: &GState<'_>) -> bool {
    matches!(state.black_point, BlackPoint::Default)
}

/// The value behind the references, its reading charged; one whose reference is broken, or that
/// there is no room to read, stays that reference: it is there, and not usable.
pub(crate) fn resolve(doc: &Document, intent: &mut Intent, value: Value) -> Option<Value> {
    if !matches!(value.object(), Some(Object::Ref(_))) {
        return Some(value);
    }
    let kept = value.clone();
    let read = intent.spend(|work| {
        let found = Resolve::resolve(&mut &*doc, value);
        pay(work, found.as_ref().ok().and_then(Option::as_ref))?;
        Some(found)
    });
    match read {
        Some(Ok(found)) => found,
        _ => Some(kept),
    }
}

/// The process inks a painting in the current colour would mark without overprint (D6).
fn color_sets(caches: &mut Caches, color: &Color<'_>, around: Around) -> u8 {
    let space = match &color.pattern {
        Some(pattern) => match &pattern.shading {
            Some((space, _)) => space,
            None if pattern.uncolored => &color.space,
            None => return 0,
        },
        None => &color.space,
    };
    caches.sets(space, Some(space), around)
}

/// The pages of both lists.
fn join(one: &Pages, other: &Pages) -> Pages {
    let mut ranges: Pages = one.iter().chain(other).copied().collect();
    ranges.sort_unstable();
    let mut out = Pages::new();
    for [first, last] in ranges {
        match out.last_mut() {
            Some([_, end]) if first <= end.saturating_add(1) => *end = last.max(*end),
            _ => out.push([first, last]),
        }
    }
    out
}

/// Takes what reading the object `read` costs; one that is missing or broken has no items.
fn pay(work: &mut Work, read: Option<&Value>) -> Option<()> {
    let items = read.map_or(0, Value::items).saturating_mul(READ_ITEM);
    charge(work, READ_OBJECT.saturating_add(items))
}

/// Takes `amount` of the work left; `None`, and nothing left: it is not there.
fn charge(work: &mut Work, amount: usize) -> Option<()> {
    let left = work.left().checked_sub(amount);
    *work = Work::new(left.unwrap_or(0));
    left.map(|_| ())
}

/// The names of a DeviceN with more than [`DEVICEN`] of them, the base of an Indexed space or of a
/// pattern counted: a painting that goes through them costs what the file likes.
fn wide(space: &ColorSpace) -> Option<&[Name]> {
    match space {
        ColorSpace::DeviceN { names, .. } => Some(names.as_slice()).filter(|n| n.len() > DEVICEN),
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => wide(base),
        _ => None,
    }
}

/// The names `space` keeps in memory, those of its attributes and of the spaces in it too, and 8 for
/// each space itself. A name counts once more for each [`NAME_BYTES`] of its length, in every space
/// that names it: the spaces of one run share the bytes of a name object, those of two runs do not
/// where byte 0 cuts it.
pub(crate) fn names_held(space: &ColorSpace) -> usize {
    8 + match space {
        ColorSpace::DeviceN {
            names,
            alternate,
            colorants,
            process,
            ..
        } => name_units(names)
            .saturating_add(name_units(colorants))
            .saturating_add(name_units(process))
            .saturating_add(names_held(alternate)),
        ColorSpace::Separation {
            name, alternate, ..
        } => name_units(std::slice::from_ref(name)).saturating_add(names_held(alternate)),
        ColorSpace::IccBased {
            alternate: Some(alternate),
            ..
        } => names_held(alternate),
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
            names_held(base)
        }
        _ => 0,
    }
}

/// The names of a list as [`HELD`] counts them.
pub(crate) fn name_units(names: &[Name]) -> usize {
    (names.iter()).fold(0, |sum: usize, name| {
        sum.saturating_add(units(name.as_bytes()))
    })
}

/// A name by its length, as [`NAME_BYTES`] counts it.
pub(crate) fn units(name: &[u8]) -> usize {
    1 + name.len() / NAME_BYTES
}

/// The process inks of the components of a space, as bits in [`PROCESS_NAMES`] order, and its leaf
/// kind.
type Sets = (u8, Leaf);

fn sets(space: &ColorSpace) -> Sets {
    let leaf = leaf(space);
    let own = match crate::place::past(space) {
        space @ ColorSpace::Separation { .. } => {
            space.process_plane(0).map_or(0, |plane| 1 << plane)
        }
        space @ ColorSpace::DeviceN { names, .. } => (0..names.len())
            .filter_map(|index| space.process_plane(index))
            .fold(0, |bits, plane| bits | 1 << plane),
        _ => crate::place::own(leaf),
    };
    (own, leaf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ifpdf_host::Cancel;
    use ifpdf_model::{Bytes, Limits};

    /// A document that keeps no object it has read; the objects given are those from 4 on.
    fn doc(objects: &[&str]) -> Document {
        let mut file = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            ifpdf_cos::testing::page("[]", ""),
        ];
        file.extend(objects.iter().map(|object| object.as_bytes().to_vec()));
        let limits = Limits {
            cache_items: 0,
            ..Limits::default()
        };
        let bytes = Bytes::from(ifpdf_cos::testing::document(&file));
        Document::open(bytes, &limits).expect("document")
    }

    /// The item `index` of object 4, an array, parsed anew.
    fn item(doc: &Document, index: usize) -> Value {
        let array = doc.value(ObjId::new(4, 0)).expect("read").expect("object");
        array.item(index).expect("an item")
    }

    /// A white that costs 1 and leaves no ink.
    fn blank(
        _: &Document,
        _: &[u8],
        _: &ColorSpace,
        _: &[f64],
        work: &mut Work,
    ) -> Option<[bool; 4]> {
        charge(work, 1)?;
        Some([true; 4])
    }

    /// More outputs than the space has components.
    fn many(
        _: &Document,
        _: &Value,
        _: &[[f64; 2]],
        _: &mut Work,
    ) -> Option<Vec<Option<[f32; 2]>>> {
        Some(vec![Some([0.0; 2]); 200])
    }

    /// A white is known by the place of its dictionary in the file: another parse of the object
    /// is the same space, another dictionary in it is not, and the call does not hold the space.
    ///
    #[test]
    fn white_known_by_place() {
        let dict = "<</WhitePoint [1 1 1]>>";
        let doc = doc(&[&format!("[{dict} {dict}]")]);
        let mut intent = Intent::new(None, Cancel::new());
        intent.start_page(1 << 20);
        let mut values = Values::new(None, Some((blank, &[])), None);
        let spaces = [0, 0, 1].map(|at| Arc::new(ColorSpace::CalRGB(Src::Value(item(&doc, at)))));
        let asked = spaces.each_ref().map(|space| {
            let mut look = values.look(&doc, &mut intent, For::Word);
            assert_eq!(look.white(space, &[1.0; 3]), Some([true; 4]));
            assert_eq!(Arc::strong_count(space), 1);
            intent.take_charges()
        });
        assert_eq!(asked, [1, 0, 1]);
    }

    /// Its items 5 and 8: a shading keeps no more than its space has components, and what is read
    /// of it is charged, once. One there is no room to read is not known: a function not read is
    /// not a function that is absent.
    #[test]
    fn shade_kept_and_charged() {
        let background = format!("[{}]", "0 ".repeat(132));
        let doc = doc(&[
            "[5 0 R <</ShadingType 4 /Decode [0 9 0 9 0 0] /Function 7 0 R>>]",
            "<</ShadingType 2 /Background 6 0 R /Function 7 0 R>>",
            &background,
            "<</FunctionType 2 /Domain [0 1] /N 1>>",
        ]);
        let space = ColorSpace::DeviceGray;
        let mut intent = Intent::new(None, Cancel::new());
        intent.start_page(1 << 20);
        let mut values = Values::new(Some(many), None, None);
        let mut look = values.look(&doc, &mut intent, For::Word);
        let shade = look.shade(&item(&doc, 0), &space);
        assert_eq!(shade.ranges.len(), 0);
        assert_eq!(shade.background.as_ref().map(|found| found.len()), Some(0));
        let took = look.intent.take_charges();
        let least = 3 * READ_OBJECT + 132 * READ_ITEM;
        assert!(took >= least as u64, "{took}");
        look.shade(&item(&doc, 0), &space);
        assert_eq!(look.intent.take_charges(), 0, "read once");

        look.intent.start_page(1);
        let shade = look.shade(&item(&doc, 1), &space);
        assert!(shade.ranges.iter().all(Option::is_none), "{shade:?}");
    }

    /// A table that is not kept is read again at each painting, and what its filter chain refers
    /// to is paid for each time; with no room for that nothing is decoded.
    #[test]
    fn table_pays_for_its_filters() {
        let doc = doc(&[
            "[5 0 R]",
            "<</Length 15 /Filter [6 0 R /LZWDecode] /DecodeParms [null 7 0 R]>>\nstream\n80004040302404>\nendstream",
            "/ASCIIHexDecode",
            // Without a predictor the decoder reads the dictionary and not its `/Colors`.
            &format!("<</Colors [{}]>>", "0 ".repeat(100)),
        ]);
        let mut intent = Intent::new(None, Cancel::new());
        intent.start_page(1 << 20);
        let mut values = Values::new(None, None, None);
        let mut look = values.look(&doc, &mut intent, For::Word);
        let lookup = Src::Value(item(&doc, 0));
        let base = ColorSpace::DeviceCMYK;
        let space = ColorSpace::DeviceGray;
        let took = [(); 2].map(|()| {
            let table = look.table(&space, None, &base, 0, &lookup);
            assert_eq!(table.len(), 4);
            look.intent.take_charges()
        });
        let least = 3 * READ_OBJECT + 100 * READ_ITEM;
        assert!(took[0] >= least as u64, "{took:?}");
        assert_eq!(took[0], took[1]);

        // Room for the stream and its filter, not for the dictionary.
        look.intent
            .start_page((3 * READ_OBJECT + 50 * READ_ITEM) as u64);
        assert_eq!(look.table(&space, None, &base, 0, &lookup).len(), 0);
        let room = 3 * READ_OBJECT + 50 * READ_ITEM;
        assert_eq!(look.intent.take_charges(), room as u64);
    }

    /// Its item 7: a name that each set of layers holds anew counts by its length.
    #[test]
    fn layers_count_the_bytes_of_a_name() {
        let name = Name::new(vec![b'n'; 10 * NAME_BYTES]);
        let mut found = Found::default();
        found.add(Ink::Spot(&name), ZERO);
        let mut marks = Marks::default();
        let mut names = Names::default();
        let new = [(); 2].map(|()| marks.join(&found, &mut names));
        assert_eq!(new, [11, 0]);
        let values = Values::new(None, None, Some(&[]));
        let mut layers = values.layers.expect("asked");
        layers.page.insert(0, (Arc::from([]), marks));
        layers.end_page(1, &BTreeSet::new(), &names);
        // The set, the ink and its page range.
        assert_eq!(layers.items, 1 + 11 + 1);
    }

    /// A hundred paintings compare the bytes of a name once for each name object, two objects
    /// of one name are one ink, and past the bound of the names held the answers are the
    /// same.
    #[test]
    fn a_painting_compares_no_name() {
        let bytes = vec![b'n'; 10 * NAME_BYTES];
        let objects = [Name::new(bytes.clone()), Name::new(bytes.clone())];
        for (room, compared) in [(HELD, 2), (0, 200)] {
            let mut names = Names {
                room,
                ..Names::default()
            };
            let mut marks = Marks::default();
            let mut new = 0;
            for name in &objects {
                for _ in 0..100 {
                    let mut found = Found::default();
                    found.add(Ink::Spot(name), ZERO);
                    new += marks.join(&found, &mut names);
                }
            }
            assert_eq!(new, 11, "the units of the ink, once");
            assert_eq!(names.compared, compared, "room for {room}");
            assert_eq!(names.among(&[&b"m"[..], &bytes]).len(), 1);
            let facts: Vec<_> = marks.facts(&names).collect();
            assert_eq!(facts, [((InkKind::Spot, bytes.clone()), ZERO)]);
        }
    }
}
