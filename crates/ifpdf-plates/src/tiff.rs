//! TIFF 6.0 (Adobe, 1992; https://www.itu.int/itudoc/itu-t/com16/tiff-fx/docs/tiff6.pdf): `II`, one
//! IFD after the strips. Tags in ascending order: 256, 257, 258, 259, 262, 273, 277, 278, 279, 282,
//! 283, 284, 296, the composite also 332 and, if a profile is given, 34675 — the whole ICC profile,
//! type 7 UNDEFINED (ICC.1:2010, Annex B.3, Table B.1). The IFD and values outside an entry — at an
//! even offset; after a strip of odd length — a filler byte (p. 13, 15). `Software`, `DateTime`,
//! `Predictor`, `SubfileType`, `PageNumber` are not written. `RowsPerStrip` = max(1, ⌊65,536 / row
//! bytes⌋). 16 bit — little-endian.
//!
//! BigTIFF — if the worst-case size estimate ([`worst_size`]) is larger than 2³² − 1: the header
//! `II`, 43, 8, 0 and a 64-bit IFD offset; the IFD — a 64-bit entry count, entries of 20 bytes
//! (tag, type, a 64-bit count, 8 bytes of value or offset), a 64-bit offset of the next IFD; strip
//! offsets and lengths are LONG8 (16). The source is the BigTIFF description of libtiff:
//! <http://www.simplesystems.org/libtiff/bigtiffdesign.html>. A value up to 8 bytes is in the
//! entry. The choice is by the estimate, not by the fact, — it is deterministic.
//!
//! The file is written as a stream into `Write + Seek`: the header, the strips in order, the IFD;
//! the IFD offset is patched in the header at the end. The strips are compressed by
//! [`crate::page`], here is the layout.

use std::io::{Seek, Write};
use std::sync::Arc;

use crate::buf::Capped;
use crate::error::Error;
use crate::lzw::Lzw;
use crate::out::{Budget, Out};
use crate::page::{FileContent, FileFormat, FileSpec, PageWriter, PlateSpec};
use crate::size::{TIFF_MAX, rows_per_strip, worst_size};
use crate::{Bits, Equivalent, Format, Ink, TiffCompression};

const SHORT: u16 = 3;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;
const UNDEFINED: u16 = 7;
/// The ICC profile tag (ICC.1:2010, Annex B.3).
const ICC_TAG: u16 = 34675;
const LONG8: u16 = 16;

/// Gray plate: 262 = 1 (`BlackIsZero`), the file holds 255 − v or 65535 − v.
pub fn tiff_gray(
    w: u32,
    h: u32,
    ink: Ink<'_>,
    ppi: u32,
    compression: TiffCompression,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    ink.check(w, h)?;
    let spec = PlateSpec {
        bits: ink.bits(),
        equivalent: None,
    };
    one_file(
        w,
        h,
        ppi,
        vec![spec],
        &[ink],
        FileSpec::new(
            FileContent::Plate(0),
            FileFormat::Tiff(compression),
            Capped::new(cap),
        ),
        cap,
    )
}

/// CMYK composite 8 bits (262 = 5, 332 = 1): K_c = min(255, ⌊Σ vᵢ·eᵢ,c / 32760⌋) over the plates
/// `plates`, row by row, without a full CMYK buffer. The plates are `U8` or empty.
pub fn tiff_composite(
    w: u32,
    h: u32,
    plates: &[(Ink<'_>, Equivalent)],
    ppi: u32,
    compression: TiffCompression,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let mut specs = Vec::with_capacity(plates.len());
    let mut inks = Vec::with_capacity(plates.len());
    for (ink, equivalent) in plates {
        ink.check(w, h)?;
        if ink.bits() != Bits::Eight {
            return Err(Error::Usage("composite is 8 bits only".into()));
        }
        specs.push(PlateSpec {
            bits: Bits::Eight,
            equivalent: Some(*equivalent),
        });
        inks.push(*ink);
    }
    one_file(
        w,
        h,
        ppi,
        specs,
        &inks,
        FileSpec::new(
            FileContent::Composite,
            FileFormat::Tiff(compression),
            Capped::new(cap),
        ),
        cap,
    )
}

/// Samples of a flat image [`tiff_image`]: gray (262 = 1 `BlackIsZero`, 277 = 1) or RGB (262 = 2,
/// 277 = 3), 8 bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TiffSamples {
    /// Brightness, 255 is white.
    Gray,
    /// R, G, B per pixel.
    Rgb,
}

/// A flat 8-bit image: the samples `data` as is, rows top to bottom, `w × h × (1 or 3)` bytes,
/// without 332. The layout, bands, LZW and BigTIFF are as for plates and the composite; the profile
/// `icc` goes in tag 34675. The file cap is `cap`. The same as [`tiff_image_at`] with `ppi` on both
/// axes.
#[allow(clippy::too_many_arguments)]
pub fn tiff_image(
    w: u32,
    h: u32,
    samples: TiffSamples,
    data: &[u8],
    ppi: u32,
    compression: TiffCompression,
    icc: Option<&[u8]>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let resolution = [f64::from(ppi); 2];
    tiff_image_at(w, h, samples, data, resolution, compression, icc, cap)
}

/// [`tiff_image`] with a resolution per axis (rx, ry) in ppi, fractional: tags 282 and 283
/// as the CMYK files write them, r to 1/1000; for an integer r the bytes are those of
/// [`tiff_image`]. Each axis is finite and at least 1.
#[allow(clippy::too_many_arguments)]
pub fn tiff_image_at(
    w: u32,
    h: u32,
    samples: TiffSamples,
    data: &[u8],
    resolution: [f64; 2],
    compression: TiffCompression,
    icc: Option<&[u8]>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let (samples, photometric) = match samples {
        TiffSamples::Gray => (1u16, 1u16),
        TiffSamples::Rgb => (3, 2),
    };
    let layout = Layout {
        w,
        h,
        samples,
        bits: Bits::Eight,
        photometric,
        compression,
        ppi: resolution,
        inkset: false,
        one_bit: None,
    };
    let row_bytes = layout.row_bytes();
    let need = (row_bytes as u64).saturating_mul(u64::from(h));
    if data.len() as u64 != need {
        return Err(Error::Usage(format!(
            "samples {}, need {w} × {h} × {samples} = {need}",
            data.len()
        )));
    }
    let mut out = Out::new(Capped::new(cap), Budget::new(cap));
    let mut file = TiffFile::start(layout, icc.map(Arc::from), false, &mut out)?;
    let mut lzw = None;
    let rps = file.rps();
    for strip in 0..file.strips() {
        let first = strip * rps * row_bytes;
        let end = ((strip + 1) * rps * row_bytes).min(data.len());
        let mut encoder = Strip::begin(compression, &mut lzw)?;
        for row in data.get(first..end).unwrap_or_default().chunks(row_bytes) {
            encoder.row(row)?;
        }
        let bytes = encoder.finish()?;
        file.strip(&mut out, &bytes)?;
    }
    file.finish(&mut out)?;
    let (buf, _) = out.finish()?;
    Ok(buf.into_vec())
}

/// One page file `file` whole into a buffer with the ceiling `cap`, one thread.
pub(crate) fn one_file(
    w: u32,
    h: u32,
    ppi: u32,
    specs: Vec<PlateSpec>,
    inks: &[Ink<'_>],
    file: FileSpec<Capped>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let mut page = PageWriter::new(w, h, ppi, specs, vec![file], 1, cap)?;
    page.rows(0, h, inks)?;
    let mut files = page.finish()?;
    match files.pop() {
        Some((buf, _)) => Ok(buf.into_vec()),
        None => Err(Error::Codec("no file".into())),
    }
}

/// The layout of a TIFF file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub w: u32,
    pub h: u32,
    pub samples: u16,
    pub bits: Bits,
    pub photometric: u16,
    pub compression: TiffCompression,
    /// The resolution by axes (rx, ry), ppi.
    pub ppi: [f64; 2],
    pub inkset: bool,
    /// 1-bit samples: the Compression tag value, which replaces `bits` and `compression`;
    /// rows are `w × samples` bits padded to a byte. The caller chooses BigTIFF
    /// (`force_big`).
    pub one_bit: Option<u16>,
}

impl Layout {
    pub(crate) fn row_bytes(&self) -> usize {
        if self.one_bit.is_some() {
            return (self.w as usize * usize::from(self.samples)).div_ceil(8);
        }
        self.w as usize * usize::from(self.samples) * usize::from(self.bits.bytes())
    }

    /// The worst-case size estimate with `extra` bytes outside the strips (ICC profile) is larger
    /// than 2³² − 1 — BigTIFF.
    pub(crate) fn big(&self, extra: u64) -> bool {
        if self.one_bit.is_some() {
            return false;
        }
        let samples = u8::try_from(self.samples).unwrap_or(u8::MAX);
        worst_size(
            Format::Tiff(self.compression),
            self.w,
            self.h,
            self.bits,
            samples,
        )
        .saturating_add(extra)
            > TIFF_MAX
    }
}

/// The value of an IFD entry: in the entry itself (up to 4 bytes, for BigTIFF up to 8) or outside
/// it.
enum Value {
    Inline(Vec<u8>),
    Data(Vec<u8>),
}

impl Value {
    /// By bytes and the capacity of an entry.
    fn of(bytes: Vec<u8>, room: usize) -> Value {
        if bytes.len() <= room {
            Value::Inline(bytes)
        } else {
            Value::Data(bytes)
        }
    }
}

fn shorts(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn longs(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn long8s(values: &[u64]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// XResolution, YResolution: by TIFF 6.0 (section 8) — a number of pixels per ResolutionUnit, so a
/// fractional r is an irreducible fraction round(r·1000)/1000 (100.7 → 1007/10, 100.5 → 201/2), an
/// integer — r/1. gs writes trunc(r)/1 (a deliberate difference).
///
fn rational(r: f64) -> Result<Vec<u8>, Error> {
    let (numerator, denominator) = ratio(r)?;
    let mut data = numerator.to_le_bytes().to_vec();
    data.extend_from_slice(&denominator.to_le_bytes());
    Ok(data)
}

/// The fraction of the resolution r: an integer — (r, 1), otherwise round(r·1000)/1000 without a
/// common divisor.
pub(crate) fn ratio(r: f64) -> Result<(u32, u32), Error> {
    let too_big = || Error::Usage(format!("resolution {r} does not fit in RATIONAL"));
    if r.fract() == 0.0 {
        return (r >= 1.0 && r <= f64::from(u32::MAX))
            .then_some((r as u32, 1))
            .ok_or_else(too_big);
    }
    let n = (r * 1000.0).round();
    if !(n >= 1.0 && n <= f64::from(u32::MAX)) {
        return Err(too_big());
    }
    let (mut a, mut b) = (n as u64, 1000u64);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Ok(((n as u64 / a) as u32, (1000 / a) as u32))
}

/// Bytes to the next 8-byte boundary after `at`.
fn gap8(at: u64) -> u64 {
    (8 - at % 8) % 8
}

/// `n` zeros, `n` < 8.
fn zeros(n: u64) -> &'static [u8] {
    const ZEROS: [u8; 8] = [0; 8];
    ZEROS.get(..n as usize).unwrap_or(&[])
}

fn offset(at: u64) -> Result<u32, Error> {
    u32::try_from(at).map_err(|_| Error::Size {
        what: "TIFF",
        need: at,
        limit: TIFF_MAX,
    })
}

/// A TIFF file being written: the layout, the strips in order, then the IFD.
pub(crate) struct TiffFile {
    layout: Layout,
    /// The ICC profile by tag 34675 (composite `tiff32nc`).
    icc: Option<Arc<[u8]>>,
    big: bool,
    rps: usize,
    strips: usize,
    offsets: Vec<u64>,
    counts: Vec<u64>,
}

impl TiffFile {
    /// The size check and the header in `out`.
    pub(crate) fn start<W: Write + Seek>(
        layout: Layout,
        icc: Option<Arc<[u8]>>,
        force_big: bool,
        out: &mut Out<W>,
    ) -> Result<TiffFile, Error> {
        if layout.w == 0 || layout.h == 0 {
            return Err(Error::Usage(format!("size {} × {}", layout.w, layout.h)));
        }
        crate::page::check_resolution(layout.ppi)?;
        let extra = icc.as_ref().map_or(0, |icc| icc.len() as u64);
        let big = force_big || layout.big(extra);
        let row_bytes = layout.row_bytes();
        let rps = rows_per_strip(row_bytes as u64, layout.h) as usize;
        let strips = (layout.h as usize).div_ceil(rps);
        if big {
            out.write(b"II\x2b\x00\x08\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00")?;
        } else {
            out.write(b"II\x2a\x00\x00\x00\x00\x00")?;
        }
        Ok(TiffFile {
            layout,
            icc,
            big,
            rps,
            strips,
            offsets: Vec::new(),
            counts: Vec::new(),
        })
    }

    /// Rows per strip.
    pub(crate) fn rps(&self) -> usize {
        self.rps
    }

    /// Strips written.
    pub(crate) fn done(&self) -> usize {
        self.offsets.len()
    }

    /// Strips in all.
    pub(crate) fn strips(&self) -> usize {
        self.strips
    }

    pub(crate) fn compression(&self) -> TiffCompression {
        self.layout.compression
    }

    /// The next strip: bytes (compressed or raw) and a filler byte after an odd one.
    pub(crate) fn strip<W: Write + Seek>(
        &mut self,
        out: &mut Out<W>,
        data: &[u8],
    ) -> Result<(), Error> {
        if self.done() >= self.strips {
            return Err(Error::Usage("more bands than rows".into()));
        }
        let start = out.len();
        let count = data.len() as u64;
        if !self.big {
            offset(start)?;
            offset(count)?;
        }
        out.write(data)?;
        if count % 2 == 1 {
            out.write(&[0])?;
        }
        self.offsets.push(start);
        self.counts.push(count);
        Ok(())
    }

    /// The IFD and its values after the strips; the IFD offset goes into the header.
    pub(crate) fn finish<W: Write + Seek>(&self, out: &mut Out<W>) -> Result<(), Error> {
        if self.done() != self.strips {
            return Err(Error::Usage(format!(
                "bands written {} of {}",
                self.done(),
                self.strips
            )));
        }
        let layout = &self.layout;
        let bits = match (layout.one_bit, layout.bits) {
            (Some(_), _) => 1u16,
            (None, Bits::Eight) => 8,
            (None, Bits::Sixteen) => 16,
        };
        let compression = match (layout.one_bit, layout.compression) {
            (Some(code), _) => code,
            (None, TiffCompression::Lzw) => 5u16,
            (None, TiffCompression::None) => 1,
        };
        let room = if self.big { 8 } else { 4 };
        let strips = self.strips as u64;
        let (strip_kind, offsets, counts) = if self.big {
            (LONG8, long8s(&self.offsets), long8s(&self.counts))
        } else {
            let offsets: Vec<u32> = self
                .offsets
                .iter()
                .map(|&v| offset(v))
                .collect::<Result<_, _>>()?;
            let counts: Vec<u32> = self
                .counts
                .iter()
                .map(|&v| offset(v))
                .collect::<Result<_, _>>()?;
            (LONG, longs(&offsets), longs(&counts))
        };
        let mut entries: Vec<(u16, u16, u64, Value)> = vec![
            (256, LONG, 1, Value::of(longs(&[layout.w]), room)),
            (257, LONG, 1, Value::of(longs(&[layout.h]), room)),
            (
                258,
                SHORT,
                u64::from(layout.samples),
                Value::of(shorts(&vec![bits; usize::from(layout.samples)]), room),
            ),
            (259, SHORT, 1, Value::of(shorts(&[compression]), room)),
            (
                262,
                SHORT,
                1,
                Value::of(shorts(&[layout.photometric]), room),
            ),
            (273, strip_kind, strips, Value::of(offsets, room)),
            (277, SHORT, 1, Value::of(shorts(&[layout.samples]), room)),
            (
                278,
                LONG,
                1,
                Value::of(longs(&[offset(self.rps as u64)?]), room),
            ),
            (279, strip_kind, strips, Value::of(counts, room)),
            (282, RATIONAL, 1, Value::of(rational(layout.ppi[0])?, room)),
            (283, RATIONAL, 1, Value::of(rational(layout.ppi[1])?, room)),
            (284, SHORT, 1, Value::of(shorts(&[1]), room)),
            (296, SHORT, 1, Value::of(shorts(&[2]), room)),
        ];
        if layout.inkset {
            entries.push((332, SHORT, 1, Value::of(shorts(&[1]), room)));
        }
        if let Some(icc) = &self.icc {
            entries.push((
                ICC_TAG,
                UNDEFINED,
                icc.len() as u64,
                Value::of(icc.to_vec(), room),
            ));
        }
        // BigTIFF: the IFD and values outside an entry — from an 8-byte boundary (BigTIFF Design:
        // 'All values must begin at an 8-byte-aligned address'). Classic TIFF — as it was: values
        // from an even offset.
        if self.big {
            out.write(zeros(gap8(out.len())))?;
        }
        let ifd_at = out.len();
        let count = entries.len() as u64;
        let (head, entry, tail) = if self.big { (8, 20, 8) } else { (2, 12, 4) };
        let mut data_at = ifd_at + head + entry * count + tail;
        let mut blobs: Vec<&[u8]> = Vec::new();
        if self.big {
            out.write(&count.to_le_bytes())?;
        } else {
            out.write(&(entries.len() as u16).to_le_bytes())?;
        }
        for (tag, kind, n, value) in &entries {
            out.write(&tag.to_le_bytes())?;
            out.write(&kind.to_le_bytes())?;
            if self.big {
                out.write(&n.to_le_bytes())?;
            } else {
                out.write(&offset(*n)?.to_le_bytes())?;
            }
            match value {
                Value::Inline(bytes) => {
                    let mut slot = vec![0u8; room];
                    if let Some(head) = slot.get_mut(..bytes.len()) {
                        head.copy_from_slice(bytes);
                    }
                    out.write(&slot)?;
                }
                Value::Data(data) => {
                    if self.big {
                        data_at += gap8(data_at);
                        out.write(&data_at.to_le_bytes())?;
                        data_at += data.len() as u64;
                    } else {
                        out.write(&offset(data_at)?.to_le_bytes())?;
                        data_at += data.len() as u64 + (data.len() as u64 % 2);
                    }
                    blobs.push(data);
                }
            }
        }
        if self.big {
            out.write(&0u64.to_le_bytes())?;
        } else {
            out.write(&0u32.to_le_bytes())?;
        }
        for data in blobs {
            if self.big {
                out.write(zeros(gap8(out.len())))?;
                out.write(data)?;
            } else {
                out.write(data)?;
                if data.len() % 2 == 1 {
                    out.write(&[0])?;
                }
            }
        }
        if self.big {
            out.patch(8, &ifd_at.to_le_bytes())
        } else {
            offset(out.len())?;
            out.patch(4, &offset(ifd_at)?.to_le_bytes())
        }
    }
}

/// Compression of one strip from rows in file values: LZW (the stream encoder, reused between
/// strips — `begin` resets the table) or as is.
pub(crate) struct Strip<'l> {
    lzw: Option<&'l mut Lzw>,
    out: Capped,
}

impl<'l> Strip<'l> {
    pub(crate) fn begin(
        compression: TiffCompression,
        lzw: &'l mut Option<Lzw>,
    ) -> Result<Strip<'l>, Error> {
        let mut out = Capped::new(u64::MAX);
        let lzw = match compression {
            TiffCompression::Lzw => {
                let lzw = lzw.get_or_insert_with(Lzw::new);
                lzw.begin(&mut out)?;
                Some(lzw)
            }
            TiffCompression::None => None,
        };
        Ok(Strip { lzw, out })
    }

    pub(crate) fn row(&mut self, data: &[u8]) -> Result<(), Error> {
        match self.lzw.as_mut() {
            Some(lzw) => lzw.feed(&mut self.out, data),
            None => self.out.push(data),
        }
    }

    pub(crate) fn finish(mut self) -> Result<Vec<u8>, Error> {
        if let Some(lzw) = self.lzw.as_mut() {
            lzw.finish(&mut self.out)?;
        }
        Ok(self.out.into_raw())
    }
}
