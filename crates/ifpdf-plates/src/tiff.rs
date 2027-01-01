//! TIFF 6.0 (Adobe, 1992; https://www.itu.int/itudoc/itu-t/com16/tiff-fx/docs/tiff6.pdf): `II`, one
//! IFD after the strips. Tags in ascending order: 256, 257, 258, 259, 262, 273, 277, 278, 279, 282,
//! 283, 284, 296, the composite also 332 and, if a profile is given, 34675 — the whole ICC profile,
//! type 7 UNDEFINED (ICC.1:2010, Annex B.3, Table B.1). The IFD and values outside an entry — at an
//! even offset; after a strip of odd length — a filler byte (p. 13, 15). `Software`, `DateTime`,
//! `Predictor` are not written; `NewSubfileType` and `PageNumber` only in a file of several pages
//! ([`crate::TiffPages`]). `RowsPerStrip` = max(1, ⌊65,536 / row
//! bytes⌋). 16 bit — little-endian.
//!
//! BigTIFF — if the file is larger than 2³² − 1 bytes: the header `II`, 43, 8, 0 and a 64-bit IFD
//! offset; the IFD — a 64-bit entry count, entries of 20 bytes (tag, type, a 64-bit count, 8 bytes
//! of value or offset), a 64-bit offset of the next IFD; strip offsets and lengths are LONG8 (16).
//! The source is the BigTIFF description of libtiff:
//! <http://www.simplesystems.org/libtiff/bigtiffdesign.html>. A value up to 8 bytes is in the
//! entry. The worst-case estimate ([`worst_size`]) decides only how a file starts: a file started
//! as BigTIFF that with a classic IFD is not larger than 2³² − 1 bytes ends as a classic one, its
//! strips from byte 16. The choice depends on the output bytes only, so it is deterministic. A
//! 1-bit file starts classic and turns into BigTIFF where it stands, at the strip that would take it over the limit ([`TiffFile::strip`]).
//!
//! The file is written as a stream into `Write + Seek`: the header, the strips in order, the IFD;
//! the IFD offset (the whole header of a file that changes its form) is patched at the end. The
//! strips are compressed by
//! [`crate::page`], here is the layout.

use std::borrow::Cow;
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
/// StripOffsets.
pub(crate) const STRIP_OFFSETS: u16 = 273;
/// StripByteCounts.
pub(crate) const STRIP_BYTE_COUNTS: u16 = 279;
/// The header of a BigTIFF without the IFD offset, its last 8 bytes.
const BIG_HEADER: &[u8; 16] = b"II\x2b\x00\x08\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
/// The signature of a classic TIFF.
pub(crate) const CLASSIC: &[u8; 4] = b"II\x2a\x00";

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
    /// 1-bit samples: the Compression tag value, which replaces `bits` and `compression`; rows
    /// are `w × samples` bits padded to a byte. The file starts classic and becomes BigTIFF by
    /// the sum of its strips ([`TiffFile::strip`]).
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
    /// than `limit` (2³² − 1): the file starts as BigTIFF. How it ends is decided by its real size
    /// ([`TiffFile::finish`]).
    fn big(&self, extra: u64, limit: u64) -> bool {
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
            > limit
    }
}

/// An IFD entry: tag, type, the count of values and their bytes.
pub(crate) struct Entry<'a> {
    pub tag: u16,
    pub kind: u16,
    pub count: u64,
    pub data: Cow<'a, [u8]>,
}

impl<'a> Entry<'a> {
    fn new(tag: u16, kind: u16, count: u64, data: impl Into<Cow<'a, [u8]>>) -> Self {
        Entry {
            tag,
            kind,
            count,
            data: data.into(),
        }
    }

    pub(crate) fn short(tag: u16, values: &[u16]) -> Self {
        Entry::new(tag, SHORT, values.len() as u64, shorts(values))
    }

    pub(crate) fn long(tag: u16, value: u32) -> Self {
        Entry::new(tag, LONG, 1, longs(&[value]))
    }

    /// Strip offsets or lengths: LONG8 in BigTIFF, LONG otherwise.
    pub(crate) fn strips(tag: u16, values: &[u64], big: bool) -> Result<Self, Error> {
        let count = values.len() as u64;
        if big {
            return Ok(Entry::new(tag, LONG8, count, long8s(values)));
        }
        let values: Vec<u32> = values
            .iter()
            .map(|&v| offset(v))
            .collect::<Result<_, _>>()?;
        Ok(Entry::new(tag, LONG, count, longs(&values)))
    }
}

/// Bytes of a value of the IFD type `kind` (TIFF 6.0, p. 15–16; 13 and 16–18: the IFD types and
/// the BigTIFF design).
pub(crate) fn kind_bytes(kind: u16) -> Option<u64> {
    Some(match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16..=18 => 8,
        _ => return None,
    })
}

/// A little-endian number of at most 8 bytes.
pub(crate) fn le(bytes: &[u8]) -> u64 {
    let digits = bytes.iter().rev();
    digits.fold(0, |value, &byte| value << 8 | u64::from(byte))
}

/// The sizes of an IFD's parts: the entry count, an entry, the offset of the next IFD, and the
/// room for a value in an entry.
pub(crate) const fn parts(big: bool) -> (u64, u64, u64, usize) {
    if big { (8, 20, 8, 8) } else { (2, 12, 4, 4) }
}

/// The IFD of `entries` (ascending tags) with its values after it, for the end `end` of the file,
/// and its offset; no IFD follows it. The bytes begin with the filler from `end` to the offset.
/// BigTIFF: the IFD and the values outside an entry are from an 8-byte boundary (BigTIFF Design:
/// 'All values must begin at an 8-byte-aligned address'). Classic TIFF: from an even offset.
///
pub(crate) fn directory(
    entries: &[Entry<'_>],
    big: bool,
    end: u64,
) -> Result<(Vec<u8>, u64), Error> {
    let (head, size, tail, room) = parts(big);
    let count = entries.len() as u64;
    let step = if big { 8 } else { 2 };
    let padding = |len: u64| (step - len % step) % step;
    let at = end + padding(end);
    let mut data_at = at + head + size * count + tail;
    let values: usize = entries.iter().map(|entry| entry.data.len() + 8).sum();
    let mut out = Vec::with_capacity((data_at - end) as usize + values);
    out.resize(padding(end) as usize, 0);
    if big {
        out.extend_from_slice(&count.to_le_bytes());
    } else {
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    }
    for entry in entries {
        out.extend_from_slice(&entry.tag.to_le_bytes());
        out.extend_from_slice(&entry.kind.to_le_bytes());
        if big {
            out.extend_from_slice(&entry.count.to_le_bytes());
        } else {
            out.extend_from_slice(&offset(entry.count)?.to_le_bytes());
        }
        let len = entry.data.len();
        if len <= room {
            out.extend_from_slice(&entry.data);
            out.resize(out.len() + room - len, 0);
            continue;
        }
        // The first value follows the IFD, which in BigTIFF ends off the boundary.
        data_at += padding(data_at);
        if big {
            out.extend_from_slice(&data_at.to_le_bytes());
        } else {
            out.extend_from_slice(&offset(data_at)?.to_le_bytes());
        }
        data_at += len as u64;
    }
    out.resize(out.len() + tail as usize, 0);
    for entry in entries.iter().filter(|entry| entry.data.len() > room) {
        out.resize(out.len() + padding(end + out.len() as u64) as usize, 0);
        out.extend_from_slice(&entry.data);
    }
    if !big && !(end + out.len() as u64).is_multiple_of(2) {
        out.push(0);
    }
    Ok((out, at))
}

/// The classic form of [`directory`]; `None`: it does not fit, an offset in it is over 2³² − 1. The
/// length of the file is the caller's check.
pub(crate) fn classic_directory(
    entries: &[Entry<'_>],
    end: u64,
) -> Result<Option<(Vec<u8>, u64)>, Error> {
    match directory(entries, false, end) {
        Err(Error::Size { .. }) => Ok(None),
        made => made.map(Some),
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
    /// BigTIFF was asked for (`force_big`) or is needed by the sum of a 1-bit file, not chosen by
    /// the estimate: it stays.
    forced: bool,
    /// The largest classic file: [`TIFF_MAX`] but in the tests.
    limit: u64,
    rps: usize,
    strips: usize,
    offsets: Vec<u64>,
    counts: Vec<u64>,
    /// A 1-bit file: the size it is at most as a classic one, by what is written: the profile,
    /// 1,024 bytes of the IFD, and each strip with its filler byte and two longs.
    sum: u64,
    /// A classic 1-bit file: the bytes of the strips that start before byte 16, where the header
    /// of a BigTIFF lies. One strip, or two when the first one is of at most 6 bytes.
    head: Vec<Vec<u8>>,
}

impl TiffFile {
    /// The size check and the header in `out`.
    pub(crate) fn start<W: Write + Seek>(
        layout: Layout,
        icc: Option<Arc<[u8]>>,
        force_big: bool,
        out: &mut Out<W>,
    ) -> Result<TiffFile, Error> {
        TiffFile::start_at(layout, icc, force_big, TIFF_MAX, out)
    }

    /// [`TiffFile::start`] with the largest classic file `limit`.
    pub(crate) fn start_at<W: Write + Seek>(
        layout: Layout,
        icc: Option<Arc<[u8]>>,
        force_big: bool,
        limit: u64,
        out: &mut Out<W>,
    ) -> Result<TiffFile, Error> {
        if layout.w == 0 || layout.h == 0 {
            return Err(Error::Usage(format!("size {} × {}", layout.w, layout.h)));
        }
        crate::page::check_resolution(layout.ppi)?;
        let extra = icc.as_ref().map_or(0, |icc| icc.len() as u64);
        let sum = extra.saturating_add(1024);
        // A 1-bit file over the limit without a strip is BigTIFF to the end.
        let force_big = force_big || layout.one_bit.is_some() && sum > limit;
        let big = force_big || layout.big(extra, limit);
        let row_bytes = layout.row_bytes();
        let rps = rows_per_strip(row_bytes as u64, layout.h) as usize;
        let strips = (layout.h as usize).div_ceil(rps);
        if big {
            out.write(BIG_HEADER)?;
        } else {
            out.write(b"II\x2a\x00\x00\x00\x00\x00")?;
        }
        Ok(TiffFile {
            layout,
            icc,
            big,
            forced: force_big,
            limit,
            rps,
            strips,
            offsets: Vec::new(),
            counts: Vec::new(),
            sum,
            head: Vec::new(),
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

    /// The next strip: bytes (compressed or raw) and a filler byte after an odd one. A classic
    /// 1-bit file that this strip would take over the limit becomes BigTIFF before it: its
    /// rows are gone, so it cannot be written again.
    pub(crate) fn strip<W: Write + Seek>(
        &mut self,
        out: &mut Out<W>,
        data: &[u8],
    ) -> Result<(), Error> {
        if self.done() >= self.strips {
            return Err(Error::Usage("more bands than rows".into()));
        }
        let count = data.len() as u64;
        if self.layout.one_bit.is_some() && !self.big {
            self.sum = self.sum.saturating_add(count + 1 + 8);
            if self.sum > self.limit {
                self.become_big(out)?;
            } else if out.len() < BIG_HEADER.len() as u64 {
                self.head.push(data.to_vec());
            }
        }
        let start = out.len();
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

    /// The file is BigTIFF from here on: its header takes bytes 0 to 15, and the strips that lay
    /// there go to the end of the file. No tag points to what is left of them, which TIFF 6.0
    /// allows: StripOffsets gives each strip a place of its own (section 8).
    fn become_big<W: Write + Seek>(&mut self, out: &mut Out<W>) -> Result<(), Error> {
        (self.big, self.forced) = (true, true);
        out.write_at(0, BIG_HEADER)?;
        let head = std::mem::take(&mut self.head);
        for (offset, data) in self.offsets.iter_mut().zip(&head) {
            *offset = out.len();
            out.write(data)?;
            if data.len() % 2 == 1 {
                out.write(&[0])?;
            }
        }
        Ok(())
    }

    /// The entries of the IFD in the form `big`.
    fn entries(&self, big: bool) -> Result<Vec<Entry<'_>>, Error> {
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
        let [rx, ry] = layout.ppi;
        let mut entries = vec![
            Entry::long(256, layout.w),
            Entry::long(257, layout.h),
            Entry::short(258, &vec![bits; usize::from(layout.samples)]),
            Entry::short(259, &[compression]),
            Entry::short(262, &[layout.photometric]),
            Entry::strips(STRIP_OFFSETS, &self.offsets, big)?,
            Entry::short(277, &[layout.samples]),
            Entry::long(278, offset(self.rps as u64)?),
            Entry::strips(STRIP_BYTE_COUNTS, &self.counts, big)?,
            Entry::new(282, RATIONAL, 1, rational(rx)?),
            Entry::new(283, RATIONAL, 1, rational(ry)?),
            Entry::short(284, &[1]),
            Entry::short(296, &[2]),
        ];
        if layout.inkset {
            entries.push(Entry::short(332, &[1]));
        }
        if let Some(icc) = &self.icc {
            entries.push(Entry::new(
                ICC_TAG,
                UNDEFINED,
                icc.len() as u64,
                icc.as_ref(),
            ));
        }
        Ok(entries)
    }

    /// The IFD and its values after the strips; the IFD offset goes into the header. A file that
    /// the estimate started as BigTIFF and that fits a classic one ends as classic: the strips
    /// stay where they are, the header is written anew.
    pub(crate) fn finish<W: Write + Seek>(&self, out: &mut Out<W>) -> Result<(), Error> {
        if self.done() != self.strips {
            return Err(Error::Usage(format!(
                "bands written {} of {}",
                self.done(),
                self.strips
            )));
        }
        let end = out.len();
        if self.big
            && !self.forced
            && end <= self.limit.min(TIFF_MAX)
            && let Some((data, at)) = classic_directory(&self.entries(false)?, end)?
            && end + data.len() as u64 <= self.limit
        {
            out.write(&data)?;
            let mut header = CLASSIC.to_vec();
            header.extend_from_slice(&offset(at)?.to_le_bytes());
            header.resize(16, 0);
            return out.patch(0, &header);
        }
        let (data, at) = directory(&self.entries(self.big)?, self.big, end)?;
        out.write(&data)?;
        if self.big {
            return out.patch(8, &at.to_le_bytes());
        }
        offset(out.len())?;
        out.patch(4, &offset(at)?.to_le_bytes())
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

#[cfg(test)]
mod tests;
