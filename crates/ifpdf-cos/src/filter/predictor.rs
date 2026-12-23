//! Flate and LZW predictors (ISO 32000-1, §7.4.4.4, Table 10) as a streaming adapter on the output
//! of the last link of the chain: holds one previous row and passes rows on as decompression goes.
//!
//!
//! - TIFF 2: a difference by components modulo 2^BPC (1, 2, 4, 8, 16; for 16 the high byte first).
//! - PNG 10–15: a row opens with a tag byte 0–4, it decides the filter, not the number
//!   `/Predictor`; a tag of 5 or more is an error after the rows already passed.
//! - An incomplete last row is not passed, unless the switch of [`super::Work::set_tail`] is on:
//!   then its bytes are passed, decoded over the bytes present (PNG: byte by byte with the row's
//!   tag and the usual neighbours; TIFF: the whole samples of the bytes present), with the warning
//!   `pdf.gs_repair`. A tail of the PNG tag alone passes nothing.
//!

use crate::error::{Error, Warning, limit, malformed};

/// The error of a PNG row whose algorithm tag is 5 or greater (ISO 32000-2 7.4.4.4, Table 10;
/// RFC 2083 6: tags 0 to 4); [`super::Work::fault`] tells it by this message.
pub(super) const TAG_5: &str = "PNG predictor algorithm tag is 5 or greater";

/// Predictor kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PredictorKind {
    Tiff,
    Png,
}

/// The checked predictor parameters of one filter (`/DecodeParms`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Predictor {
    pub kind: PredictorKind,
    pub colors: u32,
    pub bits: u32,
    pub columns: u32,
}

/// The largest `/Colors` that gs 10.08.0 accepts: TIFF 60, PNG 256.
///
pub const MAX_COLORS_TIFF: u32 = 60;
pub const MAX_COLORS_PNG: u32 = 256;

impl Predictor {
    /// Parameters by `/Predictor` (2 or 10–15), `/Colors`, `/BitsPerComponent`, `/Columns`; invalid
    /// ones — an error on creation, like `rangecheck` in gs.
    pub fn new(predictor: i64, colors: i64, bits: i64, columns: i64) -> Result<Self, Error> {
        let kind = match predictor {
            2 => PredictorKind::Tiff,
            10..=15 => PredictorKind::Png,
            _ => return Err(malformed("invalid /Predictor")),
        };
        let max = match kind {
            PredictorKind::Tiff => MAX_COLORS_TIFF,
            PredictorKind::Png => MAX_COLORS_PNG,
        };
        if !(1..=i64::from(max)).contains(&colors) {
            return Err(malformed("predictor /Colors outside 1…limit"));
        }
        if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
            return Err(malformed(
                "predictor /BitsPerComponent is not 1, 2, 4, 8, 16",
            ));
        }
        let columns = u32::try_from(columns)
            .ok()
            .filter(|&c| c >= 1)
            .ok_or_else(|| malformed("predictor /Columns is less than 1"))?;
        Ok(Self {
            kind,
            colors: colors as u32,
            bits: bits as u32,
            columns,
        })
    }

    /// The length of a data row without the tag: ⌈Colors·BPC·Columns/8⌉.
    pub fn row_bytes(&self) -> u64 {
        (u64::from(self.colors) * u64::from(self.bits) * u64::from(self.columns)).div_ceil(8)
    }

    /// The PNG left neighbour: ⌈Colors·BPC/8⌉ bytes.
    fn pixel_bytes(&self) -> usize {
        (self.colors as usize * self.bits as usize).div_ceil(8)
    }
}

/// The adapter: accumulates a row, restores it and passes it on.
pub(super) struct Unpredict {
    predictor: Predictor,
    /// An input row: for PNG — the tag and the data.
    row: Vec<u8>,
    filled: usize,
    previous: Vec<u8>,
    /// A new PNG row before the exchange with `previous`.
    current: Vec<u8>,
    /// A row error: nothing is passed on after it.
    pub(super) error: Option<Error>,
}

impl Unpredict {
    /// A row longer than `budget` — a refusal before allocation.
    pub(super) fn new(predictor: Predictor, budget: usize) -> Result<Self, Error> {
        let data = predictor.row_bytes();
        let input = data + u64::from(predictor.kind == PredictorKind::Png);
        if input > budget as u64 || usize::try_from(input).is_err() {
            return Err(limit(
                "predictor row exceeds the stream decompression budget",
            ));
        }
        Ok(Self {
            predictor,
            row: vec![0; input as usize],
            filled: 0,
            previous: vec![0; data as usize],
            current: vec![0; data as usize],
            error: None,
        })
    }

    /// A predictor that restarts at a row boundary: PNG with `prior` as the row reconstructed
    /// before it (empty: zeros, the data start; RFC 2083 §6), TIFF 2 with nothing (its
    /// differences restart at each row).
    pub(super) fn resume(predictor: Predictor, prior: &[u8]) -> Result<Self, Error> {
        let mut unpredict = Self::new(predictor, usize::MAX)?;
        if let Some(previous) = unpredict.previous.get_mut(..prior.len()) {
            previous.copy_from_slice(prior);
        }
        Ok(unpredict)
    }

    /// The last reconstructed row: at a row boundary, the row a PNG row after it reads.
    pub(super) fn prior(&self) -> &[u8] {
        &self.previous
    }

    pub(super) fn push(&mut self, mut block: &[u8], append: &mut impl FnMut(&[u8])) {
        while !block.is_empty() && self.error.is_none() {
            let want = self.row.len() - self.filled;
            let take = want.min(block.len());
            let (head, tail) = block.split_at(take);
            if let Some(dst) = self.row.get_mut(self.filled..self.filled + take) {
                dst.copy_from_slice(head);
            }
            self.filled += take;
            block = tail;
            if self.filled == self.row.len() {
                self.filled = 0;
                match self.predictor.kind {
                    PredictorKind::Tiff => self.tiff(usize::MAX),
                    PredictorKind::Png => {
                        if let Err(error) = self.png(self.current.len()) {
                            self.error = Some(error);
                            return;
                        }
                    }
                }
                append(&self.previous);
            }
        }
    }

    /// The incomplete last row, at the end of the input (the switch of [`super::Work::set_tail`]):
    /// its decoded bytes go to `append` and the answer is the warning `pdf.gs_repair`; nothing
    /// present (or the PNG tag alone, or one byte of a 16-bit TIFF sample) passes nothing. A PNG
    /// tag of 5 or more is the error it is for a whole row.
    pub(super) fn tail(
        &mut self,
        append: &mut impl FnMut(&[u8]),
    ) -> Result<Option<Warning>, Error> {
        let filled = std::mem::take(&mut self.filled);
        let bytes = match self.predictor.kind {
            PredictorKind::Png => {
                let bytes = filled.saturating_sub(1);
                if bytes == 0 {
                    return Ok(None);
                }
                self.png(bytes)?;
                bytes
            }
            PredictorKind::Tiff => {
                let bytes = if self.predictor.bits == 16 {
                    filled - filled % 2
                } else {
                    filled
                };
                if bytes == 0 {
                    return Ok(None);
                }
                let samples = bytes * 8 / self.predictor.bits as usize;
                self.tiff(samples);
                bytes
            }
        };
        append(self.previous.get(..bytes).unwrap_or_default());
        Ok(Some(Warning::new(
            "pdf.gs_repair",
            format!(
                "incomplete last predictor row: {bytes} of {} bytes passed",
                self.previous.len()
            ),
        )))
    }

    /// TIFF 2: the first `samples` samples of the row are restored in `previous` (a whole row: all
    /// of them).
    fn tiff(&mut self, samples: usize) {
        let p = self.predictor;
        let row = &self.row;
        let out = &mut self.previous;
        let colors = p.colors as usize;
        match p.bits {
            8 => {
                for i in 0..samples.min(out.len()) {
                    let left = if i >= colors {
                        out.get(i - colors).copied().unwrap_or(0)
                    } else {
                        0
                    };
                    if let (Some(o), Some(r)) = (out.get_mut(i), row.get(i)) {
                        *o = r.wrapping_add(left);
                    }
                }
            }
            16 => {
                for s in 0..samples.min(out.len() / 2) {
                    let cur = read16(row, s);
                    let left = if s >= colors {
                        read16(out, s - colors)
                    } else {
                        0
                    };
                    write16(out, s, cur.wrapping_add(left));
                }
            }
            bits => {
                let samples = samples.min(colors * p.columns as usize);
                let mask = (1u32 << bits) - 1;
                out.fill(0);
                for s in 0..samples {
                    let cur = read_bits(row, s, bits);
                    let left = if s >= colors {
                        read_bits(out, s - colors, bits)
                    } else {
                        0
                    };
                    write_bits(out, s, bits, (cur + left) & mask);
                }
            }
        }
    }

    /// PNG: the row tag decides the filter (RFC 2083, §6). The first `bytes` bytes of the new row
    /// (a whole row: all of them) are written to `current` by the previous `previous`, then they
    /// are swapped.
    fn png(&mut self, bytes: usize) -> Result<(), Error> {
        let bpp = self.predictor.pixel_bytes();
        let (tag, data) = self
            .row
            .split_first()
            .ok_or_else(|| malformed("empty PNG predictor row"))?;
        let up = &self.previous;
        let out = &mut self.current;
        for i in 0..bytes.min(out.len()) {
            let x = at(data, i);
            let b = at(up, i);
            let (a, c) = if i >= bpp {
                (at(out, i - bpp), at(up, i - bpp))
            } else {
                (0, 0)
            };
            let value = match tag {
                0 => x,
                1 => x.wrapping_add(a),
                2 => x.wrapping_add(b),
                3 => x.wrapping_add(((u16::from(a) + u16::from(b)) / 2) as u8),
                4 => x.wrapping_add(paeth(a, b, c)),
                _ => return Err(malformed(TAG_5)),
            };
            set(out, i, value);
        }
        if out.is_empty() && *tag > 4 {
            return Err(malformed(TAG_5));
        }
        std::mem::swap(&mut self.previous, &mut self.current);
        Ok(())
    }
}

/// Paeth (RFC 2083, §6.6).
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let pa = (p - i16::from(a)).abs();
    let pb = (p - i16::from(b)).abs();
    let pc = (p - i16::from(c)).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn at(b: &[u8], i: usize) -> u8 {
    b.get(i).copied().unwrap_or(0)
}

fn set(b: &mut [u8], i: usize, v: u8) {
    if let Some(x) = b.get_mut(i) {
        *x = v;
    }
}

fn read16(b: &[u8], s: usize) -> u16 {
    u16::from_be_bytes([at(b, 2 * s), at(b, 2 * s + 1)])
}

fn write16(b: &mut [u8], s: usize, v: u16) {
    let [hi, lo] = v.to_be_bytes();
    set(b, 2 * s, hi);
    set(b, 2 * s + 1, lo);
}

fn read_bits(b: &[u8], s: usize, bits: u32) -> u32 {
    let bit = s * bits as usize;
    let byte = at(b, bit / 8) as u32;
    let shift = 8 - bits - (bit % 8) as u32;
    (byte >> shift) & ((1 << bits) - 1)
}

fn write_bits(b: &mut [u8], s: usize, bits: u32, v: u32) {
    let bit = s * bits as usize;
    let shift = 8 - bits - (bit % 8) as u32;
    if let Some(x) = b.get_mut(bit / 8) {
        *x |= (v << shift) as u8;
    }
}
