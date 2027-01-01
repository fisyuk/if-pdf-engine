//! A PDF image down to device pixels, with no raster and no colour: the dictionary, the data and
//! codecs (§6, §7), the samples and numbers (§3), the `Indexed` index (§3.7), the colour key
//! (§5.3), the smoothing enlargement of the mask (§4.3), the scan of the JBIG2 segments (R12).
//!
//!
//! The defect rule has four cases (R3): G is [`Error::Repair`] or [`Notes::repairs`]; 2 is
//! [`Notes::warnings`] (`pdf.image`); not repeated is [`Error::NotReady`] or [`Notes::not_ready`]
//! with the text 'R7+: …'. The rows are delivered as gs draws them ('draft'): whether to draw at G
//! is for the caller to decide. Drawing by the standard where gs contradicts it (decision
//! 2026-11-29 'the standard outranks gs') is recorded as [`Notes::standard`] (`pdf.by_standard`).
//!
//! The output of any codec is a byte stream for gs: the image cuts it by its own rows; too little
//! is G, the excess has no effect (measurement M2).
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

mod ccitt;
mod data;
mod dct;
mod dict;
pub mod encode;
mod image_mask_upscale;
mod jbig2;
mod jpx;
mod key;
mod numbers;
pub mod resample;
pub mod smask;

use ifpdf_content::Image;
use ifpdf_cos::filter::Work;
use ifpdf_model::Document;

pub use data::{DefaultDecode, Opacity, Opened};
pub use dct::color_of as dct_color;
/// The Flate restart index of an image's data ([`Opened::build_index`]).
#[doc(hidden)]
pub use ifpdf_cos::filter::FlateIndex;
pub use image_mask_upscale::{kernel, table_text, upscale_mask};
pub use jbig2::{Scan, scan};
pub use key::ColorKey;
pub use numbers::{Decode, DecodeKind, Rules, index, table_plane};

/// The components an image has at most.
pub(crate) const MAX_COMPONENTS: u16 = 32;

/// Limits of one image (R13); inclusive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// The data or the codec output of one image, in bytes.
    pub image_bytes: u64,
    /// The codec memory: OpenJPEG, libjpeg (with a room every block, without one the coefficient
    /// buffer of a multi-scan frame), the JBIG2 rasters, by the headers, and the budget of its
    /// symbol bitmaps beside them (4 MiB, then ×8 up to this limit), the CCITT rows. With a room
    /// ([`Opened::set_room`]) DCT's and JPX's budget is the smaller of this limit and the room; a
    /// step of JBIG2's budget that passes the room is refused, not cut.
    /// For JPX and CCITT an estimate from the header is checked at open, before the page memory is
    /// counted: the CCITT rows against the limit; a JPX image is refused when its i32 planes, or
    /// what OpenJPEG holds beside them if above 512 KiB, pass it and all its decode holds, the
    /// output too, passes this limit and `image_bytes` together.
    pub codec_memory: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            image_bytes: 1 << 30,
            codec_memory: 1 << 30,
        }
    }
}

/// A refusal of the image.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The R13 limit, before allocation.
    Limit {
        what: &'static str,
        need: u64,
        limit: u64,
    },
    /// An error reading objects.
    Pdf(ifpdf_model::Error),
    /// G: gs complains; the image is not drawn by gs either.
    Repair(String),
    /// R7+: not measured or not repeated.
    NotReady(String),
    /// G drawn (a measured gs repair kind is drawn as gs): a kind gs
    /// repairs, measured on synthetics: gs does not draw the image and the page is drawn without
    /// it, by default, with the warning `pdf.gs_repair`. `text` is the warning text; `was` is the
    /// error of the kind before the decision ([`Error::Repair`] for DCT data without SOI or
    /// without an image, [`Error::NotReady`] for a filter gs does not draw), which a caller that
    /// does not draw the kind takes ([`Error::undrawn`]). `own_only`: drawn only for the own data
    /// of an image XObject (DCT data with SOI and no image); for a `/Mask` or an `/SMask` the
    /// caller takes `was`. Otherwise drawn on every path: the own data, an `/ImageMask` image, a
    /// `/Mask`, an `/SMask`, an inline image (K7, K8).
    Drawn {
        text: String,
        was: Box<Error>,
        own_only: bool,
    },
    /// The external file of an image stream (`/F`, ISO 32000-2, 7.3.8.2) that gives no data
    /// (missing, not permitted, not named by a file specification, or longer than what the page's
    /// image work has left), or whose `/FFilter` chain unpacks past the work left: gs reads no
    /// external file, so it draws the page without the image. `text` is the note ("external stream
    /// file <reason>"); `was` is the error before the decision ([`Error::NotReady`] of the file,
    /// [`Error::Limit`] of the decode), which a caller that does not skip the image takes
    /// ([`Error::undrawn`]). Raised by every open, the masks' included: the render leaves the
    /// image out on every route.
    External { text: String, was: Box<Error> },
    /// A shape the standard forbids, which no reader draws: a `/Mask` stream whose
    /// `/BitsPerComponent` is not 1 ([`mask_bits_text`]). `text` is the render's note, `clause`
    /// the clause it names; the image is not drawn.
    Forbidden { text: String, clause: &'static str },
}

/// The clause of a `/Mask` stream of more than 1 bit (ISO 32000-2 Table 87: an image mask).
pub const MASK_BITS_CLAUSE: &str = "ISO 32000-2 Table 87";

/// The note of a `/Mask` stream of `/BitsPerComponent` `bits` other than 1 (Table 87, `Mask`: a
/// stream is an image mask, of 1-bit samples), one text for the render's check before the decode
/// and for [`open_mask`] ([`Error::Forbidden`]).
pub fn mask_bits_text(bits: f64) -> String {
    format!(
        "image: a /Mask stream of /BitsPerComponent {bits} (ISO 32000-2 Table 87: an image mask): not drawn"
    )
}

impl Error {
    /// `was` for [`Error::Drawn`] and [`Error::External`], the error itself otherwise.
    ///
    pub fn undrawn(self) -> Error {
        match self {
            Error::Drawn { was, .. } | Error::External { was, .. } => *was,
            other => other,
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Limit { what, need, limit } => {
                write!(f, "limit {what}: need {need}, allowed {limit}")
            }
            Error::Pdf(error) => write!(f, "{error}"),
            Error::Repair(text)
            | Error::NotReady(text)
            | Error::Drawn { text, .. }
            | Error::External { text, .. }
            | Error::Forbidden { text, .. } => f.write_str(text),
        }
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_model::Error> for Error {
    fn from(error: ifpdf_model::Error) -> Self {
        Error::Pdf(error)
    }
}

/// R7+ with a kind text.
pub(crate) fn not_ready(kind: impl std::fmt::Display) -> Error {
    Error::NotReady(kind.to_string())
}

/// G with a kind text.
pub(crate) fn repair(kind: impl Into<String>) -> Error {
    Error::Repair(kind.into())
}

/// G drawn with the warning text and the error of the kind before the decision; `own_only` as in
/// [`Error::Drawn`].
pub(crate) fn drawn(text: impl Into<String>, was: Error, own_only: bool) -> Error {
    Error::Drawn {
        text: text.into(),
        was: Box::new(was),
        own_only,
    }
}

pub(crate) fn limit(what: &'static str, need: u64, limit: u64) -> Error {
    Error::Limit { what, need, limit }
}

/// The kinds in the course of the pass (R3, R16).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Notes {
    /// Class 2: gs is silent, we draw as gs does (`pdf.image`).
    pub warnings: Vec<String>,
    /// G: gs complains; the rows are delivered as gs draws them.
    pub repairs: Vec<String>,
    /// R7+: the rows are delivered as they came out, but the image is not ready.
    pub not_ready: Vec<String>,
    /// By the standard, where gs differs: a known discrepancy (`pdf.by_standard`).
    pub standard: Vec<String>,
    /// G drawn, as gs draws it: the rows are delivered as gs draws them and the image is drawn
    /// without a refusal (the warning `pdf.gs_repair`). Two sorts, by [`DrawnNote::was`]: a kind
    /// measured on synthetics that stands alone (a reader that does not draw as gs calls
    /// [`Notes::undrawn`] first), and DCT data that end early or are damaged after the scan
    /// began, drawn as decoded (`was` is the entry of `not_ready` it stands for, which stays
    /// there for a caller that does not draw the kind).
    ///
    pub drawn: Vec<DrawnNote>,
}

/// A kind of [`Notes::drawn`], of every image route: `text` is the `pdf.gs_repair` text. `was`:
/// `None` for a kind that stands alone; `Some` the entry of [`Notes::not_ready`] the kind stands
/// for (DCT data that end early or are damaged): a caller that draws the image passes over that
/// entry.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DrawnNote {
    pub text: String,
    pub was: Option<String>,
}

impl Notes {
    pub(crate) fn warn(&mut self, text: impl Into<String>) {
        push_once(&mut self.warnings, text.into());
    }
    pub(crate) fn repair(&mut self, text: impl Into<String>) {
        push_once(&mut self.repairs, text.into());
    }
    pub(crate) fn not_ready(&mut self, kind: impl std::fmt::Display) {
        push_once(&mut self.not_ready, kind.to_string());
    }
    pub(crate) fn by_standard(&mut self, text: impl Into<String>) {
        push_once(&mut self.standard, text.into());
    }
    /// A kind drawn as gs draws it that stands alone.
    pub(crate) fn drawn(&mut self, text: impl Into<String>) {
        self.drawn_note(DrawnNote {
            text: text.into(),
            was: None,
        });
    }
    pub(crate) fn drawn_note(&mut self, note: DrawnNote) {
        if !self.drawn.contains(&note) {
            self.drawn.push(note);
        }
    }
    /// The kinds of `drawn` that stand alone moved into `repairs` (the counterpart of
    /// [`Error::undrawn`]), so a short image stays damaged for a reader that does not draw as
    /// gs. A kind that stands for a `not_ready` entry stays: its entry is still in `not_ready`.
    ///
    pub fn undrawn(mut self) -> Notes {
        for note in std::mem::take(&mut self.drawn) {
            match note.was {
                None => self.repair(note.text),
                Some(_) => self.drawn_note(note),
            }
        }
        self
    }
    pub(crate) fn extend(&mut self, other: Notes) {
        for text in other.warnings {
            self.warn(text);
        }
        for text in other.repairs {
            self.repair(text);
        }
        for text in other.not_ready {
            push_once(&mut self.not_ready, text);
        }
        for text in other.standard {
            self.by_standard(text);
        }
        for note in other.drawn {
            self.drawn_note(note);
        }
    }
}

fn push_once(list: &mut Vec<String>, text: String) {
    if !list.contains(&text) {
        list.push(text);
    }
}

/// The gs branch (§2.8): the boundary rule along the row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Branch {
    /// 1 component up to 8 bits and masks: [a, b).
    Mono,
    /// 2+ components up to 8 bits: (a, b] along the row.
    Color,
    /// 16 bits: (a, b] in portrait, [a, b) in landscape.
    Frac,
}

/// The codec at the end of the filter chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Codec {
    None,
    Dct,
    Jpx,
    Jbig2,
    Ccitt,
}

/// The JPX space without `/ColorSpace`, by its own parse of `colr` (R11, M4).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JpxColor {
    /// `colr` 12, or 4 colour channels without a supported `colr` box (ISO 32000-2 §7.4.9).
    Cmyk,
    /// DeviceRGB: 3 colour channels without a supported `colr` box (ISO 32000-2 §7.4.9).
    Rgb,
    /// `colr` 16: ICCBased with the sRGB of the recipe.
    SRgb,
    /// `colr` 17: gray of the sRGB curve, ICCBased with the built-in gray profile (ISO 32000-2
    /// §7.4.9).
    SGray,
    /// `colr` 18 (sYCC): Y, Cb, Cr converted into sR′G′B′ in the decoder, then drawn as
    /// [`JpxColor::SRgb`]; its own variant tells it from `colr` 16 where gs does (gs replaces it by
    /// `/DefaultRGB`).
    SYcc,
    /// The ICC of the file (`colr` method 2): ICCBased from it.
    Icc(Vec<u8>),
    /// `colr` 14 (CIELab): `/Lab` under D50 with this `/Range`; L* of the samples is 0…100.
    Lab(LabRange),
    /// `colr` 21: ROMM RGB (ISO 22028-2).
    RommRgb,
    /// DeviceGray: 1 colour channel without a supported `colr` box (ISO 32000-2 §7.4.9); not the
    /// `colr` 17 gray of [`JpxColor::SGray`].
    Gray,
}

/// The a*, b* of the lowest and the highest sample of [`JpxColor::Lab`] (a min, a max, b min, b
/// max): the bits of the numbers, so that the space compares by [`Eq`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LabRange([u32; 4]);

impl LabRange {
    pub fn new(range: [f32; 4]) -> LabRange {
        LabRange(range.map(f32::to_bits))
    }

    pub fn get(self) -> [f32; 4] {
        self.0.map(f32::from_bits)
    }
}

/// The placement of the samples in the rows of [`Opened::rows`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    /// Samples per pixel in a row.
    pub components: u8,
    /// Bits per sample after the codec: 1, 2, 4, 8, 16.
    pub bits: u8,
    pub row_bytes: usize,
    pub stencil: bool,
    pub branch: Branch,
    pub codec: Codec,
    /// The JPX space without `/ColorSpace`.
    pub jpx: Option<JpxColor>,
    /// The codec memory beyond the output `row_bytes · height`, in bytes, by the headers before
    /// decompression: OpenJPEG's working memory W ([`ifpdf_jpx::working_memory`]: the i32 samples
    /// and its own buffers; it can be above [`Limits::codec_memory`]) with the rows of
    /// its subsampled components and its output past `row_bytes · height` (the codestream size can
    /// be above the one of the dictionary), the
    /// `hayro-jbig2` rasters without the symbol bitmaps, whose size only the coded data give (W of
    /// [`Opened::working`]), the CCITT rows; 0 for DCT, whose header is read at the decode (its W
    /// is checked there against the room, [`Opened::set_room`]).
    pub codec_memory: u64,
}

/// Opens the image of an event: the dictionary, codec, header, JBIG2 segments. There is no data
/// yet, except the codec headers. `inline` is the data of an inline image
/// (`Image::inline_data`). `work` is the page's `image_work` counter, the same as for
/// [`Opened::rows`]: the JPX and JBIG2 input (and `/JBIG2Globals`) is read here, from its
/// remainder,
/// and is charged to it.
pub fn open<'a>(
    doc: &'a Document,
    image: &'a Image,
    inline: Option<&'a [u8]>,
    limits: &Limits,
    work: &mut Work,
) -> Result<Opened<'a>, Error> {
    data::open(doc, image, inline, limits, work, true)
}

/// Opens the opacity channel of a JPX image with a non-zero `/SMaskInData` (ISO 32000-2, 7.4.9,
/// Table 87): a second reading of the same stream, whose rows are that channel as a DeviceGray
/// image. Of the dictionary it takes the data, the size and `/SMaskInData`, not `/ColorSpace`,
/// `/Decode`, `/Mask` or `/SMask`. The kinds outside the standard that gs draws give
/// [`Notes::drawn`] texts; an arrangement of channels that is not measured is
/// [`Error::NotReady`]. `work` is the page's `image_work` counter, as for [`open`].
pub fn opacity<'a>(
    doc: &'a Document,
    image: &'a Image,
    limits: &Limits,
    work: &mut Work,
) -> Result<Opacity<'a>, Error> {
    data::opacity(doc, image, limits, work)
}

/// [`open`] whose default `/Decode` of an ICCBased `/N 3` image without `/Decode` waits for
/// [`Opened::settle`]: until then it is [0 1] per component, and the profile header is not
/// read. A renderer settles it where the pairs are used, from the answer of a kept record of
/// the reading where there is one ([`Opened::header_answer`]).
pub fn open_deferred<'a>(
    doc: &'a Document,
    image: &'a Image,
    inline: Option<&'a [u8]>,
    limits: &Limits,
    work: &mut Work,
) -> Result<Opened<'a>, Error> {
    data::open(doc, image, inline, limits, work, false)
}

/// The default `/Decode` pairs of a space that is not Indexed (ISO 32000-2 Table 88): Lab by its
/// `/Range`, ICCBased [0 1] per component (a `Lab ` profile of `/N 3`: the Lab range of the
/// profile) unless the caller's answer says otherwise ([`DefaultDecode::asks`]), any other [0 1]
/// per component. `work` is the page's `image_work` counter, as for [`open`]: reading the profile
/// header is charged to it.
pub fn default_decode(
    doc: &Document,
    space: &ifpdf_content::ColorSpace,
    work: &mut Work,
) -> Result<DefaultDecode, Error> {
    data::default_pairs(doc, space, space.components(), work, true)
}

/// Opens a `/Mask` stream mask: a one-bit image with its own `/Width`, `/Height`, `/Decode` and
/// filters; `src` is the mask stream. As for `ImageMask`, a sample opens the image if its number
/// by `/Decode` is 0. `work` is the page's `image_work` counter.
///
pub fn open_mask<'a>(
    doc: &'a Document,
    src: &'a ifpdf_content::Src,
    limits: &Limits,
    work: &mut Work,
) -> Result<Opened<'a>, Error> {
    data::open_mask(doc, src, limits, work)
}
