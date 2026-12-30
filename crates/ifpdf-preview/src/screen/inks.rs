//! The links of a print profile of five to seven inks, and the row of the composite where a pixel
//! has a further ink.

use std::ops::Range;

use ifpdf_icc::{Class, Intent, Limits, Model, Options, Precalc, Profile, Transform};
use ifpdf_model::ErrorKind;
use ifpdf_render::{Error, Samples};

use super::{CHANNELS, wide_profile};
use crate::srgb::{profile, profile_of};

/// [`Seen`] has two to this power places.
const PLACES_BITS: u32 = 12;

/// The colours after which [`Seen`] is emptied.
const SEEN: usize = 1 << 16;

/// The links of [`super::ScreenLink::with_profile`] but the table of four.
pub(super) struct Inks {
    /// All channels, by the tables of the profile itself: a table over so many inputs is too coarse.
    direct: Transform,
    pub channels: usize,
    /// The channels of Cyan, Magenta, Yellow and Black.
    pub process: [usize; 4],
}

impl Inks {
    /// The links of `bytes`, and the table CMYK → the wide RGB for the pixels without further inks.
    pub fn new(bytes: &[u8], process: [usize; 4]) -> Result<(Inks, Transform), Error> {
        let limits = Limits::default();
        let press = Profile::from_bytes(bytes, &limits).map_err(own)?;
        let channels = match (press.class(), press.channels().map(usize::from)) {
            (Class::Output, Some(channels @ 5..=CHANNELS)) => channels,
            (Class::Output, channels) => {
                let found = channels.map_or("unknown".to_string(), |n| n.to_string());
                return refused(format!("channels: {found}, 5 to 7 inks are taken"));
            }
            (class, _) => return refused(format!("class {class:?}, one of output is taken")),
        };
        whole(bytes)?;
        paper_and_solid(&press, channels)?;
        for (at, channel) in process.iter().enumerate() {
            let twice = process.iter().take(at).any(|other| other == channel);
            if twice || *channel >= channels {
                return Err(Error::Options(format!(
                    "the screen profile: process channels {process:?}, four different ones below \
                     {channels} are taken"
                )));
            }
        }
        let wide = Profile::from_bytes(wide_profile(), &limits).map_err(profile)?;
        let options = |precalc| Options {
            intent: Intent::RelativeColorimetric,
            black_point_compensation: true,
            precalc,
        };
        let direct =
            Transform::from_inks(&press, &wide, Model::Rgb, &options(Precalc::Off), &limits)
                .map_err(own)?;
        let places = Profile::from_bytes(&placing(bytes, channels, process), &limits);
        let four = Transform::chain(
            &[&places.map_err(own)?, &press, &wide],
            Model::Cmyk,
            Model::Rgb,
            &options(Precalc::High),
            &limits,
        )
        .map_err(own)?;
        let inks = Inks {
            direct,
            channels,
            process,
        };
        Ok((inks, four))
    }

    /// Colours of the process inks, by the link without a table.
    pub fn solids(&self, cmyk: &[[u16; 4]], out: &mut [u16]) -> Result<(), Error> {
        let mut inks = vec![0; self.channels * cmyk.len()];
        for (inks, cmyk) in inks.chunks_mut(self.channels).zip(cmyk) {
            for (at, &v) in self.process.iter().zip(cmyk) {
                if let Some(slot) = inks.get_mut(*at) {
                    *slot = v;
                }
            }
        }
        self.direct.apply(&inks, out).map_err(own)
    }

    /// The words of a row where some pixel has a further ink. `cmyk`: its process inks; `further`:
    /// the other planes with their channels; `four`: the table for the pixels without them.
    pub fn row(
        &self,
        four: &Transform,
        cmyk: &[u16],
        further: &[(usize, &Samples)],
        span: Range<usize>,
        split: &mut Split,
        words: &mut [u16],
    ) -> Result<(), Error> {
        let Split {
            pixels,
            plain,
            deep,
            seen,
        } = split;
        pixels.clear();
        pixels.resize(span.len(), 0);
        for &(channel, samples) in further {
            let place = 16 * channel;
            match samples {
                Samples::U8(v) => {
                    let row = v.get(span.clone()).unwrap_or_default();
                    for (pixel, &v) in pixels.iter_mut().zip(row) {
                        *pixel |= u128::from(u16::from(v) * 257) << place;
                    }
                }
                Samples::U16(v) => {
                    let row = v.get(span.clone()).unwrap_or_default();
                    for (pixel, &v) in pixels.iter_mut().zip(row) {
                        *pixel |= u128::from(v) << place;
                    }
                }
            }
        }
        plain.clear();
        deep.clear();
        seen.start();
        let (cmyk, _) = cmyk.as_chunks::<4>();
        for (x, (pixel, cmyk)) in pixels.iter_mut().zip(cmyk).enumerate() {
            if *pixel == 0 {
                plain.at.push(x);
                plain.inks.extend_from_slice(cmyk);
                continue;
            }
            for (at, &v) in self.process.iter().zip(cmyk) {
                *pixel |= u128::from(v) << (16 * at);
            }
            deep.push((x, seen.index(*pixel, self.channels)));
        }
        plain.convert(four, words)?;
        seen.convert(&self.direct)?;
        let (row, _) = words.as_chunks_mut::<3>();
        let (colours, _) = seen.words.as_chunks::<3>();
        for &(x, colour) in deep.iter() {
            if let Some((slot, words)) = row.get_mut(x).zip(colours.get(colour)) {
                *slot = *words;
            }
        }
        Ok(())
    }
}

/// The buffers of [`Inks::row`], one set a thread.
#[derive(Default)]
pub(super) struct Split {
    /// The inks of each pixel, the channel c in the bits from 16 c: 0 without a further ink.
    pixels: Vec<u128>,
    plain: Plain,
    /// The pixels with a further ink, each with the number of its colour in `seen`.
    deep: Vec<(usize, usize)>,
    seen: Seen,
}

/// The colours a thread met lately, from row to row, so that each is converted once. A colour is
/// found by all its channels, so a hit gives the words the link gives.
#[derive(Default)]
struct Seen {
    /// By a hash of the colour: the colour and its number. A colour is never 0.
    places: Vec<(u128, usize)>,
    /// The colours in the order met, and the words of those converted.
    inks: Vec<u16>,
    words: Vec<u16>,
    count: usize,
}

impl Seen {
    /// Before a row: emptied once it holds too much.
    fn start(&mut self) {
        if self.places.is_empty() || self.count > SEEN {
            self.places.clear();
            self.places.resize(1 << PLACES_BITS, (0, 0));
            self.inks.clear();
            self.words.clear();
            self.count = 0;
        }
    }

    /// The number of the colour `pixel`, a new one unless it is in its place.
    #[inline]
    fn index(&mut self, pixel: u128, channels: usize) -> usize {
        let high = ((pixel >> 64) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let hash = (pixel as u64 ^ high).wrapping_mul(0xD6E8_FEB8_6659_FD93);
        // Mixed twice: after one product the even steps of a gradient still crowd some places.
        let hash = (hash ^ hash >> 32).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        let new = self.count;
        if let Some(place) = self.places.get_mut((hash >> (64 - PLACES_BITS)) as usize) {
            if place.0 == pixel {
                return place.1;
            }
            *place = (pixel, new);
        }
        let inks = (0..channels).map(|channel| (pixel >> (16 * channel)) as u16);
        self.inks.extend(inks);
        self.count += 1;
        new
    }

    /// The new colours of a row in one call.
    fn convert(&mut self, link: &Transform) -> Result<(), Error> {
        let done = self.words.len();
        self.words.resize(3 * self.count, 0);
        let channels = self.inks.len() / self.count.max(1);
        let new = self.inks.get(done / 3 * channels..).unwrap_or_default();
        let words = self.words.get_mut(done..).unwrap_or_default();
        link.apply(new, words).map_err(own)
    }
}

/// The pixels of a row without a further ink.
#[derive(Default)]
struct Plain {
    at: Vec<usize>,
    inks: Vec<u16>,
    words: Vec<u16>,
}

impl Plain {
    fn clear(&mut self) {
        self.at.clear();
        self.inks.clear();
    }

    /// The pixels through `link`, each to its place in the row.
    fn convert(&mut self, link: &Transform, row: &mut [u16]) -> Result<(), Error> {
        self.words.resize(3 * self.at.len(), 0);
        link.apply(&self.inks, &mut self.words).map_err(own)?;
        let (row, _) = row.as_chunks_mut::<3>();
        for (&x, words) in self.at.iter().zip(self.words.as_chunks::<3>().0) {
            if let Some(slot) = row.get_mut(x) {
                *slot = *words;
            }
        }
        Ok(())
    }
}

fn own(error: ifpdf_icc::Error) -> Error {
    profile_of("screen", error)
}

fn refused<T>(what: String) -> Result<T, Error> {
    let what = format!("screen profile: {what}");
    Err(Error::Pdf(ifpdf_model::Error::new(
        ErrorKind::Unsupported,
        what,
    )))
}

/// Refuses a profile whose end is cut off: lcms2 drops a tag outside the file and takes the table of
/// another intent, without a message (ICC.1:2022, 7.2.2, 7.3.4, 7.3.5).
fn whole(bytes: &[u8]) -> Result<(), Error> {
    let number = |at: usize| {
        let field = bytes.get(at..)?.first_chunk::<4>()?;
        Some(u64::from(u32::from_be_bytes(*field)))
    };
    let size = number(0).unwrap_or(u64::MAX);
    if size > bytes.len() as u64 {
        return refused(format!("{} bytes, its header says {size}", bytes.len()));
    }
    for tag in 0..number(128).unwrap_or(0) as usize {
        let entry = 132 + 12 * tag;
        let end = number(entry + 4).zip(number(entry + 8));
        if end.is_none_or(|(offset, length)| offset + length > size) {
            return refused(format!("tag {tag} ends outside its {size} bytes"));
        }
    }
    Ok(())
}

/// Refuses a table of zeros, whole or at its end, and one the wrong way round, which lcms2 links
/// without a message. Relative to paper, paper is the white of the connection space (ICC.1:2022,
/// 6.2.2, 6.3.2).
fn paper_and_solid(press: &Profile, channels: usize) -> Result<(), Error> {
    let options = Options {
        intent: Intent::RelativeColorimetric,
        black_point_compensation: false,
        precalc: Precalc::Off,
    };
    let lab = Profile::lab_d50();
    let link = Transform::from_inks(press, &lab, Model::Lab, &options, &Limits::default());
    let link = link.map_err(own)?;
    let colour = |ink: u16| {
        let mut lab = [0; 3];
        let done = link.apply(&vec![ink; channels], &mut lab);
        done.map(|()| lab).map_err(own)
    };
    let [lightness, ..] = colour(0)?;
    if lightness < 0x8000 {
        let lightness = f64::from(lightness) / 655.35;
        return refused(format!("paper of L* {lightness:.0}"));
    }
    // The code 0, 0, 0 is L* 0, a* and b* -128: no ink has this colour.
    if colour(u16::MAX)?.iter().all(|&v| v < 256) {
        return refused("all inks together have the code 0, 0, 0".to_string());
    }
    Ok(())
}

/// A device link from CMYK to the inks of the profile `press`: each process ink to its channel, the
/// others 0 (ICC.1:2022, 7 and 10.12).
fn placing(press: &[u8], channels: usize, process: [usize; 4]) -> Vec<u8> {
    const TABLE: u32 = 128 + 4 + 12;
    let one = 0x1_0000u32.to_be_bytes();
    let straight = [0, 0, 0xFF, 0xFF];
    // `lut16Type`: the identity matrix, curves of two points, two nodes an axis.
    let mut table = b"mft2\0\0\0\0".to_vec();
    table.extend([4, channels as u8, 2, 0]);
    for at in 0..9 {
        table.extend(if at % 4 == 0 { one } else { [0; 4] });
    }
    table.extend([0, 2, 0, 2]);
    table.extend(straight.repeat(4));
    for node in 0..16u8 {
        // Cyan changes slowest.
        let full = |channel| {
            let ink = process.iter().position(|&at| at == channel);
            ink.is_some_and(|ink| node >> (3 - ink) & 1 == 1)
        };
        for channel in 0..channels {
            table.extend(if full(channel) { [0xFF; 2] } else { [0; 2] });
        }
    }
    table.extend(straight.repeat(channels));
    let length = table.len() as u32;

    let mut out = (TABLE + length).to_be_bytes().to_vec();
    out.extend([0; 4]);
    out.extend(0x0420_0000u32.to_be_bytes());
    out.extend(b"linkCMYK");
    // The connection space of a device link is the data space of the last profile.
    out.extend(press.get(16..20).unwrap_or_default());
    out.extend([0; 12]);
    out.extend(b"acsp");
    out.extend([0; 28]);
    // D50 in s15Fixed16.
    for v in [0xF6D6u32, 0x1_0000, 0xD32D] {
        out.extend(v.to_be_bytes());
    }
    out.resize(128, 0);
    out.extend(1u32.to_be_bytes());
    out.extend(b"A2B0");
    out.extend(TABLE.to_be_bytes());
    out.extend(length.to_be_bytes());
    out.extend(table);
    out
}
