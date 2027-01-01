//! Page colour conversion: the colour of an event and the state → the values of all planes and
//! the mask of the drawn ones, without a raster.
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};

use ifpdf_content::{CalFault, Color, ColorSpace, First, GState, IccNumbers, Src, no_ink};
use ifpdf_icc::{Model, Profile, Transform};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, Name, ObjId, Object, Value};

use crate::cache::{Cache, Key, KindKey, TargetKey};
use crate::dependence::OutputDependence;
use crate::function::{self, Broken, Fault, Function, Node, Quirks, Reader};
use crate::icc::{Cal, LabWhite, cal_profile, cal_profile_gs, is_d50, lab_alternate, lab_input};
use crate::keep::{KeepBlack, KeepCmyk};
use crate::notes::{BY_STANDARD, Bucket, Collector, Notes};
use crate::overrides::{Kind, Overrides};
use crate::planes::{Ink, Planes};
use crate::profiles::{LinkKind, Own, ProfileId, Profiles, Return, icc_options};
use crate::quant::{self, path_c, path_k, path_t, unit};
use crate::targets::{BufferConvert, GroupSpace, SpaceKind, Target};
use crate::{Error, Intent, Limits, Reading};

pub(crate) mod fork;
mod shade;
#[cfg(test)]
mod tests;
mod transfer;
pub use shade::{Linearity, ShadeSpace};

/// The kind of gs complaint for an Indexed table shorter than (hival + 1)·m bytes (§4.7).
pub const SHORT_TABLE: &str =
    "Indexed table is shorter than (hival + 1)·m bytes (ISO 32000-2 §8.6.6.3)";

// Broken input whose object is not drawn: the `pdf.content` note of
// [`Prepared::Broken`] names the clause.

/// The tint function of a Separation with other than one input or the alternate's outputs
/// (§8.6.6.4).
const SEPARATION_COUNTS: &str = "Separation: the number of inputs or outputs of the tint function does not match the space (ISO 32000-2 §8.6.6.4): the object is not drawn";
/// The tint function of a DeviceN with other than one input per name or the alternate's outputs
/// (§8.6.6.5).
const DEVICE_N_COUNTS: &str = "DeviceN: the number of inputs or outputs of the tint function does not match the space (ISO 32000-2 §8.6.6.5): the object is not drawn";
/// An image in a Pattern colour space (Table 87: any space but Pattern).
const IMAGE_PATTERN: &str = "image in a Pattern colour space (ISO 32000-2 Table 87: any colour space except Pattern): the image is not drawn";
/// A Pattern space where the standard excludes it, met by the converter only inside another
/// space or object (fills and strokes in a Pattern space branch off before it): one text for
/// every site, no context is threaded through [`Converter::prepare`].
const PATTERN_FORBIDDEN: &str = "Pattern colour space where the standard excludes it (ISO 32000-2 §8.6.6.3: an Indexed base; §8.6.6.4, §8.6.6.5: a Separation or DeviceN alternate; §8.7.4.3, Table 77: a shading; Table 87: an image; §8.6.5.6: a default colour space): the object is not drawn";

/// A CalGray without `/WhitePoint` (Table 62: required), read with D50 (gs draws it, on `png16m` as
/// the CalGray with a white point; the table cell `col.fill.calgray_nowp`).
const CALGRAY_NO_WHITE: &str =
    "CalGray without /WhitePoint (ISO 32000-2 Table 62: required): read with the D50 white point";
/// The white point D50 of a CalGray without one: the PCS illuminant (ICC.1:2010 §7.2.16).
const D50: [f32; 3] = [0.9642, 1.0, 0.8249];

/// The `pdf.content` note of a DeviceN with the name `All` (ISO 32000-2 §8.6.6.5: 'shall not be
/// used'); gs paints it as a Separation `/All` (the table cell `col.fill.devn_all`).
const DEVICE_N_ALL: &str = "DeviceN with the name All (ISO 32000-2 §8.6.6.5: it shall not be used): painted as a Separation /All";

/// Parameters of colour conversion.
#[derive(Clone, Debug)]
pub struct Options {
    pub profiles: Arc<Profiles>,
    pub limits: Limits,
    /// 'Draft' (R11): gs complaints do not refuse the page.
    pub draft: bool,
    pub reading: Reading,
    /// Black point compensation of ICC links when the graphics state has no
    /// `/UseBlackPtComp` `ON` or `OFF` (ISO 32000-2 §8.6.5.9): `false` (the default) — none,
    /// also none of what lcms2 forces on a version 4 destination; `true` — ISO 18619 (the
    /// lcms2 flag at Relative, the ISO 18619 mapping at Perceptual and Saturation; with kind
    /// C12 in [`Options::color_gs`], the lcms2 flag). Never at AbsoluteColorimetric.
    ///
    pub bpc: bool,
    /// 'Keep black': the lcms modes of CMYK → CMYK links from the object colour to the target; off
    /// by default ([`KeepBlack::OFF`]).
    pub keep_black: KeepBlack,
    /// Colour keys of the run: an intent for the whole page and the colour of objects by
    /// kind ([`Converter::set_kind`]). Printer's options; `None` — the conversion of the
    /// standard.
    pub overrides: Option<Arc<Overrides>>,
    /// How ICCBased spaces of four components are read; [`IccCmyk::Convert`] by default.
    pub icc_cmyk: crate::IccCmyk,
    /// The kinds of colour rule for which the gs rule is in effect (the stand and the tests that
    /// compare with gs); empty means the rules of the standard.
    #[doc(hidden)]
    pub color_gs: crate::ColorGs,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            profiles: Profiles::builtin(),
            limits: Limits::default(),
            draft: false,
            reading: Reading::Gs,
            bpc: false,
            keep_black: KeepBlack::OFF,
            overrides: None,
            icc_cmyk: crate::IccCmyk::Convert,
            color_gs: crate::ColorGs::NONE,
        }
    }
}

/// How the numbers of an ICCBased space are read ([`Converter::icc_ranges`]).
#[derive(Clone, Debug, PartialEq)]
pub struct IccRanges {
    /// The clamp of a colour, a tint too, per component: a value under the first number becomes the
    /// first, else one over the second becomes the second. A reversed `/Range` stays reversed here,
    /// so that each value becomes one of its ends.
    pub clamp: Vec<(f32, f32)>,
    /// What the bytes 0 and 255 of an Indexed table over the space stand for. No clamp follows.
    pub entry: Vec<(f32, f32)>,
    /// Whether `clamp` acts on an image sample too.
    pub sample: bool,
}

/// The kind of operation: a fill looks at the `op` flag, a stroke at `OP` (§6.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Op {
    Fill,
    Stroke,
}

/// The outcome of drawing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Painted {
    /// The values and the mask are in [`Ink`].
    Ink,
    /// Nothing is drawn and nothing is knocked out.
    Nothing,
    /// 'Draft': the paint is cancelled (an error evaluating the function, §2.3 item 5).
    Cancelled,
    /// A gs complaint (R11): drawing is skipped, the kind is in [`Notes::repairs`].
    Refused,
    /// A kind that is not ready (`R5+`): drawing is skipped, the kind is in [`Notes::skipped`].
    Unready,
}

/// The CMYK equivalent of a spot colourant (R5, D13): frac 0…32760 for C, M, Y, K, like
/// `%%SeparationColor` in gs; cv = 2·frac + (frac >> 11).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Equivalent {
    Frac([u16; 4]),
    /// Free place (a plane without a name): there is no equivalent.
    Free,
    /// An equivalent that cannot be computed: an alternate kind that is not ready, a failing tint
    /// function, an alternate refused, a function not built, a `/Colorants` entry not parsed, a
    /// component outside the space. The plate is painted, the composite lacks the ink; a
    /// `pdf.content` note naming the colourant and the cause is in [`Notes::warnings`].
    ///
    Unready,
    /// A tint function that leaves fewer results than outputs: no equivalent, drawn as gs draws
    /// it; the kind is in [`Notes::drawn`].
    Drawn,
}

/// The colour of a spot ink at the tones i/255 ([`Converter::spot_nodes`]).
#[doc(hidden)]
#[derive(Clone, Debug)]
pub enum SpotNodes {
    /// The inks of the output profile, 0…65535.
    Inks(Box<[[u16; 4]; 256]>),
    /// Words of the wide RGB ([`crate::wide`]).
    Wide(Box<[[u16; 3]; 256]>),
}

/// The accounting of a [`Converter`] at one moment ([`Converter::checkpoint`],
/// [`Converter::rewind`]).
#[derive(Clone, Debug)]
pub struct Checkpoint {
    spent: Spent,
    ops_left: u64,
    work: Work,
    gray_pending: u16,
    names_pending: bool,
    notes: Collector,
}

/// The work of the colour conversion of a page.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Spent {
    pub function_ops: u64,
    pub links: u32,
    pub decoded: u64,
    /// The largest estimate of the cache memory, in bytes.
    pub memory: u64,
    /// The count of kind Ts1: the colour events where a gray by the standard differs from the gs
    /// rule, those of [`Spent::gray_device`] and of [`Spent::gray_profile`], an event of both once;
    /// an exact sub-count. The place is the render depth: 0 is 8 bits, 1 is 16 bits. With kind Ts1
    /// in the set ([`Options::color_gs`]) it is 0.
    pub gray_exact: [u64; 2],
    /// The events of [`Spent::gray_exact`] of a DeviceGray colour: K = 1 − g.
    pub gray_device: [u64; 2],
    /// The events of [`Spent::gray_exact`] of an ICCBased gray, converted through its profile (ISO
    /// 32000-2 §8.6.5.5), where gs takes it as DeviceGray.
    pub gray_profile: [u64; 2],
    /// The sub-count of the 'first event' of Ts1, an estimate from above: the events of the
    /// DeviceGray path with an intent that is not Relative and a tone that is not 1, not included
    /// in the exact one (the places are as in [`Spent::gray_exact`]).
    pub gray_first: [u64; 2],
    /// The count of kind Ts2: the colour events where Lab relative to `/WhitePoint` (Bradford to
    /// D50) differs from the gs rule (Lab is always D50) at the render depth (the places are as
    /// in [`Spent::gray_exact`]). With kind Ts2 in the set it is 0.
    pub lab_white: [u64; 2],
    /// The count of kind Ts3: the colour events where CalRGB or CalGray by the standard profile
    /// differs from the gs profile. With kind Ts3 in the set it is 0.
    pub cal: [u64; 2],
    /// The count of kind Ts4: the group buffer conversions by a link with an intent that is not
    /// Relative (in gs it is always Relative); by the rule, one event per conversion, at both
    /// depths.
    pub intent_do: [u64; 2],
    /// The count of kind Ts5: the drawings of Separation named `""`, `N`, `No`, `Non` on its own
    /// plate (in gs through the alternate) and of DeviceN with a component of such a name (in gs it
    /// is not drawn); one event per drawing, at both depths. Also: an NChannel with a CMYK
    /// `/Process` and a `/Components` name off its place, and Cyan…Black without `/Process` painted
    /// as device colorants while `cmyk` ≠ `output`.
    pub names: [u64; 2],
    /// Count of kind C7 (ISO 32000-2 §8.6.5.5, Table 65): ICCBased spaces whose profile the
    /// engine does not process, substituted by `/Alternate` where gs reads them otherwise
    /// (a non-Device `/Alternate`; major version 5; a class outside Table 67; the link not
    /// built); one event per prepared space, at both depths.
    pub icc_alternate: [u64; 2],
    /// Count of kind C10 (ISO 32000-2 §11.7.2): colour computations in a group where a Device
    /// object (an Indexed base and an alternate of Separation and DeviceN too) takes the
    /// CIE-based space of the group or of an ancestor instead of another profile, and group
    /// spaces changed by rule (c); at both depths. Not counted where gs does the same
    /// (variant V2 of step 5.0): Cyan…Black as components of an ICCBased CMYK group, no OPM
    /// for an ICCBased CMYK there.
    pub group_cie: [u64; 2],
    /// Count of kind C12: colour computations through an ISO 18619 link at Perceptual or
    /// Saturation whose matrix differs from the lcms one
    /// ([`ifpdf_icc::Transform::differs_from_lcms`]); at both depths.
    pub bpc_iso: [u64; 2],
    /// Count of kind C11 (ISO 32000-2 §8.6.5.9): colour computations through a link whose
    /// black point compensation mode `/UseBlackPtComp` `ON` or `OFF` of the file changed
    /// against the mode of [`Options::bpc`]; at both depths.
    pub bpc_key: [u64; 2],
}

/// Marks of the kinds of colour computation (bits): Ts1 — an exact divergence at 8 and 16 bits,
/// 'first event' at 8 and 16 bits; Ts2 and Ts3 — a divergence at 8 and 16 bits; Ts1 of an ICCBased
/// gray — an exact divergence at 8 and 16 bits.
const MARK_EXACT: [u16; 2] = [1, 2];
const MARK_FIRST: [u16; 2] = [4, 8];
const MARK_LAB: [u16; 2] = [16, 32];
const MARK_CAL: [u16; 2] = [64, 128];
const MARK_PROFILE: [u16; 2] = [256, 512];
const MARKS: [[u16; 2]; 5] = [MARK_EXACT, MARK_FIRST, MARK_LAB, MARK_CAL, MARK_PROFILE];

/// The largest number of warning records (as `ifpdf_content::Limits::warnings`).
const NOTES: usize = 4096;

/// Oddities of functions with the rollback 'std.' (A2): with `Reading::Standard` there are none.
const STANDARD: Quirks = Quirks::NO_EXPONENT.union(Quirks::EIGHT_LETTERS);

/// The Lab input encoding of lcms (§4.3): L, a, b, the Lab range of an ICC Lab profile
/// ([`ifpdf_content::LAB_RANGE`]).
const LAB_ENCODING: [(f32, f32); 3] = ifpdf_content::LAB_RANGE;

/// The OPM 1 threshold of gs (§6.2): the source component > 0.5/255 in double. The engine draws by
/// the standard (> 0, S9); the threshold is only for the divergence warning.
const OPM_THRESHOLD: f64 = 0.5 / 255.0;

/// [`blend_process`] of two values of one channel of the target, 16 bits (ISO 32000-2 §8.6.6.5
/// leaves the blending open): the contributions multiply, 1 − (1 − a)(1 − b) of an ink, a·b of
/// light; with a side that adds nothing, the other side exactly.
fn blend_target(a: u16, b: u16, additive: bool) -> u16 {
    let product = |a: u16, b: u16| ((u32::from(a) * u32::from(b) + 32767) / 65535) as u16;
    match additive {
        true => product(a, b),
        false => !product(!a, !b),
    }
}

/// A process colourant in a CMYK group is not an output one.
const PROCESS_IN_GROUP_NOTE: &str = "by the standard (ISO 32000-1 §11.7.3): a Separation or DeviceN process colourant in a group with its own CMYK space, not equal to the output one, goes through the alternate";

/// A record of the divergence of the Indexed index from gs (S7).
const INDEX_NOTE: &str =
    "by the standard (ISO 32000-1 §8.6.6.3): a real Indexed index goes to the nearest integer";

/// The mixing of a process component of NChannel with the colourant conversion by the `/Colorants`
/// entry: c = 1 − (1 − a)(1 − b), b is cut to [0, 1]; with a zero side, the other side without
/// recomputation. The file conversion counts the same for the entries over DeviceCMYK alone: an
/// entry over another space it converts through the alternate of the whole DeviceN, where the
/// drawing mixes it in the space of the target ([`blend_target`]).
pub fn blend_process(a: f32, b: f32) -> f32 {
    let b = b.clamp(0.0, 1.0);
    if a == 0.0 {
        b
    } else if b == 0.0 {
        a
    } else {
        1.0 - (1.0 - a) * (1.0 - b)
    }
}

/// C7, ISO 32000-1 §8.6.6.3: a real Indexed index 'rounded to the nearest integer' is ⌊v⌋, plus 1
/// at a fractional part ≥ 0.5 in double (exactly 0.5 is not set by the standard: up, as gs does); v
/// < 0 by sign is 0 ('adjusted to the nearest value within the range'); not more than `hival`. The
/// number is as written in the file (precision: Annex C, Table C.1), not through the float of the
/// gs parse: in the renderer it is from the operand token ([`Converter::paint_exact`]).
pub fn indexed_index(v: f64, hival: u8) -> u8 {
    if v.is_nan() || v.is_sign_negative() {
        return 0;
    }
    let floor = v.floor();
    let index = if v - floor >= 0.5 { floor + 1.0 } else { floor };
    index.min(f64::from(hival)) as u8
}

/// The Indexed index of gs (§4.7): ⌊v⌋, +1 at v − ⌊v⌋ > 0.49999 in double from the float of the
/// parse; v < 0 by sign — 0; not more than `hival`.
fn gs_indexed_index(v: f32, hival: u8) -> u8 {
    if v.is_nan() || v.is_sign_negative() {
        return 0;
    }
    let floor = v.floor();
    let index = if f64::from(v) - f64::from(floor) > 0.49999 {
        f64::from(floor) + 1.0
    } else {
        f64::from(floor)
    };
    index.min(f64::from(hival)) as u8
}

/// The profile of the file: the bytes, their name (the link key) and the parsed header.
#[derive(Debug)]
pub(crate) struct Loaded {
    bytes: Arc<[u8]>,
    id: ProfileId,
    profile: Profile,
    /// What is wrong with the container ([`ifpdf_icc::damage`]).
    damage: Option<ifpdf_icc::Damage>,
    /// [`Profile::has_from_cie`], once it is asked ([`Loaded::has_from_cie`]).
    from_cie: std::sync::OnceLock<bool>,
}

impl Loaded {
    fn new(bytes: Arc<[u8]>, profile: Profile) -> Loaded {
        let id = ProfileId::of(&bytes);
        let damage = ifpdf_icc::damage(&bytes);
        Loaded {
            bytes,
            id,
            profile,
            damage,
            from_cie: Default::default(),
        }
    }

    /// Whether the profile has the "from CIE" side a group space needs (ISO 32000-2 8.6.5.5).
    /// A refusal other than the memory limit is "no".
    fn has_from_cie(&self, limits: &ifpdf_icc::Limits) -> Result<bool, Error> {
        if let Some(&has) = self.from_cie.get() {
            return Ok(has);
        }
        let has = match self.profile.has_from_cie(limits) {
            Ok(has) => has,
            Err(error) if error.kind == ifpdf_icc::ErrorKind::Limit => {
                return Err(Error::Limit {
                    what: "icc_memory",
                    need: limits.max_memory as u64 + 1,
                    limit: limits.max_memory as u64,
                });
            }
            Err(_) => false,
        };
        Ok(*self.from_cie.get_or_init(|| has))
    }

    /// The name of the bytes: equal for equal bytes alone.
    pub(crate) fn id(&self) -> ProfileId {
        self.id
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Why the engine does not process an ICCBased of the profile, by its version and class.
    fn unsupported(&self) -> Option<&'static str> {
        // ICC.1:2022 §7.2.4: the major version is byte 8 of the header.
        if self.bytes.get(8).is_some_and(|&major| major >= 5) {
            return Some("major profile version 5 or later");
        }
        let known = matches!(
            self.profile.class(),
            ifpdf_icc::Class::Input
                | ifpdf_icc::Class::Display
                | ifpdf_icc::Class::Output
                | ifpdf_icc::Class::ColorSpace
        );
        (!known).then_some("profile class outside Table 67")
    }

    /// The data model of a profile (Gray, RGB, CMYK, Lab); the others — CMYK (they do not go into a
    /// target).
    pub(crate) fn model(&self) -> crate::link::Model {
        match self.profile.color_space() {
            ifpdf_icc::ColorSpace::Gray => crate::link::Model::Gray,
            ifpdf_icc::ColorSpace::Rgb => crate::link::Model::Rgb,
            ifpdf_icc::ColorSpace::Lab => crate::link::Model::Lab,
            _ => crate::link::Model::Cmyk,
        }
    }
}

/// The source of the link in `output`.
#[derive(Clone, Debug)]
enum Source {
    Default(LinkKind),
    File(Arc<Loaded>),
}

/// How the components go into lcms.
#[derive(Clone, Debug)]
enum Input {
    /// Clamp to the range, then u = ⌊c·65535⌋ (§5.2 item 1, §4.5).
    Unit(Vec<(f32, f32)>),
    /// The Lab space (§4.3): the ranges of L (of the space [0, 100], narrower where the space is the
    /// `/Alternate` of an ICCBased one: [`clamp_first`]), a and b; a white point that is not D50 by the standard
    /// — adaptation to D50 before the lcms input, `None` — the values as Lab D50. The white point is in
    /// a `Box`: a record of the converter cache is 32 bytes, not 120 (`LabWhite` is 96).
    ///
    Lab([(f32, f32); 3], Option<Box<LabWhite>>),
    /// ICCBased with a Lab profile (L4): input §4.3 with the fixed Lab range of the profile, also
    /// as an alternate or an Indexed base. The `/Range` of the space as given (the Lab range when
    /// absent), only for the note of a `/Range` that does not match the profile
    /// ([`Converter::lab_range_note`]).
    LabProfile([(f32, f32); 3]),
}

/// The path to u′.
#[derive(Clone, Debug)]
enum Way {
    /// The gray curve §4.4.
    Gray,
    /// ICCBased byte-for-byte equal to `gray`: with Relative — the gray curve §4.4, with other
    /// intents — as the link of the page gray decides ([`GrayWay`]).
    ///
    GrayProfile,
    /// The gray curve §4.4 without the page link: the equivalent of a spot colourant whose
    /// registration found the curve ([`GrayWay`]).
    Curve,
    /// The profile is byte-for-byte equal to `output` (§4.1). `by_bytes`: that of an ICCBased of the
    /// file, which another output profile gives a link; else DeviceCMYK's, which stays the output's
    /// own.
    Identity { by_bytes: bool },
    Link {
        source: Source,
        model: Model,
        /// Index: `intent_index * 3 + bpc_index` of the link mode.
        links: [Option<Arc<Held>>; 12],
    },
}

/// The default gray link with an intent other than Relative. In gs it is one per source `gray`,
/// output and intent and lives in the link cache: the first event of the page with this intent
/// builds it, and from then on it is shared by DeviceGray (the base of Indexed and the alternate
/// too), by ICCBased equal to `gray`, and by the equivalent of a spot colourant with such an
/// alternate. Drawing DeviceGray builds the curve K §4.4, drawing ICCBased equal to `gray`, and
/// the equivalent at registration — the link `gray` → `output`. With Relative — the curve for all.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GrayWay {
    Curve,
    Link,
}

/// The family for overprint (§6.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Family {
    /// DeviceGray: C, M, Y, K.
    Gray,
    /// CMYK; `equal` — 'the profile is equal' (OPM 1 looks at the components); `device` — the space
    /// DeviceCMYK (not ICCBased): in a DeviceGray group it goes by ISO 32000-2 §10.4.2.3.
    ///
    Cmyk { equal: bool, device: bool },
    /// RGB, Lab, CalRGB, CalGray, ICCBased not CMYK: C, M, Y, K.
    Other,
}

#[derive(Clone, Debug)]
struct Leaf {
    family: Family,
    way: Way,
    input: Input,
    /// 1, 3 or 4, in the padding of the flags: a record of the cache is no larger for the range of L*
    /// in [`Input::Lab`].
    channels: u8,
    /// The same leaf by the gs rule of the kind (Ts2, Ts3) — only for counting the kind
    /// ([`Converter::mark_twin`]); with the kind in the set — `None`.
    gs: Option<Box<Twin>>,
    /// DeviceGray, DeviceRGB or DeviceCMYK (CalCMYK too), not an ICCBased with recipe bytes:
    /// the object of ISO 32000-2 §11.7.2 (a), (b) in a CIE-based group.
    device: bool,
    /// The range of the input clamps the samples of an image too: that of an ICCBased space whose
    /// `/Alternate`, not a Device space, stands in for the profile. Else it clamps colours alone
    /// ([`Converter::sample`]).
    bound: bool,
    /// The leaf of a default colour space that replaced a Device space in a soft mask: it goes
    /// into the mask by its own profile, any other by its number of components ([`mask_model`]).
    /// The bits are the intents whose link was not built: their colours go by the number of
    /// components too (D5).
    replaced: Option<u8>,
}

impl Leaf {
    fn channels(&self) -> usize {
        usize::from(self.channels)
    }
}

/// The twin of a leaf by the gs rule of the kind and the bits of the kind mark at 8 and 16 bits.
#[derive(Clone, Debug)]
struct Twin {
    marks: [u16; 2],
    leaf: Leaf,
}

/// The link source of a leaf for the group targets and the mask.
#[derive(Clone, Debug)]
enum From {
    Own(Own),
    File(Arc<Loaded>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Dest {
    Plane(usize),
    /// A prefix name `None` (§1.3): does not write.
    Nowhere,
    /// A spot colourant beyond the capacity: does not write.
    Dropped,
}

#[derive(Clone, Debug)]
struct Direct {
    /// The ICCBased `/Range` this space is the `/Alternate` of (ISO 32000-2 Table
    /// 65): components are clamped to it first; empty — no clamp.
    first: Vec<(f32, f32)>,
    targets: Vec<Dest>,
    /// The link §2.4; `None` — identity.
    process: Option<Leaf>,
    function: Arc<Function>,
    /// NChannel with colourants that are not on the device.
    mix: Option<Box<Mix>>,
}

/// NChannel mixing by components (ISO 32000-1 §8.6.6.5 'evaluated individually', 'custom
/// blending'): a colourant that is not on the device — through its own `/Colorants` entry
/// (Separation with an alternate DeviceCMYK), the process components — directly; for each process
/// one c = 1 − (1 − c₁)(1 − c₂) (the Harlequin model, 'multiply blend'); the result is a CMYK leaf
/// through the path C, as the alternate DeviceCMYK. A colourant whose entry has another alternate
/// goes through it to the target, where its values are mixed in ([`blend_target`]).
///
#[derive(Clone, Debug)]
struct Mix {
    /// (the component number, the function of the `/Colorants` entry).
    functions: Vec<(usize, Arc<Function>)>,
    leaf: Leaf,
    /// (the component number, the function of the `/Colorants` entry, the leaf of its alternate).
    own: Vec<(usize, Arc<Function>, Leaf)>,
}

#[derive(Clone, Debug)]
struct Alternate {
    /// The ICCBased `/Range` this space is the `/Alternate` of (ISO 32000-2 Table
    /// 65): components are clamped to it first; empty — no clamp.
    first: Vec<(f32, f32)>,
    function: Arc<Function>,
    leaf: Leaf,
    /// A process colourant in a CMYK group is not an output one: through the alternate by the
    /// standard, gs writes it to the channel of the group — the record [`BY_STANDARD`] when
    /// drawing.
    standard: bool,
}

#[derive(Clone, Debug)]
struct Indexed {
    /// The ICCBased `/Range` this space is the `/Alternate` of (ISO 32000-2 Table
    /// 65): components are clamped to it first; empty — no clamp.
    first: Vec<(f32, f32)>,
    base: Prepared,
    hival: u8,
    width: usize,
    table: Vec<u8>,
}

/// What to do in 'draft' on a gs complaint (R11).
#[derive(Clone, Debug)]
enum Fallback {
    /// Drawing is skipped, the line `render.draft` (an error creating the function, question 5).
    Skip,
    /// Draw this space.
    Space(Box<Prepared>),
}

/// The refusal of an ICCBased space whose `/N` disagrees with its profile, and of one read with the
/// profile's count whose profile is not processed.
const N_NOT_PROFILE: &str = "ICCBased: /N is not equal to the number of profile channels";

/// The refusal of an image in an ICCBased space whose profile is not processed and whose
/// `/Alternate` does not parse.
const IMAGE_DROPPED_UNPROCESSED: &str =
    "ICCBased image: profile not processed and /Alternate does not parse: the image is not drawn";

/// The prepared space.
#[derive(Clone, Debug)]
enum Prepared {
    Nothing,
    All,
    Dropped,
    Leaf(Leaf),
    Indexed(Box<Indexed>),
    Direct(Box<Direct>),
    Alternate(Box<Alternate>),
    Refused {
        kind: String,
        fallback: Fallback,
    },
    Unready(&'static str),
    /// Broken input: the object is not drawn, the rest of the page is; the `pdf.content` note
    /// names the clause.
    Broken(&'static str),
}

/// The last result of the space: the key is the components, intent, OPM, flag (R7, D9).
#[derive(Clone, Debug)]
struct Last {
    components: Vec<u32>,
    intent: Intent,
    mode: u8,
    flag: bool,
    /// Paint colour ([`Converter::paint`]): the own keep-black modes correct it, so a record of
    /// another kind does not match.
    paint: bool,
    /// `/UseBlackPtComp` of the computation: another key, another link.
    black_point: ifpdf_content::BlackPoint,
    painted: Painted,
    ink: Ink,
    /// OPM 1 was in effect.
    opm1: bool,
    /// Marks Ts1 of the computation ([`MARK_EXACT`], [`MARK_FIRST`]): a repeat from the record is
    /// the same colour event.
    gray_mark: u16,
    /// A marked use ([`Converter::padded`]): a short Indexed table is zero-padded, not refused.
    padded: bool,
    /// The values are the 16-bit transform output u′ ([`Converter::image_exact`]).
    exact: bool,
    /// A shading colour ([`Converter::shade_raw`]).
    shade_raw: bool,
    /// An image sample ([`Converter::sample`]).
    sample: bool,
    /// The components are those of an entry ([`Converter::entry`]), not an index.
    entry: bool,
}

struct Slot {
    /// Keeps the space alive: the address is the key of the record.
    space: Arc<ColorSpace>,
    prepared: Prepared,
    last: Option<Last>,
    /// Cached per-space answer of [`Converter::tint_safe`]: populated lazily on first query.
    tint_safe: Cell<Option<bool>>,
}

impl Slot {
    /// The memory estimate of the record without its last result: with the profile bytes the space
    /// owns ([`held_bytes`]), as the record keeps the space alive.
    fn memory(&self) -> usize {
        std::mem::size_of::<Slot>() + self.prepared.memory() + held_bytes(&self.space)
    }
}

enum Cached {
    Space(Box<Slot>),
    Function(Result<Arc<Function>, Broken>),
    Profile(Result<Arc<Loaded>, &'static str>),
    /// The file link by the profile's digest: weak — shared by the leaves with the same bytes while at
    /// least one holds it. The record points at the render-local wrapper, never at a link of a
    /// [`LinkTable`]: the table does not keep it alive.
    Link(Weak<Held>),
    /// The group target link with the file profile: holds the cache record.
    Strong(Arc<Held>),
    /// A registered space ([`Key::Registered`]): it keeps the address of the key in use.
    Registered(Arc<ColorSpace>),
}

/// A file link as a leaf and the weak cache record hold it: a render-local `Arc` around a link
/// that a [`LinkTable`] may share with other converters. So a weak record lives exactly as long
/// as the leaves of this converter that hold it, with or without a table. The alignment, a
/// cache line of 128 bytes, keeps the counts of wrappers made one after another on lines of
/// their own: the forks of the workers count at every colour.
#[repr(align(128))]
struct Held(Arc<Transform>);

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::ops::Deref for Held {
    type Target = Transform;
    fn deref(&self) -> &Transform {
        &self.0
    }
}

/// A link that a [`LinkTable`] shares between converters: an ICC link a converter built. Opaque:
/// only a converter reads it.
#[derive(Clone)]
pub struct SharedLink(Arc<Transform>);

impl std::fmt::Debug for SharedLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SharedLink").finish()
    }
}

/// The key of a link in a [`LinkTable`]: the index of the converter's active output set (the object
/// kinds that [`Options::overrides`] gives another output profile, black point compensation or
/// black mode) and the converter's own link key (the profile's digest, the link code of intent,
/// black mode and black point mode, the model code). The configuration (the [`Options`] the
/// converter is built with) is not in it: a table serves one configuration. A page composed under a
/// proof profile ([`Converter::compose_under_proof`]) counts its sets from `COMPOSED_SETS`, so that
/// it shares no link with a page that is not.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LinkKey {
    set: usize,
    key: Key,
}

/// The number in a [`LinkKey`] of set 0 of a page composed under a proof profile: above every set of
/// another page (set 0, the proof's and one per object kind).
const COMPOSED_SETS: usize = 8;

/// Where a converter takes and puts the links it builds: one store per converter
/// configuration. The converter asks it only where it would build a link, after its own cache
/// missed and after the `links` count and the profile loads; a link it gets replaces the build
/// alone. A refused or failed build puts nothing.
pub trait LinkStore: Send + Sync {
    /// The link of `key`, if the store holds it (a hit).
    fn get(&self, key: &LinkKey) -> Option<SharedLink>;
    /// A link just built, with the bytes of its transform ([`ifpdf_icc::Transform::memory`]).
    fn put(&self, key: LinkKey, link: SharedLink, bytes: u64);
}

/// A shareable link table: a handle to a [`LinkStore`] that [`Converter::with_table`] takes. A
/// clone shares the store.
#[derive(Clone)]
pub struct LinkTable(Arc<dyn LinkStore>);

impl LinkTable {
    pub fn new(store: Arc<dyn LinkStore>) -> LinkTable {
        LinkTable(store)
    }

    /// The shared link of `key`, else `build`'s, put into the store after a successful build.
    fn link(
        &self,
        key: LinkKey,
        build: impl FnOnce() -> Result<Transform, ifpdf_icc::Error>,
    ) -> Result<Arc<Transform>, ifpdf_icc::Error> {
        if let Some(SharedLink(link)) = self.0.get(&key) {
            return Ok(link);
        }
        let link = Arc::new(build()?);
        let bytes = link.memory() as u64;
        self.0.put(key, SharedLink(link.clone()), bytes);
        Ok(link)
    }
}

impl std::fmt::Debug for LinkTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LinkTable").finish()
    }
}

/// How the components go into the leaf.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    /// The colour of the space (path K).
    Normal,
    /// The Indexed base: c = f32(b/255), u = ⌊c·65535⌋ (§4.7, L2), path C.
    Indexed,
    /// The alternate: clamp to the range of the alternate, Lab — §2.3 item 3 (L1), path C.
    Alternate,
}

/// The colour conversion of a page: the caches and the work count. `Send`, not `Sync`.
pub struct Converter<'d> {
    /// The document spaces are prepared from; `None` in an [`fork::ImageFork`], which prepares nothing.
    doc: Option<&'d Document>,
    /// [`Document::gs_stop`] of the document.
    gs_stop: bool,
    profiles: Arc<Profiles>,
    limits: Limits,
    draft: bool,
    reading: Reading,
    /// [`Options::icc_cmyk`].
    icc_cmyk: crate::IccCmyk,
    /// Black point compensation of the option ([`Options::bpc`]).
    bpc: bool,
    /// Kind C12 in [`Options::color_gs`]: the lcms flag replaces the ISO 18619 mode.
    bpc_lcms: bool,
    /// `/UseBlackPtComp` of the current colour event ([`Converter::set_black_point`]).
    black_point: ifpdf_content::BlackPoint,
    /// The black mode of the CMYK links of the object colour ([`Options::keep_black`]; the link
    /// mode).
    keep: KeepCmyk,
    /// All keep-black fields ([`Options::keep_black`]): own correction and grey replacement.
    black: KeepBlack,
    /// A paint colour is being computed and an own mode can correct it
    /// ([`Converter::keep_fix`]); set only for the duration of [`Converter::compute`].
    paint: bool,
    /// A fill or stroke colour is being computed ([`Converter::paint_exact`]), not an image's or
    /// a shading's: the stop variant keeps a tint fault's refusal there.
    filling: bool,
    /// A tint function faulted in evaluation and the colour was left out
    /// ([`Converter::take_tint_fault`]): an image takes it to leave itself out whole.
    tint_fault: bool,
    /// Of a fork that takes tint functions ([`Converter::shade_fork`]): the quirks of the function
    /// calls of the colour in hand, for the converter the fork is of, which gives their notes.
    told: Option<Vec<Quirks>>,
    planes: Planes,
    work: Work,
    ops_left: u64,
    spent: Spent,
    notes: Collector,
    cache: Cache<Cached>,
    /// The gray link of the page by intent ([`GrayWay`]; the index is `intent_index`).
    gray: [Option<GrayWay>; 4],
    /// The spot colourants whose registration has already passed ([`Converter::register`]).
    registered: Vec<bool>,
    /// The gray link in effect at the registration of a spot colourant with an alternate gray: the
    /// equivalent goes by it (plane → way).
    spot_gray: BTreeMap<usize, GrayWay>,
    /// Working buffers: drawing and conversion without allocations per call (R2, D13).
    ///
    scratch: Scratch,
    /// The conversion target; by default, the plates.
    target: Target,
    /// The top buffer space when it is the device's (the plates or the device buffer) and
    /// has CIE-based ancestors (ISO 32000-2 §11.7.2 (b)): [`Converter::set_near`].
    planes_near: Option<GroupSpace>,
    /// The last drawing went under an effective OPM 1 (§6.2).
    opm1: bool,
    /// The marking bytes for the monotonicity of the shading functions over a page
    /// ([`Converter::monotonic`]).
    marks: usize,
    /// The gs rule of kind Ts1 (`gray_curve`): the K curve, the link of the 'first event',
    /// ICCBased with the `gray` bytes as DeviceGray, the DeviceGray group buffer by the sGrey
    /// link, DeviceCMYK into a DeviceGray group by a link.
    gray_curve: bool,
    /// The marks of kinds (Ts1, Ts2, Ts3) of the current computation and of the current colour
    /// event ([`Converter::event`]).
    gray_mark: u16,
    gray_pending: u16,
    /// The record of the space held by a row of [`Converter::convert_shade_row`] or of image
    /// samples ([`Converter::image_row_begin`]).
    held_row: Option<HeldRow>,
    /// A row of image samples is open ([`Converter::image_row_begin`]).
    image_row: bool,
    /// Whether the profile of an ICCBased space whose `/Alternate` was dropped is not processed,
    /// by profile object: an image there is not drawn.
    undrawn: BTreeMap<ObjId, bool>,
    /// An event of kind Ts5 in the current colour event ([`Converter::names_event`]).
    names_pending: bool,
    /// The current use is marked by the interpreter ([`Color::short_table`], the image's mark):
    /// a short Indexed table is read with the missing bytes as 0, as gs reads it, with no note
    /// of its own (the interpreter wrote the drawn one). Unmarked, it refuses.
    padded: bool,
    /// The colour is of a default colour space that replaced a Device space in a soft mask
    /// ([`Color::default_for_mask`], the marks of an image, a pattern and `sh`). Acts under a
    /// target in a mask alone ([`Converter::replaced`]).
    default_mark: bool,
    /// Inside [`Converter::convert_shade`]: an ICCBased value inside [0, 1] goes to the profile
    /// as it is, not clamped into a `/Range` that does not cover [0, 1]. The render has already
    /// clamped every other shading colour into the space; a raw Indexed entry b/255 gs does not
    /// clamp. Nor does a reversed `/Range` pair of an ICCBased or Lab space clamp: the value
    /// goes on to the bound of the encoding.
    ///
    shade_raw: bool,
    /// An image sample is being computed ([`Converter::image`], [`Converter::convert_sample`]), not
    /// a colour: the `/Range` of an ICCBased space clamps it only where [`Leaf::bound`] says so.
    ///
    sample: bool,
    /// The components in hand are those of an entry of the Indexed space asked for
    /// ([`Converter::image_entry`]), not an index. Taken by that space: an Indexed space inside its
    /// base reads an index again.
    entry: bool,
    /// [`Converter::image_exact`] is running: the leaf values are the 16-bit transform output u′,
    /// kept in `exact_out` by the leaf and returned by [`Converter::values`] and
    /// [`Converter::leaf_values`] after the marks, which see the values of the path.
    exact: bool,
    exact_out: Option<[u16; 4]>,
    /// Depth of the `/Alternate` chain of not processed ICCBased profiles: ≤ 8, then
    /// Device by `/N`.
    icc_depth: u8,
    /// The gs rule of kind Ts2 (`lab_d50`): Lab is always relative to D50.
    lab_d50: bool,
    /// The gs rule of kind Ts3 (`cal_gs`): the Cal profile by the former rule
    /// ([`cal_profile_gs`]).
    cal_gs: bool,
    /// The twin by the gs rule is being computed ([`Converter::mark_twin`]): there are no notes.
    twin: bool,
    /// The device model: CMYK is the plates; RGB or gray is the RGB or gray device: the
    /// 'plates' target is the device buffer ([`Converter::set_target`]).
    device: crate::link::Model,
    /// Colour keys of the run ([`Options::overrides`]).
    overrides: Option<Arc<Overrides>>,
    /// The kind of the object being painted ([`Converter::set_kind`]).
    kind: Option<Kind>,
    /// What an object kind changes besides the intent, one [`Set`] per different
    /// combination; 0 — page-wide. Empty when no kind changes any of it. The fields of the
    /// active set live in the converter itself (`profiles`, `bpc`, `keep`, `cache`,
    /// `gray`), its place here holds the spare values.
    sets: Vec<Set>,
    /// The active set.
    active: usize,
    /// The set of each kind, at [`Kind::index`].
    kind_set: [usize; 3],
    /// The set of an object's colour painted with no kind: 0, or the set with the proof
    /// profile ([`Overrides::proof`]).
    object_set: usize,
    /// The page is composed under a proof profile that is not the output profile
    /// ([`Converter::compose_under_proof`]).
    composed: Option<Arc<Composed>>,
    /// The number of set 0 in a [`LinkKey`]: 0 or [`COMPOSED_SETS`].
    first_set: usize,
    /// The shared link table: asked at a link build only.
    table: Option<LinkTable>,
    /// [`Converter::output_dependence`]: only added to, for the whole life of the converter.
    dependence: OutputDependence,
    /// The last link of [`Converter::target_link`] that every converter of the set shares, in a
    /// wrapper of this one: a colour clones what it converts by, and the count of the shared link
    /// would go from core to core at every colour of every worker.
    shared: Option<(OwnLink, Arc<Held>)>,
}

/// A link between the profiles of the set or of the masks (`true`): the set, the source, the
/// destination, the intent, the compensation mode and the black mode.
type OwnLink = (
    (usize, bool),
    (Own, Own),
    Intent,
    ifpdf_icc::BpcMode,
    KeepCmyk,
);

/// The state of the converter that the output profile, black point compensation and black mode of
/// an object kind change: the profiles, the two flags, and everything prepared or computed with
/// them — the cache (prepared spaces with their links and "last result" records, links of file
/// profiles) and the gray links.
struct Set {
    profiles: Arc<Profiles>,
    bpc: bool,
    /// The link mode of the black mode ([`KeepCmyk::link`]).
    keep: KeepCmyk,
    /// The black mode itself: an own mode corrects the paint colour of the objects of the set
    /// ([`Converter::keep_fix`]) and links as `Off`.
    own: KeepCmyk,
    cache: Cache<Cached>,
    gray: [Option<GrayWay>; 4],
}

/// A page composed under the proof profile R: R is the output profile of every set an object
/// is painted by, and the finished page goes R → D, D being the output profile.
struct Composed {
    /// The profiles of the page with the output profile D and the proof profile R: the return leg.
    proofed: Arc<Profiles>,
    /// The name of R.
    proof: ProfileId,
    /// The space of the page without a `/CS` of its own: R.
    space: GroupSpace,
    /// The set with the output profile D and no proof: the CMYK equivalents of the spot plates.
    /// The number after it in a [`LinkKey`] is that of the return leg.
    plates: usize,
}

/// The record of a space held out of the cache between the colours of a row.
struct HeldRow {
    /// The address of the space.
    id: usize,
    /// [`Converter::replaced`] of the record.
    replaced: bool,
    key: Key,
    slot: Box<Slot>,
    /// The memory of the last put of the record.
    memory: usize,
    /// The cache total after the record was taken back.
    total: usize,
}

/// Working buffers of [`Converter`]: taken for the duration of a call (`std::mem::take`) and
/// returned; a nested call gets an empty buffer.
#[derive(Default)]
struct Scratch {
    /// The components of the event colour in float.
    components: Vec<f32>,
    /// Tones and outputs of the alternate function.
    tones: Vec<f32>,
    outputs: Vec<f32>,
    /// The components of an Indexed record.
    entry: Vec<f32>,
    /// Planes already written directly by a DeviceN component (bits).
    written: Vec<u64>,
    /// Values of [`Converter::convert`].
    ink: Ink,
}

const _: fn() = || {
    fn movable<T: Send>() {}
    movable::<Converter<'_>>();
};

/// The intent of the state (§4.1); an unknown one has already been replaced by the interpreter with
/// Relative.
pub fn intent_of(name: &Name) -> Intent {
    match name.as_bytes() {
        b"Perceptual" => Intent::Perceptual,
        b"Saturation" => Intent::Saturation,
        b"AbsoluteColorimetric" => Intent::AbsoluteColorimetric,
        _ => Intent::RelativeColorimetric,
    }
}

fn intent_index(intent: Intent) -> usize {
    match intent {
        Intent::Perceptual => 0,
        Intent::RelativeColorimetric => 1,
        Intent::Saturation => 2,
        Intent::AbsoluteColorimetric => 3,
    }
}

/// Intent byte of the cache link keys (`Key::Link`, `Key::TargetLink`): the intent and the black
/// mode. The link mode changes within one `Converter`: it is `Off` for a group buffer and for a
/// leaf in a mask. The black point compensation mode changes within a page too
/// (`/UseBlackPtComp`).
fn link_code(intent: Intent, keep: KeepCmyk, mode: ifpdf_icc::BpcMode) -> u8 {
    ((keep.code() * 4 + intent_index(intent)) * 3 + crate::profiles::bpc_index(mode)) as u8
}

/// Slot of a leaf link ([`GrayWay::Link`]): intent and black point compensation mode.
fn leaf_slot(intent: Intent, mode: ifpdf_icc::BpcMode) -> usize {
    intent_index(intent) * 3 + crate::profiles::bpc_index(mode)
}

fn model_code(model: Model) -> u8 {
    match model {
        Model::Gray => 0,
        Model::Rgb => 1,
        Model::Cmyk => 2,
        Model::Lab => 3,
    }
}

/// The profile of the set by the kind of the group space (not the file); for the service space of
/// the mask — the profile of the same model (as the link source of the mask it is service again,
/// [`mask_model`]).
fn own_of(kind: &SpaceKind) -> Own {
    match kind {
        SpaceKind::Gray | SpaceKind::Mask(crate::link::Model::Gray) => Own::Gray,
        SpaceKind::Rgb | SpaceKind::Mask(crate::link::Model::Rgb) => Own::Rgb,
        SpaceKind::Cmyk => Own::Cmyk,
        SpaceKind::Mask(crate::link::Model::Cmyk) => Own::Cmyk,
        SpaceKind::Mask(crate::link::Model::Lab) => Own::Lab,
        SpaceKind::Output(_) | SpaceKind::File(_) => Own::Output,
    }
}

fn icc_model(model: crate::link::Model) -> Model {
    match model {
        crate::link::Model::Gray => Model::Gray,
        crate::link::Model::Rgb => Model::Rgb,
        crate::link::Model::Cmyk => Model::Cmyk,
        crate::link::Model::Lab => Model::Lab,
    }
}

/// Key of the space of a group.
fn space_key(group: &GroupSpace) -> TargetKey {
    TargetKey::Space(
        kind_key(&group.kind),
        group.cie,
        group
            .near
            .each_ref()
            .map(|near| near.as_ref().map(kind_key)),
    )
}

/// Key of a space kind: the kind or the profile.
fn kind_key(kind: &SpaceKind) -> KindKey {
    let code = |model: &crate::link::Model| match model {
        crate::link::Model::Gray | crate::link::Model::Lab => 0,
        crate::link::Model::Rgb => 1,
        crate::link::Model::Cmyk => 2,
    };
    match kind {
        SpaceKind::Gray => KindKey::Gray,
        SpaceKind::Rgb => KindKey::Rgb,
        SpaceKind::Cmyk => KindKey::Cmyk,
        SpaceKind::Output(model) => KindKey::Output(code(model)),
        SpaceKind::File(loaded) => KindKey::File(loaded.id),
        SpaceKind::Mask(model) => KindKey::Mask(code(model)),
    }
}

/// A process colourant: the exact name (K1).
fn process_plane(name: &[u8]) -> Option<usize> {
    match name {
        b"Cyan" => Some(0),
        b"Magenta" => Some(1),
        b"Yellow" => Some(2),
        b"Black" => Some(3),
        _ => None,
    }
}

/// Tint in [0, 1] (§2.1, §2.2); NaN — 0.
fn tone(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

/// `/WhitePoint` and `/BlackPoint` of CalRGB and CalGray ([`Converter::cal_points`]).
type CalPoints = ([f32; 3], [f32; 3]);

/// A CalRGB or CalGray dictionary read by [`Converter::cal_points`]: the points, and for a CalRGB
/// `/Gamma` and `/Matrix` as read (`None`: absent or not an array of numbers), checked.
struct CalRead {
    points: CalPoints,
    gamma: Option<Vec<f32>>,
    matrix: Option<Vec<f32>>,
}

fn node_of(src: &Src) -> Node {
    match src {
        Src::Value(value) => Node::Value(value.clone()),
        Src::Inline(object) => Node::Object(object.clone()),
    }
}

/// The memory of a leaf: the file links it holds. The default links are shared by the process and
/// do not enter the page memory (R7); a file link cache record holds it weakly, so the link is
/// counted once — at the holder. The Lab white point in a `Box` is also the memory of a leaf.
///
fn leaf_memory(leaf: &Leaf) -> usize {
    let twin = leaf.gs.as_ref().map_or(0, |twin| {
        std::mem::size_of::<Twin>() + leaf_memory(&twin.leaf)
    });
    let white = match &leaf.input {
        Input::Lab(_, Some(_)) => std::mem::size_of::<LabWhite>(),
        _ => 0,
    };
    twin + white
        + match &leaf.way {
            Way::Link {
                source: Source::File(_),
                links,
                ..
            } => links
                .iter()
                .flatten()
                .map(|link| link.memory() + std::mem::size_of::<Transform>())
                .sum::<usize>(),
            _ => 0,
        }
}

/// The profile of a leaf as the link source of a group target.
fn leaf_from(leaf: &Leaf) -> From {
    match &leaf.way {
        Way::Gray | Way::GrayProfile | Way::Curve => From::Own(Own::Gray),
        Way::Identity { .. } => From::Own(Own::Output),
        Way::Link {
            source: Source::Default(kind),
            ..
        } => From::Own(match kind {
            LinkKind::Rgb => Own::Rgb,
            LinkKind::Cmyk => Own::Cmyk,
            LinkKind::Lab => Own::Lab,
            LinkKind::Gray => Own::Gray,
        }),
        Way::Link {
            source: Source::File(loaded),
            ..
        } => From::File(loaded.clone()),
    }
}

/// Whether the values of a leaf in the output's space go by the output profile: all but
/// DeviceGray by the standard and DeviceCMYK equal to the output.
fn leaf_depends(leaf: &Leaf, gray_curve: bool) -> bool {
    match &leaf.way {
        Way::Gray => gray_curve,
        Way::Identity { by_bytes } => *by_bytes,
        Way::GrayProfile | Way::Curve | Way::Link { .. } => true,
    }
}

/// [`leaf_depends`] of a prepared space: a colourant on its own plate depends only by its process
/// link or by the leaf its inks off the device are mixed into.
fn prepared_depends(prepared: &Prepared, gray_curve: bool) -> bool {
    match prepared {
        Prepared::Leaf(leaf) => leaf_depends(leaf, gray_curve),
        Prepared::Indexed(indexed) => prepared_depends(&indexed.base, gray_curve),
        Prepared::Direct(direct) => {
            direct.process.is_some()
                || (direct.mix.as_ref()).is_some_and(|mix| {
                    leaf_depends(&mix.leaf, gray_curve)
                        || (mix.own.iter()).any(|(_, _, leaf)| leaf_depends(leaf, gray_curve))
                })
        }
        Prepared::Alternate(alternate) => leaf_depends(&alternate.leaf, gray_curve),
        Prepared::Refused {
            fallback: Fallback::Space(space),
            ..
        } => prepared_depends(space, gray_curve),
        Prepared::Refused {
            fallback: Fallback::Skip,
            ..
        }
        | Prepared::Nothing
        | Prepared::All
        | Prepared::Dropped
        | Prepared::Unready(_)
        | Prepared::Broken(_) => false,
    }
}

/// The model of a Device leaf by its component count; `None`: not a Device leaf.
fn device_model(leaf: &Leaf) -> Option<crate::link::Model> {
    match leaf.channels() {
        1 => Some(crate::link::Model::Gray),
        3 => Some(crate::link::Model::Rgb),
        4 => Some(crate::link::Model::Cmyk),
        _ => None,
    }
    .filter(|_| leaf.device)
}

/// ISO 32000-2 §11.7.2 (a), (b): a Device object whose component count has a CIE-based space among
/// the group and its ancestors is, for compositing, in the nearest such space: the group's own —
/// identity; an ancestor's — linked from that profile to the group. Other counts and soft masks —
/// `None`: the leaf's own source.
fn near_from(leaf: &Leaf, group: &GroupSpace) -> Option<From> {
    let near = device_model(leaf)
        .filter(|_| !group.is_mask())
        .and_then(|model| group.near(model))?;
    Some(match near {
        SpaceKind::File(loaded) => From::File(loaded.clone()),
        kind => From::Own(own_of(kind)),
    })
}

/// The model of the service mask profile for a source: Device spaces — by their own model,
/// ICCBased — by the number of components (rule 7 of step 3), Lab — the built-in Lab D50.
///
fn mask_model(from: &From) -> crate::link::Model {
    match from {
        From::Own(own) => match own {
            Own::Gray => crate::link::Model::Gray,
            Own::Rgb => crate::link::Model::Rgb,
            Own::Lab => crate::link::Model::Lab,
            Own::Cmyk | Own::Output => crate::link::Model::Cmyk,
        },
        From::File(loaded) => loaded.model(),
    }
}

/// The service mask profile of `model` as a destination of [`Converter::target_link`], with its name.
fn mask_end(model: crate::link::Model) -> Option<&'static (ProfileId, Profile)> {
    crate::mask::profiles().ok()?.end(model)
}

/// The colour of an object of the mask model `model` in a nested mask group of the service RGB
/// where the mask link is not taken (measure `nested_mask_gs`): Lab — its own luminosity, as if
/// the nested group were absent (candidate C): the mask link into the service gray, then the gray
/// → RGB link. Research 38 did not measure Lab in a nested RGB group; a CMYK object there takes
/// the mask link in every position, straight in the mask's gray too, with no ISO 32000-2
/// §10.4.2.5 arm. `u` is the unit input of the leaf; the result is before the path. `None`: the
/// pair goes by the mask link.
///
fn mask_rgb_unlinked(
    model: crate::link::Model,
    u: &[u16],
    intent: Intent,
) -> Option<Result<[u16; 4], &'static str>> {
    use crate::link::Model;
    let mut out = [0u16; 4];
    match model {
        Model::Lab => {
            let Ok(profiles) = crate::mask::profiles() else {
                return Some(Err("mask profiles are not built"));
            };
            let (Ok(to_gray), Ok(to_rgb)) = (
                profiles.link(Model::Lab, Model::Gray, intent),
                profiles.link(Model::Gray, Model::Rgb, intent),
            ) else {
                return Some(Err("mask link is not built"));
            };
            let mut gray = [0u16; 1];
            let rgb = out.get_mut(..3).unwrap_or(&mut []);
            if to_gray.apply(u, &mut gray).is_err() || to_rgb.apply(&gray, rgb).is_err() {
                return Some(Err("colour transform link failed"));
            }
            Some(Ok(out))
        }
        Model::Gray | Model::Rgb | Model::Cmyk => None,
    }
}

/// The source is the same space as the group: the link is identity. In a mask group the source is
/// the service profile of its model.
fn same_space(from: &From, group: &GroupSpace) -> bool {
    match (from, &group.kind) {
        (from, SpaceKind::Mask(model)) => mask_model(from) == *model,
        (From::Own(Own::Gray), SpaceKind::Gray)
        | (From::Own(Own::Rgb), SpaceKind::Rgb)
        | (From::Own(Own::Cmyk), SpaceKind::Cmyk)
        | (From::Own(Own::Output), SpaceKind::Output(_)) => true,
        (From::File(a), SpaceKind::File(b)) => a.id == b.id,
        _ => false,
    }
}

/// A Device space of the family of the RGB or gray device: DeviceRGB on RGB, DeviceGray on gray,
/// and also a source byte-for-byte equal to the device profile — without a link (ISO 32000-2
/// §8.6.4.1, §10.2). DeviceRGB is the default leaf of RGB: ICCBased with the bytes of the RGB
/// profile of the set on such a device is the file profile ([`Converter::icc`]).
///
fn device_direct(leaf: &Leaf, group: &GroupSpace, profiles: &Profiles) -> bool {
    if !group.is_device_additive() {
        return false;
    }
    let model = group.model();
    match &leaf.way {
        Way::Gray => model == crate::link::Model::Gray,
        Way::GrayProfile => {
            model == crate::link::Model::Gray
                && profiles.own_id(Own::Gray) == profiles.own_id(Own::Output)
        }
        Way::Link {
            source: Source::Default(LinkKind::Rgb),
            ..
        } => model == crate::link::Model::Rgb,
        Way::Link {
            source: Source::File(loaded),
            ..
        } => Some(loaded.id) == profiles.own_id(Own::Output),
        _ => false,
    }
}

impl Prepared {
    /// The memory estimate: links, functions and tables (shared `Arc`s — at each holder).
    fn memory(&self) -> usize {
        std::mem::size_of::<Prepared>()
            + match self {
                Prepared::Leaf(leaf) => leaf_memory(leaf),
                Prepared::Indexed(indexed) => indexed.table.capacity() + indexed.base.memory(),
                Prepared::Direct(direct) => {
                    direct.function.memory()
                        + direct.process.as_ref().map_or(0, leaf_memory)
                        + 16 * direct.targets.len()
                        + direct.mix.as_ref().map_or(0, |mix| {
                            let functions = mix.functions.iter().map(|(_, f)| f.memory());
                            let own = mix.own.iter().map(|(_, f, leaf)| {
                                std::mem::size_of::<Leaf>() + f.memory() + leaf_memory(leaf)
                            });
                            functions.chain(own).sum()
                        })
                }
                Prepared::Alternate(alternate) => {
                    alternate.function.memory() + leaf_memory(&alternate.leaf)
                }
                Prepared::Refused {
                    fallback: Fallback::Space(space),
                    ..
                } => space.memory(),
                _ => 0,
            }
    }
}

impl<'d> Converter<'d> {
    pub fn new(
        doc: &'d Document,
        planes: &Planes,
        options: &Options,
    ) -> Result<Converter<'d>, Error> {
        Converter::with_table(doc, planes, options, None)
    }

    /// [`Converter::new`] whose link builds go through `table`: where the converter would build a
    /// file link or a group target link, after its own cache missed, the `links` count and the
    /// profile loads, a link of the table replaces the build; a link it builds goes into the
    /// table. Every count, limit check and record of its own cache stays as without a table. The
    /// table serves one configuration: a caller gives it only to converters of equal `options`.
    pub fn with_table(
        doc: &'d Document,
        planes: &Planes,
        options: &Options,
        table: Option<LinkTable>,
    ) -> Result<Converter<'d>, Error> {
        let device = options.profiles.output_model().map_err(Error::Profile)?;
        let target = if device == crate::link::Model::Cmyk {
            Target::Planes
        } else {
            Target::Process(GroupSpace::device(device))
        };
        let mut converter = Converter {
            doc: Some(doc),
            gs_stop: doc.gs_stop(),
            profiles: options.profiles.clone(),
            limits: options.limits,
            draft: options.draft,
            reading: options.reading,
            icc_cmyk: options.icc_cmyk.clone(),
            bpc: options.bpc,
            bpc_lcms: options.color_gs.has(crate::ColorKind::BpcIso),
            black_point: ifpdf_content::BlackPoint::Default,
            keep: options.keep_black.cmyk.link(),
            black: options.keep_black,
            paint: false,
            filling: false,
            tint_fault: false,
            told: None,
            planes: planes.clone(),
            work: Work::new(options.limits.decoded),
            ops_left: options.limits.function_ops,
            spent: Spent::default(),
            notes: Collector::new(NOTES),
            cache: Cache::new(options.limits.cache),
            gray: [None; 4],
            registered: vec![false; planes.named()],
            spot_gray: BTreeMap::new(),
            scratch: Scratch::default(),
            target,
            planes_near: None,
            opm1: false,
            marks: 0,
            gray_curve: options.color_gs.has(crate::ColorKind::Gray),
            gray_mark: 0,
            gray_pending: 0,
            held_row: None,
            image_row: false,
            undrawn: BTreeMap::new(),
            names_pending: false,
            padded: false,
            default_mark: false,
            shade_raw: false,
            sample: false,
            entry: false,
            exact: false,
            exact_out: None,
            icc_depth: 0,
            lab_d50: options.color_gs.has(crate::ColorKind::LabWhite),
            cal_gs: options.color_gs.has(crate::ColorKind::Cal),
            twin: false,
            device,
            overrides: None,
            kind: None,
            sets: Vec::new(),
            active: 0,
            kind_set: [0; 3],
            object_set: 0,
            composed: None,
            first_set: 0,
            table,
            dependence: OutputDependence::default(),
            shared: None,
        };
        // DeviceGray goes through a link on an RGB or gray device, and a proof profile or the
        // output profile of a kind stays while the output moves.
        let keys = options.overrides.as_ref().is_some_and(|overrides| {
            overrides.proof.is_some()
                || (Kind::ALL.iter()).any(|&kind| overrides.kind(kind).output.is_some())
        });
        if converter.device_additive() || keys {
            converter.mark_plates();
        }
        if let Some(overrides) = &options.overrides {
            converter.set_overrides(overrides)?;
        }
        converter.note_caller_damage(options);
        Ok(converter)
    }

    /// The `render.profile` warnings of the profiles the caller gives: one for each damaged
    /// profile, by the first place that holds its bytes.
    fn note_caller_damage(&mut self, options: &Options) {
        let profiles = &options.profiles;
        let keys = options.overrides.as_deref();
        let kind = |kind| keys.and_then(|keys| keys.kind(kind).output.as_deref());
        let slots = [
            ("output", Some(profiles.output())),
            ("DeviceCMYK", Some(profiles.cmyk())),
            ("DeviceRGB", Some(profiles.rgb())),
            ("DeviceGray", Some(profiles.gray())),
            ("proof", keys.and_then(|keys| keys.proof.as_deref())),
            ("vector output", kind(Kind::Vector)),
            ("text output", kind(Kind::Text)),
            ("image output", kind(Kind::Image)),
        ];
        let mut told: Vec<&[u8]> = Vec::new();
        for (slot, bytes) in slots {
            let Some(bytes) = bytes else { continue };
            let Some(damage) = ifpdf_icc::damage(bytes) else {
                continue;
            };
            if told.contains(&bytes) {
                continue;
            }
            told.push(bytes);
            self.note(
                "render.profile",
                format!(
                    "the {slot} profile is damaged, {damage} (ICC.1:2022, 7.2.2, 7.3.4, 7.3.5): \
                     read without what is missing; colours may come from the table of another \
                     rendering intent"
                ),
            );
        }
    }

    /// The note of a damaged ICCBased profile, where a colour of the file goes through it: lcms2,
    /// as gs, drops what is missing without a message. The colours stay.
    fn note_damage(&mut self, loaded: &Loaded) {
        if let Some(damage) = loaded.damage {
            self.note(
                "pdf.content",
                format!(
                    "ICCBased: damaged profile, {damage} (ICC.1:2022, 7.2.2, 7.3.4, 7.3.5): read \
                     without what is missing; colours may come from the table of another \
                     rendering intent"
                ),
            );
        }
    }

    /// The sets of the kinds of `overrides`. An output profile of a kind must have the
    /// colour model of the output profile. With a proof profile the colour of every object
    /// goes by a set that holds it (item 6); set 0 — registration, group spaces, buffers,
    /// soft masks, equivalents of spot plates — stays without it.
    fn set_overrides(&mut self, overrides: &Arc<Overrides>) -> Result<(), Error> {
        self.overrides = Some(overrides.clone());
        // The black mode of a set is kept whole: its link mode goes to the links, an own mode
        // to the correction of the paint colour.
        let page = self.black.cmyk;
        let mut sets = vec![(self.profiles.clone(), self.bpc, page)];
        let objects = match &overrides.proof {
            Some(proof) => {
                let objects = self.profiles.with_proof(proof);
                objects.proof_profile().map_err(Error::Profile)?;
                sets.push((objects.clone(), self.bpc, page));
                self.object_set = 1;
                objects
            }
            None => self.profiles.clone(),
        };
        for kind in Kind::ALL {
            let color = overrides.kind(kind);
            let profiles = match &color.output {
                Some(bytes) => objects.with_output(bytes),
                None => objects.clone(),
            };
            if profiles.output_model().map_err(Error::Profile)? != self.device {
                return Err(Error::Profile(
                    "the output profile of an object kind has another colour model than the \
                     output profile",
                ));
            }
            let set = (
                profiles,
                color.bpc.unwrap_or(self.bpc),
                color.keep.unwrap_or(page),
            );
            let found = sets
                .iter()
                .position(|s| Arc::ptr_eq(&s.0, &set.0) && s.1 == set.1 && s.2 == set.2);
            let at = match found {
                Some(at) => at,
                None => {
                    sets.push(set);
                    sets.len() - 1
                }
            };
            if let Some(slot) = self.kind_set.get_mut(kind.index()) {
                *slot = at;
            }
        }
        if sets.len() > 1 {
            self.sets = self.spare_sets(sets);
        }
        Ok(())
    }

    /// The sets of these profiles, black point compensations and black modes, with nothing
    /// prepared.
    fn spare_sets(&self, sets: Vec<(Arc<Profiles>, bool, KeepCmyk)>) -> Vec<Set> {
        sets.into_iter()
            .map(|(profiles, bpc, own)| Set {
                profiles,
                bpc,
                keep: own.link(),
                own,
                cache: Cache::new(self.limits.cache),
                gray: [None; 4],
            })
            .collect()
    }

    /// The page goes to the transparency compositor: called before its first conversion. Under a
    /// proof profile R ([`Overrides::proof`]) that is not the output profile D the page is then
    /// composed as on a device whose output profile is R (ISO 32000-2 §11.4.7, NOTE 1): an object
    /// goes to R once, with its own intent, and [`Converter::page_convert`] takes the finished page
    /// from its blending space through R to D. The output profile of an object kind is left out, for
    /// a composed pixel has no kind; the rest of its keys act. With R equal to D the page is the page
    /// without the proof. Without a proof profile, and on an RGB or gray device, nothing changes.
    ///
    ///
    /// Gives the conversion of a page in the space R ([`Converter::output_space`]) to the plates;
    /// `None`: the page is composed in the output's space, as without a proof profile.
    pub fn compose_under_proof(&mut self) -> Result<Option<BufferConvert>, Error> {
        let Some(overrides) = self.overrides.clone() else {
            return Ok(None);
        };
        let Some(proof) = &overrides.proof else {
            return Ok(None);
        };
        if self.device_additive() || self.first_set != 0 {
            return Ok(None);
        }
        self.switch(0);
        self.sets.clear();
        self.kind_set = [0; 3];
        self.object_set = 0;
        self.first_set = COMPOSED_SETS;
        let page = self.profiles.clone();
        if proof[..] == *page.output() {
            let mut plain = (*overrides).clone();
            plain.proof = None;
            self.set_overrides(&Arc::new(plain))?;
            return Ok(None);
        }
        let proofed = page.with_proof(proof);
        let simulated = page.with_output(proof);
        let space = match proofed.proof_profile().map_err(Error::Profile)? {
            Some((_, Model::Cmyk)) | None => GroupSpace::output(),
            Some((_, Model::Rgb)) if proof[..] == *page.rgb() => GroupSpace::of(SpaceKind::Rgb),
            Some((profile, _)) => GroupSpace::of(SpaceKind::File(Arc::new(Loaded::new(
                proof.clone(),
                profile.clone(),
            )))),
        };
        let own = self.black.cmyk;
        let mut sets = vec![(simulated.clone(), self.bpc, own)];
        for kind in Kind::ALL {
            let color = overrides.kind(kind);
            let (bpc, keep) = (color.bpc.unwrap_or(self.bpc), color.keep.unwrap_or(own));
            let found = sets.iter().position(|set| (set.1, set.2) == (bpc, keep));
            let at = found.unwrap_or(sets.len());
            if found.is_none() {
                sets.push((simulated.clone(), bpc, keep));
            }
            if let Some(slot) = self.kind_set.get_mut(kind.index()) {
                *slot = at;
            }
        }
        let plates = sets.len();
        sets.push((page, self.bpc, own));
        self.sets = self.spare_sets(sets);
        self.composed = Some(Arc::new(Composed {
            proof: ProfileId::of(proof),
            proofed,
            space,
            plates,
        }));
        self.profiles = simulated;
        self.cache = Cache::new(self.limits.cache);
        self.gray = [None; 4];
        self.set_target(Target::Planes);
        let back = self.page_convert(&self.output_space())?;
        back.map(Some).map_err(Error::Profile)
    }

    /// The proof profile is the output profile of the active set ([`Converter::compose_under_proof`]).
    fn simulated(&self) -> Option<&Composed> {
        self.composed
            .as_deref()
            .filter(|composed| self.active != composed.plates)
    }

    /// `space` is the space the page has without a `/CS` ([`Converter::output_space`]): the device's,
    /// or, on a page composed under a proof profile, one byte-equal to that profile.
    pub fn is_page_space(&self, space: &GroupSpace) -> bool {
        space.is_output()
            || self
                .composed
                .as_ref()
                .is_some_and(|composed| self.space_id(space) == Some(composed.proof))
    }

    /// The name of the profile of a space outside a soft mask.
    fn space_id(&self, space: &GroupSpace) -> Option<ProfileId> {
        match &space.kind {
            SpaceKind::File(loaded) => Some(loaded.id),
            SpaceKind::Mask(_) => None,
            kind => self.profiles.own_id(own_of(kind)),
        }
    }

    /// The black mode of the link of an object's colour to `group` (`None`: the output) at
    /// `intent`. Under a composed proof the leg to the proof profile takes one at Perceptual and
    /// Saturation alone, as on a page that is not composed.
    fn object_keep(&self, group: Option<&GroupSpace>, intent: Intent) -> KeepCmyk {
        let relative = matches!(
            intent,
            Intent::RelativeColorimetric | Intent::AbsoluteColorimetric
        );
        let proof = group.is_none_or(GroupSpace::is_output) && self.simulated().is_some();
        match relative && proof {
            true => KeepCmyk::Off,
            false => self.keep,
        }
    }

    /// The conversion of the finished page from its blending space `from` to the plates: one link,
    /// RelativeColorimetric, with the black point compensation of [`Options::bpc`] and no black mode.
    /// Under a composed proof it is R → D from the proof profile R, `[P, R, R, D]` from another
    /// profile P, and from DeviceGray K = 1 − g in a CMYK R, then R → D; otherwise
    /// [`Converter::buffer_convert`] into the output.
    pub fn page_convert(
        &mut self,
        from: &GroupSpace,
    ) -> Result<Result<BufferConvert, &'static str>, Error> {
        let output = self.output_space();
        let Some(composed) = self.composed.clone() else {
            return self.buffer_convert(from, &output, Intent::RelativeColorimetric);
        };
        let mode = self.mode_of(
            Intent::RelativeColorimetric,
            ifpdf_content::BlackPoint::Default,
        );
        let proofed = &composed.proofed;
        let gray = matches!(from.kind, SpaceKind::Gray) && output.is_plates() && !self.gray_curve;
        let link = if self.is_page_space(from) || gray {
            proofed.return_link(Return::Proof, mode)
        } else {
            match &from.kind {
                SpaceKind::Gray => proofed.return_link(Return::Gray, mode),
                SpaceKind::Rgb | SpaceKind::Cmyk => {
                    let kind = match &from.kind {
                        SpaceKind::Rgb => LinkKind::Rgb,
                        _ => LinkKind::Cmyk,
                    };
                    proofed.link(kind, Intent::RelativeColorimetric, mode, KeepCmyk::Off)
                }
                SpaceKind::File(loaded) => self.return_chain(&loaded.clone(), &composed, mode)?,
                SpaceKind::Output(_) | SpaceKind::Mask(_) => {
                    Err("the page group space has no return leg")
                }
            }
        };
        let link = match link {
            Ok(link) => link,
            Err(kind) => return Ok(Err(kind)),
        };
        if gray {
            add2(&mut self.spent.gray_exact, [1, 1]);
            add2(&mut self.spent.gray_device, [1, 1]);
        }
        if link.differs_from_lcms() {
            add2(&mut self.spent.bpc_iso, [1, 1]);
        }
        Ok(Ok(BufferConvert {
            link: Some(link),
            gray_k: gray,
            from: from.channels(),
            to: 4,
        }))
    }

    /// The chain `[P, R, R, D]` of a page group with the file profile P.
    fn return_chain(
        &mut self,
        loaded: &Loaded,
        composed: &Composed,
        mode: ifpdf_icc::BpcMode,
    ) -> Result<Result<Arc<Transform>, &'static str>, Error> {
        self.count_link()?;
        let limits = self.icc_limits();
        let proofed = &composed.proofed;
        let output = proofed.output_profile().map_err(Error::Profile)?;
        let Some((proof, proof_model)) = proofed.proof_profile().map_err(Error::Profile)? else {
            return Ok(Err("no proof profile"));
        };
        let model = icc_model(loaded.model());
        let intent = Intent::RelativeColorimetric;
        let build = || {
            crate::keep::proofed(
                &loaded.profile,
                model,
                proof,
                proof_model,
                output,
                proofed.own_model(Own::Output),
                &icc_options(intent, mode != ifpdf_icc::BpcMode::None),
                mode,
                KeepCmyk::Off,
                &limits,
            )
        };
        let built = match &self.table {
            Some(table) => table.link(
                LinkKey {
                    set: self.first_set + composed.plates + 1,
                    key: Key::TargetLink(
                        Some(loaded.id),
                        proofed.own_id(Own::Output),
                        link_code(intent, KeepCmyk::Off, mode),
                        model_code(model),
                    ),
                },
                build,
            ),
            None => build().map(Arc::new),
        };
        match built {
            Ok(link) => Ok(Ok(link)),
            Err(error) if error.kind == ifpdf_icc::ErrorKind::Limit => Err(Error::Limit {
                what: "icc_memory",
                need: self.limits.icc_memory as u64 + 1,
                limit: self.limits.icc_memory as u64,
            }),
            Err(_) => Ok(Err("broken ICC profile of the group: link is not built")),
        }
    }

    /// The kind of the objects painted from now on; `None` — no kind, the page-wide
    /// values. Without [`Options::overrides`] nothing changes.
    pub fn set_kind(&mut self, kind: Option<Kind>) {
        self.kind = kind;
    }

    /// The kind acts at the target: the plates, or a group whose blending space is the
    /// output space. Into a group with its own colour space and into a soft mask the
    /// page-wide values go.
    fn kind_here(&self) -> Option<Kind> {
        self.kind.filter(|_| self.keys_act())
    }

    /// The target is one where the colour keys act (item 5, "Where it acts").
    fn keys_act(&self) -> bool {
        match &self.target {
            Target::Planes => true,
            Target::Process(group) => self.is_page_space(group),
            Target::MaskGray => false,
        }
    }

    /// The intent of an object's colour: of its kind, else of the page-wide key, else the
    /// intent `page` of the page.
    fn object_intent(&self, page: Intent) -> Intent {
        let Some(overrides) = &self.overrides else {
            return page;
        };
        self.kind_here()
            .and_then(|kind| overrides.kind(kind).intent)
            .or(overrides.intent)
            .unwrap_or(page)
    }

    /// The intent of the page-wide key, else the intent `page` of the page.
    fn page_intent(&self, page: Intent) -> Intent {
        self.overrides
            .as_ref()
            .and_then(|overrides| overrides.intent)
            .unwrap_or(page)
    }

    /// Make the set of the object kind active; gives the set to [`Converter::leave`] with.
    /// Only the conversion of an object's colour runs between the two: everything else
    /// (registration, group spaces, buffers, equivalents) sees the page-wide set.
    fn enter(&mut self) -> usize {
        let before = self.active;
        let to = match self.kind_here() {
            Some(kind) => self.kind_set.get(kind.index()).copied().unwrap_or(0),
            None if self.keys_act() => self.object_set,
            None => 0,
        };
        self.switch(to);
        before
    }

    fn leave(&mut self, before: usize) {
        self.switch(before);
    }

    fn switch(&mut self, to: usize) {
        if to == self.active || to >= self.sets.len() {
            return;
        }
        self.swap_set(self.active);
        self.swap_set(to);
        self.active = to;
    }

    /// Exchange the fields of the converter with the place `at` of `sets`.
    fn swap_set(&mut self, at: usize) {
        if let Some(set) = self.sets.get_mut(at) {
            std::mem::swap(&mut self.profiles, &mut set.profiles);
            std::mem::swap(&mut self.bpc, &mut set.bpc);
            std::mem::swap(&mut self.keep, &mut set.keep);
            std::mem::swap(&mut self.black.cmyk, &mut set.own);
            std::mem::swap(&mut self.cache, &mut set.cache);
            std::mem::swap(&mut self.gray, &mut set.gray);
        }
    }

    /// The end of a colour event: the Ts1 marks of the event's computations go into the count, one
    /// per depth; the exact sub-count outranks the 'first event'. The renderer calls it before each
    /// drawing; [`Converter::spent`] also counts a not yet closed event.
    ///
    pub fn event(&mut self) {
        Self::add_marks(&mut self.spent, self.gray_pending);
        self.gray_pending = 0;
        if std::mem::take(&mut self.names_pending) {
            add2(&mut self.spent.names, [1, 1]);
        }
    }

    /// An event of kind Ts5 (ISO 32000-2 §8.6.6.4): drawing with a space that gs reads differently
    /// from the standard. Separation named `""`, `N`, `No`, `Non` when the engine puts it on its
    /// own plate (or drops it beyond the capacity) rather than leads it through the alternate (in a
    /// mask, on an RGB or gray device and with a colourant in `unavailable` the engine and gs have
    /// one path); DeviceN with a component of such a name always (in gs the component is not
    /// drawn). For Indexed, by the base.
    fn names_event(&self, space: &ColorSpace) -> bool {
        // A gs rule: a prefix name of the word `None` is not a colourant.
        let gs_none = |name: &[u8]| !no_ink(name) && name.len() < 4 && b"None".starts_with(name);
        match space {
            ColorSpace::Separation { name, .. } => {
                (gs_none(name.as_bytes())
                    && !self.target.in_mask()
                    && !self.device_additive()
                    && (self.planes.spot(name).is_some() || self.planes.dropped(name)))
                    || (ifpdf_content::process(name.as_bytes()) && self.device_colorant_differs())
            }
            // NChannel with a CMYK `/Process` and a `/Components` name off its place: gs
            // makes the name a spot; outside a mask the engine paints it on the process
            // plane of its place (in a mask both take the alternate).
            ColorSpace::DeviceN { names, process, .. } => {
                names.iter().any(|name| gs_none(name.as_bytes()))
                    || (space.names_by_place() && !self.target.in_mask())
                    || (process.is_empty()
                        && names
                            .iter()
                            .any(|name| ifpdf_content::process(name.as_bytes()))
                        && self.device_colorant_differs())
            }
            ColorSpace::Indexed { base, .. } => self.names_event(base),
            _ => false,
        }
    }

    /// A process name without `/Process` paints a device colorant where gs links it `cmyk` →
    /// `output` (M:506–561, rows p3): `cmyk` ≠ `output`, not in a mask, not on an RGB or gray
    /// device, not in a group with its own space (there both take the alternate, §11.7.3).
    ///
    fn device_colorant_differs(&self) -> bool {
        !self.profiles.cmyk_identity()
            && !self.target.in_mask()
            && !self.device_additive()
            && self.process_by_alternate().is_none()
    }

    /// The marks of an event go to the counts of kinds Ts1, Ts2, Ts3 (one per depth).
    fn add_marks(spent: &mut Spent, mark: u16) {
        let (exact, first) = Self::gray_counts(mark);
        add2(&mut spent.gray_exact, exact);
        add2(&mut spent.gray_first, first);
        for (count, bits) in [
            (&mut spent.gray_device, MARK_EXACT),
            (&mut spent.gray_profile, MARK_PROFILE),
        ] {
            add2(count, bits.map(|bit| u64::from(mark & bit != 0)));
        }
        add2(
            &mut spent.lab_white,
            MARK_LAB.map(|bit| u64::from(mark & bit != 0)),
        );
        add2(
            &mut spent.cal,
            MARK_CAL.map(|bit| u64::from(mark & bit != 0)),
        );
    }

    /// The contribution of the event marks to the Ts1 sub-counts (8 and 16 bits).
    fn gray_counts(mark: u16) -> ([u64; 2], [u64; 2]) {
        let [a, b] = [MARK_EXACT, MARK_PROFILE];
        let exact = [a[0] | b[0], a[1] | b[1]].map(|bits| u64::from(mark & bits != 0));
        let mut first = MARK_FIRST.map(|bit| u64::from(mark & bit != 0));
        for (f, e) in first.iter_mut().zip(exact) {
            *f *= 1 - e;
        }
        (exact, first)
    }

    /// A Ts1 mark of a computation: `standard` and `gs` are the plate values (cv or frac by the path
    /// `path`) by the standard and by the gs rule; a difference at the render depth is the exact
    /// sub-count, otherwise with `first` the 'first event'. With `order`, gs gives `gs` or the value
    /// by the standard depending on the first gray event of the page; the difference goes to the
    /// 'first event', not to the exact one. `kind`: the exact mark, [`MARK_EXACT`] or
    /// [`MARK_PROFILE`].
    fn mark_gray(
        &mut self,
        standard: [u16; 4],
        gs: [u16; 4],
        path: Path,
        first: bool,
        order: bool,
        kind: [u16; 2],
    ) {
        if self.gray_curve {
            return;
        }
        let cv = |v: u16| match path {
            Path::Frac => quant::cv(v),
            _ => v,
        };
        let mut differs = [false; 2];
        for (a, b) in standard.into_iter().zip(gs) {
            let (a, b) = (cv(a), cv(b));
            let [eight, sixteen] = &mut differs;
            *eight |= quant::eight(a) != quant::eight(b);
            *sixteen |= a != b;
        }
        for ((differs, exact), first_bit) in differs.into_iter().zip(kind).zip(MARK_FIRST) {
            if differs && order {
                self.gray_mark |= first_bit;
            } else if differs {
                self.gray_mark |= exact;
            } else if first {
                self.gray_mark |= first_bit;
            }
        }
    }

    /// DeviceGray by the standard (ISO 32000-2 §10.3.2 → §10.4.2.3): C = M = Y = 0, K as for `0 0 0
    /// (1−g) k`: the path `path` from ⌊f32(1 − g)·65535⌋, without a curve and without an intent.
    /// The Ts1 mark is against the gs curve; the 'first event' is with an intent that is not
    /// Relative and a tone that is not 1.
    fn gray_standard(&mut self, components: &[f32], intent: Intent, path: Path) -> [u16; 4] {
        let g = gray_tone(components);
        let standard = [0, 0, 0, path.apply(unit(1.0 - g))];
        let gs = [0, 0, 0, path.apply(quant::gray_v(unit(g), intent))];
        let first = intent != Intent::RelativeColorimetric && g != 1.0;
        self.mark_gray(standard, gs, path, first, false, MARK_EXACT);
        standard
    }

    /// A Ts1 mark for ICCBased with the `gray` bytes (by the standard a link by its own profile,
    /// `standard`): against the gs curve from `u`, a count of its own ([`Spent::gray_profile`]).
    /// With an intent that is not Relative, gs takes the curve only if the first gray event of the
    /// page built it; otherwise the same link as the standard: the difference from the curve is the
    /// 'first event'.
    fn mark_gray_profile(
        &mut self,
        leaf: &Leaf,
        u: u16,
        standard: [u16; 4],
        intent: Intent,
        path: Path,
    ) {
        if self.gray_curve || leaf.channels() != 1 {
            return;
        }
        let Way::Link {
            source: Source::File(loaded),
            ..
        } = &leaf.way
        else {
            return;
        };
        if Some(loaded.id) != self.profiles.own_id(Own::Gray) {
            return;
        }
        let gs = [0, 0, 0, path.apply(quant::gray_v(u, intent))];
        let order = intent != Intent::RelativeColorimetric;
        self.mark_gray(standard, gs, path, false, order, MARK_PROFILE);
    }

    /// `/UseBlackPtComp` of the graphics state of the next colour events (ISO 32000-2
    /// §8.6.5.9): `ON` and `OFF` decide the link mode over [`Options::bpc`]; a buffer of
    /// a group takes the value at its `Do`, the page group `Default`.
    /// [`Converter::paint`] sets it from its state itself.
    pub fn set_black_point(&mut self, key: ifpdf_content::BlackPoint) {
        self.black_point = key;
    }

    /// The link mode of black point compensation at `intent`: `OFF` — none; `ON` — ISO
    /// 18619; no key — by [`Options::bpc`]; kind C12 in the set replaces ISO 18619 by the
    /// lcms flag. At AbsoluteColorimetric lcms2 drops compensation on that step
    /// (`_cmsLinkProfiles`, `vendor/lcms2-2.19.1/src/cmscnvrt.c` lines 1126–1127): the mode
    /// acts only on the return leg of a proof link, which runs at RelativeColorimetric
    /// (`crate::keep::proofed`).
    fn link_mode(&self, intent: Intent) -> ifpdf_icc::BpcMode {
        self.mode_of(intent, self.black_point)
    }

    fn mode_of(&self, _intent: Intent, key: ifpdf_content::BlackPoint) -> ifpdf_icc::BpcMode {
        use ifpdf_content::BlackPoint;
        let on = match key {
            BlackPoint::On => true,
            BlackPoint::Off => false,
            BlackPoint::Default => self.bpc,
        };
        match (on, self.bpc_lcms) {
            (false, _) => ifpdf_icc::BpcMode::None,
            (true, true) => ifpdf_icc::BpcMode::Lcms,
            (true, false) => ifpdf_icc::BpcMode::Iso18619,
        }
    }

    /// C11: one event when the file key gave the link another mode than the option; none at
    /// AbsoluteColorimetric unless the link goes through the proof profile (`proof`: its
    /// RelativeColorimetric return leg takes the mode; the links of groups and buffers never
    /// do).
    fn count_bpc_key(&mut self, intent: Intent, proof: bool) {
        if (intent != Intent::AbsoluteColorimetric || proof)
            && self.link_mode(intent) != self.mode_of(intent, ifpdf_content::BlackPoint::Default)
        {
            add2(&mut self.spent.bpc_key, [1, 1]);
        }
    }

    /// The conversion target: the values of [`Converter::paint`] and [`Converter::image`] are in
    /// the target space. The plates are [`Target::Planes`]; on an RGB or gray device there are no
    /// plates: the 'plates' target is the device buffer ([`Converter::output_space`]).
    ///
    pub fn set_target(&mut self, target: Target) {
        self.target = match target {
            Target::Planes if !self.output_space().is_plates() => Target::Process(
                self.planes_near
                    .clone()
                    .unwrap_or_else(|| self.output_space()),
            ),
            other => other,
        };
    }

    /// The top buffer space `space` of the group stack, before [`Converter::set_target`]
    /// (ISO 32000-2 §11.7.2 (b)): when it is the device's space and has CIE-based ancestors,
    /// a Device object of their component count paints from the nearest one.
    pub fn set_near(&mut self, space: Option<&GroupSpace>) {
        self.planes_near = space
            .filter(|space| space.is_output() && space.near.iter().any(Option::is_some))
            .cloned();
    }

    /// The device space: the plates for CMYK, otherwise the RGB or gray device buffer. On a page
    /// composed under a proof profile, the space of that profile
    /// ([`Converter::compose_under_proof`]).
    pub fn output_space(&self) -> GroupSpace {
        match &self.composed {
            Some(composed) => composed.space.clone(),
            None => GroupSpace::device(self.device),
        }
    }

    /// An RGB or gray device: there are no named colourants, overprint is not executed
    /// (§8.6.7).
    pub fn device_additive(&self) -> bool {
        self.device != crate::link::Model::Cmyk
    }

    /// 8 bits of a target buffer sample from cv: on an RGB or gray device, rounding
    /// ([`quant::device_eight`]) in the device buffer and in a group buffer with its own space
    /// (measurement M20 with a `/DeviceCMYK` group: `cv >> 8` gives G 30, gs and rounding give
    /// 32); in the buffer of an isolated group with `/CS` nested in a soft mask, rounding too; in
    /// the mask's own gray buffer and on the plates, `cv >> 8` ([`quant::eight`]).
    ///
    pub fn eight(&self) -> fn(u16) -> u8 {
        match &self.target {
            Target::Process(group) if group.is_mask() || self.device_additive() => {
                quant::device_eight
            }
            _ => quant::eight,
        }
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The last drawing went under an effective OPM 1: DeviceCMYK (and ICCBased equal to the
    /// output) under the flag at OPM 1 (§6.2, C8, C9).
    pub fn opm1(&self) -> bool {
        self.opm1
    }

    /// A space with Lab data: Lab, or ICCBased of three components whose profile is Lab (a soft
    /// mask group with such a `/CS` is a blending space that ISO 32000-1 §11.3.4 does not allow).
    /// The profile is read by the same path and with the same page limits as for
    /// [`Converter::group_space`]; if the profile is unreadable, `false`.
    pub fn lab_based(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        Ok(match space {
            ColorSpace::Lab(_) => true,
            ColorSpace::IccBased {
                n: 3,
                p: None,
                profile,
                ..
            } => self
                .load_src(profile)?
                .is_ok_and(|loaded| loaded.model() == crate::link::Model::Lab),
            _ => false,
        })
    }

    /// Whether a CalGray or CalRGB `space` is broken input: [`Converter::cal_points`] refuses its
    /// dictionary (ISO 32000-2 Tables 62, 63); `false` for any other space.
    pub fn cal_broken(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        Ok(match space {
            ColorSpace::CalGray(src) | ColorSpace::CalRGB(src) => self
                .cal_read(src, matches!(space, ColorSpace::CalRGB(_)))?
                .is_err(),
            _ => false,
        })
    }

    /// The space of an isolated group by `/CS`: DeviceGray, DeviceRGB, DeviceCMYK are the recipe
    /// profiles; ICCBased is the stream profile (with the page limits); Separation is as DeviceGray
    /// (measurement of step 3, rule 12); CalGray and CalRGB the profile of their dictionary,
    /// CalCMYK as DeviceCMYK. The others are `Ok(Err(kind))`: there is no model.
    ///
    ///
    /// In a soft mask (the target is a mask or a group in it) it is the internal mask profile by
    /// the number of `/CS` components: the space is created with the defaults replaced, ICCBased by
    /// the number of components. Lab and Cal (own profiles) have no model.
    ///
    pub fn group_space(
        &mut self,
        space: &ColorSpace,
    ) -> Result<Result<GroupSpace, &'static str>, Error> {
        self.group_space_with(space, self.gray_curve)
    }

    /// [`Converter::group_space`] by the gs rule of Ts1 (3) with any set of kinds: ICCBased Gray
    /// with the bytes of `Profiles::gray` is `Own::Gray`. For decisions that repeat the behaviour
    /// of gs rather than the standard (the gs overprint space of an image): gs recognizes such a
    /// profile by its bytes also in the engine's standard mode.
    pub fn gs_group_space(
        &mut self,
        space: &ColorSpace,
    ) -> Result<Result<GroupSpace, &'static str>, Error> {
        self.group_space_with(space, true)
    }

    fn group_space_with(
        &mut self,
        space: &ColorSpace,
        gray_bytes: bool,
    ) -> Result<Result<GroupSpace, &'static str>, Error> {
        if self.target.in_mask() {
            use crate::link::Model;
            // CalGray, CalRGB and CalCMYK by their number of components, as ICCBased (a nested
            // isolated group in a soft mask); a broken CalGray or CalRGB dictionary has no
            // space, as outside a mask.
            if let ColorSpace::CalGray(src) | ColorSpace::CalRGB(src) = space
                && let Err(kind) = self.cal_read(src, matches!(space, ColorSpace::CalRGB(_)))?
            {
                return Ok(Err(kind));
            }
            return Ok(match space {
                ColorSpace::DeviceGray | ColorSpace::Separation { .. } | ColorSpace::CalGray(_) => {
                    Ok(GroupSpace::mask(Model::Gray))
                }
                ColorSpace::DeviceRGB | ColorSpace::CalRGB(_) => Ok(GroupSpace::mask(Model::Rgb)),
                ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => {
                    Ok(GroupSpace::mask(Model::Cmyk))
                }
                ColorSpace::IccBased { n: 1, .. } => Ok(GroupSpace::mask(Model::Gray)),
                ColorSpace::IccBased { n: 3, .. } => Ok(GroupSpace::mask(Model::Rgb)),
                ColorSpace::IccBased { n: 4, .. } => Ok(GroupSpace::mask(Model::Cmyk)),
                _ => Err("group space in a soft mask has no model"),
            });
        }
        if self.gray_replaced(space)? {
            return self.group_space_with(&ColorSpace::DeviceGray, gray_bytes);
        }
        if self.cmyk_replaced(space)? {
            return self.group_space_with(&ColorSpace::DeviceCMYK, gray_bytes);
        }
        let device = self.device;
        let own = |own: Own| {
            GroupSpace::of(match own {
                Own::Gray => SpaceKind::Gray,
                Own::Rgb => SpaceKind::Rgb,
                Own::Cmyk => SpaceKind::Cmyk,
                _ => SpaceKind::Output(device),
            })
        };
        // A group in a Device space of the family of the RGB or gray device is a device space,
        // without a link on closing.
        let mut found = match space {
            ColorSpace::DeviceGray | ColorSpace::Separation { .. }
                if device == crate::link::Model::Gray =>
            {
                own(Own::Output)
            }
            ColorSpace::DeviceRGB if device == crate::link::Model::Rgb => own(Own::Output),
            ColorSpace::DeviceGray | ColorSpace::Separation { .. } => own(Own::Gray),
            ColorSpace::DeviceRGB => own(Own::Rgb),
            // CalCMYK is read as DeviceCMYK (ISO 32000-2 §8.6.5.1).
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) if self.profiles.cmyk_identity() => {
                own(Own::Output)
            }
            ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_) => own(Own::Cmyk),
            // A CIE-based group space (ISO 32000-2 §11.6.6, Table 145): the profile of the
            // dictionary, as for its colour ([`Converter::cal`]); a broken one has no space, as
            // before.
            ColorSpace::CalGray(src) | ColorSpace::CalRGB(src) => {
                let rgb = matches!(space, ColorSpace::CalRGB(_));
                let cal = match self.cal_read(src, rgb)? {
                    Ok(cal) => cal,
                    Err(kind) => return Ok(Err(kind)),
                };
                match self.cal_loaded(&cal)? {
                    Ok(loaded) => GroupSpace::of(SpaceKind::File(loaded)),
                    Err(kind) => return Ok(Err(kind)),
                }
            }
            ColorSpace::IccBased { profile, .. } => {
                let Some(value) = profile.value() else {
                    return Ok(Err("ICCBased of the group has no profile stream"));
                };
                let loaded = match self.load_stream(value)? {
                    Ok(loaded) => loaded,
                    Err(kind) => return Ok(Err(kind)),
                };
                // A blending space takes both sides of a profile the engine processes (§8.6.5.5:
                // "shall have both").
                if let Some(kind) = loaded.unsupported() {
                    return Ok(Err(kind));
                }
                let bytes = &loaded.bytes[..];
                if bytes != self.profiles.output() && !loaded.has_from_cie(&self.icc_limits())? {
                    return Ok(Err(NO_FROM_CIE));
                }
                self.note_damage(&loaded);
                match loaded.profile.color_space() {
                    // A profile byte-for-byte equal to the device profile is a device space (for
                    // CMYK — plates, as before).
                    ifpdf_icc::ColorSpace::Gray
                    | ifpdf_icc::ColorSpace::Rgb
                    | ifpdf_icc::ColorSpace::Cmyk
                        if bytes == self.profiles.output() =>
                    {
                        return Ok(Ok(self.output_space()));
                    }
                    // A Device kind by bytes — only by the gs rule Ts1: by the standard — the file
                    // profile.
                    ifpdf_icc::ColorSpace::Gray if bytes == self.profiles.gray() && gray_bytes => {
                        own(Own::Gray)
                    }
                    ifpdf_icc::ColorSpace::Rgb if bytes == self.profiles.rgb() => own(Own::Rgb),
                    ifpdf_icc::ColorSpace::Cmyk if bytes == self.profiles.cmyk() => own(Own::Cmyk),
                    ifpdf_icc::ColorSpace::Gray
                    | ifpdf_icc::ColorSpace::Rgb
                    | ifpdf_icc::ColorSpace::Cmyk => GroupSpace::of(SpaceKind::File(loaded)),
                    _ => {
                        return Ok(Err(
                            "ICCBased of the group: profile is not Gray, RGB or CMYK",
                        ));
                    }
                }
            }
            _ => return Ok(Err("group space has no model")),
        };
        // ISO 32000-2 §11.7.2: an ICCBased `/CS` is a CIE-based blending space; one byte-equal
        // to the output profile stays the output's space, as before. CalGray and CalRGB are
        // CIE-based too (§8.6.5).
        found.cie = matches!(
            space,
            ColorSpace::IccBased { .. } | ColorSpace::CalGray(_) | ColorSpace::CalRGB(_)
        ) && !found.is_output();
        found.device = matches!(
            space,
            ColorSpace::DeviceGray
                | ColorSpace::DeviceRGB
                | ColorSpace::DeviceCMYK
                | ColorSpace::CalCMYK(_)
        );
        Ok(Ok(found))
    }

    /// The space `space` of a group opened under the buffer space `parent` (ISO 32000-2
    /// §11.7.2 (c)): a Device `/CS` with the components of a CIE-based ancestor takes the
    /// nearest such space (counted in [`Spent::group_cie`]); the nearest CIE-based spaces
    /// of the ancestors pass on to the group's objects (§11.7.2 (b)).
    pub fn group_within(&mut self, space: GroupSpace, parent: Option<&GroupSpace>) -> GroupSpace {
        let (space, changed) = space.within(parent);
        if changed {
            add2(&mut self.spent.group_cie, [1, 1]);
        }
        space
    }

    /// The conversion of the group buffer `from` into the parent space `to` (§6.7, §11) with intent
    /// `intent` and BPC [`Options::bpc`]; a link with a file profile goes into the `links` count of
    /// the page. The intent is that of the state at the group's `Do`, the `/Intent` of an image
    /// with `/Matte`, and for a page group Relative (ISO 32000-2 §11.6.6, 'Final compositing');
    /// inside a soft mask (a nested group's buffer into its parent) always Relative with
    /// compensation, as gs. The buffer of the mask itself does not come here and is not converted:
    /// it is the gray of the mask (decision 2026-12-01, a luminosity mask without colour
    /// management).
    pub fn buffer_convert(
        &mut self,
        from: &GroupSpace,
        to: &GroupSpace,
        intent: Intent,
    ) -> Result<Result<BufferConvert, &'static str>, Error> {
        let (a, b) = (from.channels(), to.channels());
        // Inside a soft mask the end link is relative colorimetric with compensation whatever the
        // intent at the `Do` (the exception of 2026-12-01, a luminosity mask without colour
        // management): no `intent_do` event there.
        let in_mask = from.is_mask() || to.is_mask();
        let intent = if in_mask {
            Intent::RelativeColorimetric
        } else {
            intent
        };
        // Under a composed proof one profile is one space, whatever names it.
        let one = self.composed.is_some() && self.is_page_space(from) && self.is_page_space(to);
        if from.same(to) || one {
            return Ok(Ok(BufferConvert {
                link: None,
                gray_k: false,
                from: a,
                to: b,
            }));
        }
        // A DeviceGray buffer into a DeviceCMYK group or into the device CMYK — K = 1 − g by sample
        // (ISO 32000-2 §11.7.2, §10.3.2 → §10.4.2.3); by the gs rule Ts1 — the link sGrey → output.
        // The Ts1 event is one per buffer conversion: the link and the formula coincide only on a
        // white buffer.
        if !self.gray_curve
            && matches!(from.kind, SpaceKind::Gray)
            && matches!(
                to.kind,
                SpaceKind::Output(crate::link::Model::Cmyk) | SpaceKind::Cmyk
            )
        {
            add2(&mut self.spent.gray_exact, [1, 1]);
            add2(&mut self.spent.gray_device, [1, 1]);
            return Ok(Ok(BufferConvert {
                link: None,
                gray_k: true,
                from: a,
                to: b,
            }));
        }
        let src = match &from.kind {
            SpaceKind::File(loaded) => From::File(loaded.clone()),
            kind => From::Own(own_of(kind)),
        };
        // Buffer → parent — without the black mode: in gs there is a chain 'mode before the group,
        // ordinary after'.
        match self.target_link(&src, to, intent, KeepCmyk::Off)? {
            Ok(link) => {
                // Ts4: in gs the buffer is always converted Relative; the event — by the rule.
                if intent != Intent::RelativeColorimetric {
                    add2(&mut self.spent.intent_do, [1, 1]);
                }
                // C12: one event per buffer conversion through an ISO 18619 link that
                // differs from the lcms one.
                if link.differs_from_lcms() {
                    add2(&mut self.spent.bpc_iso, [1, 1]);
                }
                self.count_bpc_key(intent, false);
                Ok(Ok(BufferConvert {
                    link: Some(link.0.clone()),
                    gray_k: false,
                    from: a,
                    to: b,
                }))
            }
            Err(kind) => Ok(Err(kind)),
        }
    }

    /// The link `src` → space `dst` for the targets of groups with the black mode `keep` (the
    /// object colour is the run mode, the buffer is `Off`): between the profiles of the set it is a
    /// constant of the set; with a file profile, the cache and the `links` count of the page. The
    /// internal mask profiles have no mode.
    fn target_link(
        &mut self,
        src: &From,
        dst: &GroupSpace,
        intent: Intent,
        keep: KeepCmyk,
    ) -> Result<Result<Arc<Held>, &'static str>, Error> {
        self.target_link_of(src, dst, intent, keep, false)
    }

    /// [`Converter::target_link`]; `replaced`: into a mask by the profile of `src` itself, not by
    /// the service profile of its model ([`Converter::replaced_link`]).
    fn target_link_of(
        &mut self,
        src: &From,
        dst: &GroupSpace,
        intent: Intent,
        keep: KeepCmyk,
        replaced: bool,
    ) -> Result<Result<Arc<Held>, &'static str>, Error> {
        // A group in a mask: the link of the service profiles (a process constant); identity
        // (one model) is checked by the caller earlier.
        if let SpaceKind::Mask(to) = &dst.kind
            && !replaced
        {
            let from = mask_model(src);
            let ends = (own_of(&SpaceKind::Mask(from)), own_of(&dst.kind));
            return Ok(self.shared_link(true, ends, intent, keep, |_, _| {
                let Ok(profiles) = crate::mask::profiles() else {
                    return Err("mask profiles are not built");
                };
                match profiles.link(from, *to, intent) {
                    Ok(link) => link.transform().ok_or("mask link is the identity"),
                    Err(_) => Err("mask link is not built"),
                }
            }));
        }
        match (src, &dst.kind) {
            (From::Own(own), kind) if !replaced && !matches!(kind, SpaceKind::File(_)) => {
                let ends = (*own, own_of(kind));
                Ok(
                    self.shared_link(false, ends, intent, keep, |profiles, mode| {
                        profiles.group_link(ends.0, ends.1, intent, mode, keep)
                    }),
                )
            }
            _ => {
                let (src_model, src_profile) = match src {
                    // The model of the output profile is the model of the device.
                    From::Own(own) => (
                        self.profiles.own_model(*own),
                        self.profiles.own_profile(*own),
                    ),
                    From::File(loaded) => (icc_model(loaded.model()), Ok(loaded.profile.clone())),
                };
                let (dst_model, dst_profile) = match &dst.kind {
                    SpaceKind::File(loaded) => {
                        (icc_model(loaded.model()), Ok(loaded.profile.clone()))
                    }
                    SpaceKind::Mask(model) => (
                        icc_model(*model),
                        mask_end(*model)
                            .map(|(_, profile)| profile.clone())
                            .ok_or("mask profiles are not built"),
                    ),
                    kind => {
                        let own = own_of(kind);
                        (self.profiles.own_model(own), self.profiles.own_profile(own))
                    }
                };
                let asked = keep;
                let keep = keep.effective(src_model, dst_model);
                let key = self.target_key(src, src_model, dst, intent, keep);
                if let Some(Cached::Strong(link)) = self.cache.get(&key) {
                    return Ok(Ok(link.clone()));
                }
                let (src_profile, dst_profile) = match (src_profile, dst_profile) {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(kind), _) | (_, Err(kind)) => return Ok(Err(kind)),
                };
                self.count_link()?;
                let limits = self.icc_limits();
                let mode = self.link_mode(intent);
                let build = || {
                    crate::keep::transform(
                        &src_profile,
                        src_model,
                        &dst_profile,
                        dst_model,
                        &icc_options(intent, mode != ifpdf_icc::BpcMode::None),
                        mode,
                        keep,
                        &limits,
                    )
                };
                // The shared table replaces the build alone.
                let built = match &self.table {
                    Some(table) => table.link(
                        LinkKey {
                            set: self.first_set + self.active,
                            key: key.clone(),
                        },
                        build,
                    ),
                    None => build().map(Arc::new),
                };
                match built {
                    Ok(link) => {
                        let link = Arc::new(Held(link));
                        let memory = link.memory() + std::mem::size_of::<Transform>() + 64;
                        self.cache.put(key, Cached::Strong(link.clone()), memory)?;
                        Ok(Ok(link))
                    }
                    Err(error) if error.kind == ifpdf_icc::ErrorKind::Limit => Err(Error::Limit {
                        what: "icc_memory",
                        need: self.limits.icc_memory as u64 + 1,
                        limit: self.limits.icc_memory as u64,
                    }),
                    // The group profile has no table for the intent (ICC.1:2022 8.10.2), but one for
                    // the default intent (ISO 32000-2 8.6.5.8), or it were no group space: the
                    // object goes by that one, kept under the key of the intent asked, so the
                    // failure is built once.
                    Err(_)
                        if matches!(dst.kind, SpaceKind::File(_))
                            && intent != Intent::RelativeColorimetric =>
                    {
                        let relative = Intent::RelativeColorimetric;
                        let link = match self.target_link(src, dst, relative, asked)? {
                            Ok(link) => link,
                            Err(kind) => return Ok(Err(kind)),
                        };
                        let memory = std::mem::size_of::<Arc<Transform>>() + 64;
                        self.cache.put(key, Cached::Strong(link.clone()), memory)?;
                        self.note(
                            "pdf.content",
                            "the profile of the group /CS has no usable \"from CIE\" table for \
                             the rendering intent of an object (ICC.1:2022 8.10.2): the object \
                             goes into the group by RelativeColorimetric (ISO 32000-2 8.6.5.8)",
                        );
                        Ok(Ok(link))
                    }
                    Err(_) if replaced => Ok(Err("broken ICC profile: link is not built")),
                    Err(_) => Ok(Err("broken ICC profile of the group: link is not built")),
                }
            }
        }
    }

    /// The link of a leaf of a default space ([`Leaf::replaced`]) into the space `to` of a mask
    /// (ISO 32000-2 §8.6.5.6, §11.5.3): from its own profile, by the intent and the black point
    /// compensation of the graphics state, not by the service profile of its number of components.
    /// A mask has no black plate, so there is no black mode. `None`: another leaf, or a link that
    /// is not built, with its note: the colour goes by the number of components (D5).
    fn replaced_link(
        &mut self,
        leaf: &mut Leaf,
        to: crate::link::Model,
        intent: Intent,
    ) -> Result<Option<Arc<Held>>, Error> {
        let bit = 1 << intent_index(intent);
        let Some(failed) = leaf.replaced.filter(|failed| failed & bit == 0) else {
            return Ok(None);
        };
        let group = GroupSpace::mask(to);
        match self.target_link_of(&leaf_from(leaf), &group, intent, KeepCmyk::Off, true)? {
            Ok(link) => Ok(Some(link)),
            Err(kind) => {
                leaf.replaced = Some(failed | bit);
                self.note(
                    "pdf.content",
                    format!(
                        "default colour space in a soft mask: {kind}: its colours go by the \
                         number of components"
                    ),
                );
                Ok(None)
            }
        }
    }

    /// The link `find` gives of those the converters of the set share, in [`Converter::shared`].
    fn shared_link(
        &mut self,
        mask: bool,
        ends: (Own, Own),
        intent: Intent,
        keep: KeepCmyk,
        find: impl FnOnce(&Profiles, ifpdf_icc::BpcMode) -> Result<Arc<Transform>, &'static str>,
    ) -> Result<Arc<Held>, &'static str> {
        let mode = self.link_mode(intent);
        let asked = ((self.active, mask), ends, intent, mode, keep);
        if let Some((held, link)) = &self.shared
            && *held == asked
        {
            return Ok(link.clone());
        }
        let link = Arc::new(Held(find(&self.profiles, mode)?));
        self.shared = Some((asked, link.clone()));
        Ok(link)
    }

    /// The cache key of a link of [`Converter::target_link`] with a file profile at one of its
    /// ends, by the black mode in effect between the two models.
    fn target_key(
        &self,
        src: &From,
        src_model: Model,
        dst: &GroupSpace,
        intent: Intent,
        keep: KeepCmyk,
    ) -> Key {
        let src_id = match src {
            From::Own(own) => self.profiles.own_id(*own),
            From::File(loaded) => Some(loaded.id),
        };
        let dst_id = match &dst.kind {
            SpaceKind::File(loaded) => Some(loaded.id),
            // The service profile, not that of the set.
            SpaceKind::Mask(model) => mask_end(*model).map(|(id, _)| *id),
            kind => self.profiles.own_id(own_of(kind)),
        };
        Key::TargetLink(
            src_id,
            dst_id,
            link_code(intent, keep, self.link_mode(intent)),
            model_code(src_model),
        )
    }

    /// Setting the space `space` (`cs`, `CS`) with intent `intent` is the event of registering spot
    /// colourants for the gray link (measurement V1): the first registration of a spot colourant
    /// whose registration space ([`Planes::first`]) has an alternate DeviceGray or ICCBased equal
    /// to `gray`, with an intent that is not Relative, builds the link `gray` → `output` if there
    /// is none yet; the equivalent of the spot colourant takes the one in effect. A space registered
    /// before changes nothing, whatever the intent: a DeviceN of more than [`REMEMBER`] colourants is
    /// remembered by its `Arc` in the cache and not walked again while its record lives.
    pub fn register(&mut self, space: &Arc<ColorSpace>, intent: Intent) -> Result<(), Error> {
        if listed(space) <= REMEMBER {
            return self.register_names(space, intent);
        }
        let key = Key::Registered(Arc::as_ptr(space) as usize);
        if let Some(Cached::Registered(held)) = self.cache.get(&key)
            && Arc::ptr_eq(held, space)
        {
            return Ok(());
        }
        self.register_names(space, intent)?;
        // A record over the limit of the cache is not kept: the next setting walks again.
        let memory = registered_memory(space);
        let _ = (self.cache).put(key, Cached::Registered(space.clone()), memory);
        Ok(())
    }

    /// [`Converter::register`] by the names of the space, or of the base of an Indexed or Pattern.
    fn register_names(&mut self, space: &ColorSpace, intent: Intent) -> Result<(), Error> {
        let intent = self.page_intent(intent);
        let (colorants, names): (&[Name], &[Name]) = match space {
            ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => {
                return self.register_names(base, intent);
            }
            ColorSpace::Separation { name, .. } => (&[], std::slice::from_ref(name)),
            ColorSpace::DeviceN {
                names, colorants, ..
            } => (colorants, names),
            _ => return Ok(()),
        };
        let mut fresh = Vec::new();
        for name in colorants.iter().chain(names) {
            #[cfg(test)]
            LOOKED.with(|looked| looked.set(looked.get() + 1));
            let Some(plane) = self.planes.spot(name) else {
                continue;
            };
            if let Some(seen) = plane
                .checked_sub(4)
                .and_then(|i| self.registered.get_mut(i))
                && !*seen
            {
                *seen = true;
                fresh.push(plane);
            }
        }
        if intent == Intent::RelativeColorimetric || !self.gray_curve {
            return Ok(());
        }
        for plane in fresh {
            let Some(first) = self.planes.first(plane).cloned() else {
                continue;
            };
            let alternate = match &*first.space {
                ColorSpace::Separation { alternate, .. }
                | ColorSpace::DeviceN { alternate, .. } => alternate,
                _ => continue,
            };
            let gray = match self.alternate_leaf(alternate)? {
                Ok(leaf) => matches!(leaf.way, Way::Gray | Way::GrayProfile),
                Err(_) => false,
            };
            if gray {
                let way = self.gray_way(intent, GrayWay::Link);
                self.spot_gray.insert(plane, way);
            }
        }
        Ok(())
    }

    /// The gray link of the page for intent `intent`; if there is none, `creator` builds it.
    fn gray_way(&mut self, intent: Intent, creator: GrayWay) -> GrayWay {
        if intent == Intent::RelativeColorimetric {
            return GrayWay::Curve;
        }
        match self.gray.get_mut(intent_index(intent)) {
            Some(slot) => *slot.get_or_insert(creator),
            None => creator,
        }
    }

    /// The output of the default link `gray` → `output` from u.
    fn gray_link(&self, u: u16, intent: Intent) -> Result<[u16; 4], &'static str> {
        let link = self.profiles.link(
            LinkKind::Gray,
            intent,
            self.link_mode(intent),
            KeepCmyk::Off,
        )?;
        let mut out = [0u16; 4];
        link.apply(&[u], &mut out)
            .map_err(|_| "colour transform link failed")?;
        Ok(out)
    }

    pub fn planes(&self) -> &Planes {
        &self.planes
    }

    /// Drawing the colour `color` in state `state` (R2): the values of all planes and the mask of
    /// the drawn ones go into `out` (the caller's buffer, [`Ink::new`]).
    pub fn paint(
        &mut self,
        color: &Color<'_>,
        state: &GState<'_>,
        op: Op,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        self.paint_exact(color, None, state, op, out)
    }

    /// [`Converter::paint`] with the exact Indexed index number `index`, the value of the
    /// `sc`/`scn` operand token (C7: the index by the standard is from the number as written, not
    /// from the float of the gs parse). For other spaces and with `None`, as `paint`.
    ///
    pub fn paint_exact(
        &mut self,
        color: &Color<'_>,
        index: Option<f64>,
        state: &GState<'_>,
        op: Op,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        self.black_point = state.black_point;
        // An RGB or gray device does not execute overprint — in CMYK groups too (ISO 32000-2
        // §8.6.7, §11.7.4.1 NOTE 2).
        let flag = match op {
            Op::Fill => state.overprint.fill,
            Op::Stroke => state.overprint.stroke,
        } && !self.device_additive();
        let mode = if self.device_additive() {
            0
        } else {
            state.overprint.mode
        };
        let mut components = std::mem::take(&mut self.scratch.components);
        components.clear();
        components.extend(color.components.iter().map(|&c| c as f32));
        // The index is an integer before the conversion: the cache of values by components
        // distinguishes it.
        if let (Some(exact), ColorSpace::Indexed { hival, .. }, Some(first)) =
            (index, &*color.space, components.first_mut())
        {
            let standard = indexed_index(exact, *hival);
            if standard != gs_indexed_index(*first, *hival) {
                self.note(BY_STANDARD, INDEX_NOTE);
            }
            *first = f32::from(standard);
        }
        self.padded = color.short_table();
        self.filling = true;
        let result = self.with_default_mark(color.default_for_mask(), |converter| {
            converter.compute(
                &color.space,
                &components,
                intent_of(&state.intent),
                flag,
                mode,
                true,
                out,
            )
        });
        self.filling = false;
        self.padded = false;
        self.scratch.components = components;
        result
    }

    /// Runs `run` with the mark of a default colour space that replaced a Device space in a soft
    /// mask ([`ifpdf_content::Color::default_for_mask`] and the marks of an image, a pattern and
    /// `sh`), then puts the former one back. [`Converter::paint`] takes the mark of its colour
    /// itself.
    #[doc(hidden)]
    pub fn with_default_mark<R>(&mut self, marked: bool, run: impl FnOnce(&mut Self) -> R) -> R {
        let before = std::mem::replace(&mut self.default_mark, marked);
        let result = run(self);
        self.default_mark = before;
        result
    }

    /// The space at hand replaced a Device space in the soft mask the target is in.
    fn replaced(&self) -> bool {
        self.default_mark && self.target.in_mask()
    }

    /// A colour without overprint (R7, R9): the values of all planes go into `out` (the length is
    /// [`Planes::count`]).
    pub fn convert(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        out: &mut [u16],
    ) -> Result<Painted, Error> {
        self.convert_with(space, components, intent, false, out)
    }

    /// [`Converter::convert`] for a paint colour (operands of colour operators when a document
    /// is transformed): the own keep-black modes correct it, as in [`Converter::paint`].
    ///
    pub fn convert_paint(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        out: &mut [u16],
    ) -> Result<Painted, Error> {
        self.convert_with(space, components, intent, true, out)
    }

    fn convert_with(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        paint: bool,
        out: &mut [u16],
    ) -> Result<Painted, Error> {
        let mut ink = std::mem::take(&mut self.scratch.ink);
        let result = self.compute(space, components, intent, false, 0, paint, &mut ink);
        if result.is_ok() {
            for (slot, value) in out.iter_mut().zip(&ink.values) {
                *slot = *value;
            }
        }
        self.scratch.ink = ink;
        result
    }

    /// [`Converter::convert`] for a shading colour: the values go into interpolation as 16-bit ones
    /// (`c16 ≪ 15`) also in an 8-bit render, so the Ts1 marks of the event are by 16 bits at both
    /// depths (between vertices with equal 8-bit K the pixels differ).
    ///
    ///
    /// Over a reversed `/Range` pair of an ICCBased or Lab space the caller clamps the values first,
    /// by the ranges of [`ShadeSpace::clamp`]: here such a pair does not clamp, as it does in
    /// [`Converter::convert`].
    pub fn convert_shade(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        out: &mut [u16],
    ) -> Result<Painted, Error> {
        let before = std::mem::take(&mut self.gray_pending);
        self.shade_raw = true;
        let result = self.convert(space, components, intent, out);
        self.shade_raw = false;
        let mut mine = self.gray_pending;
        for bits in MARKS {
            let [eight, sixteen] = bits;
            mine &= !eight;
            if mine & sixteen != 0 {
                mine |= eight;
            }
        }
        self.gray_pending = before | mine;
        result
    }

    /// [`Converter::convert`] for an image sample or a `/Matte` in the space of the image: the
    /// `/Range` of an ICCBased space does not clamp it where [`Converter::image_numbers`] does not
    /// answer [`IccNumbers::Range`].
    pub fn convert_sample(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        out: &mut [u16],
    ) -> Result<Painted, Error> {
        self.sample = true;
        let result = self.convert(space, components, intent, out);
        self.sample = false;
        result
    }

    /// What the samples of an image in the ICCBased `space` stand for: by the check of the
    /// painting, whether the profile is processed ([`Converter::unprocessed`]), and by the space
    /// that stands in for one that is not. A space read as DeviceCMYK and any other space:
    /// [`IccNumbers::Unit`].
    pub fn image_numbers(&mut self, space: &ColorSpace) -> Result<IccNumbers, Error> {
        let ColorSpace::IccBased {
            n,
            p,
            alternate,
            profile,
            ..
        } = space
        else {
            return Ok(IccNumbers::Unit);
        };
        if self.cmyk_replaced(space)? {
            return Ok(IccNumbers::Unit);
        }
        Ok(if self.unprocessed(*n, *p, profile)? {
            match usable_alternate(*n, alternate.as_deref()) {
                Some(space) if p.is_none() && !device_space(space) => IccNumbers::Range,
                _ => IccNumbers::Unit,
            }
        } else if self.lab_based(space)? {
            IccNumbers::Lab
        } else {
            IccNumbers::Unit
        })
    }

    /// How the numbers of the ICCBased `space` are read: the leaf of the painting
    /// ([`Converter::icc`]), so by the profile, or by the space that stands in for one that is not
    /// processed. `None`: the space has no such leaf (it is refused, or its `/Alternate` is a
    /// Separation, DeviceN or Indexed).
    pub fn icc_ranges(&mut self, space: &ColorSpace) -> Result<Option<IccRanges>, Error> {
        let Prepared::Leaf(leaf) = self.prepare(space)? else {
            return Ok(None);
        };
        Ok(Some(IccRanges {
            clamp: leaf_ranges(&leaf),
            entry: entry_ranges(&leaf),
            sample: leaf.bound,
        }))
    }

    /// [`Converter::convert_shade`] for one colour of a row: the same values, notes, marks and
    /// `spent` as that call, in the same order. Between the colours of a row the record of the
    /// space stays out of the cache; it is put back only where the put of the single call would
    /// change the cache (another memory of the record, another cache total, a colour that is not
    /// ink, an error), else the put and the take of the next call are no-ops but for the order of
    /// the records, in which nothing is evicted meanwhile. Between two colours of a row nothing
    /// but [`Converter::shading_eval`] may use the converter; the row ends with
    /// [`Converter::shade_row_end`].
    pub fn convert_shade_row(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        out: &mut [u16],
    ) -> Result<Painted, Error> {
        let before = std::mem::take(&mut self.gray_pending);
        self.shade_raw = true;
        let mut ink = std::mem::take(&mut self.scratch.ink);
        let intent = self.object_intent(intent);
        let set = self.enter();
        let result = self.row_set(space, components, intent, false, 0, &mut ink);
        self.leave(set);
        if result.is_ok() {
            for (slot, value) in out.iter_mut().zip(&ink.values) {
                *slot = *value;
            }
        }
        self.scratch.ink = ink;
        self.shade_raw = false;
        let mut mine = self.gray_pending;
        for bits in MARKS {
            let [eight, sixteen] = bits;
            mine &= !eight;
            if mine & sixteen != 0 {
                mine |= eight;
            }
        }
        self.gray_pending = before | mine;
        result
    }

    /// [`Converter::compute_set`] of a colour of a row (no paint), with the record held between the
    /// colours.
    fn row_set(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        let id = Arc::as_ptr(space) as usize;
        let replaced = self.replaced();
        let held = match self.held_row.take() {
            Some(row) if row.id == id && row.replaced == replaced => Some(row),
            Some(row) => {
                self.cache
                    .put(row.key, Cached::Space(row.slot), row.memory)?;
                None
            }
            None => None,
        };
        let (key, mut slot, kept) = match held {
            Some(row) => (row.key, row.slot, Some((row.memory, row.total))),
            None => {
                let (key, slot) = self.slot_of(space)?;
                (key, slot, None)
            }
        };
        let (result, memory) =
            self.compute_in(&mut slot, components, intent, flag, mode, false, out);
        let painted = match result {
            Ok(painted) => painted,
            Err(error) => {
                let _ = self.cache.put(key, Cached::Space(slot), memory);
                return Err(error);
            }
        };
        let ink = matches!(painted, Painted::Ink);
        let total = self.cache.total();
        if ink && kept == Some((memory, total)) {
            self.held_row = Some(HeldRow {
                id,
                replaced,
                key,
                slot,
                memory,
                total,
            });
            return Ok(painted);
        }
        self.cache.put(key, Cached::Space(slot), memory)?;
        if ink && let Ok((key, slot)) = self.slot_of(space) {
            self.held_row = Some(HeldRow {
                id,
                replaced,
                key,
                slot,
                memory,
                total: self.cache.total(),
            });
        }
        Ok(painted)
    }

    /// The end of a row of [`Converter::convert_shade_row`]: the held record goes back to the
    /// cache, as the last single call left it.
    pub fn shade_row_end(&mut self) {
        if let Some(row) = self.held_row.take() {
            let set = self.enter();
            let _ = self.cache.put(row.key, Cached::Space(row.slot), row.memory);
            self.leave(set);
        }
    }

    /// Opens a row of image samples: until [`Converter::image_row_end`] the calls of
    /// [`Converter::image`] and [`Converter::image_exact`] hold the record of their space between
    /// them, as [`Converter::convert_shade_row`] does, and give the values, notes, marks and
    /// `spent` they give outside a row. Between the two calls nothing else may use the converter,
    /// and the kind of the object ([`Converter::set_kind`]) and the target stay.
    pub fn image_row_begin(&mut self) {
        self.image_row = true;
    }

    /// Ends the row of [`Converter::image_row_begin`]: the held record goes back to the cache, as
    /// the last call left it.
    pub fn image_row_end(&mut self) {
        self.image_row = false;
        self.shade_row_end();
    }

    /// The colour of an image sample: the overprint flag `flag` and the OPM `mode` are explicit
    /// (for an image the OPM during drawing is 0, for an `ImageMask` it is from the state; ISO
    /// 32000-1 §8.6.7). A number outside the component range is the nearest allowed one, as for
    /// [`Converter::paint`] (ISO 32000-1 §8.9.5.2). `marked`: the image's mark
    /// ([`ifpdf_content::Image::short_table`]): a short Indexed table is zero-padded as gs reads
    /// it; unmarked it refuses.
    ///
    #[allow(clippy::too_many_arguments)]
    pub fn image(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        marked: bool,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        if let ColorSpace::IccBased {
            n,
            p,
            alternate_dropped: true,
            profile,
            ..
        } = &**space
            && self.unprocessed(*n, *p, profile)?
        {
            return Ok(self.refuse(IMAGE_DROPPED_UNPROCESSED));
        }
        // Broken input (the table cell `col.image.pat_unc`).
        if matches!(&**space, ColorSpace::Pattern { .. }) {
            self.note("pdf.content", IMAGE_PATTERN);
            return Ok(Painted::Nothing);
        }
        self.padded = marked;
        self.sample = true;
        let result = if self.image_row {
            let intent = self.object_intent(intent);
            let set = self.enter();
            let result = self.row_set(space, components, intent, flag, mode, out);
            self.leave(set);
            result
        } else {
            self.compute(space, components, intent, flag, mode, false, out)
        };
        self.sample = false;
        self.padded = false;
        result
    }

    /// [`Converter::image`] whose values are the 16-bit output u′ of the colour transform (or the
    /// identity) before the frac step of its path (`path_k`, `path_c`), for the callers that
    /// round u′ to 8 bits themselves (D3, the palette bytes of an `Indexed` image on the
    /// `tiffsep1` screen; D5, a 16-bit image on a gray or RGB device). The gray curve of
    /// DeviceGray on CMYK targets keeps its path. The notes and marks are those of
    /// [`Converter::image`].
    #[allow(clippy::too_many_arguments)]
    pub fn image_exact(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        marked: bool,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        self.exact = true;
        let result = self.image(space, components, intent, flag, mode, marked, out);
        self.exact = false;
        result
    }

    /// The colour of an entry of the Indexed `space` of an image, by the components of its base, each
    /// the byte of the table / 255, in place of the index: for the filter of `/Interpolate`, which
    /// gives components between those of the entries. They are scaled to the ranges of the base as
    /// the entries are (ISO 32000-2, 8.6.6.3); the notes and the marks are those of
    /// [`Converter::image`].
    #[allow(clippy::too_many_arguments)]
    pub fn image_entry(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        marked: bool,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        self.entry = true;
        let result = self.image(space, components, intent, flag, mode, marked, out);
        self.entry = false;
        result
    }

    /// Sound per-space check that evaluating an image in `space` cannot hit a tint function
    /// fault, cached on [`Slot`]. Mirrors [`Converter::image`]'s early exits and active
    /// object-kind set without touching `names_pending`.
    pub fn tint_safe(&mut self, space: &Arc<ColorSpace>) -> Result<bool, Error> {
        if let ColorSpace::IccBased {
            n,
            p,
            alternate_dropped: true,
            profile,
            ..
        } = &**space
            && self.unprocessed(*n, *p, profile)?
        {
            return Ok(true);
        }
        if matches!(&**space, ColorSpace::Pattern { .. }) {
            return Ok(true);
        }
        let before = self.enter();
        let result = self.tint_safe_set(space);
        self.leave(before);
        result
    }

    /// Whether a shading may convert any colour of `space` (`flag`: overprint in force) without a
    /// note, a refusal, a repair or a colour count: the space gives no names event
    /// ([`Converter::names_event`]) and is DeviceCMYK onto its own plates or into the gray of a
    /// mask, a colourant on its own plate (its tint is not evaluated), or an alternate in such a
    /// DeviceCMYK, without `flag`, by a [`Function::quiet_unit`] tint. Any other space is
    /// `false`. The space is prepared under the profiles of the object's kind through the cache,
    /// as [`Converter::tint_safe`] does, so what its preparation notes is noted as in a draw.
    ///
    pub fn shade_quiet(&mut self, space: &Arc<ColorSpace>, flag: bool) -> Result<bool, Error> {
        if self.names_event(space) {
            return Ok(false);
        }
        let before = self.enter();
        let result = self.shade_quiet_set(space, flag);
        self.leave(before);
        result
    }

    fn shade_quiet_set(&mut self, space: &Arc<ColorSpace>, flag: bool) -> Result<bool, Error> {
        let own = self.planes_near.is_none();
        let key = self.space_key_of(space);
        if let Some(Cached::Space(slot)) = self.cache.get(&key) {
            return Ok(prepared_quiet(&slot.prepared, flag, &self.target, own));
        }
        let slot = self.space_slot(space)?;
        let quiet = prepared_quiet(&slot.prepared, flag, &self.target, own);
        let memory = slot.memory();
        self.cache.put(key, Cached::Space(slot), memory)?;
        Ok(quiet)
    }

    fn tint_safe_set(&mut self, space: &Arc<ColorSpace>) -> Result<bool, Error> {
        let key = self.space_key_of(space);
        if let Some(Cached::Space(slot)) = self.cache.get(&key) {
            if let Some(safe) = slot.tint_safe.get() {
                return Ok(safe);
            }
            let safe = prepared_tint_safe(&slot.prepared);
            slot.tint_safe.set(Some(safe));
            return Ok(safe);
        }
        let slot = self.space_slot(space)?;
        let safe = prepared_tint_safe(&slot.prepared);
        slot.tint_safe.set(Some(safe));
        let memory = slot.memory();
        self.cache.put(key, Cached::Space(slot), memory)?;
        Ok(safe)
    }

    /// Whether the profile of an ICCBased space is not processed (the check of
    /// [`Converter::icc`]), once per profile object.
    fn unprocessed(&mut self, n: u8, p: Option<u8>, profile: &Src) -> Result<bool, Error> {
        if n == 4 && p.is_none() && self.cmyk_profile_replaced(profile)? {
            return Ok(false);
        }
        // An output no link is built into leaves the image out of a mask too.
        if self.target.in_mask() {
            self.mark_plates();
        }
        let id = profile.value().and_then(Value::id);
        if let Some(found) = id.and_then(|id| self.undrawn.get(&id)) {
            return Ok(*found);
        }
        let not = matches!(
            self.icc_profile(p.unwrap_or(n), None, profile)?,
            Profiled::Alternate(_)
        );
        if let Some(id) = id {
            self.undrawn.insert(id, not);
        }
        Ok(not)
    }

    /// Whether the space is drawn directly (path T) and not through the alternate (§2.1, §2.2).
    pub fn direct(&self, space: &ColorSpace) -> bool {
        match space {
            ColorSpace::Separation { name, cut, .. } => {
                let bytes = name.as_bytes();
                (bytes == b"All" && !cut)
                    || (!no_ink(bytes)
                        && (process_plane(bytes).is_some()
                            || self.planes.spot(name).is_some()
                            || self.planes.dropped(name)))
            }
            ColorSpace::DeviceN { names, .. } => {
                if names.len() == 1
                    && names.first().is_some_and(|n| n.as_bytes() == b"All")
                    && !space.cut_name(0)
                {
                    return true;
                }
                let found = |(index, name): (usize, &Name)| {
                    let bytes = name.as_bytes();
                    no_ink(bytes)
                        || space.process_plane(index).is_some()
                        || self.planes.spot(name).is_some()
                        || self.planes.dropped(name)
                };
                names.iter().enumerate().all(found)
                    && !names.iter().all(|name| no_ink(name.as_bytes()))
            }
            ColorSpace::Indexed { base, .. } => self.direct(base),
            _ => false,
        }
    }

    /// The CMYK equivalent of the plane `plane` (R5, D13), as `%%SeparationColor` in gs: a process
    /// one is 32760 on its own channel; a spot colourant is by its first registration
    /// ([`Planes::first`], R10 item 11); a free place and a number outside the planes are `Free`. A
    /// `/Colorants` entry that did not parse as Separation has no equivalent (not measured).
    ///
    pub fn equivalent_cmyk(&mut self, plane: usize) -> Result<Equivalent, Error> {
        if plane < 4 {
            let mut frac = [0u16; 4];
            if let Some(channel) = frac.get_mut(plane) {
                *channel = quant::FRAC_MAX;
            }
            return Ok(Equivalent::Frac(frac));
        }
        if plane >= self.planes.named() {
            return Ok(Equivalent::Free);
        }
        match self.planes.first(plane).cloned() {
            Some(first) => {
                // An equivalent is its own colour event Ts1.
                self.event();
                self.gray_mark = 0;
                let result = self.plate_equivalent(plane, &first);
                self.gray_pending |= self.gray_mark;
                self.event();
                result
            }
            None => Ok(self.no_equivalent(
                plane,
                "the /Colorants entry is not parsed as Separation (not measured)",
            )),
        }
    }

    /// The escaped name of the spot colourant of plane `plane` (`spots()[plane − 4]`); empty for
    /// a process plane.
    fn spot_name(&self, plane: usize) -> String {
        plane
            .checked_sub(4)
            .and_then(|spot| self.planes.spots().get(spot))
            .map_or_else(String::new, |name| {
                name.as_bytes().escape_ascii().to_string()
            })
    }

    /// A spot colourant whose CMYK equivalent cannot be computed for `kind` is left out of the
    /// composite only, as an alternate not drawn: the plate painted, a `pdf.content` note
    /// naming the ink and the cause.
    ///
    fn no_equivalent(&mut self, plane: usize, kind: &str) -> Equivalent {
        let name = self.spot_name(plane);
        self.note(
            "pdf.content",
            format!(
                "colourant {name}: {kind}: the plate is painted, the composite has no CMYK equivalent of it"
            ),
        );
        Equivalent::Unready
    }

    /// [`Converter::equivalent`] in the output profile: a page composed under a proof profile
    /// leaves that profile for it.
    fn plate_equivalent(&mut self, plane: usize, first: &First) -> Result<Equivalent, Error> {
        let Some(plates) = self.composed.as_ref().map(|composed| composed.plates) else {
            return self.equivalent(plane, first);
        };
        let target = std::mem::take(&mut self.target);
        let near = self.planes_near.take();
        let before = self.active;
        self.switch(plates);
        let result = self.equivalent(plane, first);
        self.switch(before);
        self.target = target;
        self.planes_near = near;
        result
    }

    /// The equivalent by the first registration: Separation is tint 1.0, DeviceN is the unit vector
    /// of the component; the function, the clamp by the alternate and path C through its ICC, in
    /// frac. The intent is that of the first registration.
    ///
    fn equivalent(&mut self, plane: usize, first: &First) -> Result<Equivalent, Error> {
        let intent = intent_of(&first.intent);
        let (alternate, tint, inputs) = match &*first.space {
            ColorSpace::Separation {
                alternate, tint, ..
            } => (alternate, tint, 1),
            ColorSpace::DeviceN {
                names,
                alternate,
                tint,
                ..
            } => (alternate, tint, names.len()),
            _ => {
                return Ok(self.no_equivalent(
                    plane,
                    "equivalent: the first registration is neither Separation nor DeviceN",
                ));
            }
        };
        if first.component >= inputs {
            return Ok(self.no_equivalent(plane, "equivalent: component is outside the space"));
        }
        let mut leaf = match self.alternate_leaf(alternate)? {
            Ok(leaf) => leaf,
            // The plate does not wait for the alternate: it is painted, only the composite
            // lacks the ink. A broken alternate likewise (D2).
            Err(Prepared::Unready(kind) | Prepared::Broken(kind)) => {
                let name = self.spot_name(plane);
                self.note(
                    "pdf.content",
                    format!(
                        "colourant {name}: its alternate colour space is not drawn ({kind}): the plate is painted, the composite has no CMYK equivalent of it"
                    ),
                );
                return Ok(Equivalent::Unready);
            }
            Err(Prepared::Refused { kind, .. }) => return Ok(self.no_equivalent(plane, &kind)),
            Err(_) => {
                return Ok(self.no_equivalent(
                    plane,
                    "equivalent: the alternate colour space is not converted",
                ));
            }
        };
        // The alternate DeviceGray or ICCBased equal to `gray`, with an intent other than Relative:
        // the equivalent in gs is the link `gray` → `output` with the registration intent, BPC and
        // HIGHRES, not the curve K §4.4 — if the registration did not find on the page a curve
        // built earlier by drawing DeviceGray (measurement V1, [`GrayWay`]). Without registration
        // in the pass — the link.
        //
        if self.gray_curve && matches!(leaf.way, Way::Gray | Way::GrayProfile) {
            let way = if intent == Intent::RelativeColorimetric {
                GrayWay::Curve
            } else {
                self.spot_gray.get(&plane).copied().unwrap_or(GrayWay::Link)
            };
            leaf.way = match way {
                GrayWay::Curve => Way::Curve,
                GrayWay::Link => Way::Link {
                    source: Source::Default(LinkKind::Gray),
                    model: Model::Gray,
                    links: Default::default(),
                },
            };
        }
        if self.leaf_depends(&leaf) {
            self.dependence.equivalents = true;
        }
        let counts = if matches!(&*first.space, ColorSpace::Separation { .. }) {
            SEPARATION_COUNTS
        } else {
            DEVICE_N_COUNTS
        };
        let function = match self.tint(tint, inputs, leaf.channels(), counts)? {
            Ok(function) => function,
            // Broken input: no object of the space is drawn, the composite has no CMYK equivalent
            // of the colourant.
            Err(Prepared::Broken(kind)) => {
                self.note("pdf.content", kind);
                return Ok(Equivalent::Unready);
            }
            Err(Prepared::Refused { kind, .. }) => return Ok(self.no_equivalent(plane, &kind)),
            Err(_) => {
                return Ok(self.no_equivalent(plane, "equivalent: the tint function is not built"));
            }
        };
        let mut tones = vec![0f32; inputs];
        if let Some(tone) = tones.get_mut(first.component) {
            *tone = 1.0;
        }
        let mut outputs = vec![0f32; function.outputs()];
        if let Err(fault) = self.eval_function(&function, &tones, &mut outputs)? {
            let kind = format!(
                "equivalent: error evaluating the tint function: {}",
                fault.name()
            );
            if fault == Fault::FewResults {
                self.drawn(&kind);
                return Ok(Equivalent::Drawn);
            }
            return Ok(self.no_equivalent(plane, &kind));
        }
        // The BPC mode of the equivalent: the state at registration, as the intent.
        let key = std::mem::replace(&mut self.black_point, first.black_point);
        let values = self.leaf_values(&mut leaf, &outputs, Mode::Alternate, intent, Path::Frac);
        self.black_point = key;
        match values? {
            Ok(frac) => Ok(Equivalent::Frac(frac)),
            Err(kind) => Ok(self.no_equivalent(plane, kind)),
        }
    }

    /// The colour of the spot plane `plane` at the 256 tones i/255 by its first registration, for
    /// the 16-bit composite: the steps of `equivalent` at every tone, always relative colorimetric
    /// with the black point compensation of [`Options::bpc`], whatever stood at registration. An
    /// alternate in a Device space, or one that needs no link, goes as the page's own colours do,
    /// into the output's inks; any other straight to the wide RGB. `None`: the ink has no colour
    /// from the file (no registration, an alternate not drawn, a tint function not built or at
    /// fault at a tone above 0). A fault at tone 0 alone is paper: no ink is no change.
    ///
    pub fn spot_nodes(&mut self, plane: usize) -> Result<Option<SpotNodes>, Error> {
        const INTENT: Intent = Intent::RelativeColorimetric;
        let Some(first) = self.planes.first(plane).cloned() else {
            return Ok(None);
        };
        let (alternate, tint, inputs, counts) = match &*first.space {
            ColorSpace::Separation {
                alternate, tint, ..
            } => (alternate, tint, 1, SEPARATION_COUNTS),
            ColorSpace::DeviceN {
                names,
                alternate,
                tint,
                ..
            } => (alternate, tint, names.len(), DEVICE_N_COUNTS),
            _ => return Ok(None),
        };
        if first.component >= inputs {
            return Ok(None);
        }
        let Ok(mut leaf) = self.alternate_leaf(alternate)? else {
            return Ok(None);
        };
        let Ok(function) = self.tint(tint, inputs, leaf.channels(), counts)? else {
            return Ok(None);
        };
        let mut tones = vec![0f32; inputs];
        let mut outputs = vec![0f32; function.outputs()];
        self.black_point = ifpdf_content::BlackPoint::Default;
        let own = leaf.device || !matches!(leaf.way, Way::Link { .. });
        let mut inks = Box::new([[0u16; 4]; 256]);
        let mut input = Vec::new();
        let mut paper = false;
        for (node, ink) in inks.iter_mut().enumerate() {
            if let Some(tone) = tones.get_mut(first.component) {
                *tone = node as f32 / 255.0;
            }
            let fault = self
                .eval_function(&function, &tones, &mut outputs)?
                .is_err();
            if fault && node > 0 {
                return Ok(None);
            }
            if own {
                if fault {
                    continue;
                }
                // Path C ends at 65535; the gray ways keep the value of the path, so no frac.
                self.exact = true;
                let values =
                    self.leaf_values(&mut leaf, &outputs, Mode::Alternate, INTENT, Path::C);
                self.exact = false;
                match values? {
                    Ok(values) => *ink = values,
                    Err(_) => return Ok(None),
                }
            } else {
                if fault {
                    outputs.fill(0.0);
                }
                let u = self.unit_inputs(&leaf, &outputs, Mode::Alternate);
                input.extend(u.iter().take(leaf.channels()));
                paper |= fault;
            }
        }
        if own {
            return Ok(Some(SpotNodes::Inks(inks)));
        }
        let wide: Arc<[u8]> = Arc::from(crate::wide::profile());
        let Ok(profile) = Profile::from_bytes(&wide, &self.icc_limits()) else {
            return Ok(None);
        };
        let wide = GroupSpace::of(SpaceKind::File(Arc::new(Loaded::new(wide, profile))));
        let Ok(link) = self.target_link(&leaf_from(&leaf), &wide, INTENT, KeepCmyk::Off)? else {
            return Ok(None);
        };
        let mut words = Box::new([[0u16; 3]; 256]);
        if link.apply(&input, words.as_flattened_mut()).is_err() {
            return Ok(None);
        }
        if paper && let Some(node) = words.first_mut() {
            *node = [u16::MAX; 3];
        }
        Ok(Some(SpotNodes::Wide(words)))
    }

    pub fn spent(&self) -> Spent {
        let mut spent = self.spent;
        Self::add_marks(&mut spent, self.gray_pending);
        if self.names_pending {
            add2(&mut spent.names, [1, 1]);
        }
        spent.decoded = (self.limits.decoded - self.work.left()) as u64;
        // Monotonicity markup of shadings — beyond the cache; the colour path has none.
        //
        let parked: usize = self.sets.iter().map(|set| set.cache.peak()).sum();
        spent.memory = self
            .cache
            .peak()
            .saturating_add(parked)
            .saturating_add(self.marks) as u64;
        spent
    }

    pub fn finish(self) -> Notes {
        self.notes.finish()
    }

    /// The last note the converter pushed, a repeat of an earlier one included: the count of
    /// notes pushed so far, its code and its text. A caller compares the count before and after
    /// a paint to learn whether the paint pushed one.
    pub fn last_note(&self) -> Option<(u64, &'static str, &str)> {
        self.notes.last()
    }

    /// Whether a tint function faulted in evaluation since the last call, its colour left out with
    /// the drawn kind's note (the converter's last note); the mark is cleared. Not set by too few
    /// results, which leave only the sample out.
    pub fn take_tint_fault(&mut self) -> bool {
        std::mem::take(&mut self.tint_fault)
    }

    /// The converter's accounting now, for [`Converter::rewind`]: the work counts
    /// ([`Converter::spent`]), the remainders of the `function_ops` and `decoded` limits, the
    /// pending marks of the current colour event, and the notes. The renderer's probe of a shading
    /// draw repeats a draw's colour work between two checkpoints, so that it spends from the
    /// remainder the draw had and leaves the page's accounting as the draw left it. The caches, the
    /// monotonicity marks and the links are not part of it: a repeat of the same work hits what the
    /// first pass made.
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            spent: self.spent,
            ops_left: self.ops_left,
            work: self.work,
            gray_pending: self.gray_pending,
            names_pending: self.names_pending,
            notes: self.notes.clone(),
        }
    }

    /// Puts the accounting of `point` ([`Converter::checkpoint`]) back.
    pub fn rewind(&mut self, point: Checkpoint) {
        self.spent = point.spent;
        self.ops_left = point.ops_left;
        self.work = point.work;
        self.gray_pending = point.gray_pending;
        self.names_pending = point.names_pending;
        self.notes = point.notes;
    }

    // ---- drawing ----

    /// The colour of an object: with the intent and the set of its kind, then
    /// [`Converter::compute_set`].
    #[allow(clippy::too_many_arguments)]
    fn compute(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        paint: bool,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        let intent = self.object_intent(intent);
        let before = self.enter();
        let result = self.compute_set(space, components, intent, flag, mode, paint, out);
        self.leave(before);
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_set(
        &mut self,
        space: &Arc<ColorSpace>,
        components: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        paint: bool,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        // Without its own mode the flag does not distinguish records: with `OFF` the cache of
        // results is as before.
        let paint = paint && self.black.corrects();
        let (key, mut slot) = self.slot_of(space)?;
        let (result, memory) =
            self.compute_in(&mut slot, components, intent, flag, mode, paint, out);
        match result {
            Ok(painted) => {
                self.cache.put(key, Cached::Space(slot), memory)?;
                Ok(painted)
            }
            Err(error) => {
                // A cache record is returned on an error too: the preparation is not lost.
                let _ = self.cache.put(key, Cached::Space(slot), memory);
                Err(error)
            }
        }
    }

    fn space_key_of(&self, space: &Arc<ColorSpace>) -> Key {
        let key = match &**space {
            ColorSpace::DeviceGray => Key::Device(0),
            ColorSpace::DeviceRGB => Key::Device(1),
            ColorSpace::DeviceCMYK => Key::Device(2),
            _ => Key::Space(Arc::as_ptr(space) as usize),
        };
        // The same object set explicitly in the mask is another record.
        let key = match self.replaced() {
            true => Key::Replaced(Box::new(key)),
            false => key,
        };
        // The target is in the record key: the mask preparation and the target values are
        // separate.
        match &self.target {
            Target::Planes => match &self.planes_near {
                Some(space) => Key::Targeted(Box::new((space_key(space), key))),
                None => key,
            },
            Target::MaskGray => Key::Targeted(Box::new((TargetKey::MaskGray, key))),
            Target::Process(group) => Key::Targeted(Box::new((space_key(group), key))),
        }
    }

    fn space_slot(&mut self, space: &Arc<ColorSpace>) -> Result<Box<Slot>, Error> {
        let prepared = self.prepare(space)?;
        self.mark_space(&prepared);
        Ok(Box::new(Slot {
            space: space.clone(),
            prepared,
            last: None,
            tint_safe: Cell::new(None),
        }))
    }

    /// The record of `space` for the target: its key, the record taken from the cache or a new
    /// preparation.
    fn slot_of(&mut self, space: &Arc<ColorSpace>) -> Result<(Key, Box<Slot>), Error> {
        if matches!(
            &**space,
            ColorSpace::Separation { .. } | ColorSpace::DeviceN { .. } | ColorSpace::Indexed { .. }
        ) && self.names_event(space)
        {
            self.names_pending = true;
        }
        let key = self.space_key_of(space);
        let slot = match self.cache.take(&key) {
            Some(Cached::Space(slot)) => slot,
            Some(_) | None => self.space_slot(space)?,
        };
        Ok((key, slot))
    }

    /// The colour of `components` by the record `slot`: the last result of the record, else an
    /// evaluation; with the memory the record is put back with.
    #[allow(clippy::too_many_arguments)]
    fn compute_in(
        &mut self,
        slot: &mut Slot,
        components: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        paint: bool,
        out: &mut Ink,
    ) -> (Result<Painted, Error>, usize) {
        if let Some(last) = &slot.last
            && last.components.len() == components.len()
            && last
                .components
                .iter()
                .zip(components)
                .all(|(bits, c)| *bits == c.to_bits())
            && last.intent == intent
            && last.mode == mode
            && last.flag == flag
            && last.paint == paint
            && last.black_point == self.black_point
            && last.padded == self.padded
            && last.exact == self.exact
            && last.shade_raw == self.shade_raw
            && last.sample == self.sample
            && last.entry == self.entry
        {
            out.clone_from(&last.ink);
            self.opm1 = last.opm1;
            self.gray_pending |= last.gray_mark;
            let painted = last.painted;
            // As the evaluation below leaves it: the record still holds the components. So the cache
            // does not depend on whether the last colour of the space was a repeat.
            let memory = slot.memory() + 8 * out.values.len() + 4 * components.len();
            return (Ok(painted), memory);
        }
        out.reset(self.planes.count());
        self.opm1 = false;
        self.gray_mark = 0;
        self.paint = paint;
        // The Indexed space takes the mark.
        let entry = self.entry;
        let result = self.evaluate(
            &mut slot.prepared,
            components,
            Mode::Normal,
            intent,
            flag,
            mode,
            out,
        );
        self.paint = false;
        let painted = match result {
            Ok(painted) => painted,
            Err(error) => {
                // A cache record is returned on an error too: the preparation is not lost.
                let memory = slot.memory();
                return (Err(error), memory);
            }
        };
        // A record of the last result — into the earlier record buffers (without allocations).
        let last = slot.last.get_or_insert_with(|| Last {
            components: Vec::new(),
            intent,
            mode,
            flag,
            paint,
            black_point: self.black_point,
            painted,
            ink: Ink::default(),
            opm1: false,
            gray_mark: 0,
            padded: self.padded,
            exact: self.exact,
            shade_raw: self.shade_raw,
            sample: self.sample,
            entry,
        });
        last.components.clear();
        last.components
            .extend(components.iter().map(|c| c.to_bits()));
        last.intent = intent;
        last.mode = mode;
        last.flag = flag;
        last.paint = paint;
        last.black_point = self.black_point;
        last.painted = painted;
        last.opm1 = self.opm1;
        last.gray_mark = self.gray_mark;
        last.padded = self.padded;
        last.exact = self.exact;
        last.shade_raw = self.shade_raw;
        last.sample = self.sample;
        last.entry = entry;
        self.gray_pending |= self.gray_mark;
        last.ink.clone_from(out);
        let memory = slot.memory() + 8 * out.values.len() + 4 * components.len();
        (Ok(painted), memory)
    }

    fn note(&mut self, code: &'static str, text: impl Into<std::borrow::Cow<'static, str>>) {
        if !self.twin {
            self.notes.push(Bucket::Warning, code, text);
        }
    }

    /// Building a link goes into the `links` count with the limit, also for the twin by the gs rule
    /// ([`Converter::mark_twin`]): the links and profiles of the page are in the former limit.
    ///
    fn count_link(&mut self) -> Result<(), Error> {
        if self.spent.links >= self.limits.links {
            return Err(Error::Limit {
                what: "links",
                need: u64::from(self.spent.links) + 1,
                limit: u64::from(self.limits.links),
            });
        }
        self.spent.links += 1;
        Ok(())
    }

    fn quirks(&mut self, quirks: Quirks) {
        for flag in quirks.each() {
            // `Reading::Standard`: these oddities have the rollback 'std.' (A2) — reading by the
            // standard, there is nothing to warn about.
            if self.reading == Reading::Standard && STANDARD.contains(flag) {
                continue;
            }
            if let Some((code, text)) = flag.warning() {
                self.note(code, text);
            }
        }
    }

    /// A gs complaint (R11). Under the stop variant (`-dPDFSTOPONERROR`, gs stops on its errors)
    /// a refusal with the kind in `repairs`; else the object is left out, its record `colour`
    /// (the painter's) taking the kind's note, which is drawn (no test or measurement shows the
    /// draft's drawing equal to gs).
    fn refuse(&mut self, kind: &str) -> Painted {
        if self.gs_stop {
            self.notes
                .push(Bucket::Repair, "pdf.gs_repair", kind.to_string());
            return Painted::Refused;
        }
        self.notes
            .push(Bucket::Drawn, "pdf.gs_repair", kind.to_string());
        Painted::Cancelled
    }

    /// A gs complaint whose drawing is the 'draft' one, as gs draws it (a tint function that
    /// leaves fewer results than outputs, ISO 32000-2 §7.10.1): a `pdf.gs_repair` note that
    /// never refuses the page.
    fn drawn(&mut self, kind: &str) {
        self.notes
            .push(Bucket::Drawn, "pdf.gs_repair", format!("{kind}, drawn"));
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate(
        &mut self,
        prepared: &mut Prepared,
        components: &[f32],
        input: Mode,
        intent: Intent,
        flag: bool,
        mode: u8,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        match prepared {
            Prepared::Nothing => Ok(Painted::Nothing),
            Prepared::All if self.target.in_mask() || self.own_group().is_some() => {
                let t = tone(components.first().copied().unwrap_or(1.0));
                Ok(self.evaluate_all(t, out))
            }
            Prepared::All => {
                let value = path_t(tone(components.first().copied().unwrap_or(1.0)));
                for plane in 0..out.values.len() {
                    out.set(plane, value);
                }
                out.draw_all();
                Ok(Painted::Ink)
            }
            Prepared::Dropped => {
                // D5, O7: without the flag — zeros into all planes, it is not drawn itself; under
                // the flag — nothing.
                if flag {
                    return Ok(Painted::Nothing);
                }
                out.draw_all();
                Ok(Painted::Ink)
            }
            Prepared::Unready(kind) => {
                // A kind the engine does not draw yet (`R5+`): the object left out, its record
                // `unmodelled` (the painter's) taking this note.
                let kind = *kind;
                self.notes.push(
                    Bucket::Warning,
                    "render.unmodelled",
                    format!("not drawn yet: {kind}"),
                );
                Ok(Painted::Unready)
            }
            Prepared::Broken(kind) => {
                let kind = *kind;
                self.note("pdf.content", kind);
                Ok(Painted::Nothing)
            }
            Prepared::Refused { kind, fallback } => {
                // A marked use takes the zero-padded table, with no note of its own.
                if self.padded
                    && kind.as_str() == SHORT_TABLE
                    && let Fallback::Space(space) = fallback
                {
                    return self.evaluate(space, components, input, intent, flag, mode, out);
                }
                if !self.draft {
                    return Ok(self.refuse(kind));
                }
                match fallback {
                    Fallback::Skip => {
                        self.note("render.draft", format!("draft: drawing skipped ({kind})"));
                        Ok(Painted::Nothing)
                    }
                    Fallback::Space(space) => {
                        self.evaluate(space, components, input, intent, flag, mode, out)
                    }
                }
            }
            Prepared::Leaf(leaf) => {
                let path = if input == Mode::Normal {
                    Path::K
                } else {
                    Path::C
                };
                let values = match self.values(leaf, components, input, intent, path)? {
                    Ok(values) => values,
                    Err(kind) => {
                        return self
                            .leaf_failed(leaf, kind, components, input, intent, flag, mode, out);
                    }
                };
                for (plane, value) in values.iter().enumerate() {
                    out.set(plane, *value);
                }
                if !flag {
                    out.draw_all();
                    return Ok(Painted::Ink);
                }
                match leaf.family {
                    // S9, ISO 32000-1 §8.6.7: with OPM 1 the plane keeps only the tone '0.0' of the
                    // component; gs keeps also a tone up to 0.5/255 (§6.2, O1).
                    _ if mode == 1 && input == Mode::Normal && self.opm_acts(leaf) => {
                        self.opm1 = true;
                        let mut any = false;
                        let mut faint = false;
                        for (plane, &c) in components.iter().take(4).enumerate() {
                            if c > 0.0 {
                                out.draw(plane);
                                any = true;
                                faint |= f64::from(c) <= OPM_THRESHOLD;
                            }
                        }
                        if faint {
                            self.note(
                                BY_STANDARD,
                                "by the standard (ISO 32000-1 §8.6.7): a CMYK component in (0; 0.5/255] under OPM 1 is drawn: the plane keeps only 0.0",
                            );
                        }
                        Ok(if any { Painted::Ink } else { Painted::Nothing })
                    }
                    _ => {
                        out.draw_process();
                        Ok(Painted::Ink)
                    }
                }
            }
            Prepared::Indexed(indexed) => {
                self.evaluate_indexed(indexed, components, intent, flag, mode, out)
            }
            Prepared::Direct(direct) => self.evaluate_direct(direct, components, intent, flag, out),
            Prepared::Alternate(alternate) => {
                if alternate.standard {
                    self.note(BY_STANDARD, PROCESS_IN_GROUP_NOTE);
                }
                let mut tones = std::mem::take(&mut self.scratch.tones);
                let mut outputs = std::mem::take(&mut self.scratch.outputs);
                tones.clear();
                let mut held = Vec::new();
                let components = clamped_first(components, &alternate.first, &mut held);
                tones.extend(components.iter().map(|&c| tone(c)));
                outputs.clear();
                outputs.resize(alternate.function.outputs(), 0.0);
                let result = self.alternate_values(alternate, &tones, &mut outputs, intent);
                self.scratch.tones = tones;
                self.scratch.outputs = outputs;
                let values = match result? {
                    Ok(values) => values,
                    Err(painted) => return Ok(painted),
                };
                for (plane, value) in values.iter().enumerate() {
                    out.set(plane, *value);
                }
                // S10, ISO 32000-1 §8.6.7: under the flag 'erasing actions shall not be performed;
                // anything previously painted in other colorants is left undisturbed' — the process
                // colourants of the alternate are drawn, the spot colourants are kept. gs through
                // the alternate switches overprint off and knocks out all planes (§2.3 item 6,
                // §6.2, O4).
                if flag {
                    self.note(
                        BY_STANDARD,
                        "by the standard (ISO 32000-1 §8.6.7): Separation or DeviceN through the alternate under OP: the process colourants are drawn, the others are kept",
                    );
                    out.draw_process();
                } else {
                    out.draw_all();
                }
                Ok(Painted::Ink)
            }
        }
    }

    /// The values through the alternate (§2.3): the tint function, then the leaf by path C;
    /// `Ok(Err)` is the outcome of drawing at a function or link error (a refusal, in 'draft' a
    /// cancellation).
    fn alternate_values(
        &mut self,
        alternate: &mut Alternate,
        tones: &[f32],
        outputs: &mut [f32],
        intent: Intent,
    ) -> Result<Result<[u16; 4], Painted>, Error> {
        if let Err(fault) = self.eval_function(&alternate.function, tones, outputs)? {
            let kind = format!("error evaluating the tint function: {}", fault.name());
            // A fault in evaluation (ISO 32000-2 7.10.5 names no outcome): drawn as gs draws it,
            // the object left out with the drawn kind's note (measure `p4` `fn_err_*`). The stop
            // variant keeps the refusal of a fill or stroke, where gs stops; an image or shading
            // is left out as without it (gs draws on).
            if fault != Fault::FewResults && self.filling && self.gs_stop {
                if self.draft {
                    return Ok(Err(Painted::Cancelled));
                }
                return Ok(Err(self.refuse(&format!("{kind}{}", ifpdf_model::GS_STOP))));
            }
            self.drawn(&kind);
            self.tint_fault = fault != Fault::FewResults;
            return Ok(Err(Painted::Cancelled));
        }
        match self.values(
            &mut alternate.leaf,
            outputs,
            Mode::Alternate,
            intent,
            Path::C,
        )? {
            Ok(values) => Ok(Ok(values)),
            Err(_) if self.draft => Ok(Err(Painted::Cancelled)),
            Err(kind) => Ok(Err(self.refuse(kind))),
        }
    }

    /// The leaf link is not built (a broken file profile): a gs complaint; in 'draft' Device* by
    /// the number of components (§4.5).
    #[allow(clippy::too_many_arguments)]
    fn leaf_failed(
        &mut self,
        leaf: &Leaf,
        kind: &'static str,
        components: &[f32],
        input: Mode,
        intent: Intent,
        flag: bool,
        mode: u8,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        if !self.draft {
            return Ok(self.refuse(kind));
        }
        let mut fallback = self.device_leaf(leaf.channels());
        self.evaluate(&mut fallback, components, input, intent, flag, mode, out)
    }

    /// One evaluation: the `function_ops` charge ([`Converter::charge_function`]), the call, the
    /// notes of its quirks; the quirks are returned for a caller that keeps the value.
    ///
    fn eval_function(
        &mut self,
        function: &Function,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<Result<Quirks, Fault>, Error> {
        self.charge_function(function)?;
        match function.eval(input, output, self.reading) {
            Ok(quirks) => {
                match &mut self.told {
                    Some(told) => told.push(quirks),
                    None => self.quirks(quirks),
                }
                Ok(Ok(quirks))
            }
            Err(fault) => Ok(Err(fault)),
        }
    }

    /// The `function_ops` charge of one call of `function`; beyond the limit a `Limit` error.
    fn charge_function(&mut self, function: &Function) -> Result<(), Error> {
        let cost = function.cost();
        if cost > self.ops_left {
            return Err(Error::Limit {
                what: "function_ops",
                need: self.spent.function_ops.saturating_add(cost),
                limit: self.limits.function_ops,
            });
        }
        self.ops_left -= cost;
        self.spent.function_ops += cost;
        Ok(())
    }

    fn evaluate_indexed(
        &mut self,
        indexed: &mut Indexed,
        components: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        if std::mem::take(&mut self.entry) {
            return self.indexed_entry(indexed, components, intent, flag, mode, out);
        }
        let mut held = Vec::new();
        let components = clamped_first(components, &indexed.first, &mut held);
        // S7: the index by the standard from the number of the component; where gs would decide
        // differently — a record.
        let v = components.first().copied().unwrap_or(0.0);
        let index = usize::from(indexed_index(f64::from(v), indexed.hival));
        if index != usize::from(gs_indexed_index(v, indexed.hival)) {
            self.note(BY_STANDARD, INDEX_NOTE);
        }
        let width = indexed.width;
        let mut entry = std::mem::take(&mut self.scratch.entry);
        entry.clear();
        entry.extend((0..width).map(|k| {
            let byte = indexed.table.get(index * width + k).copied().unwrap_or(0);
            (f64::from(byte) * (1.0 / 255.0)) as f32
        }));
        let result = self.indexed_entry(indexed, &entry, intent, flag, mode, out);
        self.scratch.entry = entry;
        result
    }

    /// Drawing the Indexed entry `entry`: the base by path C. C8, ISO 32000-1 §8.6.7: OPM 1 'shall
    /// not apply … to … conversions from some other colour space' and acts only when DeviceCMYK is
    /// the current space: for Indexed with a CMYK base under the flag, C, M, Y, K of the entry are
    /// drawn, as at OPM 0 (the base leaf under `Mode::Indexed` is `draw_process`). gs (§6.2, O1)
    /// takes the index for the cyan component: index 0 draws nothing, the others only C, with a
    /// `pdf.by_standard` warning about the difference.
    #[allow(clippy::too_many_arguments)]
    fn indexed_entry(
        &mut self,
        indexed: &mut Indexed,
        entry: &[f32],
        intent: Intent,
        flag: bool,
        mode: u8,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        if flag
            && mode == 1
            && let Prepared::Leaf(Leaf {
                family: Family::Cmyk { equal: true, .. },
                ..
            }) = &indexed.base
        {
            self.note(
                BY_STANDARD,
                "by the standard (ISO 32000-1 §8.6.7): Indexed with a CMYK base under OPM 1: C, M, Y, K of the entry, as under OPM 0",
            );
        }
        self.evaluate(
            &mut indexed.base,
            entry,
            Mode::Indexed,
            intent,
            flag,
            mode,
            out,
        )
    }

    fn evaluate_direct(
        &mut self,
        direct: &mut Direct,
        components: &[f32],
        intent: Intent,
        flag: bool,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        let mut held = Vec::new();
        let components = clamped_first(components, &direct.first, &mut held);
        if direct.mix.is_some() {
            return self.evaluate_mix(direct, components, intent, flag, out);
        }
        let mut written = std::mem::take(&mut self.scratch.written);
        written.clear();
        written.resize(out.values.len().div_ceil(64), 0);
        let mut process = [0u16; 4];
        // A repeated name — the first component writes (§2.2).
        for (target, &c) in direct.targets.iter().zip(components) {
            let Dest::Plane(plane) = *target else {
                continue;
            };
            let bit = 1u64 << (plane % 64);
            match written.get_mut(plane / 64) {
                Some(word) if *word & bit == 0 => *word |= bit,
                _ => continue,
            }
            let value = path_t(tone(c));
            match process.get_mut(plane) {
                Some(slot) => *slot = value,
                None => out.set(plane, value),
            }
            if flag {
                out.draw(plane);
            }
        }
        self.scratch.written = written;
        // §2.4: process ones — the output of the CMYK→CMYK link from the vector (unnamed ones — 0);
        // with identity — the vector itself. The target is a group with its own space (§6.7): spot
        // colourants — by the path T into their own channels, the process channels of the object —
        // the white of the group model. A process colourant by name does not get here: in such a
        // group it goes through the alternate (`separation`, `device_n`). In an ICCBased CMYK group
        // the process names are its components (ISO 32000-2 §11.7.2 (a)): the vector itself,
        // without a link.
        if let Target::Process(group) = &self.target
            && !group.is_plates()
        {
            let cie = self.cie_cmyk_group();
            let white = if group.additive() { u16::MAX } else { 0 };
            for (plane, value) in process.iter().enumerate() {
                out.set(plane, if cie { *value } else { white });
            }
            if !flag {
                out.draw_all();
            }
            return Ok(Painted::Ink);
        }
        let process = match &mut direct.process {
            None => process,
            Some(leaf) => match self.link_apply(leaf, &process, intent)? {
                Ok(u) => u.map(path_c),
                Err(kind) => {
                    if self.draft {
                        return Ok(Painted::Cancelled);
                    }
                    return Ok(self.refuse(kind));
                }
            },
        };
        for (plane, value) in process.iter().enumerate() {
            out.set(plane, *value);
        }
        if !flag {
            out.draw_all();
        }
        Ok(Painted::Ink)
    }

    /// NChannel with colourants that are not on the device ([`Mix`]): the device's spot colourants
    /// go by path T into their own plates, the process ones are a mix of the components and of the
    /// `/Colorants` entries, the CMYK leaf by path C; under the flag their own spot colourants and
    /// the process ones are drawn (§8.6.7, Table 148).
    fn evaluate_mix(
        &mut self,
        direct: &mut Direct,
        components: &[f32],
        intent: Intent,
        flag: bool,
        out: &mut Ink,
    ) -> Result<Painted, Error> {
        let Some(mix) = direct.mix.as_mut() else {
            return Ok(Painted::Nothing);
        };
        let mut process = [0f32; 4];
        let mut seen = [false; 4];
        let mut spots = BTreeSet::new();
        for (target, &c) in direct.targets.iter().zip(components) {
            let Dest::Plane(plane) = *target else {
                continue;
            };
            if plane < 4 {
                if let (Some(slot), Some(was)) = (process.get_mut(plane), seen.get_mut(plane))
                    && !*was
                {
                    *was = true;
                    *slot = tone(c);
                }
            } else if spots.insert(plane) {
                out.set(plane, path_t(tone(c)));
                if flag {
                    out.draw(plane);
                }
            }
        }
        let mut values = [0f32; 4];
        for (component, function) in &mix.functions {
            let t = tone(components.get(*component).copied().unwrap_or(1.0));
            if let Err(fault) = self.eval_function(function, &[t], &mut values)? {
                let kind = format!("error evaluating the tint function: {}", fault.name());
                if fault == Fault::FewResults {
                    self.drawn(&kind);
                    return Ok(Painted::Cancelled);
                }
                if self.draft {
                    return Ok(Painted::Cancelled);
                }
                return Ok(self.refuse(&kind));
            }
            for (slot, value) in process.iter_mut().zip(values) {
                *slot = blend_process(*slot, value);
            }
        }
        // A CMYK part of no ink is skipped, so a lone colourant equals its Separation.
        let mut values = None;
        if mix.own.is_empty() || process.iter().any(|&c| c != 0.0) {
            match self.values(&mut mix.leaf, &process, Mode::Alternate, intent, Path::C)? {
                Ok(cmyk) => values = Some(cmyk),
                Err(_) if self.draft => return Ok(Painted::Cancelled),
                Err(kind) => return Ok(self.refuse(kind)),
            }
        }
        let additive = match &self.target {
            Target::Planes => false,
            Target::Process(group) => group.additive(),
            Target::MaskGray => true,
        };
        for (component, function, leaf) in &mut mix.own {
            let t = tone(components.get(*component).copied().unwrap_or(1.0));
            let mut outputs = [0f32; 4];
            if let Err(fault) = self.eval_function(function, &[t], &mut outputs)? {
                let kind = format!("error evaluating the tint function: {}", fault.name());
                if fault == Fault::FewResults {
                    self.drawn(&kind);
                    return Ok(Painted::Cancelled);
                }
                if self.draft {
                    return Ok(Painted::Cancelled);
                }
                return Ok(self.refuse(&kind));
            }
            let outputs = outputs.get(..leaf.channels()).unwrap_or(&outputs);
            let own = match self.values(leaf, outputs, Mode::Alternate, intent, Path::C)? {
                Ok(own) => own,
                Err(_) if self.draft => return Ok(Painted::Cancelled),
                Err(kind) => return Ok(self.refuse(kind)),
            };
            values = Some(match values {
                None => own,
                Some(mut mixed) => {
                    for (slot, value) in mixed.iter_mut().zip(own) {
                        *slot = blend_target(*slot, value, additive);
                    }
                    mixed
                }
            });
        }
        let values = values.unwrap_or_default();
        for (plane, value) in values.iter().enumerate() {
            out.set(plane, *value);
        }
        if flag {
            out.draw_process();
        } else {
            out.draw_all();
        }
        Ok(Painted::Ink)
    }

    /// The leaf values in the target: the plates are [`Converter::leaf_values`]; a group is the
    /// leaf profile → the group profile; a mask is the mask Device profile by the leaf model. The
    /// path is the same as for the plates.
    fn values(
        &mut self,
        leaf: &mut Leaf,
        components: &[f32],
        input: Mode,
        intent: Intent,
        path: Path,
    ) -> Result<Result<[u16; 4], &'static str>, Error> {
        self.exact_out = None;
        let out = self.values_one(leaf, components, input, intent, path)?;
        self.mark_twin(leaf, components, input, intent, path, &out, false);
        Ok(self.exact_values(out))
    }

    /// A mark of kind Ts2 or Ts3: for a leaf with a twin by the gs rule, the same components by the
    /// twin and a comparison of the values at 8 and 16 bits. Both marks are already set at the
    /// computation: the twin is not computed. A twin error (the `links` limit or the cache) goes
    /// without a mark: the count does not change the outcome of drawing.
    ///
    #[allow(clippy::too_many_arguments)]
    fn mark_twin(
        &mut self,
        leaf: &mut Leaf,
        components: &[f32],
        input: Mode,
        intent: Intent,
        path: Path,
        out: &Result<[u16; 4], &'static str>,
        planes: bool,
    ) {
        let Ok(standard) = out else {
            return;
        };
        let Some(mut twin) = leaf.gs.take() else {
            return;
        };
        let both = twin.marks[0] | twin.marks[1];
        if self.gray_mark & both != both {
            let mark = self.gray_mark;
            self.twin = true;
            let gs = if planes {
                self.leaf_values_one(&mut twin.leaf, components, input, intent, path)
            } else {
                self.values_one(&mut twin.leaf, components, input, intent, path)
            };
            self.twin = false;
            self.gray_mark = mark;
            if let Ok(Ok(gs)) = gs {
                self.mark_kind(twin.marks, *standard, gs, path);
            }
        }
        leaf.gs = Some(twin);
    }

    /// A mark of kind `marks` (Ts2, Ts3): the values of the plate or buffer (cv or frac by the path
    /// `path`) by the standard and by the gs rule differ at 8 or 16 bits.
    fn mark_kind(&mut self, marks: [u16; 2], standard: [u16; 4], gs: [u16; 4], path: Path) {
        let cv = |v: u16| match path {
            Path::Frac => quant::cv(v),
            _ => v,
        };
        for (a, b) in standard.into_iter().zip(gs) {
            let (a, b) = (cv(a), cv(b));
            if quant::eight(a) != quant::eight(b) {
                self.gray_mark |= marks[0];
            }
            if a != b {
                self.gray_mark |= marks[1];
            }
        }
    }

    /// The target a colour of `leaf` goes to: the converter's, but for a Device leaf on the plates
    /// under a CIE-based ancestor of its component count (ISO 32000-2 §11.7.2 (b)) that ancestor.
    ///
    fn leaf_target(&self, leaf: &Leaf) -> Target {
        match (&self.target, &self.planes_near) {
            (Target::Planes, Some(space))
                if device_model(leaf).is_some_and(|model| space.near(model).is_some()) =>
            {
                Target::Process(space.clone())
            }
            (target, _) => target.clone(),
        }
    }

    /// [`Converter::values`] without a twin mark.
    fn values_one(
        &mut self,
        leaf: &mut Leaf,
        components: &[f32],
        input: Mode,
        intent: Intent,
        path: Path,
    ) -> Result<Result<[u16; 4], &'static str>, Error> {
        let target = self.leaf_target(leaf);
        if matches!(target, Target::Planes) {
            return self.leaf_values_one(leaf, components, input, intent, path);
        }
        let quantize = |u: u16| match path {
            Path::K => path_k(u),
            Path::C => path_c(u),
            Path::Frac => quant::frac_c(u),
        };
        let gray = matches!(leaf.way, Way::Gray | Way::GrayProfile | Way::Curve);
        let mut from = leaf_from(leaf);
        let u = self.unit_inputs(leaf, components, input);
        let channels = leaf.channels().min(4);
        let u = u.get(..channels).unwrap_or(&u[..]);
        match target {
            // Answered above.
            Target::Planes => self.leaf_values_one(leaf, components, input, intent, path),
            Target::MaskGray => {
                if let Some(link) = self.replaced_link(leaf, crate::link::Model::Gray, intent)? {
                    let values = self.replaced_values(&link, u, 1, intent);
                    return Ok(values.map(|values| values.map(quantize)));
                }
                let model = mask_model(&from);
                let profiles = match crate::mask::profiles() {
                    Ok(profiles) => profiles,
                    Err(_) => return Ok(Err("mask profiles are not built")),
                };
                let link = match profiles.device(model, intent) {
                    Ok(link) => link,
                    Err(_) => return Ok(Err("mask link is not built")),
                };
                let mut v = [0u16; 1];
                if link.apply(u, &mut v).is_err() {
                    return Ok(Err("colour transform link failed"));
                }
                Ok(Ok([quantize(v[0]), 0, 0, 0]))
            }
            Target::Process(group) => {
                if group.is_mask()
                    && let Some(link) = self.replaced_link(leaf, group.model(), intent)?
                {
                    let values = self.replaced_values(&link, u, group.channels(), intent);
                    if let Ok(values) = &values {
                        self.keep_exact(values);
                    }
                    return Ok(values.map(|values| values.map(quantize)));
                }
                let near = near_from(leaf, &group);
                let substituted = near.is_some();
                if let Some(near) = near {
                    if !self.same_from(&from, &near) {
                        add2(&mut self.spent.group_cie, [1, 1]);
                    }
                    from = near;
                }
                // Gray in a CMYK group — only K of the gray curve (rule 11); in a mask group gray —
                // and ICCBased by the number of components (measurement of step 6, A3
                // `ShM-5-cmyk-gray`). By the standard — K = 1 − g, as on plates; the curve — the gs
                // rule Ts1.
                let device_gray = matches!(leaf.way, Way::Gray);
                let gray = !substituted
                    && (gray || (group.is_mask() && mask_model(&from) == crate::link::Model::Gray));
                if gray && group.model() == crate::link::Model::Cmyk {
                    if device_gray && !self.gray_curve && !group.is_mask() {
                        let components = self.unit_components(leaf, components, input);
                        return Ok(Ok(self.gray_standard(&components, intent, path)));
                    }
                    let g = u.first().copied().unwrap_or(0);
                    return Ok(Ok([0, 0, 0, quantize(quant::gray_v(g, intent))]));
                }
                // DeviceCMYK (device CMYK) in a DeviceGray group — ISO 32000-2 §10.4.2.3
                // (interpretation 10); by the gs rule Ts1 — the link output → sGrey. The Ts1 event
                // — gray by the formula against gray by the link at the depth of the buffer.
                // `equal` alone may be the equality to the output under a composed proof.
                if !substituted
                    && self.profiles.cmyk_identity()
                    && matches!(group.kind, SpaceKind::Gray)
                    && matches!(
                        leaf.family,
                        Family::Cmyk {
                            equal: true,
                            device: true
                        }
                    )
                    && !self.gray_curve
                {
                    let components = self.unit_components(leaf, components, input);
                    let standard = [quantize(unit(cmyk_gray(&components))), 0, 0, 0];
                    let mut gs = [0u16; 4];
                    if let Ok(link) = self.target_link(&from, &group, intent, self.keep)?
                        && link.apply(u, &mut gs[..1]).is_ok()
                    {
                        self.mark_gray(standard, gs.map(quantize), path, false, false, MARK_EXACT);
                    }
                    return Ok(Ok(standard));
                }
                let mut out = [0u16; 4];
                // A Device space of the RGB or gray device — without a link and without a path: cv
                // = ⌊v·65535⌋.
                if !substituted && device_direct(leaf, &group, &self.profiles) {
                    for (slot, &value) in out.iter_mut().zip(u) {
                        *slot = value;
                    }
                    return Ok(Ok(out));
                }
                // Lab in a nested mask group of the service RGB.
                if group.is_mask()
                    && group.model() == crate::link::Model::Rgb
                    && let Some(values) = mask_rgb_unlinked(mask_model(&from), u, intent)
                {
                    return Ok(values.map(|values| values.map(quantize)));
                }
                let same = same_space(&from, &group)
                    || self.composed.as_ref().is_some_and(|composed| {
                        self.is_page_space(&group) && self.source_id(&from) == Some(composed.proof)
                    });
                if same {
                    for (slot, &value) in out.iter_mut().zip(u) {
                        *slot = quantize(value);
                    }
                    self.keep_exact(u);
                    return Ok(Ok(out));
                }
                let keep = self.object_keep(Some(&group), intent);
                let link = match self.target_link(&from, &group, intent, keep)? {
                    Ok(link) => link,
                    Err(kind) => return Ok(Err(kind)),
                };
                // Own keep-black rule on a link to a CMYK group (not a mask group).
                if group.model() == crate::link::Model::Cmyk
                    && !group.is_mask()
                    && let Some(model) = self.leaf_model(leaf)
                    && let Some(fixed) = self.keep_fix(model, u, input, intent)
                {
                    return Ok(Ok(fixed.map(quantize)));
                }
                let n = group.channels();
                if link.apply(u, out.get_mut(..n).unwrap_or(&mut [])).is_err() {
                    return Ok(Err("colour transform link failed"));
                }
                if link.differs_from_lcms() {
                    add2(&mut self.spent.bpc_iso, [1, 1]);
                }
                self.count_bpc_key(intent, false);
                let values = out.map(quantize);
                if group.model() == crate::link::Model::Cmyk && !group.is_mask() {
                    let g = u.first().copied().unwrap_or(0);
                    self.mark_gray_profile(leaf, g, values, intent, path);
                }
                self.keep_exact(&out);
                Ok(Ok(values))
            }
        }
    }

    /// The colour `u` by the link of [`Converter::replaced_link`] into `n` channels, before the
    /// path, with the counts of a link of [`Converter::target_link`].
    fn replaced_values(
        &mut self,
        link: &Held,
        u: &[u16],
        n: usize,
        intent: Intent,
    ) -> Result<[u16; 4], &'static str> {
        let mut out = [0u16; 4];
        if link.apply(u, out.get_mut(..n).unwrap_or(&mut [])).is_err() {
            return Err("colour transform link failed");
        }
        if link.differs_from_lcms() {
            add2(&mut self.spent.bpc_iso, [1, 1]);
        }
        self.count_bpc_key(intent, false);
        Ok(out)
    }

    /// OPM 1 acts on a paint of `leaf` (§8.6.7, S9): DeviceCMYK and an ICCBased byte-equal to the
    /// output. In an ICCBased CMYK group (ISO 32000-2 §11.7.2 (a)) — DeviceCMYK only: "the full
    /// semantics of DeviceCMYK shall still apply, including overprinting", an ICCBased CMYK has
    /// no OPM. Not counted: gs does the same. The caller checks OPM 1 and the normal input.
    ///
    fn opm_acts(&self, leaf: &Leaf) -> bool {
        let before = matches!(leaf.family, Family::Cmyk { equal: true, .. });
        if !self.cie_cmyk_group() {
            return before;
        }
        matches!(leaf.family, Family::Cmyk { .. }) && leaf.device
    }

    /// Own keep-black correction ([`crate::keep::fix`]): only for a paint colour
    /// ([`Converter::compute`]), on the top leaf of the space (`Mode::Normal`: not the
    /// Indexed base, the alternate or process components of DeviceN), not at Absolute (T13).
    /// The caller checks the CMYK destination.
    fn keep_fix(&self, model: Model, u: &[u16], input: Mode, intent: Intent) -> Option<[u16; 4]> {
        if !self.paint || input != Mode::Normal || intent == Intent::AbsoluteColorimetric {
            return None;
        }
        crate::keep::fix(self.black, model, u)
    }

    /// Model of a leaf that goes by a link (own keep-black rule): the link's model; identity —
    /// the output's; DeviceGray and the grey curve — `None` (K is already 1 − g).
    fn leaf_model(&self, leaf: &Leaf) -> Option<Model> {
        match &leaf.way {
            Way::Link { model, .. } => Some(*model),
            Way::Identity { .. } => Some(icc_model(self.device)),
            Way::GrayProfile => Some(Model::Gray),
            Way::Gray | Way::Curve => None,
        }
    }

    /// `gray: KOnly`: ICCBased N = 1 with `/Range` [0 1] or without it, and CalGray, are read as
    /// DeviceGray. Not in soft masks (their targets have their own cache keys). An ICCBased goes
    /// as `OFF` without a profile stream, with another `/Range`, or when its profile is refused at
    /// `OFF` (the stream or the header does not decode, the profile is not grey); a CalGray goes
    /// as `OFF` when its points are refused at `OFF` ([`Converter::cal_points`]): a mode does not
    /// change which inputs are refused. The profile is read through the page cache, as
    /// [`Converter::group_space`] and the preparation of the space read it.
    ///
    ///
    pub fn gray_replaced(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        if !self.black.gray_device() || self.target.in_mask() {
            return Ok(false);
        }
        match space {
            ColorSpace::CalGray(src) => Ok(self.cal_points(&node_of(src), true)?.is_ok()),
            ColorSpace::IccBased {
                n: 1,
                p: None,
                profile,
                ..
            } => {
                // A held profile has no `/Range`: the default [0 1].
                if let Some(value) = profile.value() {
                    let node = Node::Value(value.clone());
                    if self.key_of(&node, b"Range")?.is_some()
                        && self.numbers(&node, b"Range")?.as_deref() != Some(&[0.0, 1.0][..])
                    {
                        return Ok(false);
                    }
                }
                Ok(self
                    .load_src(profile)?
                    .is_ok_and(|loaded| loaded.model() == crate::link::Model::Gray))
            }
            _ => Ok(false),
        }
    }

    /// Whether [`Options::icc_cmyk`] reads `space` as DeviceCMYK: an ICCBased of four components,
    /// outside a soft mask, with `/Range` [0 1] four times or without it, whose profile loads, is a
    /// CMYK one, and has a version and a class [`Converter::icc_profile`] accepts. Any other
    /// ICCBased stays what it is, with the notes and refusals of [`crate::IccCmyk::Convert`]. A
    /// profile whose link would not be built is read as DeviceCMYK: no link is asked for.
    ///
    pub fn cmyk_replaced(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        match space {
            ColorSpace::IccBased {
                n: 4,
                p: None,
                profile,
                ..
            } => self.cmyk_profile_replaced(profile),
            _ => Ok(false),
        }
    }

    /// [`Converter::cmyk_replaced`] of a space of four components by its profile.
    fn cmyk_profile_replaced(&mut self, profile: &Src) -> Result<bool, Error> {
        if self.icc_cmyk == crate::IccCmyk::Convert || self.target.in_mask() {
            return Ok(false);
        }
        // A held profile has no `/Range`: the default.
        if let Some(value) = profile.value() {
            let node = Node::Value(value.clone());
            if self.key_of(&node, b"Range")?.is_some()
                && self.numbers(&node, b"Range")?.as_deref()
                    != Some(&[0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0][..])
            {
                return Ok(false);
            }
        }
        let Ok(loaded) = self.load_src(profile)? else {
            return Ok(false);
        };
        Ok(loaded.unsupported().is_none()
            && loaded.profile.color_space() == ifpdf_icc::ColorSpace::Cmyk
            && self.icc_cmyk.takes(loaded.id.bytes()))
    }

    /// [`Converter::cmyk_replaced`] of a space the file gives as an array `[/ICCBased stream]`, not
    /// parsed; its `/N` is the stream's.
    fn cmyk_array_replaced(&mut self, space: &Node) -> Result<bool, Error> {
        if self.icc_cmyk == crate::IccCmyk::Convert || array_len(space).is_none() {
            return Ok(false);
        }
        let family = self.reader()?.item(space, 0)?;
        if family
            .as_ref()
            .and_then(node_object)
            .and_then(Object::as_name)
            != Some(b"ICCBased")
        {
            return Ok(false);
        }
        let Some(Node::Value(stream)) = self.reader()?.item(space, 1)? else {
            return Ok(false);
        };
        let node = Node::Value(stream.clone());
        Ok(self.number(&node, b"N")? == Some(4.0)
            && self.cmyk_profile_replaced(&Src::Value(stream))?)
    }

    /// [`Converter::cmyk_replaced`] of the value of a resource entry (a `/DefaultCMYK`).
    pub(crate) fn cmyk_value_replaced(&mut self, value: &Value) -> Result<bool, Error> {
        self.cmyk_array_replaced(&Node::Value(value.clone()))
    }

    /// What of the colours converted so far, and of the spaces marked by the caller, depends on the
    /// output profile, with the CMYK profiles met.
    pub fn output_dependence(&self) -> &OutputDependence {
        &self.dependence
    }

    /// The plates depend on the output profile. A fork never adds the mark: it takes a space whose
    /// colour the converter it is of has converted.
    pub fn mark_plates(&mut self) {
        debug_assert!(self.doc.is_some() || self.dependence.plates);
        self.dependence.plates = true;
    }

    /// The link of an ICCBased into the output is not built: the space goes on as its alternate,
    /// and both the plates and an equivalent may go by it.
    fn mark_unlinked(&mut self) {
        self.mark_plates();
        self.dependence.equivalents = true;
    }

    /// Marks the plates for a colour of the space `prepared` painted into the target, before any
    /// link is asked for. They stay the same only where the target is the output's own space with no
    /// CIE-based one above it, and the space gives values without the output profile.
    fn mark_space(&mut self, prepared: &Prepared) {
        if self.dependence.plates {
            return;
        }
        let own = match &self.target {
            Target::MaskGray => return,
            Target::Process(group) if group.is_mask() => return,
            Target::Process(group) => group.is_plates() && group.near.iter().all(Option::is_none),
            Target::Planes => self.planes_near.is_none(),
        };
        if !own || prepared_depends(prepared, self.gray_curve) {
            self.mark_plates();
        }
    }

    fn leaf_depends(&self, leaf: &Leaf) -> bool {
        leaf_depends(leaf, self.gray_curve)
    }

    /// The output profile of the page, whatever set is active.
    fn page_output(&self) -> &[u8] {
        if let Some(composed) = &self.composed {
            return composed.proofed.output();
        }
        match self.sets.first() {
            Some(page) if self.active != 0 => page.profiles.output(),
            _ => self.profiles.output(),
        }
    }

    /// A space with the profile `loaded` is met outside a soft mask, read as DeviceCMYK where
    /// `replaced`; a profile that is not CMYK is no source.
    fn note_source(&mut self, loaded: &Arc<Loaded>, replaced: bool) {
        if self.target.in_mask() || loaded.profile.color_space() != ifpdf_icc::ColorSpace::Cmyk {
            return;
        }
        let mut dependence = std::mem::take(&mut self.dependence);
        dependence.meet(loaded, replaced, self.page_output());
        self.dependence = dependence;
    }

    /// [`Converter::note_source`] of a profile not loaded here, where it loads.
    fn note_source_of(&mut self, profile: &Src, replaced: bool) -> Result<(), Error> {
        if let Ok(loaded) = self.load_src(profile)? {
            self.note_source(&loaded, replaced);
        }
        Ok(())
    }

    /// [`Converter::cmyk_replaced`] of a space the caller reads as DeviceCMYK by itself where it is
    /// replaced: the converter never sees the space, so its profile is met here.
    pub fn read_as_device_cmyk(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        let replaced = self.cmyk_replaced(space)?;
        if replaced && let ColorSpace::IccBased { profile, .. } = space {
            self.note_source_of(profile, true)?;
        }
        Ok(replaced)
    }

    /// The `/CS` of a form, pattern, matte or page group is looked up outside a soft mask: its CMYK
    /// profile is met, and the plates are marked unless it is the output's own space, whatever
    /// comes of the lookup.
    pub fn mark_group_space(&mut self, space: &ColorSpace) -> Result<(), Error> {
        if self.target.in_mask() {
            return Ok(());
        }
        let replaced = self.cmyk_replaced(space)?;
        if let ColorSpace::IccBased { n: 4, profile, .. } = space {
            self.note_source_of(profile, replaced)?;
        }
        let cmyk = replaced || matches!(space, ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_));
        if !(cmyk && self.profiles.cmyk_identity()) {
            self.mark_plates();
        }
        Ok(())
    }

    /// [`Converter::mark_group_space`] of the `/CS` of the page group: a DeviceCMYK (CalCMYK too,
    /// ISO 32000-2 8.6.5.1) is not the output's own under a `/DefaultCMYK` of the page's `resources` that [`Options::icc_cmyk`]
    /// does not replace.
    pub fn mark_page_space(
        &mut self,
        resources: &ifpdf_model::Resources<'_>,
        space: &ColorSpace,
    ) -> Result<(), Error> {
        if matches!(space, ColorSpace::DeviceCMYK | ColorSpace::CalCMYK(_)) {
            let found = resources
                .lookup(ifpdf_model::Category::ColorSpace, b"DefaultCMYK")
                .map_err(Error::Pdf)?;
            if let Some(value) = found.value
                && !self.cmyk_value_replaced(&value)?
            {
                self.mark_plates();
            }
        }
        self.mark_group_space(space)
    }

    /// The values C, M, Y, K of a leaf (cv) by the path `path`; `Ok(Err)`: the link is not built.
    /// For a leaf with a twin by the gs rule, the kind mark ([`Converter::mark_twin`]).
    fn leaf_values(
        &mut self,
        leaf: &mut Leaf,
        components: &[f32],
        input: Mode,
        intent: Intent,
        path: Path,
    ) -> Result<Result<[u16; 4], &'static str>, Error> {
        self.exact_out = None;
        let out = self.leaf_values_one(leaf, components, input, intent, path)?;
        self.mark_twin(leaf, components, input, intent, path, &out, true);
        Ok(self.exact_values(out))
    }

    /// Under [`Converter::image_exact`] (not for the twin of the gs rule): `u` is the 16-bit
    /// transform output u′ of the values about to be returned, before the frac step of the path.
    fn keep_exact(&mut self, u: &[u16]) {
        if self.exact && !self.twin {
            let mut kept = [0u16; 4];
            for (slot, &value) in kept.iter_mut().zip(u) {
                *slot = value;
            }
            self.exact_out = Some(kept);
        }
    }

    /// The values of a leaf: u′ where [`Converter::keep_exact`] kept it, else `out`.
    fn exact_values(
        &mut self,
        out: Result<[u16; 4], &'static str>,
    ) -> Result<[u16; 4], &'static str> {
        match (out, self.exact_out.take()) {
            (Ok(_), Some(exact)) => Ok(exact),
            (out, _) => out,
        }
    }

    /// [`Converter::leaf_values`] without a twin mark.
    fn leaf_values_one(
        &mut self,
        leaf: &mut Leaf,
        components: &[f32],
        input: Mode,
        intent: Intent,
        path: Path,
    ) -> Result<Result<[u16; 4], &'static str>, Error> {
        let quantize = |u: u16| match path {
            Path::K => path_k(u),
            Path::C => path_c(u),
            Path::Frac => quant::frac_c(u),
        };
        match &leaf.way {
            Way::Gray if !self.gray_curve => {
                let components = self.unit_components(leaf, components, input);
                Ok(Ok(self.gray_standard(&components, intent, path)))
            }
            Way::Gray | Way::GrayProfile | Way::Curve => {
                let g = self
                    .unit_inputs(leaf, components, input)
                    .first()
                    .copied()
                    .unwrap_or(0);
                let way = match leaf.way {
                    Way::Gray => self.gray_way(intent, GrayWay::Curve),
                    Way::GrayProfile => self.gray_way(intent, GrayWay::Link),
                    _ => GrayWay::Curve,
                };
                match way {
                    GrayWay::Curve => {
                        let v = quant::gray_v(g, intent);
                        Ok(Ok([0, 0, 0, quantize(v)]))
                    }
                    // ICCBased N = 1 by the link of the page grey (Ts1): K is not 1 − g there, so
                    // the own rule acts; DeviceGray on this way is composite, no rule. The link
                    // goes first: its refusal stays as at `OFF` (ruling of 2026-12-06).
                    GrayWay::Link if matches!(leaf.way, Way::GrayProfile) => {
                        let out = match self.gray_link(g, intent) {
                            Ok(out) => out,
                            Err(kind) => return Ok(Err(kind)),
                        };
                        let fixed = self.keep_fix(Model::Gray, &[g], input, intent);
                        Ok(Ok(fixed.unwrap_or(out).map(quantize)))
                    }
                    GrayWay::Link => Ok(self.gray_link(g, intent).map(|out| out.map(quantize))),
                }
            }
            Way::Identity { .. } => {
                let u = self.unit_inputs(leaf, components, input);
                let mut out = [0u16; 4];
                for (slot, value) in out.iter_mut().zip(u) {
                    *slot = quantize(value);
                }
                self.keep_exact(&u);
                Ok(Ok(out))
            }
            Way::Link { model, .. } => {
                let model = *model;
                let u = self.unit_inputs(leaf, components, input);
                let channels = leaf.channels().min(4);
                // The link goes first, as in `values_one`: a link lcms cannot build is refused
                // as at `OFF` (a mode does not change which inputs are refused, ruling of
                // 2026-12-06); the own rule then replaces the values.
                let out = match self.link_apply(leaf, &u, intent)? {
                    Ok(out) => out,
                    Err(kind) => return Ok(Err(kind)),
                };
                if self.device == crate::link::Model::Cmyk
                    && let Some(fixed) =
                        self.keep_fix(model, u.get(..channels).unwrap_or(&u), input, intent)
                {
                    self.keep_exact(&fixed);
                    return Ok(Ok(fixed.map(quantize)));
                }
                let values = out.map(quantize);
                self.mark_gray_profile(leaf, u[0], values, intent, path);
                self.keep_exact(&out);
                Ok(Ok(values))
            }
        }
    }

    /// The lcms input of a leaf: u = ⌊c·65535⌋ by the kind of input (§4.3, §4.5, §4.7, L1, L2). A
    /// leaf has not more than 4 channels (Gray, RGB, Lab, CMYK); others are 0.
    fn unit_inputs(&mut self, leaf: &Leaf, components: &[f32], input: Mode) -> [u16; 4] {
        let take = |k: usize| components.get(k).copied().unwrap_or(0.0);
        let channels = leaf.channels().min(4);
        let lab = |u: [u16; 3]| [u[0], u[1], u[2], 0];
        // The components of a Lab space, L* in its range; a* and b* are clamped with the link input.
        let of_lab = |(lo, hi): (f32, f32)| {
            let l = take(0);
            let l = if l < lo {
                lo
            } else if l > hi {
                hi
            } else {
                l
            };
            [l, take(1), take(2)]
        };
        // A shading has made its value one of the ends of a reversed pair, and a second clamp would
        // turn it into the other: the value goes on as it is, to the bound of the link input after
        // the adaptation.
        let once = |pair: (f32, f32)| {
            if self.shade_raw && input == Mode::Normal && pair.0 > pair.1 {
                (f32::NEG_INFINITY, f32::INFINITY)
            } else {
                pair
            }
        };
        match (&leaf.input, input) {
            // S6, ISO 32000-1 §8.6.6.3: the record byte 'scaled to the range of the corresponding
            // colour component in the base colour space' — 0 is the minimum, 255 the maximum. A
            // component whose range coincides with the lcms input encoding ([0, 1], for Lab — L [0,
            // 100], a and b [−128, 127]) goes as in gs: u = ⌊c·65535⌋ (§4.7, L2); otherwise — the
            // value in the range of the base and the ordinary leaf input. gs does not apply the
            // `/Range` of the base (L2).
            (Input::Lab(ranges, white), Mode::Indexed) => {
                let c = [take(0), take(1), take(2)];
                let ranges = lab_entry(ranges);
                let [_, a, b] = ranges;
                let mut scaled = c;
                for (value, (lo, hi)) in scaled.iter_mut().zip(ranges) {
                    *value = lo + *value * (hi - lo);
                }
                // A white point other than D50: the value in the range of the base → Lab D50.
                //
                if let Some(white) = white {
                    let d50 = self.lab_adapted(white, scaled, a, b);
                    return lab(lab_input(d50, LAB_ENCODING[1], LAB_ENCODING[2]).0);
                }
                let (mut u, outside) = lab_input(scaled, a, b);
                for ((slot, c), (range, encoding)) in
                    u.iter_mut().zip(c).zip(ranges.iter().zip(LAB_ENCODING))
                {
                    if *range == encoding {
                        *slot = unit(c);
                    }
                }
                if outside {
                    self.note(
                        "pdf.gs_limit",
                        "Lab /Range is wider than the encoding [−128, 127] of the colour transform; the value is clamped",
                    );
                }
                lab(u)
            }
            // The alternate (ISO 32000-2 §8.6.6.4): the tint values are L*, a*, b*, clamped to
            // the Lab range of the profile, then as a Lab alternate (§2.3 item 3).
            (Input::LabProfile(_), Mode::Alternate) => {
                let value = [take(0), take(1), take(2)];
                lab(lab_alternate(value, LAB_ENCODING[1], LAB_ENCODING[2]).map(unit))
            }
            // ICCBased (Gray, RGB, CMYK profiles — components in [0, 1]): a `/Range` other than [0,
            // 1] does not correspond to the profile (§8.6.5.5 'shall match') — a broken input, as
            // gs: b/255 (`pdf.content` at preparation, `indexed`). A Lab profile (§8.6.6.3): the
            // byte into the Lab range of the profile, then its Lab encoding (ICC.1:2010 §6.3.4.2,
            // Tables 12, 13: L* [0, 100], a* and b* [−128, 127] linearly onto 0…FFFFh) — the same u =
            // ⌊c·65535⌋.
            (Input::Unit(_) | Input::LabProfile(_), Mode::Indexed) => {
                let mut out = [0u16; 4];
                for (k, slot) in out.iter_mut().enumerate().take(channels) {
                    *slot = unit(take(k));
                }
                out
            }
            (Input::Lab([l, a, b], Some(white)), Mode::Alternate) => {
                let d50 = self.lab_adapted(white, of_lab(*l), *a, *b);
                lab(lab_alternate(d50, LAB_ENCODING[1], LAB_ENCODING[2]).map(unit))
            }
            (Input::Lab([l, a, b], Some(white)), Mode::Normal) => {
                let d50 = self.lab_adapted(white, of_lab(*l), once(*a), once(*b));
                lab(lab_input(d50, LAB_ENCODING[1], LAB_ENCODING[2]).0)
            }
            (Input::Lab([l, a, b], None), Mode::Alternate) => {
                lab(lab_alternate(of_lab(*l), *a, *b).map(unit))
            }
            (Input::Lab([l, a, b], None), Mode::Normal) => {
                let (u, outside) = lab_input(of_lab(*l), once(*a), once(*b));
                if outside {
                    self.note(
                        "pdf.gs_limit",
                        "Lab /Range is wider than the encoding [−128, 127] of the colour transform; the value is clamped",
                    );
                }
                lab(u)
            }
            (Input::LabProfile(_), Mode::Normal) => {
                let (u, _) = lab_input(
                    [take(0), take(1), take(2)],
                    (-128.0, 127.0),
                    (-128.0, 127.0),
                );
                lab(u)
            }
            (Input::Unit(_), _) => {
                let mut out = [0u16; 4];
                for (k, slot) in out.iter_mut().enumerate().take(channels) {
                    let c = self.unit_component(leaf, take(k), k, input);
                    if !(0.0..=1.0).contains(&c) {
                        self.note(
                            "pdf.gs_limit",
                            "ICCBased value outside [0, 1] with a wide /Range: by the standard, clamped to the profile range",
                        );
                    }
                    *slot = unit(c);
                }
                out
            }
        }
    }

    /// The component `c`, number `k`, of a colour of a leaf of [`Input::Unit`] before it becomes 16
    /// bits, the one clamp of such a colour (ISO 32000-2 Table 65: a `/Range` constrains the colour
    /// values): below the first number of its pair it is the first, else above the second the
    /// second. Exempt are an entry of an Indexed table, an image sample where the leaf is not
    /// `bound` ([`unit`] takes it into [0, 1]), a shading value inside [0, 1], and one of a reversed
    /// pair: the shading has made it one of the ends.
    fn unit_component(&self, leaf: &Leaf, c: f32, k: usize, input: Mode) -> f32 {
        let normal = input == Mode::Normal;
        let free = input == Mode::Indexed || self.sample && normal && !leaf.bound;
        let (lo, hi) = match &leaf.input {
            Input::Unit(ranges) if !free => ranges.get(k).copied().unwrap_or((0.0, 1.0)),
            _ => (0.0, 1.0),
        };
        if self.shade_raw && normal && (lo > hi || (0.0..=1.0).contains(&c)) {
            c
        } else if c < lo {
            lo
        } else if c > hi {
            hi
        } else {
            c
        }
    }

    /// The components of a leaf by [`Converter::unit_component`], for the paths by a formula, which
    /// read the numbers before they are 16 bits.
    fn unit_components(&self, leaf: &Leaf, components: &[f32], input: Mode) -> [f32; 4] {
        std::array::from_fn(|k| {
            let c = components.get(k).copied().unwrap_or(0.0);
            self.unit_component(leaf, c, k, input)
        })
    }

    /// The leaf link for an intent: from the leaf, from the cache, or a new one (R7, R14).
    fn link_apply(
        &mut self,
        leaf: &mut Leaf,
        input: &[u16],
        intent: Intent,
    ) -> Result<Result<[u16; 4], &'static str>, Error> {
        let Way::Link {
            source,
            model,
            links,
        } = &mut leaf.way
        else {
            return Ok(Err("no link"));
        };
        let model = *model;
        let slot = leaf_slot(intent, self.link_mode(intent));
        // A leaf in a mask (the shading linearity check) — without the black mode (a mask is not
        // a colour). The target is in the key of the prepared space, the leaf mode is constant.
        //
        let keep = match self.target.in_mask() {
            true => KeepCmyk::Off,
            false => self.object_keep(None, intent),
        };
        let link = match links.get(slot).cloned().flatten() {
            Some(link) => link,
            None => {
                let built = match source {
                    Source::Default(kind) => self
                        .profiles
                        .link(*kind, intent, self.link_mode(intent), keep)
                        .map(|link| Arc::new(Held(link))),
                    Source::File(loaded) => {
                        let loaded = loaded.clone();
                        self.file_link(&loaded, model, intent, keep)?
                    }
                };
                match built {
                    Ok(link) => {
                        if let Some(entry) = links.get_mut(slot) {
                            *entry = Some(link.clone());
                        }
                        link
                    }
                    Err(kind) => return Ok(Err(kind)),
                }
            }
        };
        let mut out = [0u16; 4];
        let channels = model.channels();
        let mut padded = [0u16; 4];
        for (slot, value) in padded.iter_mut().zip(input).take(channels) {
            *slot = *value;
        }
        if link
            .apply(padded.get(..channels).unwrap_or(&padded), &mut out)
            .is_err()
        {
            return Ok(Err("colour transform link failed"));
        }
        if link.differs_from_lcms() {
            add2(&mut self.spent.bpc_iso, [1, 1]);
        }
        let proof = match source {
            Source::Default(kind) => self.profiles.proofs_kind(*kind),
            Source::File(loaded) => self.profiles.proofs(Some(loaded.id)),
        };
        self.count_bpc_key(intent, proof);
        Ok(Ok(out))
    }

    /// The file link: the cache by the profile, the intent, the black mode `keep` and the
    /// model; the build goes into the `links` count.
    fn file_link(
        &mut self,
        loaded: &Loaded,
        model: Model,
        intent: Intent,
        keep: KeepCmyk,
    ) -> Result<Result<Arc<Held>, &'static str>, Error> {
        let keep = keep.effective(model, self.profiles.own_model(Own::Output));
        let key = Key::Link(
            loaded.id,
            link_code(intent, keep, self.link_mode(intent)),
            model_code(model),
        );
        match self.cache.get(&key) {
            Some(Cached::Link(link)) => {
                if let Some(link) = link.upgrade() {
                    return Ok(Ok(link));
                }
            }
            Some(Cached::Strong(link)) => return Ok(Ok(link.clone())),
            _ => {}
        }
        self.count_link()?;
        let output = self.profiles.output_profile().map_err(Error::Profile)?;
        let limits = self.icc_limits();
        let mode = self.link_mode(intent);
        let options = icc_options(intent, mode != ifpdf_icc::BpcMode::None);
        let device = self.profiles.own_model(Own::Output);
        let proof = match self.profiles.proofs(Some(loaded.id)) {
            true => self.profiles.proof_profile().map_err(Error::Profile)?,
            false => None,
        };
        let build = || match proof {
            Some((proof, proof_model)) => crate::keep::proofed(
                &loaded.profile,
                model,
                proof,
                proof_model,
                output,
                device,
                &options,
                mode,
                keep,
                &limits,
            ),
            None => crate::keep::transform(
                &loaded.profile,
                model,
                output,
                device,
                &options,
                mode,
                keep,
                &limits,
            ),
        };
        // The shared table replaces the build alone.
        let built = match &self.table {
            Some(table) => table.link(
                LinkKey {
                    set: self.first_set + self.active,
                    key: key.clone(),
                },
                build,
            ),
            None => build().map(Arc::new),
        };
        match built {
            Ok(link) => {
                if matches!(self.target, Target::Planes) {
                    // A record is a weak reference: the memory of the link is counted by the leaf
                    // that holds it.
                    // The weak record and the leaves hold a render-local wrapper.
                    let held = Arc::new(Held(link));
                    let memory = std::mem::size_of::<Weak<Transform>>() + 16;
                    self.cache
                        .put(key, Cached::Link(Arc::downgrade(&held)), memory)?;
                    Ok(Ok(held))
                } else {
                    // The target is a group or a mask: colours go by the target link, the link into
                    // plates is taken only by the shading linearity check on a copy of the leaf,
                    // and the cache leaf does not hold it. The record holds the link itself, with
                    // its memory in the cache count — otherwise every `sh` would build it anew.
                    //
                    let link = Arc::new(Held(link));
                    let memory = link.memory() + std::mem::size_of::<Transform>() + 64;
                    self.cache.put(key, Cached::Strong(link.clone()), memory)?;
                    Ok(Ok(link))
                }
            }
            Err(error) if error.kind == ifpdf_icc::ErrorKind::Limit => Err(Error::Limit {
                what: "icc_memory",
                need: self.limits.icc_memory as u64 + 1,
                limit: self.limits.icc_memory as u64,
            }),
            Err(_) => Ok(Err("broken ICC profile: link is not built")),
        }
    }

    fn icc_limits(&self) -> ifpdf_icc::Limits {
        ifpdf_icc::Limits {
            max_profile_bytes: self.limits.profile_bytes,
            max_memory: self.limits.icc_memory,
        }
    }

    // ---- preparation ----

    /// The document; an [`fork::ImageFork`] has none, and there the error is an event, never a refusal
    /// of the page.
    fn document(&self) -> Result<&'d Document, Error> {
        self.doc
            .ok_or(Error::Profile("an image fork reads no document"))
    }

    fn reader(&mut self) -> Result<Reader<'_>, Error> {
        Ok(Reader {
            doc: self.document()?,
            limits: &self.limits,
            work: &mut self.work,
            reading: self.reading,
        })
    }

    fn resolve(&mut self, node: Node) -> Result<Option<Node>, Error> {
        self.reader()?.resolve(node)
    }

    fn key_of(&mut self, node: &Node, key: &[u8]) -> Result<Option<Node>, Error> {
        self.reader()?.key(node, key)
    }

    fn numbers(&mut self, node: &Node, key: &[u8]) -> Result<Option<Vec<f32>>, Error> {
        let Some(array) = self.key_of(node, key)? else {
            return Ok(None);
        };
        let count = match array_len(&array) {
            Some(count) => count,
            None => return Ok(None),
        };
        let mut out = Vec::with_capacity(count.min(64));
        for index in 0..count {
            let item = self.reader()?.item(&array, index)?;
            match item
                .as_ref()
                .and_then(node_object)
                .and_then(function::float)
            {
                Some(value) => out.push(value),
                None => return Ok(None),
            }
        }
        Ok(Some(out))
    }

    fn number(&mut self, node: &Node, key: &[u8]) -> Result<Option<f32>, Error> {
        Ok(self
            .key_of(node, key)?
            .as_ref()
            .and_then(node_object)
            .and_then(function::float))
    }

    /// The tint function: by object, from the cache (R6, 'the parsed cache').
    fn function(&mut self, src: &Src) -> Result<Result<Arc<Function>, Broken>, Error> {
        let node = node_of(src);
        let id = match &node {
            Node::Value(value) => match value.object() {
                Some(Object::Ref(id)) => Some(*id),
                _ => value.id(),
            },
            Node::Object(_) => None,
        };
        if let Some(id) = id
            && let Some(Cached::Function(found)) = self.cache.get(&Key::Function(id))
        {
            return Ok(found.clone());
        }
        let parsed = Function::parse(&mut self.reader()?, node)?.map(Arc::new);
        if let Ok(function) = &parsed {
            self.quirks(function.quirks());
        }
        if let Some(id) = id {
            let memory = parsed.as_ref().map_or(64, |function| function.memory());
            self.cache
                .put(Key::Function(id), Cached::Function(parsed.clone()), memory)?;
        } else if let Ok(function) = &parsed
            && function.memory() > self.limits.cache
        {
            return Err(Error::Limit {
                what: "cache",
                need: function.memory() as u64,
                limit: self.limits.cache as u64,
            });
        }
        Ok(parsed)
    }

    /// A Device* leaf by the number of components (the 'draft' fallback, §4.5).
    fn device_leaf(&mut self, channels: usize) -> Prepared {
        match channels {
            1 => self.leaf_of(&ColorSpace::DeviceGray),
            3 => self.leaf_of(&ColorSpace::DeviceRGB),
            _ => self.leaf_of(&ColorSpace::DeviceCMYK),
        }
    }

    /// A Device-space leaf (without reading a file).
    fn leaf_of(&self, space: &ColorSpace) -> Prepared {
        let unit = |n: usize| Input::Unit(vec![(0.0, 1.0); n]);
        Prepared::Leaf(match space {
            ColorSpace::DeviceGray => Leaf {
                family: Family::Gray,
                way: Way::Gray,
                input: unit(1),
                channels: 1,
                gs: None,
                device: true,
                bound: false,
                replaced: None,
            },
            ColorSpace::DeviceRGB => Leaf {
                family: Family::Other,
                way: Way::Link {
                    source: Source::Default(LinkKind::Rgb),
                    model: Model::Rgb,
                    links: Default::default(),
                },
                input: unit(3),
                channels: 3,
                gs: None,
                device: true,
                bound: false,
                replaced: None,
            },
            _ => {
                let mut leaf = self.cmyk_leaf();
                if let Family::Cmyk { device, .. } = &mut leaf.family {
                    *device = true;
                }
                leaf.device = true;
                leaf
            }
        })
    }

    /// OPM 1 acts on a CMYK source with these bytes: they are the output profile, or, on a page
    /// composed under a proof profile, either that profile or the output profile.
    fn overprints(&self, bytes: &[u8]) -> bool {
        let same = match std::ptr::eq(bytes, self.profiles.cmyk()) {
            true => self.profiles.cmyk_identity(),
            false => bytes == self.profiles.output(),
        };
        same || self
            .simulated()
            .is_some_and(|composed| bytes == composed.proofed.output())
    }

    /// DeviceCMYK (and CalCMYK, P2): the identity at `cmyk` = `output`, otherwise lcms.
    fn cmyk_leaf(&self) -> Leaf {
        // Under a proof profile DeviceCMYK equal to the output goes by the chain (item 6);
        // overprint is decided as without it (`equal`).
        let equal = self.overprints(self.profiles.cmyk());
        Leaf {
            family: Family::Cmyk {
                equal,
                device: false,
            },
            way: if self.profiles.direct(self.profiles.cmyk()) {
                Way::Identity { by_bytes: false }
            } else {
                Way::Link {
                    source: Source::Default(LinkKind::Cmyk),
                    model: Model::Cmyk,
                    links: Default::default(),
                }
            },
            input: Input::Unit(vec![(0.0, 1.0); 4]),
            channels: 4,
            gs: None,
            device: false,
            bound: false,
            replaced: None,
        }
    }

    fn prepare(&mut self, space: &ColorSpace) -> Result<Prepared, Error> {
        let mut prepared = self.prepare_space(space)?;
        // A mask inherits a colour under a default space with a Cal fault: that is no default space
        // there, as for the content of the mask, where the interpreter finds the fault. An
        // `/Alternate` is judged by its ICCBased space ([`Converter::icc_alternate`]).
        if self.replaced()
            && self.icc_depth == 0
            && let Prepared::Broken(fault) = &prepared
            && let Some(channels) = match space {
                ColorSpace::CalGray(_) => Some(1),
                ColorSpace::CalRGB(_) => Some(3),
                _ => None,
            }
        {
            let fault = fault.trim_end_matches(": the object is not drawn");
            self.notes.push(
                Bucket::Drawn,
                "pdf.gs_repair",
                format!(
                    "default colour space of a colour inherited by a soft mask group: {fault}: \
                     drawn as without it"
                ),
            );
            return Ok(self.device_leaf(channels));
        }
        // In a soft mask, and in a group nested in it, an ICCBased, CalGray or CalRGB space set
        // explicitly goes by the internal mask profile of its number of components (the decision
        // of 2026-12-01, a luminosity mask without colour management). One that replaced a Device
        // space there goes by its own profile (ISO 32000-2 §8.6.5.6, §11.5.3), the alternate of a
        // Separation or DeviceN too. A Device leaf that stands in for a profile not processed
        // stays by the number of components, and another `/Alternate` has its mark from its own
        // preparation.
        if self.replaced()
            && matches!(
                space,
                ColorSpace::IccBased { .. } | ColorSpace::CalGray(_) | ColorSpace::CalRGB(_)
            )
            && let Prepared::Leaf(leaf) = &mut prepared
            && !leaf.device
            && !leaf.bound
        {
            leaf.replaced = Some(0);
            if let Some(twin) = &mut leaf.gs {
                twin.leaf.replaced = Some(0);
            }
        }
        Ok(prepared)
    }

    fn prepare_space(&mut self, space: &ColorSpace) -> Result<Prepared, Error> {
        if self.gray_replaced(space)? {
            return Ok(self.leaf_of(&ColorSpace::DeviceGray));
        }
        if self.cmyk_replaced(space)? {
            if let ColorSpace::IccBased { profile, .. } = space {
                self.note_source_of(profile, true)?;
            }
            return Ok(self.leaf_of(&ColorSpace::DeviceCMYK));
        }
        match space {
            ColorSpace::DeviceGray
            | ColorSpace::DeviceRGB
            | ColorSpace::DeviceCMYK
            | ColorSpace::CalCMYK(_) => Ok(self.leaf_of(space)),
            ColorSpace::Pattern { .. } => Ok(Prepared::Broken(PATTERN_FORBIDDEN)),
            ColorSpace::CalGray(src) | ColorSpace::CalRGB(src) => {
                self.cal(src, matches!(space, ColorSpace::CalRGB(_)))
            }
            ColorSpace::Lab(src) => self.lab(src),
            ColorSpace::IccBased {
                n,
                p,
                alternate,
                profile,
                ..
            } => self.icc(*n, *p, alternate.as_deref(), profile),
            ColorSpace::Indexed {
                base,
                hival,
                lookup,
            } => self.indexed(base, *hival, lookup),
            ColorSpace::Separation {
                name,
                alternate,
                tint,
                cut,
            } => self.separation(name, *cut, alternate, tint),
            ColorSpace::DeviceN {
                names,
                alternate,
                tint,
                attributes,
                ..
            } => self.device_n(space, names, alternate, tint, attributes.as_ref()),
        }
    }

    /// `/WhitePoint` and `/BlackPoint` of CalRGB and CalGray (`gray`), with `/Gamma` and `/Matrix`
    /// of a CalRGB as read, or the note of the broken dictionary whose object is not drawn: one
    /// check for [`Converter::cal`] and [`Converter::gray_replaced`], the arrays read here and
    /// checked by [`ifpdf_content::cal_check`], each fault mapped onto its note. A CalGray without
    /// `/WhitePoint` is read with D50, with a `pdf.gs_repair` note ([`CALGRAY_NO_WHITE`]).
    ///
    fn cal_points(
        &mut self,
        node: &Node,
        gray: bool,
    ) -> Result<Result<CalRead, &'static str>, Error> {
        let white = self.numbers(node, b"WhitePoint")?;
        let black = self.numbers(node, b"BlackPoint")?;
        let (gamma, matrix) = if gray {
            (None, None)
        } else {
            (
                self.numbers(node, b"Gamma")?,
                self.numbers(node, b"Matrix")?,
            )
        };
        if gray && white.is_none() {
            self.notes
                .push(Bucket::Drawn, "pdf.gs_repair", CALGRAY_NO_WHITE);
        }
        let checked = ifpdf_content::cal_check(
            white.as_deref(),
            black.as_deref(),
            gamma.as_deref(),
            matrix.as_deref(),
            !gray,
        );
        let points = match checked {
            Ok(points) => points,
            // The fault's note is the interpreter's text ([`CalFault::note`]): its record carries
            // the same.
            Err(fault) => return Ok(Err(fault.note())),
        };
        Ok(Ok(CalRead {
            points: (points.white.unwrap_or(D50), points.black),
            gamma,
            matrix,
        }))
    }

    /// The parameters of a CalRGB (`rgb`) or CalGray dictionary, or the note of the broken one
    /// ([`Converter::cal_points`]): one read for the colour ([`Converter::cal`]) and the group
    /// space ([`Converter::group_space`]).
    fn cal_read(&mut self, src: &Src, rgb: bool) -> Result<Result<Cal, &'static str>, Error> {
        let node = node_of(src);
        let CalRead {
            points: (white, black),
            gamma,
            matrix,
        } = match self.cal_points(&node, !rgb)? {
            Ok(read) => read,
            Err(kind) => return Ok(Err(kind)),
        };
        let (gamma, matrix) = if rgb {
            let gamma = gamma.unwrap_or_else(|| vec![1.0; 3]);
            let matrix = match matrix {
                Some(matrix) => match <[f32; 9]>::try_from(matrix) {
                    Ok(matrix) => matrix,
                    Err(_) => return Ok(Err(CalFault::Matrix.note())),
                },
                None => [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            };
            if gamma.len() != 3 {
                return Ok(Err(CalFault::Gamma.note()));
            }
            (gamma, Some(matrix))
        } else {
            (vec![self.number(&node, b"Gamma")?.unwrap_or(1.0)], None)
        };
        Ok(Ok(Cal {
            white,
            black,
            gamma,
            matrix,
        }))
    }

    /// The profile of `cal`: by the standard ([`cal_profile`]), or by the gs rule
    /// ([`cal_profile_gs`]) with kind Ts3 in the set; loaded through the page cache.
    fn cal_loaded(&mut self, cal: &Cal) -> Result<Result<Arc<Loaded>, &'static str>, Error> {
        let bytes = if self.cal_gs {
            cal_profile_gs(cal)
        } else {
            cal_profile(cal)
        };
        self.load_bytes(Arc::from(bytes))
    }

    /// CalRGB and CalGray: a v4.4 profile by the standard ([`cal_profile`]), lcms, path K; the
    /// twin is by the profile of the gs rule ([`cal_profile_gs`]) for the Ts3 count. With kind Ts3
    /// in the set, the gs profile without a twin.
    fn cal(&mut self, src: &Src, rgb: bool) -> Result<Prepared, Error> {
        let cal = match self.cal_read(src, rgb)? {
            Ok(cal) => cal,
            Err(kind) => return Ok(Prepared::Broken(kind)),
        };
        let loaded = match self.cal_loaded(&cal)? {
            Ok(loaded) => loaded,
            Err(kind) => return Ok(Prepared::Unready(kind)),
        };
        let (model, channels) = if rgb {
            (Model::Rgb, 3)
        } else {
            (Model::Gray, 1)
        };
        let link = |loaded: Arc<Loaded>| Way::Link {
            source: Source::File(loaded),
            model,
            links: Default::default(),
        };
        let leaf = Leaf {
            family: Family::Other,
            way: link(loaded),
            input: Input::Unit(vec![(0.0, 1.0); channels]),
            channels: channels as u8,
            gs: None,
            device: false,
            bound: false,
            replaced: None,
        };
        // The twin does not change the outcome of drawing: the gs profile is not read — there is no
        // count.
        let gs = if self.cal_gs {
            None
        } else {
            match self.load_bytes(Arc::from(cal_profile_gs(&cal))) {
                Ok(Ok(loaded)) => Some(Box::new(Twin {
                    marks: MARK_CAL,
                    leaf: Leaf {
                        way: link(loaded),
                        ..leaf.clone()
                    },
                })),
                _ => None,
            }
        };
        Ok(Prepared::Leaf(Leaf { gs, ..leaf }))
    }

    /// Lab (ISO 32000-2 §8.6.5.4): the values are relative to `/WhitePoint`; a white that is not
    /// exactly the D50 PCS goes through Bradford to D50 before the lcms input ([`LabWhite`]),
    /// then the built-in link Lab D50 → output; a D50 white is the former path byte for byte. The
    /// twin is the values as Lab D50 (the gs rule) for the Ts2 count. With kind Ts2 in the set,
    /// always as D50, without a twin.
    fn lab(&mut self, src: &Src) -> Result<Prepared, Error> {
        let node = node_of(src);
        let white = match self.numbers(&node, b"WhitePoint")?.as_deref() {
            Some(&[x, y, z]) => Some([x, y, z]),
            _ => None,
        };
        let (a, b) = self.lab_range(&node)?;
        let adapt = match white {
            Some(white) if !is_d50(white) && !self.lab_d50 => Some(Box::new(LabWhite::new(white))),
            Some(_) => None,
            None => {
                self.note(
                    "pdf.content",
                    "Lab without a /WhitePoint of three numbers (standard: required, ISO 32000-2 §8.6.5.4): values as for Lab D50",
                );
                None
            }
        };
        let twin = adapt.is_some();
        let leaf = Leaf {
            family: Family::Other,
            way: Way::Link {
                source: Source::Default(LinkKind::Lab),
                model: Model::Lab,
                links: Default::default(),
            },
            input: Input::Lab([LAB_ENCODING[0], a, b], adapt),
            channels: 3,
            gs: None,
            device: false,
            bound: false,
            replaced: None,
        };
        let gs = twin.then(|| {
            Box::new(Twin {
                marks: MARK_LAB,
                leaf: Leaf {
                    input: Input::Lab([LAB_ENCODING[0], a, b], None),
                    ..leaf.clone()
                },
            })
        });
        Ok(Prepared::Leaf(Leaf { gs, ..leaf }))
    }

    /// Lab D50 after adaptation to D50: `/Range` no longer applies; a or b outside the lcms
    /// encoding [−128, 127] clamps the lcms input, with a note.
    fn lab_adapted(
        &mut self,
        white: &LabWhite,
        lab: [f32; 3],
        a: (f32, f32),
        b: (f32, f32),
    ) -> [f32; 3] {
        let d50 = white.d50(lab, a, b);
        if d50[1..].iter().any(|v| !(-128.0..=127.0).contains(v)) {
            self.note(
                "pdf.gs_limit",
                "Lab after adaptation to D50 is outside the encoding [−128, 127] of the colour transform; the value is clamped",
            );
        }
        d50
    }

    /// `/Range` of Lab: a and b. A pair with a minimum above the maximum (§8.6.5.4 requires min ≤
    /// max) is a broken input, gs is silent: as gs does, with `pdf.content`. The gs clamp is in
    /// order: below the minimum is the minimum, otherwise above the maximum is the maximum
    /// (`lab_input`), so with an inverted pair every value is one of the ends (12 cells of 12 are
    /// equal to Lab with the encoding `/Range` at the predicted points).
    ///
    fn lab_range(&mut self, node: &Node) -> Result<LabRange, Error> {
        let ((a0, a1), (b0, b1)) = match self.numbers(node, b"Range")?.as_deref() {
            Some(&[a0, a1, b0, b1]) => ((a0, a1), (b0, b1)),
            _ => ((-100.0, 100.0), (-100.0, 100.0)),
        };
        let mut pair = |lo: f32, hi: f32| {
            if lo > hi {
                self.note(
                    "pdf.content",
                    "Lab: /Range with a minimum above the maximum (standard: min ≤ max, ISO 32000-1 §8.6.5.4): a value below the minimum becomes the minimum, otherwise the maximum",
                );
            }
            (lo, hi)
        };
        Ok((pair(a0, a1), pair(b0, b1)))
    }

    /// A profile from bytes (CalRGB, CalGray): the lcms header parse.
    fn load_bytes(&mut self, bytes: Arc<[u8]>) -> Result<Result<Arc<Loaded>, &'static str>, Error> {
        match Profile::from_bytes(&bytes, &self.icc_limits()) {
            Ok(profile) => Ok(Ok(Arc::new(Loaded::new(bytes, profile)))),
            Err(error) if error.kind == ifpdf_icc::ErrorKind::Limit => Err(Error::Limit {
                what: "icc_memory",
                need: self.limits.icc_memory as u64 + 1,
                limit: self.limits.icc_memory as u64,
            }),
            Err(_) => Ok(Err("built profile cannot be read")),
        }
    }

    /// The profile of an ICCBased space: its file stream ([`Converter::load_stream`]) or bytes the
    /// engine holds ([`held_profile`]); any other source is not a stream.
    fn load_src(&mut self, profile: &Src) -> Result<Result<Arc<Loaded>, &'static str>, Error> {
        match profile {
            Src::Value(value) => self.load_stream(value),
            Src::Inline(Object::Str(bytes)) => self.load_held(bytes),
            Src::Inline(_) => Ok(Err(PROFILE_NOT_STREAM)),
        }
    }

    /// A profile the engine holds ([`held_profile`]): the `profile_bytes` limit and the lcms
    /// header as for a file stream; the cache is by the contents, and a record is charged as one of a
    /// file stream: the key holds no bytes, a refused profile leaves none.
    fn load_held(&mut self, bytes: &[u8]) -> Result<Result<Arc<Loaded>, &'static str>, Error> {
        let key = Key::Held(ProfileId::of(bytes));
        if let Some(Cached::Profile(found)) = self.cache.get(&key) {
            return Ok(found.clone());
        }
        let loaded = self.loaded_of(Arc::from(bytes))?;
        let memory = loaded.as_ref().map_or(64, |_| 2 * bytes.len() + 256);
        self.cache
            .put(key, Cached::Profile(loaded.clone()), memory)?;
        Ok(loaded)
    }

    /// The ICCBased profile stream (R7): decompression with the budget `profile_bytes` + 1 and the
    /// page counter, then the lcms header; the cache is by the stream object.
    fn load_stream(&mut self, value: &Value) -> Result<Result<Arc<Loaded>, &'static str>, Error> {
        let id = value.id();
        if let Some(id) = id
            && let Some(Cached::Profile(found)) = self.cache.get(&Key::Profile(id))
        {
            return Ok(found.clone());
        }
        let loaded = self.load_stream_uncached(value)?;
        if let Some(id) = id {
            let memory = loaded
                .as_ref()
                .map_or(64, |loaded| 2 * loaded.bytes.len() + 256);
            self.cache
                .put(Key::Profile(id), Cached::Profile(loaded.clone()), memory)?;
        }
        Ok(loaded)
    }

    fn load_stream_uncached(
        &mut self,
        value: &Value,
    ) -> Result<Result<Arc<Loaded>, &'static str>, Error> {
        let Some(stream) = value.stream() else {
            return Ok(Err(PROFILE_NOT_STREAM));
        };
        let budget = self.limits.profile_bytes.saturating_add(1);
        let starved = self.work.left() < budget;
        // With `decoded` at least the copied amount is debited by fact (`function::owe`): a copy of
        // a stream without a filter chain (the limit — before the copy, if the chain is directly
        // empty) and what was given out before a budget error — `ifpdf-cos` does not debit them.
        let raw = crate::function::raw(stream);
        if raw && stream.data.len() <= budget && stream.data.len() > self.work.left() {
            return Err(Error::Limit {
                what: "decoded",
                need: self.limits.decoded as u64 + 1,
                limit: self.limits.decoded as u64,
            });
        }
        let before = self.work.left();
        let mut bytes = Vec::new();
        let doc = self.document()?;
        match doc.decode(stream, budget, &mut self.work, |block| {
            bytes.extend_from_slice(block)
        }) {
            Ok(_) => {
                let charged = before.saturating_sub(self.work.left());
                if bytes.len().saturating_sub(charged) > self.work.left() {
                    return Err(Error::Limit {
                        what: "decoded",
                        need: self.limits.decoded as u64 + 1,
                        limit: self.limits.decoded as u64,
                    });
                }
                crate::function::owe(&mut self.work, before, bytes.len());
            }
            Err(error) if error.kind == ifpdf_model::ErrorKind::Limit => {
                crate::function::owe(&mut self.work, before, bytes.len());
                return Err(if starved {
                    Error::Limit {
                        what: "decoded",
                        need: self.limits.decoded as u64 + 1,
                        limit: self.limits.decoded as u64,
                    }
                } else {
                    Error::Limit {
                        what: "profile_bytes",
                        need: budget as u64,
                        limit: self.limits.profile_bytes as u64,
                    }
                });
            }
            // gs: 'ignoring zlib error' — a complaint, rule (3).
            Err(_) => return Ok(Err(PROFILE_STREAM_UNREAD)),
        }
        self.loaded_of(Arc::from(bytes))
    }

    /// The profile of `bytes`: the `profile_bytes` limit, then the lcms header.
    fn loaded_of(&self, bytes: Arc<[u8]>) -> Result<Result<Arc<Loaded>, &'static str>, Error> {
        if bytes.len() > self.limits.profile_bytes {
            return Err(Error::Limit {
                what: "profile_bytes",
                need: bytes.len() as u64,
                limit: self.limits.profile_bytes as u64,
            });
        }
        match Profile::from_bytes(&bytes, &self.icc_limits()) {
            Ok(profile) => Ok(Ok(Arc::new(Loaded::new(bytes, profile)))),
            Err(error) if error.kind == ifpdf_icc::ErrorKind::Limit => Err(Error::Limit {
                what: "icc_memory",
                need: self.limits.icc_memory as u64 + 1,
                limit: self.limits.icc_memory as u64,
            }),
            Err(_) => Ok(Err(match (bytes.get(16..20), bytes.get(36..40)) {
                // The header fields of `ifpdf_content::icc_header`, by which an image takes its
                // default `/Decode`.
                (Some(b"Lab "), Some(b"acsp")) => PROFILE_REFUSED_LAB,
                _ => PROFILE_REFUSED,
            })),
        }
    }

    /// ICCBased (§4.5, L4). A profile the engine does not process — the stream does not
    /// read, lcms refuses it, major version ≥ 5, a data space or class outside Table 67,
    /// the link is not built — gives way to `/Alternate` (ISO 32000-2 §8.6.5.5, Table 65):
    /// [`Converter::icc_alternate`]. `/N` ≠ the profile channels stays a refusal.
    ///
    fn icc(
        &mut self,
        n: u8,
        p: Option<u8>,
        alternate: Option<&ColorSpace>,
        profile: &Src,
    ) -> Result<Prepared, Error> {
        // A space read with the profile's count P runs the profile with P components; with a
        // profile not processed it refuses, no Device or `/Alternate` by N or P (not measured).
        //
        match self.icc_profile(p.unwrap_or(n), alternate, profile)? {
            Profiled::Prepared(prepared) => {
                if let Prepared::Leaf(leaf) = &prepared {
                    self.lab_range_note(leaf);
                    let lab = matches!(leaf.input, Input::LabProfile(_));
                    self.range_note(leaf.channels, profile, !lab)?;
                }
                Ok(prepared)
            }
            Profiled::Alternate(_) if p.is_some() => Ok(Prepared::Refused {
                kind: N_NOT_PROFILE.to_string(),
                fallback: Fallback::Skip,
            }),
            Profiled::Alternate(not) => {
                let device = usable_alternate(n, alternate).is_none_or(device_space);
                self.range_note(n, profile, device && !not.lab)?;
                self.icc_alternate(n, alternate, not.ranges, not.why, not.counted)
            }
        }
    }

    /// Whether the census registers the plates of the `/Alternate` of `space`: an ICCBased
    /// whose profile is not processed paints through its `/Alternate` (ISO 32000-2
    /// §8.6.5.5, Table 65), so a Separation or DeviceN there has its plates. Under
    /// [`Reading::Gs`] invalid input — no profile stream, a stream that does not read, a
    /// profile lcms refuses — registers none, as gs 10.08 `tiffsep`. The same check as the
    /// painting ([`Converter::icc`]); `false` for other spaces and for a processed profile.
    ///
    pub fn icc_alternate_plates(&mut self, space: &ColorSpace) -> Result<bool, Error> {
        let ColorSpace::IccBased {
            n,
            p,
            alternate,
            profile,
            ..
        } = space
        else {
            return Ok(false);
        };
        // Read as DeviceCMYK: no link is asked for.
        if self.cmyk_replaced(space)? {
            return Ok(false);
        }
        Ok(
            match self.icc_profile(p.unwrap_or(*n), alternate.as_deref(), profile)? {
                // A space read with P refuses there ([`Converter::icc`]).
                Profiled::Alternate(_) if p.is_some() => false,
                Profiled::Alternate(not) => !(not.invalid && self.reading == Reading::Gs),
                Profiled::Prepared(prepared) => {
                    // An output no link is built into would add those plates.
                    if prepared_depends(&prepared, self.gray_curve) {
                        self.mark_plates();
                    }
                    false
                }
            },
        )
    }

    /// The `/Range` of the ICCBased profile stream `profile` of `n` components: its first 2·`n`
    /// numbers; `Err` where it is there and gives none.
    fn icc_range(
        &mut self,
        n: u8,
        profile: &Src,
    ) -> Result<Result<Option<Ranges>, RangeUnread>, Error> {
        let Src::Value(value) = profile else {
            return Ok(Ok(None));
        };
        let node = Node::Value(value.clone());
        if self.key_of(&node, b"Range")?.is_none() {
            return Ok(Ok(None));
        }
        let n = usize::from(n);
        Ok(match self.numbers(&node, b"Range")? {
            Some(range) if range.len() >= 2 * n => Ok(Some(
                range
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .take(n)
                    .map(|&[lo, hi]| (lo, hi))
                    .collect(),
            )),
            _ => Err(RangeUnread),
        })
    }

    /// The `pdf.content` notes of the `/Range` of an ICCBased space, wherever it is prepared
    /// ([`Converter::icc`]): one that gives no 2·N numbers, and, with `unit`, where the numbers of
    /// the space are in [0, 1], one that is not [0 1] per component.
    fn range_note(&mut self, n: u8, profile: &Src, unit: bool) -> Result<(), Error> {
        match self.icc_range(n, profile)? {
            Err(RangeUnread) => self.note("pdf.content", ifpdf_content::ICC_RANGE_SHORT_NOTE),
            Ok(Some(ranges)) if unit && ranges.iter().any(|&range| range != (0.0, 1.0)) => {
                self.note("pdf.content", ifpdf_content::ICC_RANGE_NOTE);
            }
            Ok(_) => {}
        }
        Ok(())
    }

    /// The profile of an ICCBased: its leaf, the refusal of `/N` ≠ the profile channels,
    /// or why it is not processed.
    fn icc_profile(
        &mut self,
        n: u8,
        alternate: Option<&ColorSpace>,
        profile: &Src,
    ) -> Result<Profiled, Error> {
        let not = |ranges, why, counted, invalid, lab| {
            Ok(Profiled::Alternate(NotProcessed {
                ranges,
                why,
                counted,
                invalid,
                lab,
            }))
        };
        // A profile the engine holds ([`held_profile`]) has no `/Range`: its default.
        if let Src::Inline(object) = profile
            && !matches!(object, Object::Str(_))
        {
            let ranges = vec![(0.0, 1.0); usize::from(n)];
            return not(ranges, "no profile stream", false, true, false);
        }
        // One that gives no 2·N numbers is read as absent (noted in [`Converter::range_note`]).
        let given = self.icc_range(n, profile)?.unwrap_or(None);
        // A Lab profile is read with its Lab range, L* [0, 100], a* and b* [−128, 127] (ISO
        // 32000-2 §8.6.5.5, the paragraph before Table 68: 'The range of each colour component
        // is a function of the colour space specified by the profile'); a `/Range` that does not
        // match it is broken input (Table 65 'shall match'), kept for the note.
        let lab = given
            .as_deref()
            .and_then(|given| <[(f32, f32); 3]>::try_from(given).ok())
            .unwrap_or(LAB_ENCODING);
        // The numbers of a space whose profile is not processed: without a `/Range`, the Lab range
        // where the header names Lab data, whatever refuses the profile, as the default `/Decode`
        // of an image there; else Table 65's [0, 1].
        let ranges = |lab_data: bool| match given {
            Some(given) => given,
            None if lab_data && n == 3 => LAB_ENCODING.to_vec(),
            None => vec![(0.0, 1.0); usize::from(n)],
        };
        let loaded = match self.load_src(profile)? {
            Ok(loaded) => loaded,
            // A stream the engine does not read is counted: gs may read it and paint by the
            // profile (measured for a wrong Adler-32 of FlateDecode). A profile lcms
            // refuses is not: gs takes the Device alternate too.
            //
            //
            Err(kind) => {
                let lab_data = kind == PROFILE_REFUSED_LAB;
                let counted = kind == PROFILE_STREAM_UNREAD;
                return not(ranges(lab_data), kind, counted, true, lab_data);
            }
        };
        if n == 4 {
            self.note_source(&loaded, false);
        }
        let space = loaded.profile.color_space();
        let lab_data = space == ifpdf_icc::ColorSpace::Lab;
        let ranges = ranges(lab_data);
        if let Some(why) = loaded.unsupported() {
            return not(ranges, why, true, false, lab_data);
        }
        let channels = match space {
            ifpdf_icc::ColorSpace::Gray => 1,
            ifpdf_icc::ColorSpace::Rgb | ifpdf_icc::ColorSpace::Lab => 3,
            ifpdf_icc::ColorSpace::Cmyk => 4,
            ifpdf_icc::ColorSpace::Xyz | ifpdf_icc::ColorSpace::Other(_) => {
                return not(ranges, "data space outside Table 67", false, false, false);
            }
        };
        if channels != usize::from(n) {
            // Refusal; the draft takes a Device `/Alternate`, else Device by `/N`.
            //
            let fallback = match alternate {
                Some(
                    space @ (ColorSpace::DeviceGray
                    | ColorSpace::DeviceRGB
                    | ColorSpace::DeviceCMYK),
                ) => self.leaf_of(space),
                _ => self.device_leaf(usize::from(n)),
            };
            return Ok(Profiled::Prepared(Prepared::Refused {
                kind: N_NOT_PROFILE.to_string(),
                fallback: Fallback::Space(Box::new(fallback)),
            }));
        }
        self.note_damage(&loaded);
        let profiles = self.profiles.clone();
        let bytes = &loaded.bytes[..];
        let file = |model: Model| Way::Link {
            source: Source::File(loaded.clone()),
            model,
            links: Default::default(),
        };
        let mut leaf = match space {
            // ICCBased with the `gray` bytes — a DeviceGray leaf only by the gs rule Ts1; by the
            // standard — with its own profile (ISO 32000-2 §8.6.5.5, §10.3.1).
            ifpdf_icc::ColorSpace::Gray if bytes == profiles.gray() && self.gray_curve => Leaf {
                family: Family::Gray,
                way: Way::GrayProfile,
                input: Input::Unit(ranges),
                channels: channels as u8,
                gs: None,
                device: false,
                bound: false,
                replaced: None,
            },
            ifpdf_icc::ColorSpace::Gray => Leaf {
                family: Family::Other,
                way: file(Model::Gray),
                input: Input::Unit(ranges),
                channels: channels as u8,
                gs: None,
                device: false,
                bound: false,
                replaced: None,
            },
            ifpdf_icc::ColorSpace::Rgb => Leaf {
                family: Family::Other,
                // On an RGB device the RGB default leaf is DeviceRGB without a link
                // (`device_direct`): ICCBased with the bytes of the set — by the file profile.
                //
                way: if bytes == profiles.rgb() && self.device != crate::link::Model::Rgb {
                    Way::Link {
                        source: Source::Default(LinkKind::Rgb),
                        model: Model::Rgb,
                        links: Default::default(),
                    }
                } else {
                    file(Model::Rgb)
                },
                input: Input::Unit(ranges),
                channels: channels as u8,
                gs: None,
                device: false,
                bound: false,
                replaced: None,
            },
            ifpdf_icc::ColorSpace::Lab => Leaf {
                family: Family::Other,
                way: file(Model::Lab),
                input: Input::LabProfile(lab),
                channels: channels as u8,
                gs: None,
                device: false,
                bound: false,
                replaced: None,
            },
            _ => {
                let equal = self.overprints(bytes);
                Leaf {
                    family: Family::Cmyk {
                        equal,
                        device: false,
                    },
                    way: if profiles.direct(bytes) {
                        Way::Identity { by_bytes: true }
                    } else if bytes == profiles.cmyk() {
                        Way::Link {
                            source: Source::Default(LinkKind::Cmyk),
                            model: Model::Cmyk,
                            links: Default::default(),
                        }
                    } else {
                        file(Model::Cmyk)
                    },
                    input: Input::Unit(ranges),
                    channels: channels as u8,
                    gs: None,
                    device: false,
                    bound: false,
                    replaced: None,
                }
            }
        };
        // The link is built at loading, not at the first paint, with the default intent and
        // the leaf's black mode; the leaf keeps it, so a paint with that intent builds no
        // second link.
        if let Way::Link {
            source: Source::File(loaded),
            model,
            links,
        } = &mut leaf.way
        {
            let intent = Intent::RelativeColorimetric;
            let keep = match self.target.in_mask() {
                true => KeepCmyk::Off,
                false => self.object_keep(None, intent),
            };
            match self.file_link(&loaded.clone(), *model, intent, keep)? {
                Ok(link) => {
                    if let Some(slot) = links.get_mut(leaf_slot(intent, self.link_mode(intent))) {
                        *slot = Some(link);
                    }
                }
                Err(_) => {
                    // The output may be what no link is built into.
                    self.mark_unlinked();
                    return not(leaf_ranges(&leaf), "link not built", true, false, lab_data);
                }
            }
        }
        // With an output no link is built into, a soft mask would take the `/Alternate`, which
        // gives the same gray only for a Device space of the same number of components.
        if self.target.in_mask()
            && (space == ifpdf_icc::ColorSpace::Lab
                || usable_alternate(n, alternate).is_some_and(|space| {
                    !matches!(
                        space,
                        ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
                    )
                }))
        {
            self.mark_plates();
        }
        Ok(Profiled::Prepared(Prepared::Leaf(leaf)))
    }

    /// The spaces an ICCBased group `/CS` takes, in order, when the engine cannot use its profile
    /// (ISO 32000-2 8.6.5.5, Table 65, `Alternate`: the alternate space when the profile cannot
    /// be used, else DeviceGray, DeviceRGB or DeviceCMYK by `/N`, the values not converted): its
    /// `/Alternate` as [`Converter::icc_alternate`] takes it, then the Device space by `/N`.
    /// Empty for another space and for `/N` outside 1, 3, 4.
    ///
    fn icc_group_fallbacks(&self, space: &ColorSpace) -> Vec<ColorSpace> {
        let ColorSpace::IccBased { n, alternate, .. } = space else {
            return Vec::new();
        };
        let device = match n {
            1 => ColorSpace::DeviceGray,
            3 => ColorSpace::DeviceRGB,
            4 => ColorSpace::DeviceCMYK,
            _ => return Vec::new(),
        };
        let mut spaces: Vec<ColorSpace> = usable_alternate(*n, alternate.as_deref())
            .cloned()
            .into_iter()
            .collect();
        spaces.push(device);
        spaces
    }

    /// The space the group `/CS` `space` takes: the first with a group space
    /// ([`Converter::group_space`]) of the `/CS` itself and, for an ICCBased one outside a soft
    /// mask, its [`Converter::icc_group_fallbacks`]. In a soft mask an ICCBased group space is the
    /// internal mask profile by `/N`, whatever the profile; one [`Options::icc_cmyk`] reads as
    /// DeviceCMYK has no fallback either: its profile is not asked for.
    ///
    /// `from` is the place to start at: a caller that cannot build the link of the space taken goes
    /// on from the next one. The one walk of the painting and of the question whether a page group
    /// composes ([`crate::page_group_composes`]).
    pub fn group_walk(
        &mut self,
        space: &ColorSpace,
        from: usize,
    ) -> Result<crate::targets::GroupWalk, Error> {
        let mut spaces = vec![space.clone()];
        if !self.cmyk_replaced(space)? && !self.target.in_mask() {
            spaces.extend(self.icc_group_fallbacks(space));
        }
        let last = spaces.len() - 1;
        let mut walk = crate::targets::GroupWalk::default();
        for (at, space) in spaces.into_iter().enumerate().skip(from) {
            match self.group_space(&space)? {
                Ok(group) => {
                    walk.taken = Some(crate::targets::GroupTaken {
                        at,
                        space,
                        group,
                        alternate: at > 0 && at < last,
                    });
                    break;
                }
                Err(kind) => {
                    walk.refused.get_or_insert(kind);
                }
            }
        }
        Ok(walk)
    }

    /// The `/Alternate` `space` of an ICCBased space, one step deeper in its chain.
    fn prepare_alternate(&mut self, space: &ColorSpace) -> Result<Prepared, Error> {
        self.icc_depth += 1;
        let prepared = self.prepare(space);
        self.icc_depth -= 1;
        prepared
    }

    /// `/Alternate` of a not processed ICCBased profile (ISO 32000-2 Table 65): any valid
    /// space but Pattern with `n` components, the chain ≤ 8 deep; else Device by `/N`. Values
    /// are clamped to the ICCBased `ranges`, then to the range of the alternate, without
    /// error. Note `pdf.content`; count C7 where gs reads otherwise: `counted`, or a
    /// non-Device alternate.
    fn icc_alternate(
        &mut self,
        n: u8,
        alternate: Option<&ColorSpace>,
        ranges: Vec<(f32, f32)>,
        why: &'static str,
        counted: bool,
    ) -> Result<Prepared, Error> {
        let mut space = usable_alternate(n, alternate).filter(|_| self.icc_depth < 8);
        // A default space in a soft mask loses no paint, so a broken `/Alternate` of its is no
        // usable one.
        let mut ready = None;
        if self.replaced()
            && let Some(inner) = space
        {
            match self.prepare_alternate(inner)? {
                Prepared::Broken(_) => space = None,
                prepared => ready = Some(prepared),
            }
        }
        let device = matches!(
            space,
            None | Some(ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK)
        );
        self.note(
            "pdf.content",
            match space.is_some() {
                true => format!(
                    "ICCBased: profile not processed ({why}), /Alternate substituted (ISO \
                     32000-2 §8.6.5.5, Table 65)"
                ),
                false => format!(
                    "ICCBased: profile not processed ({why}) and no usable /Alternate, Device \
                     space by /N (ISO 32000-2 Table 65)"
                ),
            },
        );
        if counted || !device {
            add2(&mut self.spent.icc_alternate, [1, 1]);
        }
        let prepared = match (ready, space) {
            (Some(prepared), _) => prepared,
            (None, Some(space)) => self.prepare_alternate(space)?,
            (None, None) => self.device_leaf(usize::from(n)),
        };
        let mut prepared = clamp_first(prepared, &ranges);
        if let (Prepared::Leaf(leaf), Some(space)) = (&mut prepared, space) {
            leaf.bound = !device_space(space);
        }
        Ok(prepared)
    }

    /// Indexed (§4.7, L2, L3).
    fn indexed(&mut self, base: &ColorSpace, hival: u8, lookup: &Src) -> Result<Prepared, Error> {
        // The table size — before parsing the base, reading and allocation: (hival + 1)·m
        // greater than `function_bytes` — the limit.
        let width = base.components();
        let need = (usize::from(hival) + 1).saturating_mul(width);
        if need > self.limits.function_bytes {
            return Err(Error::Limit {
                what: "function_bytes",
                need: need as u64,
                limit: self.limits.function_bytes as u64,
            });
        }
        let base_prepared = self.prepare(base)?;
        match (&base_prepared, base) {
            (_, ColorSpace::Lab(src)) => {
                let (a, b) = self.lab_range(&node_of(src))?;
                let scaled = |range: (f32, f32)| range != (-128.0, 127.0) && range.0 <= range.1;
                if scaled(a) || scaled(b) {
                    self.note(
                        BY_STANDARD,
                        "by the standard (ISO 32000-1 §8.6.6.3): an Indexed entry with a Lab base goes into the /Range of the base",
                    );
                }
            }
            (
                Prepared::Leaf(Leaf {
                    input: Input::Unit(ranges),
                    ..
                }),
                _,
            ) if ranges.iter().any(|&range| range != (0.0, 1.0)) => {
                // The base is the ICCBased of the file or `/DefaultRGB` instead of the base
                // DeviceRGB (§8.6.5.6): the converter does not tell them apart, the text is for
                // both.
                self.note(
                    "pdf.content",
                    "Indexed with an ICCBased base (its own or /DefaultRGB in place of DeviceRGB, ISO 32000-1 §8.6.5.6): /Range of the ICCBased is not by the profile (the standard demands that they match, §8.6.5.5): the entry is b/255",
                );
            }
            _ => {}
        }
        let (table, short) = self.lookup_table(width, hival, lookup)?;
        let indexed = Prepared::Indexed(Box::new(Indexed {
            first: Vec::new(),
            base: base_prepared,
            hival,
            width,
            table,
        }));
        if short {
            // gs pads with zeros and complains (§4.7): refusal; 'draft' — zeros.
            return Ok(Prepared::Refused {
                kind: SHORT_TABLE.to_string(),
                fallback: Fallback::Space(Box::new(indexed)),
            });
        }
        Ok(indexed)
    }

    /// The Indexed table (§4.7) from `lookup`: (hival + 1)·`width` bytes, the missing ones are
    /// zeros; `true` means the table is shorter.
    fn lookup_table(
        &mut self,
        width: usize,
        hival: u8,
        lookup: &Src,
    ) -> Result<(Vec<u8>, bool), Error> {
        // The size — before reading and allocation; for [`Converter::indexed`] — also before
        // parsing the base.
        let need = (usize::from(hival) + 1).saturating_mul(width);
        if need > self.limits.function_bytes {
            return Err(Error::Limit {
                what: "function_bytes",
                need: need as u64,
                limit: self.limits.function_bytes as u64,
            });
        }
        let (mut table, longer) = match lookup.object() {
            Some(Object::Str(bytes)) => (
                bytes.iter().copied().take(need).collect::<Vec<u8>>(),
                bytes.len() > need,
            ),
            _ => {
                let node = node_of(lookup);
                let (table, produced) =
                    self.reader()?
                        .decode_measured(&node, need, "function_bytes")?;
                let longer = produced > table.len();
                (table, longer)
            }
        };
        if longer {
            // §8.6.6.3: the table is exactly m·(hival + 1) bytes; gs takes the beginning and is
            // silent — case (2): as gs, with a warning.
            self.note(
                "pdf.content",
                "Indexed table is longer than (hival + 1)·m bytes: the excess has no effect",
            );
        }
        let short = table.len() < need;
        table.resize(need, 0);
        Ok((table, short))
    }

    /// The Indexed table for the `/Interpolate` of an image (§4.4 item 1): read the same way as in
    /// colour conversion, (hival + 1)·m bytes of the base `base`. A shorter one is a gs complaint
    /// of the same kind as for [`Converter::paint`], and `None`; in 'draft' zeros. With `marked`,
    /// the image's mark ([`ifpdf_content::Image::short_table`]), the zeros as gs reads them, with
    /// no note.
    pub fn indexed_table(
        &mut self,
        base: &ColorSpace,
        hival: u8,
        lookup: &Src,
        marked: bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        let (table, short) = self.indexed_table_filled(base, hival, lookup)?;
        if short && !self.draft && !marked {
            self.refuse(SHORT_TABLE);
            return Ok(None);
        }
        Ok(Some(table))
    }

    /// The Indexed table of a shading: (hival + 1)·m bytes of the base `base`, the missing ones
    /// zeros as gs reads them, and whether any were missing. That is for the caller to note
    /// ([`SHORT_TABLE`]): the shading may yet be left out.
    pub fn indexed_table_filled(
        &mut self,
        base: &ColorSpace,
        hival: u8,
        lookup: &Src,
    ) -> Result<(Vec<u8>, bool), Error> {
        self.lookup_table(base.components(), hival, lookup)
    }

    /// The alternate space as a leaf of path C (§2.3).
    fn alternate_leaf(&mut self, alternate: &ColorSpace) -> Result<Result<Leaf, Prepared>, Error> {
        match self.prepare(alternate)? {
            Prepared::Leaf(leaf) => Ok(Ok(leaf)),
            other => Ok(Err(other)),
        }
    }

    /// The alternate of a Separation or DeviceN (§2.3): its leaf; `Ok(Err(prepared))` for an
    /// alternate of a kind that is not ready or broken ([`Prepared::Unready`],
    /// [`Prepared::Broken`]), which an ink with its own plate never takes (ISO 32000-2 §8.6.6.4:
    /// with the colourant available the alternate and the tint transform are not used); `Err` —
    /// any other outcome, returned as is.
    fn through_leaf(
        &mut self,
        alternate: &ColorSpace,
    ) -> Result<Result<Result<Leaf, Prepared>, Prepared>, Error> {
        Ok(match self.alternate_leaf(alternate)? {
            Ok(leaf) => Ok(Ok(leaf)),
            Err(other @ (Prepared::Unready(_) | Prepared::Broken(_))) => Ok(Err(other)),
            Err(other) => Err(other),
        })
    }

    /// The `pdf.content` note of an ICCBased Lab `/Range` that does not match the Lab range of the
    /// profile (ISO 32000-2 §8.6.5.5, Table 65 'shall match'), wherever the space is prepared
    /// ([`Converter::icc`]): the leaf reads with the Lab range of the profile.
    fn lab_range_note(&mut self, leaf: &Leaf) {
        if let Input::LabProfile(ranges) = &leaf.input
            && *ranges != LAB_ENCODING
        {
            self.note("pdf.content", ifpdf_content::ICC_LAB_RANGE_NOTE);
        }
    }

    /// The tint function with a check of the number of inputs and outputs (§2.1, §2.2): a function
    /// that does not fit is broken input, `counts` its note; an error is a creation error.
    ///
    fn tint(
        &mut self,
        tint: &Src,
        inputs: usize,
        outputs: usize,
        counts: &'static str,
    ) -> Result<Result<Arc<Function>, Prepared>, Error> {
        let skip = |kind: String| Prepared::Refused {
            kind,
            fallback: Fallback::Skip,
        };
        match self.function(tint)? {
            Ok(function) if function.inputs() == inputs && function.outputs() == outputs => {
                Ok(Ok(function))
            }
            Ok(_) => Ok(Err(Prepared::Broken(counts))),
            Err(Broken(kind)) => Ok(Err(skip(format!(
                "error creating the tint function: {kind}"
            )))),
        }
    }

    /// The §2.4 link for the process components directly; `None` is the identity.
    fn process_link(&mut self, attributes: Option<&Src>) -> Result<Option<Leaf>, Error> {
        if let Some(attributes) = attributes {
            let node = node_of(attributes);
            if let Some(node) = self.resolve(node)?
                && let Some(process) = self.key_of(&node, b"Process")?
                && let Some(space) = self.key_of(&process, b"ColorSpace")?
                && array_len(&space).is_some()
            {
                let family = self.reader()?.item(&space, 0)?;
                let is_icc = family
                    .as_ref()
                    .and_then(node_object)
                    .and_then(Object::as_name)
                    == Some(b"ICCBased");
                if is_icc
                    && let Some(Node::Value(stream)) = self.reader()?.item(&space, 1)?
                    && let Ok(loaded) = self.load_stream(&stream)?
                    && loaded.profile.color_space() == ifpdf_icc::ColorSpace::Cmyk
                {
                    // A space read as DeviceCMYK goes by the rule at the end.
                    let replaced = self.cmyk_array_replaced(&space)?;
                    self.note_source(&loaded, replaced);
                    if replaced {
                        return Ok(self.process_cmyk());
                    }
                    if self.profiles.direct(&loaded.bytes) {
                        // Only by the equality with this output.
                        self.mark_plates();
                        return Ok(None);
                    }
                    self.note_damage(&loaded);
                    return Ok(Some(Leaf {
                        family: Family::Other,
                        way: Way::Link {
                            source: Source::File(loaded),
                            model: Model::Cmyk,
                            links: Default::default(),
                        },
                        input: Input::Unit(vec![(0.0, 1.0); 4]),
                        channels: 4,
                        gs: None,
                        device: false,
                        bound: false,
                        replaced: None,
                    }));
                }
            }
        }
        Ok(self.process_cmyk())
    }

    /// [`Converter::process_link`] of a DeviceCMYK `/Process`.
    fn process_cmyk(&self) -> Option<Leaf> {
        (!self.profiles.direct(self.profiles.cmyk())).then(|| self.cmyk_leaf())
    }

    /// A group space with its own space (the target is `Process`, not the output one): the process
    /// channels are not device channels (ISO 32000-1 §11.7.3, NOTE). The internal mask group also
    /// falls here: the `in_mask()` check cuts it off earlier.
    fn own_group(&self) -> Option<&GroupSpace> {
        match &self.target {
            Target::Process(group) if !group.is_plates() => Some(group),
            _ => None,
        }
    }

    /// A process colourant by name goes through the alternate: the target is a group with its own
    /// space; `Some(true)` means the CMYK group is not the output one (gs writes the colourant into
    /// its channel: a difference from the standard, the [`BY_STANDARD`] record).
    ///
    /// In an ICCBased CMYK group (ISO 32000-2 §11.7.2 (a)) Cyan…Black are the group's
    /// components: `None`, the caller paints them into the group's channels. Not
    /// counted: gs does the same.
    fn process_by_alternate(&self) -> Option<bool> {
        if self.cie_cmyk_group() {
            return None;
        }
        self.own_group()
            .map(|group| group.model() == crate::link::Model::Cmyk)
    }

    /// The name of the profile of a source; `None`: built-in Lab.
    fn source_id(&self, from: &From) -> Option<ProfileId> {
        match from {
            From::Own(own) => self.profiles.own_id(*own),
            From::File(loaded) => Some(loaded.id),
        }
    }

    /// Two sources are one profile by bytes (an event of the kind only where the source
    /// profile changes).
    fn same_from(&self, a: &From, b: &From) -> bool {
        match (a, b) {
            (From::Own(a), From::Own(b)) if a == b => true,
            _ => matches!(
                (self.source_id(a), self.source_id(b)),
                (Some(x), Some(y)) if x == y
            ),
        }
    }

    /// The target is an ICCBased CMYK group, not the plates nor a soft mask (ISO 32000-2
    /// §11.7.2 (a)).
    fn cie_cmyk_group(&self) -> bool {
        matches!(
            &self.target,
            Target::Process(group)
                if group.cie
                    && !group.is_plates()
                    && !group.is_mask()
                    && group.model() == crate::link::Model::Cmyk
        )
    }

    /// `/All` in a group with its own space and in a mask (measurements §4, §5, step 1): the
    /// alternate and the function do not apply. The process channels of the target are the colour
    /// of its space 'full colourant': for additive ones (Gray, RGB) 1 − t, for CMYK t; in a mask
    /// the gray 1 − t; in a nested mask group, by the model of its internal space (measurement of
    /// step 1, `nest`). The value is by path T of the tone, for additive ones the complement of
    /// frac to 100 %: cv(32760 − frac(t)) (measurement of step 1, `allpath`: path T is 256 of 256
    /// at the tones k/256, path K from 1 − t is 132–136). The colourants of a group buffer are t by
    /// path T, as on the page; a mask has no spot colourants.
    fn evaluate_all(&mut self, t: f32, out: &mut Ink) -> Painted {
        let (additive, channels, spots) = match &self.target {
            Target::Process(group) => (group.additive(), group.channels(), !group.is_mask()),
            _ => (true, 1, false),
        };
        let frac = quant::frac_t(t);
        let value = quant::cv(if additive {
            quant::FRAC_MAX - frac
        } else {
            frac
        });
        for plane in 0..channels.min(4) {
            out.set(plane, value);
        }
        if spots {
            let value = path_t(t);
            for plane in 4..out.values.len() {
                out.set(plane, value);
            }
        }
        out.draw_all();
        Painted::Ink
    }

    /// Separation (§2.1).
    fn separation(
        &mut self,
        name: &Name,
        cut: bool,
        alternate: &ColorSpace,
        tint: &Src,
    ) -> Result<Prepared, Error> {
        let bytes = name.as_bytes();
        // `All` and `None` are painted by ISO 32000-2 §8.6.6.4 on every target without the
        // alternate, whatever its kind: the alternate is not prepared, the tint function is
        // checked against its count only. A name cut at byte 0 to `All` is a spot colourant
        // `All`; one cut to `None` is drawn through the alternate with no plate, on every
        // device.
        //
        if !cut && (bytes == b"None" || bytes == b"All") {
            if let Err(refused) = self.tint(tint, 1, alternate.components(), SEPARATION_COUNTS)? {
                return Ok(refused);
            }
            return Ok(if bytes == b"All" {
                Prepared::All
            } else {
                Prepared::Nothing
            });
        }
        let leaf = match self.through_leaf(alternate)? {
            Ok(leaf) => leaf,
            Err(other) => return Ok(other),
        };
        let outputs = leaf
            .as_ref()
            .map_or(alternate.components(), |leaf| leaf.channels());
        let function = match self.tint(tint, 1, outputs, SEPARATION_COUNTS)? {
            Ok(function) => function,
            Err(refused) => return Ok(refused),
        };
        if bytes == b"None" {
            return Ok(through(leaf, function, false));
        }
        // A mask has no spot colourants: everything goes through the alternate (measurement of step
        // 3, rule 8). On an RGB or gray device there is no named colourant at all, process ones
        // too: Separation 'always reverts to the alternate colour space' (ISO 32000-2 §8.6.6.4).
        //
        if self.target.in_mask() || self.device_additive() {
            return Ok(through(leaf, function, false));
        }
        // A process ink in a group with its own space goes through the alternate (ISO 32000-1
        // §11.7.3); in an ICCBased CMYK group it is the group's component (§11.7.2 (a)).
        //
        if process_plane(bytes).is_some()
            && let Some(standard) = self.process_by_alternate()
        {
            return Ok(through(leaf, function, standard));
        }
        let target = if no_ink(bytes) {
            None
        } else if let Some(plane) = process_plane(bytes) {
            Some(Dest::Plane(plane))
        } else if let Some(plane) = self.planes.spot(name) {
            Some(Dest::Plane(plane))
        } else if self.planes.dropped(name) {
            return Ok(Prepared::Dropped);
        } else {
            None
        };
        match target {
            Some(target) => {
                // A named colorant is a device colorant (ISO 32000-2 §8.6.6.4): no link `cmyk` →
                // `output` for Cyan…Black.
                Ok(Prepared::Direct(Box::new(Direct {
                    first: Vec::new(),
                    targets: vec![target],
                    process: None,
                    function,
                    mix: None,
                })))
            }
            None => Ok(through(leaf, function, false)),
        }
    }

    /// DeviceN (§2.2). Process components by [`ColorSpace::process_plane`]: names Cyan…Black
    /// and, in an NChannel with a CMYK `/Process`, the `/Components` names by place (ISO
    /// 32000-2 §8.6.6.5).
    fn device_n(
        &mut self,
        space: &ColorSpace,
        names: &[Name],
        alternate: &ColorSpace,
        tint: &Src,
        attributes: Option<&Src>,
    ) -> Result<Prepared, Error> {
        let nchannel = space.nchannel();
        if names.len() > 64 {
            self.note(
                "pdf.gs_limit",
                "DeviceN with more than 64 names: by the standard",
            );
        }
        let all = names.len() == 1
            && names.first().is_some_and(|name| name.as_bytes() == b"All")
            && !space.cut_name(0);
        let nothing = names.iter().all(|name| no_ink(name.as_bytes()));
        // As for Separation `All` and `None`: no alternate. Every name `None` paints nothing
        // (ISO 32000-2 §8.6.6.5); the name `All` is broken input that gs paints as a Separation
        // `/All` (D2; the table cell `col.fill.devn_all`).
        if all || nothing {
            let inputs = names.len();
            let counts = DEVICE_N_COUNTS;
            if let Err(refused) = self.tint(tint, inputs, alternate.components(), counts)? {
                return Ok(refused);
            }
            if nothing {
                return Ok(Prepared::Nothing);
            }
            self.note("pdf.content", DEVICE_N_ALL);
            return Ok(Prepared::All);
        }
        let leaf = match self.through_leaf(alternate)? {
            Ok(leaf) => leaf,
            Err(other) => return Ok(other),
        };
        let outputs = leaf
            .as_ref()
            .map_or(alternate.components(), |leaf| leaf.channels());
        let function = match self.tint(tint, names.len(), outputs, DEVICE_N_COUNTS)? {
            Ok(function) => function,
            Err(refused) => return Ok(refused),
        };
        if self.target.in_mask() {
            return Ok(through(leaf, function, false));
        }
        // An RGB or grey device (ISO 32000-2 §8.6.6.5): DeviceN goes through the alternate; an
        // NChannel with a CMYK `/Process`, or of spot colourants only without `/Process`, goes by
        // components (mixed into the CMYK leaf, then the leaf to the device) if every non-process
        // ink has a `/Colorants` entry, else through the alternate too. A CMYK `/Process` is the
        // one check of parsing ([`ColorSpace::cmyk_process`]).
        //
        let additive = self.device_additive();
        if additive && !space.cmyk_process() && !self.spots_only(space, names.len(), attributes)? {
            return Ok(through(leaf, function, false));
        }
        // At least one process name in a group with its own space — the whole space goes through
        // the alternate, the spot colourants too (ISO 32000-1 §11.7.3; measurement §3).
        //
        let process = (0..names.len()).any(|index| space.process_plane(index).is_some());
        if !additive
            && process
            && let Some(standard) = self.process_by_alternate()
        {
            return Ok(through(leaf, function, standard));
        }
        let mut targets = Vec::with_capacity(names.len());
        let mut mixed = Vec::new();
        let mut own = Vec::new();
        for (component, name) in names.iter().enumerate() {
            let bytes = name.as_bytes();
            let target = if no_ink(bytes) {
                Dest::Nowhere
            } else if let Some(plane) = space.process_plane(component) {
                Dest::Plane(plane)
            } else if let Some(plane) = self.planes.spot(name) {
                Dest::Plane(plane)
            } else if self.planes.dropped(name) {
                Dest::Dropped
            } else if !nchannel || !(additive || self.planes.unavailable(name)) {
                // A name not found — the whole space goes through the alternate (§2.2).
                return Ok(through(leaf, function, false));
            } else if let Some(function) = self.colorant_cmyk(space, attributes, name)? {
                mixed.push((component, function));
                Dest::Nowhere
            } else if let Some((function, leaf)) = self.colorant_own(space, name)? {
                own.push((component, function, leaf));
                Dest::Nowhere
            } else {
                return Ok(through(leaf, function, false));
            };
            targets.push(target);
        }
        // Without `/Process` the names Cyan…Black are device colorants, no link `cmyk` →
        // `output` (§8.6.6.4); with `/Process` its space links (C5b path).
        let process = match space {
            ColorSpace::DeviceN { process, .. } if !process.is_empty() => {
                self.process_link(attributes)?
            }
            _ => None,
        };
        let mix = if mixed.is_empty() && own.is_empty() && !additive {
            None
        } else {
            Some(Box::new(Mix {
                functions: mixed,
                leaf: self.cmyk_leaf(),
                own,
            }))
        };
        Ok(Prepared::Direct(Box::new(Direct {
            first: Vec::new(),
            targets,
            process,
            function,
            mix,
        })))
    }

    /// An NChannel of spot colourants only, its `count` names without a process plane
    /// ([`ColorSpace::process_plane`]), whose attributes have no `/Process` key (ISO 32000-2
    /// §8.6.6.5): on an RGB or grey device each component is a spot that is not on the device,
    /// evaluated individually. The key is read as [`Self::process_link`] reads it, whatever its
    /// value: a `/Process` naming no components is broken input (Table 71), not an absent one, and
    /// so is a name Cyan…Black without `/Process` (Table 70); both keep the alternate.
    ///
    fn spots_only(
        &mut self,
        space: &ColorSpace,
        count: usize,
        attributes: Option<&Src>,
    ) -> Result<bool, Error> {
        if !space.nchannel() || (0..count).any(|index| space.process_plane(index).is_some()) {
            return Ok(false);
        }
        let process = match attributes {
            Some(attributes) => match self.resolve(node_of(attributes))? {
                Some(node) => self.key_of(&node, b"Process")?,
                None => None,
            },
            None => None,
        };
        Ok(process.is_none())
    }

    /// The function of the `/Colorants` entry of the colourant `name`: Separation with an alternate
    /// DeviceCMYK and a 1 → 4 function; otherwise `None`: the entry may have an alternate of its own
    /// ([`Self::colorant_own`]). An entry that is a name reads as the value the parse of `space` looked
    /// up for it ([`ColorSpace::held_colorant`]), one level: no held value, or one that fails the same
    /// checks, gives `None`.
    fn colorant_cmyk(
        &mut self,
        space: &ColorSpace,
        attributes: Option<&Src>,
        name: &Name,
    ) -> Result<Option<Arc<Function>>, Error> {
        let Some(attributes) = attributes else {
            return Ok(None);
        };
        let Some(node) = self.resolve(node_of(attributes))? else {
            return Ok(None);
        };
        let Some(colorants) = self.key_of(&node, b"Colorants")? else {
            return Ok(None);
        };
        // The entry by the ink name of the parse: the key may hold byte 0
        // (`ifpdf_content::ink_name`).
        let key = node_object(&colorants)
            .and_then(Object::as_dict)
            .and_then(|dict| ifpdf_content::colorant_key(dict.iter().map(|(key, _)| key), name))
            .cloned();
        let Some(key) = key else {
            return Ok(None);
        };
        let Some(entry) = self.key_of(&colorants, key.as_bytes())? else {
            return Ok(None);
        };
        // A name entry held under the gs reading reads as its value.
        let entry = match node_object(&entry).and_then(Object::as_name) {
            Some(_) => match space.held_colorant(&key) {
                Some(held) => Node::Value(held.clone()),
                None => return Ok(None),
            },
            None => entry,
        };
        if array_len(&entry) != Some(4) {
            return Ok(None);
        }
        let mut item = |index: usize| -> Result<Option<Vec<u8>>, Error> {
            let found = self.reader()?.item(&entry, index)?;
            Ok(found
                .as_ref()
                .and_then(node_object)
                .and_then(Object::as_name)
                .map(<[u8]>::to_vec))
        };
        if item(0)?.as_deref() != Some(b"Separation") {
            return Ok(None);
        }
        if item(2)?.as_deref() != Some(b"DeviceCMYK") {
            // An ICCBased alternate read as DeviceCMYK.
            let alternate = self.reader()?.item(&entry, 2)?;
            let Some(alternate) = alternate else {
                return Ok(None);
            };
            if !self.cmyk_array_replaced(&alternate)? {
                return Ok(None);
            }
            if let Some(Node::Value(stream)) = self.reader()?.item(&alternate, 1)? {
                self.note_source_of(&Src::Value(stream), true)?;
            }
        }
        let Some(tint) = self.reader()?.item(&entry, 3)? else {
            return Ok(None);
        };
        let src = match tint {
            Node::Value(value) => Src::Value(value),
            Node::Object(object) => Src::Inline(object),
        };
        match self.function(&src)? {
            Ok(function) if function.inputs() == 1 && function.outputs() == 4 => Ok(Some(function)),
            _ => Ok(None),
        }
    }

    /// The function and the leaf of the alternate of the `/Colorants` entry of the colourant `name`,
    /// a valid Separation over any space (ISO 32000-2 §8.6.6.5: a component not on the device takes
    /// "the alternate colour space of that component"); `None`: no entry, one that does not parse,
    /// or whose function is broken or does not fit. Then the whole space goes through its alternate.
    /// The entry takes no `/Default*` of the page.
    fn colorant_own(
        &mut self,
        space: &ColorSpace,
        name: &Name,
    ) -> Result<Option<(Arc<Function>, Leaf)>, Error> {
        let doc = self.document()?;
        let entry = ifpdf_content::colorant_entries(doc, space, &[name], &mut self.work);
        let entry = entry.into_iter().next().flatten();
        let Some(ColorSpace::Separation {
            alternate, tint, ..
        }) = entry.as_deref()
        else {
            return Ok(None);
        };
        let Ok(leaf) = self.alternate_leaf(alternate)? else {
            return Ok(None);
        };
        Ok(match self.function(tint)? {
            Ok(function) if function.inputs() == 1 && function.outputs() == leaf.channels() => {
                Some((function, leaf))
            }
            _ => None,
        })
    }
}

/// The ranges of a and b of the Lab space.
type LabRange = ((f32, f32), (f32, f32));

/// The quantization path of a leaf.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Path {
    K,
    C,
    /// Path C up to frac, without cv (the CMYK equivalent, `%%SeparationColor`).
    Frac,
}

impl Path {
    /// u′ → the plate value by the path.
    fn apply(self, u: u16) -> u16 {
        match self {
            Path::K => path_k(u),
            Path::C => path_c(u),
            Path::Frac => quant::frac_c(u),
        }
    }
}

/// A Separation or DeviceN drawn through its alternate (§2.3); an alternate of a kind that is not
/// ready or broken ([`Converter::through_leaf`]) — that outcome.
fn through(leaf: Result<Leaf, Prepared>, function: Arc<Function>, standard: bool) -> Prepared {
    match leaf {
        Ok(leaf) => Prepared::Alternate(Box::new(Alternate {
            first: Vec::new(),
            function,
            leaf,
            standard,
        })),
        Err(prepared) => prepared,
    }
}

/// The range of the numbers of an ICCBased leaf: its clamp, or the Lab range of the profile
/// (the `/Range` of the space must match it, ISO 32000-2 Table 65).
fn leaf_ranges(leaf: &Leaf) -> Vec<(f32, f32)> {
    match &leaf.input {
        Input::Unit(ranges) => ranges.clone(),
        Input::Lab(ranges, _) => ranges.to_vec(),
        Input::LabProfile(_) => LAB_ENCODING.to_vec(),
    }
}

/// What the bytes 0 and 255 of an Indexed table over a leaf stand for (ISO 32000-2 8.6.6.3): of a
/// Lab space the ranges of its components, else the encoding of the link input.
fn entry_ranges(leaf: &Leaf) -> Vec<(f32, f32)> {
    match &leaf.input {
        Input::Unit(ranges) => vec![(0.0, 1.0); ranges.len()],
        Input::Lab(ranges, _) => lab_entry(ranges).to_vec(),
        Input::LabProfile(_) => LAB_ENCODING.to_vec(),
    }
}

/// [`entry_ranges`] of a Lab leaf. A reversed `/Range` pair (8.6.5.4: broken input) reads as the
/// encoding, as in gs, for every white point.
fn lab_entry(ranges: &[(f32, f32); 3]) -> [(f32, f32); 3] {
    let mut entry = *ranges;
    for (range, encoding) in entry.iter_mut().zip(LAB_ENCODING) {
        if range.0 > range.1 {
            *range = encoding;
        }
    }
    entry
}

/// Why [`Converter::load_stream`] gives no profile: the stream does not decode (a filter
/// error). Counted as C7 ([`Converter::icc_profile`]).
const PROFILE_STREAM_UNREAD: &str = "the profile stream does not decode";

/// Why [`Converter::load_stream`] gives no profile: the ICCBased profile is not a stream.
const PROFILE_NOT_STREAM: &str = "the profile is not a stream";

/// Why [`Converter::group_space`] gives no space of an ICCBased: no "from CIE" side.
const NO_FROM_CIE: &str = "the profile has no usable \"from CIE\" information";

/// The profile source of an ICCBased space whose profile the engine holds, not the file: the space
/// of a JPX image without `/ColorSpace` (ISO 32000-2 §7.4.9: the `colr` profile, sRGB, the gray of
/// the sRGB curve). The content stream never gives an ICCBased profile as an inline object (its
/// profile is a stream, ISO 32000-2 Table 65), so the bytes ride in [`Src::Inline`] as a string;
/// the converter reads them as it reads a profile stream, without a `/Range`.
pub fn held_profile(bytes: &[u8]) -> Src {
    Src::Inline(Object::Str(bytes.to_vec()))
}

/// The profile bytes `space` owns: the string of a space over a [`held_profile`]; 0 for any other
/// space, whose profile stays in the file.
fn held_bytes(space: &ColorSpace) -> usize {
    match space {
        ColorSpace::IccBased {
            profile: Src::Inline(Object::Str(bytes)),
            ..
        } => bytes.len(),
        _ => 0,
    }
}

/// Over how many colourants, those of the array and of `/Colorants` together, a registered DeviceN is
/// remembered ([`Converter::register`]), as `ifpdf-content` remembers its own registration.
const REMEMBER: usize = 8;

/// The colourants [`Converter::register`] walks for a DeviceN, or for the base of an Indexed or
/// Pattern; 0 for any other space.
fn listed(space: &ColorSpace) -> usize {
    match space {
        ColorSpace::Indexed { base, .. } | ColorSpace::Pattern { base: Some(base) } => listed(base),
        ColorSpace::DeviceN {
            names, colorants, ..
        } => colorants.len() + names.len(),
        _ => 0,
    }
}

/// What the `Arc` of a registered space keeps alive ([`Cached::Registered`]): its lists of names
/// with their bytes, what the parse derived for each name, and what it holds that is written
/// directly, not in an object of the file.
fn registered_memory(space: &ColorSpace) -> usize {
    /// The derived data of a name of the array: a spot colourant, its initial value and its facts.
    const DERIVED: usize = 2 * std::mem::size_of::<Name>();
    /// The plate of a name or a `/Colorants` key: the name and its place.
    const PLATE: usize = 2 * std::mem::size_of::<Name>();
    let listed = |names: &[Name], each: usize| -> usize {
        let one = |name: &Name| std::mem::size_of::<Name>() + each + name.as_bytes().len();
        names.iter().map(one).sum()
    };
    let own = match space {
        ColorSpace::Indexed { base, lookup, .. } => registered_memory(base) + inline_bytes(lookup),
        ColorSpace::Pattern { base: Some(base) } => registered_memory(base),
        ColorSpace::DeviceN {
            names,
            alternate,
            tint,
            attributes,
            colorants,
            process,
            ..
        } => {
            listed(names, DERIVED + PLATE)
                + listed(colorants, PLATE)
                + listed(process, 0)
                + std::mem::size_of::<ColorSpace>()
                + held_bytes(alternate)
                + inline_bytes(tint)
                + attributes.as_ref().map_or(0, inline_bytes)
        }
        _ => 0,
    };
    std::mem::size_of::<ColorSpace>() + own
}

/// The bytes of a value written directly: every object in it, its keys, names and strings. 0 for a
/// value of the file, which the document holds.
fn inline_bytes(src: &Src) -> usize {
    let Src::Inline(object) = src else {
        return 0;
    };
    let mut bytes = 0;
    let mut stack = vec![object];
    while let Some(object) = stack.pop() {
        bytes += std::mem::size_of::<Object>();
        match object {
            Object::Str(text) => bytes += text.len(),
            Object::Name(name) => bytes += name.as_bytes().len(),
            Object::Array(items) => stack.extend(items),
            Object::Dict(dict) => {
                for (key, value) in dict.iter() {
                    bytes += std::mem::size_of::<Name>() + key.as_bytes().len();
                    stack.push(value);
                }
            }
            _ => {}
        }
    }
    bytes
}

#[cfg(test)]
thread_local! {
    /// The colourant names [`Converter::register`] looked at.
    static LOOKED: Cell<usize> = const { Cell::new(0) };
}

/// Why [`Converter::load_stream`] gives no profile: the ICC facade does not open the bytes.
const PROFILE_REFUSED: &str = "the profile does not open";

/// [`PROFILE_REFUSED`] of a profile whose header names Lab data: its range is still known
/// ([`Converter::icc_profile`]).
const PROFILE_REFUSED_LAB: &str = "the profile of Lab data does not open";

/// The `/Alternate` of an ICCBased space of `n` components the engine takes when it cannot use
/// the profile (ISO 32000-2 8.6.5.5, Table 65): any space but Pattern with `n` components.
///
fn usable_alternate(n: u8, alternate: Option<&ColorSpace>) -> Option<&ColorSpace> {
    alternate.filter(|space| {
        !matches!(space, ColorSpace::Pattern { .. }) && space.components() == usize::from(n)
    })
}

/// An ICCBased profile, read: a leaf or a refusal, or not processed.
enum Profiled {
    Prepared(Prepared),
    Alternate(NotProcessed),
}

/// Why an ICCBased profile is not processed: `ranges` — the ICCBased `/Range`; `counted` —
/// count C7 even for a Device `/Alternate` (version ≥ 5, class, link, a stream that does
/// not read); `invalid` — invalid input (no stream, the stream does not read, lcms refuses
/// the profile).
struct NotProcessed {
    ranges: Vec<(f32, f32)>,
    why: &'static str,
    counted: bool,
    invalid: bool,
    /// The data space of the profile is Lab, whose range is the profile's, not [0, 1].
    lab: bool,
}

/// The ranges of the components of an ICCBased space.
type Ranges = Vec<(f32, f32)>;

/// An ICCBased `/Range` that is not 2·N numbers ([`Converter::icc_range`]).
struct RangeUnread;

/// A Device space, CalCMYK too (ISO 32000-2 8.6.5.1): its numbers are in [0, 1].
fn device_space(space: &ColorSpace) -> bool {
    matches!(
        space,
        ColorSpace::DeviceGray
            | ColorSpace::DeviceRGB
            | ColorSpace::DeviceCMYK
            | ColorSpace::CalCMYK(_)
    )
}

/// Clamp to `first`, then to the range of the leaf: one clamp to `first` clamped into the
/// leaf range (the ICCBased range, then the alternate's). Unit inputs and the ranges of
/// Lab compose; a Separation, DeviceN or Indexed alternate clamps its components to
/// `first` before its own range.
fn clamp_first(prepared: Prepared, first: &[(f32, f32)]) -> Prepared {
    let compose = |(lo, hi): (f32, f32), (a, b): (f32, f32)| (lo.clamp(a, b), hi.clamp(a, b));
    match prepared {
        Prepared::Leaf(mut leaf) => {
            match &mut leaf.input {
                Input::Unit(ranges) => {
                    for (range, &outer) in ranges.iter_mut().zip(first) {
                        if outer.0 <= outer.1 && range.0 <= range.1 {
                            *range = compose(outer, *range);
                        }
                    }
                }
                Input::Lab(ranges, _) => {
                    for (range, &outer) in ranges.iter_mut().zip(first) {
                        if outer.0 <= outer.1 && range.0 <= range.1 {
                            *range = compose(outer, *range);
                        }
                    }
                }
                Input::LabProfile(_) => {}
            }
            Prepared::Leaf(leaf)
        }
        Prepared::Alternate(mut alternate) => {
            compose_first(&mut alternate.first, first);
            Prepared::Alternate(alternate)
        }
        Prepared::Direct(mut direct) => {
            compose_first(&mut direct.first, first);
            Prepared::Direct(direct)
        }
        Prepared::Indexed(mut indexed) => {
            compose_first(&mut indexed.first, first);
            Prepared::Indexed(indexed)
        }
        other => other,
    }
}

/// `held` ranges after the outer ICCBased ranges `first`: clamp to `first`, then to `held`
/// (a chain of not processed ICCBased spaces).
fn compose_first(held: &mut Vec<(f32, f32)>, first: &[(f32, f32)]) {
    if held.is_empty() {
        *held = first.to_vec();
        return;
    }
    for (range, &(a, b)) in held.iter_mut().zip(first) {
        if a <= b && range.0 <= range.1 {
            *range = (a.clamp(range.0, range.1), b.clamp(range.0, range.1));
        }
    }
}

/// Components clamped to the ranges `first`; `first` empty — as they are.
fn clamped_first<'a>(
    components: &'a [f32],
    first: &[(f32, f32)],
    to: &'a mut Vec<f32>,
) -> &'a [f32] {
    if first.is_empty() {
        return components;
    }
    to.clear();
    to.extend(
        components
            .iter()
            .enumerate()
            .map(|(k, &c)| match first.get(k) {
                Some(&(lo, hi)) if lo <= hi && !c.is_nan() => c.clamp(lo, hi),
                _ => c,
            }),
    );
    to
}

/// The element-wise sum of the Ts1 sub-counts (8 and 16 bits).
fn add2(to: &mut [u64; 2], add: [u64; 2]) {
    for (slot, n) in to.iter_mut().zip(add) {
        *slot = slot.saturating_add(n);
    }
}

/// The tone of a gray leaf: the first component in [0, 1], NaN — 0 (as [`unit`]).
fn gray_tone(components: &[f32]) -> f32 {
    let g = components.first().copied().unwrap_or(0.0);
    if g.is_nan() { 0.0 } else { g.clamp(0.0, 1.0) }
}

/// DeviceCMYK → gray by ISO 32000-2 §10.4.2.3: gray = 1 − min(1, 0.3c + 0.59m + 0.11y + k) (the
/// components are clamped to [0, 1], NaN — 0).
fn cmyk_gray(components: &[f32]) -> f32 {
    let c = |k: usize| {
        let v = components.get(k).copied().unwrap_or(0.0);
        if v.is_nan() {
            0.0
        } else {
            f64::from(v.clamp(0.0, 1.0))
        }
    };
    let sum = 0.3 * c(0) + 0.59 * c(1) + 0.11 * c(2) + c(3);
    (1.0 - sum.min(1.0)) as f32
}

fn node_object(node: &Node) -> Option<&Object> {
    match node {
        Node::Value(value) => value.object(),
        Node::Object(object) => Some(object),
    }
}

fn array_len(node: &Node) -> Option<usize> {
    match node_object(node) {
        Some(Object::Array(items)) => Some(items.len()),
        _ => None,
    }
}

/// The answer of [`Converter::shade_quiet`] for a prepared space on `target`; `own`: the plates
/// have no blending space of their own ([`Converter::planes_near`]).
fn prepared_quiet(prepared: &Prepared, flag: bool, target: &Target, own: bool) -> bool {
    let leaf = |leaf: &Leaf| {
        matches!(leaf.family, Family::Cmyk { device: true, .. })
            && match target {
                Target::Planes => matches!(leaf.way, Way::Identity { .. }) && own,
                Target::MaskGray => true,
                _ => false,
            }
    };
    match prepared {
        Prepared::Leaf(own) => leaf(own),
        Prepared::Direct(direct) => {
            direct.mix.is_none() && direct.process.is_none() && matches!(target, Target::Planes)
        }
        Prepared::Alternate(alternate) => {
            !flag && !alternate.standard && alternate.function.quiet_unit() && leaf(&alternate.leaf)
        }
        _ => false,
    }
}

fn prepared_tint_safe(prepared: &Prepared) -> bool {
    match prepared {
        Prepared::Nothing
        | Prepared::All
        | Prepared::Dropped
        | Prepared::Leaf(_)
        | Prepared::Unready(_)
        | Prepared::Broken(_)
        | Prepared::Refused {
            fallback: Fallback::Skip,
            ..
        } => true,
        Prepared::Direct(direct) => match &direct.mix {
            None => true,
            Some(mix) => {
                mix.functions.iter().all(|(_, f)| f.fault_free_unit())
                    && mix.own.iter().all(|(_, f, _)| f.fault_free_unit())
            }
        },
        Prepared::Alternate(alt) => alt.function.fault_free_unit(),
        Prepared::Indexed(indexed) => prepared_tint_safe(&indexed.base),
        Prepared::Refused {
            fallback: Fallback::Space(inner),
            ..
        } => prepared_tint_safe(inner),
    }
}
