//! Source colour: its own enumeration of spaces, the fields are the values of the file. There is no
//! colour conversion.
use std::sync::Arc;

use ifpdf_model::{Name, ObjId, Object, Resources, Value};

use crate::events::Span;
use crate::matrix::Matrix;

/// The value of a space: from the file or from the dictionary of an inline image.
#[derive(Clone, Debug)]
pub enum Src {
    Value(Value),
    /// Not a file object: the parameters of an inline image (`BI /CS [/I /RGB 1 <…>]`), or the
    /// ICC profile bytes the engine holds for the space of a JPX image without `/ColorSpace`, a
    /// string (`ifpdf_color::held_profile`).
    Inline(Object),
}

impl Src {
    /// The same value of the file (place and content) or the same inline object: two runs of one
    /// page give equal ones.
    pub fn same(&self, other: &Src) -> bool {
        self.same_within(other, &mut { usize::MAX }) == Some(true)
    }

    /// [`Src::same`] by at most `steps` steps, taken from them ([`ColorSpace::same_within`]).
    fn same_within(&self, other: &Src, steps: &mut usize) -> Option<bool> {
        match (self, other) {
            (Src::Value(a), Src::Value(b)) => {
                if a.holder() != b.holder() || a.id() != b.id() {
                    return Some(false);
                }
                match (a.object(), b.object()) {
                    (Some(a), Some(b)) => equal(a, b, steps),
                    (a, b) => Some(a.is_none() && b.is_none()),
                }
            }
            // No steps: every `BI` parses its own objects anew, and `==` ends at the first
            // difference, lengths first, so it reads no more than that parse did. A resource that
            // an inline image names is a `Value` and takes steps: its parse passes over the tint.
            (Src::Inline(a), Src::Inline(b)) => Some(a == b),
            _ => Some(false),
        }
    }

    pub fn object(&self) -> Option<&Object> {
        match self {
            Src::Value(value) => value.object(),
            Src::Inline(object) => Some(object),
        }
    }

    pub fn value(&self) -> Option<&Value> {
        match self {
            Src::Value(value) => Some(value),
            Src::Inline(_) => None,
        }
    }
}

/// `a == b` of two names of a space: a step for each 64 bytes, none where they share the bytes.
/// `None`: `steps` ran out.
fn same_name(a: &Name, b: &Name, steps: &mut usize) -> Option<bool> {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if std::ptr::eq(a, b) {
        return Some(true);
    }
    take(steps, a.len() / 64)?;
    Some(a == b)
}

/// [`same_name`] of two lists.
fn same_names(a: &[Name], b: &[Name], steps: &mut usize) -> Option<bool> {
    if a.len() != b.len() {
        return Some(false);
    }
    for (a, b) in a.iter().zip(b) {
        if !same_name(a, b, steps)? {
            return Some(false);
        }
    }
    Some(true)
}

/// `a == b` of two parsed objects, one object at once: a step for each object gone through and for
/// each 64 bytes of a string, a name or a number. `None`: `steps` ran out.
fn equal(a: &Object, b: &Object, steps: &mut usize) -> Option<bool> {
    if std::ptr::eq(a, b) {
        return Some(true);
    }
    let bytes = match a {
        Object::Str(bytes) => bytes.len(),
        Object::Name(name) => name.as_bytes().len(),
        Object::Real(real) => real.lexeme().len(),
        _ => 0,
    };
    take(steps, 1 + bytes / 64)?;
    match (a, b) {
        (Object::Array(a), Object::Array(b)) => {
            if a.len() != b.len() {
                return Some(false);
            }
            for (a, b) in a.iter().zip(b) {
                if !equal(a, b, steps)? {
                    return Some(false);
                }
            }
            Some(true)
        }
        (Object::Dict(a), Object::Dict(b)) => {
            if a.len() != b.len() {
                return Some(false);
            }
            for ((key, a), (other, b)) in a.iter().zip(b.iter()) {
                take(steps, key.as_bytes().len() / 64)?;
                if key != other || !equal(a, b, steps)? {
                    return Some(false);
                }
            }
            Some(true)
        }
        _ => Some(a == b),
    }
}

/// `count` steps out of `steps`; `None`: they ran out, and none is left.
fn take(steps: &mut usize, count: usize) -> Option<()> {
    let left = steps.checked_sub(count);
    *steps = left.unwrap_or(0);
    left.map(|_| ())
}

/// A colour space (§8.6).
#[derive(Clone, Debug)]
pub enum ColorSpace {
    DeviceGray,
    DeviceRGB,
    DeviceCMYK,
    CalGray(Src),
    CalRGB(Src),
    /// Drawn as DeviceCMYK (§8.6.5.1, NOTE 1), class 1.
    CalCMYK(Src),
    Lab(Src),
    IccBased {
        n: u8,
        /// The number of components of the profile's data colour space (ICC.1:2022 §7.2.6, header
        /// bytes 16–19: `GRAY` 1, `RGB ` 3, `CMYK` 4), set only where it differs from `n` and the
        /// space is read as gs reads it: the space has `p` components.
        p: Option<u8>,
        alternate: Option<Box<ColorSpace>>,
        /// The `/Alternate` did not parse and was dropped.
        alternate_dropped: bool,
        profile: Src,
    },
    Indexed {
        base: Box<ColorSpace>,
        hival: u8,
        lookup: Src,
    },
    Pattern {
        base: Option<Box<ColorSpace>>,
    },
    Separation {
        name: Name,
        alternate: Box<ColorSpace>,
        tint: Src,
        /// The name was read from a name cut at byte 0 to `All` or `None` (ISO 32000-2
        /// §7.3.5): a spot colourant `All`, or a colourant `None` drawn through the alternate
        /// with no plate; never the special name ([`ColorSpace::cut_name`]).
        cut: bool,
    },
    DeviceN {
        names: Vec<Name>,
        alternate: Box<ColorSpace>,
        tint: Src,
        attributes: Option<Src>,
        /// The `/Colorants` keys of the attributes in dictionary order (references resolved).
        colorants: Vec<Name>,
        /// `/Subtype /NChannel`.
        nchannel: bool,
        /// The `/Process /Components` names of an NChannel.
        process: Vec<Name>,
        /// Spot colourants, the initial colour and the gs readings, once at parse time.
        derived: Derived,
    },
}

/// DeviceN facts that are computed once at parse time, not at every setting of the space:
/// otherwise a DeviceN of N names cost O(N²) and a copy of N components at every `cs`.
///
#[derive(Clone, Debug)]
pub struct Derived {
    /// Spot colourants in registration order, without repeats.
    pub(crate) spots: Arc<[Name]>,
    /// The initial colour (§8.6.6.5): all components 1.0, one per space.
    pub(crate) initial: Arc<[f64]>,
    /// The array of names has a repeat (class 2).
    pub(crate) repeated: bool,
    /// The facts of each name of the array ([`Slot`]): one slice for two, so that the held
    /// `/Colorants` values add no size to [`ColorSpace`].
    pub(crate) slots: Arc<[Slot]>,
    /// NChannel with a CMYK `/Process` (`/DeviceCMYK` or ICCBased `/N 4`,
    /// [`cmyk_process_space`]).
    pub(crate) cmyk: bool,
    /// A name of the array sits at `/Components` place i but is not the i-th of Cyan,
    /// Magenta, Yellow, Black: gs makes it a spot (count of kind C5).
    pub(crate) by_place: bool,
    /// Spot colourants of a space setting: the `/Colorants` entries, then the names of the array;
    /// without `None` ([`no_ink`]), `All` only among several names.
    ///
    pub(crate) plates: Arc<[Plate]>,
    /// The name `All` in the array: gs warns about the colourant name `All` in DeviceN (G); among
    /// several names `All` is a spot colourant, a lone one acts as Separation `All`. A name read
    /// from a cut to `All` is not it.
    pub(crate) all_name: bool,
    /// The `/Colorants` entries that are a name the parse looked up under the gs reading: the
    /// dictionary key and the value the `/ColorSpace` resource holds for the name, not parsed,
    /// in dictionary order ([`ColorSpace::held_colorant`]).
    pub(crate) held: Arc<[(Name, Value)]>,
}

/// The facts of one name of a DeviceN array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    /// Process plane (0…3 = C, M, Y, K) of a name that is a component of a CMYK `/Process` of an
    /// NChannel, by its place in `/Components` (ISO 32000-2 §8.6.6.5, Table 71): place wins over
    /// name.
    pub(crate) place: Option<u8>,
    /// The name was read from a name cut at byte 0 to `All`: a spot colourant `All` whatever the
    /// count of names ([`ColorSpace::cut_name`]).
    pub(crate) cut: bool,
}

/// The spot colourant that setting the space registers, and where it comes from.
#[derive(Clone, Debug)]
pub(crate) struct Plate {
    pub(crate) name: Name,
    /// The index of the name in a DeviceN array (0 for Separation); `None` is an entry of
    /// `/Colorants`.
    pub(crate) component: Option<usize>,
}

impl Derived {
    /// Data by the names of the array, the keys of `/Colorants` and the names of `/Process`;
    /// `held`: the held `/Colorants` values of the attributes parse.
    pub(crate) fn new(
        names: &[Name],
        cut: &[bool],
        colorants: &[Name],
        process: &[Name],
        nchannel: bool,
        cmyk: bool,
        held: Vec<(Name, Value)>,
    ) -> Self {
        let cmyk = nchannel && cmyk;
        // A name at a `/Components` place of a CMYK `/Process` is a process component: no
        // spot, no plate, its `/Colorants` entry is ignored (§8.6.6.5).
        let place = |name: &Name| {
            if cmyk {
                process_place(process.iter().map(Name::as_bytes), name.as_bytes())
            } else {
                None
            }
        };
        let mut seen = std::collections::BTreeSet::new();
        let mut spots = Vec::new();
        let marked = |index: usize| cut.get(index).copied().unwrap_or(false);
        let named = names
            .iter()
            .enumerate()
            .map(|(index, name)| (name, marked(index)));
        for (name, marked) in colorants.iter().map(|name| (name, false)).chain(named) {
            if (spot(name.as_bytes()) || marked) && place(name).is_none() && seen.insert(name) {
                spots.push(name.clone());
            }
        }
        let mut distinct = std::collections::BTreeSet::new();
        let repeated = !names.iter().all(|name| distinct.insert(name));
        let places: Vec<Option<u8>> = names
            .iter()
            .map(|name| place(name).map(|plane| plane as u8))
            .collect();
        let by_place = names.iter().zip(&places).any(|(name, plane)| {
            plane.is_some_and(|plane| {
                PROCESS_NAMES.get(plane as usize).copied() != Some(name.as_bytes())
            })
        });
        let many = names.len() > 1;
        let mut registered = std::collections::BTreeSet::new();
        let mut plates = Vec::new();
        for name in colorants {
            if plate(name.as_bytes(), false) && place(name).is_none() && registered.insert(name) {
                plates.push(Plate {
                    name: name.clone(),
                    component: None,
                });
            }
        }
        for (index, name) in names.iter().enumerate() {
            if (plate(name.as_bytes(), many) || marked(index))
                && places.get(index).is_none_or(Option::is_none)
                && registered.insert(name)
            {
                plates.push(Plate {
                    name: name.clone(),
                    component: Some(index),
                });
            }
        }
        Derived {
            spots: spots.into(),
            initial: vec![1.0; names.len()].into(),
            repeated,
            slots: places
                .iter()
                .enumerate()
                .map(|(index, &place)| Slot {
                    place,
                    cut: marked(index),
                })
                .collect(),
            cmyk,
            by_place,
            plates: plates.into(),
            all_name: names
                .iter()
                .enumerate()
                .any(|(index, name)| name.as_bytes() == b"All" && !marked(index)),
            held: held.into(),
        }
    }
}

/// A process colourant: the exact name with its case (K1).
pub fn process(name: &[u8]) -> bool {
    matches!(name, b"Cyan" | b"Magenta" | b"Yellow" | b"Black")
}

/// Process ink names in plane order C, M, Y, K.
pub const PROCESS_NAMES: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

/// The one test "the `/Process` colour space of DeviceN attributes is CMYK" (ISO 32000-2
/// §8.6.6.5, Table 71): family `DeviceCMYK`, or `ICCBased` whose profile stream has `/N 4`
/// (`n`). Parsing, `ifpdf-color` and `ifpdf-inks` read it.
pub fn cmyk_process_space(family: &[u8], n: Option<f64>) -> bool {
    family == b"DeviceCMYK" || (family == b"ICCBased" && n == Some(4.0))
}

/// Place of `name` among the first four `/Components` of a CMYK `/Process`: its process
/// plane 0…3 = C, M, Y, K (ISO 32000-2 Table 71: components "in order"); place wins over
/// name, Cyan…Black included.
pub fn process_place<'a>(
    components: impl IntoIterator<Item = &'a [u8]>,
    name: &[u8],
) -> Option<usize> {
    components
        .into_iter()
        .take(4)
        .position(|component| component == name)
}

/// The name of a spot colourant: not process, not `All`, not `None` (K1). The empty name, `N`,
/// `No`, `Non` are spot colourants (ISO 32000-2 §8.6.6.4: the special names are only `All` and
/// `None`).
pub fn spot(name: &[u8]) -> bool {
    !process(name) && name != b"All" && !no_ink(name)
}

/// The name of a colourant that is not applied: only `None` (ISO 32000-2 §8.6.6.4). The other
/// names, including the empty one, `N`, `No`, `Non`, are colourants with their own plate. One check
/// of the name for the render plates, the facts and the plan.
pub fn no_ink(name: &[u8]) -> bool {
    name == b"None"
}

/// The ink of a colourant name of a Separation or DeviceN (the names, the `/Colorants` keys, the
/// `/Process /Components`): the name up to its first byte 0. ISO 32000-2 §7.3.5 forbids byte 0 in
/// a name; the object parser reads `#00` as that byte with `pdf.name_nul`, and gs draws such a
/// colourant as the name up to the byte (`/Spot#00X` is the plate `Spot`), case 2. The one place
/// where a colourant name becomes an ink name: the parse of a space and the readers of colourant
/// names take it from here. The file keeps the name object as it is. A Separation or DeviceN name
/// whose cut is `All`, and a Separation name whose cut is `None`, are marked by the parse
/// ([`ColorSpace::cut_name`]): gs draws neither as the special name (s195_p02).
///
pub fn ink_name(name: &Name) -> Name {
    match ink_bytes(name.as_bytes()) {
        bytes if bytes.len() == name.as_bytes().len() => name.clone(),
        bytes => Name::new(bytes),
    }
}

/// The key of a `/Colorants` dictionary whose ink ([`ink_name`]) is `ink`, the first in `keys`
/// order: the lookup of an entry by the ink name of the parse.
pub fn colorant_key<'k>(keys: impl IntoIterator<Item = &'k Name>, ink: &Name) -> Option<&'k Name> {
    keys.into_iter()
        .find(|key| ink_bytes(key.as_bytes()) == ink.as_bytes())
}

fn ink_bytes(bytes: &[u8]) -> &[u8] {
    bytes.split(|&byte| byte == 0).next().unwrap_or_default()
}

/// A name that is a prefix of the word `None`: the empty one, `N`, `No`, `Non`, `None` are not a
/// colourant in gs. Obsolete: the engine does not call it, see [`no_ink`].
pub fn none_prefix(name: &[u8]) -> bool {
    name.len() <= 4 && b"None".starts_with(name)
}

/// The name that is registered as a spot colourant: not a process name, not `None` ([`no_ink`]);
/// `All` only among several DeviceN names (`many`).
///
pub(crate) fn plate(name: &[u8], many: bool) -> bool {
    !process(name) && !no_ink(name) && (name != b"All" || many)
}

/// The name that gs counts into the capacity S: all except the exact `Cyan`, `Magenta`, `Yellow`,
/// `Black`, `None`, `All`; the empty one, `N`, `No`, `Non` are included.
pub(crate) fn counted(name: &[u8]) -> bool {
    !process(name) && name != b"None" && name != b"All"
}

impl ColorSpace {
    /// The number of colour components; for Pattern, the components of the base.
    pub fn components(&self) -> usize {
        match self {
            ColorSpace::DeviceGray | ColorSpace::CalGray(_) | ColorSpace::Indexed { .. } => 1,
            ColorSpace::Separation { .. } => 1,
            ColorSpace::DeviceRGB | ColorSpace::CalRGB(_) | ColorSpace::Lab(_) => 3,
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => 4,
            ColorSpace::IccBased { n, p, .. } => usize::from(p.unwrap_or(*n)),
            ColorSpace::Pattern { base } => base.as_ref().map_or(0, |base| base.components()),
            ColorSpace::DeviceN { names, .. } => names.len(),
        }
    }

    /// The initial colour of a space (§8.6.5–8.6.6, §8.6.8).
    pub fn initial(&self) -> Vec<f64> {
        match self {
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => vec![0.0, 0.0, 0.0, 1.0],
            ColorSpace::Separation { .. } => vec![1.0],
            ColorSpace::DeviceN { derived, .. } => derived.initial.to_vec(),
            ColorSpace::Pattern { .. } => Vec::new(),
            other => vec![0.0; other.components()],
        }
    }

    /// The initial colour as one `Arc`: for DeviceN, shared by the space.
    pub(crate) fn initial_shared(&self) -> Arc<[f64]> {
        match self {
            ColorSpace::DeviceN { derived, .. } => derived.initial.clone(),
            other => other.initial().into(),
        }
    }

    /// The names of the spot colourants in registration order: for DeviceN, the `/Colorants` keys
    /// in dictionary order, then the names of the array; for Indexed and Pattern, the base.
    /// Without process ones, `All` and `None`; the empty name is a spot colourant; without
    /// repeats. No computation: for DeviceN the list is ready from parsing.
    ///
    pub fn spots(&self) -> &[Name] {
        match self {
            ColorSpace::Separation { name, cut, .. }
                if spot(name.as_bytes()) || (*cut && name.as_bytes() == b"All") =>
            {
                std::slice::from_ref(name)
            }
            ColorSpace::DeviceN { derived, .. } => &derived.spots,
            ColorSpace::Indexed { base, .. } => base.spots(),
            ColorSpace::Pattern { base: Some(base) } => base.spots(),
            _ => &[],
        }
    }

    /// An estimate of the bytes of a parsed space for `Spent::held`.
    pub(crate) fn weight(&self) -> usize {
        const NAME: usize = 16;
        let boxed = |space: &ColorSpace| crate::memo::ENTRY + space.weight();
        crate::memo::ENTRY
            + match self {
                ColorSpace::IccBased {
                    alternate: Some(alternate),
                    ..
                } => boxed(alternate),
                ColorSpace::Indexed { base, .. } => boxed(base),
                ColorSpace::Pattern { base: Some(base) } => boxed(base),
                ColorSpace::Separation { alternate, .. } => boxed(alternate),
                ColorSpace::DeviceN {
                    names,
                    alternate,
                    colorants,
                    process,
                    derived,
                    ..
                } => {
                    boxed(alternate)
                        + NAME * (names.len() + colorants.len() + process.len())
                        + NAME * (derived.spots.len() + derived.plates.len())
                        + 8 * derived.initial.len()
                        + std::mem::size_of::<Slot>() * derived.slots.len()
                        + (NAME + std::mem::size_of::<Value>()) * derived.held.len()
                }
                _ => 0,
            }
    }

    /// Whether the colourant name `index` of a Separation or DeviceN was read from a name cut at
    /// byte 0 to `All` (both families) or `None` (a Separation): a colourant of that name, never
    /// the special one (ISO 32000-2 §7.3.5). A cut `All` is a spot colourant with its plate
    /// whatever the count of names; a cut Separation `None` is drawn through its alternate with
    /// no plate. Every check of a name against `All` or `None` takes it.
    pub fn cut_name(&self, index: usize) -> bool {
        match self {
            ColorSpace::Separation { cut, .. } => index == 0 && *cut,
            ColorSpace::DeviceN { derived, .. } => {
                derived.slots.get(index).is_some_and(|slot| slot.cut)
            }
            _ => false,
        }
    }

    /// Separation `/All` or DeviceN with one name `All`; a name read from a cut to `All` is not
    /// it ([`ColorSpace::cut_name`]).
    pub fn is_all(&self) -> bool {
        match self {
            ColorSpace::Separation { name, cut, .. } => name.as_bytes() == b"All" && !cut,
            ColorSpace::DeviceN { names, .. } => {
                names.len() == 1
                    && names.first().is_some_and(|name| name.as_bytes() == b"All")
                    && !self.cut_name(0)
            }
            ColorSpace::Indexed { base, .. } => base.is_all(),
            ColorSpace::Pattern { base: Some(base) } => base.is_all(),
            _ => false,
        }
    }

    /// The value a `/ColorSpace` resource holds for the name written as the `/Colorants` entry
    /// `key` of a DeviceN (`key` as the attributes dictionary writes it), dereferenced and not
    /// parsed. The space parse looks such a name up only under the gs reading, at a site with the
    /// member lookup; the composite reads the value as an entry written there. `None` for any
    /// other space or key, an entry that is not a name, and wherever no lookup was made.
    ///
    pub fn held_colorant(&self, key: &Name) -> Option<&Value> {
        match self {
            ColorSpace::DeviceN { derived, .. } => derived
                .held
                .iter()
                .find(|(held, _)| held == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// NChannel: DeviceN with `/Subtype /NChannel` in the attributes.
    pub fn nchannel(&self) -> bool {
        matches!(self, ColorSpace::DeviceN { nchannel: true, .. })
    }

    /// NChannel with a CMYK `/Process` ([`cmyk_process_space`]); Indexed and Pattern by
    /// their base.
    pub fn cmyk_process(&self) -> bool {
        match self.registering() {
            ColorSpace::DeviceN { derived, .. } => derived.cmyk,
            _ => false,
        }
    }

    /// Process plane (0…3 = C, M, Y, K) of colorant `index` of a Separation or DeviceN:
    /// a component of a CMYK `/Process` by its place in `/Components`, otherwise the
    /// names Cyan…Black; `None` for a spot or another space. The one rule that render,
    /// `ifpdf-info` and `ifpdf-inks` read.
    pub fn process_plane(&self, index: usize) -> Option<usize> {
        let by_name = |name: &Name| {
            PROCESS_NAMES
                .iter()
                .position(|process| *process == name.as_bytes())
        };
        match self {
            ColorSpace::Separation { name, .. } if index == 0 => by_name(name),
            ColorSpace::DeviceN { names, derived, .. } => match derived.slots.get(index) {
                Some(Slot {
                    place: Some(plane), ..
                }) => Some(*plane as usize),
                _ => names.get(index).and_then(by_name),
            },
            _ => None,
        }
    }

    /// A DeviceN name at a `/Components` place of a CMYK `/Process` that is not the
    /// process name of that place: gs reads it as a spot (count of kind C5).
    pub fn names_by_place(&self) -> bool {
        matches!(self, ColorSpace::DeviceN { derived, .. } if derived.by_place)
    }

    /// The spot colourants that the setting of a space registers in gs: for Indexed and Pattern,
    /// the base.
    pub(crate) fn plates(&self) -> Plates<'_> {
        match self {
            ColorSpace::Separation { name, cut, .. }
                if plate(name.as_bytes(), false) || (*cut && name.as_bytes() == b"All") =>
            {
                Plates::One(name)
            }
            ColorSpace::DeviceN { derived, .. } => Plates::Many(&derived.plates),
            ColorSpace::Indexed { base, .. } => base.plates(),
            ColorSpace::Pattern { base: Some(base) } => base.plates(),
            _ => Plates::Many(&[]),
        }
    }

    /// The space that registers the spot colourants: itself or the base of Indexed and Pattern.
    pub(crate) fn registering(&self) -> &ColorSpace {
        match self {
            ColorSpace::Indexed { base, .. } => base.registering(),
            ColorSpace::Pattern { base: Some(base) } => base.registering(),
            other => other,
        }
    }

    /// The same space by content: family, names and values of the file (`Src::same`). Two runs of
    /// one page give equal spaces.
    pub fn same(&self, other: &ColorSpace) -> bool {
        self.same_within(other, &mut { usize::MAX }) == Some(true)
    }

    /// [`ColorSpace::same`] by at most `steps` steps, which are taken from `steps`: one for each
    /// object of the file gone through and each name of a DeviceN, and one for each 64 bytes of a
    /// name. One parsed object held by both takes none, nor do the bytes of a name both share, and
    /// neither do the objects written in inline images. `None`: the steps ran out,
    /// and it is not known.
    pub fn same_within(&self, other: &ColorSpace, steps: &mut usize) -> Option<bool> {
        use ColorSpace as S;
        if std::ptr::eq(self, other) {
            return Some(true);
        }
        let boxed = |a: &Option<Box<ColorSpace>>,
                     b: &Option<Box<ColorSpace>>,
                     steps: &mut usize| match (a, b) {
            (Some(a), Some(b)) => a.same_within(b, steps),
            (None, None) => Some(true),
            _ => Some(false),
        };
        Some(match (self, other) {
            (S::DeviceGray, S::DeviceGray)
            | (S::DeviceRGB, S::DeviceRGB)
            | (S::DeviceCMYK, S::DeviceCMYK) => true,
            (S::CalGray(a), S::CalGray(b))
            | (S::CalRGB(a), S::CalRGB(b))
            | (S::CalCMYK(a), S::CalCMYK(b))
            | (S::Lab(a), S::Lab(b)) => a.same_within(b, steps)?,
            (
                S::IccBased {
                    n,
                    p,
                    alternate,
                    alternate_dropped,
                    profile,
                },
                S::IccBased {
                    n: n2,
                    p: p2,
                    alternate: alternate2,
                    alternate_dropped: dropped2,
                    profile: profile2,
                },
            ) => {
                n == n2
                    && p == p2
                    && alternate_dropped == dropped2
                    && profile.same_within(profile2, steps)?
                    && boxed(alternate, alternate2, steps)?
            }
            (
                S::Indexed {
                    base,
                    hival,
                    lookup,
                },
                S::Indexed {
                    base: base2,
                    hival: hival2,
                    lookup: lookup2,
                },
            ) => {
                hival == hival2
                    && lookup.same_within(lookup2, steps)?
                    && base.same_within(base2, steps)?
            }
            (S::Pattern { base }, S::Pattern { base: base2 }) => boxed(base, base2, steps)?,
            (
                S::Separation {
                    name,
                    alternate,
                    tint,
                    cut,
                },
                S::Separation {
                    name: name2,
                    alternate: alternate2,
                    tint: tint2,
                    cut: cut2,
                },
            ) => {
                same_name(name, name2, steps)?
                    && cut == cut2
                    && tint.same_within(tint2, steps)?
                    && alternate.same_within(alternate2, steps)?
            }
            (
                S::DeviceN {
                    names,
                    alternate,
                    tint,
                    attributes,
                    derived,
                    ..
                },
                S::DeviceN {
                    names: names2,
                    alternate: alternate2,
                    tint: tint2,
                    attributes: attributes2,
                    derived: derived2,
                    ..
                },
            ) => {
                take(steps, names.len())?;
                same_names(names, names2, steps)?
                    && derived
                        .slots
                        .iter()
                        .map(|slot| slot.cut)
                        .eq(derived2.slots.iter().map(|slot| slot.cut))
                    && tint.same_within(tint2, steps)?
                    && alternate.same_within(alternate2, steps)?
                    && match (attributes, attributes2) {
                        (Some(a), Some(b)) => a.same_within(b, steps)?,
                        (None, None) => true,
                        _ => false,
                    }
            }
            _ => false,
        })
    }

    /// The name of the family for texts.
    pub fn family(&self) -> &'static str {
        match self {
            ColorSpace::DeviceGray => "DeviceGray",
            ColorSpace::DeviceRGB => "DeviceRGB",
            ColorSpace::DeviceCMYK => "DeviceCMYK",
            ColorSpace::CalGray(_) => "CalGray",
            ColorSpace::CalRGB(_) => "CalRGB",
            ColorSpace::CalCMYK(_) => "CalCMYK",
            ColorSpace::Lab(_) => "Lab",
            ColorSpace::IccBased { .. } => "ICCBased",
            ColorSpace::Indexed { .. } => "Indexed",
            ColorSpace::Pattern { .. } => "Pattern",
            ColorSpace::Separation { .. } => "Separation",
            ColorSpace::DeviceN { .. } => "DeviceN",
        }
    }
}

/// The spot colourants of setting a space: one Separation name or a DeviceN list.
pub(crate) enum Plates<'s> {
    One(&'s Name),
    Many(&'s [Plate]),
}

impl Plates<'_> {
    pub(crate) fn len(&self) -> usize {
        match self {
            Plates::One(_) => 1,
            Plates::Many(list) => list.len(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A name and a component in registration order.
    pub(crate) fn get(&self, index: usize) -> Option<(&Name, Option<usize>)> {
        match self {
            Plates::One(name) => (index == 0).then_some((*name, Some(0))),
            Plates::Many(list) => list.get(index).map(|plate| (&plate.name, plate.component)),
        }
    }
}

/// A pattern resolved at `scn`/`SCN` (decision 8): the value, the resources of the stream where it
/// was found, and the base matrix of that stream.
#[derive(Clone, Debug)]
pub struct PatternRef<'d> {
    pub pattern: Value,
    pub resources: Resources<'d>,
    pub base: Matrix,
    /// `/PatternType` 1 is a tiling pattern, `/PaintType` 2 is an uncoloured one.
    pub tiling: bool,
    pub uncolored: bool,
    /// The pattern object: the key of the loop and of skipping a repeat.
    pub id: Option<ObjId>,
    /// The resource context of the run where the pattern was found.
    pub(crate) context: usize,
    /// The space and the shading type of a shading pattern.
    pub shading: Option<(Arc<ColorSpace>, u8)>,
    /// [`Color::default_in_mask`] for the space of the shading.
    #[doc(hidden)]
    pub default_in_mask: bool,
    /// [`Color::default_outside`] for the space of the shading.
    pub(crate) default_outside: bool,
    /// The state at the start of the frame where the pattern is set as a colour (`scn`, `SCN`): the
    /// parent stream of the pattern (ISO 32000-2 §8.7.3.1 b, §8.7.4.1 Table 75, §11.6.7). The start
    /// of the cell of a tiling pattern (T2) and the base of the state of a shading pattern (T3) are
    /// built from it.
    pub start: Arc<crate::state::GState<'d>>,
    /// The number of frames of the run at `scn`: the loop of a pattern is its cell among these
    /// frames.
    pub(crate) depth: usize,
}

/// A colour: the space and the components, the pattern and the span of the operator that set it
/// (decision 19). The components are the operand numbers as Ghostscript reads them, for the
/// render reference; the exact values are in the operands of the operator.
///
#[derive(Clone, Debug)]
pub struct Color<'d> {
    pub space: Arc<ColorSpace>,
    pub components: Arc<[f64]>,
    pub pattern: Option<Arc<PatternRef<'d>>>,
    pub set_by: Option<Span>,
    /// The place of DeviceRGB is replaced (or not replaced) by `/DefaultRGB` differently from
    /// gs: painting with this colour counts in `Outcome::default_gs_differs`.
    pub(crate) gs_differs: bool,
    /// The space is an `/Indexed` whose table is shorter than (hival + 1)·m bytes, set at `cs` or
    /// `CS` where gs reads the missing bytes as 0: [`Color::short_table`].
    pub(crate) short_table: bool,
    /// The space is a default space applied in the content of a soft mask group (ISO 32000-2
    /// 8.6.5.6): a luminosity mask takes it by its own profile. The same space set explicitly
    /// has no mark.
    pub(crate) default_in_mask: bool,
    /// The same outside a soft mask group: a mask that inherits the colour takes it by the profile
    /// of the default space too. Apart, for the content that set the colour is not that of a mask.
    pub(crate) default_outside: bool,
    /// The colour was kept by a `cs` or `CS` skipped by the standard, its member above
    /// `/Size`: [`SizeSkip`]. Only a space change of its side clears it.
    pub(crate) size_skip: Option<SizeSkip>,
    /// Set by `sc` or `SC` in a space only `scn` and `SCN` take, with the note
    /// [`crate::repairs::operator_note`]: each paint that uses the colour gives a record of it
    /// ([`crate::run::Run::mend_colours`]). No drawing decision reads it.
    pub(crate) noted: bool,
}

/// The mark of a colour kept by a `cs` or `CS` whose space has a member above `/Size`, skipped by
/// the standard where gs reads the member and sets its space (measure `s1184` `sz_icc`,
/// `sz_sep1`, `sz_icc2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SizeSkip {
    /// gs's operand count where the resource's space array gives it without another object:
    /// `/Indexed` and `/Separation` 1, `/DeviceN` the length of a direct names array; `None`
    /// (unknown) for every other family.
    pub(crate) count: Option<usize>,
}

/// The owned form of a [`PatternRef`] that the render store keeps (a prepared page), without
/// its resources: the render reads none of them, and a replay binds the page's
/// ([`PatternOwned::bind`]).
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct PatternOwned {
    pub pattern: Value,
    pub base: Matrix,
    pub tiling: bool,
    pub uncolored: bool,
    pub id: Option<ObjId>,
    context: usize,
    pub shading: Option<(Arc<ColorSpace>, u8)>,
    pub default_in_mask: bool,
    default_outside: bool,
    pub start: Arc<crate::state::GStateOwned>,
    depth: usize,
}

impl PatternRef<'_> {
    /// The owned form of the pattern ([`PatternOwned`]).
    #[doc(hidden)]
    pub fn owned(&self) -> PatternOwned {
        PatternOwned {
            pattern: self.pattern.clone(),
            base: self.base,
            tiling: self.tiling,
            uncolored: self.uncolored,
            id: self.id,
            context: self.context,
            shading: self.shading.clone(),
            default_in_mask: self.default_in_mask,
            default_outside: self.default_outside,
            start: Arc::new(self.start.owned()),
            depth: self.depth,
        }
    }
}

impl PatternRef<'_> {
    /// [`Color::default_for_mask`] for the space of the shading.
    #[doc(hidden)]
    pub fn default_for_mask(&self) -> bool {
        self.default_in_mask || self.default_outside
    }
}

impl PatternOwned {
    /// The pattern with `resources` as its own (a replay binds the page's).
    #[doc(hidden)]
    pub fn bind<'d>(&self, resources: &Resources<'d>) -> PatternRef<'d> {
        PatternRef {
            pattern: self.pattern.clone(),
            resources: resources.clone(),
            base: self.base,
            tiling: self.tiling,
            uncolored: self.uncolored,
            id: self.id,
            context: self.context,
            shading: self.shading.clone(),
            default_in_mask: self.default_in_mask,
            default_outside: self.default_outside,
            start: Arc::new(self.start.bind(resources)),
            depth: self.depth,
        }
    }
}

/// The owned form of a [`Color`] that the render store keeps (a prepared page), its
/// pattern a [`PatternOwned`].
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct ColorOwned {
    pub space: Arc<ColorSpace>,
    pub components: Arc<[f64]>,
    pub pattern: Option<Arc<PatternOwned>>,
    pub set_by: Option<Span>,
    gs_differs: bool,
    short_table: bool,
    /// [`Color::default_in_mask`].
    pub default_in_mask: bool,
    default_outside: bool,
    size_skip: Option<SizeSkip>,
}

impl Color<'_> {
    /// The owned form of the colour ([`ColorOwned`]).
    #[doc(hidden)]
    pub fn owned(&self) -> ColorOwned {
        ColorOwned {
            space: Arc::clone(&self.space),
            components: Arc::clone(&self.components),
            pattern: self.pattern.as_ref().map(|p| Arc::new(p.owned())),
            set_by: self.set_by,
            gs_differs: self.gs_differs,
            short_table: self.short_table,
            default_in_mask: self.default_in_mask,
            default_outside: self.default_outside,
            size_skip: self.size_skip,
        }
    }
}

impl ColorOwned {
    /// [`Color::default_for_mask`].
    #[doc(hidden)]
    pub fn default_for_mask(&self) -> bool {
        self.default_in_mask || self.default_outside
    }

    /// The colour with its pattern bound to `resources`.
    #[doc(hidden)]
    pub fn bind<'d>(&self, resources: &Resources<'d>) -> Color<'d> {
        Color {
            space: Arc::clone(&self.space),
            components: Arc::clone(&self.components),
            pattern: self.pattern.as_ref().map(|p| Arc::new(p.bind(resources))),
            set_by: self.set_by,
            gs_differs: self.gs_differs,
            short_table: self.short_table,
            default_in_mask: self.default_in_mask,
            default_outside: self.default_outside,
            size_skip: self.size_skip,
            // A prepared page tells the records of its put again.
            noted: false,
        }
    }
}

impl<'d> Color<'d> {
    /// The initial colour of the space.
    #[doc(hidden)]
    pub fn initial(space: Arc<ColorSpace>) -> Color<'d> {
        let components = space.initial_shared();
        Color {
            space,
            components,
            pattern: None,
            set_by: None,
            gs_differs: false,
            short_table: false,
            default_in_mask: false,
            default_outside: false,
            size_skip: None,
            noted: false,
        }
    }

    /// Whether this colour's space is an `/Indexed` whose table is shorter than (hival + 1)·m
    /// bytes (ISO 32000-2 §8.6.6.3) and the colour is drawn as Ghostscript draws it, the missing
    /// bytes read as 0: the space was set by `cs` or `CS` outside a soft mask and a `d1` glyph,
    /// with the note `pdf.gs_repair`. Elsewhere such a table is refused.
    #[doc(hidden)]
    pub fn short_table(&self) -> bool {
        self.short_table
    }

    /// Whether the space of this colour is a default space applied in the content of a soft mask
    /// group: a luminosity mask takes it by its own profile.
    #[doc(hidden)]
    pub fn default_in_mask(&self) -> bool {
        self.default_in_mask
    }

    /// Whether a luminosity mask takes this colour by the profile of its space: a default space
    /// applied where the colour was set, in the mask or in the content the mask inherits it from.
    #[doc(hidden)]
    pub fn default_for_mask(&self) -> bool {
        self.default_in_mask || self.default_outside
    }
}
