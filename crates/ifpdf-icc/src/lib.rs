//! Facade of LittleCMS 2.19.1: ICC transforms by the Ghostscript path — 16-bit input and output,
//! rendering intents 0–3, BPC, `HIGHRESPRECALC`, Lab in the ICC v4 encoding.
//!
//!
//! The library is embedded as an archive slice (`vendor/`) and built by `build.rs` with the
//! settings of the reference Homebrew build; its types do not leak out. The pixels match the
//! Homebrew LittleCMS that the reference gs is linked with.
//!
//! Each transform has its own lcms2 context: both profiles are opened in it, the transform is built
//! and the profiles are closed. One context is one memory budget and one error buffer. [`Profile`]
//! holds only checked bytes and the parsed header.
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

use std::ffi::c_int;
use std::fmt;
use std::sync::Arc;

mod elements;
#[allow(unsafe_code)]
mod ffi;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vendor_check;

/// The name and version of the embedded library — from `vendor/UPSTREAM`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Library {
    /// The name of the Homebrew formula, as in the gs reference manifest.
    pub name: &'static str,
    pub version: &'static str,
}

/// The embedded LittleCMS: `little-cms2` 2.19.1. Only reports.
pub fn library() -> Library {
    Library {
        name: env!("PDFE_ICC_LIBRARY_NAME"),
        version: env!("PDFE_ICC_LIBRARY_VERSION"),
    }
}

/// The kind of a facade error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The profile is broken or lcms2 refused without a clear reason.
    Malformed,
    /// lcms2 cannot do such a transform or such a tag type.
    Unsupported,
    /// A limit is exceeded: the profile size or the memory budget of the context.
    Limit,
    /// A wrong call: the model disagrees with the profile, buffer lengths, limits.
    Usage,
}

/// A facade error: the kind and the text (for lcms2 errors — its message).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}

impl Error {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Error {
            kind,
            message: message.into(),
        }
    }

    fn from_failure(failure: ffi::Failure, budget: usize) -> Self {
        match failure {
            ffi::Failure::Limit => Error::new(
                ErrorKind::Limit,
                format!("colour transform memory budget exceeded ({budget} bytes)"),
            ),
            ffi::Failure::Usage => Error::new(
                ErrorKind::Usage,
                "invalid arguments to the colour transform",
            ),
            ffi::Failure::Lcms { code, text } => {
                // The lcms2.h codes: 8 — cmsERROR_UNKNOWN_EXTENSION, 9 — cmsERROR_COLORSPACE_CHECK,
                // 13 — cmsERROR_NOT_SUITABLE.
                let kind = match code {
                    9 => ErrorKind::Usage,
                    8 | 13 => ErrorKind::Unsupported,
                    _ => ErrorKind::Malformed,
                };
                let message = if text.is_empty() {
                    "the colour transform failed without a message".to_string()
                } else {
                    format!("colour transform: {text}")
                };
                Error::new(kind, message)
            }
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for Error {}

/// Limits. Defaults: a profile up to 64 MiB, the lcms2 context budget 256 MiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The largest profile length in bytes; more gives [`ErrorKind::Limit`] before lcms2.
    pub max_profile_bytes: usize,
    /// The memory budget of one lcms2 context: both a single allocation and the sum of live ones.
    /// Going over the budget is always [`ErrorKind::Limit`]; small blocks (up to 4 KiB) still get
    /// up to 1 MiB beyond the budget, so that lcms2 does not crash where it does not check for
    /// failure (`csrc/shim.c`).
    pub max_memory: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_profile_bytes: 64 << 20,
            max_memory: 256 << 20,
        }
    }
}

impl Limits {
    fn check_memory(&self) -> Result<(), Error> {
        if self.max_memory == 0 {
            return Err(Error::new(
                ErrorKind::Usage,
                "colour transform memory budget is zero",
            ));
        }
        Ok(())
    }
}

/// The colour space of a profile (data or PCS).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorSpace {
    Gray,
    Rgb,
    Cmyk,
    Lab,
    Xyz,
    /// Other — an ICC signature.
    Other(u32),
}

impl ColorSpace {
    fn from_signature(sig: u32) -> Self {
        match &sig.to_be_bytes() {
            b"GRAY" => ColorSpace::Gray,
            b"RGB " => ColorSpace::Rgb,
            b"CMYK" => ColorSpace::Cmyk,
            b"Lab " => ColorSpace::Lab,
            b"XYZ " => ColorSpace::Xyz,
            _ => ColorSpace::Other(sig),
        }
    }
}

/// The profile class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    Input,
    Display,
    Output,
    Link,
    Abstract,
    ColorSpace,
    NamedColor,
    /// Other — an ICC signature.
    Other(u32),
}

impl Class {
    fn from_signature(sig: u32) -> Self {
        match &sig.to_be_bytes() {
            b"scnr" => Class::Input,
            b"mntr" => Class::Display,
            b"prtr" => Class::Output,
            b"link" => Class::Link,
            b"abst" => Class::Abstract,
            b"spac" => Class::ColorSpace,
            b"nmcl" => Class::NamedColor,
            _ => Class::Other(sig),
        }
    }
}

/// A parsed profile header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Header {
    color_space: ColorSpace,
    pcs: ColorSpace,
    class: Class,
    channels: Option<u8>,
}

impl Header {
    fn from_info(info: &ffi::Info) -> Self {
        Header {
            color_space: ColorSpace::from_signature(info.color_space),
            pcs: ColorSpace::from_signature(info.pcs),
            class: Class::from_signature(info.device_class),
            channels: u8::try_from(info.channels).ok(),
        }
    }
}

/// The header of the built-in Lab D50 — as `cmsCreateLab4Profile` sets it (`cmsvirt.c`; checked by
/// a unit test).
const LAB_D50_HEADER: Header = Header {
    color_space: ColorSpace::Lab,
    pcs: ColorSpace::Lab,
    class: Class::Abstract,
    channels: Some(3),
};

#[derive(Clone)]
enum Kind {
    Bytes(Arc<[u8]>),
    LabD50,
}

/// An ICC profile: checked bytes or the built-in Lab D50, and the parsed header. It holds no lcms2
/// objects of its own; `Send + Sync`.
#[derive(Clone)]
pub struct Profile {
    kind: Kind,
    header: Header,
}

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let source = match &self.kind {
            Kind::Bytes(bytes) => format!("{} bytes", bytes.len()),
            Kind::LabD50 => "built-in Lab D50".to_string(),
        };
        f.debug_struct("Profile")
            .field("source", &source)
            .field("header", &self.header)
            .finish()
    }
}

impl Profile {
    /// A profile from bytes. The header and the tag table are read by lcms2 in a temporary context
    /// with the budget `limits.max_memory`. A profile with a tag of processing elements (ICC.1:2022,
    /// 10.16) that would take more than 1024 steps for a colour, or 2^(channels + 3) if larger, is
    /// [`ErrorKind::Unsupported`]: ICC.1 sets no bound, this one is the engine's.
    pub fn from_bytes(bytes: &[u8], limits: &Limits) -> Result<Profile, Error> {
        limits.check_memory()?;
        if bytes.len() > limits.max_profile_bytes || u32::try_from(bytes.len()).is_err() {
            return Err(Error::new(
                ErrorKind::Limit,
                format!(
                    "profile of {} bytes exceeds the limit of {} bytes",
                    bytes.len(),
                    limits.max_profile_bytes.min(u32::MAX as usize)
                ),
            ));
        }
        let info = ffi::profile_info(ffi::Source::Bytes(bytes), limits.max_memory)
            .map_err(|f| Error::from_failure(f, limits.max_memory))?;
        let header = Header::from_info(&info);
        elements::check(bytes, header.channels)?;
        Ok(Profile {
            kind: Kind::Bytes(Arc::from(bytes)),
            header,
        })
    }

    /// The built-in Lab D50 (ICC v4): in [`Transform::new`] it is `cmsCreateLab4Profile` with the
    /// D50 white point.
    pub fn lab_d50() -> Profile {
        Profile {
            kind: Kind::LabD50,
            header: LAB_D50_HEADER,
        }
    }

    pub fn color_space(&self) -> ColorSpace {
        self.header.color_space
    }

    pub fn pcs(&self) -> ColorSpace {
        self.header.pcs
    }

    pub fn class(&self) -> Class {
        self.header.class
    }

    /// The number of channels of the data space; `None` — lcms2 does not know it.
    pub fn channels(&self) -> Option<u8> {
        self.header.channels
    }

    /// Whether the profile has the "from CIE" information a blending space needs (ISO 32000-2
    /// 8.6.5.5: "shall have both"): Lab D50 → the profile builds at relative colorimetric. A tag
    /// that is there but does not read is no information; a tag of another intent alone is none
    /// for this one (ICC.1:2022 8.10.2).
    pub fn has_from_cie(&self, limits: &Limits) -> Result<bool, Error> {
        limits.check_memory()?;
        ffi::profile_from_lab(self.source(), limits.max_memory)
            .map_err(|f| Error::from_failure(f, limits.max_memory))
    }

    /// The names of the device channels, in their order, from the tag `clrt` (ICC.1:2022 9.2.19 and
    /// 10.5: the first name is the first channel). `None`: no tag, one that does not read, or one
    /// with another number of names than the profile has channels. Bytes that are not UTF-8 are read
    /// with replacement characters. Only the memory limit is an error.
    pub fn colorants(&self, limits: &Limits) -> Result<Option<Vec<String>>, Error> {
        limits.check_memory()?;
        let names = ffi::profile_colorants(self.source(), limits.max_memory)
            .map_err(|f| Error::from_failure(f, limits.max_memory))?;
        if names.is_empty() || Some(names.len()) != self.channels().map(usize::from) {
            return Ok(None);
        }
        let names = names.iter();
        Ok(Some(
            names
                .map(|name| String::from_utf8_lossy(name).into_owned())
                .collect(),
        ))
    }

    /// Profile memory: the byte length and the size of the parsed header; for the built-in one,
    /// only the header. For counting caches.
    pub fn memory(&self) -> usize {
        let bytes = match &self.kind {
            Kind::Bytes(bytes) => bytes.len(),
            Kind::LabD50 => 0,
        };
        bytes + std::mem::size_of::<Header>()
    }

    fn source(&self) -> ffi::Source<'_> {
        match &self.kind {
            Kind::Bytes(bytes) => ffi::Source::Bytes(bytes),
            Kind::LabD50 => ffi::Source::LabD50,
        }
    }
}

/// What is wrong with the container of a profile that lcms2 reads all the same ([`damage`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Damage {
    /// The size field of the header says more than the bytes there are (ICC.1:2022, 7.2.2);
    /// `u32::MAX` where even the field is missing.
    Size { bytes: usize, says: u32 },
    /// The data of the tag number `index` of the table, or its entry, ends outside the `size` bytes
    /// the header says (7.3.4, 7.3.5).
    Tag { index: u32, size: u32 },
    /// The entry of the tag number `index` has the offset or the size 0: a tag holds at least its
    /// type (7.3.4, 7.3.5, 10.1).
    Empty { index: u32 },
}

impl fmt::Display for Damage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Damage::Size { bytes, says } => write!(f, "{bytes} bytes, its header says {says}"),
            Damage::Tag { index, size } => {
                write!(f, "tag {index} ends outside its {size} bytes")
            }
            Damage::Empty { index } => write!(f, "tag {index} is empty"),
        }
    }
}

/// The first damage of the container of `profile`: a profile cut off, or with a tag table that
/// points outside it or nowhere. lcms2 drops such a tag without a message and takes the table of
/// another rendering intent, so [`Profile::from_bytes`] takes the profile and its colours may be
/// others than those of the whole one. Bytes after the profile are no damage. The tag table alone
/// is read, not the tags.
///
/// # Examples
///
/// ```
/// use ifpdf_icc::{Damage, damage};
///
/// let mut profile = vec![0; 132];
/// profile[3] = 132;
/// assert_eq!(damage(&profile), None);
/// let cut = damage(&profile[..100]);
/// assert_eq!(cut, Some(Damage::Size { bytes: 100, says: 132 }));
/// ```
pub fn damage(profile: &[u8]) -> Option<Damage> {
    let number = |at: usize| {
        let field = profile.get(at..)?.first_chunk::<4>()?;
        Some(u32::from_be_bytes(*field))
    };
    let size = number(0).unwrap_or(u32::MAX);
    if size as usize > profile.len() {
        return Some(Damage::Size {
            bytes: profile.len(),
            says: size,
        });
    }
    // An entry of the table: signature, offset, size, from byte 132 (ICC.1:2022, 7.3).
    let mut at = 132;
    for index in 0..number(128).unwrap_or(0) {
        match number(at + 4).zip(number(at + 8)) {
            Some((0, _) | (_, 0)) => return Some(Damage::Empty { index }),
            Some((offset, length)) if u64::from(offset) + u64::from(length) <= u64::from(size) => {}
            _ => return Some(Damage::Tag { index, size }),
        }
        at += 12;
    }
    None
}

/// The data model of a transform; always 16 bits per channel: `TYPE_GRAY_16`, `TYPE_RGB_16`,
/// `TYPE_CMYK_16`, `TYPE_Lab_16` (Lab in the ICC v4 encoding).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Model {
    Gray,
    Rgb,
    Cmyk,
    Lab,
}

impl Model {
    /// The number of channels per pixel.
    pub fn channels(self) -> usize {
        match self {
            Model::Gray => 1,
            Model::Rgb | Model::Lab => 3,
            Model::Cmyk => 4,
        }
    }

    /// The model number in the shim (`model_format` in `csrc/shim.c`).
    fn code(self) -> c_int {
        match self {
            Model::Gray => 0,
            Model::Rgb => 1,
            Model::Cmyk => 2,
            Model::Lab => 3,
        }
    }
}

/// An ICC rendering intent 0–3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Intent {
    Perceptual,
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

impl Intent {
    fn code(self) -> c_int {
        match self {
            Intent::Perceptual => 0,
            Intent::RelativeColorimetric => 1,
            Intent::Saturation => 2,
            Intent::AbsoluteColorimetric => 3,
        }
    }
}

/// 'Keep black' of lcms2 in a CMYK → CMYK link: the intent code of `include/lcms2.h` — K
/// only 10, 11, 12 and K plane 13, 14, 15 for Perceptual, Relative and Saturation. For
/// Absolute lcms2 has no such intent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlackPreservation {
    /// `INTENT_PRESERVE_K_ONLY_*`: K without C, M, Y stays a single K (the tint follows the lcms2
    /// curve).
    KOnly,
    /// `INTENT_PRESERVE_K_PLANE_*`: the K plane is preserved, C, M, Y are fitted.
    KPlane,
}

impl BlackPreservation {
    /// The lcms2 intent code; for Absolute — `None`.
    fn code(self, intent: Intent) -> Option<c_int> {
        let base = match self {
            BlackPreservation::KOnly => 10,
            BlackPreservation::KPlane => 13,
        };
        match intent {
            Intent::Perceptual => Some(base),
            Intent::RelativeColorimetric => Some(base + 1),
            Intent::Saturation => Some(base + 2),
            Intent::AbsoluteColorimetric => None,
        }
    }
}

/// Black point compensation mode of a link (ISO 32000-2 §8.6.5.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BpcMode {
    /// No compensation, also none of what lcms2 forces on a version 4 destination at
    /// Perceptual and Saturation; at Perceptual between a profile before version 4 and one of
    /// version 4 on tables, the ICC.1:2022 §6.3.4.3 correction of the black of the connection
    /// space: to it from a source before version 4, back from it to a destination before
    /// version 4. A Lab space of version 4 has none, nor has a source without tables.
    None,
    /// The lcms2 flag `cmsFLAGS_BLACKPOINTCOMPENSATION` (the gs rule).
    Lcms,
    /// ISO 18619: the lcms2 flag at Relative; at Perceptual and Saturation the black points
    /// and mapping of ISO 18619 (§4.2.3–§4.2.6), the lcms2 link when the two matrices agree
    /// within 1e-6 ([`Transform::differs_from_lcms`] tells the other case).
    Iso18619,
}

impl BpcMode {
    /// The mode of [`Options::black_point_compensation`].
    fn of(options: &Options) -> BpcMode {
        if options.black_point_compensation {
            BpcMode::Lcms
        } else {
            BpcMode::None
        }
    }

    fn code(self) -> c_int {
        match self {
            BpcMode::None => 0,
            BpcMode::Lcms => 1,
            BpcMode::Iso18619 => 2,
        }
    }
}

/// The precalculation accuracy of lcms2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Precalc {
    /// `cmsFLAGS_HIGHRESPRECALC`.
    High,
    /// Without accuracy flags.
    Default,
    /// No precalculation (`cmsFLAGS_NOOPTIMIZE`): the pipeline of the profiles
    /// is applied as it is, so the tables of a device link are used unchanged.
    Off,
}

impl Precalc {
    /// The code of the shim (`precalc_flags` in `csrc/shim.c`).
    fn code(self) -> c_int {
        match self {
            Precalc::Default => 0,
            Precalc::High => 1,
            Precalc::Off => 2,
        }
    }
}

/// Transform parameters. The default is the gs flags: `HIGHRESPRECALC |
/// BLACKPOINTCOMPENSATION`, intent 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Options {
    pub intent: Intent,
    /// `true`: [`BpcMode::Lcms`]; `false`: [`BpcMode::None`] (no compensation, also none
    /// forced by lcms2 on a version 4 destination at Perceptual and Saturation).
    pub black_point_compensation: bool,
    pub precalc: Precalc,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            intent: Intent::RelativeColorimetric,
            black_point_compensation: true,
            precalc: Precalc::High,
        }
    }
}

/// An lcms2 transform with its own context. `Send + Sync`: `apply` takes `&self`, one transform can
/// be shared between threads.
pub struct Transform {
    handle: ffi::Handle,
    src_channels: usize,
    dst_model: Model,
    /// The 'Keep black' mode, if the link was built with it.
    black: Option<BlackPreservation>,
    /// The ISO 18619 link uses its own matrix, not the lcms2 one.
    not_lcms: bool,
}

impl fmt::Debug for Transform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Transform")
            .field("src_channels", &self.src_channels)
            .field("dst_model", &self.dst_model)
            .field("memory", &self.memory())
            .finish()
    }
}

impl Transform {
    /// Builds a transform in a new lcms2 context with the budget `limits.max_memory`. If the memory
    /// plugin refused even once — [`ErrorKind::Limit`], even when lcms2 returned an object: on a
    /// memory failure lcms2 silently builds a transform with a different output.
    pub fn new(
        src: &Profile,
        src_model: Model,
        dst: &Profile,
        dst_model: Model,
        options: &Options,
        limits: &Limits,
    ) -> Result<Transform, Error> {
        Transform::build(
            src,
            src_model,
            dst,
            dst_model,
            options,
            options.intent.code(),
            limits,
        )
    }

    /// Builds a link with the black point compensation `mode`; `options.black_point_compensation`
    /// is not read. [`Transform::new`] is this call with [`BpcMode::Lcms`] for `true` and
    /// [`BpcMode::None`] for `false`.
    pub fn with_bpc(
        src: &Profile,
        src_model: Model,
        dst: &Profile,
        dst_model: Model,
        options: &Options,
        mode: BpcMode,
        limits: &Limits,
    ) -> Result<Transform, Error> {
        Transform::build_mode(
            src,
            src_model,
            dst,
            dst_model,
            options,
            options.intent.code(),
            mode,
            limits,
        )
    }

    /// The link of a profile of five to seven inks: `apply` takes that many words a pixel, in the
    /// order of the profile's channels. Another number of channels is [`ErrorKind::Usage`]; the
    /// options and limits are those of [`Transform::new`].
    ///
    /// With [`Precalc::High`] and [`Precalc::Default`] lcms2 samples a table over all inputs, which
    /// is coarse and slow to build; [`Precalc::Off`] applies the profile's own tables.
    pub fn from_inks(
        src: &Profile,
        dst: &Profile,
        dst_model: Model,
        options: &Options,
        limits: &Limits,
    ) -> Result<Transform, Error> {
        let Some(inks @ 5..=7) = src.channels() else {
            return Err(Error::new(
                ErrorKind::Usage,
                format!(
                    "a source profile of {} channels, 5 to 7 inks are taken",
                    src.channels()
                        .map_or("unknown".to_string(), |n| n.to_string())
                ),
            ));
        };
        let src_side = ffi::Side {
            source: src.source(),
            // The shim's code of so many inks is their number (`model_format`).
            model: c_int::from(inks),
            channels: usize::from(inks),
        };
        let mode = BpcMode::of(options);
        let intent = options.intent.code();
        Transform::link(&src_side, dst, dst_model, options, intent, mode, limits)
    }

    /// The link is in [`BpcMode::Iso18619`] or [`BpcMode::Lcms`] at Perceptual or
    /// Saturation and the ISO 18619 matrix of its pair differs from the one lcms2 applies with
    /// its flag (in [`BpcMode::Lcms`] the link is the lcms2 one; the mark is the standard
    /// rule's).
    pub fn differs_from_lcms(&self) -> bool {
        self.not_lcms
    }

    /// The same link, marked as differing from lcms2 when `differs` is set (the mark is kept
    /// when it is already there): a link built from another one through
    /// [`Transform::freeze`] carries the mark of its first leg.
    #[must_use]
    pub fn marked(mut self, differs: bool) -> Transform {
        self.not_lcms |= differs;
        self
    }

    /// Builds a link with 'Keep black' `mode`: the lcms2 intent code from [`Options::intent`] (K
    /// only 10–12, K plane 13–15), flags as in [`Transform::new`]. An ordinary link — exactly
    /// [`Transform::new`] — is built if the intent is Absolute, the source or destination model is
    /// not CMYK, the destination class is not [`Class::Output`] (a check before lcms2: there K
    /// only is not built and K plane gives the identity), or lcms2 refused for a reason other than
    /// a limit. A memory refusal ([`ErrorKind::Limit`]) is an error, without an ordinary link.
    ///
    pub fn new_preserving_black(
        src: &Profile,
        src_model: Model,
        dst: &Profile,
        dst_model: Model,
        options: &Options,
        mode: BlackPreservation,
        limits: &Limits,
    ) -> Result<Transform, Error> {
        let code = match mode.code(options.intent) {
            Some(code)
                if src_model == Model::Cmyk
                    && dst_model == Model::Cmyk
                    && dst.class() == Class::Output =>
            {
                code
            }
            _ => return Transform::new(src, src_model, dst, dst_model, options, limits),
        };
        match Transform::build(src, src_model, dst, dst_model, options, code, limits) {
            Ok(mut transform) => {
                transform.black = Some(mode);
                Ok(transform)
            }
            Err(error) if error.kind == ErrorKind::Limit => Err(error),
            Err(_) => Transform::new(src, src_model, dst, dst_model, options, limits),
        }
    }

    /// The longest chain [`Transform::chain`] takes (`PDFE_ICC_CHAIN_MAX` in
    /// `csrc/shim.c`).
    pub const CHAIN_MAX: usize = 8;

    /// Builds one transform over `profiles` in a row: the multi-profile call of
    /// lcms2 (`cmsCreateMultiprofileTransformTHR`) with the one intent and the
    /// one black point compensation of `options` for every entry. A profile in
    /// the middle of a conversion is listed twice: as output, then as input.
    /// Black point compensation is defined per source/destination pair: two profiles at
    /// an intent other than a black preserving one are the link of [`Transform::new`]
    /// ([`BpcMode::Lcms`] or [`BpcMode::None`] by `options`); three and more take the
    /// lcms2 flag at every step when compensation is on and plain lcms2 when it is off
    /// (without the bypass of [`BpcMode::None`] at Perceptual and Saturation); with
    /// compensation on at Perceptual or Saturation they carry the
    /// [`Transform::differs_from_lcms`] mark (kind C12). `src_model` is the data model of
    /// the first profile, `dst_model` of the last; a chain of one [`Class::Link`] profile
    /// is that device link. One to [`Transform::CHAIN_MAX`] profiles, else
    /// [`ErrorKind::Usage`]; limits and other errors as [`Transform::new`].
    ///
    pub fn chain(
        profiles: &[&Profile],
        src_model: Model,
        dst_model: Model,
        options: &Options,
        limits: &Limits,
    ) -> Result<Transform, Error> {
        limits.check_memory()?;
        let mode = BpcMode::of(options);
        let sources: Vec<ffi::Source<'_>> = profiles.iter().map(|p| p.source()).collect();
        let first = match sources.first() {
            Some(&first) if sources.len() <= Transform::CHAIN_MAX => first,
            _ => {
                return Err(Error::new(
                    ErrorKind::Usage,
                    format!(
                        "a chain of {} profiles, 1 to {} are taken",
                        profiles.len(),
                        Transform::CHAIN_MAX
                    ),
                ));
            }
        };
        let side = |model: Model| ffi::Side {
            source: first,
            model: model.code(),
            channels: model.channels(),
        };
        let handle = ffi::Handle::chain(
            &sources,
            &side(src_model),
            &side(dst_model),
            options.intent.code(),
            options.precalc.code(),
            mode.code(),
            limits.max_memory,
        )
        .map_err(|f| Error::from_failure(f, limits.max_memory))?;
        let not_lcms = handle.not_lcms();
        Ok(Transform {
            handle,
            src_channels: src_model.channels(),
            dst_model,
            black: None,
            not_lcms,
        })
    }

    /// The transform as a device-link profile: the "transform to device link"
    /// call of lcms2 (`cmsTransform2DeviceLink`), profile version 3.4, the flags
    /// the transform was built with; the result is a 16-bit table sampled from
    /// the transform. The link is built in the context of the transform, within
    /// its memory budget: once that is exceeded this call fails with
    /// [`ErrorKind::Limit`], now and later. `limits` bound the profile returned
    /// as in [`Profile::from_bytes`].
    pub fn freeze(&self, limits: &Limits) -> Result<Profile, Error> {
        let budget = limits.max_memory;
        let bytes = self
            .handle
            .freeze()
            .map_err(|f| Error::from_failure(f, budget))?;
        Profile::from_bytes(&bytes, limits)
    }

    /// The 'Keep black' mode of the link; `None` — an ordinary link.
    pub fn black_preservation(&self) -> Option<BlackPreservation> {
        self.black
    }

    fn build(
        src: &Profile,
        src_model: Model,
        dst: &Profile,
        dst_model: Model,
        options: &Options,
        intent: c_int,
        limits: &Limits,
    ) -> Result<Transform, Error> {
        let mode = BpcMode::of(options);
        Transform::build_mode(
            src, src_model, dst, dst_model, options, intent, mode, limits,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_mode(
        src: &Profile,
        src_model: Model,
        dst: &Profile,
        dst_model: Model,
        options: &Options,
        intent: c_int,
        mode: BpcMode,
        limits: &Limits,
    ) -> Result<Transform, Error> {
        let src_side = ffi::Side {
            source: src.source(),
            model: src_model.code(),
            channels: src_model.channels(),
        };
        Transform::link(&src_side, dst, dst_model, options, intent, mode, limits)
    }

    fn link(
        src_side: &ffi::Side<'_>,
        dst: &Profile,
        dst_model: Model,
        options: &Options,
        intent: c_int,
        mode: BpcMode,
        limits: &Limits,
    ) -> Result<Transform, Error> {
        limits.check_memory()?;
        let dst_side = ffi::Side {
            source: dst.source(),
            model: dst_model.code(),
            channels: dst_model.channels(),
        };
        let handle = ffi::Handle::new(
            src_side,
            &dst_side,
            intent,
            options.precalc.code(),
            mode.code(),
            limits.max_memory,
        )
        .map_err(|f| Error::from_failure(f, limits.max_memory))?;
        let not_lcms = handle.not_lcms();
        Ok(Transform {
            handle,
            src_channels: src_side.channels,
            dst_model,
            black: None,
            not_lcms,
        })
    }

    /// Converts pixels: `input` — the channels of the input model in a row, `output` — of the
    /// output one. Lengths are multiples of the channel count, the pixel count is the same,
    /// otherwise [`ErrorKind::Usage`]. More than `u32::MAX` pixels go in parts.
    pub fn apply(&self, input: &[u16], output: &mut [u16]) -> Result<(), Error> {
        let in_ch = self.src_channels;
        let out_ch = self.dst_model.channels();
        if !input.len().is_multiple_of(in_ch)
            || !output.len().is_multiple_of(out_ch)
            || input.len() / in_ch != output.len() / out_ch
        {
            return Err(Error::new(
                ErrorKind::Usage,
                format!(
                    "buffer lengths {} and {} do not match {in_ch} channels and the model {:?}",
                    input.len(),
                    output.len(),
                    self.dst_model
                ),
            ));
        }
        let step = u32::MAX as usize;
        for (src, dst) in input
            .chunks(step * in_ch)
            .zip(output.chunks_mut(step * out_ch))
        {
            let pixels = u32::try_from(src.len() / in_ch)
                .map_err(|_| Error::new(ErrorKind::Usage, "chunk longer than u32::MAX pixels"))?;
            if !self.handle.apply(src, dst, pixels) {
                return Err(Error::new(ErrorKind::Usage, "chunk lengths do not match"));
            }
        }
        Ok(())
    }

    /// Live bytes of the transform context pool by the memory plugin counter. The structure of the
    /// context itself bypasses the plugin and is not counted; the profiles are closed by this
    /// moment.
    pub fn memory(&self) -> usize {
        self.handle.memory()
    }
}
