//! The sRGB preview from the composite: CMYK₈ × 257 → the lcms 16-bit link `output` → `rgb` of the
//! set (`ifpdf_icc::Options::default()`: Relative, `HIGHRESPRECALC | BLACKPOINTCOMPENSATION`) → ⌊(v + 128)
//! / 257⌋. Measurement Z4: this is byte for byte the lcms 8-bit link with the same flags. The grey
//! proof is the same link into `gray` of the set ([`gray_from_composite`]). One Lab D50 colour goes
//! to and from `rgb` of the set through lcms links with the same options ([`SrgbLink::from_lab`],
//! [`SrgbLink::to_lab`]).
//!

use std::fmt;
use std::sync::{Arc, OnceLock};

use ifpdf_icc::{Intent, Limits, Model, Options, Precalc, Profile, Transform};
use ifpdf_model::Document;
use ifpdf_render::{Error, Profiles};

/// Pixels per `Transform::apply` call, if the row width is not given.
pub(crate) const CHUNK: usize = 4096;

/// The options of every link of this module: relative colorimetric, black point compensation,
/// `Precalc::High` — `ifpdf_icc::Options::default()`.
const OPTIONS: Options = Options {
    intent: Intent::RelativeColorimetric,
    black_point_compensation: true,
    precalc: Precalc::High,
};

/// 16 bits to 8 bits, rounded to nearest: ⌊(v + 128) / 257⌋. It matches the lcms `FROM_16_TO_8`
/// packing, ⌊(v·65281 + 2²³) / 2²⁴⌋
/// (`crates/ifpdf-icc/vendor/lcms2-2.19.1/src/lcms2_internal.h:126`), on all 65 536 values (test
/// `rounding_is_lcms_8bit`).
pub fn narrow(v: u16) -> u8 {
    ((u32::from(v) + 128) / 257) as u8
}

/// The key of the preview's output link in a [`ifpdf_render::KeptDocument`]: the set,
/// compared by pointer, and the target model.
#[derive(PartialEq)]
struct Key {
    profiles: Profiles,
    model: Model,
}

/// The link `output` → `rgb` of the set (or `gray` — the grey proof).
pub(crate) struct Link {
    transform: Transform,
    /// Channels per output pixel: 3 or 1.
    channels: usize,
}

impl Link {
    pub(crate) fn new(profiles: &Profiles) -> Result<Link, Error> {
        Link::to(profiles, Model::Rgb)
    }

    /// The link of [`Link::new`] through the store of `options.kept` when `doc` is its
    /// document: kept by the set and the target model, charged by the transform's memory.
    /// Without a store, or for another document, it is built as [`Link::new`].
    pub(crate) fn kept(
        doc: &Document,
        options: &ifpdf_render::Options,
    ) -> Result<Arc<Link>, Error> {
        let model = Model::Rgb;
        match options
            .kept
            .as_ref()
            .filter(|kept| std::ptr::eq(doc, &**kept.document()))
        {
            Some(kept) => kept.entry(
                Key {
                    profiles: options.profiles.clone(),
                    model,
                },
                || {
                    let link = Link::to(&options.profiles, model)?;
                    let bytes = link.transform.memory() as u64;
                    Ok((link, bytes))
                },
            ),
            None => Link::to(&options.profiles, model).map(Arc::new),
        }
    }

    /// The link from the composite to the gray of the recipe ([`gray_from_composite`]).
    pub(crate) fn gray(profiles: &Profiles) -> Result<Link, Error> {
        Link::to(profiles, Model::Gray)
    }

    /// The link `output` → the set profile of model `model`: `Model::Gray` — `gray`, otherwise
    /// `rgb`.
    fn to(profiles: &Profiles, model: Model) -> Result<Link, Error> {
        let bytes = profiles.bytes();
        let limits = Limits::default();
        let output = Profile::from_bytes(bytes.output, &limits).map_err(profile)?;
        let (target, channels) = match model {
            Model::Gray => (bytes.gray, 1),
            _ => (bytes.rgb, 3),
        };
        let target = Profile::from_bytes(target, &limits).map_err(profile)?;
        debug_assert_eq!(OPTIONS, Options::default());
        Transform::new(&output, Model::Cmyk, &target, model, &OPTIONS, &limits)
            .map(|transform| Link {
                transform,
                channels,
            })
            .map_err(profile)
    }

    /// Pixels `cmyk` (4 bytes) → `out` (3 bytes or 1) in pieces of `step` pixels.
    pub(crate) fn apply(&self, cmyk: &[u8], out: &mut [u8], step: usize) -> Result<(), Error> {
        let step = step.max(1);
        let mut input = Vec::with_capacity(4 * step);
        let mut output = vec![0u16; self.channels * step];
        for (src, dst) in cmyk
            .chunks(4 * step)
            .zip(out.chunks_mut(self.channels * step))
        {
            input.clear();
            input.extend(src.iter().map(|&v| u16::from(v) * 257));
            let wide = output.get_mut(..dst.len()).unwrap_or_default();
            self.transform.apply(&input, wide).map_err(profile)?;
            for (d, &v) in dst.iter_mut().zip(wide.iter()) {
                *d = narrow(v);
            }
        }
        Ok(())
    }
}

/// The set profile error: the lcms limit — `icc_memory`, anything else — the engine profile
/// (`pdf.unsupported`, as with the render).
pub(crate) fn profile(error: ifpdf_icc::Error) -> Error {
    profile_of("engine", error)
}

/// [`profile`] of another profile, which `whose` names in the message.
pub(crate) fn profile_of(whose: &str, error: ifpdf_icc::Error) -> Error {
    if error.kind == ifpdf_icc::ErrorKind::Limit {
        let limit = Limits::default().max_memory as u64;
        return Error::Limit {
            what: "icc_memory",
            need: limit + 1,
            limit,
        };
    }
    Error::Pdf(ifpdf_model::Error::new(
        ifpdf_model::ErrorKind::Unsupported,
        format!("{whose} profile: {error}"),
    ))
}

/// The link of [`srgb_from_composite`], built once for many composites: the lcms 16-bit link
/// `output` → `rgb` of the set with the same options. [`SrgbLink::convert`] gives the bytes of
/// [`srgb_from_composite`] with the same profiles. The link is `Send + Sync`: threads share one by
/// `Arc`. It keeps its set, and with it the set's cached render links, for as long as it lives: the
/// Lab links of [`SrgbLink::from_lab`] and [`SrgbLink::to_lab`] are built from that set at the
/// first call of each direction.
///
/// # Examples
///
/// ```
/// use ifpdf_preview::SrgbLink;
/// use ifpdf_render::Profiles;
///
/// fn shared<T: Send + Sync>(_: &T) {}
/// fn debug<T: std::fmt::Debug>(_: &T) {}
///
/// let link = SrgbLink::new(&Profiles::default())?;
/// shared(&link);
/// debug(&link);
/// // Two composites through one link: bare paper, then full black ink.
/// let paper = link.convert(&[0, 0, 0, 0])?;
/// let black = link.convert(&[0, 0, 0, 255])?;
/// assert_eq!((paper.len(), black.len()), (3, 3));
/// assert!(paper[0] > black[0]);
/// // sRGB red to Lab D50 and back.
/// assert_eq!(link.from_lab(link.to_lab([255, 0, 0])?)?, [255, 0, 0]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct SrgbLink {
    link: Link,
    /// The set of `link`: the Lab links are built from it.
    profiles: Profiles,
    /// Lab D50 → `rgb` of the set, built at the first [`SrgbLink::from_lab`].
    lab_to_rgb: OnceLock<Transform>,
    /// `rgb` of the set → Lab D50, built at the first [`SrgbLink::to_lab`].
    rgb_to_lab: OnceLock<Transform>,
}

impl SrgbLink {
    /// The link `output` → `rgb` of `profiles` with the options of [`srgb_from_composite`].
    pub fn new(profiles: &Profiles) -> Result<SrgbLink, Error> {
        Link::new(profiles).map(|link| SrgbLink {
            link,
            profiles: profiles.clone(),
            lab_to_rgb: OnceLock::new(),
            rgb_to_lab: OnceLock::new(),
        })
    }

    /// An 8-bit CMYK composite (4 bytes per pixel) to 8-bit sRGB (3 bytes) by R5 item 3. A length
    /// that is not a multiple of 4 loses its tail.
    pub fn convert(&self, cmyk: &[u8]) -> Result<Vec<u8>, Error> {
        let pixels = cmyk.len() / 4;
        let mut rgb = vec![0u8; 3 * pixels];
        self.link
            .apply(cmyk.get(..4 * pixels).unwrap_or_default(), &mut rgb, CHUNK)?;
        Ok(rgb)
    }

    /// One Lab D50 colour, in the ICC profile connection space, to 8-bit `rgb` of the set: L in
    /// [0, 100], a and b in [−128, 127] as the 16-bit PCSLAB words (ICC.1:2022 §6.3.4.2), through
    /// the lcms 16-bit link Lab D50 → `rgb` with the options of [`srgb_from_composite`], then
    /// [`narrow`].
    ///
    /// - A component outside its range, ±∞ included, is clipped to the nearer end (§6.3.4.1); NaN
    ///   reads as the lower end of its range. Neither is an error.
    /// - A colour outside the gamut of `rgb` is mapped by that profile, relative colorimetric
    ///   (§6.1). With a matrix profile such as the default sRGB, each channel is clipped to 0 or
    ///   255 on its own, so the hue may shift.
    /// - With the default set, `from_lab(to_lab(c))` is within 1 per channel of `c` for every 8-bit
    ///   colour, and exactly `c` for every grey. With another set the round trip depends on its
    ///   profile; a colour clipped by [`SrgbLink::to_lab`] does not come back.
    ///
    /// # Errors
    ///
    /// The profile errors of [`SrgbLink::new`], from building the link Lab D50 → `rgb` at the first
    /// call. A failed build is not kept: the next call builds again.
    pub fn from_lab(&self, lab: [f32; 3]) -> Result<[u8; 3], Error> {
        let link = built(&self.lab_to_rgb, || lab_link(&self.profiles, false))?;
        let mut rgb = [0u16; 3];
        link.apply(&lab_words(lab), &mut rgb).map_err(profile)?;
        Ok(rgb.map(narrow))
    }

    /// One 8-bit `rgb` colour of the set to Lab D50, in the ICC profile connection space: each byte
    /// × 257, through the lcms 16-bit link `rgb` → Lab D50 with the options of
    /// [`srgb_from_composite`], then the 16-bit PCSLAB words read back (ICC.1:2022 §6.3.4.2): L =
    /// u·100/65535, a and b = u·255/65535 − 128.
    ///
    /// - The result lies in the ranges of [`SrgbLink::from_lab`]: an a or b beyond them, as with a
    ///   wide-gamut `rgb`, is clipped to −128 or 127 by the words (§6.4).
    /// - With the default set, white is (100, 0, 0) and black (0, 0, 0), and
    ///   [`SrgbLink::from_lab`] of the result is within 1 per channel of the colour, exactly it
    ///   for every grey.
    ///
    /// # Errors
    ///
    /// The profile errors of [`SrgbLink::new`], from building the link `rgb` → Lab D50 at the first
    /// call. A failed build is not kept: the next call builds again.
    pub fn to_lab(&self, rgb: [u8; 3]) -> Result<[f32; 3], Error> {
        let link = built(&self.rgb_to_lab, || lab_link(&self.profiles, true))?;
        let mut words = [0u16; 3];
        link.apply(&rgb.map(|v| u16::from(v) * 257), &mut words)
            .map_err(profile)?;
        Ok(lab_of_words(words))
    }
}

/// No transform, profile or link state is shown: `SrgbLink { .. }`.
impl fmt::Debug for SrgbLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SrgbLink").finish_non_exhaustive()
    }
}

/// The link kept in `cell`, built by `build` if there is none yet. A failed build is returned and
/// not kept; of two threads that race on the first build, one result is kept.
fn built(
    cell: &OnceLock<Transform>,
    build: impl FnOnce() -> Result<Transform, Error>,
) -> Result<&Transform, Error> {
    if let Some(link) = cell.get() {
        return Ok(link);
    }
    let link = build()?;
    Ok(cell.get_or_init(|| link))
}

/// The lcms link between the built-in Lab D50 and `rgb` of the set: `rgb` → Lab when `to_lab`,
/// otherwise Lab → `rgb`; `rgb` parsed, the options and the errors as in [`Link::to`].
///
fn lab_link(profiles: &Profiles, to_lab: bool) -> Result<Transform, Error> {
    let limits = Limits::default();
    let rgb = Profile::from_bytes(profiles.bytes().rgb, &limits).map_err(profile)?;
    let lab = Profile::lab_d50();
    let (from, to) = if to_lab {
        ((&rgb, Model::Rgb), (&lab, Model::Lab))
    } else {
        ((&lab, Model::Lab), (&rgb, Model::Rgb))
    };
    Transform::new(from.0, from.1, to.0, to.1, &OPTIONS, &limits).map_err(profile)
}

/// A Lab D50 colour to the 16-bit PCSLAB words (ICC.1:2022 §6.3.4.2, Tables 12 and 13): L clipped
/// to [0, 100], a and b to [−128, 127] (§6.3.4.1), then ⌊L·65535/100⌋ and ⌊f32(a + 128)/255·65535⌋,
/// b as a; NaN gives the word 0. The twin of the engine's page encoding, `lab_input` of
/// `ifpdf-color`, with the encoding range.
fn lab_words(lab: [f32; 3]) -> [u16; 3] {
    let [l, a, b] = lab;
    let l = f64::from(l.clamp(0.0, 100.0));
    let a = f64::from(a.clamp(-128.0, 127.0) + 128.0);
    let b = f64::from(b.clamp(-128.0, 127.0) + 128.0);
    let word = |u: f64| u.clamp(0.0, 65535.0) as u16;
    [
        word((l * 65535.0 / 100.0).floor()),
        word((a / 255.0 * 65535.0).floor()),
        word((b / 255.0 * 65535.0).floor()),
    ]
}

/// The 16-bit PCSLAB words read back (ICC.1:2022 §6.3.4.2, Tables 12 and 13): L = u·100/65535, a
/// and b = u·255/65535 − 128, in f64, then f32. Exact at 0, 32896 (a = 0) and 65535.
///
fn lab_of_words(words: [u16; 3]) -> [f32; 3] {
    let [l, a, b] = words.map(f64::from);
    [
        (l * 100.0 / 65535.0) as f32,
        (a * 255.0 / 65535.0 - 128.0) as f32,
        (b * 255.0 / 65535.0 - 128.0) as f32,
    ]
}

/// An 8-bit CMYK composite (4 bytes per pixel) to 8-bit sRGB (3 bytes) by R5 item 3. A length that
/// is not a multiple of 4 loses its tail.
pub fn srgb_from_composite(cmyk: &[u8], p: &Profiles) -> Result<Vec<u8>, Error> {
    SrgbLink::new(p)?.convert(cmyk)
}

/// A gray colour proof: an 8-bit CMYK composite (4 bytes per pixel) × 257, through the 16-bit lcms
/// link `output` → `gray` of the set (the same options as [`srgb_from_composite`]), then
/// [`narrow`]: one brightness byte per pixel, 255 is white. A length that is not a multiple of 4
/// loses its tail.
///
/// # Examples
///
/// ```
/// use ifpdf_render::Profiles;
///
/// // Two pixels: bare paper, then full black ink.
/// let cmyk = [0, 0, 0, 0, 0, 0, 0, 255];
/// let gray = ifpdf_preview::gray_from_composite(&cmyk, &Profiles::default())?;
/// assert_eq!(gray.len(), 2);
/// assert!(gray[0] > gray[1]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn gray_from_composite(cmyk: &[u8], p: &Profiles) -> Result<Vec<u8>, Error> {
    let pixels = cmyk.len() / 4;
    let mut gray = vec![0u8; pixels];
    Link::to(p, Model::Gray)?.apply(
        cmyk.get(..4 * pixels).unwrap_or_default(),
        &mut gray,
        CHUNK,
    )?;
    Ok(gray)
}
