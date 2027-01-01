//! Which inks a painting marks by where it stands: one tracker of the groups and the blend modes
//! around, and one rule for `painted`, `layer_inks`, `screening` and `ink_values.set`.
//!
//!
//! What the rule names too many is on purpose: it looks at neither the values nor the backdrop.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ifpdf_content::{
    Color, ColorSpace, GState, Group, PROCESS_NAMES, Paint, PaintKind, PatternRef, Scope, Src,
    process,
};
use ifpdf_model::{Document, ObjId, Object, Value};

use crate::data::InkKind;
use crate::sink::{Intent, inks, named, sides};
use crate::values::{HELD, name_units, names_held, units};

/// The four process inks, as bits in [`PROCESS_NAMES`] order.
pub(crate) const FOUR: u8 = 0b1111;

/// Black in [`PROCESS_NAMES`].
pub(crate) const BLACK: usize = 3;

/// The blend modes that keep white: over them a component that is not given leaves the backdrop as
/// it is (ISO 32000-2, 11.7.3, 11.7.4.2).
const KEEP_WHITE: [&[u8]; 11] = [
    b"Normal",
    b"Compatible",
    b"Multiply",
    b"Screen",
    b"Overlay",
    b"Darken",
    b"Lighten",
    b"ColorDodge",
    b"ColorBurn",
    b"HardLight",
    b"SoftLight",
];

/// The mode is not one that keeps white: a painting under it can put ink on every process plate.
/// An array counts by all its names; what is no name, or no mode known, is none that keeps white.
pub(crate) fn breaks_white(mode: &Object) -> bool {
    let keeps =
        |mode: &Object| matches!(mode, Object::Name(name) if KEEP_WHITE.contains(&name.as_bytes()));
    match mode {
        Object::Array(modes) => modes.is_empty() || !modes.iter().all(keeps),
        mode => !keeps(mode),
    }
}

/// Where a painting stands among the converting groups around it: the outermost one decides which
/// process inks it can mark (§11.7.2). A group converts whose space is not DeviceCMYK, not CalCMYK
/// and not an ICCBased one of 4 components with the profile of [`Compare`].
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Place {
    Outside,
    /// The outermost one is DeviceGray.
    Gray,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Around {
    pub place: Place,
    /// The process inks that every painting here marks by the modes of the groups around, as bits:
    /// the four by one that breaks white of the outermost converting group or around it, those of
    /// [`Around::broken`] by one inside it.
    pub mode: u8,
    /// The current blending space, that of the innermost group with a space of its own, is CMYK: a
    /// space that names a process ink keeps its spots there (§11.7.3).
    pub cmyk: bool,
}

const TOP: Around = Around {
    place: Place::Outside,
    mode: 0,
    cmyk: true,
};

impl Around {
    /// The process inks a painting marks by its mode, beside those of its spaces: by its own mode
    /// or that of a group around. A tiling pattern is painted as one object, so the mode counts for
    /// it too (§11.6.7).
    pub fn mode(self, state: &GState<'_>) -> u8 {
        self.mode | self.broken(&state.blend)
    }

    /// The process inks that the mode `blend` can put ink on here: one that breaks white changes
    /// the components a painting does not give (§11.7.3), and the outermost converting group makes
    /// them its own.
    fn broken(self, blend: &Object) -> u8 {
        match self.place {
            _ if !breaks_white(blend) => 0,
            Place::Gray => 1 << BLACK,
            Place::Outside | Place::Other => FOUR,
        }
    }

    /// The bits of a word for the modes, those of the groups around and then that of `state`: marks
    /// Black, marks the four. Apart, since the same mode marks less in a DeviceGray group than in
    /// another: with one bit "in DeviceGray under it, then elsewhere without it" would hide
    /// "elsewhere under it".
    pub fn modes(self, state: &GState<'_>) -> u128 {
        let bits = |inks: u8| match inks {
            0 => 0,
            FOUR => 0b11,
            _ => 0b01,
        };
        bits(self.mode) | bits(self.broken(&state.blend)) << 2
    }

    /// What a painting marks through a space of the kind `leaf`; `unmarked`: the process
    /// components that overprint mode 1 leaves out ([`unmarked`]).
    pub fn marks(self, leaf: Leaf, unmarked: u8) -> Marks {
        let names = match leaf {
            Leaf::Named => Names::All,
            Leaf::Mixed if self.place == Place::Outside => Names::All,
            Leaf::Mixed if self.cmyk => Names::Spots,
            _ => Names::None,
        };
        let process = match (leaf, self.place) {
            (Leaf::Nothing | Leaf::Named, _) | (Leaf::Mixed, Place::Outside) => 0,
            (Leaf::Gray, Place::Outside) | (_, Place::Gray) => 1 << BLACK,
            (_, Place::Outside) => FOUR & !unmarked,
            (_, Place::Other) => FOUR,
        };
        Marks { process, names }
    }
}

/// What inks a space paints, by its leaf past the Indexed and Pattern bases.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Leaf {
    /// Separation or DeviceN of spots alone, or of `All`: the names of the space.
    Named,
    /// Separation or DeviceN that names a process ink.
    Mixed,
    /// DeviceGray: `Black`.
    Gray,
    /// A tiling pattern without a base: none.
    Nothing,
    /// Any other space, and a Separation whose name is cut to `None`, which has no plate and is
    /// drawn through its alternate: the four process inks.
    Process,
}

/// `space` past the bases of Indexed and Pattern.
pub(crate) fn past(mut space: &ColorSpace) -> &ColorSpace {
    while let ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } = space {
        space = base;
    }
    space
}

/// The leaf kind of `space`; it goes through the names of a DeviceN.
pub(crate) fn leaf(space: &ColorSpace) -> Leaf {
    let space = past(space);
    let named = |mixed: bool| if mixed { Leaf::Mixed } else { Leaf::Named };
    match space {
        ColorSpace::Separation { .. } if space.is_all() => Leaf::Named,
        ColorSpace::Separation { name, .. } => {
            if space.cut_name(0) && ifpdf_content::no_ink(name.as_bytes()) {
                return Leaf::Process;
            }
            named(space.process_plane(0).is_some() || process(name.as_bytes()))
        }
        ColorSpace::DeviceN { names, .. } => {
            let mut names = names.iter().enumerate();
            named(names.any(|(index, name)| {
                space.process_plane(index).is_some() || process(name.as_bytes())
            }))
        }
        ColorSpace::DeviceGray => Leaf::Gray,
        ColorSpace::Pattern { base: None } => Leaf::Nothing,
        _ => Leaf::Process,
    }
}

/// The process inks a space without names gives by its own components.
pub(crate) fn own(leaf: Leaf) -> u8 {
    TOP.marks(leaf, 0).process
}

/// Which names of a space a painting marks.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Names {
    None,
    Spots,
    All,
}

/// What a painting marks through one space: process inks as bits in [`PROCESS_NAMES`] order, and
/// names of the space.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Marks {
    pub process: u8,
    pub names: Names,
}

/// The process components of a colour of 4 CMYK components that are not above 0 (ISO 32000-2
/// §8.6.7), as bits; a missing one is not among them.
pub(crate) fn zeros(components: &[f64]) -> u8 {
    let mut out = 0;
    for plane in 0..PROCESS_NAMES.len() {
        let above = components
            .get(plane)
            .is_none_or(|value| value.partial_cmp(&0.0) == Some(std::cmp::Ordering::Greater));
        if !above {
            out |= 1 << plane;
        }
    }
    out
}

/// The process components a colour leaves unmarked, as bits in [`PROCESS_NAMES`] order: under
/// overprint on (`overprint`, the flag of the paint's side) and `/OPM 1` (`mode`), outside every
/// converting group (`outside`), the components of a DeviceCMYK or CalCMYK colour, or of an
/// ICCBased one with 4 components whose profile is the one compared with (`equal`, D1 (g)), that
/// are not `> 0` (ISO 32000-2 §8.6.7). A pattern colour, an Indexed space and any other space leave
/// none; a missing component is marked.
pub(crate) fn unmarked(
    color: &Color<'_>,
    overprint: bool,
    mode: u8,
    outside: bool,
    equal: bool,
) -> u8 {
    if color.pattern.is_some() || !overprint || mode != 1 || !outside {
        return 0;
    }
    match &*color.space {
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => zeros(&color.components),
        ColorSpace::IccBased { .. } if equal && color.space.components() == 4 => {
            zeros(&color.components)
        }
        _ => 0,
    }
}

/// A CMYK blending space: DeviceCMYK, CalCMYK, ICCBased with 4 components.
fn cmyk(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => true,
        ColorSpace::IccBased { .. } => space.components() == 4,
        _ => false,
    }
}

/// The profile object of an ICCBased space with 4 components; `None` for another space.
pub(crate) fn icc4(space: &ColorSpace) -> Option<Option<ObjId>> {
    match space {
        ColorSpace::IccBased { profile, .. } if space.components() == 4 => Some(match profile {
            Src::Value(value) => value.id(),
            Src::Inline(_) => None,
        }),
        _ => None,
    }
}

/// The profile whose ICCBased groups do not convert.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Compare {
    /// That of the output intent at place 0: `painted` and the lists beside it.
    Intent,
    /// That the caller draws the plates in: `ink_values`.
    Output,
}

/// The groups and the modes around the paintings of a page.
#[derive(Debug)]
pub(crate) struct Tracker {
    compare: Compare,
    around: Around,
    /// [`Tracker::around`] outside each open region.
    outer: Vec<Around>,
    /// The next region is the appearance stream of an annotation.
    appearance: bool,
}

impl Tracker {
    pub fn new(compare: Compare) -> Tracker {
        Tracker {
            compare,
            around: TOP,
            outer: Vec::new(),
            appearance: false,
        }
    }

    pub fn around(&self) -> Around {
        self.around
    }

    /// A region starts.
    pub fn enter(&mut self, doc: &Document, intent: Option<&mut Intent>, scope: &Scope<'_>) {
        self.outer.push(self.around);
        self.around = self.inside(doc, intent, scope);
        self.appearance = matches!(scope, Scope::Annotation { .. });
    }

    pub fn leave(&mut self) {
        self.around = self.outer.pop().unwrap_or(TOP);
        self.appearance = false;
    }

    /// The place of the paintings directly in `scope`, the region's own group counted: the group of
    /// a page, whatever its `/S` and `/I`, and a form's isolated transparency group. One that is not
    /// isolated takes the space around it (§11.6.6). Without `intent` no profile is compared.
    pub fn inside(&self, doc: &Document, intent: Option<&mut Intent>, scope: &Scope<'_>) -> Around {
        let mut around = self.around;
        let outside = around.place == Place::Outside;
        let group = match scope {
            Scope::Page { group } => *group,
            Scope::Form { group, caller, .. } => {
                let group = group.filter(|group| group.transparency);
                // The group is composed with the caller's mode. An appearance stream takes the
                // annotation's `/BM` whether or not it is a group.
                if group.is_some() || self.appearance {
                    around.mode |= around.broken(&caller.blend);
                }
                group.filter(|group| group.isolated)
            }
            _ => None,
        };
        let Some(group) = group else {
            return around;
        };
        let Some(space) = group.space.as_deref().or(group.color_space.as_deref()) else {
            if outside && given(doc, intent, group) {
                around.place = Place::Other;
            }
            return around;
        };
        around.cmyk = cmyk(space);
        if outside {
            around.place = match space {
                ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => Place::Outside,
                ColorSpace::DeviceGray => Place::Gray,
                space if self.same(doc, intent, space) => Place::Outside,
                _ => Place::Other,
            };
        }
        around
    }

    /// An ICCBased space of 4 components with the profile compared with.
    fn same(&self, doc: &Document, intent: Option<&mut Intent>, space: &ColorSpace) -> bool {
        let Some(intent) = intent else {
            return false;
        };
        match self.compare {
            Compare::Intent => {
                matches!(icc4(space), Some(Some(profile)) if intent.equal(doc, profile))
            }
            Compare::Output => output(doc, intent, space).is_some(),
        }
    }
}

/// A `/CS` or `/ColorSpace` of the group is there: one that gives no space converts, since "not
/// known" is safe there. `null`, or a reference to a missing object, is none (§7.3.9, §7.3.10).
fn given(doc: &Document, intent: Option<&mut Intent>, group: &Group) -> bool {
    let mut intent = intent;
    [&b"CS"[..], b"ColorSpace"].iter().any(|key| {
        group.value.key(key).is_some_and(|found| {
            let found = match intent.as_deref_mut() {
                Some(intent) => crate::values::resolve(doc, intent, found),
                None => Some(found),
            };
            found.is_some_and(|value| !matches!(value.object(), Some(Object::Null)))
        })
    })
}

/// The profile of an ICCBased space of four components in the caller's output profile.
pub(crate) fn output(doc: &Document, intent: &mut Intent, space: &ColorSpace) -> Option<Value> {
    let ColorSpace::IccBased {
        n: 4,
        p: None,
        profile: Src::Value(profile),
        ..
    } = space
    else {
        return None;
    };
    let id = profile.id()?;
    intent.output_equal(doc, id).then(|| profile.clone())
}

/// The spaces a counted painting paints, with what each marks: once for the three lists.
pub(crate) struct Painted<'p> {
    /// Those of the fill and of the stroke, or that of an image or a shading, the first.
    pub spaces: [Option<PaintedSpace<'p>>; 2],
    /// A colour is a tiling pattern, whose cells' paintings give its inks.
    pub tiling: bool,
    /// The process inks the painting marks by its mode ([`Around::mode`]), as bits.
    pub mode: u8,
}

impl<'p> Painted<'p> {
    /// The spaces without those whose inks the cells of a pattern give.
    pub fn own(&self) -> impl Iterator<Item = &PaintedSpace<'p>> {
        self.spaces.iter().flatten().filter(|painted| !painted.cell)
    }
}

/// A space a painting paints.
#[derive(Clone, Copy)]
pub(crate) struct PaintedSpace<'p> {
    pub space: &'p ColorSpace,
    /// The `Arc` by whose address the lists of the run know the space ([`Held`]); `None`: it is
    /// kept by nobody, and its names are told at each painting.
    pub hold: Option<&'p Arc<ColorSpace>>,
    pub marks: Marks,
    /// The shading pattern the colour is: its halftone is not the one of the paint.
    pub pattern: Option<&'p PatternRef<'p>>,
    /// The named base of an uncoloured pattern: only `painted` takes it, the cells give the others.
    pub cell: bool,
}

/// The inks of the names `which` of `space`, into `out`.
pub(crate) fn names(space: &ColorSpace, which: Names, out: &mut BTreeSet<(InkKind, Vec<u8>)>) {
    match which {
        Names::None => {}
        Names::All => inks(space, out),
        Names::Spots => {
            let mut all = BTreeSet::new();
            inks(space, &mut all);
            out.extend(
                all.into_iter()
                    .filter(|(kind, _)| *kind != InkKind::Process),
            );
        }
    }
}

/// The names of the process inks `bits`.
pub(crate) fn process_names(bits: u8) -> impl Iterator<Item = &'static [u8]> {
    (PROCESS_NAMES.iter().enumerate())
        .filter(move |(plane, _)| bits & (1 << plane) != 0)
        .map(|(_, name)| *name)
}

/// The spaces with ink names that the lists of a run know by address, each kept once to the end of
/// the run: an address nobody holds can become that of another space. They hold at most [`HELD`]
/// names together, since a short operator can have a wide space parsed anew.
///
/// Past that no more is kept, and a further space is gone through at each painting. That memory is
/// bounded, but the time is not, so these names are counted too, and past [`HELD`] of them the lists
/// tell nothing more of such a space ([`Held::ended`]). One short name alone costs nothing to tell.
/// A space written in an inline image's own dictionary is not counted: each `BI` parses it anew, so
/// the run has gone through as many names already.
#[derive(Default)]
pub(crate) struct Held {
    spaces: BTreeMap<usize, HeldSpace>,
    /// The names of `spaces`, by [`names_held`].
    names: usize,
    /// A space found no room: nothing more is kept.
    full: bool,
    /// The names gone through of the spaces that are not kept.
    walked: usize,
    /// They passed the bound: the lists of the run lack inks.
    pub ended: bool,
    /// The steps of [`Held::same`], at most [`HELD`].
    compared: usize,
}

struct HeldSpace {
    _space: Arc<ColorSpace>,
    leaf: Leaf,
    /// Taken as an installed space, and as one of an inline image.
    installed: [bool; 2],
}

impl Held {
    /// The leaf kind of `space`, a space with ink names, and `hold` where it is kept; `None`: it is
    /// not, and there is no room to go through its names. Without `hold` it is that of an inline
    /// image's own dictionary.
    pub fn know<'p>(
        &mut self,
        space: &ColorSpace,
        hold: Option<&'p Arc<ColorSpace>>,
    ) -> Option<(Leaf, Option<&'p Arc<ColorSpace>>)> {
        let Some(hold) = hold else {
            return Some((leaf(space), None));
        };
        let address = Arc::as_ptr(hold) as usize;
        if let Some(known) = self.spaces.get(&address) {
            return Some((known.leaf, Some(hold)));
        }
        if !self.full {
            let names = self.names.saturating_add(names_held(hold));
            if names <= HELD {
                self.names = names;
                let leaf = leaf(space);
                let known = HeldSpace {
                    _space: hold.clone(),
                    leaf,
                    installed: [false; 2],
                };
                self.spaces.insert(address, known);
                return Some((leaf, Some(hold)));
            }
            self.full = true;
        }
        self.walk(space).then(|| (leaf(space), None))
    }

    /// Whether there is room to go through the names of a space that is not kept.
    fn walk(&mut self, space: &ColorSpace) -> bool {
        let space = past(space);
        if matches!(space, ColorSpace::Separation { name, .. } if units(name.as_bytes()) == 1) {
            return true;
        }
        if !self.ended {
            let names = match space {
                ColorSpace::DeviceN { names, .. } => name_units(names),
                ColorSpace::Separation { name, .. } => units(name.as_bytes()),
                _ => 0,
            };
            self.walked = self.walked.saturating_add(names);
            self.ended = self.walked > HELD;
        }
        !self.ended
    }

    /// Whether two spaces are the same by content; `None`: the comparisons of the run are past
    /// [`HELD`] steps ([`ColorSpace::same_within`]).
    pub fn same(&mut self, space: &ColorSpace, other: &ColorSpace) -> Option<bool> {
        let mut left = HELD.saturating_sub(self.compared);
        let same = space.same_within(other, &mut left);
        self.compared = HELD.saturating_sub(left);
        same
    }

    /// The first call for a kept space, for those of inline images (`inline`) and for others apart.
    pub fn install(&mut self, hold: &Arc<ColorSpace>, inline: bool) -> bool {
        (self.spaces.get_mut(&(Arc::as_ptr(hold) as usize)))
            .and_then(|known| known.installed.get_mut(usize::from(inline)))
            .is_none_or(|installed| !std::mem::replace(installed, true))
    }
}

/// What [`painted`] asks of the call.
pub(crate) trait Ask {
    /// The leaf kind of a space, and `hold` where its address is known for the run.
    fn know<'p>(
        &mut self,
        space: &ColorSpace,
        hold: Option<&'p Arc<ColorSpace>>,
    ) -> (Leaf, Option<&'p Arc<ColorSpace>>);
    /// An ICCBased space of 4 components has the profile compared with.
    fn equal(&mut self, space: &ColorSpace) -> bool;
}

/// The spaces of `paint`: a path by its fill and stroke, a show by its `Tr` (a Type 3 font's glyphs
/// paint for themselves), an image by its space or an image mask by the fill colour, a shading by
/// its space; a shading pattern by its space, a tiling pattern by its cells. `None`: the painting
/// counts nowhere. An image, a shading and a shading pattern leave no component unmarked (ISO
/// 32000-2 §8.6.7: overprint mode does not apply to images and shadings).
pub(crate) fn painted<'p>(
    paint: &'p Paint<'_>,
    around: Around,
    ask: &mut impl Ask,
) -> Option<Painted<'p>> {
    let state = paint.state;
    let (fill, stroke) = sides(paint);
    let image = matches!(paint.kind, PaintKind::Image(_));
    let shading = matches!(paint.kind, PaintKind::Shading { .. });
    if !(fill || stroke || image || shading) {
        return None;
    }
    let mut out = Painted {
        spaces: [None, None],
        tiling: false,
        mode: around.mode(state),
    };
    let plain = |space: &'p ColorSpace, hold, unmarked, ask: &mut dyn Ask| {
        let (leaf, hold) = ask.know(space, hold);
        PaintedSpace {
            space,
            hold,
            marks: around.marks(leaf, unmarked),
            pattern: None,
            cell: false,
        }
    };
    let [first, second] = &mut out.spaces;
    match &paint.kind {
        PaintKind::Image(image) if !image.masks.stencil => {
            if let Some(space) = &image.space {
                *first = Some(plain(space, image.held_space(), 0, ask));
            }
        }
        PaintKind::Shading { space, .. } => *first = Some(plain(space, Some(space), 0, ask)),
        _ => {
            let overprint = &state.overprint;
            for (slot, color, flag, used) in [
                (first, &state.fill, overprint.fill, fill),
                (second, &state.stroke, overprint.stroke, stroke),
            ] {
                if !used {
                    continue;
                }
                match &color.pattern {
                    Some(pattern) => match &pattern.shading {
                        Some((space, _)) => {
                            *slot = Some(PaintedSpace {
                                pattern: Some(pattern),
                                ..plain(space, Some(space), 0, ask)
                            });
                        }
                        None => {
                            out.tiling = true;
                            if pattern.uncolored && named(&color.space) {
                                *slot = Some(PaintedSpace {
                                    cell: true,
                                    ..plain(&color.space, Some(&color.space), 0, ask)
                                });
                            }
                        }
                    },
                    None => {
                        let outside = around.place == Place::Outside;
                        let equal = flag
                            && overprint.mode == 1
                            && outside
                            && icc4(&color.space).is_some()
                            && ask.equal(&color.space);
                        let left = unmarked(color, flag, overprint.mode, outside, equal);
                        *slot = Some(plain(&color.space, Some(&color.space), left, ask));
                    }
                }
            }
        }
    }
    Some(out)
}

/// The bits of the word of an inherited state that `painted` and the lists beside it need, above
/// those of `values.rs`: a bit for each cause of ink that a region takes from outside. A region
/// runs again under a word that is not within those it ran under.
mod word {
    pub const OUTSIDE: u128 = 1 << 73;
    pub const INSIDE: u128 = 1 << 74;
    pub const NOT_GRAY: u128 = 1 << 75;
    pub const SPOTS: u128 = 1 << 76;
    /// The first of the four bits of the modes ([`super::Around::modes`]).
    pub const MODES: u32 = 77;
    pub const NO_FILL: u128 = 1 << 81;
    pub const NO_STROKE: u128 = 1 << 82;
    pub const NOT_ONE: u128 = 1 << 83;
    /// The first bit of the components of the fill, and of those of the stroke.
    pub const FILL: u32 = 84;
    pub const STROKE: u32 = 88;
}

/// The word of the state `state` that a region at `around` inherits.
pub(crate) fn inherited(around: Around, state: &GState<'_>) -> u128 {
    let mut out = match around.place {
        Place::Outside => word::OUTSIDE,
        Place::Gray => word::INSIDE,
        Place::Other => word::INSIDE | word::NOT_GRAY,
    };
    out |= around.modes(state) << word::MODES;
    if around.place != Place::Outside {
        if around.cmyk {
            out |= word::SPOTS;
        }
        return out;
    }
    // Whatever the overprint of the state: the region can switch it on by itself.
    for (color, shift) in [(&state.fill, word::FILL), (&state.stroke, word::STROKE)] {
        let space = match &color.pattern {
            Some(pattern) if pattern.shading.is_some() || !pattern.uncolored => continue,
            Some(_) => match &*color.space {
                ColorSpace::Pattern { base: Some(base) } => &**base,
                _ => continue,
            },
            None => &*color.space,
        };
        if cmyk(space) {
            out |= u128::from(FOUR & !zeros(&color.components)) << shift;
        }
    }
    let overprint = &state.overprint;
    for (off, bit) in [
        (!overprint.fill, word::NO_FILL),
        (!overprint.stroke, word::NO_STROKE),
        (overprint.mode != 1, word::NOT_ONE),
    ] {
        if off {
            out |= bit;
        }
    }
    out
}
