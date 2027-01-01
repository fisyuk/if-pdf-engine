//! The 16-bit composite of chosen plates in the wide RGB.
use std::sync::{Mutex, PoisonError};

use ifpdf_icc::{Intent, Limits, Model, Options, Precalc, Profile, Transform};
use ifpdf_model::{Document, Name, Page, Warning};
use ifpdf_render::{Error, Plates, Profiles, Samples, SpotNodes, spot_nodes, wide};

use crate::PreviewOptions;
use crate::composite::no_equivalent;
use crate::plates::base_options;
use crate::srgb::profile;

mod inks;
use inks::{Inks, Split};

/// Paper in the wide RGB.
const PAPER: [u16; 3] = [u16::MAX; 3];

/// The rows a thread of [`ScreenLink::compose`] takes at a time.
const ROWS: usize = 16;

/// The pixels a plane is looked at together for paper.
const RUN: usize = 16;

/// The most channels a profile of the composite has.
const CHANNELS: usize = 7;

/// The encoded value, 0 to 1, above which the solid of an ink is too pale to have a curve
/// ([`SpotColour::with_solid`]): the samples of its ramp would make steps of the new one.
const PALE: f64 = 0.75;

/// The wide RGB of the 16-bit composite as an ICC profile: the primaries of Rec.2020, the white
/// D50 relative to paper, the curve of sRGB. A product converts the composite for a display by one
/// link of `ifpdf-icc` from this profile to that of the display.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_icc::{Limits, Model, Options, Profile, Transform};
///
/// let limits = Limits::default();
/// let display = std::fs::read("display.icc")?;
/// let display = Profile::from_bytes(&display, &limits)?;
/// let wide = Profile::from_bytes(ifpdf_preview::wide_profile(), &limits)?;
/// // Relative colorimetric with black point compensation; one link serves every thread.
/// let link = Transform::new(
///     &wide,
///     Model::Rgb,
///     &display,
///     Model::Rgb,
///     &Options::default(),
///     &limits,
/// )?;
/// // Three words a pixel: paper, then a colour picked in sRGB.
/// let mut rows = vec![65535; 3];
/// rows.extend(ifpdf_preview::wide_from_srgb([1.0, 0.5, 0.0]));
/// let mut shown = vec![0u16; rows.len()];
/// link.apply(&rows, &mut shown)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn wide_profile() -> &'static [u8] {
    wide::profile()
}

/// An sRGB colour, encoded, 0 to 1 a channel, as words of the wide RGB ([`wide_profile`]): for the
/// colours a person picks. A value outside 0 to 1 is cut to it; NaN reads as 0.
pub fn wide_from_srgb(rgb: [f32; 3]) -> [u16; 3] {
    wide::from_srgb(rgb)
}

/// The link `output` of the set → the wide RGB, relative colorimetric with black point
/// compensation.
fn output_link(profiles: &Profiles, precalc: Precalc) -> Result<Transform, Error> {
    let limits = Limits::default();
    let output = Profile::from_bytes(profiles.bytes().output, &limits).map_err(profile)?;
    let wide = Profile::from_bytes(wide_profile(), &limits).map_err(profile)?;
    let options = Options {
        intent: Intent::RelativeColorimetric,
        black_point_compensation: true,
        precalc,
    };
    Transform::new(&output, Model::Cmyk, &wide, Model::Rgb, &options, &limits).map_err(profile)
}

/// The colour of one ink on paper in the wide RGB ([`wide_profile`]) at the 256 tones i/255. A
/// tone between two of them, of a 16-bit plate, lies on the straight line between their colours.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpotColour {
    tints: Box<[[u16; 3]; 256]>,
}

impl SpotColour {
    /// The colours as given: a table a caller kept ([`SpotColour::tints`]), or one of its own. The
    /// first should be paper, `[65535; 3]`, or the ink changes the picture where it is absent.
    pub fn from_tints(tints: [[u16; 3]; 256]) -> SpotColour {
        SpotColour {
            tints: Box::new(tints),
        }
    }

    /// The colours at the tones i/255; the last is the solid, the swatch of the ink.
    pub fn tints(&self) -> &[[u16; 3]; 256] {
        &self.tints
    }

    /// The colour `solid`, one a person picked, on the tint curve of this ink. Where this ink is too
    /// pale to have a curve, that of `pale` serves, an ink the caller names, normally process Black
    /// ([`ScreenLink::recipe`]); where both are too pale, a straight line. The curve is that of the
    /// channel the solid lowers most, on encoded values.
    pub fn with_solid(&self, solid: [u16; 3], pale: &SpotColour) -> SpotColour {
        let shares = self.shares().or_else(|| pale.shares());
        let mut tints = Box::new([PAPER; 256]);
        for (node, tint) in tints.iter_mut().enumerate() {
            let share = (shares.as_ref())
                .and_then(|shares| shares.get(node).copied())
                .unwrap_or(node as f64 / 255.0);
            for (v, solid) in tint.iter_mut().zip(solid) {
                let missing = f64::from(u16::MAX - solid);
                *v = (65535.0 - share * missing + 0.5) as u16;
            }
        }
        SpotColour { tints }
    }

    /// The share of the solid at each tone, 0 to 1, by the channel the solid lowers most; `None`
    /// for an ink too pale to have one.
    fn shares(&self) -> Option<Vec<f64>> {
        let [.., solid] = *self.tints;
        let (channel, full) = (solid.iter().copied().enumerate()).min_by_key(|&(_, v)| v)?;
        let missing = |v: u16| f64::from(u16::MAX - v);
        if f64::from(full) > PALE * 65535.0 {
            return None;
        }
        let ramp = (self.tints.iter()).filter_map(|tint| tint.get(channel));
        Some(
            ramp.map(|&v| (missing(v) / missing(full)).min(1.0))
                .collect(),
        )
    }

    /// The factors of the table: its words over 65535, and 1 for the fourth word of a pixel.
    fn factors(&self) -> Vec<[f32; 4]> {
        let factor = |v: u16| f32::from(v) / 65535.0;
        let tints = self.tints.iter();
        tints
            .map(|&[r, g, b]| [factor(r), factor(g), factor(b), 1.0])
            .collect()
    }

    /// The colours of an ink the file defines. A definition whose tone 0 is not paper is joined to
    /// paper by a straight line in linear light: no ink is no change, and the solid stays.
    fn defined(mut tints: Box<[[u16; 3]; 256]>) -> SpotColour {
        let [none, ..] = *tints;
        if none != PAPER {
            let missing = none.map(|v| 1.0 - wide::light(v));
            for (node, tint) in tints.iter_mut().enumerate() {
                let rest = 1.0 - node as f64 / 255.0;
                for (v, missing) in tint.iter_mut().zip(missing) {
                    *v = wide::word(wide::light(*v) + rest * missing);
                }
            }
        }
        SpotColour { tints }
    }
}

/// The spot colours of a page ([`spot_colours`]).
#[derive(Clone, Debug)]
pub struct SpotColours {
    /// The spot planes a render of the page has, by name and in its order, each with its colour;
    /// `None` where the file gives none.
    pub colours: Vec<(Name, Option<SpotColour>)>,
    /// [`crate::NO_EQUIVALENT`] for each `None`.
    pub warnings: Vec<Warning>,
}

/// The colours of the spot inks of a page as the file defines them, without a render.
///
/// What comes back are the spot planes of a render of the page with `o`, by name, for the output
/// profile of `o.render.profiles`. Ask again when that profile changes:
/// [`ifpdf_render::OutputDependence`] does not tell that a colour depends on it.
///
/// **The colours depend on the visibility of layers, and so do the names**: ask again when
/// `o.render.layers` changes. A form or an annotation of a hidden layer is not run, so an ink it
/// sets first takes its definition from a later place, or is not on the page at all.
///
/// The call reads the content of the whole page and paints nothing; `o.render.window` and k are not
/// read, so the tiles of a page share one set.
///
/// With a [`ifpdf_render::KeptDocument`] in `o.render.kept`, the record a render of the page left
/// there serves the call, and the call's own reading serves the next render, at any `ppi` and k:
/// that of [`crate::preview_plates_max_k`], with the other options equal. Where that does not hold:
///
/// | case | what happens |
/// |---|---|
/// | no store, or the store of another [`Document`] value | the content is read for the colours alone, and that reading serves nothing |
/// | a document that may read external files; the gs reading that stops at an error; a page whose content asked for the target medium (a valid `/FixedPrint`) | the same, with a store too |
/// | the output profile or the choice of layers changed | one more reading, which then serves the renders under the new choice |
/// | the render is [`crate::preview_max_k`], or differs in another option its picture depends on | each reads the content for itself |
/// | `o.render.resolution` is set | the record serves the calls of that raster resolution only, so not a k above 1; with `ppi` it serves all |
/// | the store is full and dropped the record | one more reading |
///
/// **Without a store the content is read once for the colours, and that reading serves nothing**:
/// the next render reads it again. On the heavy page measured the call then adds 0.27 of the time of
/// the cheapest window. The remedy is one store in `o.render.kept` of both calls: a call after the
/// window adds 0.001 of it, and the colours before the window cost as much in all as after it, so
/// either order serves.
///
/// `o.render.cancel` stops the call. The errors are those a render gives before it paints.
pub fn spot_colours(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
) -> Result<SpotColours, Error> {
    colours_through(None, doc, page, o)
}

/// [`spot_colours`], the CMYK definitions through `inks` when it is given.
fn colours_through(
    inks: Option<&Inks>,
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
) -> Result<SpotColours, Error> {
    // The options of the renders of `preview_plates_max_k`: under others the store shares nothing.
    let mut base = base_options(o);
    base.stream_bands = true;
    base.window = None;
    base.rough_window = false;
    Error::cancel_wins(&o.render.cancel, colours_of(inks, doc, page, &base))
}

fn colours_of(
    press: Option<&Inks>,
    doc: &Document,
    page: &Page<'_>,
    options: &ifpdf_render::Options,
) -> Result<SpotColours, Error> {
    let nodes = spot_nodes(doc, page, options)?;
    let mut link = None;
    let mut colours = Vec::with_capacity(nodes.len());
    let mut warnings = Vec::new();
    for (name, nodes) in nodes {
        let colour = match nodes {
            Some(SpotNodes::Wide(tints)) => Some(SpotColour::defined(tints)),
            Some(SpotNodes::Inks(inks)) => {
                let mut tints = Box::new([PAPER; 256]);
                if let Some(press) = press {
                    press.solids(&inks[..], tints.as_flattened_mut())?;
                } else {
                    // Not precalculated: a few hundred colours do not pay for a table.
                    let link = match &link {
                        Some(link) => link,
                        None => link.insert(output_link(&options.profiles, Precalc::Off)?),
                    };
                    link.apply(inks.as_flattened(), tints.as_flattened_mut())
                        .map_err(profile)?;
                }
                Some(SpotColour::defined(tints))
            }
            None => {
                warnings.push(no_equivalent(&name));
                None
            }
        };
        colours.push((name, colour));
    }
    Ok(SpotColours { colours, warnings })
}

/// How a plane joins the composite ([`ScreenLink::compose`]).
#[derive(Clone, Copy, Debug)]
pub enum Show<'a> {
    /// Not at all.
    Hidden,
    /// Through the profile of the link with the other process planes. For the planes named `Cyan`,
    /// `Magenta`, `Yellow` and `Black` only.
    Process,
    /// Through the profile of the link, as its channel of this number, from 0. In a link of
    /// [`ScreenLink::new`] Cyan is 0, Magenta 1, Yellow 2 and Black 3.
    Channel(usize),
    /// As a factor: an ink of this colour over what is there. A process plane shown so counts as 0
    /// in the profile of the link.
    Colour(&'a SpotColour),
}

/// The 16-bit composite of chosen plates in the wide RGB ([`wide_profile`]), for a viewer that hides
/// and recolours inks: the link of the output profile of a set, which every thread may share.
///
/// The process planes go together through the output profile; each spot ink then multiplies what is
/// there by its own colour. A page without spot inks is thus its ICC conversion, and a spot ink
/// alone is what the file defines, also outside the gamut of the output profile.
///
/// Against the sum of CMYK recipes of [`crate::compose`], the picture is nearer to print on average,
/// not on solids and not over black. A known limit: a product of three numbers cannot hold what two
/// spectra do, and orange with cyan comes out green where print is brown.
///
/// A print profile with all the inks of the press knows their overprint: a link of
/// [`ScreenLink::with_profile`] takes the spot planes shown as [`Show::Channel`] through it together
/// with the process ones. The plates stay those of the file. The rest is the same.
///
/// # Examples
///
/// ```no_run
/// use std::sync::Arc;
///
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PreviewOptions, ScreenLink, Show, preview_plates_max_k, spot_colours};
/// use ifpdf_render::KeptDocument;
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Arc::new(Document::open(Bytes::from(bytes), &Limits::default())?);
/// let page = doc.page(1).ok_or("no page 1")??;
/// // One store for the plates and the colours: the content is read for the inks once.
/// let mut o = PreviewOptions::default();
/// o.render.kept = Some(KeptDocument::new(doc.clone(), 1 << 30));
/// let plates = preview_plates_max_k(&doc, &page, &o, 4)?.plates;
/// let spots = spot_colours(&doc, &page, &o)?;
/// let link = ScreenLink::new(&o.render.profiles, 8)?;
///
/// // On every change of an ink only this part runs again: here Cyan is hidden.
/// let mut show = Vec::new();
/// for plane in &plates.planes {
///     let spot = spots.colours.iter().find(|(name, _)| *name == plane.name);
///     show.push(match (plane.name.as_bytes(), spot) {
///         (b"Cyan", _) => Show::Hidden,
///         (_, None) => Show::Process,
///         (_, Some((_, Some(colour)))) => Show::Colour(colour),
///         // An ink the file gives no colour: hidden, or a colour of the caller's own.
///         (_, Some((_, None))) => Show::Hidden,
///     });
/// }
/// // Four words a pixel, the fourth 65535.
/// let mut out = vec![0u16; 4 * plates.width as usize * plates.height as usize];
/// link.compose(&plates, &show, &mut out)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct ScreenLink {
    /// From Cyan, Magenta, Yellow and Black.
    link: Transform,
    /// The other links of a profile of five to seven inks.
    inks: Option<Inks>,
    threads: usize,
}

/// No transform is shown: `ScreenLink { threads, .. }`.
impl std::fmt::Debug for ScreenLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenLink")
            .field("threads", &self.threads)
            .finish_non_exhaustive()
    }
}

impl ScreenLink {
    /// The link for the output profile of `profiles`; [`ScreenLink::compose`] runs on up to
    /// `threads` threads, at least one.
    pub fn new(profiles: &Profiles, threads: usize) -> Result<ScreenLink, Error> {
        Ok(ScreenLink {
            link: output_link(profiles, Precalc::High)?,
            inks: None,
            threads: threads.max(1),
        })
    }

    /// The link of a print profile of five to seven inks. `process`: the channels of Cyan,
    /// Magenta, Yellow and Black in it, in this order; [`ifpdf_icc::Profile::colorants`] has the
    /// names of the channels where the profile gives them. A channel no plane is shown as is 0.
    ///
    /// The link is built on the calling thread, in 0.1 to 0.2 s, and serves every choice of the
    /// further inks. A pixel without a further ink goes through a table, as in a link of
    /// [`ScreenLink::new`]; one with such an ink goes through the profile itself, and at the soft
    /// edge of an ink over a dark ground a step of a few levels of 255 can show.
    ///
    /// Black point compensation is that of a CMYK profile. The profile gives its black by the table
    /// from Lab to the inks (`B2A0`), and that one colour is all this table serves for. A profile
    /// without it is shown without compensation: its darks stay as light as print is.
    ///
    /// # Errors
    ///
    /// - `pdf.unsupported`, "screen profile: …": a profile that does not read or link; of another
    ///   class than output, or another number of channels (a CMYK one is for [`ScreenLink::new`]);
    ///   cut off; with a tag table that points outside it or has an empty entry; with an empty or
    ///   inverted table;
    /// - [`Error::Options`], "the screen profile: …": a number in `process` that is no channel, or
    ///   is there twice;
    /// - [`Error::Limit`]: the memory of lcms2.
    pub fn with_profile(
        profile: &[u8],
        process: [usize; 4],
        threads: usize,
    ) -> Result<ScreenLink, Error> {
        let (inks, link) = Inks::new(profile, process)?;
        Ok(ScreenLink {
            link,
            inks: Some(inks),
            threads: threads.max(1),
        })
    }

    /// [`spot_colours`] with the CMYK definitions through the profile of this link. A definition of
    /// another kind, such as Lab, is the file's own colour and stays the same. For a link of
    /// [`ScreenLink::new`] it is [`spot_colours`] itself, with the output profile of `o`.
    ///
    /// A plane shown as [`Show::Channel`] needs no colour; the answer has it all the same.
    pub fn spot_colours(
        &self,
        doc: &Document,
        page: &Page<'_>,
        o: &PreviewOptions,
    ) -> Result<SpotColours, Error> {
        colours_through(self.inks.as_ref(), doc, page, o)
    }

    /// An ink known by its CMYK recipe, in the units of [`ifpdf_render::Plane::equivalent`]
    /// (0 to 32760), its tints straight to it.
    pub fn recipe(&self, cmyk: [u16; 4]) -> Result<SpotColour, Error> {
        // The scale of the frac: 32760 is 65535.
        let solid = cmyk.map(|frac| {
            let frac = u32::from(frac.min(32760));
            f64::from(2 * frac + (frac >> 11))
        });
        let mut inks = Box::new([[0u16; 4]; 256]);
        for (node, ink) in inks.iter_mut().enumerate() {
            *ink = solid.map(|v| (v * node as f64 / 255.0 + 0.5) as u16);
        }
        let mut tints = Box::new([PAPER; 256]);
        self.link
            .apply(inks.as_flattened(), tints.as_flattened_mut())
            .map_err(profile)?;
        Ok(SpotColour::defined(tints))
    }

    /// The composite of `plates`, of 8 or 16 bits: one [`Show`] a plane, in the order of
    /// `plates.planes`, and four words a pixel into `out`, row by row: the wide RGB and 65535.
    ///
    /// The planes shown as colours join in the order given. The shared buffer of the free places
    /// ([`Plates::shared`]) stays out. Each pixel stands alone, so any part of a page may go by
    /// itself.
    ///
    /// # Errors
    ///
    /// [`Error::Options`], with `out` untouched: `show` or `out` of another length than the plates
    /// ask; [`Show::Process`] for a plane other than the four process ones; [`Show::Channel`] of a
    /// number the profile has no channel for; two planes shown in one channel, by either; a shown
    /// plane without one sample a pixel.
    pub fn compose(
        &self,
        plates: &Plates,
        show: &[Show<'_>],
        out: &mut [u16],
    ) -> Result<(), Error> {
        let width = plates.width as usize;
        let pixels = width.checked_mul(plates.height as usize);
        let wrong = |what: String| Err(Error::Options(format!("the screen composite: {what}")));
        if show.len() != plates.planes.len() {
            return wrong(format!(
                "{} planes, {} shows",
                plates.planes.len(),
                show.len()
            ));
        }
        if pixels.and_then(|pixels| pixels.checked_mul(4)) != Some(out.len()) {
            return wrong(format!(
                "{} words for {width} x {} pixels of four",
                out.len(),
                plates.height
            ));
        }
        let (channels, places) = match &self.inks {
            Some(inks) => (inks.channels, inks.process),
            None => (4, [0, 1, 2, 3]),
        };
        let mut taken = [None; CHANNELS];
        let mut spots = Vec::new();
        for (plane, show) in plates.planes.iter().zip(show) {
            let name = || String::from_utf8_lossy(plane.name.as_bytes());
            if matches!(show, Show::Hidden) {
                continue;
            }
            if Some(length(&plane.samples)) != pixels {
                return wrong(format!("plane {}: not one sample a pixel", name()));
            }
            let channel = match show {
                Show::Hidden => continue,
                Show::Process => {
                    let mut own = PROCESS.iter().zip(places);
                    match own.find(|(own, _)| **own == plane.name.as_bytes()) {
                        Some((_, channel)) => channel,
                        None => return wrong(format!("plane {} is not a process one", name())),
                    }
                }
                Show::Channel(channel) => *channel,
                Show::Colour(colour) => {
                    spots.push((&plane.samples, colour.factors()));
                    continue;
                }
            };
            match taken.iter_mut().take(channels).nth(channel) {
                Some(slot @ None) => *slot = Some(&plane.samples),
                Some(_) => {
                    let name = name();
                    return wrong(format!("plane {name}: channel {channel} is taken"));
                }
                None => {
                    return wrong(format!(
                        "plane {}: channel {channel}, the profile has {channels}",
                        name()
                    ));
                }
            }
        }
        let further = (taken.iter().enumerate())
            .filter(|(channel, _)| !places.contains(channel))
            .filter_map(|(channel, samples)| Some((channel, (*samples)?)));
        if out.is_empty() {
            return Ok(());
        }
        let composer = Rows {
            link: &self.link,
            inks: self.inks.as_ref(),
            width,
            process: places.map(|channel| taken.get(channel).copied().flatten()),
            further: further.collect(),
            spots,
        };
        let parts = Mutex::new(out.chunks_mut(4 * width * ROWS).enumerate());
        let work = || -> Result<(), Error> {
            let mut buffers = Buffers::new(width);
            loop {
                let next = parts.lock().unwrap_or_else(PoisonError::into_inner).next();
                let Some((part, rows)) = next else {
                    return Ok(());
                };
                for (row, out) in rows.chunks_mut(4 * width).enumerate() {
                    composer.row(part * ROWS + row, out, &mut buffers)?;
                }
            }
        };
        let threads = self
            .threads
            .min(plates.height.div_ceil(ROWS as u32) as usize);
        // The helpers take the calling thread's priority class. Where the system refuses a
        // thread, those there are finish the rows.
        let class = ifpdf_host::ThreadClass::current();
        let helper = || {
            class.apply();
            work()
        };
        std::thread::scope(|scope| {
            let others: Vec<_> = (1..threads)
                .map_while(|_| std::thread::Builder::new().spawn_scoped(scope, helper).ok())
                .collect();
            let mut result = work();
            for other in others {
                result = result.and(match other.join() {
                    Ok(result) => result,
                    Err(panic) => std::panic::resume_unwind(panic),
                });
            }
            result
        })
    }
}

/// The names of the process planes in the order of the output profile's channels.
const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

fn length(samples: &Samples) -> usize {
    match samples {
        Samples::U8(v) => v.len(),
        Samples::U16(v) => v.len(),
    }
}

/// The composite row by row: what every thread reads.
struct Rows<'a> {
    link: &'a Transform,
    inks: Option<&'a Inks>,
    width: usize,
    /// Cyan, Magenta, Yellow and Black.
    process: [Option<&'a Samples>; 4],
    /// The planes of the other channels of `inks`, with their numbers.
    further: Vec<(usize, &'a Samples)>,
    /// The planes shown as colours, with the factors at the 256 tones, in the order of the planes.
    spots: Vec<(&'a Samples, Vec<[f32; 4]>)>,
}

/// The row buffers of one thread.
struct Buffers {
    inks: Vec<u16>,
    words: Vec<u16>,
    product: Vec<[f32; 4]>,
    split: Split,
}

impl Buffers {
    fn new(width: usize) -> Buffers {
        Buffers {
            inks: vec![0; 4 * width],
            words: vec![0; 3 * width],
            product: vec![[0.0; 4]; width],
            split: Split::default(),
        }
    }
}

impl Rows<'_> {
    /// Row `y` into `out`, four words a pixel.
    fn row(&self, y: usize, out: &mut [u16], buffers: &mut Buffers) -> Result<(), Error> {
        let span = y * self.width..(y + 1) * self.width;
        let Buffers {
            inks,
            words,
            product,
            split,
        } = buffers;
        for (channel, samples) in self.process.iter().enumerate() {
            let slots = inks.iter_mut().skip(channel).step_by(4);
            match samples {
                None => slots.for_each(|slot| *slot = 0),
                Some(Samples::U8(v)) => {
                    let row = v.get(span.clone()).unwrap_or_default();
                    slots
                        .zip(row)
                        .for_each(|(slot, &v)| *slot = u16::from(v) * 257);
                }
                Some(Samples::U16(v)) => {
                    let row = v.get(span.clone()).unwrap_or_default();
                    slots.zip(row).for_each(|(slot, &v)| *slot = v);
                }
            }
        }
        let inked = |&(_, samples): &(usize, &Samples)| match samples {
            Samples::U8(v) => v
                .get(span.clone())
                .is_some_and(|v| v.iter().any(|&v| v != 0)),
            Samples::U16(v) => v
                .get(span.clone())
                .is_some_and(|v| v.iter().any(|&v| v != 0)),
        };
        match self.inks {
            Some(all) if self.further.iter().any(inked) => {
                all.row(self.link, inks, &self.further, span.clone(), split, words)?;
            }
            _ => self.link.apply(inks, words).map_err(profile)?,
        }
        // The product goes in f32, which holds every word, and is rounded once, at the end.
        let (words, _) = words.as_chunks::<3>();
        let (out, _) = out.as_chunks_mut::<4>();
        let mut touched = false;
        for (samples, factors) in &self.spots {
            let mut start = || {
                if !touched {
                    touched = true;
                    for (x, &[r, g, b]) in product.iter_mut().zip(words) {
                        *x = [f32::from(r), f32::from(g), f32::from(b), 65535.0];
                    }
                }
            };
            // A caller's table may tint paper where the ink is absent; else no ink is no change.
            let clear = factors.first() == Some(&[1.0; 4]);
            match samples {
                Samples::U8(v) => {
                    let row = v.get(span.clone()).unwrap_or_default();
                    if !clear || row.iter().any(|&v| v != 0) {
                        start();
                        multiply(product, row, clear, |v| {
                            factors.get(usize::from(v)).copied().unwrap_or([1.0; 4])
                        });
                    }
                }
                Samples::U16(v) => {
                    let row = v.get(span.clone()).unwrap_or_default();
                    if !clear || row.iter().any(|&v| v != 0) {
                        start();
                        multiply(product, row, clear, |v| between(factors, v));
                    }
                }
            }
        }
        if touched {
            for (out, x) in out.iter_mut().zip(product.iter()) {
                *out = x.map(|v| (v + 0.5) as u16);
            }
        } else {
            for (out, &[r, g, b]) in out.iter_mut().zip(words) {
                *out = [r, g, b, u16::MAX];
            }
        }
        Ok(())
    }
}

/// `product` times the factor of each sample of `row`. `clear`: the factor of 0 is 1.
fn multiply<S: Copy + Default + PartialEq>(
    product: &mut [[f32; 4]],
    row: &[S],
    clear: bool,
    factor: impl Fn(S) -> [f32; 4],
) {
    let none = S::default();
    for (product, row) in product.chunks_mut(RUN).zip(row.chunks(RUN)) {
        if clear && row.iter().all(|&v| v == none) {
            continue;
        }
        for (x, &v) in product.iter_mut().zip(row) {
            for (x, factor) in x.iter_mut().zip(factor(v)) {
                *x *= factor;
            }
        }
    }
}

/// The factors at a 16-bit tone: on the straight line between the two nodes beside it.
fn between(factors: &[[f32; 4]], v: u16) -> [f32; 4] {
    let (node, rest) = (usize::from(v / 257), f32::from(v % 257) / 257.0);
    let at = |node: usize| factors.get(node).copied().unwrap_or([1.0; 4]);
    let (mut low, high) = (at(node), at((node + 1).min(255)));
    for (low, high) in low.iter_mut().zip(high) {
        *low += (high - *low) * rest;
    }
    low
}

#[cfg(test)]
#[path = "../../ifpdf-icc/tests/common/inks.rs"]
mod made;

#[cfg(test)]
mod tests {
    use super::made::{self, Inks as Made};
    use super::*;
    use ifpdf_render::{Bits, Plane};

    /// Plates of 8 bits, one plane a name, of `width` pixels a row.
    fn plates(width: u32, planes: &[(&str, &[u8])]) -> Plates {
        let height = planes.first().map_or(0, |(_, v)| v.len() as u32 / width);
        Plates {
            width,
            height,
            bits: Bits::Eight,
            planes: planes
                .iter()
                .map(|(name, samples)| Plane {
                    name: Name::new(name.as_bytes()),
                    samples: Samples::U8(samples.to_vec()),
                    equivalent: None,
                })
                .collect(),
            capacity: 4,
            free: 0,
            shared: None,
        }
    }

    fn compose(link: &ScreenLink, plates: &Plates, show: &[Show<'_>]) -> Vec<[u16; 4]> {
        let mut out = vec![[0; 4]; (plates.width * plates.height) as usize];
        link.compose(plates, show, out.as_flattened_mut())
            .expect("composes");
        out
    }

    fn screen(threads: usize) -> ScreenLink {
        ScreenLink::new(&Profiles::default(), threads).expect("the link")
    }

    /// The link's own words of one colour of 8-bit inks.
    fn linked(link: &ScreenLink, inks: [u8; 4]) -> [u16; 3] {
        let mut out = [0; 3];
        link.link
            .apply(&inks.map(|v| u16::from(v) * 257), &mut out)
            .expect("converts");
        out
    }

    /// `ground` times the solid of `colour`, rounded once.
    fn over(ground: [u16; 3], tint: [u16; 3]) -> [u16; 3] {
        let mut out = ground;
        for (v, tint) in out.iter_mut().zip(tint) {
            *v = (f64::from(*v) * f64::from(tint) / 65535.0).round() as u16;
        }
        out
    }

    fn near(a: &[u16], b: &[u16], within: u16) -> bool {
        a.len() >= b.len() && a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= within)
    }

    /// Test 1: a pixel without spots has the link's words, on a row where a spot plane has no ink
    /// and beside a pixel that has some. Defects: a product rounded once more, T(0) other than 1.
    #[test]
    fn no_spot_no_change() {
        let link = screen(1);
        let (cyan, black) = ([10, 200, 0, 77], [0, 13, 255, 40]);
        let show = [Show::Process, Show::Process, Show::Hidden];
        let spot = link.recipe([0, 16000, 32760, 0]).expect("a recipe");
        for spots in [[0u8; 4], [0, 255, 0, 0]] {
            let plates = plates(4, &[("Black", &black), ("Cyan", &cyan), ("Spot", &spots)]);
            let mut with = show;
            with[2] = Show::Colour(&spot);
            let out = compose(&link, &plates, &with);
            for (pixel, out) in out.iter().enumerate() {
                let own = linked(&link, [cyan[pixel], 0, 0, black[pixel]]);
                let expected = match spots[pixel] {
                    0 => own,
                    _ => over(own, spot.tints()[255]),
                };
                assert!(
                    near(out, &expected, u16::from(spots[pixel] != 0)),
                    "{pixel}"
                );
                assert_eq!(out[3], 65535, "the fourth word");
            }
        }
    }

    /// Test 3: a colour a person picks on the curve of an ink. Its solid is that colour, its paper
    /// is paper; a yellow gives its own curve, a white ink that of the second, and none where the
    /// second is white too; a ramp darkest in the middle stays within the solid. Defects: a curve
    /// lost, a division by zero, a word below 0 that wraps.
    #[test]
    fn a_picked_solid_keeps_the_curve() {
        // Encoded ramps from the share of ink at tone v: a gain of the middle, and a dip.
        let ramp = |solid: [u16; 3], share: fn(f64) -> f64| {
            let mut tints = [PAPER; 256];
            for (node, tint) in tints.iter_mut().enumerate() {
                let share = share(node as f64 / 255.0);
                *tint = solid.map(|v| (65535.0 - share * f64::from(65535 - v)).round() as u16);
            }
            SpotColour::from_tints(tints)
        };
        let gain = |v: f64| v * (2.0 - v);
        let yellow = ramp([65535, 60000, 9000], gain);
        let white = ramp(PAPER, |v| v);
        let black = ramp([3000; 3], |v| v * v);
        let picked = [1000, 40000, 65535];
        let at = |colour: &SpotColour, node: usize| colour.tints()[node][0];
        let share = |colour: &SpotColour, node: usize| {
            f64::from(65535 - at(colour, node)) / f64::from(65535 - picked[0])
        };
        for (ink, pale, half) in [
            (&yellow, &black, 0.75),
            (&white, &black, 0.25),
            (&white, &white, 0.5),
        ] {
            let colour = ink.with_solid(picked, pale);
            assert_eq!((colour.tints()[0], colour.tints()[255]), (PAPER, picked));
            // Tone 128/255 is 0.502: the shares there lie within 0.01 of those at a half.
            assert!((share(&colour, 128) - half).abs() < 0.01, "{half}");
        }
        // L 100, 60, 75: the middle is darker than the solid, which bounds the new ramp.
        let dip = ramp(
            [46000; 3],
            |v| if v < 0.5 { 3.6 * v } else { 2.6 - 1.6 * v },
        );
        let colour = dip.with_solid(picked, &black);
        for tint in colour.tints() {
            assert!((picked[0]..=65535).contains(&tint[0]), "{tint:?}");
        }
        assert_eq!(colour.tints()[128], picked);
    }

    /// Test 4: a process ink as a colour counts once. Cyan over Black, recoloured, is the link of
    /// Black times the new table; hidden, the link of Black. Defect: an ink counted twice.
    #[test]
    fn a_recoloured_process_ink_counts_once() {
        let link = screen(1);
        let plates = plates(1, &[("Cyan", &[255]), ("Black", &[100])]);
        let red = SpotColour::from_tints([[65535, 9000, 4000]; 256]);
        let black = linked(&link, [0, 0, 0, 100]);
        let out = compose(&link, &plates, &[Show::Colour(&red), Show::Process]);
        assert!(near(&out[0], &over(black, red.tints()[255]), 1), "{out:?}");
        let out = compose(&link, &plates, &[Show::Hidden, Show::Process]);
        assert!(near(&out[0], &black, 0), "{out:?}");
    }

    /// Test 5: the depth of a plane. The same tones in 8 and 16 bits give the same words, and a
    /// 16-bit tone between two nodes lies between them. Defect: the wrong scale of a depth.
    #[test]
    fn a_plane_of_either_depth() {
        let link = screen(1);
        let tones = [0u8, 1, 128, 254, 255];
        let mut plates = plates(5, &[("Magenta", &tones), ("Spot", &tones)]);
        let spot = link.recipe([32760, 0, 9000, 0]).expect("a recipe");
        let show = [Show::Process, Show::Colour(&spot)];
        let eight = compose(&link, &plates, &show);
        for plane in &mut plates.planes {
            plane.samples = Samples::U16(tones.iter().map(|&v| u16::from(v) * 257).collect());
        }
        assert_eq!(compose(&link, &plates, &show), eight);
        // Between tones 128 and 129 of the spot alone.
        plates.planes[1].samples = Samples::U16(vec![0, 0, 128 * 257, 128 * 257 + 128, 129 * 257]);
        let out = compose(&link, &plates, &[Show::Hidden, Show::Colour(&spot)]);
        assert!(out[2][0] > out[3][0] && out[3][0] > out[4][0], "{out:?}");
    }

    /// Test 6: one thread and several give the same bytes on rows that do not divide among them.
    /// Defect: a wrong border between the runs.
    #[test]
    fn threads_do_not_show() {
        let (width, height) = (7u32, 3 * ROWS as u32 + 5);
        let noise = |seed: u32| -> Vec<u8> {
            let mut state = seed;
            (0..width * height)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                })
                .collect()
        };
        let planes = [noise(1), noise(2), noise(3)];
        let [yellow, black, spot] = &planes;
        let plates = plates(
            width,
            &[("Yellow", yellow), ("Black", black), ("Spot", spot)],
        );
        let links = [screen(1), screen(3)];
        let colour = links[0].recipe([0, 30000, 0, 0]).expect("a recipe");
        let show = [Show::Process, Show::Process, Show::Colour(&colour)];
        let [one, three] = links.map(|link| compose(&link, &plates, &show));
        assert_eq!(one, three);
    }

    /// Test 9: the profile and the formula are one space. An sRGB colour gives the same words
    /// through the link sRGB → [`wide_profile`] and through [`wide_from_srgb`], to half a step of 8
    /// bits (the built-in sRGB profile rounds its own colorants and curve).
    #[test]
    fn wide_profile_and_formula_agree() {
        let limits = Limits::default();
        let srgb = Profile::from_bytes(ifpdf_render::Profiles::default().bytes().rgb, &limits)
            .expect("sRGB");
        let wide = Profile::from_bytes(wide_profile(), &limits).expect("the wide RGB");
        let options = Options {
            intent: Intent::RelativeColorimetric,
            black_point_compensation: true,
            precalc: Precalc::Off,
        };
        let link = Transform::new(&srgb, Model::Rgb, &wide, Model::Rgb, &options, &limits)
            .expect("the link");
        for rgb in [
            [255u8, 255, 255],
            [0, 0, 0],
            [128, 128, 128],
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [240, 130, 20],
            [10, 60, 90],
        ] {
            let mut linked = [0u16; 3];
            link.apply(&rgb.map(|v| u16::from(v) * 257), &mut linked)
                .expect("converts");
            let formula = wide_from_srgb(rgb.map(|v| f32::from(v) / 255.0));
            for (a, b) in linked.iter().zip(formula) {
                assert!(a.abs_diff(b) <= 128, "{rgb:?}: {linked:?} {formula:?}");
            }
        }
        assert_eq!(wide_from_srgb([1.0; 3]), [65535; 3], "paper");
        assert_eq!(
            wide_from_srgb([f32::NAN, -1.0, 0.0]),
            [0; 3],
            "outside 0 to 1"
        );
    }

    /// The direct link of the made profile `bytes`, built here.
    fn direct(bytes: &[u8]) -> Transform {
        let limits = Limits::default();
        let press = Profile::from_bytes(bytes, &limits).expect("the made profile");
        let wide = Profile::from_bytes(wide_profile(), &limits).expect("the wide RGB");
        let options = Options {
            intent: Intent::RelativeColorimetric,
            black_point_compensation: true,
            precalc: Precalc::Off,
        };
        Transform::from_inks(&press, &wide, Model::Rgb, &options, &limits).expect("the link")
    }

    /// Each pixel by its link. Cyan, Black, Orange as its channel and a varnish as a colour, on a
    /// row without Orange and on one with it in every second pixel. Defects: a process ink at a
    /// wrong channel, in the table or in the split; a pixel put back in the wrong place.
    #[test]
    fn each_pixel_goes_through_its_link() {
        let bytes = Made::new(7).bytes();
        let link = ScreenLink::with_profile(&bytes, made::process(7), 1).expect("the link");
        let direct = direct(&bytes);
        let at = ["Orange", "Cyan", "Black"].map(|name| made::channel(7, name));
        // Two rows of 16: the four inks in every combination, the first row without Orange.
        let ink = |bit: usize| -> Vec<u8> {
            (0..32)
                .map(|i| {
                    if i >> bit & 1 == 1 && (bit > 0 || i >= 16) {
                        255
                    } else {
                        0
                    }
                })
                .collect()
        };
        let inks = [ink(0), ink(1), ink(2), ink(3)];
        let [orange, cyan, black, varnish] = &inks;
        let mut plates = plates(
            16,
            &[
                ("Cyan", cyan),
                ("Black", black),
                ("PANTONE Orange 021 C", orange),
                ("Varnish", varnish),
            ],
        );
        let gloss = SpotColour::from_tints(std::array::from_fn(|node| {
            [65535, 65535 - 30 * node as u16, 65535 - 100 * node as u16]
        }));
        let show = [
            Show::Process,
            Show::Process,
            Show::Channel(at[0]),
            Show::Colour(&gloss),
        ];
        let eight = compose(&link, &plates, &show);
        for (pixel, out) in eight.iter().enumerate() {
            let mut colour = [0; 7];
            for (&at, ink) in at.iter().zip(&inks) {
                colour[at] = u16::from(ink[pixel]) * 257;
            }
            let mut words = [0; 3];
            direct.apply(&colour, &mut words).expect("converts");
            // A corner is a node of the table.
            let table = if orange[pixel] == 0 { 64 } else { 0 };
            let (words, rounded) = match varnish[pixel] {
                0 => (words, 0),
                _ => (over(words, gloss.tints()[255]), 1),
            };
            assert!(
                near(out, &words, table + rounded),
                "{pixel}: {out:?} {words:?}"
            );
        }
        for plane in &mut plates.planes {
            if let Samples::U8(v) = &plane.samples {
                plane.samples = Samples::U16(v.iter().map(|&v| u16::from(v) * 257).collect());
            }
        }
        assert_eq!(compose(&link, &plates, &show), eight, "16 bits");
    }

    /// The colours kept from row to row do not show. 220 rows of different colours empty the table
    /// once; then the 40 rows before come again, some still in a place it had. Every second pixel
    /// differs from the one before in one channel alone, each in turn. Defects: a key without a
    /// channel, a number kept over the emptying, a state that leaks between rows.
    #[test]
    fn the_recent_colours_do_not_show() {
        const WIDTH: usize = 300;
        let bytes = Made::new(7).bytes();
        let mut state = 1u32;
        let mut colours: Vec<[u8; 7]> = Vec::new();
        for pixel in 0..WIDTH * 220 {
            let colour = if pixel % 2 == 0 {
                let mut colour = [0; 7].map(|_: u8| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                });
                // Orange, a further ink: never 0, in the changed colour either.
                colour[0] |= 1;
                colour
            } else {
                let mut colour = colours[pixel - 1];
                colour[pixel / 2 % 7] ^= 0x80;
                colour
            };
            colours.push(colour);
        }
        let different: std::collections::HashSet<_> = colours.iter().collect();
        assert_eq!(different.len(), WIDTH * 220);
        colours.extend_from_within(WIDTH * 180..);

        let process = made::process(7);
        let mut names = ["S0", "S1", "S2", "S3", "S4", "S5", "S6"];
        for (at, name) in process
            .into_iter()
            .zip(["Cyan", "Magenta", "Yellow", "Black"])
        {
            names[at] = name;
        }
        let part = |colours: &[[u8; 7]]| {
            let samples: [Vec<u8>; 7] =
                std::array::from_fn(|at| colours.iter().map(|colour| colour[at]).collect());
            let planes: Vec<(&str, &[u8])> = names
                .into_iter()
                .zip(samples.iter().map(Vec::as_slice))
                .collect();
            plates(WIDTH as u32, &planes)
        };
        let show: [Show<'_>; 7] = std::array::from_fn(|at| {
            if process.contains(&at) {
                Show::Process
            } else {
                Show::Channel(at)
            }
        });
        let [one, three] = [1, 3]
            .map(|threads| ScreenLink::with_profile(&bytes, process, threads).expect("the link"));
        let whole = part(&colours);
        let out = compose(&one, &whole, &show);
        let inks: Vec<u16> = colours
            .iter()
            .flatten()
            .map(|&v| u16::from(v) * 257)
            .collect();
        let mut words = vec![0; 3 * colours.len()];
        direct(&bytes).apply(&inks, &mut words).expect("converts");
        let wrong = out
            .iter()
            .zip(words.chunks(3))
            .filter(|(out, words)| out[..3] != **words);
        assert_eq!(wrong.count(), 0, "pixels other than the link's");
        assert!(compose(&three, &whole, &show) == out, "three threads");
        let rows: Vec<_> = (colours.chunks(WIDTH))
            .flat_map(|row| compose(&one, &part(row), &show))
            .collect();
        assert!(rows == out, "one call a row");
    }

    /// What is refused, the code and a word of the message. lcms2 links the cut profiles, the
    /// device link and the two faulty tables without a message.
    #[test]
    fn a_wrong_profile_or_channel_is_refused() {
        let whole = Made::new(7).bytes();
        let made = |change: fn(&mut Made)| {
            let mut made = Made::new(7);
            change(&mut made);
            made.bytes()
        };
        let mut outside = whole.clone();
        let offset = made::entry(&whole, b"A2B1") + 4;
        outside[offset..offset + 4].copy_from_slice(&(whole.len() as u32).to_be_bytes());
        let process = made::process(7);
        let [cyan, magenta, yellow, _] = process;
        let cmyk = Profiles::default().bytes().output.to_vec();
        let inverted = made(|made| {
            let nodes: Vec<_> = made.clut.chunks(3).rev().flatten().copied().collect();
            made.clut = nodes;
        });
        let half = made(|made| {
            let middle = made.clut.len() / 2;
            made.clut[middle..].fill(0);
        });
        let cut = whole[..whole.len() - 4].to_vec();
        let (file, options) = ("pdf.unsupported", "render.options");
        for (bytes, process, code, word) in [
            (&cut, process, file, "its header says"),
            (&outside, process, file, "ends outside"),
            (
                &made(|made| made.class = *b"link"),
                process,
                file,
                "class Link",
            ),
            (&cmyk, process, file, "channels: 4"),
            (
                &made(|made| made.space = *b"8CLR"),
                process,
                file,
                "channels: 8",
            ),
            (
                &made(|made| made.clut.clear()),
                process,
                file,
                "screen profile: ",
            ),
            (&inverted, process, file, "paper of L* 0"),
            (&half, process, file, "all inks"),
            (
                &whole,
                [cyan, magenta, yellow, 7],
                options,
                "the screen profile: ",
            ),
            (
                &whole,
                [cyan, magenta, yellow, cyan],
                options,
                "the screen profile: ",
            ),
        ] {
            let error = ScreenLink::with_profile(bytes, process, 1).expect_err(word);
            let text = error.to_string();
            assert!(
                error.code() == code && text.contains(word),
                "{word}: {text}"
            );
        }

        let link = ScreenLink::with_profile(&whole, process, 1).expect("the link");
        let plates = plates(1, &[("Cyan", &[9]), ("S1", &[9]), ("S2", &[9])]);
        let orange = made::channel(7, "Orange");
        for (show, word) in [
            ([Show::Process, Show::Hidden, Show::Channel(7)], "has 7"),
            (
                [Show::Hidden, Show::Channel(orange), Show::Channel(orange)],
                "is taken",
            ),
            (
                [Show::Process, Show::Channel(cyan), Show::Hidden],
                "is taken",
            ),
        ] {
            let mut out = [1; 4];
            let error = link.compose(&plates, &show, &mut out).expect_err(word);
            let text = error.to_string();
            assert!(
                error.code() == options && text.contains(word),
                "{word}: {text}"
            );
            assert!(text.contains("the screen composite: "), "{text}");
            assert_eq!(out, [1; 4], "{word}: out");
        }
    }
}
