//! The page colourants are the `tiffsep` plates (K1, E1).
//!
//! A spot colourant is registered when a space with it is set. Before the first registration (or
//! the first setting of `All`) the run looks through the page resources once and finds the capacity
//! N: the number of different spot colourant names by the gs count. gs leaves a colourant beyond N
//! off its separation; the engine registers it like any other, with a `pdf.gs_limit` note (ISO
//! 32000-2 §8.6.6.5), except a colourant of a DeviceN that names `All`, which is discarded (class
//! G), and, under the gs reading, a colourant of a colour space written in an inline image, which
//! §8.9.7 forbids there, discarded with a `pdf.gs_reading` note. Which names are registered and
//! counted is the gs rules, not `color::spot()`.
//!
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_model::filter::Work;
use ifpdf_model::{
    AnnotationChoice, Category, Chain, Document, Error, ErrorKind, Name, ObjId, Object, Value,
};

use crate::census::Feature;
use crate::cie::{IccHeader, icc_header};
use crate::color::{ColorSpace, Src, ink_name};
use crate::memo::{ENTRY, IccRead, InkNames, Owner, Place};
use crate::read::{Reads, items, number, resolve};
use crate::run::{CANCELLED, Run, quoted};
use crate::space::{Node, declared, parse, parse_entry};

/// gs sets at most 60 spot colourants (`-dMaxSpots`).
const MAX_SPOTS: usize = 60;

/// From what number of spot colourants a space is remembered as registered: smaller ones are
/// registered again in O(the number of spot colourants), without memory per call.
const REMEMBER: usize = 8;

/// `/Alternate` links of not processed ICCBased spaces the registration follows: as
/// the painting, ≤ 8 deep.
const ICC_LINKS: usize = 8;

/// The inline-image spaces a run compares for the further definitions, at most
/// ([`crate::Interpreter::set_ink_definitions`]): their `Arc` is new at every `BI`, so each is
/// compared by content with those kept.
const INLINE_SPACES: usize = 256;

/// The steps of these comparisons in a run, at most ([`ColorSpace::same_within`]): some 50 ms.
#[doc(hidden)]
pub const INLINE_STEPS: usize = 1 << 24;

/// What one element read by [`colorant_entries`] takes from its budget: a budget of 256 MiB reads
/// 32 million elements.
const ELEMENT: usize = 8;

/// The next link of an ICCBased `/Alternate` chain (ISO 32000-2 Table 65): the alternate
/// that paints when the profile is not processed — not Pattern, with `/N` components —
/// by its registering space.
fn icc_next(space: &ColorSpace) -> Option<&ColorSpace> {
    match space {
        ColorSpace::IccBased {
            n,
            alternate: Some(alternate),
            ..
        } if !matches!(**alternate, ColorSpace::Pattern { .. })
            && alternate.components() == usize::from(*n) =>
        {
            Some(alternate.registering())
        }
        _ => None,
    }
}

/// `owner` after `links` links of [`icc_next`].
fn icc_follow(mut owner: &ColorSpace, links: usize) -> &ColorSpace {
    for _ in 0..links {
        match icc_next(owner) {
            Some(next) => owner = next,
            None => break,
        }
    }
    owner
}

/// The first registration of a spot colourant: the space, the component and the intent at the
/// moment of setting. The CMYK equivalent of the spot colourant is taken by it; the intent is that
/// of the setting, not of the painting (`/Perceptual ri` before `cs` changes `%%SeparationColor`,
/// after `cs` it does not).
///
#[derive(Clone, Debug)]
pub struct First {
    /// The Separation or DeviceN whose setting registered the spot colourant; for a `/Colorants`
    /// entry, its Separation.
    pub space: Arc<ColorSpace>,
    /// The component of the space `space`.
    pub component: usize,
    /// The intent (`ri`, `/RI`) at the moment of registration.
    pub intent: Name,
    /// `/UseBlackPtComp` at registration (the BPC mode of the equivalent, as the intent).
    ///
    pub black_point: crate::BlackPoint,
}

/// Equality by content: two runs of one page give equal ones.
impl PartialEq for First {
    fn eq(&self, other: &First) -> bool {
        self.component == other.component
            && self.intent == other.intent
            && self.black_point == other.black_point
            && self.space.same(&other.space)
    }
}

impl Eq for First {}

/// A further definition of a spot colourant ([`crate::Interpreter::set_ink_definitions`]): a space
/// the page sets whose plate another space registered before ([`First`]).
#[derive(Clone, Debug)]
pub struct Further {
    /// The index of the colourant in [`crate::Inks::spots`].
    pub spot: usize,
    /// The space that registers: the space set, or the copy of the base of an Indexed or Pattern,
    /// or of the `/Alternate` of a not processed ICCBased, as in [`First`].
    pub space: Arc<ColorSpace>,
    /// The component of `space`; `None` is the entry of its `/Colorants`, which the run does not
    /// read ([`colorant_entries`]).
    pub component: Option<usize>,
}

/// Equality by content, as of [`First`].
impl PartialEq for Further {
    fn eq(&self, other: &Further) -> bool {
        self.spot == other.spot
            && self.component == other.component
            && self.space.same(&other.space)
    }
}

impl Eq for Further {}

/// The further definitions of a run.
#[derive(Default)]
pub(crate) struct Recorder {
    pub(crate) further: Vec<Further>,
    /// Recording ended at a bound: the bytes of the switch, [`INLINE_SPACES`] or [`INLINE_STEPS`].
    pub(crate) cut: bool,
    /// The spaces from the memory by place already set: the address and the `Arc` that keeps it.
    placed: BTreeMap<usize, Arc<ColorSpace>>,
    /// The registering spaces of inline images already set, by content.
    inline: Vec<Arc<ColorSpace>>,
    /// The steps the comparisons with `inline` took.
    steps: usize,
    /// The bytes of the records (an estimate), apart from [`crate::Limits::held`].
    bytes: usize,
}

impl Recorder {
    /// Whether this is the first setting of the space at `address` whose plates `owner` registers.
    /// Out of steps it is not known, and recording ends.
    fn new_space(&mut self, address: usize, owner: &ColorSpace, shared: bool) -> bool {
        if shared {
            return !self.placed.contains_key(&address);
        }
        let mut left = INLINE_STEPS.saturating_sub(self.steps);
        let mut new = true;
        for known in &self.inline {
            match known.same_within(owner, &mut left) {
                Some(false) => {}
                Some(true) => {
                    new = false;
                    break;
                }
                None => {
                    self.cut = true;
                    return false;
                }
            }
        }
        self.steps = INLINE_STEPS.saturating_sub(left);
        new
    }

    /// Remember the space `space` at its first setting and record its plates `plates` (the index
    /// of the colourant, the component), registered by other spaces before. `base` is the copy of
    /// `owner` the registration made, if it did. Nothing fails: past a bound recording ends.
    fn record(
        &mut self,
        bound: usize,
        space: &Arc<ColorSpace>,
        owner: &ColorSpace,
        shared: bool,
        base: Option<Arc<ColorSpace>>,
        plates: Vec<(usize, Option<usize>)>,
    ) {
        let itself = std::ptr::eq(owner, &**space);
        let copied = !itself && base.is_none() && !(shared && plates.is_empty());
        let weight = if copied || !shared { owner.weight() } else { 0 };
        let bytes = self
            .bytes
            .saturating_add(ENTRY.saturating_mul(plates.len().saturating_add(1)))
            .saturating_add(weight);
        if bytes > bound || (!shared && self.inline.len() >= INLINE_SPACES) {
            self.cut = true;
            return;
        }
        self.bytes = bytes;
        let registering = match base {
            _ if itself => space.clone(),
            Some(base) => base,
            None if copied => Arc::new(owner.clone()),
            // Only remembered by its address: no record to hold a copy.
            None => space.clone(),
        };
        self.further
            .extend(plates.into_iter().map(|(spot, component)| Further {
                spot,
                space: registering.clone(),
                component,
            }));
        if shared {
            self.placed
                .insert(Arc::as_ptr(space) as usize, space.clone());
        } else {
            self.inline.push(registering);
        }
    }
}

/// The registration of the spot colourants of a run.
#[derive(Default)]
pub(crate) struct Registrar {
    pub(crate) spots: Vec<Name>,
    /// The first registration of each spot colourant of `spots`, in the same order; `None` is an
    /// entry of `/Colorants` that did not parse as a Separation.
    pub(crate) first: Vec<Option<First>>,
    /// The colourants of `spots` with their indexes.
    set: BTreeMap<Name, usize>,
    pub(crate) dropped: Vec<Name>,
    dropped_set: BTreeSet<Name>,
    pub(crate) all: bool,
    pub(crate) capacity: Option<usize>,
    /// Spaces with more than `REMEMBER` spot colourants, all of whose spot colourants have already
    /// been registered: a repeat changes nothing. The key is the address of the `Arc`, the value
    /// holds the `Arc`, so the address is not reused within a run. The space itself is charged by
    /// [`Run::space_at`], here and in the maps below.
    registered: BTreeMap<usize, Arc<ColorSpace>>,
    /// Answers of the ICCBased check ([`Run::icc_owner`]) for spaces from the memo by place:
    /// how many `/Alternate` links the registration follows. Key — the `Arc` address, the
    /// value holds the `Arc`.
    icc: BTreeMap<usize, (Arc<ColorSpace>, usize)>,
    /// The further definitions, with [`crate::Interpreter::set_ink_definitions`].
    pub(crate) recorder: Recorder,
}

/// The `/Colorants` of a DeviceN for one registration: the dictionary, and the first key of each
/// ink in dictionary order, as [`crate::colorant_key`] finds it. The key may hold byte 0
/// ([`ink_name`]).
struct Entries {
    colorants: Value,
    keys: BTreeMap<Name, Name>,
}

#[cfg(test)]
thread_local! {
    /// The keys gone through for [`Entries`].
    static KEYS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Run<'_, '_> {
    /// Setting the space `space`: the registration of its spot colourants. Inside a soft mask group
    /// and in a `d1` glyph, nothing.
    pub(crate) fn register(&mut self, space: &Arc<ColorSpace>, at: usize) -> Result<(), Error> {
        self.register_as(space, at, true, false)
    }

    /// Registration; `shared` is a space from the memory by place, its `Arc` is one per run and it
    /// can be remembered. The space of an inline image is new for every `BI`: a memory of it would
    /// hold all of them. `measured`: the space is set by `cs` or `CS` or is the space of an image,
    /// the sites where gs draws the readings of [`Run::readings`] measured.
    ///
    pub(crate) fn register_as(
        &mut self,
        space: &Arc<ColorSpace>,
        at: usize,
        shared: bool,
        measured: bool,
    ) -> Result<(), Error> {
        self.register_from(space, at, shared, measured, false)
    }

    /// The registration of the space of an image, as [`Run::register_as`] with `measured`;
    /// `written`: the `/CS` of an inline image is written in its dictionary as an array.
    ///
    pub(crate) fn register_image(
        &mut self,
        space: &Arc<ColorSpace>,
        at: usize,
        shared: bool,
        written: bool,
    ) -> Result<(), Error> {
        self.register_from(space, at, shared, true, written)
    }

    /// [`Run::register_as`]; `written` as in [`Run::register_image`].
    fn register_from(
        &mut self,
        space: &Arc<ColorSpace>,
        at: usize,
        shared: bool,
        measured: bool,
        written: bool,
    ) -> Result<(), Error> {
        let Some(frame) = self.frame() else {
            return Ok(());
        };
        if frame.mode.mask || frame.mode.d1 {
            return Ok(());
        }
        let owner = self.icc_owner(space, shared)?;
        let all = owner.is_all();
        if all {
            self.inks.all = true;
        }
        self.readings(space, at, measured);
        let plates = owner.plates();
        if plates.is_empty() && !(all && self.inks.capacity.is_none()) {
            return Ok(());
        }
        let address = Arc::as_ptr(space) as usize;
        let remember = shared && plates.len() > REMEMBER;
        if remember && self.inks.registered.contains_key(&address) {
            return Ok(());
        }
        let bound = self.it.ink_definitions.filter(|_| {
            !self.inks.recorder.cut
                && !plates.is_empty()
                && self.inks.recorder.new_space(address, owner, shared)
        });
        let mut known = Vec::new();
        // The capacity is at the first registration or the first setting of `All` (R10 item 2).
        let capacity = match self.inks.capacity {
            Some(capacity) => capacity,
            None => {
                let capacity = self.capacity()?;
                self.inks.capacity = Some(capacity);
                capacity
            }
        };
        // The copy of the base of Indexed or Pattern is one per registration, shared by its spot
        // colourants.
        let mut base = None;
        // The `/Colorants` of the space, gone through at its first plate that needs an entry.
        let mut entries = None;
        // Beyond the capacity gs leaves the colourant off its separation, a limit of its own making:
        // the colourant is registered like any other (ISO 32000-2 §8.6.6.5). A colourant of a
        // DeviceN that names `All` is broken by §8.6.6.5 and keeps the drop, also where a later
        // space sets it. Under the gs reading so does a colourant of a space written in an inline
        // image, which §8.9.7 forbids there (measures `s1201`, `s1201_d`): gs counts the resources
        // only.
        let all_named = matches!(owner, ColorSpace::DeviceN { derived, .. } if derived.all_name);
        let inline_written = written && self.it.gs_reading;
        for index in 0..plates.len() {
            let Some((name, component)) = plates.get(index) else {
                continue;
            };
            if let Some(&spot) = self.inks.set.get(name) {
                if bound.is_some() {
                    known.push((spot, component));
                }
                continue;
            }
            let beyond = self.inks.spots.len() >= capacity;
            if !beyond || !(all_named || inline_written || self.inks.dropped_set.contains(name)) {
                self.memo.retain(3 * ENTRY, None)?;
                let first = match component {
                    Some(component) => Some(self.first(space, owner, component, &mut base)?),
                    None => {
                        let entries = match &mut entries {
                            Some(entries) => entries,
                            none => none.insert(self.entries(owner)?),
                        };
                        self.first_entry(entries, name)?
                    }
                };
                self.inks.set.insert(name.clone(), self.inks.spots.len());
                self.inks.spots.push(name.clone());
                self.inks.first.push(first);
                if beyond {
                    self.note(
                        "pdf.gs_limit",
                        format!(
                            "spot colourant {} beyond the page capacity: drawn as a colourant of its own (ISO 32000-2 8.6.6.5)",
                            quoted(name.as_bytes())
                        ),
                        at,
                    );
                }
                if self.inks.spots.len() == MAX_SPOTS + 1 {
                    self.note(
                        "pdf.gs_limit",
                        format!(
                            "more than {MAX_SPOTS} spot colourants on the page; the colourants by the standard"
                        ),
                        at,
                    );
                }
            } else if !self.inks.dropped_set.contains(name) {
                self.memo.retain(2 * ENTRY, None)?;
                self.inks.dropped_set.insert(name.clone());
                self.inks.dropped.push(name.clone());
                self.memo.feature(Feature::InkDrop);
                if all_named {
                    // gs draws the page, also under `-dPDFSTOPONERROR`, on every device.
                    //
                    self.drawn_repair(
                        "spot colourant beyond the page capacity: no plate on a separation device, painted through its alternate on a composite one",
                        at,
                    );
                } else {
                    // gs reports nothing about the space and exits 0 under `-dPDFSTOPONERROR`. A
                    // `pdf.content` note: the space is outside 8.9.7, gs gives only the device's
                    // plate warning.
                    //
                    self.content(
                        format!(
                            "BI: spot colourant {} of a colour space written in the inline image (ISO 32000-2 8.9.7: a device space, an Indexed over one or a /ColorSpace resource name) beyond the page capacity: no plate on a separation device, painted through its alternate on a composite one",
                            quoted(name.as_bytes())
                        ),
                        at,
                    );
                }
            }
        }
        if remember {
            self.memo.retain(ENTRY, None)?;
            self.inks.registered.insert(address, space.clone());
        }
        if let Some(bound) = bound {
            self.inks
                .recorder
                .record(bound, space, owner, shared, base, known);
        }
        Ok(())
    }

    /// The space that registers the plates of `space`: [`ColorSpace::registering`]; for an
    /// ICCBased whose profile the check [`Run::icc`] says is not processed, its
    /// `/Alternate` (ISO 32000-2 §8.6.5.5, Table 65: the alternate paints), link by link
    /// ([`Run::icc_links`]). Asked once per space from the memo by place (`shared`).
    ///
    fn icc_owner<'s>(
        &mut self,
        space: &'s Arc<ColorSpace>,
        shared: bool,
    ) -> Result<&'s ColorSpace, Error> {
        let owner = space.registering();
        let address = Arc::as_ptr(space) as usize;
        if shared && let Some((_, links)) = self.inks.icc.get(&address) {
            return Ok(icc_follow(owner, *links));
        }
        let Some(links) = self.icc_links(owner) else {
            return Ok(owner);
        };
        if shared {
            self.memo.retain(ENTRY, None)?;
            self.inks.icc.insert(address, (space.clone(), links));
        }
        Ok(icc_follow(owner, links))
    }

    /// How many `/Alternate` links of not processed ICCBased spaces the registration of
    /// `owner` follows: the check [`Run::icc`] per link, ≤ [`ICC_LINKS`]. `None` — no
    /// question: no check, or the chain does not end in a space with plates.
    fn icc_links(&mut self, owner: &ColorSpace) -> Option<usize> {
        self.icc.as_ref()?;
        let end = icc_follow(owner, ICC_LINKS);
        if std::ptr::eq(end, owner) || (end.plates().is_empty() && !end.is_all()) {
            return None;
        }
        let mut links = 0;
        let mut at = owner;
        while links < ICC_LINKS
            && let Some(next) = icc_next(at)
            && self.icc.as_mut().is_some_and(|icc| icc(at))
        {
            at = next;
            links += 1;
        }
        Some(links)
    }

    /// The `/Colorants` of the DeviceN `owner` for one registration ([`Entries`]); `None`: none.
    fn entries(&mut self, owner: &ColorSpace) -> Result<Option<Entries>, Error> {
        let ColorSpace::DeviceN {
            attributes: Some(Src::Value(attributes)),
            ..
        } = owner
        else {
            return Ok(None);
        };
        let colorants = match attributes.key(b"Colorants") {
            Some(child) => resolve(&mut self.memo, child)?,
            None => None,
        };
        let Some(colorants) = colorants else {
            return Ok(None);
        };
        let mut keys = BTreeMap::new();
        if let Some(dict) = colorants.dict() {
            self.memo.retain(dict.len().saturating_mul(ENTRY), None)?;
            for (key, _) in dict.iter() {
                #[cfg(test)]
                KEYS.with(|keys| keys.set(keys.get() + 1));
                keys.entry(self.memo.ink(key)?)
                    .or_insert_with(|| key.clone());
            }
        }
        Ok(Some(Entries { colorants, keys }))
    }

    /// The intent and the black point compensation at the setting.
    fn setting(&self) -> (Name, crate::BlackPoint) {
        let state = self.frame().map(|frame| &frame.state);
        (
            state
                .map(|state| state.intent.clone())
                .unwrap_or_else(|| Name::new(&b"RelativeColorimetric"[..])),
            state.map(|state| state.black_point).unwrap_or_default(),
        )
    }

    /// The first registration of the entry of `/Colorants` with the ink `name`: its Separation
    /// (pdfi sets every entry as a Separation before the DeviceN itself); `None` if it did not
    /// parse.
    fn first_entry(
        &mut self,
        entries: &Option<Entries>,
        name: &Name,
    ) -> Result<Option<First>, Error> {
        let entry = entries.as_ref().and_then(|entries| {
            let key = entries.keys.get(name)?;
            entries.colorants.key(key.as_bytes())
        });
        let entry = match entry {
            Some(child) => resolve(&mut self.memo, child)?,
            None => None,
        };
        let Some(entry) = entry else {
            return Ok(None);
        };
        Ok(match self.entry_parse(Node::File(entry)) {
            Ok(Ok(separation @ ColorSpace::Separation { .. })) => {
                self.memo.retain(separation.weight(), None)?;
                let (intent, black_point) = self.setting();
                Some(First {
                    space: Arc::new(separation),
                    component: 0,
                    intent,
                    black_point,
                })
            }
            Ok(_) => None,
            Err(error) if error.kind == ErrorKind::Limit => return Err(error),
            Err(_) => None,
        })
    }

    /// The first registration of a spot colourant: the space, the component, the rendering intent
    /// (R10 item 11). `base` is the copy of the Indexed or Pattern base (or of the `/Alternate` of
    /// a not processed ICCBased) of this registration, made once. `owner` is the space that
    /// registers ([`Run::icc_owner`]).
    fn first(
        &mut self,
        space: &Arc<ColorSpace>,
        owner: &ColorSpace,
        component: usize,
        base: &mut Option<Arc<ColorSpace>>,
    ) -> Result<First, Error> {
        let (intent, black_point) = self.setting();
        let shared = if std::ptr::eq(owner, &**space) {
            space.clone()
        } else if let Some(copy) = base {
            copy.clone()
        } else {
            self.memo.retain(owner.weight(), None)?;
            let copy = Arc::new(owner.clone());
            *base = Some(copy.clone());
            copy
        };
        Ok(First {
            space: shared,
            component,
            intent,
            black_point,
        })
    }

    /// Where gs reads the space otherwise than the standard (1≠): `All` in a DeviceN is a gs
    /// complaint (G). An empty name and `N`, `No`, `Non` of a Separation or DeviceN are inks, the
    /// `/Process /Components` names of an NChannel with a CMYK `/Process` are process components:
    /// the render's count of kind C5 carries that difference, there is no note.
    ///
    fn readings(&mut self, space: &ColorSpace, at: usize, measured: bool) {
        match space {
            ColorSpace::DeviceN { derived, .. } => {
                if !space.nchannel() && derived.repeated {
                    self.content(
                        "DeviceN with a repeated colourant name (class 2): one plate",
                        at,
                    );
                }
                if derived.all_name {
                    let text = "DeviceN with the name All: among several names All is a spot colourant, a lone one acts as Separation All";
                    if measured {
                        // Equal to gs at `cs`, `CS` and in an image, also under the switch; only
                        // the space itself, not a base (not measured).
                        //
                        self.drawn_repair(text, at);
                    } else {
                        self.repair(text, at);
                    }
                }
            }
            ColorSpace::Indexed { base, .. } => self.readings(base, at, false),
            ColorSpace::Pattern { base: Some(base) } => self.readings(base, at, false),
            _ => {}
        }
    }

    /// The capacity N (E1, 'Output'): a look through the page resources without executing and
    /// unpacking. It takes in `/ColorSpace`, recursively the resources of forms, images, shadings,
    /// patterns, Type 3 fonts and the `/AP /N` of all annotations, if it is a stream and
    /// annotations are drawn (`Options::annotations`), those the choice leaves out included; it does
    /// not take in soft mask groups and the `/AP` state dictionaries. Each place of a value is looked
    /// through once: a shared space under N names is parsed once.
    fn capacity(&mut self) -> Result<usize, Error> {
        let mut names = BTreeSet::new();
        let mut seen: BTreeSet<ObjId> = BTreeSet::new();
        let mut places: BTreeSet<Place> = BTreeSet::new();
        let mut contexts = vec![self.page_context];
        let mut done_contexts = BTreeSet::new();
        // The sub-dictionaries looked through, by the object at the end of the reference and the
        // category: `places` and `seen` hold all their entries, so a second look gives nothing
        // new. At most one a category of a context, whose own entry counts for it.
        let mut subs: BTreeSet<(ObjId, Category)> = BTreeSet::new();
        // The `/AP /N` of all page annotations, if it is a stream, only when annotations are drawn
        // (`-dShowAnnots`).
        let choice = self.it.options.annotations;
        let list = if choice == AnnotationChoice::None {
            Default::default()
        } else {
            self.memo.annotations(self.page, choice)?
        };
        for annotation in list.iter() {
            // `/AP` or `/AP /N` that cannot be read, of an entry the choice leaves out, is absent.
            //
            let passed = choice.passes_broken() && !annotation.shown();
            let ap = self.appearance_key(&annotation.value, b"AP", passed)?;
            let normal = match &ap {
                Some(ap) => self.appearance_key(ap, b"N", passed)?,
                None => None,
            };
            if let Some(normal) = normal
                && normal.stream().is_some()
                && let Some(id) = normal.id()
                && seen.insert(id)
                && let Some(context) = self.scan_resources(Owner::Object(id), &normal)?
            {
                contexts.push(context);
            }
        }
        while let Some(context) = contexts.pop() {
            if !done_contexts.insert(context) {
                continue;
            }
            for (_, value, place) in self.scan_entries(context, Category::ColorSpace, &mut subs)? {
                if places.insert(place) {
                    self.declare(value, &mut seen, &mut names)?;
                }
            }
            for (_, value, _) in self.scan_entries(context, Category::XObject, &mut subs)? {
                let Some(id) = value.id() else { continue };
                if !seen.insert(id) {
                    continue;
                }
                if self.name_is(&value, b"Subtype", b"Image")? {
                    if let Some(space) = self.scan_key(&value, b"ColorSpace")? {
                        self.declare(space, &mut seen, &mut names)?;
                    }
                } else if let Some(next) = self.scan_resources(Owner::Object(id), &value)? {
                    contexts.push(next);
                }
            }
            for (_, value, place) in self.scan_entries(context, Category::Shading, &mut subs)? {
                if !places.insert(place) {
                    continue;
                }
                if let Some(space) = self.scan_key(&value, b"ColorSpace")? {
                    self.declare(space, &mut seen, &mut names)?;
                }
            }
            for (_, value, place) in self.scan_entries(context, Category::Pattern, &mut subs)? {
                if !places.insert(place) {
                    continue;
                }
                let kind = self
                    .scan_key(&value, b"PatternType")?
                    .and_then(|found| found.object().and_then(number));
                if kind == Some(2.0) {
                    if let Some(shading) = self.scan_key(&value, b"Shading")?
                        && let Some(space) = self.scan_key(&shading, b"ColorSpace")?
                    {
                        self.declare(space, &mut seen, &mut names)?;
                    }
                } else if let Some(id) = value.id()
                    && let Some(next) = self.scan_resources(Owner::Object(id), &value)?
                {
                    contexts.push(next);
                }
            }
            for (_, value, place) in self.scan_entries(context, Category::Font, &mut subs)? {
                if !places.insert(place.clone()) || !self.name_is(&value, b"Subtype", b"Type3")? {
                    continue;
                }
                let owner = match value.id() {
                    Some(id) => Owner::Object(id),
                    None => Owner::Font(place),
                };
                if let Some(next) = self.scan_resources(owner, &value)? {
                    contexts.push(next);
                }
            }
        }
        Ok(names.len())
    }

    /// The value of `key` on the way to the appearance of an annotation; with `passed` one that
    /// cannot be read is absent, limits apart ([`Run::scan_key`]).
    fn appearance_key(
        &mut self,
        value: &Value,
        key: &[u8],
        passed: bool,
    ) -> Result<Option<Value>, Error> {
        if passed {
            return self.scan_key(value, key);
        }
        match value.key(key) {
            Some(child) => resolve(&mut self.memo, child),
            None => Ok(None),
        }
    }

    /// The object's own `/Resources` for the look-through; read errors, except limits, are skipped.
    fn scan_resources(&mut self, owner: Owner, holder: &Value) -> Result<Option<usize>, Error> {
        match self.memo.resources_of(owner, holder) {
            Ok(found) => Ok(found),
            Err(error) if error.kind == ErrorKind::Limit => Err(error),
            Err(_) => Ok(None),
        }
    }

    /// The entries of a sub-dictionary for the look-through; of one in `subs` none.
    fn scan_entries(
        &mut self,
        context: usize,
        category: Category,
        subs: &mut BTreeSet<(ObjId, Category)>,
    ) -> Result<Vec<(Name, Value, Place)>, Error> {
        let entries = match self.memo.sub_end(context, category) {
            Ok(Some(sub)) if !subs.insert((sub, category)) => return Ok(Vec::new()),
            Ok(_) => self.memo.entries(context, category),
            Err(error) => Err(error),
        };
        match entries {
            Ok(found) => Ok(found),
            Err(error) if error.kind == ErrorKind::Limit => Err(error),
            Err(_) => Ok(Vec::new()),
        }
    }

    fn scan_key(&mut self, value: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
        self.scan_poll(value)?;
        match value.key(key) {
            Some(child) => match resolve(&mut self.memo, child) {
                Ok(found) => Ok(found),
                Err(error) if error.kind == ErrorKind::Limit => Err(error),
                Err(_) => Ok(None),
            },
            None => Ok(None),
        }
    }

    /// A poll of the cancel flag at each entry of the look-through: it reads every space of the
    /// page between two operators, so the poll of [`Run::count_operator`] does not reach it.
    fn scan_poll(&self, value: &Value) -> Result<(), Error> {
        match self.cancel.is_cancelled() {
            true => Err(crate::memo::limit(CANCELLED, value.id())),
            false => Ok(()),
        }
    }

    /// The key value is the name `name`; a comparison without copying the bytes.
    ///
    fn name_is(&mut self, value: &Value, key: &[u8], name: &[u8]) -> Result<bool, Error> {
        Ok(self
            .scan_key(value, key)?
            .is_some_and(|found| found.object().and_then(Object::as_name) == Some(name)))
    }

    /// The spot colourant names of a declared space; a space by reference once.
    fn declare(
        &mut self,
        value: Value,
        seen: &mut BTreeSet<ObjId>,
        names: &mut BTreeSet<Name>,
    ) -> Result<(), Error> {
        self.scan_poll(&value)?;
        if let Some(id) = value.id()
            && !seen.insert(id)
        {
            return Ok(());
        }
        match parse(&mut self.memo, Node::File(value), 0) {
            Ok(Ok(space)) => {
                // The alternate of a not processed ICCBased registers.
                let owner = space.registering();
                match self.icc_links(owner) {
                    Some(links) => declared(icc_follow(owner, links), names),
                    None => declared(&space, names),
                }
            }
            Ok(Err(_)) => {}
            Err(error) if error.kind == ErrorKind::Limit => return Err(error),
            Err(_) => {}
        }
        Ok(())
    }
}

/// The refusal of a reading of [`colorant_entries`] past its budget.
const ENTRIES_SPENT: &str = "the budget of the /Colorants entries is spent";

/// The document read after a run for [`colorant_entries`], as the gs reading of the run reads it
/// but for a resource name inside the entry: the resources of the run are gone, so none is held.
///
struct EntryReads<'d, 'w> {
    doc: &'d Document,
    work: &'w mut Work,
    icc: IccRead,
    /// The inks of the cut names read ([`Reads::ink`]).
    inks: InkNames,
}

/// Take `bytes` from the budget of [`colorant_entries`]; `false` once it is spent.
fn take(work: &mut Work, bytes: usize) -> bool {
    let left = work.left().saturating_sub(bytes);
    *work = Work::new(left);
    left > 0
}

impl EntryReads<'_, '_> {
    /// Take the reading of `count` elements from the budget; `false` once it is spent.
    fn spend(&mut self, count: usize) -> bool {
        take(self.work, count.saturating_mul(ELEMENT))
    }
}

impl Reads for EntryReads<'_, '_> {
    fn fetch(&mut self, id: ObjId) -> Result<Option<Value>, Error> {
        let Some(parsed) = self.doc.get(id)? else {
            return Ok(None);
        };
        if !self.spend(parsed.items) {
            return Err(crate::memo::limit(ENTRIES_SPENT, Some(id)));
        }
        self.doc.value(id)
    }

    fn follow(&mut self, id: ObjId) -> Result<Chain, Error> {
        self.doc.follow(id)
    }

    fn profile_header(&mut self, profile: &Value) -> IccHeader {
        let (header, spent) = icc_header(self.doc, profile, self.work.left());
        *self.work = Work::new(self.work.left().saturating_sub(spent));
        header
    }

    fn ink(&mut self, written: &Name) -> Result<Name, Error> {
        let work = &mut *self.work;
        self.inks.ink(written, |bytes| match take(work, bytes) {
            true => Ok(()),
            false => Err(crate::memo::limit(ENTRIES_SPENT, None)),
        })
    }

    fn walked(&mut self, elements: usize) -> Result<(), Error> {
        match self.spend(elements) {
            true => Ok(()),
            false => Err(crate::memo::limit(ENTRIES_SPENT, None)),
        }
    }

    fn device_by_n(&self) -> bool {
        self.icc == IccRead::Device
    }

    fn members(&self) -> bool {
        true
    }
}

/// The Separations that the `/Colorants` of the DeviceN `space` gives for the ink names `names`,
/// in their order, read after a run for its [`Further`] definitions without a component: the
/// key and the parse are those of the first registration under the gs reading, in one pass over the
/// dictionary. `None` is an entry that is missing, does not parse, is of another family, or needs a
/// resource name inside it (ISO 32000-2 §8.6.3 has the space given directly); an entry that is a
/// resource name itself is the value the run found ([`ColorSpace::held_colorant`]).
///
/// The objects read and the profiles decoded are taken from `work`; once it is spent
/// (`work.left()` is 0), every further entry is `None`.
pub fn colorant_entries(
    doc: &Document,
    space: &ColorSpace,
    names: &[&Name],
    work: &mut Work,
) -> Vec<Option<Arc<ColorSpace>>> {
    let mut found = vec![None; names.len()];
    let mut reads = EntryReads {
        doc,
        work,
        icc: IccRead::of(true, doc.gs_stop()),
        inks: InkNames::default(),
    };
    let ColorSpace::DeviceN {
        attributes: Some(Src::Value(attributes)),
        ..
    } = space
    else {
        return found;
    };
    let Some(colorants) = attributes
        .key(b"Colorants")
        .and_then(|child| resolve(&mut reads, child).ok().flatten())
    else {
        return found;
    };
    let Some(dict) = colorants.dict() else {
        return found;
    };
    // The first key of each ink, as `Run::entries` takes it.
    let mut keys: BTreeMap<&Name, Option<&Name>> = names.iter().map(|name| (*name, None)).collect();
    for (key, _) in dict.iter() {
        if let Some(slot @ None) = keys.get_mut(&ink_name(key)) {
            *slot = Some(key);
        }
    }
    for (slot, name) in found.iter_mut().zip(names) {
        if let Some(Some(key)) = keys.get(name) {
            *slot = colorant_entry(&mut reads, space, &colorants, key).map(Arc::new);
        }
    }
    found
}

/// The entry `key` of `colorants`, the `/Colorants` of `space`; `None` as in [`colorant_entries`].
fn colorant_entry(
    reads: &mut EntryReads<'_, '_>,
    space: &ColorSpace,
    colorants: &Value,
    key: &Name,
) -> Option<ColorSpace> {
    let mut entry = resolve(reads, colorants.key(key.as_bytes())?).ok()??;
    if matches!(entry.object(), Some(Object::Name(_))) {
        entry = space.held_colorant(key)?.clone();
    }
    if !reads.spend(items(entry.object()?)) {
        return None;
    }
    match parse_entry(reads, Node::File(entry)) {
        Ok(Ok(separation @ ColorSpace::Separation { .. })) => Some(separation),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memo::LOOKS;
    use crate::{Interpreter, Options, Outcome};

    /// One page: the content, the resources, the objects from 5 on.
    fn page(content: &str, resources: &str, objects: &[&str]) -> Document {
        let mut bodies = vec![
            "<</Type /Catalog /Pages 2 0 R>>".to_owned(),
            "<</Type /Pages /Kids [3 0 R] /Count 1>>".to_owned(),
            format!(
                "<</Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Resources {resources} /Contents 4 0 R>>"
            ),
            format!(
                "<</Length {}>>\nstream\n{content}\nendstream",
                content.len()
            ),
        ];
        bodies.extend(objects.iter().map(|body| (*body).to_owned()));
        let mut out = "%PDF-1.7\n".to_owned();
        let mut table = "0000000000 65535 f \n".to_owned();
        for (index, body) in bodies.iter().enumerate() {
            table.push_str(&format!("{:010} 00000 n \n", out.len()));
            out.push_str(&format!("{} 0 obj\n{body}\nendobj\n", index + 1));
        }
        let (size, xref) = (bodies.len() + 1, out.len());
        out.push_str(&format!(
            "xref\n0 {size}\n{table}trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n"
        ));
        Document::open(
            ifpdf_model::Bytes::from(out.into_bytes()),
            &ifpdf_model::Limits::default(),
        )
        .expect("file")
    }

    fn separation(alternate: &str, c1: &str) -> String {
        format!(
            "[/Separation /X {alternate} <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [{c1}] /N 1>>]"
        )
    }

    /// The switch of the further definitions changes nothing else of the outcome, the work and
    /// the notes included, whatever its bound; a space set twice is no further definition of
    /// itself, and two inline images over one written Separation are one.
    #[test]
    fn further_definitions_change_nothing_else() {
        let inline = |table: &str| {
            format!(
                "BI /W 1 /H 1 /BPC 8 /CS [/I {} 1 <{table}>] ID 0 EI\n",
                separation("/G", "0.5")
            )
        };
        let content = format!(
            "/A cs 1 scn /A cs 1 scn /N cs 1 1 scn 0 0 1 1 re f\n{}{}/B cs /C cs",
            inline("00FF"),
            inline("FF00")
        );
        let resources = format!(
            "<</ColorSpace <</A {} /B {} /C {} /N [/DeviceN [/X /Y] /DeviceGray 5 0 R <</Colorants <</X 6 0 R>>>>]>>>>",
            separation("/DeviceGray", "0.1"),
            separation("/DeviceGray", "0.2"),
            separation("/DeviceGray", "0.3"),
        );
        let doc = page(
            &content,
            &resources,
            &[
                "<</FunctionType 4 /Domain [0 1 0 1] /Range [0 1] /Length 7>>\nstream\n{ pop }\nendstream",
                "[/Separation /X 7 0 R 8 0 R]",
                "/DeviceGray",
                "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.4] /N 1>>",
            ],
        );
        let run = |bound: Option<usize>| -> Outcome {
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("interpreter")
                .value;
            interpreter.set_gs_reading(true);
            interpreter.set_ink_definitions(bound);
            let page = doc.page(1).expect("page").expect("page");
            interpreter.inks(&page).expect("run")
        };
        // The outcome without the two fields, and them.
        let split = |mut outcome: Outcome| {
            let further = std::mem::take(&mut outcome.inks.further);
            let cut = std::mem::take(&mut outcome.inks.further_cut);
            (format!("{outcome:?}"), further, cut)
        };
        let (off, none, cut) = split(run(None));
        assert!(none.is_empty() && !cut);
        let (on, further, cut) = split(run(Some(1 << 20)));
        assert_eq!(on, off);
        assert!(!cut);
        let got: Vec<_> = further
            .iter()
            .map(|found| (found.spot, found.space.family(), found.component))
            .collect();
        assert_eq!(
            got,
            [
                (0, "DeviceN", None),
                (0, "Separation", Some(0)),
                (0, "Separation", Some(0)),
                (0, "Separation", Some(0)),
            ]
        );
        // Room for the registering space and the DeviceN with its record, not for all.
        let (low, further, cut) = split(run(Some(4 * ENTRY)));
        assert_eq!(low, off);
        assert!(cut);
        assert_eq!(further.len(), 1);
    }

    /// Inline images over 40 spaces of the page that differ in the last element of their functions,
    /// or in the last byte of their names, end the recording by the steps of their comparisons
    /// alone.
    #[test]
    fn comparisons_of_inline_spaces_have_a_count() {
        let zeros = "0 ".repeat(4_000);
        let letters = "n".repeat(60_000);
        let functions = |at: usize| {
            format!(
                "[/Separation /X /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 /Z [{zeros}{at}]>>]"
            )
        };
        let names = |at: usize| format!("[/Separation /{letters}{at:02} /DeviceGray 5 0 R]");
        let cut = |space: &dyn Fn(usize) -> String, images: usize| {
            let spaces: String = (0..40).map(|at| format!("/S{at} {} ", space(at))).collect();
            let content: String = (0..40)
                .chain(std::iter::repeat_n(39, images))
                .map(|at| format!("BI /W 1 /H 1 /BPC 8 /CS [/I /S{at} 0 <00>] ID 0 EI\n"))
                .collect();
            let doc = page(
                &content,
                &format!("<</ColorSpace <<{spaces}>>>>"),
                &["<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>"],
            );
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("interpreter")
                .value;
            interpreter.set_gs_reading(true);
            interpreter.set_ink_definitions(Some(usize::MAX));
            let page = doc.page(1).expect("page").expect("page");
            interpreter.inks(&page).expect("run").inks.further_cut
        };
        assert!(cut(&functions, 150), "functions");
        assert!(cut(&names, 600), "names");
    }

    /// A registration goes through the `/Colorants` keys once, not once an entry; of two keys
    /// with one ink the first in dictionary order gives the entry.
    #[test]
    fn colorants_are_gone_through_once() {
        let tint = "/DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>";
        let registered = |colorants: &str| {
            let resources = format!(
                "<</ColorSpace <</N [/DeviceN [/Own] {tint} <</Colorants <<{colorants}>>>>]>>>>"
            );
            let doc = page("/N cs", &resources, &[]);
            let interpreter = Interpreter::new(&doc, Options::default())
                .expect("interpreter")
                .value;
            let page = doc.page(1).expect("page").expect("page");
            KEYS.with(|keys| keys.set(0));
            let outcome = interpreter.inks(&page).expect("run");
            (outcome.inks, KEYS.with(std::cell::Cell::get))
        };
        let fifty: String = (0..50)
            .map(|index| format!("/K{index} [/Separation /K{index} {tint}] "))
            .collect();
        let (inks, keys) = registered(&fifty);
        assert_eq!(inks.spots.len(), 51);
        assert!(inks.first.iter().all(Option::is_some));
        assert_eq!(keys, 50);

        let (inks, _) = registered(&format!(
            "/X#00a [/Separation /P {tint}] /X#00b [/Separation /Q {tint}]"
        ));
        let entry = inks.first.first().and_then(Option::as_ref).expect("entry");
        let ColorSpace::Separation { name, .. } = &*entry.space else {
            panic!("the entry: {entry:?}");
        };
        assert_eq!(
            (inks.spots[0].as_bytes(), name.as_bytes()),
            (&b"X"[..], &b"P"[..])
        );
    }

    /// The capacity goes through a shared sub-dictionary once, and through one that stands under
    /// two categories once as each.
    #[test]
    fn the_capacity_looks_through_a_sub_dictionary_once() {
        let counted = |resources: &str, objects: &[String]| {
            let objects: Vec<&str> = objects.iter().map(|body| &**body).collect();
            let doc = page("/S cs 1 scn", resources, &objects);
            let interpreter = Interpreter::new(&doc, Options::default())
                .expect("interpreter")
                .value;
            let page = doc.page(1).expect("page").expect("page");
            LOOKS.with(|looks| looks.borrow_mut().clear());
            let outcome = interpreter.inks(&page).expect("run");
            outcome.inks.capacity
        };
        let looks = |number: u32, category: Category| {
            let look = ("entries", ObjId::new(number, 0), Some(category));
            LOOKS.with(|looks| {
                looks
                    .borrow()
                    .iter()
                    .filter(|found| **found == look)
                    .count()
            })
        };
        let spot = |name: &str| separation("/DeviceGray", "1").replace("/X", name);
        let form = |resources: &str| {
            format!(
                "<</Subtype /Form /BBox [0 0 9 9] /Resources <<{resources}>> /Length 0>>\nstream\n\nendstream"
            )
        };

        let listed: String = (0..20)
            .map(|at| format!("/F{at} {} 0 R ", 6 + at))
            .collect();
        let mut objects = vec![format!("<</A {} /B {}>>", spot("/A"), spot("/B"))];
        objects.extend(vec![form("/ColorSpace 5 0 R"); 20]);
        let resources = format!(
            "<</ColorSpace <</S {}>> /XObject <<{listed}>>>>",
            spot("/S")
        );
        assert_eq!(counted(&resources, &objects), Some(3));
        assert_eq!(looks(5, Category::ColorSpace), 1);

        let objects = [
            format!("<</S {} /F 6 0 R>>", spot("/S")),
            form(&format!("/ColorSpace <</A {}>>", spot("/A"))),
        ];
        let both = "<</ColorSpace 5 0 R /XObject 5 0 R>>";
        // `/A` is not counted: the form was taken for a space first.
        assert_eq!(counted(both, &objects), Some(1));
        for category in [Category::ColorSpace, Category::XObject] {
            assert_eq!(looks(5, category), 1, "{category:?}");
        }
    }
}
