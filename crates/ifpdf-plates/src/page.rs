//! The page row sink: the rows of all plates in order — all at once or by bands — are written to
//! the plate files and the composite file (the caller's `Write + Seek`).
//!
//! TIFF strips of all files are compressed in parallel: a task is 'file × TIFF strip', every thread
//! has its own LZW encoder, the write to a file is in the order of strips by one thread; the bytes
//! are the same as with one thread (each TIFF strip is an independent LZW: `begin` resets the
//! table). A 1-bit plate is a TIFF too: its rows go through a halftone screen in the task of their
//! strip. PNG and JPEG are sequential encoders: a task is 'file × call', files go in parallel. A
//! TIFF strip that the call did not finish waits for the next one in the file's row buffer.
//!
//!
//! The byte ceiling is shared by the page ([`crate::out`]).

use std::io::{Seek, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use crate::composite::{composite_row8, composite_row16};
use crate::error::Error;
use crate::jpeg_gray::JpegFile;
use crate::lzw::Lzw;
use crate::onebit::{OneBitCompression, PACKBITS_ROW, file_polarity, onebit_strip, strip_bound};
use crate::out::{Budget, Out};
use crate::pam::PamFile;
use crate::png_gray::PngFile;
use crate::psd::{PsdChannels, PsdFile};
use crate::screen::Screen;
use crate::tiff::{Layout, Strip, TiffFile};
use crate::{Bits, Equivalent, Ink, TiffCompression};

/// A page plate: the bit depth and the CMYK equivalent for the composite (`None` means it is not in
/// the composite).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlateSpec {
    pub bits: Bits,
    pub equivalent: Option<Equivalent>,
}

/// File format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileFormat {
    /// TIFF; BigTIFF when the file is larger than 2³² − 1 bytes.
    Tiff(TiffCompression),
    /// PNG gray.
    Png,
    /// JPEG: a plate is gray 8 bits; the composite is CMYK 8 bits, 255 − ink, an ICC profile in
    /// APP2 (`jpegcmyk`).
    Jpeg {
        /// Quality 1…100.
        quality: u8,
    },
    /// PAM CMYK 8 bits: composite only.
    Pam,
    /// PSD CMYK: the channels of all plates [`FileSpec::psd`] in one file, `FileContent::Composite`
    /// (`psdcmyk`, `psdcmyk16`).
    Psd,
    /// A 1-bit TIFF of one plate of 8 or 16 bits through the screen [`FileSpec::screen`]
    /// (`tiffsep1`): the bytes of [`crate::tiff_bilevel`] of the screened plane. A file over 2³² −
    /// 1 bytes becomes BigTIFF where it stands.
    Bilevel(OneBitCompression),
}

/// What is in the file: a gray plate with a number, or a CMYK composite: TIFF, PAM and JPEG 8 bits
/// by the equivalents; so is TIFF 16 bits, from 16-bit plates; for PSD, the channels of
/// [`FileSpec::psd`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileContent {
    Plate(usize),
    Composite,
}

/// A page file: the content, the format and the sink.
pub struct FileSpec<W> {
    pub content: FileContent,
    pub format: FileFormat,
    pub out: W,
    /// ICC profile: TIFF uses tag 34675 (composite `tiff32nc`); a JPEG composite uses APP2 markers;
    /// PSD uses resource 1039; a plate JPEG uses APP2, a plate PNG uses `iCCP` named
    /// [`FileSpec::icc_name`].
    pub icc: Option<Arc<[u8]>>,
    /// Name of the PNG `iCCP` profile; the keyword is made of it by [`crate::png_keyword`].
    pub icc_name: Option<Arc<[u8]>>,
    /// PSD channels: only with [`FileFormat::Psd`].
    pub psd: Option<Arc<PsdChannels>>,
    /// Resolution pair of this file, overriding the page pair (PSD 1005 at a downscale);
    /// each axis finite and above 0. `None` — the page pair.
    pub resolution: Option<[f64; 2]>,
    /// The halftone screen of the plate: with [`FileFormat::Bilevel`] and only with it. A screen
    /// takes up to 16 MB, so the files of an ink share it.
    pub screen: Option<Arc<Screen>>,
    /// For tests only: BigTIFF at any size.
    #[doc(hidden)]
    pub force_big: bool,
}

impl<W> FileSpec<W> {
    /// A file without test flags.
    pub fn new(content: FileContent, format: FileFormat, out: W) -> Self {
        FileSpec {
            content,
            format,
            out,
            icc: None,
            icc_name: None,
            psd: None,
            resolution: None,
            screen: None,
            force_big: false,
        }
    }

    /// A file with an ICC profile (TIFF, JPEG composite, PSD). A plate PNG also needs
    /// [`FileSpec::with_icc_name`] for its `iCCP` keyword; without it the writer refuses with
    /// [`Error::Usage`].
    pub fn with_icc(mut self, icc: Arc<[u8]>) -> Self {
        self.icc = Some(icc);
        self
    }

    /// File with the name of its PNG `iCCP` profile.
    pub fn with_icc_name(mut self, name: Arc<[u8]>) -> Self {
        self.icc_name = Some(name);
        self
    }

    /// A PSD file with the channels `channels`.
    pub fn with_psd(mut self, channels: Arc<PsdChannels>) -> Self {
        self.psd = Some(channels);
        self
    }

    /// File with its own resolution pair (rx, ry) in ppi, overriding the page pair of
    /// [`PageWriter::with_resolution`]. Checked when the writer opens: each axis finite and
    /// above 0 — not at least 1 as the page pair, because gs writes PSD 1005 below 1
    /// (Letter at `-r2`, factor 2).
    pub fn with_resolution(mut self, resolution: [f64; 2]) -> Self {
        self.resolution = Some(resolution);
        self
    }

    /// A 1-bit file ([`FileFormat::Bilevel`]) with its halftone screen.
    pub fn with_screen(mut self, screen: Arc<Screen>) -> Self {
        self.screen = Some(screen);
        self
    }
}

/// A sequential encoder (PNG, JPEG).
enum Serial<W: Write + Seek + 'static> {
    Png(Box<PngFile<W>>),
    Jpeg(JpegFile<W>),
    Pam(PamFile<W>),
    Psd(PsdFile<W>),
}

impl<W: Write + Seek + 'static> Serial<W> {
    fn row(&mut self, data: &[u8]) -> Result<(), Error> {
        match self {
            Serial::Png(file) => file.row(data),
            Serial::Jpeg(file) => file.row(data),
            Serial::Pam(file) => file.row(data),
            Serial::Psd(file) => file.row(data),
        }
    }

    /// The end of a call: PSD writes the call's rows by channels.
    fn end_call(&mut self) -> Result<(), Error> {
        match self {
            Serial::Psd(file) => file.flush(),
            _ => Ok(()),
        }
    }

    fn finish(self) -> Result<(W, u64), Error> {
        match self {
            Serial::Png(file) => (*file).finish(),
            Serial::Jpeg(file) => file.finish(),
            Serial::Pam(file) => file.finish(),
            Serial::Psd(file) => file.finish(),
        }
    }
}

/// How a file row is assembled from plates.
#[derive(Clone, Debug)]
enum Fill {
    /// A grey plate: 255 − v (65535 − v).
    Plate(usize),
    /// An 8-bit composite by equivalents (`tiffsep`); `invert` — 255 − value (JPEG CMYK).
    Composite8 { invert: bool },
    /// A 16-bit composite: process plates C, M, Y, K interleaved, the value is the ink.
    Composite16([Option<usize>; 4]),
    /// A 16-bit composite by equivalents, spot inks among them.
    Sums16,
    /// PSD channels: plates in channel order, each as `Plate`.
    Channels(Arc<[usize]>),
    /// A plate through a screen into a packed row, 0 = ink, padding 0.
    Screened(usize, Arc<Screen>),
}

enum State<W: Write + Seek + 'static> {
    Tiff {
        file: TiffFile,
        out: Out<W>,
        /// Rows of an unfinished TIFF strip in file values: from `done × rps` to the start of the
        /// next call.
        pending: Vec<u8>,
    },
    Serial(Mutex<Option<Serial<W>>>),
}

struct File<W: Write + Seek + 'static> {
    fill: Fill,
    /// Row values: 16-bit PNG is big-endian, TIFF is little-endian.
    big_endian: bool,
    row_bytes: usize,
    /// The compression of a 1-bit file, whose rows are packed.
    one_bit: Option<OneBitCompression>,
    state: State<W>,
}

/// The sink of the page rows.
pub struct PageWriter<W: Write + Seek + 'static> {
    width: u32,
    height: u32,
    plates: Vec<PlateSpec>,
    files: Vec<File<W>>,
    threads: usize,
    next_row: u32,
}

/// What the tasks of a file see: read only.
struct View<'a> {
    fill: &'a Fill,
    big_endian: bool,
    row_bytes: usize,
    /// TIFF: rows per strip, compression, the first row of `pending` and `pending` itself.
    rps: usize,
    compression: TiffCompression,
    one_bit: Option<OneBitCompression>,
    pending_from: usize,
    pending: &'a [u8],
}

impl View<'_> {
    /// Row `y` of the strip, held since an earlier call.
    fn held(&self, y: usize) -> Result<&[u8], Error> {
        let at = (y - self.pending_from) * self.row_bytes;
        self.pending
            .get(at..at + self.row_bytes)
            .ok_or_else(|| Error::Codec("band row is missing".into()))
    }
}

/// The call's rows: plates and their bit depths.
struct Rows<'a, 'b> {
    width: usize,
    y0: usize,
    plates: &'a [PlateSpec],
    inks: &'a [Ink<'b>],
}

impl Rows<'_, '_> {
    /// Row `r` (within the call) of plate `i` in file values: 255 − v, 65535 − v.
    fn plate(&self, i: usize, r: usize, big_endian: bool, out: &mut [u8]) {
        let w = self.width;
        match self.inks.get(i) {
            Some(Ink::U8(data)) => {
                let src = data.get(r * w..(r + 1) * w).unwrap_or_default();
                for (dst, v) in out.iter_mut().zip(src) {
                    *dst = 255 - v;
                }
            }
            Some(Ink::U16(data)) => {
                let src = data.get(r * w..(r + 1) * w).unwrap_or_default();
                let pairs = out.as_chunks_mut::<2>().0.iter_mut().zip(src);
                if big_endian {
                    pairs.for_each(|(dst, v)| *dst = (65535 - v).to_be_bytes());
                } else {
                    pairs.for_each(|(dst, v)| *dst = (65535 - v).to_le_bytes());
                }
            }
            Some(Ink::Empty(_)) | None => out.fill(0xFF),
        }
    }

    /// Row `y` (absolute, within the call) of file `view` in file values.
    fn fill(&self, view: &View<'_>, y: usize, out: &mut [u8]) {
        let r = y - self.y0;
        let w = self.width;
        match view.fill {
            Fill::Plate(i) => self.plate(*i, r, view.big_endian, out),
            Fill::Screened(i, screen) => {
                // No ink where the screen gives nothing. The screen goes by the row of the page.
                out.fill(0);
                let (page_row, span) = (y as u32, r * w..(r + 1) * w);
                match self.inks.get(*i) {
                    Some(Ink::U8(data)) => {
                        screen.row(page_row, data.get(span).unwrap_or_default(), out);
                    }
                    Some(Ink::U16(data)) => {
                        screen.row16(page_row, data.get(span).unwrap_or_default(), out);
                    }
                    Some(Ink::Empty(_)) | None => {}
                }
                file_polarity(out, w as u32);
            }
            Fill::Channels(order) => {
                let part = view.row_bytes / order.len().max(1);
                for (chunk, &i) in out.chunks_mut(part.max(1)).zip(order.iter()) {
                    self.plate(i, r, view.big_endian, chunk);
                }
            }
            Fill::Composite16(map) => {
                let channels: Vec<Option<&[u16]>> = map
                    .iter()
                    .map(|i| match i.and_then(|i| self.inks.get(i)) {
                        Some(Ink::U16(data)) => data.get(r * w..(r + 1) * w),
                        _ => None,
                    })
                    .collect();
                for (x, pixel) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                    for (c, dst) in pixel.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                        let v = channels
                            .get(c)
                            .copied()
                            .flatten()
                            .and_then(|row| row.get(x).copied())
                            .unwrap_or(0);
                        *dst = if view.big_endian {
                            v.to_be_bytes()
                        } else {
                            v.to_le_bytes()
                        };
                    }
                }
            }
            Fill::Sums16 => {
                let rows: Vec<(&[u16], Equivalent)> = self
                    .plates
                    .iter()
                    .zip(self.inks)
                    .filter_map(|(spec, ink)| match (spec.equivalent, ink) {
                        (Some(e), Ink::U16(data)) => {
                            Some((data.get(r * w..(r + 1) * w).unwrap_or_default(), e))
                        }
                        _ => None,
                    })
                    .collect();
                let mut row = vec![0u16; w * 4];
                composite_row16(&rows, &mut row);
                for (dst, v) in out.as_chunks_mut::<2>().0.iter_mut().zip(row) {
                    *dst = if view.big_endian {
                        v.to_be_bytes()
                    } else {
                        v.to_le_bytes()
                    };
                }
            }
            Fill::Composite8 { invert } => {
                let rows: Vec<(&[u8], Equivalent)> = self
                    .plates
                    .iter()
                    .zip(self.inks)
                    .filter_map(|(spec, ink)| match (spec.equivalent, ink) {
                        (Some(e), Ink::U8(data)) => {
                            Some((data.get(r * w..(r + 1) * w).unwrap_or_default(), e))
                        }
                        _ => None,
                    })
                    .collect();
                composite_row8(&rows, out);
                if *invert {
                    out.iter_mut().for_each(|v| *v = 255 - *v);
                }
            }
        }
    }
}

/// The resolution by axes is valid: each axis is finite and not less than 1.
pub(crate) fn check_resolution(res: [f64; 2]) -> Result<(), Error> {
    if res.iter().all(|r| r.is_finite() && *r >= 1.0) {
        Ok(())
    } else {
        Err(Error::Usage(format!("resolution {} × {}", res[0], res[1])))
    }
}

/// Resolution pair of one file ([`FileSpec::with_resolution`]): each axis finite and above 0.
pub(crate) fn check_file_resolution(res: [f64; 2]) -> Result<(), Error> {
    if res.iter().all(|r| r.is_finite() && *r > 0.0) {
        Ok(())
    } else {
        Err(Error::Usage(format!(
            "file resolution {} × {}",
            res[0], res[1]
        )))
    }
}

impl<W: Write + Seek + Send + 'static> PageWriter<W> {
    /// A page `width × height` at `ppi`: plates `plates`, files `files`; compression on `threads`
    /// threads; `cap` is the cap on the sum of the file bytes. The file headers are written at
    /// once. The same as [`PageWriter::with_resolution`] with `ppi` on both axes.
    pub fn new(
        width: u32,
        height: u32,
        ppi: u32,
        plates: Vec<PlateSpec>,
        files: Vec<FileSpec<W>>,
        threads: usize,
        cap: u64,
    ) -> Result<Self, Error> {
        if width == 0 || height == 0 {
            return Err(Error::Usage(format!("size {width} × {height}")));
        }
        if ppi == 0 {
            return Err(Error::Usage("ppi 0".into()));
        }
        Self::with_resolution(
            width,
            height,
            [f64::from(ppi); 2],
            plates,
            files,
            threads,
            cap,
        )
    }

    /// [`PageWriter::new`] with a resolution per axis (rx, ry) in ppi, fractional: the TIFF tags
    /// 282, 283, the PSD resource 1005, the PNG `pHYs` and the JFIF density follow the axes; for an
    /// integer r the bytes are those of `new`. Each axis is finite and at least 1.
    ///
    pub fn with_resolution(
        width: u32,
        height: u32,
        resolution: [f64; 2],
        plates: Vec<PlateSpec>,
        files: Vec<FileSpec<W>>,
        threads: usize,
        cap: u64,
    ) -> Result<Self, Error> {
        if width == 0 || height == 0 {
            return Err(Error::Usage(format!("size {width} × {height}")));
        }
        check_resolution(resolution)?;
        let budget = Budget::new(cap);
        let mut out_files = Vec::with_capacity(files.len());
        for spec in files {
            let ppi = match spec.resolution {
                Some(pair) => {
                    check_file_resolution(pair)?;
                    pair
                }
                None => resolution,
            };
            let one_bit = match spec.format {
                FileFormat::Bilevel(compression) => Some(compression),
                _ => None,
            };
            if spec.screen.is_some() != one_bit.is_some() {
                return Err(Error::Usage(
                    "a screen belongs to a 1-bit file, and a 1-bit file needs one".into(),
                ));
            }
            let (bits, samples, fill) = match spec.content {
                FileContent::Plate(i) => match plates.get(i) {
                    Some(plate) => {
                        let fill = match &spec.screen {
                            Some(screen) => Fill::Screened(i, Arc::clone(screen)),
                            None => Fill::Plate(i),
                        };
                        (plate.bits, 1u16, fill)
                    }
                    None => return Err(Error::Usage(format!("no plate {i}"))),
                },
                FileContent::Composite if spec.format == FileFormat::Psd => {
                    let channels = spec
                        .psd
                        .as_deref()
                        .ok_or_else(|| Error::Usage("PSD without channels".into()))?;
                    let order = channels.order();
                    let mut bits = None;
                    for (k, &i) in order.iter().enumerate() {
                        let plate = plates
                            .get(i)
                            .ok_or_else(|| Error::Usage(format!("no plate {i}")))?;
                        if order.get(..k).is_some_and(|seen| seen.contains(&i)) {
                            return Err(Error::Usage(format!("plate {i} has two PSD channels")));
                        }
                        if bits.is_some_and(|b| b != plate.bits) {
                            return Err(Error::Usage(
                                "PSD channels of different bit depths".into(),
                            ));
                        }
                        bits = Some(plate.bits);
                    }
                    let samples = u16::try_from(order.len())
                        .map_err(|_| Error::Usage(format!("channels {}", order.len())))?;
                    (
                        bits.unwrap_or(Bits::Eight),
                        samples,
                        Fill::Channels(Arc::from(order)),
                    )
                }
                FileContent::Composite if one_bit.is_some() => {
                    return Err(Error::Usage("a 1-bit file is one plate".into()));
                }
                FileContent::Composite => composite_fill(&plates, spec.format)?,
            };
            let composite = spec.content == FileContent::Composite;
            let out = Out::new(spec.out, Arc::clone(&budget));
            let mut row_bytes = width as usize * usize::from(samples) * usize::from(bits.bytes());
            let state = match spec.format {
                FileFormat::Tiff(_) | FileFormat::Bilevel(_) => {
                    let layout = Layout {
                        w: width,
                        h: height,
                        samples,
                        bits,
                        photometric: if composite { 5 } else { 1 },
                        compression: match spec.format {
                            FileFormat::Tiff(compression) => compression,
                            _ => TiffCompression::None,
                        },
                        ppi,
                        inkset: composite,
                        one_bit: one_bit.map(OneBitCompression::tag),
                    };
                    let mut out = out;
                    row_bytes = layout.row_bytes();
                    let file = TiffFile::start(layout, spec.icc, spec.force_big, &mut out)?;
                    State::Tiff {
                        file,
                        out,
                        pending: Vec::new(),
                    }
                }
                FileFormat::Psd if composite => {
                    let channels = spec
                        .psd
                        .as_deref()
                        .ok_or_else(|| Error::Usage("PSD without channels".into()))?;
                    State::Serial(Mutex::new(Some(Serial::Psd(PsdFile::start(
                        out,
                        (width, height),
                        bits,
                        ppi,
                        channels,
                        spec.icc.as_deref(),
                    )?))))
                }
                FileFormat::Psd => {
                    return Err(Error::Usage("PSD is a page channel file only".into()));
                }
                FileFormat::Jpeg { quality } if composite => {
                    State::Serial(Mutex::new(Some(Serial::Jpeg(JpegFile::start_cmyk(
                        out,
                        (width, height),
                        ppi,
                        quality,
                        spec.icc.as_deref(),
                    )?))))
                }
                FileFormat::Png if !composite => {
                    let iccp = match (&spec.icc, spec.icc_name.as_deref()) {
                        (Some(icc), Some(name)) => Some(crate::png_gray::png_iccp(name, icc)?),
                        (Some(_), None) => {
                            return Err(Error::Usage(
                                "PNG iCCP needs a profile name: FileSpec::with_icc_name".into(),
                            ));
                        }
                        (None, _) => None,
                    };
                    State::Serial(Mutex::new(Some(Serial::Png(Box::new(PngFile::start(
                        out,
                        width,
                        height,
                        bits,
                        ppi,
                        iccp.as_deref(),
                    )?)))))
                }
                FileFormat::Jpeg { quality } => {
                    if bits != Bits::Eight {
                        return Err(Error::Usage("JPEG is 8 bits only".into()));
                    }
                    State::Serial(Mutex::new(Some(Serial::Jpeg(JpegFile::start(
                        out,
                        (width, height),
                        ppi,
                        quality,
                        spec.icc.as_deref(),
                    )?))))
                }
                FileFormat::Pam if composite => State::Serial(Mutex::new(Some(Serial::Pam(
                    PamFile::start(out, width, height)?,
                )))),
                FileFormat::Png => {
                    return Err(Error::Usage("composite is TIFF, PAM and JPEG only".into()));
                }
                FileFormat::Pam => {
                    return Err(Error::Usage("PAM is composite only".into()));
                }
            };
            out_files.push(File {
                fill,
                big_endian: matches!(spec.format, FileFormat::Png | FileFormat::Psd),
                row_bytes,
                one_bit,
                state,
            });
        }
        Ok(PageWriter {
            width,
            height,
            plates,
            files: out_files,
            threads: threads.max(1),
            next_row: 0,
        })
    }

    /// Rows `[y0, y0 + n)` of all plates in plate order: `U8`/`U16` are `n × width` samples,
    /// `Empty` has no ink in these rows. The calls go one after another from top to bottom.
    pub fn rows(&mut self, y0: u32, n: u32, inks: &[Ink<'_>]) -> Result<(), Error> {
        if y0 != self.next_row {
            return Err(Error::Usage(format!(
                "rows from {y0}, expected from {}",
                self.next_row
            )));
        }
        let y1 = y0
            .checked_add(n)
            .filter(|&y1| y1 <= self.height)
            .ok_or_else(|| Error::Usage(format!("rows {y0} + {n} are beyond the height")))?;
        if inks.len() != self.plates.len() {
            return Err(Error::Usage(format!(
                "plates {}, expected {}",
                inks.len(),
                self.plates.len()
            )));
        }
        let need = u64::from(self.width) * u64::from(n);
        for (spec, ink) in self.plates.iter().zip(inks) {
            if ink.bits() != spec.bits {
                return Err(Error::Usage("plate bit depth does not match".into()));
            }
            let have = match ink {
                Ink::U8(data) => data.len() as u64,
                Ink::U16(data) => data.len() as u64,
                Ink::Empty(_) => need,
            };
            if have != need {
                return Err(Error::Usage(format!(
                    "samples {have}, need {} × {n} = {need}",
                    self.width
                )));
            }
        }
        if n == 0 {
            return Ok(());
        }
        let (y0, y1) = (y0 as usize, y1 as usize);
        let height = self.height as usize;
        let rows = Rows {
            width: self.width as usize,
            y0,
            plates: &self.plates,
            inks,
        };

        // File kinds, TIFF sinks (written by this thread only) and sequential encoders.
        let mut views = Vec::with_capacity(self.files.len());
        let mut sinks: Vec<Option<(&mut TiffFile, &mut Out<W>)>> = Vec::new();
        let mut serial: Vec<&Mutex<Option<Serial<W>>>> = Vec::new();
        let mut strips: Vec<(usize, usize)> = Vec::new();
        let mut per_file: Vec<(usize, usize)> = Vec::new();
        for f in &mut self.files {
            let File {
                fill,
                big_endian,
                row_bytes,
                one_bit,
                state,
            } = f;
            match state {
                State::Tiff { file, out, pending } => {
                    let rps = file.rps();
                    let done = file.done();
                    // Strips that this call finishes.
                    let mut last = done;
                    while last < file.strips() && ((last + 1) * rps).min(height) <= y1 {
                        last += 1;
                    }
                    per_file.push((done, last));
                    views.push(View {
                        fill: &*fill,
                        big_endian: *big_endian,
                        row_bytes: *row_bytes,
                        rps,
                        compression: file.compression(),
                        one_bit: *one_bit,
                        pending_from: done * rps,
                        pending: pending.as_slice(),
                    });
                    sinks.push(Some((file, out)));
                }
                State::Serial(mutex) => {
                    per_file.push((0, 0));
                    views.push(View {
                        fill: &*fill,
                        big_endian: *big_endian,
                        row_bytes: *row_bytes,
                        rps: 0,
                        compression: TiffCompression::None,
                        one_bit: None,
                        pending_from: 0,
                        pending: &[],
                    });
                    sinks.push(None);
                    serial.push(&*mutex);
                }
            }
        }
        // Task order: strip after strip over all files — the files go level.
        let deepest = per_file.iter().map(|(a, b)| b - a).max().unwrap_or(0);
        for k in 0..deepest {
            for (index, (done, last)) in per_file.iter().enumerate() {
                if done + k < *last {
                    strips.push((index, done + k));
                }
            }
        }
        let serial_index: Vec<usize> = views
            .iter()
            .enumerate()
            .filter(|(i, _)| sinks.get(*i).is_some_and(Option::is_none))
            .map(|(i, _)| i)
            .collect();

        let strip_task = |task: usize, lzw: &mut Option<Lzw>, row: &mut Vec<u8>| {
            let (index, strip) = strips.get(task).copied().unwrap_or((0, 0));
            let Some(view) = views.get(index) else {
                return Err(Error::Codec("no task file".into()));
            };
            let first = strip * view.rps;
            let end = (first + view.rps).min(height);
            if let Some(compression) = view.one_bit {
                // The packed rows of the strip gather in the row buffer of the thread.
                row.clear();
                for y in first..end {
                    let at = row.len();
                    if y < y0 {
                        row.extend_from_slice(view.held(y)?);
                    } else {
                        row.resize(at + view.row_bytes, 0);
                        rows.fill(view, y, row.get_mut(at..).unwrap_or_default());
                    }
                }
                let mut bytes = onebit_strip(compression, rows.width as u32, row)?;
                // It may wait in the window: without the reserve of its growth.
                bytes.shrink_to_fit();
                return Ok(bytes);
            }
            row.resize(view.row_bytes, 0);
            let mut encoder = Strip::begin(view.compression, lzw)?;
            for y in first..end {
                if y < y0 {
                    encoder.row(view.held(y)?)?;
                } else {
                    rows.fill(view, y, row);
                    encoder.row(row)?;
                }
            }
            encoder.finish()
        };
        let serial_task = |k: usize, row: &mut Vec<u8>| {
            let index = serial_index.get(k).copied().unwrap_or(0);
            let (Some(view), Some(mutex)) = (views.get(index), serial.get(k)) else {
                return Err(Error::Codec("no task file".into()));
            };
            let mut guard = mutex.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(file) = guard.as_mut() else {
                return Err(Error::Codec("file is already closed".into()));
            };
            row.resize(view.row_bytes, 0);
            for y in y0..y1 {
                rows.fill(view, y, row);
                file.row(row)?;
            }
            file.end_call()
        };
        let write = |task: usize, bytes: Vec<u8>| -> Result<(), Error> {
            let (index, _) = strips.get(task).copied().unwrap_or((0, 0));
            match sinks.get_mut(index) {
                Some(Some((file, out))) => file.strip(out, &bytes),
                _ => Err(Error::Codec("no task receiver".into())),
            }
        };
        // Raw row bytes of every strip task: rows of the strip (a short last strip by its
        // rows) times the row bytes of its file. A 1-bit file counts its samples: the work is
        // their screening, and by packed bytes a chunk would be eight times longer.
        let raw: Vec<usize> = strips
            .iter()
            .map(|&(index, strip)| {
                views.get(index).map_or(0, |view| {
                    let first = strip * view.rps;
                    let end = (first + view.rps).min(height);
                    let row = if view.one_bit.is_some() {
                        rows.width
                    } else {
                        view.row_bytes
                    };
                    end.saturating_sub(first) * row
                })
            })
            .collect();
        run(
            self.threads,
            CHUNK_BYTES,
            &raw,
            serial.len(),
            strip_task,
            serial_task,
            write,
        )?;
        drop(views);

        // Rows of unfinished TIFF strips — into the file's buffer. Those of a 1-bit file are
        // screened first, a task a file: a strip may take more rows than a call.
        let mut row = Vec::new();
        let mut screened = Vec::new();
        for f in &mut self.files {
            let File {
                fill,
                big_endian,
                row_bytes,
                one_bit,
                state,
            } = f;
            let State::Tiff { file, pending, .. } = state else {
                continue;
            };
            let from = file.done() * file.rps();
            let kept_from = if from >= y0 {
                pending.clear();
                from
            } else {
                y0
            };
            if kept_from >= y1 {
                continue;
            }
            let view = View {
                fill: &*fill,
                big_endian: *big_endian,
                row_bytes: *row_bytes,
                rps: 0,
                compression: TiffCompression::None,
                one_bit: *one_bit,
                pending_from: 0,
                pending: &[],
            };
            pending
                .try_reserve((y1 - kept_from) * *row_bytes)
                .map_err(|_| Error::Codec("no memory for the TIFF band rows".into()))?;
            if one_bit.is_some() {
                screened.push((view, kept_from, Mutex::new(pending)));
                continue;
            }
            row.resize(*row_bytes, 0);
            for y in kept_from..y1 {
                rows.fill(&view, y, &mut row);
                pending.extend_from_slice(&row);
            }
        }
        let pending_task = |k: usize, _: &mut Vec<u8>| {
            let Some((view, kept_from, pending)) = screened.get(k) else {
                return Err(Error::Codec("no task file".into()));
            };
            let mut pending = pending.lock().unwrap_or_else(PoisonError::into_inner);
            for y in *kept_from..y1 {
                let at = pending.len();
                pending.resize(at + view.row_bytes, 0);
                rows.fill(view, y, pending.get_mut(at..).unwrap_or_default());
            }
            Ok(())
        };
        run(
            self.threads,
            CHUNK_BYTES,
            &[],
            screened.len(),
            |_, _, _| Err(Error::Codec("no strip here".into())),
            pending_task,
            |_, _| Ok(()),
        )?;
        drop(screened);
        self.next_row = y1 as u32;
        Ok(())
    }

    /// The end of the page: all rows are supplied. The file sinks in their order and the file
    /// lengths.
    pub fn finish(self) -> Result<Vec<(W, u64)>, Error> {
        if self.next_row != self.height {
            return Err(Error::Usage(format!(
                "rows supplied: {} of {}",
                self.next_row, self.height
            )));
        }
        let mut out = Vec::with_capacity(self.files.len());
        for f in self.files {
            match f.state {
                State::Tiff {
                    file,
                    out: mut sink,
                    ..
                } => {
                    file.finish(&mut sink)?;
                    out.push(sink.finish()?);
                }
                State::Serial(mutex) => {
                    let serial = mutex
                        .into_inner()
                        .unwrap_or_else(PoisonError::into_inner)
                        .ok_or_else(|| Error::Codec("file is already closed".into()))?;
                    out.push(serial.finish()?);
                }
            }
        }
        Ok(out)
    }
}

/// The composite by plate equivalents: 8 bit — by the `tiffsep` rule (JPEG — inverted); plates with
/// a 16-bit equivalent — only TIFF: process C, M, Y, K as they are, with a spot ink by the same rule.
fn composite_fill(plates: &[PlateSpec], format: FileFormat) -> Result<(Bits, u16, Fill), Error> {
    let sixteen = plates
        .iter()
        .any(|p| p.equivalent.is_some() && p.bits != Bits::Eight);
    if !sixteen {
        let invert = matches!(format, FileFormat::Jpeg { .. });
        return Ok((Bits::Eight, 4, Fill::Composite8 { invert }));
    }
    if !matches!(format, FileFormat::Tiff(_)) {
        return Err(Error::Usage("16-bit composite is TIFF only".into()));
    }
    let mut map = [None; 4];
    let mut sums = false;
    for (i, plate) in plates.iter().enumerate() {
        let Some(e) = plate.equivalent else { continue };
        if plate.bits != Bits::Sixteen {
            return Err(Error::Usage(
                "composite of plates of different bit depths".into(),
            ));
        }
        let channel = Equivalent::PROCESS.iter().position(|p| *p == e);
        match channel.and_then(|channel| map.get_mut(channel)) {
            Some(slot @ None) => *slot = Some(i),
            _ => sums = true,
        }
    }
    let fill = match sums {
        true => Fill::Sums16,
        false => Fill::Composite16(map),
    };
    Ok((Bits::Sixteen, 4, fill))
}

/// How many finished chunks may wait for the writer beyond the written ones, per thread
/// (plus one more share): the window is `2 × (threads + 1)` chunks.
const WINDOW_PER_THREAD: usize = 2;

/// Raw row bytes of one writer task: a chunk is the run of consecutive strip tasks whose
/// raw row bytes first reach this size.
const CHUNK_BYTES: usize = 1 << 20;

/// The smallest growth of an encoded strip buffer (`Capped` in `buf.rs`): 64 KiB.
const STRIP_STEP: u64 = 64 * 1024;

/// The tables of one LZW encoder (`Lzw::new` in `lzw.rs`): 8,192 slots of 8 bytes and 256 × 4,096
/// run codes of 2 bytes.
pub(crate) const LZW_BYTES: u64 = 8_192 * 8 + 256 * 4_096 * 2;

/// The capacity of an encoded strip buffer after `len` bytes pushed in parts of at most `push`
/// bytes: it starts at [`STRIP_STEP`] (or the first part) and grows to the larger of twice its
/// capacity and its capacity plus a part (`Capped::room`).
fn strip_capacity(len: u64, push: u64) -> u64 {
    let mut capacity = STRIP_STEP.max(push.min(len));
    while capacity < len {
        capacity = capacity
            .saturating_mul(2)
            .max(capacity.saturating_add(push));
    }
    capacity
}

impl<W: Write + Seek + 'static> PageWriter<W> {
    /// The most memory, bytes, a page writer holds beside the rows given to
    /// [`PageWriter::rows`], bounded from its code; it does not depend on how the rows are split
    /// into calls. `files` — the format and the row bytes (width × samples × sample bytes) of
    /// each file, `height` — the page rows, `threads` — as for the writer.
    ///
    /// - TIFF: the window of `2 × (threads + 1)` chunks of encoded strips (`WINDOW_PER_THREAD`),
    ///   a chunk at most ⌈`CHUNK_BYTES` / the smallest whole strip⌉ strips and a short last strip
    ///   per file, the window at most the strips of the page; a strip encoded at most as the worst size of [`crate::worst_size`] (LZW:
    ///   ⌈3 × raw / 2⌉ + 4) in a buffer by `strip_capacity`; an LZW encoder per thread
    ///   (`LZW_BYTES`); the rows of an unfinished strip (under one strip, doubled by the growth
    ///   of their buffer); the strip offsets and byte counts (two `u64` per strip with growth and
    ///   their copies at the end).
    /// - A 1-bit file: as a TIFF of its packed rows, ⌈width / 8⌉ bytes (the row bytes given here).
    ///   A chunk goes by its samples, at least 8 × row − 7 a row. An encoded strip is at most
    ///   [`strip_bound`] and waits at its own size; the growth of its buffer (twice the bound) and
    ///   the raw strip (doubled by growth) are counted per thread, with the LZW encoder and the runs
    ///   of a PackBits row. The file keeps its first strips ([`TiffFile::strip`]).
    /// - PSD: the rows held until `PSD_FLUSH_BYTES` and one more row, doubled by growth.
    /// - Every format: a row buffer per thread and one for the unfinished strips, doubled by growth.
    ///   The own state of the PNG and JPEG encoders is not counted.
    pub fn reserve(files: &[(FileFormat, u64)], height: u32, threads: usize) -> u64 {
        let threads = threads.max(1) as u64;
        let push = files.iter().map(|&(_, row)| row).max().unwrap_or(0);
        let (mut tiff, mut lzw, mut smallest, mut largest) = (0u64, false, u64::MAX, 0u64);
        let (mut held, mut page_strips) = (0u64, 0u64);
        // 1-bit files: the largest encoded strip and the memory of one thread.
        let (mut bound, mut work) = (0u64, 0u64);
        for &(format, row) in files {
            match format {
                FileFormat::Tiff(compression) => {
                    let rps = u64::from(crate::size::rows_per_strip(row, height));
                    let strip = rps.saturating_mul(row);
                    let strips = u64::from(height).div_ceil(rps.max(1));
                    tiff += 1;
                    lzw |= compression == TiffCompression::Lzw;
                    smallest = smallest.min(strip.max(1));
                    largest = largest.max(strip);
                    page_strips = page_strips.saturating_add(strips);
                    held = held
                        .saturating_add(strip.saturating_mul(2))
                        .saturating_add(strips.saturating_mul(48));
                }
                FileFormat::Bilevel(compression) => {
                    let rps = u64::from(crate::size::rows_per_strip(row, height));
                    let strip = rps.saturating_mul(row);
                    let strips = u64::from(height).div_ceil(rps.max(1));
                    let samples = row.saturating_mul(8).saturating_sub(7).saturating_mul(rps);
                    let encoded = strip_bound(compression, row, rps);
                    let encoder = match compression {
                        OneBitCompression::Lzw => LZW_BYTES,
                        OneBitCompression::PackBits => row.saturating_mul(PACKBITS_ROW),
                        _ => 0,
                    };
                    tiff += 1;
                    smallest = smallest.min(samples.max(1));
                    page_strips = page_strips.saturating_add(strips);
                    bound = bound.max(encoded);
                    work = work.max(
                        encoded
                            .saturating_add(strip)
                            .saturating_mul(2)
                            .saturating_add(encoder),
                    );
                    held = held
                        .saturating_add(strip.saturating_mul(2))
                        .saturating_add(strips.saturating_mul(48))
                        .saturating_add(encoded.saturating_add(6));
                }
                FileFormat::Psd => {
                    let flush = crate::psd::PSD_FLUSH_BYTES as u64;
                    held = held.saturating_add(flush.saturating_add(row).saturating_mul(2));
                }
                FileFormat::Png | FileFormat::Jpeg { .. } | FileFormat::Pam => {}
            }
        }
        let window = if tiff == 0 {
            0
        } else {
            let chunks = (WINDOW_PER_THREAD as u64)
                .saturating_mul(threads)
                .saturating_add(WINDOW_PER_THREAD as u64);
            let strips = chunks
                .saturating_mul((CHUNK_BYTES as u64).div_ceil(smallest))
                .saturating_add(tiff)
                .min(page_strips);
            let worst = if lzw {
                largest.saturating_mul(3).div_ceil(2).saturating_add(4)
            } else {
                largest
            };
            let eight = if largest == 0 {
                0
            } else {
                strip_capacity(worst, push)
            };
            let strip = eight
                .max(bound)
                .saturating_add(std::mem::size_of::<Vec<u8>>() as u64);
            let encoders = if lzw {
                threads.saturating_mul(LZW_BYTES)
            } else {
                0
            };
            strips
                .saturating_mul(strip)
                .saturating_add(encoders)
                .saturating_add(threads.saturating_mul(work))
        };
        let rows = threads
            .saturating_add(1)
            .saturating_mul(push.saturating_mul(2));
        window.saturating_add(held).saturating_add(rows)
    }
}

/// Chunk edges over strip tasks of raw row bytes `raw`: a chunk ends at the first strip
/// that brings its raw bytes to `chunk`; the last chunk may be shorter. Chunk `c` is the
/// tasks `[edges[c], edges[c + 1])`; no tasks give the single edge 0.
fn chunk_edges(raw: &[usize], chunk: usize) -> Vec<usize> {
    let mut edges = vec![0];
    let mut sum = 0usize;
    for (task, &bytes) in raw.iter().enumerate() {
        sum = sum.saturating_add(bytes);
        if sum >= chunk {
            edges.push(task + 1);
            sum = 0;
        }
    }
    if edges.last() != Some(&raw.len()) {
        edges.push(raw.len());
    }
    edges
}

/// Strip `task` waits: the window `window` of strips above the written `written` is occupied. The
/// sum is saturating: with a huge `threads` the window is `usize::MAX`.
fn waits(task: usize, written: usize, window: usize) -> bool {
    task >= written.saturating_add(window)
}

/// Tasks of a call: `raw.len()` TIFF strips (each gives the strip's bytes, which `write`
/// writes in task order; `raw` holds the raw row bytes of each) and `serials` serial files.
/// One thread: in order without a pool. A pool task is a chunk of consecutive strips whose
/// raw row bytes first reach `chunk` ([`chunk_edges`]); its worker builds the strips in
/// order and stops at the first failing one. The error of a strip or a write is the first
/// in task order, then the first of the serial files; the order is the same at any number
/// of threads. A panic of compression, an encoder or the sink is [`Error::Codec`], not an
/// endless wait of the pool (Zh1).
fn run<S, P, Wr>(
    threads: usize,
    chunk: usize,
    raw: &[usize],
    serials: usize,
    strip: S,
    serial: P,
    mut write: Wr,
) -> Result<(), Error>
where
    S: Fn(usize, &mut Option<Lzw>, &mut Vec<u8>) -> Result<Vec<u8>, Error> + Sync,
    P: Fn(usize, &mut Vec<u8>) -> Result<(), Error> + Sync,
    Wr: FnMut(usize, Vec<u8>) -> Result<(), Error>,
{
    let guarded_strip = |task: usize, lzw: &mut Option<Lzw>, row: &mut Vec<u8>| {
        catch_unwind(AssertUnwindSafe(|| strip(task, lzw, row)))
            .unwrap_or_else(|_| Err(Error::Codec("panic in band compression".into())))
    };
    let guarded_serial = |k: usize, row: &mut Vec<u8>| {
        catch_unwind(AssertUnwindSafe(|| serial(k, row)))
            .unwrap_or_else(|_| Err(Error::Codec("panic in the file encoder".into())))
    };
    let guarded_write = |write: &mut Wr, task: usize, bytes: Vec<u8>| {
        catch_unwind(AssertUnwindSafe(|| write(task, bytes)))
            .unwrap_or_else(|_| Err(Error::Codec("panic in band writing".into())))
    };
    let sequential = |write: &mut Wr| -> Result<(), Error> {
        let mut lzw = None;
        let mut row = Vec::new();
        for task in 0..raw.len() {
            let bytes = guarded_strip(task, &mut lzw, &mut row)?;
            guarded_write(write, task, bytes)?;
        }
        for k in 0..serials {
            guarded_serial(k, &mut row)?;
        }
        Ok(())
    };
    let edges = chunk_edges(raw, chunk);
    let chunks = edges.len().saturating_sub(1);
    let workers = threads.min(chunks + serials);
    if workers <= 1 {
        return sequential(&mut write);
    }

    /// A finished chunk: the bytes of its strips in order, then the error of the first
    /// failing strip, if any (the strips after it are not built).
    type Built = (Vec<Vec<u8>>, Option<Error>);
    struct Shared {
        /// Chunks written.
        written: usize,
        ready: Vec<Option<Built>>,
        /// The chunk the writer waits for.
        want: Option<usize>,
        /// Workers waiting for room in the window.
        waiting: usize,
    }
    let shared = Mutex::new(Shared {
        written: 0,
        ready: (0..chunks).map(|_| None).collect(),
        want: None,
        waiting: 0,
    });
    // The writer waits on `ready`, workers on `room`.
    let ready = Condvar::new();
    let room = Condvar::new();
    let next_serial = AtomicUsize::new(0);
    let next_chunk = AtomicUsize::new(0);
    let abort = AtomicBool::new(false);
    let serial_results: Vec<Mutex<Option<Result<(), Error>>>> =
        (0..serials).map(|_| Mutex::new(None)).collect();
    // Saturation: the library's `threads` has no upper limit.
    let window = WINDOW_PER_THREAD
        .saturating_mul(threads)
        .saturating_add(WINDOW_PER_THREAD);
    let lock = || shared.lock().unwrap_or_else(PoisonError::into_inner);

    // The workers take the calling thread's priority class.
    let class = ifpdf_host::ThreadClass::current();
    let worker = || {
        class.apply();
        let mut lzw = None;
        let mut row = Vec::new();
        loop {
            if abort.load(Ordering::Relaxed) {
                break;
            }
            let k = next_serial.fetch_add(1, Ordering::Relaxed);
            if k < serials {
                let result = guarded_serial(k, &mut row);
                if let Some(slot) = serial_results.get(k) {
                    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
                }
                continue;
            }
            let c = next_chunk.fetch_add(1, Ordering::Relaxed);
            if c >= chunks {
                break;
            }
            {
                let mut guard = lock();
                if waits(c, guard.written, window) && !abort.load(Ordering::Relaxed) {
                    guard.waiting += 1;
                    while waits(c, guard.written, window) && !abort.load(Ordering::Relaxed) {
                        guard = room.wait(guard).unwrap_or_else(PoisonError::into_inner);
                    }
                    guard.waiting -= 1;
                }
            }
            if abort.load(Ordering::Relaxed) {
                break;
            }
            let from = edges.get(c).copied().unwrap_or(0);
            let to = edges.get(c + 1).copied().unwrap_or(from);
            let mut bytes = Vec::with_capacity(to - from);
            let mut error = None;
            for task in from..to {
                match guarded_strip(task, &mut lzw, &mut row) {
                    Ok(strip) => bytes.push(strip),
                    Err(err) => {
                        error = Some(err);
                        break;
                    }
                }
            }
            let mut guard = lock();
            if let Some(slot) = guard.ready.get_mut(c) {
                *slot = Some((bytes, error));
            }
            let wanted = guard.want == Some(c);
            drop(guard);
            if wanted {
                ready.notify_one();
            }
        }
    };

    let mut failed = None;
    let mut serial_done = false;
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            if let Ok(handle) = std::thread::Builder::new().spawn_scoped(scope, worker) {
                handles.push(handle);
            }
        }
        if handles.is_empty() {
            // Threads are not created — everything in order here.
            failed = sequential(&mut write).err();
            return;
        }
        for c in 0..chunks {
            let (bytes, error) = {
                let mut guard = lock();
                loop {
                    if let Some(built) = guard.ready.get_mut(c).and_then(Option::take) {
                        guard.want = None;
                        break built;
                    }
                    guard.want = Some(c);
                    guard = ready.wait(guard).unwrap_or_else(PoisonError::into_inner);
                }
            };
            let from = edges.get(c).copied().unwrap_or(0);
            for (offset, strip) in bytes.into_iter().enumerate() {
                if let Err(err) = guarded_write(&mut write, from + offset, strip) {
                    failed = Some(err);
                    break;
                }
            }
            if failed.is_none() {
                failed = error;
            }
            if failed.is_some() {
                {
                    // Under the lock: a worker that checked the window before the refusal
                    // is already asleep and wakes from `notify_all`.
                    //
                    let _guard = lock();
                    abort.store(true, Ordering::Relaxed);
                }
                room.notify_all();
                break;
            }
            let mut guard = lock();
            guard.written = c + 1;
            let sleepers = guard.waiting > 0;
            drop(guard);
            if sleepers {
                room.notify_all();
            }
        }
        for handle in handles {
            let _ = handle.join();
        }
        serial_done = true;
    });
    if let Some(err) = failed {
        return Err(err);
    }
    if !serial_done {
        // Everything is done in order without a pool.
        return Ok(());
    }
    for slot in serial_results {
        match slot.into_inner().unwrap_or_else(PoisonError::into_inner) {
            Some(Ok(())) => {}
            Some(Err(err)) => return Err(err),
            None => return Err(Error::Codec("file task was not completed".into())),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod jpeg_tests;

/// The strip workers of [`run`] at 4 threads, called from a thread set to `QOS_CLASS_UTILITY`,
/// build their strips at the caller's class (a `std::thread` worker starts at
/// `QOS_CLASS_DEFAULT` otherwise). Rollback: drop `class.apply()` in [`run`] — the test fails.
///
#[cfg(all(test, target_os = "macos"))]
mod worker_class {
    use ifpdf_host::ThreadClass;

    use super::*;

    #[test]
    fn workers_take_the_caller_class() {
        let utility = ThreadClass::utility();
        let (caller, seen) = std::thread::spawn(move || {
            utility.apply();
            assert_eq!(ThreadClass::current(), utility, "the caller's class");
            // 8 strips of 16 raw bytes in chunks of 16 bytes: 8 pool tasks for 4 workers.
            let raw = vec![16; 8];
            let seen = Mutex::new(Vec::new());
            let strip = |task: usize, _: &mut Option<Lzw>, _: &mut Vec<u8>| {
                let entry = (std::thread::current().id(), ThreadClass::current());
                seen.lock().unwrap().push(entry);
                Ok(vec![0; raw.get(task).copied().unwrap_or(0)])
            };
            let serial = |_: usize, _: &mut Vec<u8>| Ok(());
            run(4, 16, &raw, 0, strip, serial, |_, _| Ok(())).unwrap();
            (std::thread::current().id(), seen.into_inner().unwrap())
        })
        .join()
        .unwrap();
        assert!(
            seen.iter().any(|&(thread, _)| thread != caller),
            "no worker thread ran: {seen:?}"
        );
        let off: Vec<_> = seen.iter().filter(|entry| entry.1 != utility).collect();
        assert!(off.is_empty(), "not at the caller's class: {off:?}");
    }

    /// A caller at `QOS_CLASS_USER_INTERACTIVE`, above the default, leaves the strip workers
    /// at `QOS_CLASS_DEFAULT`, the class a new thread starts at. Rollback: drop the limit of
    /// `ThreadClass::apply` — the workers run at `USER_INTERACTIVE`, the test fails.
    ///
    #[test]
    fn workers_stay_at_default_under_a_higher_caller() {
        let high = ThreadClass::user_interactive();
        let (caller, seen) = std::thread::spawn(move || {
            high.set_unlimited();
            assert_eq!(ThreadClass::current(), high, "the caller's class");
            let raw = vec![16; 8];
            let seen = Mutex::new(Vec::new());
            let strip = |task: usize, _: &mut Option<Lzw>, _: &mut Vec<u8>| {
                let entry = (std::thread::current().id(), ThreadClass::current());
                seen.lock().unwrap().push(entry);
                Ok(vec![0; raw.get(task).copied().unwrap_or(0)])
            };
            let serial = |_: usize, _: &mut Vec<u8>| Ok(());
            run(4, 16, &raw, 0, strip, serial, |_, _| Ok(())).unwrap();
            (std::thread::current().id(), seen.into_inner().unwrap())
        })
        .join()
        .unwrap();
        let workers: Vec<_> = seen.iter().filter(|entry| entry.0 != caller).collect();
        assert!(!workers.is_empty(), "no worker thread ran: {seen:?}");
        let default = ThreadClass::default_class();
        let off: Vec<_> = workers.iter().filter(|entry| entry.1 != default).collect();
        assert!(off.is_empty(), "not at the default class: {off:?}");
    }
}

/// Resolution by axes: for an integer r the bytes of `with_resolution` and `new` are
/// the same; tags by axes.
#[cfg(test)]
mod resolution_tests {
    use std::io::Cursor;

    use super::*;
    use crate::psd::PsdChannels;
    use crate::{Equivalent, TiffCompression};

    const W: u32 = 7;
    const H: u32 = 5;

    fn files() -> Vec<FileSpec<Cursor<Vec<u8>>>> {
        let out = || Cursor::new(Vec::new());
        let channels = Arc::new(PsdChannels {
            process: [0, 1, 2, 3],
            spots: Vec::new(),
        });
        vec![
            FileSpec::new(
                FileContent::Composite,
                FileFormat::Tiff(TiffCompression::None),
                out(),
            ),
            FileSpec::new(FileContent::Composite, FileFormat::Psd, out()).with_psd(channels),
            FileSpec::new(FileContent::Plate(3), FileFormat::Png, out()),
            FileSpec::new(
                FileContent::Plate(3),
                FileFormat::Jpeg { quality: 90 },
                out(),
            ),
            FileSpec::new(
                FileContent::Plate(0),
                FileFormat::Tiff(TiffCompression::Lzw),
                out(),
            ),
        ]
    }

    fn write(
        make: impl Fn(Vec<PlateSpec>, Vec<FileSpec<Cursor<Vec<u8>>>>) -> PageWriter<Cursor<Vec<u8>>>,
    ) -> Vec<Vec<u8>> {
        let specs = Equivalent::PROCESS
            .into_iter()
            .map(|e| PlateSpec {
                bits: Bits::Eight,
                equivalent: Some(e),
            })
            .collect();
        let plates: Vec<Vec<u8>> = (0..4u8)
            .map(|k| {
                (0..W * H)
                    .map(|i| (i as u8).wrapping_mul(37).wrapping_add(k * 61))
                    .collect()
            })
            .collect();
        let inks: Vec<Ink<'_>> = plates.iter().map(|p| Ink::U8(p)).collect();
        let mut writer = make(specs, files());
        writer.rows(0, H, &inks).unwrap();
        writer
            .finish()
            .unwrap()
            .into_iter()
            .map(|(cursor, _)| cursor.into_inner())
            .collect()
    }

    fn with(pair: [f64; 2]) -> Vec<Vec<u8>> {
        write(|specs, files| {
            PageWriter::with_resolution(W, H, pair, specs, files, 1, u64::MAX).unwrap()
        })
    }

    /// The value of tag `tag` of the first IFD of a TIFF (II): RATIONAL — numerator and
    /// denominator.
    fn rational_tag(tiff: &[u8], tag: u16) -> (u32, u32) {
        let u16_at = |i: usize| u16::from_le_bytes([tiff[i], tiff[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes(tiff[i..i + 4].try_into().unwrap());
        assert_eq!(&tiff[..4], b"II*\0", "classic TIFF");
        let ifd = u32_at(4) as usize;
        let at = (0..usize::from(u16_at(ifd)))
            .map(|k| ifd + 2 + 12 * k)
            .find(|&e| u16_at(e) == tag)
            .expect("tag");
        let value = u32_at(at + 8) as usize;
        (u32_at(value), u32_at(value + 4))
    }

    /// PSD resource `id`: data.
    fn psd_resource(psd: &[u8], id: u16) -> &[u8] {
        let be32 = |i: usize| u32::from_be_bytes(psd[i..i + 4].try_into().unwrap()) as usize;
        let mut q = 26 + 4 + be32(26) + 4;
        loop {
            let rid = u16::from_be_bytes([psd[q + 4], psd[q + 5]]);
            let name = usize::from(psd[q + 6]);
            q += 7 + name + (1 + name) % 2;
            let size = be32(q);
            if rid == id {
                return &psd[q + 4..q + 4 + size];
            }
            q += 4 + size + size % 2;
        }
    }

    /// `pHYs` of a PNG: pixels per metre by x and by y.
    fn phys(png: &[u8]) -> (u32, u32) {
        let at = png.windows(4).position(|w| w == b"pHYs").expect("pHYs") + 4;
        let be = |i: usize| u32::from_be_bytes(png[i..i + 4].try_into().unwrap());
        (be(at), be(at + 4))
    }

    #[test]
    fn integer_pair_equals_ppi() {
        for ppi in [72u32, 300, 65_535] {
            let old = write(|specs, files| {
                PageWriter::new(W, H, ppi, specs, files, 1, u64::MAX).unwrap()
            });
            assert!(old == with([f64::from(ppi); 2]), "{ppi} ppi");
        }
    }

    #[test]
    fn tags_by_axes() {
        let files = with([100.7, 50.2]);
        let [tiff, psd, png, jpeg, plate] = &files[..] else {
            panic!("five files");
        };
        for t in [tiff, plate] {
            assert_eq!(rational_tag(t, 282), (1007, 10));
            assert_eq!(rational_tag(t, 283), (251, 5));
        }
        // 16.16: round(r·65,536) — 100.7 → 0x0064B333, 50.2 → 0x00323333 (gs measurement, P2).
        assert_eq!(
            psd_resource(psd, 1005),
            [
                0x00, 0x64, 0xB3, 0x33, 0, 1, 0, 1, 0x00, 0x32, 0x33, 0x33, 0, 1, 0, 1
            ]
        );
        assert_eq!(
            phys(png),
            ((100.7f64 * 10_000.0 + 127.0) as u32 / 254, 1976)
        );
        assert_eq!(&jpeg[14..18], &[0, 101, 0, 50]);
        let files = with([150.0, 300.0]);
        assert_eq!(&files[3][6..11], b"JFIF\0");
        assert_eq!(
            &files[3][14..18],
            &[0, 150, 1, 44],
            "Xdensity 150, Ydensity 300"
        );
        assert_eq!(rational_tag(&files[0], 283), (300, 1));
    }

    #[test]
    fn ratio_is_irreducible() {
        assert_eq!(crate::tiff::ratio(100.5).unwrap(), (201, 2));
        assert_eq!(crate::tiff::ratio(100.7).unwrap(), (1007, 10));
        assert_eq!(crate::tiff::ratio(72.0).unwrap(), (72, 1));
        assert_eq!(crate::tiff::ratio(72.0004).unwrap(), (72, 1));
        assert_eq!(crate::tiff::ratio(150.125).unwrap(), (1201, 8));
    }

    /// PSD 1005 is rounded to nearest, as gs (values measured): trunc gives `…C0`, `…0C`.
    ///
    #[test]
    fn psd_1005_is_rounded() {
        let files = with([10.000_194_55; 2]);
        let axis = [0x00, 0x0A, 0x00, 0x0D, 0, 1, 0, 1];
        assert_eq!(psd_resource(&files[1], 1005), [axis, axis].concat());
        let page = [72.0, 72.0];
        let pair = [72.0 * 36.0 / 73.0, 72.0 * 18.0 / 37.0];
        let files = write(|specs, mut files| {
            let psd = files.remove(1).with_resolution(pair);
            files.insert(1, psd);
            PageWriter::with_resolution(W, H, page, specs, files, 1, u64::MAX).unwrap()
        });
        assert_eq!(
            psd_resource(&files[1], 1005),
            [
                0x00, 0x23, 0x81, 0xC1, 0, 1, 0, 1, 0x00, 0x23, 0x06, 0xEB, 0, 1, 0, 1
            ]
        );
        // The file pair overrides only its file: the TIFF keeps the page pair.
        assert_eq!(rational_tag(&files[0], 282), (72, 1));
    }

    /// The file pair may be below 1 (gs: Letter at `-r2`, factor 2 → `0000F0F1`), not 0,
    /// negative or not finite.
    #[test]
    fn file_resolution_above_zero() {
        let page = [72.0, 72.0];
        let written = write(|specs, mut files| {
            let psd = files.remove(1).with_resolution([2.0 * 8.0 / 17.0, 1.0]);
            files.insert(1, psd);
            PageWriter::with_resolution(W, H, page, specs, files, 1, u64::MAX).unwrap()
        });
        assert_eq!(
            &psd_resource(&written[1], 1005)[..4],
            [0x00, 0x00, 0xF0, 0xF1]
        );
        for pair in [
            [0.0, 1.0],
            [-1.0, 1.0],
            [f64::NAN, 1.0],
            [1.0, f64::INFINITY],
        ] {
            let mut specs = files();
            let psd = specs.remove(1).with_resolution(pair);
            specs.insert(1, psd);
            let plates = Equivalent::PROCESS
                .into_iter()
                .map(|e| PlateSpec {
                    bits: Bits::Eight,
                    equivalent: Some(e),
                })
                .collect();
            let error = PageWriter::with_resolution(W, H, page, plates, specs, 1, u64::MAX);
            assert!(
                matches!(&error, Err(Error::Usage(text)) if text.starts_with("file resolution")),
                "{pair:?}"
            );
        }
    }

    #[test]
    fn bad_resolution_is_usage() {
        for pair in [[0.5, 72.0], [f64::NAN, 72.0], [72.0, f64::INFINITY]] {
            let error = PageWriter::with_resolution(W, H, pair, Vec::new(), files(), 1, 1);
            assert!(matches!(error, Err(Error::Usage(_))), "{pair:?}");
        }
    }
}
