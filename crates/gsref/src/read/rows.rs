//! Reference planes by bands of rows.
//!
//! [`PlaneRows`] opens one file of a page — a `tiffsep` plate, its composite or the
//! channels of a `psdcmyk16` PSD — with the header checks of the whole readers
//! ([`super::tiff`], [`super::tiff_composite`], [`super::psd`]): everything that needs no
//! unpacking is checked at open, a broken LZW strip fails when its rows are read.
//! [`PageRows`] puts the files of a page together as the cache does for whole planes.
//! Bands `[y, y + n)` are read in any order and of any height; stacked in order, they
//! equal the whole readers byte for byte.
//!
//! Memory: offsets and lengths of strips (16 bytes a strip at most) and, for each LZW
//! plane, the largest packed strip and one unpacked strip, reserved at open and never
//! grown. Uncompressed files and PSD are read at row offsets. A band is the caller's
//! memory. The pixel limit of the whole readers does not apply: the limit here is
//! `max_bytes`.
use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;
use std::io::{Read, Seek, SeekFrom};

use sha2::{Digest, Sha256};

use super::{
    At, ReadError, ReadErrorKind, Strips, Tiff, composite_head, extend_samples, lzw_strip,
    plate_head, psd_head, unreadable,
};
use crate::inks::{self, PROCESS};
use crate::{Bits, Samples};

/// A file of a page: readable, seekable and movable between threads.
pub trait Source: Read + Seek + Send {}

impl<T: Read + Seek + Send> Source for T {}

/// Opens a file of the page by its logical name (`p1(Cyan).tif`, `p1.tif`, `p1.psd`).
pub type Opener<'a> = dyn FnMut(&[u8]) -> Result<Box<dyn Source>, ReadError> + 'a;

/// Block of the pass over an unnamed PSD channel (R5).
const BLANK_BLOCK: usize = 1 << 20;

/// Least bound on one read of a header (IFD, tag array, PSD resources); above it, the
/// bound is `max_bytes`.
const HEADER_READ: u64 = 1 << 20;

fn limit(message: impl Into<String>) -> ReadError {
    ReadError {
        kind: ReadErrorKind::Limit,
        message: message.into(),
    }
}

fn io_failure(error: std::io::Error) -> ReadError {
    unreadable(format!("read: {error}"))
}

/// A seekable file as a source of header bytes: one read a call.
struct Stream<'a, R> {
    file: RefCell<&'a mut R>,
    size: u64,
    max_read: u64,
}

impl<R: Read + Seek> At for Stream<'_, R> {
    fn size(&self) -> u64 {
        self.size
    }

    fn fetch(&self, at: u64, len: usize) -> Result<Cow<'_, [u8]>, ReadError> {
        if len as u64 > self.max_read {
            return Err(limit(format!(
                "header read of {len} bytes over {}",
                self.max_read
            )));
        }
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(len)
            .map_err(|_| limit("no memory for a header read"))?;
        buffer.resize(len, 0);
        let mut file = self
            .file
            .try_borrow_mut()
            .map_err(|_| unreadable("header source busy"))?;
        file.seek(SeekFrom::Start(at)).map_err(io_failure)?;
        file.read_exact(&mut buffer).map_err(io_failure)?;
        Ok(Cow::Owned(buffer))
    }
}

/// Where the rows of one plane lie.
enum Layout {
    /// Uncompressed: start of each strip (a PSD plane is one strip).
    Raw { starts: Vec<u64> },
    /// LZW: strips and the last strip read, packed and unpacked.
    Lzw {
        starts: Vec<u64>,
        counts: Vec<u64>,
        packed: Vec<u8>,
        unpacked: Vec<u8>,
        strip: Option<usize>,
    },
}

impl Layout {
    fn held_bytes(&self) -> u64 {
        let bytes = |len: usize| len as u64;
        match self {
            Layout::Raw { starts } => bytes(starts.capacity()) * 8,
            Layout::Lzw {
                starts,
                counts,
                packed,
                unpacked,
                ..
            } => {
                (bytes(starts.capacity()) + bytes(counts.capacity())) * 8
                    + bytes(packed.capacity())
                    + bytes(unpacked.capacity())
            }
        }
    }
}

/// One file of a page read by rows: a TIFF plate, a TIFF composite (C, M, Y, K by pixel,
/// ink as is) or the channels of a PSD (planes in channel order).
pub struct PlaneRows<R> {
    file: R,
    width: u32,
    height: u32,
    bits: Bits,
    big: bool,
    invert: bool,
    /// Bytes of one row of a plane in the file.
    row: usize,
    rows_per_strip: u64,
    /// TIFF (strips) or PSD (planes at row offsets).
    tiff: bool,
    names: Vec<Vec<u8>>,
    planes: Vec<Layout>,
    bound: u64,
}

impl<R> fmt::Debug for PlaneRows<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlaneRows")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bits", &self.bits)
            .field("planes", &self.planes.len())
            .field("rows_per_strip", &self.rows_per_strip)
            .field("bound", &self.bound)
            .finish()
    }
}

impl<R: Read + Seek> PlaneRows<R> {
    /// Open a plate (the checks of [`super::tiff`]); `Limit` if its memory (R3) is over
    /// `max_bytes`.
    pub fn tiff(file: R, max_bytes: u64) -> Result<Self, ReadError> {
        Self::open_tiff(file, max_bytes, false)
    }

    /// Open a `tiffsep` composite (the checks of [`super::tiff_composite`]).
    pub fn tiff_composite(file: R, max_bytes: u64) -> Result<Self, ReadError> {
        Self::open_tiff(file, max_bytes, true)
    }

    fn open_tiff(mut file: R, max_bytes: u64, composite: bool) -> Result<Self, ReadError> {
        let size = file.seek(SeekFrom::End(0)).map_err(io_failure)?;
        let (head, strips, big) = {
            let stream = Stream {
                file: RefCell::new(&mut file),
                size,
                max_read: max_bytes.max(HEADER_READ),
            };
            let big = size > 0 && stream.fetch(0, 1)?.first() == Some(&b'M');
            let tiff = Tiff { src: &stream, big };
            let entries = tiff.entries()?;
            let head = match composite {
                false => plate_head(&tiff, &entries)?,
                true => composite_head(&tiff, &entries)?,
            };
            let total = u64::from(head.width)
                .saturating_mul(u64::from(head.height))
                .saturating_mul(head.channels as u64)
                .saturating_mul(u64::from(head.bits.depth() / 8));
            let strips = Strips::read(&tiff, &entries, head.height, total, head.compression)?;
            (head, strips, big)
        };
        let row = head.row().ok_or_else(|| unreadable("row too long"))?;
        let mut largest = 0;
        for k in 0..strips.offsets.len() {
            let span = strips.span(k, head.height, row, size, head.compression)?;
            largest = largest.max(span.len);
        }
        let lzw = head.compression == 5;
        let count = strips.offsets.len() as u64;
        let unpacked = strips
            .rows_per_strip
            .min(u64::from(head.height))
            .saturating_mul(row as u64);
        let bound = match lzw {
            false => count.saturating_mul(8),
            true => count
                .saturating_mul(16)
                .saturating_add(largest as u64)
                .saturating_add(unpacked),
        };
        if bound > max_bytes {
            return Err(limit(format!(
                "{}×{}: {bound} bytes to read by rows, over {max_bytes}",
                head.width, head.height
            )));
        }
        let Strips {
            rows_per_strip,
            offsets,
            counts,
        } = strips;
        let layout = match lzw {
            false => Layout::Raw { starts: offsets },
            true => {
                let reserve = |len: u64| -> Result<Vec<u8>, ReadError> {
                    let mut buffer = Vec::new();
                    usize::try_from(len)
                        .ok()
                        .and_then(|len| buffer.try_reserve_exact(len).ok())
                        .ok_or_else(|| limit("no memory for an LZW strip"))?;
                    Ok(buffer)
                };
                Layout::Lzw {
                    starts: offsets,
                    counts,
                    packed: reserve(largest as u64)?,
                    unpacked: reserve(unpacked)?,
                    strip: None,
                }
            }
        };
        Ok(Self {
            file,
            width: head.width,
            height: head.height,
            bits: head.bits,
            big,
            invert: head.invert,
            row,
            rows_per_strip,
            tiff: true,
            names: Vec::new(),
            planes: vec![layout],
            bound,
        })
    }

    /// Open the channels of a PSD (the checks of [`super::psd`]): the file must end right
    /// after the channels.
    pub fn psd(mut file: R, max_bytes: u64) -> Result<Self, ReadError> {
        let size = file.seek(SeekFrom::End(0)).map_err(io_failure)?;
        let head = {
            let stream = Stream {
                file: RefCell::new(&mut file),
                size,
                max_read: max_bytes.max(HEADER_READ),
            };
            psd_head(&stream)?
        };
        let depth = usize::from(head.bits.depth() / 8);
        let row = (head.width as usize)
            .checked_mul(depth)
            .ok_or_else(|| unreadable("raster too large"))?;
        let plane = (row as u64)
            .checked_mul(u64::from(head.height))
            .ok_or_else(|| unreadable("raster too large"))?;
        let end = (head.channels as u64)
            .checked_mul(plane)
            .and_then(|bytes| bytes.checked_add(head.data_start as u64));
        match end {
            Some(end) if end == size => {}
            Some(end) if end < size => return Err(unreadable("extra bytes after the channels")),
            _ => return Err(unreadable("PSD truncated")),
        }
        let bound = (head.channels as u64).saturating_mul(8);
        if bound > max_bytes {
            return Err(limit(format!("{bound} bytes over {max_bytes}")));
        }
        let planes = (0..head.channels as u64)
            .map(|c| Layout::Raw {
                starts: vec![head.data_start as u64 + c * plane],
            })
            .collect();
        Ok(Self {
            file,
            width: head.width,
            height: head.height,
            bits: head.bits,
            big: true,
            invert: true,
            row,
            rows_per_strip: u64::from(head.height),
            tiff: false,
            names: PROCESS
                .iter()
                .map(|p| p.to_vec())
                .chain(head.names)
                .collect(),
            planes,
            bound,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn bits(&self) -> Bits {
        self.bits
    }

    /// RowsPerStrip of a TIFF (`u32::MAX` without the tag); `None` for a PSD.
    pub fn rows_per_strip(&self) -> Option<u64> {
        self.tiff.then_some(self.rows_per_strip)
    }

    /// Planes of the file: 1 for a TIFF, the channels for a PSD.
    pub fn planes(&self) -> usize {
        self.planes.len()
    }

    /// Channel names of a PSD: process, then spots (resource 1006); empty for a TIFF.
    pub fn names(&self) -> &[Vec<u8>] {
        &self.names
    }

    /// Bytes one row of one plane takes in a band.
    pub fn row_bytes(&self) -> u64 {
        self.row as u64
    }

    /// Memory of the reader by R3: arrays and LZW strips.
    pub fn bound(&self) -> u64 {
        self.bound
    }

    /// Sum of `capacity()` of the buffers held.
    pub fn held_bytes(&self) -> u64 {
        self.planes.iter().map(Layout::held_bytes).sum()
    }

    /// Rows `y..y + n` of plane `plane` into `out` (its contents are replaced).
    pub fn read(
        &mut self,
        plane: usize,
        y: u32,
        n: u32,
        out: &mut Samples,
    ) -> Result<(), ReadError> {
        if n == 0 || u64::from(y) + u64::from(n) > u64::from(self.height) {
            return Err(unreadable(format!(
                "rows {y}+{n} outside height {}",
                self.height
            )));
        }
        match (&mut *out, self.bits) {
            (Samples::U8(values), Bits::Eight) => values.clear(),
            (Samples::U16(values), Bits::Sixteen) => values.clear(),
            (slot, bits) => *slot = Samples::blank(bits, 0),
        }
        // The whole band at once: growth by strips would double the capacity past
        // n × row bytes.
        let total = u64::from(n)
            .checked_mul(self.row as u64)
            .and_then(|b| usize::try_from(b).ok())
            .ok_or_else(|| limit("band too large"))?;
        match out {
            Samples::U8(values) => values.try_reserve_exact(total),
            Samples::U16(values) => values.try_reserve_exact(total / 2),
        }
        .map_err(|_| limit("no memory for the band"))?;
        let Self {
            file,
            planes,
            row,
            rows_per_strip,
            height,
            big,
            invert,
            ..
        } = self;
        let layout = planes
            .get_mut(plane)
            .ok_or_else(|| unreadable(format!("no plane {plane}")))?;
        let (row, rps, height) = (*row as u64, *rows_per_strip, u64::from(*height));
        let missing = || unreadable("strip outside the file");
        let mut y = u64::from(y);
        let end = y + u64::from(n);
        while y < end {
            let first = y / rps * rps;
            let k = usize::try_from(y / rps).map_err(|_| missing())?;
            let stop = end.min(first.saturating_add(rps));
            let skip = (y - first) * row;
            let len = (stop - y) * row;
            match layout {
                Layout::Raw { starts } => {
                    let start = starts.get(k).ok_or_else(missing)?;
                    read_raw(file, start + skip, len, out, *big, *invert)?;
                }
                Layout::Lzw {
                    starts,
                    counts,
                    packed,
                    unpacked,
                    strip,
                } => {
                    if *strip != Some(k) {
                        *strip = None;
                        let (start, count) =
                            starts.get(k).zip(counts.get(k)).ok_or_else(missing)?;
                        let count = usize::try_from(*count).map_err(|_| missing())?;
                        packed.clear();
                        packed.resize(count, 0);
                        file.seek(SeekFrom::Start(*start)).map_err(io_failure)?;
                        file.read_exact(packed).map_err(io_failure)?;
                        unpacked.clear();
                        let expected = usize::try_from((height - first).min(rps) * row)
                            .map_err(|_| missing())?;
                        lzw_strip(packed, expected, unpacked)?;
                        *strip = Some(k);
                    }
                    let bytes = usize::try_from(skip)
                        .ok()
                        .zip(usize::try_from(skip + len).ok())
                        .and_then(|(a, b)| unpacked.get(a..b))
                        .ok_or_else(missing)?;
                    extend_samples(out, bytes, *big, *invert);
                }
            }
            y = stop;
        }
        Ok(())
    }

    /// Whether PSD channel `plane` has no ink: one pass in blocks of 1 MiB at most (R5).
    fn blank(&mut self, plane: usize) -> Result<bool, ReadError> {
        let start = match self.planes.get(plane) {
            Some(Layout::Raw { starts }) if !self.tiff => starts.first().copied(),
            _ => None,
        }
        .ok_or_else(|| unreadable(format!("no PSD channel {plane}")))?;
        let mut left = (self.row as u64).saturating_mul(u64::from(self.height));
        let mut block =
            vec![0u8; usize::try_from(left).map_or(BLANK_BLOCK, |l| l.min(BLANK_BLOCK))];
        let no_ink = if self.invert { 0xff } else { 0 };
        self.file.seek(SeekFrom::Start(start)).map_err(io_failure)?;
        while left > 0 {
            let take = usize::try_from(left).map_or(block.len(), |l| l.min(block.len()));
            let part = block.get_mut(..take).ok_or_else(|| unreadable("block"))?;
            self.file.read_exact(part).map_err(io_failure)?;
            if part.iter().any(|&b| b != no_ink) {
                return Ok(false);
            }
            left -= take as u64;
        }
        Ok(true)
    }
}

/// Append `len` bytes of the file at `at` to `out` as ink.
fn read_raw<R: Read + Seek>(
    file: &mut R,
    at: u64,
    len: u64,
    out: &mut Samples,
    big: bool,
    invert: bool,
) -> Result<(), ReadError> {
    file.seek(SeekFrom::Start(at)).map_err(io_failure)?;
    let len = usize::try_from(len).map_err(|_| limit("band too large"))?;
    match out {
        Samples::U8(values) => {
            let start = values.len();
            values
                .try_reserve(len)
                .map_err(|_| limit("no memory for the band"))?;
            values.resize(start + len, 0);
            let tail = values.get_mut(start..).unwrap_or_default();
            file.read_exact(tail).map_err(io_failure)?;
            if invert {
                tail.iter_mut().for_each(|v| *v = 255 - *v);
            }
        }
        Samples::U16(_) => {
            let mut chunk = [0u8; 1 << 16];
            let mut left = len;
            while left > 0 {
                let take = left.min(chunk.len());
                let part = chunk.get_mut(..take).unwrap_or_default();
                file.read_exact(part).map_err(io_failure)?;
                extend_samples(out, part, big, invert);
                left -= take;
            }
        }
    }
    Ok(())
}

/// Why a page cannot be put together.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PageError {
    /// The files are not those the device writes (`gs.inks`).
    Inks,
    Read(ReadError),
}

impl From<ReadError> for PageError {
    fn from(error: ReadError) -> Self {
        Self::Read(error)
    }
}

/// Rows `y..y + rows` of all planes of a page; buffers are reused from read to read.
#[derive(Debug, Default)]
pub struct Band {
    pub(crate) y: u32,
    pub(crate) rows: u32,
    pub(crate) planes: Vec<Samples>,
    pub(crate) composite: Option<Vec<u8>>,
}

impl Band {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn y(&self) -> u32 {
        self.y
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// Ink of the planes in the order of [`PageRows::names`].
    pub fn planes(&self) -> &[Samples] {
        &self.planes
    }

    /// C, M, Y, K by pixel, ink as is; `None` without a composite.
    pub fn composite(&self) -> Option<&[u8]> {
        self.composite.as_deref()
    }
}

/// A file of a page opened for rows.
type PageFile = PlaneRows<Box<dyn Source>>;

/// Hashes of the planes (in the order of [`PageRows::names`]) and of the composite.
pub type PageHashes = (Vec<[u8; 32]>, Option<[u8; 32]>);

/// A page of the reference read by rows: the planes in the order of `Rendered::plates`
/// and, for `tiffsep`, the composite.
pub struct PageRows {
    width: u32,
    height: u32,
    bits: Bits,
    files: Vec<PageFile>,
    /// Name, file and plane in the file.
    planes: Vec<(Vec<u8>, usize, usize)>,
    composite: Option<(PageFile, Vec<[u16; 4]>)>,
    max_bytes: u64,
}

impl fmt::Debug for PageRows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageRows")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bits", &self.bits)
            .field(
                "planes",
                &self.names().map(inks::encode).collect::<Vec<_>>(),
            )
            .field("composite", &self.composite())
            .field("max_bytes", &self.max_bytes)
            .finish()
    }
}

impl PageRows {
    /// A `tiffsep` page as the cache loads it: plates by [`inks::tiffsep_plates`], of one
    /// size and 8 bits; with `composite` (the `%%SeparationColor` numbers, one a spot) —
    /// the composite `p1.tif` of the same size.
    pub fn tiffsep(
        names: &[Vec<u8>],
        spots: &[Vec<u8>],
        composite: Option<&[[u16; 4]]>,
        max_bytes: u64,
        open: &mut Opener<'_>,
    ) -> Result<Self, PageError> {
        let plates = inks::tiffsep_plates(names, spots).ok_or(PageError::Inks)?;
        let mut page = Self {
            width: 0,
            height: 0,
            bits: Bits::Eight,
            files: Vec::with_capacity(plates.len()),
            planes: Vec::with_capacity(plates.len()),
            composite: None,
            max_bytes,
        };
        let mut size = None;
        for plate in plates {
            let file = PlaneRows::tiff(open(&plate.file)?, page.room())?;
            let dims = (file.width, file.height);
            if *size.get_or_insert(dims) != dims {
                return Err(unreadable("plates of different sizes").into());
            }
            if file.bits != Bits::Eight {
                return Err(unreadable("tiffsep plate is not 8 bits").into());
            }
            page.planes.push((plate.name, page.files.len(), 0));
            page.files.push(file);
        }
        let (width, height) = size.ok_or(PageError::Inks)?;
        (page.width, page.height) = (width, height);
        if let Some(colors) = composite {
            if colors.len() != spots.len() {
                return Err(unreadable("%%SeparationColor numbers are not one a spot").into());
            }
            let file = PlaneRows::tiff_composite(open(b"p1.tif")?, page.room())?;
            if (file.width, file.height) != (width, height) {
                return Err(unreadable("composite of another size than the plates").into());
            }
            page.composite = Some((file, colors.to_vec()));
        }
        Ok(page)
    }

    /// A `psdcmyk16` page as `psd_rendered` makes it: 16 bits; an unnamed channel without
    /// ink is dropped (R5), with ink — a plane with an empty name.
    pub fn psdcmyk16(
        names: &[Vec<u8>],
        max_bytes: u64,
        open: &mut Opener<'_>,
    ) -> Result<Self, PageError> {
        if names != [b"p1.psd".to_vec()] {
            return Err(PageError::Inks);
        }
        let mut file = PlaneRows::psd(open(b"p1.psd")?, max_bytes)?;
        if file.bits != Bits::Sixteen {
            return Err(unreadable("PSD is not 16 bits").into());
        }
        let names = file.names.clone();
        let mut planes = Vec::with_capacity(names.len());
        for (k, name) in names.into_iter().enumerate() {
            if name.is_empty() && file.blank(k)? {
                continue;
            }
            planes.push((name, 0, k));
        }
        Ok(Self {
            width: file.width,
            height: file.height,
            bits: Bits::Sixteen,
            files: vec![file],
            planes,
            composite: None,
            max_bytes,
        })
    }

    fn room(&self) -> u64 {
        self.max_bytes.saturating_sub(self.bound())
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn bits(&self) -> Bits {
        self.bits
    }

    /// Plane names in the order of `Rendered::plates`.
    pub fn names(&self) -> impl Iterator<Item = &[u8]> {
        self.planes.iter().map(|(name, _, _)| name.as_slice())
    }

    /// The `%%SeparationColor` numbers if the page has a composite.
    pub fn composite(&self) -> Option<&[[u16; 4]]> {
        self.composite.as_ref().map(|(_, colors)| colors.as_slice())
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Memory of the readers by R3.
    pub fn bound(&self) -> u64 {
        let files: u64 = self.files.iter().map(PlaneRows::bound).sum();
        files + self.composite.as_ref().map_or(0, |(file, _)| file.bound())
    }

    /// Bytes of one row of all planes and the composite in a band.
    pub fn row_bytes(&self) -> u64 {
        let planes: u64 = self
            .planes
            .iter()
            .filter_map(|(_, file, _)| self.files.get(*file))
            .map(PlaneRows::row_bytes)
            .sum();
        planes
            + self
                .composite
                .as_ref()
                .map_or(0, |(file, _)| file.row_bytes())
    }

    /// Sum of `capacity()` of the buffers of the readers (a band not included).
    pub fn held_bytes(&self) -> u64 {
        let files: u64 = self.files.iter().map(PlaneRows::held_bytes).sum();
        files
            + self
                .composite
                .as_ref()
                .map_or(0, |(file, _)| file.held_bytes())
    }

    /// Rows `y..y + n` of all planes into `band`. `Limit` if [`PageRows::bound`] plus the
    /// band is over `max_bytes`.
    pub fn read(&mut self, y: u32, n: u32, band: &mut Band) -> Result<(), ReadError> {
        if n == 0 || u64::from(y) + u64::from(n) > u64::from(self.height) {
            return Err(unreadable(format!(
                "rows {y}+{n} outside height {}",
                self.height
            )));
        }
        let need = self
            .bound()
            .saturating_add(u64::from(n).saturating_mul(self.row_bytes()));
        if need > self.max_bytes {
            return Err(limit(format!(
                "band of {n} rows: {need} bytes over {}",
                self.max_bytes
            )));
        }
        band.planes.truncate(self.planes.len());
        while band.planes.len() < self.planes.len() {
            band.planes.push(Samples::blank(self.bits, 0));
        }
        for (slot, (_, file, plane)) in band.planes.iter_mut().zip(&self.planes) {
            let file = self
                .files
                .get_mut(*file)
                .ok_or_else(|| unreadable("no file"))?;
            file.read(*plane, y, n, slot)?;
        }
        band.composite = match &mut self.composite {
            Some((file, _)) => {
                let mut cmyk = Samples::U8(band.composite.take().unwrap_or_default());
                file.read(0, y, n, &mut cmyk)?;
                match cmyk {
                    Samples::U8(values) => Some(values),
                    Samples::U16(_) => None,
                }
            }
            None => None,
        };
        (band.y, band.rows) = (y, n);
        Ok(())
    }

    /// One pass over the page by bands of `rows`: the hash of each plane (as
    /// `plane_hash`) and of the composite (as `composite_hash`).
    pub fn hashes(&mut self, rows: u32) -> Result<PageHashes, ReadError> {
        let (width, height, bits) = (self.width, self.height, self.bits);
        let mut planes: Vec<PlaneHasher> = self
            .planes
            .iter()
            .map(|(name, _, _)| PlaneHasher::new(name, width, height, bits))
            .collect();
        let mut composite = self
            .composite
            .as_ref()
            .map(|_| CompositeHasher::new(width, height));
        let mut band = Band::new();
        let mut y = 0;
        while y < height {
            let n = rows.max(1).min(height - y);
            self.read(y, n, &mut band)?;
            for (hasher, samples) in planes.iter_mut().zip(band.planes()) {
                hasher.update(samples);
            }
            if let (Some(hasher), Some(cmyk)) = (&mut composite, band.composite()) {
                hasher.update(cmyk);
            }
            y += n;
        }
        Ok((
            planes.into_iter().map(PlaneHasher::finish).collect(),
            composite.map(CompositeHasher::finish),
        ))
    }
}

/// sha256 of a plane fed by bands; equals `plane_hash` of the whole plane.
pub struct PlaneHasher(Sha256);

impl PlaneHasher {
    pub fn new(name: &[u8], width: u32, height: u32, bits: Bits) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"gsref-plane-1");
        let name_len = u32::try_from(name.len()).unwrap_or(u32::MAX);
        hasher.update(name_len.to_be_bytes());
        hasher.update(name);
        hasher.update(width.to_be_bytes());
        hasher.update(height.to_be_bytes());
        hasher.update([bits.depth()]);
        Self(hasher)
    }

    /// Next samples of the plane, in order.
    pub fn update(&mut self, samples: &Samples) {
        match samples {
            Samples::U8(values) => self.0.update(values),
            Samples::U16(values) => {
                let mut buffer = [0u8; 1 << 12];
                for chunk in values.chunks(buffer.len() / 2) {
                    for (pair, value) in buffer.as_chunks_mut::<2>().0.iter_mut().zip(chunk) {
                        *pair = value.to_be_bytes();
                    }
                    self.0
                        .update(buffer.get(..chunk.len() * 2).unwrap_or_default());
                }
            }
        }
    }

    pub fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

/// sha256 of a composite fed by bands; equals `composite_hash` of the whole composite.
pub struct CompositeHasher(Sha256);

impl CompositeHasher {
    pub fn new(width: u32, height: u32) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"gsref-composite-1");
        hasher.update(width.to_be_bytes());
        hasher.update(height.to_be_bytes());
        Self(hasher)
    }

    /// Next C, M, Y, K bytes, in order.
    pub fn update(&mut self, cmyk: &[u8]) {
        self.0.update(cmyk);
    }

    pub fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
