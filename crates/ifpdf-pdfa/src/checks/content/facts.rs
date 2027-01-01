//! The colour facts of the P3a-2 pass.
//!
//! - The Device colour of a stream (T60 (a), (b)): the Device operators of the lexis and the space
//!   at painting of the census, declared before the `/Default*` substitution; only the families
//!   without an independent `/Default*` in the resources of the stream go into the fact (T61),
//!   otherwise the `/Default*` entry is used.
//! - The use of a colour object (space, shading, image, pattern) in a stream: per object, the
//!   families without an independent `/Default*` of the streams where it is used are accumulated,
//!   and the first such stream per family; there are no 'object × stream' pairs.
//! - The `/CS` of transparency groups (T60 (v)), OPM (6.2.4.2), page transparency (T66).
//!
//! The judges — after the pass (`checks/color.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    Color, ColorSpace, GState, Group, Image, Paint, PaintKind, Span, Src, StreamRef,
};
use ifpdf_cos::{ObjId, Object};
use ifpdf_model::{Category, Document, Resources, Step, Value};

use super::{Hit, Key, Target, Used};
use crate::chain;
use crate::checks::graphics::blend_taken;

/// A Device family.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum Family {
    Gray,
    Rgb,
    Cmyk,
}

/// All three families — the mask.
const ALL: u8 = 7;

impl Family {
    pub const ALL: [Family; 3] = [Family::Gray, Family::Rgb, Family::Cmyk];

    /// A bit of the family mask.
    pub fn bit(self) -> u8 {
        match self {
            Family::Gray => 1,
            Family::Rgb => 2,
            Family::Cmyk => 4,
        }
    }

    /// The `/Default*` entry of a family.
    pub fn default_name(self) -> &'static [u8] {
        match self {
            Family::Gray => b"DefaultGray",
            Family::Rgb => b"DefaultRGB",
            Family::Cmyk => b"DefaultCMYK",
        }
    }

    /// The number of components.
    fn components(self) -> usize {
        match self {
            Family::Gray => 1,
            Family::Rgb => 3,
            Family::Cmyk => 4,
        }
    }

    /// The family by the number of components (a `/Default*` replacement has the same number,
    /// 8.6.5.6).
    fn of_components(components: usize) -> Option<Family> {
        Family::ALL
            .into_iter()
            .find(|family| family.components() == components)
    }
}

/// Values by Device family.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Families<T> {
    pub gray: T,
    pub rgb: T,
    pub cmyk: T,
}

impl<T> Families<T> {
    pub fn get(&self, family: Family) -> &T {
        match family {
            Family::Gray => &self.gray,
            Family::Rgb => &self.rgb,
            Family::Cmyk => &self.cmyk,
        }
    }

    pub fn get_mut(&mut self, family: Family) -> &mut T {
        match family {
            Family::Gray => &mut self.gray,
            Family::Rgb => &mut self.rgb,
            Family::Cmyk => &mut self.cmyk,
        }
    }
}

/// The names of `/Default*` entries — a lookup at substitution does not count as a use (T61).
pub(crate) const DEFAULTS: [&[u8]; 3] = [b"DefaultGray", b"DefaultRGB", b"DefaultCMYK"];

/// The Device family by name: the full names; for an inline image (`inline`) — also the
/// abbreviations of Table 94 of ISO 32000-1.
pub(crate) fn device_family(name: &[u8], inline: bool) -> Option<Family> {
    match name {
        b"DeviceGray" => Some(Family::Gray),
        b"DeviceRGB" => Some(Family::Rgb),
        b"DeviceCMYK" => Some(Family::Cmyk),
        b"G" if inline => Some(Family::Gray),
        b"RGB" if inline => Some(Family::Rgb),
        b"CMYK" if inline => Some(Family::Cmyk),
        _ => None,
    }
}

/// The key of a resource dictionary: the holder, the number and the way inside the holder
/// (`Resources::holder`, `Resources::id`, `Resources::path`).
pub(crate) type ResKey = (Option<ObjId>, Option<ObjId>, Vec<Step>);

pub(super) fn res_key(resources: &Resources<'_>) -> ResKey {
    (
        resources.holder(),
        resources.id(),
        resources.path().to_vec(),
    )
}

/// The stream of the list by the place of an operator: the parts of `/Contents` — one stream of the
/// page.
pub(crate) fn target_of(stream: StreamRef, page: usize) -> Target {
    match stream {
        StreamRef::Contents { .. } => Target::Contents(page),
        StreamRef::Object(id) => Target::Object(id),
    }
}

/// The `/Default*` of a resource dictionary (T61): the entries by family — the key of the used one
/// and the dereferenced value — and the mask of the families with an independent entry.
#[derive(Clone, Debug, Default)]
pub(crate) struct Defaults {
    pub entries: Families<Option<(Key, Value)>>,
    pub independent: u8,
}

/// The use of a colour object: the families without an independent `/Default*` in at least one
/// stream of use, and the first such stream per family with the page it was read on.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Spread {
    pub mask: u8,
    pub first: Families<Option<(Target, usize)>>,
    /// The resource dictionaries of the streams of use with an independent `/Default*`: the entry
    /// of a family whose Device space is inside the object substitutes it and is used (8.6.5.6: the
    /// Indexed base, the alternate, the pattern space; T61). Once per dictionary.
    pub covered: BTreeSet<ResKey>,
}

/// The colour facts of the pass.
#[derive(Debug, Default)]
pub(crate) struct Colors {
    /// The `/Default*` of resource dictionaries — once per dictionary.
    pub defaults: BTreeMap<ResKey, Defaults>,
    /// The `/Default*` parses.
    pub default_reads: u64,
    /// The Device colour of a stream for families without an independent `/Default*`: the first
    /// place and the number of places per family (the `/CS` of a group has no place).
    pub device: BTreeMap<Target, Families<Hit>>,
    /// The streams and families whose lexis places are in [`Colors::device`].
    pub lexed: BTreeSet<(Target, Family)>,
    /// The uses of colour objects (the category and the key of the set of used).
    pub spread: BTreeMap<(Category, Key), Spread>,
    /// OPM 1 with overprint and painting of ICCBased with 4 components (6.2.4.2-2).
    pub opm: BTreeMap<Target, Hit>,
    /// Pages with transparency (T66, T87).
    pub transparent: BTreeSet<usize>,
    /// The appearance streams the second censuses found transparent (T87): each is run once, and every
    /// page whose printed annotation names it has transparency.
    pub appearances: BTreeSet<ObjId>,
    /// The entries of [`Spread::covered`] and the pairs of `Pass::pairs` together: both grow with the
    /// product of what is used and the dictionaries it is used with.
    pub kept: Kept,
}

impl Colors {
    /// The `/Default*` of dictionary `resources`: the parse — once per dictionary.
    pub(crate) fn defaults_of(
        &mut self,
        doc: &Document,
        number: u8,
        resources: &Resources<'_>,
    ) -> &Defaults {
        let key = res_key(resources);
        let reads = &mut self.default_reads;
        self.defaults.entry(key).or_insert_with(|| {
            *reads += 1;
            read_defaults(doc, number, resources)
        })
    }

    /// The parsed `/Default*`, the transparent appearances and the count of what is held go to `other`,
    /// which has none: a dictionary is parsed once, an appearance judged until it is known to be
    /// transparent, and the bound is one for the document.
    pub(super) fn lend(&mut self, other: &mut Colors) {
        other.defaults = std::mem::take(&mut self.defaults);
        other.default_reads = std::mem::take(&mut self.default_reads);
        other.appearances = std::mem::take(&mut self.appearances);
        other.kept = std::mem::take(&mut self.kept);
    }

    /// The facts of content that is not shown: a place of a stream only where the shown content has
    /// none, so nothing is counted twice; the uses, which are no count, all. The transparency of
    /// `other` is that of the annotations alone ([`Watch`]).
    pub(super) fn fill(&mut self, other: Colors) {
        self.transparent.extend(other.transparent);
        for (target, families) in other.device {
            let mine = self.device.entry(target).or_default();
            for family in Family::ALL {
                let hit = mine.get_mut(family);
                if hit.count == 0 {
                    *hit = *families.get(family);
                }
            }
        }
        for (target, hit) in other.opm {
            self.opm.entry(target).or_insert(hit);
        }
        for (key, spread) in other.spread {
            let mine = self.spread.entry(key).or_default();
            for family in Family::ALL {
                if spread.mask & !mine.mask & family.bit() != 0 {
                    *mine.first.get_mut(family) = *spread.first.get(family);
                }
            }
            mine.mask |= spread.mask;
            // What both have was counted twice.
            let counted = mine.covered.len() + spread.covered.len();
            mine.covered.extend(spread.covered);
            self.kept.count -= counted - mine.covered.len();
        }
    }

    /// The key of dictionary `resources`, its `/Default*` parsed.
    fn parsed(&mut self, doc: &Document, number: u8, resources: &Resources<'_>) -> ResKey {
        let key = res_key(resources);
        if !self.defaults.contains_key(&key) {
            self.defaults_of(doc, number, resources);
        }
        key
    }

    /// The Device colour of family `family` in stream `target` with resources `resources` (T61):
    /// with an independent `/Default*` the entry is used, otherwise it is a fact of the stream.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn device_color(
        &mut self,
        doc: &Document,
        number: u8,
        used: &mut BTreeMap<(Category, Key), Used>,
        page: usize,
        target: Target,
        resources: &Resources<'_>,
        family: Family,
        hit: Hit,
    ) {
        let resources = self.parsed(doc, number, resources);
        self.device_in(used, page, target, resources, family, hit);
    }

    /// The Device operators of family `family` in the lexis of stream `target`, read with
    /// `resources`: like [`Colors::device_color`], but the places of the lexis count once a stream
    /// and family, whatever dictionaries it is read with.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn lexis_color(
        &mut self,
        doc: &Document,
        number: u8,
        used: &mut BTreeMap<(Category, Key), Used>,
        page: usize,
        target: Target,
        resources: &Resources<'_>,
        family: Family,
        hit: Hit,
    ) {
        let resources = self.parsed(doc, number, resources);
        let open = self
            .defaults
            .get(&resources)
            .is_some_and(|defaults| defaults.independent & family.bit() == 0);
        if open && !self.lexed.insert((target, family)) {
            return;
        }
        self.device_in(used, page, target, resources, family, hit);
    }

    /// A restored Device colour: the resource dictionary of the painting stream is already
    /// parsed.
    pub(crate) fn restored(
        &mut self,
        used: &mut BTreeMap<(Category, Key), Used>,
        page: usize,
        target: Target,
        resources: ResKey,
        family: Family,
        hit: Hit,
    ) {
        self.device_in(used, page, target, resources, family, hit);
    }

    /// [`Colors::device_color`] by the key of an already parsed dictionary.
    fn device_in(
        &mut self,
        used: &mut BTreeMap<(Category, Key), Used>,
        page: usize,
        target: Target,
        resources: ResKey,
        family: Family,
        hit: Hit,
    ) {
        let Some(defaults) = self.defaults.get(&resources) else {
            return;
        };
        if defaults.independent & family.bit() == 0 {
            let hit = Hit {
                page: Some(page),
                ..hit
            };
            merge(self.device.entry(target).or_default().get_mut(family), hit);
            return;
        }
        let open = ALL & !defaults.independent;
        if let Some((key, value)) = defaults.entries.get(family).clone() {
            let key = (Category::ColorSpace, key);
            used.entry(key.clone()).or_insert(Used { value, page });
            self.spread(key, open, (target, page));
        }
    }

    /// The colour object `key` is used in stream `target` with resources `resources`: the families
    /// without an independent `/Default*` — into [`Spread::mask`], a dictionary with an independent
    /// one — into [`Spread::covered`].
    pub(crate) fn use_object(
        &mut self,
        doc: &Document,
        number: u8,
        resources: &Resources<'_>,
        key: (Category, Key),
        at: (Target, usize),
    ) {
        let independent = self.defaults_of(doc, number, resources).independent;
        self.spread(key.clone(), ALL & !independent, at);
        if independent != 0
            && let Some(spread) = self.spread.get_mut(&key)
        {
            let dictionary = res_key(resources);
            if !spread.covered.contains(&dictionary) && self.kept.take() {
                spread.covered.insert(dictionary);
            }
        }
    }

    /// Object `key` is used in a stream where the families `open` are without an independent
    /// `/Default*`.
    pub(crate) fn spread(&mut self, key: (Category, Key), open: u8, at: (Target, usize)) {
        let spread = self.spread.entry(key).or_default();
        let fresh = open & !spread.mask;
        for family in Family::ALL {
            if fresh & family.bit() != 0 {
                *spread.first.get_mut(family) = Some(at);
            }
        }
        spread.mask |= open;
    }
}

/// Merge place `other` into `hit`: the first place is the former one, if there was one.
pub(crate) fn merge(hit: &mut Hit, other: Hit) {
    if hit.first.is_none() && (other.first.is_some() || hit.count == 0) {
        hit.first = other.first;
        hit.page = other.page;
    }
    hit.count = hit.count.saturating_add(other.count);
}

/// One place.
pub(crate) fn one(span: Option<Span>) -> Hit {
    Hit {
        first: span,
        count: 1,
        page: None,
    }
}

/// A dereferenced value.
fn resolved(doc: &Document, value: Value) -> Option<Value> {
    match value.object() {
        Some(Object::Ref(id)) => chain::value(doc, *id),
        _ => Some(value),
    }
}

/// The family name of a space array (the first element).
fn family_name(doc: &Document, value: &Value) -> Option<Vec<u8>> {
    resolved(doc, value.item(0)?)?
        .object()
        .and_then(Object::as_name)
        .map(<[u8]>::to_vec)
}

fn read_defaults(doc: &Document, number: u8, resources: &Resources<'_>) -> Defaults {
    let mut out = Defaults::default();
    for family in Family::ALL {
        let name = family.default_name();
        let Ok(read) = resources.lookup(Category::ColorSpace, name) else {
            continue;
        };
        let Some(value) = read.value.and_then(|value| resolved(doc, value)) else {
            continue;
        };
        let key = Key::of(&value);
        if independent(doc, number, &value, family) {
            out.independent |= family.bit();
        }
        *out.entries.get_mut(family) = Some((key, value));
    }
    out
}

/// An independent `/Default*` of family `family` (T61): ICCBased with the same number of
/// components, CalGray instead of DeviceGray, CalRGB instead of DeviceRGB; parts 2/3 — DeviceN with
/// 4 colourants instead of DeviceCMYK (NOTE 2 to 6.2.4.3). A broken value is not independent.
fn independent(doc: &Document, number: u8, value: &Value, family: Family) -> bool {
    let Some(name) = family_name(doc, value) else {
        return false;
    };
    let second = || value.item(1).and_then(|item| resolved(doc, item));
    match (name.as_slice(), family) {
        (b"ICCBased", _) => second().is_some_and(|profile| {
            profile.stream().is_some()
                && profile
                    .key(b"N")
                    .and_then(|n| resolved(doc, n))
                    .and_then(|n| n.object().and_then(Object::as_int))
                    == i64::try_from(family.components()).ok()
        }),
        (b"CalGray", Family::Gray) | (b"CalRGB", Family::Rgb) => {
            second().is_some_and(|dict| dict.dict().is_some())
        }
        (b"DeviceN", Family::Cmyk) if number != 1 => second().is_some_and(
            |names| matches!(names.object(), Some(Object::Array(items)) if items.len() == 4),
        ),
        _ => false,
    }
}

/// A node of the place of a Device space of the tree (like the `/Default*` substitution in
/// `ifpdf-content`): the space itself, the Indexed and pattern base, the Separation and DeviceN
/// alternate.
fn slot(space: &ColorSpace) -> Option<&ColorSpace> {
    match space {
        ColorSpace::Indexed { base, .. }
        | ColorSpace::Pattern {
            base: Some(base), ..
        } => slot(base),
        ColorSpace::Pattern { base: None } => None,
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => {
            Some(alternate)
        }
        other => Some(other),
    }
}

/// The family of a Device node.
fn device_of(space: &ColorSpace) -> Option<Family> {
    match space {
        ColorSpace::DeviceGray => Some(Family::Gray),
        ColorSpace::DeviceRGB => Some(Family::Rgb),
        ColorSpace::DeviceCMYK => Some(Family::Cmyk),
        _ => None,
    }
}

/// What tells a space by its place in the file: the family name, the element of its array and the
/// source of that — ICC — the profile, Cal*/Lab — the dictionary, Separation and DeviceN — the
/// `tintTransform`.
fn source(space: &ColorSpace) -> Option<(&'static [u8], usize, &Src)> {
    Some(match space {
        ColorSpace::IccBased { profile, .. } => (b"ICCBased", 1, profile),
        ColorSpace::CalGray(src) => (b"CalGray", 1, src),
        ColorSpace::CalRGB(src) => (b"CalRGB", 1, src),
        ColorSpace::CalCMYK(src) => (b"CalCMYK", 1, src),
        ColorSpace::Lab(src) => (b"Lab", 1, src),
        ColorSpace::Separation { tint, .. } => (b"Separation", 3, tint),
        ColorSpace::DeviceN { tint, .. } => (b"DeviceN", 3, tint),
        _ => return None,
    })
}

/// Whether the node equals the `/Default*` entry `entry` (`Src::same` of its [`source`]); the family
/// — the same.
pub(crate) fn same_as(doc: &Document, space: &ColorSpace, entry: &Value) -> bool {
    let Some((name, index, src)) = source(space) else {
        return false;
    };
    if family_name(doc, entry).as_deref() != Some(name) {
        return false;
    }
    let (Some(element), Some(src)) = (entry.item(index), src.value()) else {
        return false;
    };
    match element.object() {
        Some(element @ Object::Ref(_)) => src.id().is_some() && src.id() == chain::id(doc, element),
        Some(object) => {
            src.id().is_none() && src.holder() == element.holder() && src.object() == Some(object)
        }
        None => false,
    }
}

/// What is held for the document or for one census: how much, the most of it, and whether something
/// was left out for that.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Kept {
    pub count: usize,
    pub most: usize,
    pub over: bool,
}

impl Kept {
    pub fn up_to(most: usize) -> Self {
        Self {
            most,
            ..Self::default()
        }
    }

    /// Room for one more; without it nothing is to be held, and the page is not judged to the end.
    pub fn take(&mut self) -> bool {
        if self.count >= self.most {
            self.over = true;
            return false;
        }
        self.count += 1;
        true
    }
}

/// A space by its place in the file: the family name and the key of its [`source`].
pub(crate) type SpaceKey = (&'static [u8], Key);

/// One place of painting in a colour selected in another stream: equal ones are one record.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct Painted {
    pub target: Target,
    pub resources: ResKey,
    pub chosen: Target,
    pub family: Family,
    pub space: SpaceKey,
}

/// A colour selected in another stream (`set_by`): restored after the page lexis if the lexis of
/// that stream has a Device operator of the family and the node equals the `/Default*` entry of the
/// painting stream or of the selecting stream. The space itself is kept: a direct one is compared
/// by its content, which no key tells.
#[derive(Clone, Debug)]
pub(crate) struct Pending {
    pub painted: Arc<Painted>,
    pub space: ColorSpace,
    pub hit: Hit,
}

/// The records of one census of a page, in the order of the first paint of each.
#[derive(Debug, Default)]
pub(crate) struct Pendings {
    pub list: Vec<Pending>,
    places: BTreeMap<Arc<Painted>, usize>,
    pub kept: Kept,
}

impl Pendings {
    /// At most `most` different records.
    pub fn up_to(most: usize) -> Self {
        Self {
            kept: Kept::up_to(most),
            ..Self::default()
        }
    }

    fn add(&mut self, painted: Painted, space: &ColorSpace, hit: Hit) {
        if let Some(known) = self.places.get(&painted) {
            if let Some(pending) = self.list.get_mut(*known) {
                merge(&mut pending.hit, hit);
            }
            return;
        }
        if !self.kept.take() {
            return;
        }
        crate::tally::add("pending", 1);
        let painted = Arc::new(painted);
        self.places.insert(painted.clone(), self.list.len());
        self.list.push(Pending {
            painted,
            space: space.clone(),
            hit,
        });
    }
}

/// The content whose transparency is looked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Watch {
    /// What is shown: all of it, until the page has transparency.
    Shown,
    /// The second census outside annotations: nothing, hidden content is not rendered (T83).
    Nothing,
    /// The second census in the appearance of an annotation, by its stream (T87): until this stream has
    /// transparency, whether or not the page has.
    Appearance(Option<ObjId>),
}

/// The sink of the colour facts of one page — a part of `Collect`.
pub(crate) struct Painter<'s> {
    pub doc: &'s Document,
    pub number: u8,
    pub page: usize,
    pub page_resources: &'s Resources<'s>,
    pub colors: &'s mut Colors,
    pub pending: Pendings,
    /// Device colour painted after a setter in the painting stream, by stream, resource dictionary
    /// and family (T60 (b), T85): judged after the page lexis.
    pub unselected: BTreeMap<(Target, ResKey, Family), Hit>,
    /// The depth of soft mask groups: inside them page transparency is not looked for (the mask
    /// counts at the painting it is applied to).
    pub mask_depth: usize,
    pub watch: Watch,
}

impl Painter<'_> {
    /// The annotation with the appearance stream `stream` begins. In the second census a stream known
    /// to be transparent marks the page at once.
    pub(crate) fn annotation(&mut self, stream: Option<ObjId>) {
        if self.watch == Watch::Shown {
            return;
        }
        self.watch = Watch::Appearance(stream);
        if stream.is_some_and(|stream| self.colors.appearances.contains(&stream)) {
            self.colors.transparent.insert(self.page);
        }
    }

    /// The annotation is over.
    pub(crate) fn annotation_over(&mut self) {
        if self.watch != Watch::Shown {
            self.watch = Watch::Nothing;
        }
    }

    /// Whether transparency here would tell something new.
    fn watching(&self) -> bool {
        self.mask_depth == 0
            && match self.watch {
                Watch::Nothing => false,
                Watch::Appearance(Some(stream)) => !self.colors.appearances.contains(&stream),
                Watch::Shown | Watch::Appearance(None) => {
                    !self.colors.transparent.contains(&self.page)
                }
            }
    }

    /// Transparency is found where [`Painter::watching`] holds.
    fn found(&mut self) {
        self.colors.transparent.insert(self.page);
        if let Watch::Appearance(Some(stream)) = self.watch {
            self.colors.appearances.insert(stream);
        }
    }

    /// Painting (T60 (b), T66, 6.2.4.2-2). Hidden content is not painted — skipped.
    pub(crate) fn paint(&mut self, paint: &Paint<'_>, used: &mut BTreeMap<(Category, Key), Used>) {
        if !paint.visible {
            return;
        }
        let Some(span) = paint.spans.first().copied() else {
            return;
        };
        let target = target_of(span.from.stream, self.page);
        let state = paint.state;
        if self.watching() && transparent(self.doc, state, &paint.kind) {
            self.found();
        }
        let (fill, stroke, own) = match &paint.kind {
            PaintKind::Path { fill, stroke, .. } => (fill.is_some(), *stroke, None),
            PaintKind::Text { .. } => {
                let render = state.text.render;
                (
                    matches!(render, 0 | 2 | 4 | 6),
                    matches!(render, 1 | 2 | 5 | 6),
                    None,
                )
            }
            PaintKind::Image(image) if image.masks.stencil => (true, false, None),
            PaintKind::Image(image) => (false, false, image.space.as_deref()),
            PaintKind::Shading { space, .. } => (false, false, Some(space.as_ref())),
        };
        let overprint = state.overprint;
        if overprint.mode == 1 && (overprint.fill || overprint.stroke) {
            let icc = |space: &ColorSpace| matches!(space, ColorSpace::IccBased { n: 4, .. });
            if (fill && icc(&state.fill.space))
                || (stroke && icc(&state.stroke.space))
                || own.is_some_and(icc)
            {
                self.colors.opm.entry(target).or_default().add(span);
            }
        }
        // The space of an image and of a shading is a use of the object (lexis, T60 (a)).
        if fill {
            self.color(&state.fill, target, span, paint.resources, used);
        }
        if stroke {
            self.color(&state.stroke, target, span, paint.resources, used);
        }
    }

    /// The declared space of colour place `color`.
    fn color(
        &mut self,
        color: &Color<'_>,
        target: Target,
        span: Span,
        resources: &Resources<'_>,
        used: &mut BTreeMap<(Category, Key), Used>,
    ) {
        let (doc, number, page) = (self.doc, self.number, self.page);
        let Some(set_by) = color.set_by else {
            // The initial colour is DeviceGray (ISO 32000-1, Table 52).
            self.colors.device_color(
                doc,
                number,
                used,
                page,
                target,
                resources,
                Family::Gray,
                one(Some(span)),
            );
            return;
        };
        let chosen = target_of(set_by.from.stream, page);
        if chosen == target {
            // A selection in the painting stream is judged by the lexis. `SC`, `sc`, `SCN`, `scn`
            // select no space (T85): a Device space they set came from the initial DeviceGray or
            // another stream unless the lexis of this stream has a Device operator of the family;
            // that is decided after the lexis, so no place is counted twice.
            if let Some(family) = device_of(&color.space) {
                let key = (target, self.colors.parsed(doc, number, resources), family);
                merge(self.unselected.entry(key).or_default(), one(Some(span)));
            }
            return;
        }
        let Some(node) = slot(&color.space) else {
            return;
        };
        if let Some(family) = device_of(node) {
            self.colors.device_color(
                doc,
                number,
                used,
                page,
                target,
                resources,
                family,
                one(Some(span)),
            );
            return;
        }
        let Some(family) = Family::of_components(node.components()) else {
            return;
        };
        // A space without a place in the file equals no `/Default*` entry ([`same_as`]).
        let Some((name, _, Some(value))) =
            source(node).map(|(name, at, src)| (name, at, src.value()))
        else {
            return;
        };
        let painted = Painted {
            target,
            resources: self.colors.parsed(doc, number, resources),
            chosen,
            family,
            space: (name, Key::of(value)),
        };
        self.pending.add(painted, node, one(Some(span)));
    }

    /// The `/CS` of a transparency group (T60 (v)): a Device name — a Device colour of the group's
    /// stream, otherwise the space is used; the resources — of the group's stream (T61).
    pub(crate) fn group(
        &mut self,
        group: &Value,
        target: Target,
        resources: &Resources<'_>,
        used: &mut BTreeMap<(Category, Key), Used>,
    ) {
        let transparency = group
            .key(b"S")
            .and_then(|s| resolved(self.doc, s))
            .is_some_and(|s| s.object().and_then(Object::as_name) == Some(b"Transparency"));
        if !transparency {
            return;
        }
        let Some(space) = group.key(b"CS") else {
            return;
        };
        let (doc, number, page) = (self.doc, self.number, self.page);
        let (key, value) = match space.object() {
            Some(Object::Name(name)) => {
                if let Some(family) = device_family(name.as_bytes(), false) {
                    self.colors.device_color(
                        doc,
                        number,
                        used,
                        page,
                        target,
                        resources,
                        family,
                        one(None),
                    );
                }
                return;
            }
            Some(Object::Ref(id)) => match chain::value(doc, *id) {
                // The number at the end of a chain: one object, one key.
                Some(value) => (Key::Object(value.id().unwrap_or(*id)), value),
                None => return,
            },
            Some(Object::Array(_)) => (Key::of(&space), space),
            _ => return,
        };
        let key = (Category::ColorSpace, key);
        used.entry(key.clone()).or_insert(Used { value, page });
        self.colors
            .use_object(doc, number, resources, key, (target, page));
    }

    /// A form group: page transparency (T66, A.3) and the `/CS` of the group.
    pub(crate) fn form(
        &mut self,
        form: &Value,
        group: Option<&Group>,
        used: &mut BTreeMap<(Category, Key), Used>,
    ) {
        let Some(group) = group else {
            return;
        };
        if group.transparency && self.watching() {
            self.found();
        }
        self.form_group(form, &group.value, used);
    }

    /// The `/CS` of a form group or the `/G` of a soft mask in the form's resources (without its
    /// own — the page's).
    pub(crate) fn form_group(
        &mut self,
        form: &Value,
        group: &Value,
        used: &mut BTreeMap<(Category, Key), Used>,
    ) {
        let Some(id) = form.id() else {
            return;
        };
        let own = Resources::of(self.doc, form)
            .ok()
            .and_then(|read| read.value);
        let page_resources = self.page_resources;
        let resources = own.as_ref().unwrap_or(page_resources);
        self.group(group, Target::Object(id), resources, used);
    }
}

/// The transparency of a painted element (T66): a soft mask, `ca` or `CA` < 1, a `/BM` other than
/// `Normal` (of an array — the mode a reader takes, ISO 32000-1, 11.6.3), an image with an `/SMask` stream or `/SMaskInData` > 0.
fn transparent(doc: &Document, state: &GState<'_>, kind: &PaintKind<'_>) -> bool {
    let normal = match &*state.blend {
        Object::Name(name) => name.as_bytes() == b"Normal",
        Object::Array(items) => {
            blend_taken(items, |item| chain::read(doc, item)) == b"Normal".as_slice()
        }
        _ => true,
    };
    state.soft_mask.is_some()
        || state.alpha.fill < 1.0
        || state.alpha.stroke < 1.0
        || !normal
        || matches!(kind, PaintKind::Image(image) if soft_image(doc, image))
}

/// An image with an `/SMask` stream or `/SMaskInData` > 0 (A.4).
fn soft_image(doc: &Document, image: &Image) -> bool {
    if !image.masks.soft {
        return false;
    }
    let Some(dict) = image.dict.value() else {
        return false;
    };
    let smask = dict
        .key(b"SMask")
        .and_then(|value| resolved(doc, value))
        .is_some_and(|value| value.stream().is_some());
    let in_data = dict
        .key(b"SMaskInData")
        .and_then(|value| resolved(doc, value))
        .and_then(|value| value.object().and_then(Object::as_int))
        .is_some_and(|flag| flag > 0);
    smask || in_data
}
