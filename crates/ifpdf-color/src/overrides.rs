//! Colour keys of a run: an intent that replaces the intents of the page, and the output profile,
//! intent, black point compensation and black mode of the objects of one kind. Printer's options:
//! without them ([`Options::overrides`] `None`, or every field `None`) the conversion is the one of
//! the standard.
//!
//! The rule of a kind: an object of the kind gets the values it would get in a run whose page-wide
//! output profile, intent key, `bpc` and `keep_black.cmyk` are the values of the kind. It acts
//! where the colour of an object is converted to the plates or to a group whose blending space is
//! the output space; conversions into a group with its own colour space, of a group buffer and into
//! a soft mask use the page-wide values.
//!
//! [`Options::overrides`]: crate::Options::overrides

use std::sync::Arc;

use crate::{Intent, KeepCmyk};

/// The kind of a painted object.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Kind {
    /// Path fill and stroke, shadings.
    Vector,
    /// Image XObjects and inline images, stencil masks included.
    Image,
    /// Glyphs of the text-showing operators; everything painted inside a Type 3 glyph
    /// procedure.
    Text,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Vector, Kind::Image, Kind::Text];

    /// The place of the kind in [`Overrides::kinds`].
    pub const fn index(self) -> usize {
        match self {
            Kind::Vector => 0,
            Kind::Image => 1,
            Kind::Text => 2,
        }
    }
}

/// The colour of the objects of one kind; a `None` field leaves the page-wide value.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct KindColor {
    /// Output profile: of the colour model of the page-wide output profile, otherwise
    /// [`Converter::new`](crate::Converter::new) gives [`Error::Profile`](crate::Error).
    pub output: Option<Arc<[u8]>>,
    /// Rendering intent; stronger than [`Overrides::intent`].
    pub intent: Option<Intent>,
    /// Black point compensation.
    pub bpc: Option<bool>,
    /// Black mode of CMYK colour.
    pub keep: Option<KeepCmyk>,
}

/// The colour keys of a run. Built from [`Overrides::default`] field by field.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct Overrides {
    /// Replaces every intent taken from the page: the `ri` operator, ExtGState `/RI`,
    /// image `/Intent` (ISO 32000-2 §8.6.5.8).
    pub intent: Option<Intent>,
    /// By kind, at [`Kind::index`].
    pub kinds: [KindColor; 3],
    /// Proof profile: the colour of an object goes from its ICC source S to the output
    /// profile D of its kind through this profile R, S → R → R → D. S byte-equal to R goes
    /// by the ordinary link; DeviceGray, and ICCBased with the gray profile of the set, go
    /// as without it; spot inks on their plates do not change. Acts where a kind acts.
    ///
    ///
    /// A page of a CMYK device that goes to the transparency compositor is composed as on a device
    /// whose output profile is R (ISO 32000-2 §11.4.7): S → R by the intent of the object,
    /// DeviceGray included, and the finished page R → D once, RelativeColorimetric; the output
    /// profile of a kind does not act there. R byte-equal to D changes nothing on such a page
    /// ([`Converter::compose_under_proof`](crate::Converter::compose_under_proof)).
    ///
    /// A profile that cannot be read, or cannot stand in the
    /// middle of a chain: [`Error::Profile`](crate::Error) from
    /// [`Converter::new`](crate::Converter::new) or a refused link.
    pub proof: Option<Arc<[u8]>>,
}

impl Overrides {
    pub fn kind(&self, kind: Kind) -> &KindColor {
        let [vector, image, text] = &self.kinds;
        match kind {
            Kind::Vector => vector,
            Kind::Image => image,
            Kind::Text => text,
        }
    }

    pub fn kind_mut(&mut self, kind: Kind) -> &mut KindColor {
        let [vector, image, text] = &mut self.kinds;
        match kind {
            Kind::Vector => vector,
            Kind::Image => image,
            Kind::Text => text,
        }
    }
}

/// A proof profile ([`Overrides::proof`]) can stand in the middle of a chain: it is read,
/// its data is RGB, CMYK or Gray, and the library takes it as an output, then as an
/// input.
///
/// # Examples
///
/// ```
/// use ifpdf_color::{Profiles, proof_chains, transform_api};
///
/// assert!(!proof_chains(b"not a profile"));
/// assert!(proof_chains(transform_api::cmyk(&Profiles::builtin())));
/// ```
pub fn proof_chains(bytes: &[u8]) -> bool {
    let limits = ifpdf_icc::Limits::default();
    let Ok(profile) = ifpdf_icc::Profile::from_bytes(bytes, &limits) else {
        return false;
    };
    let model = match profile.color_space() {
        ifpdf_icc::ColorSpace::Cmyk => ifpdf_icc::Model::Cmyk,
        ifpdf_icc::ColorSpace::Rgb => ifpdf_icc::Model::Rgb,
        ifpdf_icc::ColorSpace::Gray => ifpdf_icc::Model::Gray,
        _ => return false,
    };
    let options = crate::profiles::icc_options(Intent::RelativeColorimetric, true);
    ifpdf_icc::Transform::chain(&[&profile, &profile], model, model, &options, &limits).is_ok()
}

/// Why a device link profile is not taken ([`DeviceLink::new`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceLinkError {
    /// The bytes are not an ICC profile the library reads, or exceed the limits.
    Profile(String),
    /// The profile class is not `link`.
    Class,
    /// The link is not CMYK → CMYK.
    Space,
    /// The library does not build the transform of the link.
    Transform(String),
}

impl std::fmt::Display for DeviceLinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeviceLinkError::Profile(text) => write!(f, "the device link profile: {text}"),
            DeviceLinkError::Class => write!(f, "the device link profile is not of class link"),
            DeviceLinkError::Space => write!(f, "the device link profile is not CMYK to CMYK"),
            DeviceLinkError::Transform(text) => write!(f, "the device link transform: {text}"),
        }
    }
}

impl std::error::Error for DeviceLinkError {}

/// A plate sample a [`DeviceLink`] reads and writes: 8 or 16 bit.
pub trait LinkSample: Copy + Eq + Default {
    /// The sample as the 16-bit input of the link: an 8-bit `v` is `v · 257`.
    fn to_link(self) -> u16;
    /// The 16-bit output of the link as a plate sample: the value itself at 16 bit, and
    /// `u >> 8` at 8 bit ([`crate::quant::eight`], the 8-bit value of a plate). So a
    /// sample the link maps to itself comes back unchanged at both depths.
    fn from_link(u: u16) -> Self;
}

impl LinkSample for u8 {
    fn to_link(self) -> u16 {
        u16::from(self) * 257
    }

    fn from_link(u: u16) -> u8 {
        crate::quant::eight(u)
    }
}

impl LinkSample for u16 {
    fn to_link(self) -> u16 {
        self
    }

    fn from_link(u: u16) -> u16 {
        u
    }
}

/// A device link profile applied to the finished process plates: an ICC profile of class
/// `link`, CMYK → CMYK (ICC.1:2022, 8.6). A printer's option, no part of ISO 32000-2. The
/// transform is built without precalculation, so the tables of the link itself are applied.
///
pub struct DeviceLink {
    transform: ifpdf_icc::Transform,
    damage: Option<ifpdf_icc::Damage>,
}

impl std::fmt::Debug for DeviceLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceLink").finish_non_exhaustive()
    }
}

impl DeviceLink {
    /// Pixels sent to the library in one call of [`DeviceLink::apply`].
    const CHUNK: usize = 4096;

    /// Reads the link from the bytes of its profile within `limits` (`profile_bytes`,
    /// `icc_memory`).
    pub fn new(bytes: &[u8], limits: &crate::Limits) -> Result<DeviceLink, DeviceLinkError> {
        let limits = ifpdf_icc::Limits {
            max_profile_bytes: limits.profile_bytes,
            max_memory: limits.icc_memory,
        };
        let profile = ifpdf_icc::Profile::from_bytes(bytes, &limits)
            .map_err(|e| DeviceLinkError::Profile(e.message))?;
        if profile.class() != ifpdf_icc::Class::Link {
            return Err(DeviceLinkError::Class);
        }
        let cmyk = ifpdf_icc::ColorSpace::Cmyk;
        if profile.color_space() != cmyk || profile.pcs() != cmyk {
            return Err(DeviceLinkError::Space);
        }
        let options = ifpdf_icc::Options {
            intent: ifpdf_icc::Intent::RelativeColorimetric,
            black_point_compensation: false,
            precalc: ifpdf_icc::Precalc::Off,
        };
        let model = ifpdf_icc::Model::Cmyk;
        let transform = ifpdf_icc::Transform::chain(&[&profile], model, model, &options, &limits)
            .map_err(|e| DeviceLinkError::Transform(e.message))?;
        Ok(DeviceLink {
            transform,
            damage: ifpdf_icc::damage(bytes),
        })
    }

    /// What is missing in the profile of the link, which is read without it (ICC.1:2022, 7.2.2,
    /// 7.3.4, 7.3.5); `None`: it is whole.
    pub fn damage(&self) -> Option<&ifpdf_icc::Damage> {
        self.damage.as_ref()
    }

    /// Sends every pixel of the four process planes (C, M, Y, K, equal lengths) through
    /// the link, in place. A pixel whose four samples are all 0 is left as it is: paper
    /// without ink takes no ink from the link.
    pub fn apply<S: LinkSample>(&self, planes: [&mut [S]; 4]) -> Result<(), DeviceLinkError> {
        let [c, m, y, k] = planes;
        let len = c.len();
        if m.len() != len || y.len() != len || k.len() != len {
            return Err(DeviceLinkError::Transform(
                "process planes of different lengths".to_string(),
            ));
        }
        let zero = S::default();
        let mut input: Vec<u16> = Vec::with_capacity(Self::CHUNK * 4);
        let mut output: Vec<u16> = Vec::new();
        let chunks = c
            .chunks_mut(Self::CHUNK)
            .zip(m.chunks_mut(Self::CHUNK))
            .zip(y.chunks_mut(Self::CHUNK))
            .zip(k.chunks_mut(Self::CHUNK));
        for (((c, m), y), k) in chunks {
            input.clear();
            for (((c, m), y), k) in c.iter().zip(m.iter()).zip(y.iter()).zip(k.iter()) {
                let pixel = [*c, *m, *y, *k];
                if pixel != [zero; 4] {
                    input.extend(pixel.iter().map(|s| s.to_link()));
                }
            }
            if input.is_empty() {
                continue;
            }
            output.clear();
            output.resize(input.len(), 0);
            self.transform
                .apply(&input, &mut output)
                .map_err(|e| DeviceLinkError::Transform(e.message))?;
            let mut linked = output.as_chunks::<4>().0.iter();
            let pixels = c
                .iter_mut()
                .zip(m.iter_mut())
                .zip(y.iter_mut())
                .zip(k.iter_mut());
            for (((c, m), y), k) in pixels {
                if [*c, *m, *y, *k] == [zero; 4] {
                    continue;
                }
                if let Some(&[c1, m1, y1, k1]) = linked.next() {
                    *c = S::from_link(c1);
                    *m = S::from_link(m1);
                    *y = S::from_link(y1);
                    *k = S::from_link(k1);
                }
            }
        }
        Ok(())
    }
}
