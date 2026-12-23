//! Own raster readers: TIFF (a plate), PSD (`psdcmyk16`), PNG.
//!
//! A pixel value is converted to colourant: 0 — none, 255 or 65535 — 100 %. A foreign file does not
//! crash the reader: every offset and length is checked, the result is an error.
use std::borrow::Cow;
use std::io::Cursor;

use ifpdf_cos::filter::{self, Filter, Params, Work};

use crate::inks::PROCESS;
use crate::{Bits, Plane, Rendered, Samples};

pub mod rows;

/// Kind of a read error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadErrorKind {
    /// The file is broken or built not as gs writes it.
    Unreadable,
    /// A valid kind of file that the stand does not support.
    Unsupported,
    /// A PNG with alpha below 255 (`side.alpha`).
    Alpha,
    /// A raster larger than the allowed number of pixels (`stand.limit`).
    Limit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadError {
    pub kind: ReadErrorKind,
    pub message: String,
}

fn unreadable(message: impl Into<String>) -> ReadError {
    ReadError {
        kind: ReadErrorKind::Unreadable,
        message: message.into(),
    }
}

fn unsupported(message: impl Into<String>) -> ReadError {
    ReadError {
        kind: ReadErrorKind::Unsupported,
        message: message.into(),
    }
}

fn over_limit(width: u32, height: u32, max_pixels: u64) -> Result<usize, ReadError> {
    let area = u64::from(width) * u64::from(height);
    if area > max_pixels {
        return Err(ReadError {
            kind: ReadErrorKind::Limit,
            message: format!("{width}×{height} is above the limit of {max_pixels} pixels"),
        });
    }
    usize::try_from(area).map_err(|_| unreadable("the raster is too large"))
}

/// One plate: colourant by rows from top to bottom.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Gray {
    pub width: u32,
    pub height: u32,
    pub ink: Samples,
}

/// Raw samples `bytes` (8 or 16 bit in `big` order) → colourant.
fn samples(raw: &[u8], bits: Bits, big: bool, invert: bool) -> Samples {
    let mut out = match bits {
        Bits::Eight => Samples::U8(Vec::with_capacity(raw.len())),
        Bits::Sixteen => Samples::U16(Vec::with_capacity(raw.len() / 2)),
    };
    extend_samples(&mut out, raw, big, invert);
    out
}

/// Append raw samples of the file (8 or 16 bits, byte order `big`) to `out` as ink.
fn extend_samples(out: &mut Samples, raw: &[u8], big: bool, invert: bool) {
    match out {
        Samples::U8(values) => values.extend(raw.iter().map(|&v| if invert { 255 - v } else { v })),
        Samples::U16(values) => values.extend(raw.as_chunks::<2>().0.iter().map(|&pair| {
            let v = if big {
                u16::from_be_bytes(pair)
            } else {
                u16::from_le_bytes(pair)
            };
            if invert { 65535 - v } else { v }
        })),
    }
}

// ---------- Byte sources ----------

/// Random access to the bytes of a file for header checks: the whole file in memory
/// (whole readers) or a seekable stream ([`rows`]). The checks are shared code over the
/// slices a source returns.
trait At {
    /// File length.
    fn size(&self) -> u64;
    /// Bytes `at..at + len`; the caller has checked the range against [`At::size`].
    fn fetch(&self, at: u64, len: usize) -> Result<Cow<'_, [u8]>, ReadError>;
}

impl At for [u8] {
    fn size(&self) -> u64 {
        self.len() as u64
    }

    fn fetch(&self, at: u64, len: usize) -> Result<Cow<'_, [u8]>, ReadError> {
        usize::try_from(at)
            .ok()
            .and_then(|at| self.get(at..at.checked_add(len)?))
            .map(Cow::Borrowed)
            .ok_or_else(|| unreadable("range outside the file"))
    }
}

/// Number of 2, 4 or 8 bytes in byte order `big`.
fn number(bytes: &[u8], big: bool) -> u64 {
    let fold = |v: u64, b: &u8| (v << 8) | u64::from(*b);
    match big {
        true => bytes.iter().fold(0, fold),
        false => bytes.iter().rev().fold(0, fold),
    }
}

// ---------- TIFF ----------

struct Tiff<'a, S: At + ?Sized> {
    src: &'a S,
    big: bool,
}

#[derive(Clone, Copy)]
struct Entry {
    tag: u16,
    kind: u16,
    count: u64,
    /// A value or offset: 4 bytes of classic TIFF or 8 bytes of BigTIFF.
    value: [u8; 8],
}

impl<S: At + ?Sized> Tiff<'_, S> {
    /// Bytes `at..at + len`; a BigTIFF offset is 64-bit — the sum without overflow.
    ///
    fn bytes(&self, at: usize, len: usize) -> Result<Cow<'_, [u8]>, ReadError> {
        at.checked_add(len)
            .and_then(|end| u64::try_from(end).ok())
            .filter(|&end| end <= self.src.size())
            .ok_or_else(|| unreadable("TIFF is truncated"))?;
        self.src.fetch(at as u64, len)
    }

    fn u16_at(&self, at: usize) -> Result<u16, ReadError> {
        Ok(number(&self.bytes(at, 2)?, self.big) as u16)
    }

    fn u64_at(&self, at: usize) -> Result<u64, ReadError> {
        Ok(number(&self.bytes(at, 8)?, self.big))
    }

    /// BigTIFF (version 43, offsets of 8 bytes).
    fn wide(&self) -> Result<bool, ReadError> {
        match self.u16_at(2)? {
            42 => Ok(false),
            43 if self.u16_at(4)? == 8 && self.u16_at(6)? == 0 => Ok(true),
            _ => Err(unreadable("not a TIFF")),
        }
    }

    fn u32_at(&self, at: usize) -> Result<u32, ReadError> {
        Ok(number(&self.bytes(at, 4)?, self.big) as u32)
    }

    /// Records of the first IFD; the IFD is read in one piece.
    fn entries(&self) -> Result<Vec<Entry>, ReadError> {
        let order = self.bytes(0, 4)?;
        if !matches!(*order, [b'I', b'I', _, 0] | [b'M', b'M', 0, _]) {
            return Err(unreadable("not a TIFF"));
        }
        let wide = self.wide()?;
        let to_usize =
            |v: u64| usize::try_from(v).map_err(|_| unreadable("offset outside the file"));
        let (ifd, count, head, size) = if wide {
            let ifd = to_usize(self.u64_at(8)?)?;
            (ifd, to_usize(self.u64_at(ifd)?)?, 8, 20)
        } else {
            let ifd = self.u32_at(4)? as usize;
            (ifd, usize::from(self.u16_at(ifd)?), 2, 12)
        };
        // The whole IFD, with the offset of the next IFD at the end.
        let end = count
            .checked_mul(size)
            .and_then(|n| n.checked_add(ifd.checked_add(head)?))
            .filter(|&end| end as u64 <= self.src.size())
            .ok_or_else(|| unreadable("IFD is truncated"))?;
        match wide {
            true => self.u64_at(end).map(drop)?,
            false => self.u32_at(end).map(drop)?,
        }
        let block = self.bytes(ifd + head, count * size)?;
        let mut entries = Vec::with_capacity(count);
        for record in block.chunks_exact(size) {
            let (count_len, value_at) = if wide { (8, 12) } else { (4, 8) };
            let field = |at: usize, len: usize| {
                record
                    .get(at..at + len)
                    .ok_or_else(|| unreadable("IFD is truncated"))
            };
            let mut value = [0u8; 8];
            for (slot, b) in value.iter_mut().zip(field(value_at, size - value_at)?) {
                *slot = *b;
            }
            entries.push(Entry {
                tag: number(field(0, 2)?, self.big) as u16,
                kind: number(field(2, 2)?, self.big) as u16,
                count: number(field(4, count_len)?, self.big),
                value,
            });
        }
        Ok(entries)
    }

    /// Values of a SHORT or LONG tag; an array outside the entry is read in one piece.
    fn values(&self, entry: &Entry) -> Result<Vec<u64>, ReadError> {
        let wide = self.src.size() >= 4 && self.wide()?;
        let size = match entry.kind {
            3 => 2,
            4 => 4,
            16 if wide => 8,
            _ => {
                return Err(unsupported(format!(
                    "тег {} типа {}",
                    entry.tag, entry.kind
                )));
            }
        };
        let count = usize::try_from(entry.count)
            .map_err(|_| unreadable(format!("tag {}: length outside the file", entry.tag)))?;
        let total = count
            .checked_mul(size)
            .filter(|&t| t as u64 <= self.src.size().max(8))
            .ok_or_else(|| unreadable(format!("tag {}: length outside the file", entry.tag)))?;
        let inline_len = if wide { 8 } else { 4 };
        let raw: Cow<'_, [u8]> = if total <= inline_len {
            Cow::Borrowed(entry.value.get(..total).unwrap_or_default())
        } else {
            let offset = number(entry.value.get(..inline_len).unwrap_or_default(), self.big);
            let offset = usize::try_from(offset)
                .ok()
                .filter(|o| o.checked_add(total).is_some())
                .ok_or_else(|| unreadable("offset outside the file"))?;
            self.bytes(offset, total)?
        };
        let mut out = Vec::with_capacity(count);
        out.extend(raw.chunks_exact(size).map(|v| number(v, self.big)));
        Ok(out)
    }

    fn single(&self, entries: &[Entry], tag: u16, default: Option<u64>) -> Result<u64, ReadError> {
        match entries.iter().find(|e| e.tag == tag) {
            None => default.ok_or_else(|| unreadable(format!("no tag {tag}"))),
            Some(entry) => {
                let values = self.values(entry)?;
                match values.as_slice() {
                    [value] => Ok(*value),
                    _ => Err(unsupported(format!("tag {tag}: {} values", values.len()))),
                }
            }
        }
    }

    fn list(&self, entries: &[Entry], tag: u16) -> Result<Vec<u64>, ReadError> {
        let entry = entries
            .iter()
            .find(|e| e.tag == tag)
            .ok_or_else(|| unreadable(format!("no tag {tag}")))?;
        self.values(entry)
    }
}

/// Tag numbers of the first IFD in file order.
pub fn tiff_tag_ids(data: &[u8]) -> Result<Vec<u16>, ReadError> {
    let big = data.first() == Some(&b'M');
    Ok(Tiff { src: data, big }
        .entries()?
        .iter()
        .map(|e| e.tag)
        .collect())
}

/// What a TIFF header says about the raster before the pixel limit: plate or composite.
struct Head {
    width: u32,
    height: u32,
    bits: Bits,
    /// Samples per pixel: 1 (plate) or 4 (composite).
    channels: usize,
    compression: u64,
    invert: bool,
}

impl Head {
    /// Bytes of one row in the file.
    fn row(&self) -> Option<usize> {
        (self.width as usize)
            .checked_mul(self.channels)?
            .checked_mul(usize::from(self.bits.depth() / 8))
    }
}

fn size_tags<S: At + ?Sized>(
    file: &Tiff<'_, S>,
    entries: &[Entry],
) -> Result<(u32, u32), ReadError> {
    let width = u32::try_from(file.single(entries, 256, None)?)
        .map_err(|_| unreadable("width outside u32"))?;
    let height = u32::try_from(file.single(entries, 257, None)?)
        .map_err(|_| unreadable("height outside u32"))?;
    if width == 0 || height == 0 {
        return Err(unreadable("empty raster"));
    }
    Ok((width, height))
}

/// Tags of a plate: 1 channel of 8 or 16 bits, compression 1 or 5, photometric 0 or 1.
fn plate_head<S: At + ?Sized>(file: &Tiff<'_, S>, entries: &[Entry]) -> Result<Head, ReadError> {
    let (width, height) = size_tags(file, entries)?;
    if file.single(entries, 277, Some(1))? != 1 {
        return Err(unsupported("more than one channel"));
    }
    let bits = match file.single(entries, 258, Some(1))? {
        8 => Bits::Eight,
        16 => Bits::Sixteen,
        other => return Err(unsupported(format!("{other} бит"))),
    };
    let compression = file.single(entries, 259, Some(1))?;
    if compression != 1 && compression != 5 {
        return Err(unsupported(format!("compression {compression}")));
    }
    if file.single(entries, 317, Some(1))? != 1 {
        return Err(unsupported("Predictor ≠ 1"));
    }
    if file.single(entries, 266, Some(1))? != 1 {
        return Err(unsupported("FillOrder ≠ 1"));
    }
    if file.single(entries, 339, Some(1))? != 1 {
        return Err(unsupported("SampleFormat ≠ 1"));
    }
    if file.single(entries, 274, Some(1))? != 1 {
        return Err(unsupported("Orientation ≠ 1"));
    }
    let invert = match file.single(entries, 262, None)? {
        0 => false,
        1 => true,
        other => return Err(unsupported(format!("Photometric {other}"))),
    };
    Ok(Head {
        width,
        height,
        bits,
        channels: 1,
        compression,
        invert,
    })
}

/// Tags of a `tiffsep` composite: Separated, 4 channels of 8 bits, chunky.
fn composite_head<S: At + ?Sized>(
    file: &Tiff<'_, S>,
    entries: &[Entry],
) -> Result<Head, ReadError> {
    let (width, height) = size_tags(file, entries)?;
    if file.single(entries, 277, None)? != 4 {
        return Err(unsupported("the composite is not 4 channels"));
    }
    if file.list(entries, 258)?.iter().any(|&b| b != 8) {
        return Err(unsupported("the composite is not 8 bit"));
    }
    if file.single(entries, 262, None)? != 5 {
        return Err(unsupported("the composite is not Separated"));
    }
    if file.single(entries, 332, Some(1))? != 1 {
        return Err(unsupported("InkSet ≠ 1"));
    }
    for (tag, what) in [
        (284, "PlanarConfiguration"),
        (317, "Predictor"),
        (266, "FillOrder"),
        (339, "SampleFormat"),
        (274, "Orientation"),
    ] {
        if file.single(entries, tag, Some(1))? != 1 {
            return Err(unsupported(format!("{what} ≠ 1")));
        }
    }
    let compression = file.single(entries, 259, Some(1))?;
    if compression != 1 && compression != 5 {
        return Err(unsupported(format!("compression {compression}")));
    }
    Ok(Head {
        width,
        height,
        bits: Bits::Eight,
        channels: 4,
        compression,
        invert: false,
    })
}

/// Strips of the first IFD, checked against the raster before any strip is read.
struct Strips {
    rows_per_strip: u64,
    offsets: Vec<u64>,
    counts: Vec<u64>,
}

/// One strip: where it lies in the file and how many bytes it unpacks to.
struct Span {
    start: usize,
    len: usize,
    expected: usize,
}

impl Strips {
    /// Strip tags; `total` — bytes of the raster. Uncompressed strips must declare at least
    /// the raster.
    fn read<S: At + ?Sized>(
        file: &Tiff<'_, S>,
        entries: &[Entry],
        height: u32,
        total: u64,
        compression: u64,
    ) -> Result<Self, ReadError> {
        let rows_per_strip = file.single(entries, 278, Some(u64::from(u32::MAX)))?.max(1);
        let offsets = file.list(entries, 273)?;
        let counts = file.list(entries, 279)?;
        let strips = (u64::from(height)).div_ceil(rows_per_strip);
        if offsets.len() as u64 != strips || counts.len() != offsets.len() {
            return Err(unreadable("the number of strips does not match"));
        }
        // Memory is by the declared strips, not by the header: a one-kilobyte file with a header of
        // 30000 × 30000 must not take 900 MB.
        if compression == 1 && Self::declared(&counts) < total {
            return Err(unreadable("the strips are shorter than the raster"));
        }
        Ok(Self {
            rows_per_strip,
            offsets,
            counts,
        })
    }

    fn declared(counts: &[u64]) -> u64 {
        counts.iter().fold(0u64, |sum, &c| sum.saturating_add(c))
    }

    /// Strip `k` of a raster `height` rows of `row` bytes in a file of `size` bytes.
    fn span(
        &self,
        k: usize,
        height: u32,
        row: usize,
        size: u64,
        compression: u64,
    ) -> Result<Span, ReadError> {
        let first = (k as u64).saturating_mul(self.rows_per_strip);
        let rows = u64::from(height)
            .saturating_sub(first)
            .min(self.rows_per_strip);
        let expected = usize::try_from(rows)
            .ok()
            .and_then(|r| r.checked_mul(row))
            .ok_or_else(|| unreadable("the strip is too large"))?;
        let (offset, count) = (
            self.offsets.get(k).copied().unwrap_or(u64::MAX),
            self.counts.get(k).copied().unwrap_or(u64::MAX),
        );
        let start = usize::try_from(offset).map_err(|_| unreadable("strip offset"))?;
        let len = usize::try_from(count).map_err(|_| unreadable("strip length"))?;
        start
            .checked_add(len)
            .and_then(|end| u64::try_from(end).ok())
            .filter(|&end| end <= size)
            .ok_or_else(|| unreadable("strip outside the file"))?;
        if compression == 1 && len < expected {
            return Err(unreadable("strip shorter than the row"));
        }
        Ok(Span {
            start,
            len,
            expected,
        })
    }
}

/// Unpack one LZW strip (`EarlyChange 1`) of `expected` bytes and append it to `out`.
fn lzw_strip(packed: &[u8], expected: usize, out: &mut Vec<u8>) -> Result<(), ReadError> {
    let before = out.len();
    let mut work = Work::new(expected);
    filter::decode(
        packed,
        &[Filter::Lzw],
        &[Params { early_change: true }],
        expected,
        &mut work,
        |block| out.extend_from_slice(block),
    )
    .map_err(|e| unreadable(format!("LZW: {e}")))?;
    if out.len() - before != expected {
        return Err(unreadable("LZW: the strip is shorter than expected"));
    }
    Ok(())
}

/// Header and strips of a whole TIFF in memory: plate or composite tags, the pixel limit,
/// then the strip tags.
fn whole_tiff(data: &[u8], max_pixels: u64, composite: bool) -> Result<(Head, Vec<u8>), ReadError> {
    let big = data.first() == Some(&b'M');
    let file = Tiff { src: data, big };
    let entries = file.entries()?;
    let head = match composite {
        false => plate_head(&file, &entries)?,
        true => composite_head(&file, &entries)?,
    };
    let area = over_limit(head.width, head.height, max_pixels)?;
    let sample = head.channels * usize::from(head.bits.depth() / 8);
    let row = head.width as usize * sample;
    let total = area * sample;
    let strips = Strips::read(&file, &entries, head.height, total as u64, head.compression)?;
    let raw = strip_bytes(data, &strips, head.height, row, total, head.compression)?;
    Ok((head, raw))
}

/// Bytes of the strips in order: uncompressed or LZW (`EarlyChange 1`); `row` is the bytes of a
/// row, `total` — the bytes of the raster.
fn strip_bytes(
    data: &[u8],
    strips: &Strips,
    height: u32,
    row: usize,
    total: usize,
    compression: u64,
) -> Result<Vec<u8>, ReadError> {
    let declared = Strips::declared(&strips.counts);
    let mut raw = Vec::new();
    raw.try_reserve(usize::try_from(declared).map_or(total, |d| d.min(total)))
        .map_err(|_| unreadable("no memory for the raster"))?;
    for k in 0..strips.offsets.len() {
        let span = strips.span(k, height, row, data.len() as u64, compression)?;
        let bytes = data
            .get(span.start..span.start + span.len)
            .ok_or_else(|| unreadable("strip outside the file"))?;
        if compression == 1 {
            let strip = bytes
                .get(..span.expected)
                .ok_or_else(|| unreadable("strip shorter than the row"))?;
            raw.extend_from_slice(strip);
        } else {
            lzw_strip(bytes, span.expected, &mut raw)?;
        }
    }
    Ok(raw)
}

/// TIFF plate: II and MM, the first IFD, strips; compression 1 or 5 (LZW with EarlyChange 1, Z2); 1
/// channel of 8 or 16 bit; `min-is-black` → max − v, `min-is-white` → v.
pub fn tiff(data: &[u8], max_pixels: u64) -> Result<Gray, ReadError> {
    let (head, raw) = whole_tiff(data, max_pixels, false)?;
    let big = data.first() == Some(&b'M');
    Ok(Gray {
        width: head.width,
        height: head.height,
        ink: samples(&raw, head.bits, big, head.invert),
    })
}

/// `tiffsep` composite (`p<N>.tif`): `PhotometricInterpretation` 5, 4 channels of 8 bit,
/// `PlanarConfiguration` 1, `InkSet` absent or 1; compression 1 or 5. Returns the width, the height
/// and C, M, Y, K per pixel — colourant as it is.
pub fn tiff_composite(data: &[u8], max_pixels: u64) -> Result<(u32, u32, Vec<u8>), ReadError> {
    let (head, raw) = whole_tiff(data, max_pixels, true)?;
    Ok((head.width, head.height, raw))
}

// ---------- PSD ----------

/// Raster `psdcmyk16`: process channels and spot colourant channels with names from resource 1006.
/// An empty name is a declared but undrawn spot colourant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Psd {
    pub width: u32,
    pub height: u32,
    pub bits: Bits,
    pub channels: Vec<(Vec<u8>, Samples)>,
}

struct Reader<'a, S: At + ?Sized> {
    src: &'a S,
    at: usize,
}

impl<'a, S: At + ?Sized> Reader<'a, S> {
    /// Move past `n` bytes that must lie in the file; returns where they start.
    fn skip(&mut self, n: usize) -> Result<usize, ReadError> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&end| end as u64 <= self.src.size())
            .ok_or_else(|| unreadable("PSD is truncated"))?;
        Ok(std::mem::replace(&mut self.at, end))
    }

    fn take(&mut self, n: usize) -> Result<Cow<'a, [u8]>, ReadError> {
        let at = self.skip(n)?;
        self.src.fetch(at as u64, n)
    }

    fn u16(&mut self) -> Result<u16, ReadError> {
        Ok(number(&self.take(2)?, true) as u16)
    }

    fn u32(&mut self) -> Result<u32, ReadError> {
        Ok(number(&self.take(4)?, true) as u32)
    }
}

/// Names of the spot colourant channels from resource 1006: Pascal strings. There are exactly
/// `expected` of them, the remainder is at most one zero padding byte (Z3), otherwise an error.
fn alpha_names(data: &[u8], expected: usize) -> Result<Vec<Vec<u8>>, ReadError> {
    let mut names = Vec::with_capacity(expected);
    let mut at = 0;
    for _ in 0..expected {
        let len = usize::from(
            *data
                .get(at)
                .ok_or_else(|| unreadable("resource 1006: fewer names than channels"))?,
        );
        let name = data
            .get(at + 1..at + 1 + len)
            .ok_or_else(|| unreadable("resource 1006 is truncated"))?;
        names.push(name.to_vec());
        at += 1 + len;
    }
    match data.get(at..).unwrap_or_default() {
        [] | [0] => Ok(names),
        _ => Err(unreadable("resource 1006: more names than channels")),
    }
}

/// What a PSD says before its channel data: everything `psd` checks before the pixel limit.
struct PsdHead {
    width: u32,
    height: u32,
    bits: Bits,
    channels: usize,
    /// Names of the spot channels (resource 1006).
    names: Vec<Vec<u8>>,
    /// Where the channel data starts.
    data_start: usize,
}

fn psd_head<S: At + ?Sized>(src: &S) -> Result<PsdHead, ReadError> {
    let mut r = Reader { src, at: 0 };
    if *r.take(4)? != *b"8BPS" {
        return Err(unreadable("not a PSD"));
    }
    if r.u16()? != 1 {
        return Err(unsupported("PSD version ≠ 1"));
    }
    r.skip(6)?;
    let channels = usize::from(r.u16()?);
    let height = r.u32()?;
    let width = r.u32()?;
    let bits = match r.u16()? {
        8 => Bits::Eight,
        16 => Bits::Sixteen,
        other => return Err(unsupported(format!("{other} бит"))),
    };
    if r.u16()? != 4 {
        return Err(unsupported("PSD mode is not CMYK"));
    }
    if channels < 4 {
        return Err(unreadable("fewer than four channels"));
    }
    if width == 0 || height == 0 {
        return Err(unreadable("empty raster"));
    }
    let color_mode = r.u32()? as usize;
    r.skip(color_mode)?;
    let resources_len = r.u32()? as usize;
    let resources = r.take(resources_len)?;
    let mut names = None;
    let mut res = Reader {
        src: &*resources,
        at: 0,
    };
    while res.at < resources.len() {
        if *res.take(4)? != *b"8BIM" {
            return Err(unreadable("resource without 8BIM"));
        }
        let id = res.u16()?;
        let name_len = usize::from(res.take(1)?.first().copied().unwrap_or(0));
        // The name of a resource with a length byte is padded to even.
        res.skip(name_len + usize::from(name_len % 2 == 0))?;
        let size = res.u32()? as usize;
        let body = res.take(size)?;
        if size % 2 == 1 {
            res.skip(1)?;
        }
        if id == 1006 {
            if names.is_some() {
                return Err(unreadable("resource 1006 twice"));
            }
            names = Some(alpha_names(&body, channels - 4)?);
        }
    }
    let names = match names {
        Some(names) => names,
        None if channels == 4 => Vec::new(),
        None => return Err(unreadable("no resource 1006 with spot colourant channels")),
    };
    let layers = r.u32()? as usize;
    r.skip(layers)?;
    if r.u16()? != 0 {
        return Err(unsupported("PSD compression ≠ 0"));
    }
    Ok(PsdHead {
        width,
        height,
        bits,
        channels,
        names,
        data_start: r.at,
    })
}

/// PSD: `8BPS`, version 1, mode 4 (CMYK), 8 or 16 bit, only compression 0; colourant = max − v.
pub fn psd(data: &[u8], max_pixels: u64) -> Result<Psd, ReadError> {
    let head = psd_head(data)?;
    let (width, height, bits, channels) = (head.width, head.height, head.bits, head.channels);
    let area = over_limit(width, height, max_pixels.saturating_div(channels as u64))?;
    let plane_bytes = area
        .checked_mul(usize::from(bits.depth() / 8))
        .ok_or_else(|| unreadable("the raster is too large"))?;
    let mut r = Reader {
        src: data,
        at: head.data_start,
    };
    let mut out = Vec::with_capacity(channels);
    let all_names = PROCESS.iter().map(|p| p.to_vec()).chain(head.names);
    for name in all_names {
        let raw = r.take(plane_bytes)?;
        out.push((name, samples(&raw, bits, true, true)));
    }
    if r.at != data.len() {
        return Err(unreadable("extra bytes after the channels"));
    }
    Ok(Psd {
        width,
        height,
        bits,
        channels: out,
    })
}

/// Raster of the reference `psdcmyk16`: process plates and spot plates in channel order. A channel
/// with an empty name is free capacity: without colourant it is skipped, with colourant (the plate
/// `All`) — a plane with an empty name (it was an error).
///
pub fn psd_rendered(psd: Psd) -> Result<Rendered, ReadError> {
    let mut plates = Vec::with_capacity(psd.channels.len());
    for (name, ink) in psd.channels {
        if name.is_empty() && ink.is_blank() {
            continue;
        }
        plates.push(Plane { name, ink });
    }
    Ok(Rendered {
        width: psd.width,
        height: psd.height,
        bits: psd.bits,
        plates,
        rgb: None,
        composite: None,
    })
}

// ---------- PNG ----------

/// PNG raster: grey is a plate, RGB is three colourant channels (255 − v).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PngImage {
    Gray(Gray),
    Rgb {
        width: u32,
        height: u32,
        channels: [Vec<u8>; 3],
    },
}

impl PngImage {
    /// RGB raster (`R`, `G`, `B`); grey — `None`.
    pub fn into_rgb(self) -> Option<Rendered> {
        let PngImage::Rgb {
            width,
            height,
            channels: [r, g, b],
        } = self
        else {
            return None;
        };
        Some(Rendered {
            width,
            height,
            bits: Bits::Eight,
            plates: Vec::new(),
            rgb: Some(
                [(b"R", r), (b"G", g), (b"B", b)]
                    .into_iter()
                    .map(|(name, ink)| Plane {
                        name: name.to_vec(),
                        ink: Samples::U8(ink),
                    })
                    .collect(),
            ),
            composite: None,
        })
    }
}

/// PNG through `png`: grey of 8 or 16 bit — a plate (max − v); RGB of 8 bit — channels; RGBA — only
/// with alpha 255 everywhere, otherwise `Alpha`; the rest — `Unsupported`.
pub fn png(data: &[u8], max_pixels: u64) -> Result<PngImage, ReadError> {
    let limits = png::Limits {
        bytes: usize::try_from(max_pixels.saturating_mul(8)).unwrap_or(usize::MAX),
    };
    let decoder = png::Decoder::new_with_limits(Cursor::new(data), limits);
    let mut reader = decoder
        .read_info()
        .map_err(|e| unreadable(format!("PNG: {e}")))?;
    let (width, height, planes) = {
        let info = reader.info();
        let planes = match info.color_type {
            png::ColorType::Rgb | png::ColorType::Rgba => 3,
            _ => 1,
        };
        (info.width, info.height, planes)
    };
    // RGB is three planes: the limit is counted as 3·w·h.
    let area = over_limit(width, height, max_pixels / planes)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| unreadable("PNG is too large"))?;
    let mut buffer = vec![0; size];
    let frame = reader
        .next_frame(&mut buffer)
        .map_err(|e| unreadable(format!("PNG: {e}")))?;
    reader
        .finish()
        .map_err(|e| unreadable(format!("PNG: {e}")))?;
    let pixels = buffer
        .get(..frame.buffer_size())
        .ok_or_else(|| unreadable("PNG is truncated"))?;
    use png::{BitDepth, ColorType};
    match (frame.color_type, frame.bit_depth) {
        (ColorType::Grayscale, BitDepth::Eight) => Ok(PngImage::Gray(Gray {
            width,
            height,
            ink: samples(pixels, Bits::Eight, true, true),
        })),
        (ColorType::Grayscale, BitDepth::Sixteen) => Ok(PngImage::Gray(Gray {
            width,
            height,
            ink: samples(pixels, Bits::Sixteen, true, true),
        })),
        (ColorType::Rgb | ColorType::Rgba, BitDepth::Eight) => {
            let step = if frame.color_type == ColorType::Rgb {
                3
            } else {
                4
            };
            if pixels.len() != area * step {
                return Err(unreadable("PNG: buffer size"));
            }
            let mut channels = [
                Vec::with_capacity(area),
                Vec::with_capacity(area),
                Vec::with_capacity(area),
            ];
            for pixel in pixels.chunks_exact(step) {
                if let [r, g, b, rest @ ..] = pixel {
                    if rest.iter().any(|&alpha| alpha != 255) {
                        return Err(ReadError {
                            kind: ReadErrorKind::Alpha,
                            message: "PNG with alpha below 255".into(),
                        });
                    }
                    let [cr, cg, cb] = &mut channels;
                    cr.push(255 - r);
                    cg.push(255 - g);
                    cb.push(255 - b);
                }
            }
            Ok(PngImage::Rgb {
                width,
                height,
                channels,
            })
        }
        (color, depth) => Err(unsupported(format!("PNG {color:?} {depth:?}"))),
    }
}

#[cfg(test)]
pub(crate) mod tests;
