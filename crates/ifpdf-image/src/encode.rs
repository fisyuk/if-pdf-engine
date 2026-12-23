//! Compression of a rewritten image: Flate with a PNG predictor, DCT with table scaling, CCITT
//! G4, no filter; the gs AutoFilter rule.
//!
//!
//! [`Encode`] is what to write (decided by the caller); [`Encoder`] takes rows one by one and
//! returns the data, `/Filter` and `/DecodeParms` ([`Encoded`]). The choice by class and the
//! replacement of an unsuitable encoder by Flate with a reason are the caller's
//! (`ifpdf-downsample`): an encoder that does not take the samples answers [`Error::Unfit`].
//!
//! - **Flate**: zlib level 6 (`flate2` with `zlib-rs`, as the `ifpdf-cos` write), PNG predictor
//!   (`/Predictor 15`), the Sub filter on every row (decision 6; gs does the same, §10.1);
//!   `/DecodeParms` holds `/Colors`, `/BitsPerComponent`, `/Columns` of the shape (ISO 32000-2
//!   §7.4.4.4, Table 8).
//! - **DCT**: ITU-T T.81 Annex K tables × `scale`/100 (`ifpdf_jpeg::encode_scaled`), the Adobe
//!   marker, the standard Huffman tables; `/ColorTransform` is not written, the marker sets it
//!   (decision 6; ISO 32000-2 §7.4.8, Table 13). Only 1, 3, 4 components, 8 and 16 bits (16 → 8 by
//!   the high byte, §10.8), sides below 65 500 (§10.10.1).
//! - **CCITT**: G4 (`/K -1`), 1 component of 1 bit, `/BlackIs1` by default (false: bit 0 is black),
//!   the end of block EOFB (ITU-T T.6 §2.4.4); the `fax` crate, the bits are written by an own
//!   writer with a limit: the output limit acts inside a row, as with the other encoders.
//! - **Plain**: no filter.

use std::io::Write as _;

use fax::{BitWriter, Bits, Color as FaxColor};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use ifpdf_model::{Dict, Name, Object};

use crate::Limits;

pub use ifpdf_jpeg::Subsampling;

/// The encoder of a rewritten image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Encode {
    Flate,
    Dct(Dct),
    Ccitt,
    Plain,
}

/// The DCT parameters (T7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Dct {
    /// The scale of the Annex K tables in percent (gs `QFactor` × 100; gs q55 is 90).
    pub scale: u16,
    /// Component sampling of components 0 and 3; the others are 1×1 in any colour space, as in gs.
    pub sampling: Subsampling,
    /// `None`: YCbCr only for RGB data ([`Shape::rgb`]), CMYK without YCCK; `Some(true)`: YCbCr for
    /// 3 components, YCCK for 4; `Some(false)`: no transform. It has no effect for gray.
    pub transform: Option<bool>,
}

/// The shape of the samples: the rows are packed as PDF data (ISO 32000-2 §8.9.5.2), 16 bits with
/// the high byte first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    /// 1, 2, 4, 8 or 16.
    pub bits: u8,
    /// Three components are RGB (DeviceRGB, CalRGB, ICC with an RGB profile): DCT writes them in
    /// YCbCr with `transform: None`.
    pub rgb: bool,
}

impl Shape {
    /// Bytes per row.
    pub fn row_bytes(&self) -> usize {
        let bits = u64::from(self.width) * u64::from(self.components) * u64::from(self.bits);
        usize::try_from(bits.div_ceil(8)).unwrap_or(usize::MAX)
    }

    /// Bits of the samples of the whole image.
    pub fn sample_bits(&self) -> u64 {
        u64::from(self.width)
            .saturating_mul(u64::from(self.height))
            .saturating_mul(u64::from(self.components))
            .saturating_mul(u64::from(self.bits))
    }
}

/// The compression result.
#[derive(Clone, Debug, PartialEq)]
pub struct Encoded {
    pub data: Vec<u8>,
    /// `/Filter`; `None` means no filter.
    pub filter: Option<Name>,
    /// `/DecodeParms`; `None` means no parameters.
    pub parms: Option<Dict>,
    /// `/BitsPerComponent` of the output (for DCT from 16 bits, 8).
    pub bits: u8,
}

/// A compression refusal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The encoder does not take such samples; the caller writes Flate and the reason.
    Unfit(String),
    /// A row of the wrong length, more or fewer rows than the height.
    Rows(String),
    /// The output is larger than `Limits::image_bytes`.
    Limit { need: u64, limit: u64 },
    /// A codec refusal.
    Codec(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unfit(text) | Error::Rows(text) | Error::Codec(text) => f.write_str(text),
            Error::Limit { need, limit } => {
                write!(f, "compression output limit: need {need}, allowed {limit}")
            }
        }
    }
}

impl std::error::Error for Error {}

/// The largest DCT side: sides from 65 500 are Flate in gs (§10.10.1), in libjpeg —
/// `JPEG_MAX_DIMENSION`.
const DCT_MAX_SIDE: u32 = 65_499;

/// The largest CCITT width: the `fax` 0.3.0 encoder computes the difference of the transition
/// positions in `i16`, which overflows beyond 32 767 samples.
const CCITT_MAX_WIDTH: u32 = 32_767;

/// Whether DCT suits the samples (§10.10.1): 1, 3, 4 components, 8 or 16 bits, sides below 65 500.
/// Otherwise the reason.
pub fn dct_fits(shape: &Shape) -> Result<(), String> {
    if !matches!(shape.components, 1 | 3 | 4) {
        return Err(format!(
            "DCT is impossible: {} components (only 1, 3, 4: ISO 32000-2 §7.4.8)",
            shape.components
        ));
    }
    if !matches!(shape.bits, 8 | 16) {
        return Err(format!(
            "DCT is impossible: {} bits per component",
            shape.bits
        ));
    }
    if shape.width > DCT_MAX_SIDE || shape.height > DCT_MAX_SIDE {
        return Err(format!(
            "DCT is impossible: {}×{}, a side of 65 500 or more",
            shape.width, shape.height
        ));
    }
    Ok(())
}

/// Whether CCITT G4 suits: 1 component of 1 bit, width up to 32 767.
pub fn ccitt_fits(shape: &Shape) -> Result<(), String> {
    if shape.components != 1 || shape.bits != 1 {
        return Err(format!(
            "CCITT only for 1 component of 1 bit, but here {} × {} bits",
            shape.components, shape.bits
        ));
    }
    if shape.width > CCITT_MAX_WIDTH {
        return Err(format!(
            "CCITT wider than {CCITT_MAX_WIDTH}: {}",
            shape.width
        ));
    }
    Ok(())
}

/// The image is written without a compression filter for any keys: not more than 160 bits of
/// samples (§10.10.1; decision 9). The output is looked at (after downsampling).
pub fn unfiltered(shape: &Shape) -> bool {
    shape.sample_bits() <= 160
}

/// Whether AutoFilter chooses at all (§10.10.1): Indexed, no (Flate); both sides of the **input,
/// before downsampling**, not more than 64, no (Flate). The sides before downsampling are
/// measured: 300×300 → 60×60 is DCT.
pub fn choosable(width: u32, height: u32, indexed: bool) -> bool {
    !indexed && (width > 64 || height > 64)
}

/// Compression of the whole image at once: the same as an [`Encoder`] with all the rows.
pub fn encode(
    encode: &Encode,
    shape: &Shape,
    data: &[u8],
    limits: &Limits,
) -> Result<Encoded, Error> {
    let mut encoder = Encoder::new(encode, shape, limits)?;
    let row = shape.row_bytes();
    if row == 0 || data.len() != row.saturating_mul(shape.height as usize) {
        return Err(Error::Rows(format!(
            "data is {} bytes, but there are {} rows of {row}",
            data.len(),
            shape.height
        )));
    }
    for line in data.chunks(row) {
        encoder.push(line)?;
    }
    encoder.finish()
}

enum Kind {
    Flate {
        zlib: ZlibEncoder<Vec<u8>>,
        /// A row with a PNG filter byte.
        line: Vec<u8>,
        /// Bytes per sample for Sub: ⌈n·b/8⌉, at least 1 (PNG §9.2).
        step: usize,
    },
    Dct {
        jpeg: ifpdf_jpeg::Encoder,
        out: Vec<u8>,
        /// A row of 8 bits from 16.
        line: Vec<u8>,
    },
    Ccitt {
        fax: fax::encoder::Encoder<Capped>,
    },
    Plain {
        out: Vec<u8>,
    },
}

/// Compression by rows from top to bottom.
pub struct Encoder {
    kind: Kind,
    shape: Shape,
    rows: u32,
    limit: u64,
}

impl Encoder {
    pub fn new(encode: &Encode, shape: &Shape, limits: &Limits) -> Result<Encoder, Error> {
        if shape.width == 0 || shape.height == 0 || shape.components == 0 {
            return Err(Error::Rows(format!(
                "empty image {}×{}×{}",
                shape.width, shape.height, shape.components
            )));
        }
        if !matches!(shape.bits, 1 | 2 | 4 | 8 | 16) {
            return Err(Error::Unfit(format!("{} bits per component", shape.bits)));
        }
        let kind = match encode {
            Encode::Flate => {
                let bits = usize::from(shape.components) * usize::from(shape.bits);
                Kind::Flate {
                    zlib: ZlibEncoder::new(Vec::new(), Compression::new(6)),
                    line: Vec::new(),
                    step: bits.div_ceil(8).max(1),
                }
            }
            Encode::Dct(dct) => {
                dct_fits(shape).map_err(Error::Unfit)?;
                let (pixels, ycc) = match shape.components {
                    1 => (ifpdf_jpeg::Pixels::Gray, None),
                    3 => (
                        ifpdf_jpeg::Pixels::Rgb,
                        Some(dct.transform.unwrap_or(shape.rgb)),
                    ),
                    _ => (
                        ifpdf_jpeg::Pixels::Cmyk,
                        Some(dct.transform.unwrap_or(false)),
                    ),
                };
                let options = ifpdf_jpeg::ScaledOptions {
                    scale: dct.scale,
                    subsampling: dct.sampling,
                    ycc,
                };
                let jpeg =
                    ifpdf_jpeg::Encoder::new_scaled(shape.width, shape.height, pixels, &options)
                        .map_err(|e| Error::Codec(format!("DCT: {e}")))?;
                Kind::Dct {
                    jpeg,
                    out: Vec::new(),
                    line: Vec::new(),
                }
            }
            Encode::Ccitt => {
                ccitt_fits(shape).map_err(Error::Unfit)?;
                Kind::Ccitt {
                    fax: fax::encoder::Encoder::new(Capped::new(limits.image_bytes)),
                }
            }
            Encode::Plain => Kind::Plain { out: Vec::new() },
        };
        Ok(Encoder {
            kind,
            shape: *shape,
            rows: 0,
            limit: limits.image_bytes,
        })
    }

    /// The next row: [`Shape::row_bytes`] bytes.
    pub fn push(&mut self, row: &[u8]) -> Result<(), Error> {
        if row.len() != self.shape.row_bytes() {
            return Err(Error::Rows(format!(
                "row is {} bytes, but {} are needed",
                row.len(),
                self.shape.row_bytes()
            )));
        }
        if self.rows >= self.shape.height {
            return Err(Error::Rows(format!(
                "more rows than the height {}",
                self.shape.height
            )));
        }
        self.rows += 1;
        let width = self.shape.width;
        let size = match &mut self.kind {
            Kind::Flate { zlib, line, step } => {
                line.clear();
                line.push(1);
                line.extend(
                    row.iter()
                        .enumerate()
                        .map(|(i, &v)| v.wrapping_sub(left(row, i, *step))),
                );
                zlib.write_all(line)
                    .map_err(|e| Error::Codec(format!("Flate: {e}")))?;
                zlib.get_ref().len()
            }
            Kind::Dct { jpeg, out, line } => {
                let data = if self.shape.bits == 16 {
                    line.clear();
                    line.extend(row.iter().step_by(2));
                    line.as_slice()
                } else {
                    row
                };
                jpeg.write_rows(data)
                    .map_err(|e| Error::Codec(format!("DCT: {e}")))?;
                out.extend_from_slice(jpeg.output());
                jpeg.consume();
                out.len()
            }
            Kind::Ccitt { fax } => {
                let pels = (0..width as usize).map(|x| {
                    let bit = row.get(x / 8).map_or(0, |b| b >> (7 - x % 8) & 1);
                    if bit == 0 {
                        FaxColor::Black
                    } else {
                        FaxColor::White
                    }
                });
                let limit = self.limit;
                fax.encode_line(pels, width)
                    .map_err(|Over(need)| Error::Limit { need, limit })?;
                // The limit was already checked by the bit writer, byte by byte.
                0
            }
            Kind::Plain { out } => {
                out.extend_from_slice(row);
                out.len()
            }
        };
        self.check(size)
    }

    fn check(&self, size: usize) -> Result<(), Error> {
        let need = size as u64;
        if need > self.limit {
            return Err(Error::Limit {
                need,
                limit: self.limit,
            });
        }
        Ok(())
    }

    /// The end: all the rows are supplied.
    pub fn finish(self) -> Result<Encoded, Error> {
        if self.rows != self.shape.height {
            return Err(Error::Rows(format!(
                "rows supplied: {} of {}",
                self.rows, self.shape.height
            )));
        }
        let shape = self.shape;
        let int = |v: u32| Object::Int(i64::from(v));
        let encoded = match self.kind {
            Kind::Flate { zlib, .. } => {
                let data = zlib
                    .finish()
                    .map_err(|e| Error::Codec(format!("Flate: {e}")))?;
                Encoded {
                    data,
                    filter: Some(Name::new("FlateDecode")),
                    parms: Some(dict([
                        ("Predictor", Object::Int(15)),
                        ("Colors", int(u32::from(shape.components))),
                        ("BitsPerComponent", int(u32::from(shape.bits))),
                        ("Columns", int(shape.width)),
                    ])),
                    bits: shape.bits,
                }
            }
            Kind::Dct {
                mut jpeg, mut out, ..
            } => {
                jpeg.finish()
                    .map_err(|e| Error::Codec(format!("DCT: {e}")))?;
                out.extend_from_slice(jpeg.output());
                Encoded {
                    data: out,
                    filter: Some(Name::new("DCTDecode")),
                    parms: None,
                    bits: 8,
                }
            }
            Kind::Ccitt { fax } => {
                let limit = self.limit;
                let over = |Over(need)| Error::Limit { need, limit };
                Encoded {
                    data: fax.finish().and_then(Capped::finish).map_err(over)?,
                    filter: Some(Name::new("CCITTFaxDecode")),
                    parms: Some(dict([
                        ("K", Object::Int(-1)),
                        ("Columns", int(shape.width)),
                        ("Rows", int(shape.height)),
                    ])),
                    bits: 1,
                }
            }
            Kind::Plain { out } => Encoded {
                data: out,
                filter: None,
                parms: None,
                bits: shape.bits,
            },
        };
        let need = encoded.data.len() as u64;
        if need > self.limit {
            return Err(Error::Limit {
                need,
                limit: self.limit,
            });
        }
        Ok(encoded)
    }
}

/// The CCITT output exceeded the limit: the needed length, bytes.
struct Over(u64);

/// The CCITT bit writer: accumulates bits into bytes, as `fax::VecWriter` (the most significant bit
/// first), but refuses [`Over`] as soon as the output exceeds the `image_bytes` limit. The buffer
/// grows no further than the limit, so the output memory is no more than the limit and a byte.
struct Capped {
    data: Vec<u8>,
    /// The bits not yet assembled into a byte are the high bits of the word.
    partial: u32,
    /// How many of them (0…7 between calls).
    len: u8,
    limit: u64,
}

impl Capped {
    fn new(limit: u64) -> Capped {
        Capped {
            data: Vec::new(),
            partial: 0,
            len: 0,
            limit,
        }
    }

    fn byte(&mut self, byte: u8) -> Result<(), Over> {
        let len = self.data.len() as u64;
        if len >= self.limit {
            return Err(Over(len + 1));
        }
        if self.data.len() == self.data.capacity() {
            // Doubling, but no further than the limit.
            let room = usize::try_from(self.limit - len).unwrap_or(usize::MAX);
            self.data
                .reserve_exact(self.data.capacity().max(64).min(room));
        }
        self.data.push(byte);
        Ok(())
    }

    /// Zero padding to a byte; the result.
    fn finish(mut self) -> Result<Vec<u8>, Over> {
        if self.len > 0 {
            self.byte((self.partial >> 24) as u8)?;
        }
        Ok(self.data)
    }
}

impl BitWriter for Capped {
    type Error = Over;

    fn write(&mut self, bits: Bits) -> Result<(), Over> {
        // `fax` codes are no longer than 16 bits, `len` < 8: the shift is at least 8.
        self.partial |= u32::from(bits.data) << (32 - u32::from(self.len) - u32::from(bits.len));
        self.len += bits.len;
        while self.len >= 8 {
            self.byte((self.partial >> 24) as u8)?;
            self.partial <<= 8;
            self.len -= 8;
        }
        Ok(())
    }
}

/// The byte to the left by `step` (PNG Sub); for the first `step` bytes — 0.
fn left(row: &[u8], i: usize, step: usize) -> u8 {
    i.checked_sub(step)
        .and_then(|j| row.get(j))
        .copied()
        .unwrap_or(0)
}

fn dict<const N: usize>(pairs: [(&str, Object); N]) -> Dict {
    let mut out = Dict::default();
    for (key, value) in pairs {
        out.insert(Name::new(key), value);
    }
    out
}

/// The AutoFilter estimator's estimate (§10.10.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Verdict {
    Photo,
    Graphics,
    Undecided,
}

/// The gs AutoFilter estimator (§10.10.3): the row differences of the source image, before
/// downsampling. The rows are supplied as samples by [`Estimator::push`]; the stream is cut into
/// rows of L₀ = W·n bytes, row r starts at byte r·L (L is L₀ rounded up to a multiple of 4), the
/// last whole row is not counted. For 1, 2, 4 bits the estimator row is the same W·n samples, and
/// the gap between rows is counted by the packed row.
///
pub struct Estimator {
    width: usize,
    components: usize,
    /// L₀.
    row: usize,
    /// L for 8 and 16 bits; for 1, 2, 4, [`Estimator::stride`].
    stride: usize,
    /// The stream bytes from the start of the next estimator row.
    pending: Vec<u8>,
    /// How many more stream bytes to skip before the start of the next row.
    skip: usize,
    /// A whole row not yet counted: it is counted if another follows it.
    held: Option<Vec<u8>>,
    up: u64,
    down: u64,
    slopes: u64,
    verdict: Option<Verdict>,
}

impl Estimator {
    pub fn new(width: u32, components: u8) -> Estimator {
        let width = width as usize;
        let components = usize::from(components);
        let row = width.saturating_mul(components);
        Estimator {
            width,
            components,
            row,
            stride: row.div_ceil(4).saturating_mul(4),
            pending: Vec::new(),
            skip: 0,
            held: None,
            up: 0,
            down: 0,
            slopes: 0,
            verdict: None,
        }
    }

    /// The estimator row step in samples. For 8 and 16 bits it is L. For 1, 2, 4 bits: the packed
    /// row is L₀ = ⌈W·n·b/8⌉ bytes, L is L₀ up to a multiple of 4, the step is W·n + (L − L₀)·8/b
    /// samples: the estimator row is W·n samples, the gap is the word tail of the packed row. Gray
    /// 2 and 4 bits with downsampling ×2 and `-dGrayImageDepth=8`: the filter choice is as gs in
    /// 240 cases of 240 (a step by samples, as for 8 bits, gives 239 of 240); n > 1 is by the same
    /// formula, not measured.
    fn stride(&self, bits: u8) -> usize {
        match bits {
            1 | 2 | 4 => {
                let b = usize::from(bits);
                let packed = self.row.saturating_mul(b).div_ceil(8);
                let padded = packed.div_ceil(4).saturating_mul(4);
                self.row.saturating_add((padded - packed) * 8 / b)
            }
            _ => self.stride,
        }
    }

    /// A row of the source image: packed samples of `bits` bits. The estimator sees a byte per
    /// sample: for 16 bits the high one, for 1, 2, 4 the sample shifted left to 8 bits (§10.10.3);
    /// the row step for 1, 2, 4 bits is by the packed row (`stride`).
    pub fn push(&mut self, row: &[u8], bits: u8) {
        if self.row == 0 {
            return;
        }
        let samples = self.row;
        let stride = self.stride(bits);
        let mut bytes: Vec<u8> = match bits {
            8 => row.iter().take(samples).copied().collect(),
            16 => row.iter().step_by(2).take(samples).copied().collect(),
            1 | 2 | 4 => {
                let per = 8 / usize::from(bits);
                let mask = (1u8 << bits) - 1;
                (0..samples)
                    .map(|i| {
                        let byte = row.get(i / per).copied().unwrap_or(0);
                        let shift = 8 - usize::from(bits) * (i % per + 1);
                        ((byte >> shift) & mask) << (8 - bits)
                    })
                    .collect()
            }
            _ => return,
        };
        bytes.resize(samples, 0);
        let mut input = bytes.as_slice();
        let dropped = self.skip.min(input.len());
        self.skip -= dropped;
        input = input.get(dropped..).unwrap_or(&[]);
        self.pending.extend_from_slice(input);
        while self.pending.len() >= self.row {
            let line: Vec<u8> = self.pending.get(..self.row).unwrap_or(&[]).to_vec();
            if let Some(previous) = self.held.replace(line) {
                self.line(&previous);
            }
            let take = stride.min(self.pending.len());
            self.pending.drain(..take);
            self.skip = stride - take;
        }
    }

    /// The differences of one estimator row by components.
    fn line(&mut self, line: &[u8]) {
        if self.width < 3 {
            return;
        }
        for k in 0..self.components {
            let seq: Vec<u8> = line
                .iter()
                .skip(k)
                .step_by(self.components)
                .copied()
                .collect();
            let (count, up, down, slopes) = sequence(&seq);
            if count >= 1 && count <= (self.width / 6) as u64 {
                self.up += up;
                self.down += down;
                self.slopes += slopes;
                let p = self.up.min(self.down);
                let g = self.slopes;
                if g >= 10_000 && g > p / 6 {
                    self.verdict = Some(Verdict::Photo);
                } else if p >= 100_000 && p / 5000 >= g {
                    self.verdict = Some(Verdict::Graphics);
                }
            }
        }
    }

    /// The estimate over the counted rows (§10.10.3, 'Estimate').
    pub fn verdict(&self) -> Verdict {
        if let Some(verdict) = self.verdict {
            return verdict;
        }
        let p = self.up.min(self.down);
        let g = self.slopes;
        if g > p / 12 {
            Verdict::Photo
        } else if p > 0 && p / 5000 >= g {
            Verdict::Graphics
        } else {
            Verdict::Undecided
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    None,
    Up,
    Down,
}

/// Swings of a sequence: (their count c, Σ widths of peaks, Σ widths of valleys, Σ slopes).
fn sequence(p: &[u8]) -> (u64, u64, u64, u64) {
    let w = p.len();
    let Some(&first) = p.first() else {
        return (0, 0, 0, 0);
    };
    let (mut count, mut up, mut down, mut slopes) = (0u64, 0u64, 0u64, 0u64);
    let mut direction = Direction::None;
    let mut e = i32::from(first);
    let mut s = 0usize;
    for (i, &value) in p.iter().enumerate().skip(1) {
        let v = i32::from(value);
        let turn = match direction {
            Direction::None => {
                if v != e {
                    direction = if v > e {
                        Direction::Up
                    } else {
                        Direction::Down
                    };
                    s = i - 1;
                    e = v;
                } else {
                    s = s.max(i.saturating_sub(10));
                }
                None
            }
            Direction::Up => {
                if v > e {
                    e = v;
                    None
                } else if v == e {
                    s = s.max(i.saturating_sub(10));
                    None
                } else if v < e - 16 {
                    Some(Direction::Up)
                } else {
                    None
                }
            }
            Direction::Down => {
                if v < e {
                    e = v;
                    None
                } else if v == e {
                    s = s.max(i.saturating_sub(10));
                    None
                } else if v > e + 16 {
                    Some(Direction::Down)
                } else {
                    None
                }
            }
        };
        let Some(kind) = turn else {
            continue;
        };
        // j — the last index from (s, i − 1] where the sample is below e − 16 (for a valley — above
        // e + 16); none — s.
        let far = |q: u8| {
            let q = i32::from(q);
            if kind == Direction::Up {
                q < e - 16
            } else {
                q > e + 16
            }
        };
        let j = (s + 1..i)
            .rev()
            .find(|&j| p.get(j).is_some_and(|&q| far(q)))
            .unwrap_or(s);
        if j > 0 && i < w - 1 {
            if kind == Direction::Up {
                up += (i - j) as u64;
            } else {
                down += (i - j) as u64;
            }
        }
        if j - s > 3 {
            slopes += (j - s) as u64;
        }
        count += 1;
        direction = Direction::None;
        s = i;
    }
    (count, up, down, slopes)
}

/// The AutoFilter decision (§10.10.4, at the end; a decision in the middle of the stream is not
/// repeated: decision 10): `true` is DCT. `dct` is the DCT length, or `None` if it is impossible or
/// failed; `flate` is the Flate length.
pub fn auto(verdict: Verdict, flate: u64, dct: Option<u64>) -> bool {
    let Some(dct) = dct else {
        return false;
    };
    if flate <= dct {
        return false;
    }
    match verdict {
        Verdict::Photo => true,
        Verdict::Graphics => false,
        Verdict::Undecided => flate > 1_048_576 && dct > 0 && dct < flate / 3,
    }
}
