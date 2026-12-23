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

use ifpdf_model::{Category, Error, ErrorKind, Name, ObjId, Object, Value};

use crate::census::Feature;
use crate::color::{ColorSpace, Src, colorant_key};
use crate::memo::{ENTRY, Owner, Place};
use crate::read::{number, resolve};
use crate::run::Run;
use crate::space::{Node, declared, parse};

/// gs sets at most 60 spot colourants (`-dMaxSpots`).
const MAX_SPOTS: usize = 60;

/// From what number of spot colourants a space is remembered as registered: smaller ones are
/// registered again in O(the number of spot colourants), without memory per call.
const REMEMBER: usize = 8;

/// `/Alternate` links of not processed ICCBased spaces the registration follows: as
/// the painting, ≤ 8 deep.
const ICC_LINKS: usize = 8;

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

/// The registration of the spot colourants of a run.
#[derive(Default)]
pub(crate) struct Registrar {
    pub(crate) spots: Vec<Name>,
    /// The first registration of each spot colourant of `spots`, in the same order; `None` is an
    /// entry of `/Colorants` that did not parse as a Separation.
    pub(crate) first: Vec<Option<First>>,
    set: BTreeSet<Name>,
    pub(crate) dropped: Vec<Name>,
    dropped_set: BTreeSet<Name>,
    pub(crate) all: bool,
    pub(crate) capacity: Option<usize>,
    /// Spaces with more than `REMEMBER` spot colourants, all of whose spot colourants have already
    /// been registered: a repeat changes nothing. The key is the address of the `Arc`, the value
    /// holds the `Arc`, so the address is not reused within a run.
    registered: BTreeMap<usize, Arc<ColorSpace>>,
    /// Answers of the ICCBased check ([`Run::icc_owner`]) for spaces from the memo by place:
    /// how many `/Alternate` links the registration follows. Key — the `Arc` address, the
    /// value holds the `Arc`.
    icc: BTreeMap<usize, (Arc<ColorSpace>, usize)>,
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
            if self.inks.set.contains(name) {
                continue;
            }
            let beyond = self.inks.spots.len() >= capacity;
            if !beyond || !(all_named || inline_written || self.inks.dropped_set.contains(name)) {
                self.memo.retain(3 * ENTRY, None)?;
                let first = self.first(space, owner, name, component, &mut base)?;
                self.inks.set.insert(name.clone());
                self.inks.spots.push(name.clone());
                self.inks.first.push(first);
                if beyond {
                    self.note(
                        "pdf.gs_limit",
                        format!(
                            "spot colourant {} beyond the page capacity: drawn as a colourant of its own (ISO 32000-2 8.6.6.5)",
                            String::from_utf8_lossy(name.as_bytes())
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
                    // plate warning (P3h H8).
                    //
                    self.content(
                        format!(
                            "BI: spot colourant {} of a colour space written in the inline image (ISO 32000-2 8.9.7: a device space, an Indexed over one or a /ColorSpace resource name) beyond the page capacity: no plate on a separation device, painted through its alternate on a composite one",
                            String::from_utf8_lossy(name.as_bytes())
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

    /// The first registration of a spot colourant: the space, the component, the rendering intent
    /// (R10 item 11). For an entry of `/Colorants`, its Separation from the DeviceN attributes
    /// (pdfi sets every entry as a Separation before the DeviceN itself); `None` if it did not
    /// parse. `base` is the copy of the Indexed or Pattern base (or of the `/Alternate` of a not
    /// processed ICCBased) of this registration, made once. `owner` is the space that registers
    /// ([`Run::icc_owner`]).
    fn first(
        &mut self,
        space: &Arc<ColorSpace>,
        owner: &ColorSpace,
        name: &Name,
        component: Option<usize>,
        base: &mut Option<Arc<ColorSpace>>,
    ) -> Result<Option<First>, Error> {
        let intent = self
            .frame()
            .map(|frame| frame.state.intent.clone())
            .unwrap_or_else(|| Name::new(&b"RelativeColorimetric"[..]));
        let black_point = self
            .frame()
            .map(|frame| frame.state.black_point)
            .unwrap_or_default();
        let Some(component) = component else {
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
            // The entry by the ink name of the parse: the key may hold byte 0 (`ink_name`).
            let entry = colorants.and_then(|colorants| {
                let key = colorants
                    .dict()
                    .and_then(|dict| colorant_key(dict.iter().map(|(key, _)| key), name))?
                    .clone();
                colorants.key(key.as_bytes())
            });
            let entry = match entry {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            let Some(entry) = entry else {
                return Ok(None);
            };
            return Ok(match self.entry_parse(Node::File(entry)) {
                Ok(Ok(separation @ ColorSpace::Separation { .. })) => {
                    self.memo.retain(separation.weight(), None)?;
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
            });
        };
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
        Ok(Some(First {
            space: shared,
            component,
            intent,
            black_point,
        }))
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
    /// annotations are drawn (`Options::annotations`); it does not take in soft mask groups and the
    /// `/AP` state dictionaries. Each place of a value is looked through once: a shared space under
    /// N names is parsed once.
    fn capacity(&mut self) -> Result<usize, Error> {
        let mut names = BTreeSet::new();
        let mut seen: BTreeSet<ObjId> = BTreeSet::new();
        let mut places: BTreeSet<Place> = BTreeSet::new();
        let mut contexts = vec![self.page_context];
        let mut done_contexts = BTreeSet::new();
        // The `/AP /N` of all page annotations, if it is a stream, only when annotations are drawn
        // (`-dShowAnnots`).
        let list = if self.it.options.annotations {
            self.memo.annotations(self.page)?
        } else {
            Default::default()
        };
        for annotation in list.iter() {
            let ap = match annotation.value.key(b"AP") {
                Some(child) => resolve(&mut self.memo, child)?,
                None => None,
            };
            let normal = match ap.as_ref().and_then(|ap| ap.key(b"N")) {
                Some(child) => resolve(&mut self.memo, child)?,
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
            for (_, value, place) in self.scan_entries(context, Category::ColorSpace)? {
                if places.insert(place) {
                    self.declare(value, &mut seen, &mut names)?;
                }
            }
            for (_, value, _) in self.scan_entries(context, Category::XObject)? {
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
            for (_, value, place) in self.scan_entries(context, Category::Shading)? {
                if !places.insert(place) {
                    continue;
                }
                if let Some(space) = self.scan_key(&value, b"ColorSpace")? {
                    self.declare(space, &mut seen, &mut names)?;
                }
            }
            for (_, value, place) in self.scan_entries(context, Category::Pattern)? {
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
            for (_, value, place) in self.scan_entries(context, Category::Font)? {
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

    /// The object's own `/Resources` for the look-through; read errors, except limits, are skipped.
    fn scan_resources(&mut self, owner: Owner, holder: &Value) -> Result<Option<usize>, Error> {
        match self.memo.resources_of(owner, holder) {
            Ok(found) => Ok(found),
            Err(error) if error.kind == ErrorKind::Limit => Err(error),
            Err(_) => Ok(None),
        }
    }

    fn scan_entries(
        &mut self,
        context: usize,
        category: Category,
    ) -> Result<Vec<(Name, Value, Place)>, Error> {
        match self.memo.entries(context, category) {
            Ok(found) => Ok(found),
            Err(error) if error.kind == ErrorKind::Limit => Err(error),
            Err(_) => Ok(Vec::new()),
        }
    }

    fn scan_key(&mut self, value: &Value, key: &[u8]) -> Result<Option<Value>, Error> {
        match value.key(key) {
            Some(child) => match resolve(&mut self.memo, child) {
                Ok(found) => Ok(found),
                Err(error) if error.kind == ErrorKind::Limit => Err(error),
                Err(_) => Ok(None),
            },
            None => Ok(None),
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
