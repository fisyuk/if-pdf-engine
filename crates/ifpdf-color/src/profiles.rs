//! The engine profiles and the default links.
//!
//! Four profiles as bytes: `gray` (DeviceGray and ICCBased equal to it — only K, §4.4), `rgb`
//! (DeviceRGB), `cmyk` (DeviceCMYK and the source profile of the link §2.4), `output` (the output).
//! Identity — byte-for-byte equal profiles (§4.1).
//!
//! The default links (`rgb`, `cmyk`, Lab, `gray` → `output` by intent; `gray` — only for the
//! equivalent of a gray alternate with an intent other than Relative) are immutable and built once
//! per profile set (`OnceLock`) with `ifpdf_icc::Limits::default()`, not with the limits of the
//! page: the result does not depend on which thread built the link first. They do not enter the
//! work and memory count of the page.
use std::sync::{Arc, Mutex, OnceLock};

use ifpdf_icc::BpcMode;

use ifpdf_icc::{Model, Options as IccOptions, Precalc, Profile, Transform};
use sha2::{Digest, Sha256};

use crate::Intent;
use crate::iccw::{self, D50, Tag};
use crate::keep::KeepCmyk;

/// The built-in profiles (`crates/ifpdf-color/profiles/`, README — the source and sums).
const GRAY: &[u8] = include_bytes!("../profiles/sGrey-v4.icc");
const RGB: &[u8] = include_bytes!("../profiles/sRGB.icc");
const CMYK: &[u8] = include_bytes!("../profiles/ISOcoated_v2_bas.ICC");

/// The built-in gray profile `sGrey-v4.icc` (`profiles/README`): the gray profile of
/// [`Profiles::builtin`].
pub const fn builtin_gray_profile() -> &'static [u8] {
    GRAY
}

/// The built-in RGB profile `sRGB.icc` (`profiles/README`): the RGB profile of
/// [`Profiles::builtin`].
pub const fn builtin_rgb_profile() -> &'static [u8] {
    RGB
}

/// ROMM RGB (ISO 22028-2) as a matrix profile, built once: the space of a JPX image with `colr` 21
/// (ISO 32000-2 §7.4.9). The components are X = C/16 below C = 16/512 and C^1.8 from there on, the
/// white point is D50.
pub fn builtin_romm_rgb_profile() -> &'static [u8] {
    static ROMM: OnceLock<Vec<u8>> = OnceLock::new();
    ROMM.get_or_init(|| {
        // The chromaticities (x, y) of the primaries.
        let xyz = [(0.7347, 0.2653), (0.1596, 0.8404), (0.0366, 0.0001)]
            .map(|(x, y): (f64, f64)| [x / y, 1.0, (1.0 - x - y) / y]);
        let det = |m: &[[f64; 3]; 3]| -> f64 {
            let [a, b, c] = *m;
            a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
        };
        let whole = det(&xyz);
        // Each primary is scaled so that the three add up to the white point (Cramer's rule).
        let colorant = |i: usize| {
            let mut m = xyz;
            let mut primary = D50;
            if let Some(slot) = m.get_mut(i) {
                primary = std::mem::replace(slot, D50);
            }
            let scale = det(&m) / whole;
            iccw::xyz(primary.map(|v| v * scale))
        };
        let curve = || iccw::para_type3(1.8, 1.0, 0.0, 1.0 / 16.0, 16.0 / 512.0);
        let tags = [
            (b"desc", iccw::mluc("ROMM RGB")),
            (b"cprt", iccw::mluc("ifPDF Engine, public domain")),
            (b"wtpt", iccw::xyz(D50)),
            (b"rXYZ", colorant(0)),
            (b"gXYZ", colorant(1)),
            (b"bXYZ", colorant(2)),
            (b"rTRC", curve()),
            (b"gTRC", curve()),
            (b"bTRC", curve()),
        ]
        .map(|(sig, data)| Tag { sig: *sig, data });
        iccw::profile(b"mntr", b"RGB ", b"XYZ ", &tags)
    })
}

/// The built-in CMYK profile `ISOcoated_v2_bas.ICC` (basICColor, Zlib; based on FOGRA39L;
/// `profiles/README`): the `FOGRA39` output intent profile.
pub const fn builtin_cmyk_profile() -> &'static [u8] {
    CMYK
}

/// Where a page composed under the proof profile comes from ([`Profiles::return_link`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Return {
    /// The proof profile R itself: R → D.
    Proof,
    /// The gray profile G of the set: `[G, R, R, D]`.
    Gray,
}

/// The kind of a default link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LinkKind {
    Rgb,
    Cmyk,
    Lab,
    Gray,
}

/// The result of building a link: the link or the text of a facade error (without file strings).
type Built = Result<Arc<Transform>, &'static str>;

/// The profile bytes: built-in ones — from the program image without a copy on the heap (ISOcoated
/// — about 1 MB), others — shared `Arc`s.
#[derive(Clone)]
enum Bytes {
    Static(&'static [u8]),
    Shared(Arc<[u8]>),
}

impl std::ops::Deref for Bytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Bytes::Static(bytes) => bytes,
            Bytes::Shared(bytes) => bytes,
        }
    }
}

/// The name of a profile by its contents: the SHA-256 digest of its bytes, taken once per loaded
/// profile. Two profiles are byte-equal where their names are, so a comparison on the way of an
/// image sample costs the same at any profile size.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct ProfileId([u8; 32]);

impl ProfileId {
    pub(crate) fn of(bytes: &[u8]) -> ProfileId {
        ProfileId(Sha256::digest(bytes).into())
    }

    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// The engine profiles: bytes and default links. Opaque; shared between threads.
pub struct Profiles {
    gray: Bytes,
    rgb: Bytes,
    cmyk: Bytes,
    output: Bytes,
    /// Proof profile of the set ([`Profiles::with_proof`]): the links of an object's colour
    /// to the output go through it.
    proof: Option<Bytes>,
    /// The names of gray, rgb, cmyk, output and of the proof profile, each taken when first asked.
    ids: [OnceLock<ProfileId>; 5],
    /// The proof profile parsed once.
    proof_profile: OnceLock<Result<Profile, &'static str>>,
    /// `cmyk` is byte-equal to `output`: DeviceCMYK is the identity (§4.2).
    cmyk_identity: bool,
    /// The parsed output profile (for the file links).
    output_profile: OnceLock<Result<Profile, &'static str>>,
    /// The default links: black mode × kind × intent × black point compensation mode. The index
    /// is [`cache_index`].
    ///
    links: [OnceLock<Built>; LINK_KINDS * 12 * KeepCmyk::COUNT],
    /// The parsed recipe profiles: gray, rgb, cmyk (group targets).
    parsed: [OnceLock<Result<Profile, &'static str>>; 3],
    /// The links between the recipe profiles for group targets: source (gray, rgb, cmyk,
    /// output, Lab) × destination (gray, rgb, cmyk, output) × intent × black point compensation
    /// mode × black mode. The index is [`cache_index`].
    ///
    group_links: [OnceLock<Built>; GROUP_PAIRS * 12 * KeepCmyk::COUNT],
    /// The links of [`Profiles::return_link`]: source × black point compensation mode.
    returns: [OnceLock<Built>; 6],
    /// Sets that differ from this one by the output profile or the proof profile
    /// ([`Profiles::with_output`], [`Profiles::with_proof`]), at most [`OUTPUT_SETS`], the
    /// oldest dropped first.
    outputs: Mutex<Vec<Arc<Profiles>>>,
}

/// How many sets of [`Profiles::with_output`] and [`Profiles::with_proof`] one set
/// remembers: a run has at most three of the first (one per object kind) and one of the
/// second.
const OUTPUT_SETS: usize = 8;

impl std::fmt::Debug for Profiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Profiles")
            .field("gray", &self.gray.len())
            .field("rgb", &self.rgb.len())
            .field("cmyk", &self.cmyk.len())
            .field("output", &self.output.len())
            .finish()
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

/// The kinds of default link ([`LinkKind`]).
const LINK_KINDS: usize = 4;

/// The pairs of profiles of the set for group targets: source (5) × destination (4).
const GROUP_PAIRS: usize = 20;

/// The index of the `Profiles` link caches (`links`, `group_links`) — one function for both:
/// `code` — the kind of the default link or the pair of profiles of the set from `codes`, then the
/// intent, the black point compensation and the black mode. The mode is the most significant
/// dimension: with `Off` the indices are the earlier ones. A code outside `codes` — `None`.
///
pub(crate) fn cache_index(
    code: usize,
    codes: usize,
    intent: Intent,
    bpc: BpcMode,
    keep: KeepCmyk,
) -> Option<usize> {
    (code < codes)
        .then(|| keep.code() * codes * 12 + (code * 4 + intent_index(intent)) * 3 + bpc_index(bpc))
}

/// Place of the link mode in the cache index: none, lcms, ISO 18619.
pub(crate) fn bpc_index(bpc: BpcMode) -> usize {
    match bpc {
        BpcMode::None => 0,
        BpcMode::Lcms => 1,
        BpcMode::Iso18619 => 2,
    }
}

/// The parameters of the gs link (§4.1): the intent, BPC, `HIGHRESPRECALC`. The black point
/// compensation is the `bpc` option of the conversion (ISO 32000-2 §8.6.5.9: without the key
/// `/UseBlackPtComp` the choice is up to the processor).
pub(crate) fn icc_options(intent: Intent, bpc: bool) -> IccOptions {
    IccOptions {
        intent: match intent {
            Intent::Perceptual => ifpdf_icc::Intent::Perceptual,
            Intent::RelativeColorimetric => ifpdf_icc::Intent::RelativeColorimetric,
            Intent::Saturation => ifpdf_icc::Intent::Saturation,
            Intent::AbsoluteColorimetric => ifpdf_icc::Intent::AbsoluteColorimetric,
        },
        black_point_compensation: bpc,
        precalc: Precalc::High,
    }
}

impl Profiles {
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use ifpdf_color::{Model, Profiles, transform_api};
    ///
    /// let builtin = Profiles::builtin();
    /// // An RGB device: the built-in sRGB profile as the output profile.
    /// let rgb: Arc<[u8]> = Arc::from(transform_api::rgb(&builtin));
    /// let profiles = Profiles::new(
    ///     Arc::from(transform_api::gray(&builtin)),
    ///     rgb.clone(),
    ///     Arc::from(transform_api::cmyk(&builtin)),
    ///     rgb,
    /// );
    /// assert_eq!(profiles.output_model(), Ok(Model::Rgb));
    /// ```
    pub fn new(gray: Arc<[u8]>, rgb: Arc<[u8]>, cmyk: Arc<[u8]>, output: Arc<[u8]>) -> Profiles {
        Profiles::of(
            Bytes::Shared(gray),
            Bytes::Shared(rgb),
            Bytes::Shared(cmyk),
            Bytes::Shared(output),
            None,
        )
    }

    fn of(gray: Bytes, rgb: Bytes, cmyk: Bytes, output: Bytes, proof: Option<Bytes>) -> Profiles {
        let cmyk_identity = cmyk[..] == output[..];
        Profiles {
            gray,
            rgb,
            cmyk,
            output,
            proof,
            ids: std::array::from_fn(|_| OnceLock::new()),
            proof_profile: OnceLock::new(),
            cmyk_identity,
            output_profile: OnceLock::new(),
            links: std::array::from_fn(|_| OnceLock::new()),
            parsed: std::array::from_fn(|_| OnceLock::new()),
            group_links: std::array::from_fn(|_| OnceLock::new()),
            returns: std::array::from_fn(|_| OnceLock::new()),
            outputs: Mutex::new(Vec::new()),
        }
    }

    /// The set with the same gray, RGB and CMYK profiles and the output profile `output`
    /// (the output profile of an object kind). Bytes equal to the output of this set give
    /// this set; a set built once is shared, with its default links, by every page of the
    /// run.
    pub(crate) fn with_output(self: &Arc<Profiles>, output: &Arc<[u8]>) -> Arc<Profiles> {
        if output[..] == self.output[..] {
            return self.clone();
        }
        self.variant(Bytes::Shared(output.clone()), self.proof.clone())
    }

    /// The set with the same profiles and the proof profile `proof`; built once and
    /// shared, with its default links, by every page of the run.
    pub(crate) fn with_proof(self: &Arc<Profiles>, proof: &Arc<[u8]>) -> Arc<Profiles> {
        self.variant(self.output.clone(), Some(Bytes::Shared(proof.clone())))
    }

    /// The remembered set with the gray, RGB and CMYK profiles of this one, the output
    /// `output` and the proof `proof`; built when there is none.
    fn variant(self: &Arc<Profiles>, output: Bytes, proof: Option<Bytes>) -> Arc<Profiles> {
        let same = |a: &Option<Bytes>, b: &Option<Bytes>| match (a, b) {
            (Some(a), Some(b)) => a[..] == b[..],
            (None, None) => true,
            _ => false,
        };
        let mut sets = self
            .outputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(set) = sets
            .iter()
            .find(|set| set.output[..] == output[..] && same(&set.proof, &proof))
        {
            return set.clone();
        }
        let set = Arc::new(Profiles::of(
            self.gray.clone(),
            self.rgb.clone(),
            self.cmyk.clone(),
            output,
            proof,
        ));
        if sets.len() >= OUTPUT_SETS {
            sets.remove(0);
        }
        sets.push(set.clone());
        set
    }

    /// The built-in set (R13): `sGrey-v4.icc`, `sRGB.icc`, `ISOcoated_v2_bas.ICC` (cmyk and
    /// output). One per process: its default links are shared by all documents. The bytes are not
    /// copied: `Options` without profiles allocates no memory for them.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use ifpdf_color::{Model, Profiles};
    ///
    /// let builtin = Profiles::builtin();
    /// assert!(Arc::ptr_eq(&builtin, &Profiles::builtin()));
    /// assert_eq!(builtin.output_model(), Ok(Model::Cmyk));
    /// ```
    pub fn builtin() -> Arc<Profiles> {
        static BUILTIN: OnceLock<Arc<Profiles>> = OnceLock::new();
        BUILTIN
            .get_or_init(|| {
                Arc::new(Profiles::of(
                    Bytes::Static(GRAY),
                    Bytes::Static(RGB),
                    Bytes::Static(CMYK),
                    Bytes::Static(CMYK),
                    None,
                ))
            })
            .clone()
    }

    pub(crate) fn gray(&self) -> &[u8] {
        &self.gray
    }

    pub(crate) fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    pub(crate) fn cmyk(&self) -> &[u8] {
        &self.cmyk
    }

    pub(crate) fn output(&self) -> &[u8] {
        &self.output
    }

    pub(crate) fn cmyk_identity(&self) -> bool {
        self.cmyk_identity
    }

    /// A source with the bytes `bytes` reaches the output without a link: byte-equal to
    /// the output profile and, under a proof profile, to the proof as well (S equal to D is no
    /// skip, S equal to R is). The set's own default CMYK profile was compared when the set
    /// was made ([`Profiles::cmyk_identity`]).
    pub(crate) fn direct(&self, bytes: &[u8]) -> bool {
        let same = if std::ptr::eq(bytes, self.cmyk()) {
            self.cmyk_identity
        } else {
            *bytes == self.output[..]
        };
        same && !(self.proof.is_some() && self.proofs(Some(ProfileId::of(bytes))))
    }

    /// [`Profiles::proofs`] for the default space `kind` (the bytes its link in
    /// [`Profiles::link`] is built from).
    pub(crate) fn proofs_kind(&self, kind: LinkKind) -> bool {
        self.proof.is_some()
            && self.proofs(self.own_id(match kind {
                LinkKind::Rgb => Own::Rgb,
                LinkKind::Cmyk => Own::Cmyk,
                LinkKind::Lab => Own::Lab,
                LinkKind::Gray => Own::Gray,
            }))
    }

    /// The link of a source with the name `id` (`None` — built-in Lab) to the output
    /// goes through the proof profile: there is one, and the source is neither it nor the
    /// gray profile of the set.
    pub(crate) fn proofs(&self, id: Option<ProfileId>) -> bool {
        let Some(proof) = &self.proof else {
            return false;
        };
        id.is_none_or(|id| id != self.id_at(4, proof) && Some(id) != self.own_id(Own::Gray))
    }

    /// The proof profile parsed once, with the model of its data: RGB, CMYK or Gray.
    pub(crate) fn proof_profile(&self) -> Result<Option<(&Profile, Model)>, &'static str> {
        let Some(bytes) = &self.proof else {
            return Ok(None);
        };
        let profile = self
            .proof_profile
            .get_or_init(|| {
                Profile::from_bytes(bytes, &ifpdf_icc::Limits::default())
                    .map_err(|_| "the proof profile cannot be read")
            })
            .as_ref()
            .map_err(|message| *message)?;
        let model = match profile.color_space() {
            ifpdf_icc::ColorSpace::Cmyk => Model::Cmyk,
            ifpdf_icc::ColorSpace::Rgb => Model::Rgb,
            ifpdf_icc::ColorSpace::Gray => Model::Gray,
            _ => return Err("the proof profile is not RGB, CMYK or Gray"),
        };
        Ok(Some((profile, model)))
    }

    /// The output profile, parsed once; it must be CMYK.
    pub(crate) fn output_profile(&self) -> Result<&Profile, &'static str> {
        self.output_profile
            .get_or_init(|| {
                let profile = Profile::from_bytes(&self.output, &ifpdf_icc::Limits::default())
                    .map_err(|_| "output profile is unreadable")?;
                // A CMYK device (plates), RGB or gray.
                if !matches!(
                    profile.color_space(),
                    ifpdf_icc::ColorSpace::Cmyk
                        | ifpdf_icc::ColorSpace::Rgb
                        | ifpdf_icc::ColorSpace::Gray
                ) {
                    return Err("output profile is not CMYK, RGB or gray");
                }
                Ok(profile)
            })
            .as_ref()
            .map_err(|message| *message)
    }

    /// The device profile model: CMYK is the plates, RGB or gray is an RGB or gray device. An
    /// error means the profile is unreadable or not of these models.
    pub fn output_model(&self) -> Result<crate::link::Model, &'static str> {
        Ok(match self.output_profile()?.color_space() {
            ifpdf_icc::ColorSpace::Rgb => crate::link::Model::Rgb,
            ifpdf_icc::ColorSpace::Gray => crate::link::Model::Gray,
            _ => crate::link::Model::Cmyk,
        })
    }

    /// The model of a set profile for a link (for `Own::Output` the device profile model).
    pub(crate) fn own_model(&self, own: Own) -> Model {
        match (own, self.output_model()) {
            (Own::Output, Ok(crate::link::Model::Rgb)) => Model::Rgb,
            (Own::Output, Ok(crate::link::Model::Gray)) => Model::Gray,
            _ => own.model(),
        }
    }

    /// The default link of the kind `kind` with the intent `intent`, compensation mode `bpc` (R7)
    /// and black mode `keep` (for a source that is not CMYK, `Off`).
    pub(crate) fn link(
        &self,
        kind: LinkKind,
        intent: Intent,
        bpc: BpcMode,
        keep: KeepCmyk,
    ) -> Built {
        let source_model = match kind {
            LinkKind::Rgb => Model::Rgb,
            LinkKind::Cmyk => Model::Cmyk,
            LinkKind::Lab => Model::Lab,
            LinkKind::Gray => Model::Gray,
        };
        let keep = keep.effective(source_model, self.own_model(Own::Output));
        let slot = cache_index(kind.code(), LINK_KINDS, intent, bpc, keep)
            .and_then(|index| self.links.get(index));
        let Some(slot) = slot else {
            return Err("no link");
        };
        slot.get_or_init(|| {
            let output = self.output_profile()?;
            let limits = ifpdf_icc::Limits::default();
            let (source, model) = match kind {
                LinkKind::Rgb => (
                    Profile::from_bytes(&self.rgb, &limits)
                        .map_err(|_| "rgb profile is unreadable")?,
                    Model::Rgb,
                ),
                LinkKind::Cmyk => (
                    Profile::from_bytes(&self.cmyk, &limits)
                        .map_err(|_| "cmyk profile is unreadable")?,
                    Model::Cmyk,
                ),
                LinkKind::Lab => (Profile::lab_d50(), Model::Lab),
                LinkKind::Gray => (
                    Profile::from_bytes(&self.gray, &limits)
                        .map_err(|_| "gray profile is unreadable")?,
                    Model::Gray,
                ),
            };
            if self.proofs_kind(kind)
                && let Some((proof, proof_model)) = self.proof_profile()?
            {
                return crate::keep::proofed(
                    &source,
                    model,
                    proof,
                    proof_model,
                    output,
                    self.own_model(Own::Output),
                    &icc_options(intent, bpc != BpcMode::None),
                    bpc,
                    keep,
                    &limits,
                )
                .map(Arc::new)
                .map_err(|_| "the link through the proof profile cannot be built");
            }
            crate::keep::transform(
                &source,
                model,
                output,
                self.own_model(Own::Output),
                &icc_options(intent, bpc != BpcMode::None),
                bpc,
                keep,
                &limits,
            )
            .map(Arc::new)
            .map_err(|_| "default link is not built")
        })
        .clone()
    }

    /// The return leg of a page composed under the proof profile of this set, into its output:
    /// RelativeColorimetric, compensation mode `bpc`, no black mode. From the RGB and CMYK
    /// profiles of the set it is [`Profiles::link`], which goes through the proof; the gray one
    /// does not there ([`Profiles::proofs`]).
    pub(crate) fn return_link(&self, from: Return, bpc: BpcMode) -> Built {
        let at = 3 * usize::from(from == Return::Gray) + bpc_index(bpc);
        let Some(slot) = self.returns.get(at) else {
            return Err("no link");
        };
        slot.get_or_init(|| {
            let Some((proof, proof_model)) = self.proof_profile()? else {
                return Err("no proof profile");
            };
            let output = self.output_profile()?;
            let model = self.own_model(Own::Output);
            let options = icc_options(Intent::RelativeColorimetric, bpc != BpcMode::None);
            let limits = ifpdf_icc::Limits::default();
            let off = KeepCmyk::Off;
            match from {
                Return::Proof => crate::keep::transform(
                    proof,
                    proof_model,
                    output,
                    model,
                    &options,
                    bpc,
                    off,
                    &limits,
                ),
                Return::Gray => crate::keep::proofed(
                    &self.own_profile(Own::Gray)?,
                    Model::Gray,
                    proof,
                    proof_model,
                    output,
                    model,
                    &options,
                    bpc,
                    off,
                    &limits,
                ),
            }
            .map(Arc::new)
            .map_err(|_| "the link from the proof profile to the output cannot be built")
        })
        .clone()
    }
}

/// The profile of the set for group targets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Own {
    Gray,
    Rgb,
    Cmyk,
    Output,
    /// The built-in Lab D50 (a source only).
    Lab,
}

impl Own {
    fn code(self) -> usize {
        match self {
            Own::Gray => 0,
            Own::Rgb => 1,
            Own::Cmyk => 2,
            Own::Output => 3,
            Own::Lab => 4,
        }
    }

    pub(crate) fn model(self) -> Model {
        match self {
            Own::Gray => Model::Gray,
            Own::Rgb => Model::Rgb,
            Own::Cmyk | Own::Output => Model::Cmyk,
            Own::Lab => Model::Lab,
        }
    }
}

impl Profiles {
    /// The bytes of a profile of the set; for Lab — `None`.
    pub(crate) fn own_bytes(&self, own: Own) -> Option<&[u8]> {
        match own {
            Own::Gray => Some(&self.gray),
            Own::Rgb => Some(&self.rgb),
            Own::Cmyk => Some(&self.cmyk),
            Own::Output => Some(&self.output),
            Own::Lab => None,
        }
    }

    /// The name of a profile of the set; for Lab — `None`.
    pub(crate) fn own_id(&self, own: Own) -> Option<ProfileId> {
        let bytes = self.own_bytes(own)?;
        Some(self.id_at(own.code(), bytes))
    }

    /// The name at place `at` of [`Profiles::ids`], `bytes` being the profile of the place.
    fn id_at(&self, at: usize, bytes: &[u8]) -> ProfileId {
        match self.ids.get(at) {
            Some(id) => *id.get_or_init(|| ProfileId::of(bytes)),
            None => ProfileId::of(bytes),
        }
    }

    /// The parsed profile of the set.
    pub(crate) fn own_profile(&self, own: Own) -> Result<Profile, &'static str> {
        let index = match own {
            Own::Gray => 0,
            Own::Rgb => 1,
            Own::Cmyk => 2,
            Own::Output => return self.output_profile().cloned(),
            Own::Lab => return Ok(Profile::lab_d50()),
        };
        let Some(slot) = self.parsed.get(index) else {
            return Err("no profile");
        };
        slot.get_or_init(|| {
            let bytes = self.own_bytes(own).unwrap_or_default();
            Profile::from_bytes(bytes, &ifpdf_icc::Limits::default())
                .map_err(|_| "recipe profile is unreadable")
        })
        .clone()
    }

    /// The link between the profiles of the set `src` → `dst` with the intent, the compensation
    /// `bpc` (16 bits, HIGHRES) and the black mode `keep` (for a non-CMYK → CMYK pair — `Off`): a
    /// constant of the set, outside the page count.
    pub(crate) fn group_link(
        &self,
        src: Own,
        dst: Own,
        intent: Intent,
        bpc: BpcMode,
        keep: KeepCmyk,
    ) -> Built {
        let keep = keep.effective(self.own_model(src), self.own_model(dst));
        let pair = src.code() * 4 + dst.code().min(3);
        let slot = cache_index(pair, GROUP_PAIRS, intent, bpc, keep)
            .and_then(|index| self.group_links.get(index));
        let Some(slot) = slot else {
            return Err("no link");
        };
        slot.get_or_init(|| {
            let source = self.own_profile(src)?;
            let target = self.own_profile(dst)?;
            crate::keep::transform(
                &source,
                self.own_model(src),
                &target,
                self.own_model(dst),
                &icc_options(intent, bpc != BpcMode::None),
                bpc,
                keep,
                &ifpdf_icc::Limits::default(),
            )
            .map(Arc::new)
            .map_err(|_| "link of the recipe profiles is not built")
        })
        .clone()
    }
}

impl LinkKind {
    fn code(self) -> usize {
        match self {
            LinkKind::Rgb => 0,
            LinkKind::Cmyk => 1,
            LinkKind::Lab => 2,
            LinkKind::Gray => 3,
        }
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::{BpcMode, GROUP_PAIRS, LINK_KINDS, bpc_index, cache_index};
    use crate::Intent;
    use crate::keep::KeepCmyk;

    /// The index function of the `Profiles` caches: all combinations of the kind or pair, the
    /// intent, BPC and the mode give different indices within the arrays; with `Off` — the earlier
    /// indices `((code·4 + intent)·2 + bpc)`.
    #[test]
    fn cache_index_is_injective() {
        let intents = [
            Intent::Perceptual,
            Intent::RelativeColorimetric,
            Intent::Saturation,
            Intent::AbsoluteColorimetric,
        ];
        let keeps = [KeepCmyk::Off, KeepCmyk::LcmsKOnly, KeepCmyk::LcmsKPlane];
        for codes in [LINK_KINDS, GROUP_PAIRS] {
            let len = codes * 12 * KeepCmyk::COUNT;
            let mut seen = vec![false; len];
            for code in 0..codes {
                for (i, &intent) in intents.iter().enumerate() {
                    for bpc in [BpcMode::None, BpcMode::Lcms, BpcMode::Iso18619] {
                        for keep in keeps {
                            let index = cache_index(code, codes, intent, bpc, keep).unwrap();
                            assert!(index < len, "{codes}: {index}");
                            assert!(!seen[index], "{codes}: {index} twice");
                            seen[index] = true;
                            if keep == KeepCmyk::Off {
                                assert_eq!(index, (code * 4 + i) * 3 + bpc_index(bpc));
                            }
                        }
                    }
                }
            }
            assert!(seen.iter().all(|&s| s));
            assert_eq!(
                cache_index(codes, codes, intents[0], BpcMode::None, keeps[0]),
                None
            );
        }
    }

    /// The built-in bytes are the files whose sums are written in `profiles/README` (R13).
    #[test]
    fn profiles_match_readme() {
        let readme = include_str!("../profiles/README");
        for (name, bytes) in [
            ("sGrey-v4.icc", super::GRAY),
            ("sRGB.icc", super::RGB),
            ("ISOcoated_v2_bas.ICC", super::CMYK),
        ] {
            let line = readme
                .lines()
                .find(|line| line.split_whitespace().nth(1) == Some(name))
                .unwrap_or_else(|| panic!("{name} is not in README"));
            let expected = line.split_whitespace().nth(4).expect("sum");
            let size: usize = line
                .split_whitespace()
                .nth(3)
                .expect("byte")
                .parse()
                .expect("number");
            let digest: String = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(digest, expected, "{name}");
            assert_eq!(bytes.len(), size, "{name}");
        }
    }
}
