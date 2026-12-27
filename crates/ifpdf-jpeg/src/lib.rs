//! Facade over libjpeg-turbo 3.2.1: 8-bit JPEG decompression and compression through the libjpeg
//! API. The library is vendored as an archive slice (`vendor/`) and built by `build.rs` with the
//! settings of the Homebrew reference build (`JPEG_LIB_VERSION` 80, arithmetic coding), without
//! SIMD: the C path gives the same bytes as the Homebrew SIMD build. No libjpeg type is exposed.
//!
//!
//!
//!
//! Decompression uses `JDCT_ISLOW` and `do_fancy_upsampling = TRUE` (libjpeg defaults,
//! `jdapimin.c`, and `djpeg`). The output size is checked before allocation, the
//! coefficient buffer of multi-scan files is capped by `max_memory_to_use`, and the number of
//! scans by the progress monitor, like `-maxscans` of `djpeg`.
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

use std::ffi::{c_long, c_uint};
use std::fmt;

#[allow(unsafe_code)]
mod ffi;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vendor_check;

/// The band decode workers run at the calling thread's priority class. The worker body of
/// `run_bands` notes its thread and class here while the test's child process arms the record;
/// other tests leave it unarmed.
#[cfg(test)]
mod worker_class {
    use std::sync::{Mutex, PoisonError};
    use std::thread::ThreadId;

    use ifpdf_host::ThreadClass;

    /// `Some` — armed: (thread, class) of each entry into the worker body.
    static SEEN: Mutex<Option<Vec<(ThreadId, ThreadClass)>>> = Mutex::new(None);

    /// The entry of the current thread into the worker body, when the record is armed.
    pub(crate) fn seen() {
        let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(seen) = seen.as_mut() {
            seen.push((std::thread::current().id(), ThreadClass::current()));
        }
    }

    /// A baseline grey JPEG of 64 × 131 with a restart interval of one MCU row, decoded in bands
    /// (floor of 1 byte, as `tests/bands.rs`) at 4 threads from a thread set to
    /// `QOS_CLASS_UTILITY`: band workers run, each at the caller's class (a `std::thread` worker
    /// starts at `QOS_CLASS_DEFAULT` otherwise). Run in a child process of its own, so that no
    /// other test's band decode adds its workers to the record. Rollback: drop `class.apply()`
    /// in `run_bands` — the test fails.
    #[cfg(target_os = "macos")]
    #[test]
    fn workers_take_the_caller_class() {
        const CHILD: &str = "IFPDF_JPEG_WORKER_CLASS_CHILD";
        const DONE: &str = "worker classes checked";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "worker_class::workers_take_the_caller_class",
                    "--nocapture",
                    "--test-threads",
                    "1",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{stdout}\n{stderr}");
            assert!(stdout.contains(DONE), "the child checked nothing: {stdout}");
            return;
        }
        let (width, height) = (64u32, 131u32);
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).map(move |x| ((x * 3 + y * 2) % 256) as u8))
            .collect();
        let args = crate::ffi::EncodeArgs {
            width,
            height,
            pixels: 0,
            quality: 75,
            subsampling: 0,
            ycc: -1,
            ppi: 0,
            progressive: false,
            lossless: false,
            out_cap: 0,
        };
        // 8 MCUs per row of 64 grey columns (ITU-T T.81, A.2.2): one MCU row per interval.
        let data = crate::ffi::encode_restart(&pixels, &args, 8)
            .map_err(|r| r.message())
            .unwrap();
        *SEEN.lock().unwrap() = Some(Vec::new());
        let utility = ThreadClass::utility();
        let (caller, bands) = std::thread::spawn(move || {
            utility.apply();
            assert_eq!(ThreadClass::current(), utility, "the caller's class");
            let limits = crate::Limits::default();
            let (_, bands) = crate::decode_bands(&data, &limits, None, 4, 1, &mut || {}).unwrap();
            (std::thread::current().id(), bands)
        })
        .join()
        .unwrap();
        assert!(bands > 1, "one band: the band path did not run");
        let seen = SEEN.lock().unwrap().take().unwrap();
        assert!(
            seen.iter().any(|&(thread, _)| thread != caller),
            "no worker thread ran: {seen:?}"
        );
        let off: Vec<_> = seen.iter().filter(|entry| entry.1 != utility).collect();
        assert!(off.is_empty(), "not at the caller's class: {off:?}");
        println!("{DONE}");
    }
}

/// The name and version of the embedded library — from `vendor/UPSTREAM`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Library {
    /// The name of the Homebrew formula, as in the gs reference manifest.
    pub name: &'static str,
    pub version: &'static str,
}

/// Vendored libjpeg-turbo: `jpeg-turbo` 3.2.1. Reports only.
pub fn library() -> Library {
    Library {
        name: env!("PDFE_JPEG_LIBRARY_NAME"),
        version: env!("PDFE_JPEG_LIBRARY_VERSION"),
    }
}

/// The kind of a facade error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// Broken stream.
    Malformed,
    /// Not 8 bits, size over 65 500 (the libjpeg limit) or not built into the library.
    Unsupported,
    /// Limit exceeded: output, coefficient buffer, number of scans, memory.
    Limit,
    /// Invalid call: dimensions, data length, quality, colour, limits.
    Usage,
}

/// Facade error: kind and text (for libjpeg errors, its message).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}

impl Error {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Error {
            kind,
            message: message.into(),
        }
    }

    fn from_report(report: &ffi::Report) -> Self {
        let kind = match report.kind() {
            ffi::KIND_UNSUPPORTED => ErrorKind::Unsupported,
            ffi::KIND_LIMIT => ErrorKind::Limit,
            ffi::KIND_USAGE => ErrorKind::Usage,
            ffi::KIND_MALFORMED => ErrorKind::Malformed,
            // An unknown shim result.
            _ => ErrorKind::Malformed,
        };
        let text = report.message();
        let message = if text.is_empty() {
            "the JPEG decoder refused without a message".to_string()
        } else {
            text
        };
        Error::new(kind, message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for Error {}

/// Decompression limits. Defaults: output up to 1 GiB, coefficient buffer up to 1
/// GiB, up to 500 scans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Largest output size `width × height × components` in bytes.
    pub max_output_bytes: u64,
    /// Coefficient buffer of multi-scan files (libjpeg virtual arrays,
    /// `max_memory_to_use`); with [`decode_threaded_in`], the budget of every libjpeg block of the
    /// session (the room permitting). `1..=c_long::MAX`, 0 gives [`ErrorKind::Usage`].
    pub coefficient_memory: u64,
    /// Largest number of scans; more gives [`ErrorKind::Limit`].
    pub max_scans: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_output_bytes: 1 << 30,
            coefficient_memory: 1 << 30,
            max_scans: 500,
        }
    }
}

impl Limits {
    fn checked(&self) -> Result<(c_long, c_uint), Error> {
        let memory = c_long::try_from(self.coefficient_memory)
            .ok()
            .filter(|&m| m > 0)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Usage,
                    format!(
                        "coefficient_memory {} is outside 1..={} (0 means no limit in the JPEG decoder)",
                        self.coefficient_memory,
                        c_long::MAX
                    ),
                )
            })?;
        if self.max_scans == 0 {
            return Err(Error::new(ErrorKind::Usage, "max_scans is zero"));
        }
        Ok((memory, self.max_scans))
    }
}

/// Colour of JPEG data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JpegColor {
    Gray,
    YCbCr,
    Rgb,
    Cmyk,
    Ycck,
    Unknown,
}

impl JpegColor {
    fn from_code(code: i32) -> Self {
        match code {
            ffi::COLOR_GRAY => JpegColor::Gray,
            ffi::COLOR_YCBCR => JpegColor::YCbCr,
            ffi::COLOR_RGB => JpegColor::Rgb,
            ffi::COLOR_CMYK => JpegColor::Cmyk,
            ffi::COLOR_YCCK => JpegColor::Ycck,
            _ => JpegColor::Unknown,
        }
    }

    fn code(self) -> i32 {
        match self {
            JpegColor::Gray => ffi::COLOR_GRAY,
            JpegColor::YCbCr => ffi::COLOR_YCBCR,
            JpegColor::Rgb => ffi::COLOR_RGB,
            JpegColor::Cmyk => ffi::COLOR_CMYK,
            JpegColor::Ycck => ffi::COLOR_YCCK,
            JpegColor::Unknown => ffi::COLOR_UNKNOWN,
        }
    }

    /// The number of components the colour agrees with; `None` for `Unknown`.
    fn components(self) -> Option<u8> {
        match self {
            JpegColor::Gray => Some(1),
            JpegColor::YCbCr | JpegColor::Rgb => Some(3),
            JpegColor::Cmyk | JpegColor::Ycck => Some(4),
            JpegColor::Unknown => None,
        }
    }
}

/// JPEG header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    /// Sample precision (SOF): 8, 12, 16 or another value from the file.
    pub precision: u8,
    /// The libjpeg guess of the colour (`default_decompress_parms`): takes JFIF,
    /// the Adobe marker and component numbers into account.
    pub color: JpegColor,
    pub jfif: bool,
    /// Transform of the Adobe marker; `None` means there is no marker.
    pub adobe_transform: Option<u8>,
    pub progressive: bool,
    pub arithmetic: bool,
    pub lossless: bool,
}

fn header_of(raw: &ffi::RawHeader) -> Header {
    Header {
        width: raw.width,
        height: raw.height,
        components: u8::try_from(raw.components).unwrap_or(u8::MAX),
        precision: u8::try_from(raw.precision).unwrap_or(u8::MAX),
        color: JpegColor::from_code(raw.color),
        jfif: raw.jfif != 0,
        adobe_transform: (raw.adobe != 0)
            .then(|| u8::try_from(raw.adobe_transform).unwrap_or(u8::MAX)),
        progressive: raw.progressive != 0,
        arithmetic: raw.arithmetic != 0,
        lossless: raw.lossless != 0,
    }
}

fn data_len_check(data: &[u8]) -> Result<(), Error> {
    if std::ffi::c_ulong::try_from(data.len()).is_err() {
        return Err(Error::new(
            ErrorKind::Limit,
            "stream is longer than c_ulong::MAX bytes",
        ));
    }
    Ok(())
}

/// Reads the JPEG header (`jpeg_read_header`) without decompression.
pub fn read_header(data: &[u8], limits: &Limits) -> Result<Header, Error> {
    let (memory, scans) = limits.checked()?;
    data_len_check(data)?;
    let mut decoder = ffi::Decoder::new(data)
        .ok_or_else(|| Error::new(ErrorKind::Limit, "no memory for the decoder"))?;
    let raw = decoder
        .header(memory, scans, -1)
        .map_err(|()| Error::from_report(decoder.report()))?;
    Ok(header_of(&raw))
}

/// Colour of the decompression output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutColor {
    Gray,
    Rgb,
    Cmyk,
    /// No conversion: the components of the file as they are.
    Other {
        components: u8,
    },
}

/// Result of decompression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub color: OutColor,
    /// Rows from top to bottom, without padding.
    pub data: Vec<u8>,
    /// The first 16 libjpeg warnings.
    pub warnings: Vec<String>,
    pub warning_count: u64,
    /// Codes of all warnings (libjpeg `msg_code`) without repeats, in ascending order:
    /// a truncation is told apart by the code [`warning_code_eof`], not by the text.
    ///
    pub warning_codes: Vec<i32>,
    /// The libjpeg text of a fault met after the last row: a broken or unexpected marker inside the
    /// scan (from it on the rows are filled, as for data that end early) or between the last block
    /// and EOI. The rows are all there. Only a baseline scan that holds every component gives it;
    /// in a file read whole before the first row such a fault is an error.
    pub fault: Option<String>,
}

/// Code of the libjpeg warning 'Premature end of JPEG file' (`JWRN_JPEG_EOF`).
pub fn warning_code_eof() -> i32 {
    ffi::warning_eof()
}

/// Decompresses an 8-bit JPEG.
///
/// `color: None` is the libjpeg guess: gray gives Gray, YCbCr and RGB give RGB, CMYK and
/// YCCK give CMYK, anything else gives no conversion. `Some(c)` sets the colour of the file
/// explicitly (after `jpeg_read_header`, before `jpeg_calc_output_dimensions`): YCbCr and
/// RGB give RGB, CMYK and YCCK give CMYK, Gray gives Gray. A colour that disagrees with the number
/// of
/// components, and `Some(Unknown)`, give [`ErrorKind::Usage`]. The gs rule for choosing the colour
/// belongs to the caller.
pub fn decode(data: &[u8], limits: &Limits, color: Option<JpegColor>) -> Result<Decoded, Error> {
    decode_in(data, limits, color, None).map(|(decoded, _)| decoded)
}

/// The budget of libjpeg's memory in one decode: every block of the session is checked against
/// `bytes` before it is made, and the virtual arrays get at most what is left; `bound` is the
/// limit it is (`ffi::STOP_ROOM` or `ffi::STOP_CODEC`).
#[derive(Clone, Copy, Debug)]
struct Budget {
    bytes: u64,
    bound: i32,
}

impl Budget {
    /// The budget of a decode handed `room` bytes: min(`coefficient_memory`, `room`), the room
    /// binding when it is the smaller.
    fn of(limits: &Limits, room: u64) -> Budget {
        if room < limits.coefficient_memory {
            Budget {
                bytes: room.max(1),
                bound: ffi::STOP_ROOM,
            }
        } else {
            Budget {
                bytes: limits.coefficient_memory,
                bound: ffi::STOP_CODEC,
            }
        }
    }
}

/// The error of a failed step: a stop by the room ([`ErrorKind::Limit`], its message starting
/// with [`ROOM`]), else the report's.
fn failed(decoder: &ffi::Decoder<'_>) -> Error {
    let (_, stop, refused) = decoder.count();
    if stop == ffi::STOP_ROOM {
        return Error::new(
            ErrorKind::Limit,
            format!("{ROOM}: the JPEG decoder refused {refused} bytes beyond the room handed over"),
        );
    }
    Error::from_report(decoder.report())
}

/// The start of the message of a stop by the room of [`decode_threaded_in`]: the caller's live
/// bytes and libjpeg's would pass the caller's memory limit.
pub const ROOM: &str = "memory room";

/// [`decode`] within a budget: also gives the peak of libjpeg's memory in the session.
fn decode_in(
    data: &[u8],
    limits: &Limits,
    color: Option<JpegColor>,
    budget: Option<Budget>,
) -> Result<(Decoded, u64), Error> {
    let (memory, scans) = limits.checked()?;
    data_len_check(data)?;
    if let Some(c) = color
        && c.components().is_none()
    {
        return Err(Error::new(
            ErrorKind::Usage,
            "colour Unknown cannot be set explicitly",
        ));
    }
    let mut decoder = ffi::Decoder::new(data)
        .ok_or_else(|| Error::new(ErrorKind::Limit, "no memory for the decoder"))?;
    if let Some(budget) = budget {
        decoder.budget(budget.bytes, budget.bound);
    }
    let raw = decoder
        .header(memory, scans, color.map_or(-1, JpegColor::code))
        .map_err(|()| failed(&decoder))?;

    // An estimate before allocation.
    if raw.precision != 8 {
        return Err(Error::new(
            ErrorKind::Unsupported,
            format!(
                "precision is {} bits: the facade decompresses only 8 bits",
                raw.precision
            ),
        ));
    }
    let components = u8::try_from(raw.out_components)
        .ok()
        .filter(|&c| c > 0)
        .ok_or_else(|| Error::new(ErrorKind::Malformed, "no output components"))?;
    let size = u64::from(raw.out_width)
        .checked_mul(u64::from(raw.out_height))
        .and_then(|n| n.checked_mul(u64::from(components)))
        .filter(|&n| n <= limits.max_output_bytes)
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Limit,
                format!(
                    "output {}×{}×{} exceeds the limit of {} bytes",
                    raw.out_width, raw.out_height, components, limits.max_output_bytes
                ),
            )
        })?;
    let size = usize::try_from(size)
        .map_err(|_| Error::new(ErrorKind::Limit, "output does not fit in the address space"))?;

    decoder.start().map_err(|()| failed(&decoder))?;
    let mut data_out = Vec::new();
    data_out.try_reserve_exact(size).map_err(|_| {
        Error::new(
            ErrorKind::Limit,
            format!("no memory for output of {size} bytes"),
        )
    })?;
    data_out.resize(size, 0);
    decoder.read(&mut data_out).map_err(|()| failed(&decoder))?;

    let color = match raw.out_color {
        ffi::COLOR_GRAY => OutColor::Gray,
        ffi::COLOR_RGB => OutColor::Rgb,
        ffi::COLOR_CMYK => OutColor::Cmyk,
        _ => OutColor::Other { components },
    };
    let (peak, _, _) = decoder.count();
    Ok((
        Decoded {
            width: raw.out_width,
            height: raw.out_height,
            color,
            data: data_out,
            warnings: decoder.report().warnings(),
            warning_count: decoder.report().warning_count(),
            warning_codes: decoder.report().warning_codes(),
            fault: decoder.report().finish_fault(),
        },
        peak,
    ))
}

/// The smallest output of one band of [`decode_threaded`], in bytes.
const BAND_FLOOR: u64 = 4 << 20;

/// [`decode`] on up to `threads` threads: the same `Ok` and `Err` as [`decode`] for every input,
/// limits, colour and thread count, byte for byte (samples, size, colour, warnings, codes, fault).
///
/// A baseline JPEG with restart markers decodes in bands of whole MCU rows, each on its own
/// thread, when all of the following hold on the bytes before any decode; otherwise, and with
/// `threads` below 2, it is [`decode`]:
/// - SOF0 or SOF1 (Huffman, 8 bits) with a height above 0 (no DNL), every component with the
///   vertical sampling factor 1, and exactly one SOS whose scan holds every frame component;
/// - a DRI with Ri > 0 before the SOS, and between the SOS and the EOI only entropy-coded data and
///   ⌈MCUs / Ri⌉ − 1 RST markers in the order 0, 1, …, 7, 0, …;
/// - the image passes the size and limit checks of [`decode`];
/// - at least two bands of at least 4 MiB of output each.
///
/// The ground is ITU-T T.81 | ISO/IEC 10918-1: a restart interval is processed as an independent
/// sequence within a scan (3.1.109); decoding a restart interval resets the DC prediction (E.2.4);
/// an entropy-coded segment is a whole number of bytes (B.1.1.5); RSTm count 0 to 7 from zero in
/// each scan (B.2.1); X'FF' followed by a non-zero byte is a marker (F.1.2.3). The MCUs of a row
/// are ⌈X / (8 · Hmax)⌉ in a scan of several components (A.2.3) and ⌈⌈X · H / Hmax⌉ / 8⌉ in a
/// scan of one (A.1.1, A.2.2); with V = 1 an MCU row is 8 image rows. A band starts on an MCU row
/// that starts a restart interval, so it is a JPEG of its own: the original markers from SOI to
/// the end of the SOS (APP14 and DRI included) with the band's height in the SOF, its
/// entropy-coded segments with the RST markers renumbered from RST0, and EOI. A band after the
/// first also decodes the boundary step before it and drops its rows, so that the RST marker
/// between them is read as in the whole image (leftover bytes before it warn). A band that fails
/// or warns sends the whole image to [`decode`], so errors and warnings are those of [`decode`].
///
/// Limits: the band decoders running at once share `limits.coefficient_memory` (each gets its part,
/// together at most the limit of one [`decode`]). The split changes nothing on today's band path:
/// libjpeg reads that limit only to realize whole-image arrays (`realize_virt_arrays` of the
/// vendored `jmemmgr.c`), which one baseline scan of every component does not ask for; it keeps the
/// sum bounded for a band path of several scans. `fallback` is called once, before that second
/// decode of the whole image after a band failed, so that the caller can charge its work; the
/// work of a fallback is one more [`decode`] of the image.
pub fn decode_threaded(
    data: &[u8],
    limits: &Limits,
    color: Option<JpegColor>,
    threads: usize,
    fallback: &mut dyn FnMut(),
) -> Result<Decoded, Error> {
    decode_bands(data, limits, color, threads, BAND_FLOOR, fallback).map(|(decoded, _)| decoded)
}

/// [`decode_threaded`] handed `room`, the bytes the caller's live checks leave it: libjpeg's
/// memory is bounded by min(`coefficient_memory`, `room`), every block checked before it is made
/// (the band decoders running at once share it as `coefficient_memory`). A stop by the room is
/// [`ErrorKind::Limit`] whose message starts with [`ROOM`]; a stop by `coefficient_memory` is
/// the error [`decode`] gives. `Ok` also gives the peak of libjpeg's memory: one session's, or
/// the sum of each band decoder's largest.
pub fn decode_threaded_in(
    data: &[u8],
    limits: &Limits,
    color: Option<JpegColor>,
    threads: usize,
    room: u64,
    fallback: &mut dyn FnMut(),
) -> Result<(Decoded, u64), Error> {
    let budget = Budget::of(limits, room);
    bands_in(
        data,
        limits,
        color,
        threads,
        BAND_FLOOR,
        Some(budget),
        fallback,
    )
    .map(|(decoded, _, peak)| (decoded, peak))
}

/// [`decode_threaded`] with the smallest band output `floor` in bytes; also the number of bands
/// whose result was kept: 1 when [`decode`] ran.
pub(crate) fn decode_bands(
    data: &[u8],
    limits: &Limits,
    color: Option<JpegColor>,
    threads: usize,
    floor: u64,
    fallback: &mut dyn FnMut(),
) -> Result<(Decoded, usize), Error> {
    bands_in(data, limits, color, threads, floor, None, fallback)
        .map(|(decoded, bands, _)| (decoded, bands))
}

/// [`decode_bands`] within a budget; also gives libjpeg's peak.
fn bands_in(
    data: &[u8],
    limits: &Limits,
    color: Option<JpegColor>,
    threads: usize,
    floor: u64,
    budget: Option<Budget>,
    fallback: &mut dyn FnMut(),
) -> Result<(Decoded, usize, u64), Error> {
    let mut tried = false;
    match banded(data, limits, color, threads, floor, budget, &mut tried) {
        Some(found) => Ok(found),
        None => {
            if tried {
                fallback();
            }
            decode_in(data, limits, color, budget).map(|(decoded, peak)| (decoded, 1, peak))
        }
    }
}

/// The band decoders that run at once and the libjpeg memory limit of each: at most `workers`,
/// each with `memory / decoders` (at least 1, as 0 is no limit in libjpeg), so that together they
/// stay within `memory`, the limit of one [`decode`].
fn share(memory: c_long, workers: u64) -> Option<(u64, c_long)> {
    let workers = workers.min(u64::try_from(memory).ok()?).max(1);
    Some((workers, memory / c_long::try_from(workers).ok()?))
}

/// The marker segments of a band path candidate, read up to the end of its SOS (ITU-T T.81, B.2).
struct Frame {
    /// The offset of the SOF's height (Y).
    height_at: usize,
    width: u32,
    height: u32,
    /// (H, V) of every frame component, in frame order.
    sampling: Vec<(u8, u8)>,
    /// The restart interval Ri of the last DRI.
    restart: u32,
    /// The end of the SOS segment: the entropy-coded data start here.
    scan: usize,
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

/// SOI, then marker segments without fill bytes up to the one SOS; `None` for anything outside the
/// band path.
fn frame_of(data: &[u8]) -> Option<Frame> {
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut pos = 2usize;
    // The offset of the SOF's height, the width, the height, (id, H, V) of every component.
    type Sof = (usize, u32, u32, Vec<(u8, u8, u8)>);
    let mut sof: Option<Sof> = None;
    let mut restart = 0u32;
    loop {
        if *data.get(pos)? != 0xFF {
            return None;
        }
        let marker = *data.get(pos + 1)?;
        let length = usize::from(be16(data, pos + 2)?);
        if length < 2 {
            return None;
        }
        let segment = data.get(pos + 4..pos + 2 + length)?;
        match marker {
            0xC0 | 0xC1 => {
                let count = usize::from(*segment.get(5)?);
                if sof.is_some() || *segment.first()? != 8 || length != 8 + 3 * count || count == 0
                {
                    return None;
                }
                let height = u32::from(be16(segment, 1)?);
                let width = u32::from(be16(segment, 3)?);
                let components = (0..count)
                    .map(|c| {
                        let id = *segment.get(6 + 3 * c)?;
                        let hv = *segment.get(7 + 3 * c)?;
                        Some((id, hv >> 4, hv & 0x0F))
                    })
                    .collect::<Option<Vec<_>>>()?;
                if height == 0
                    || width == 0
                    || components
                        .iter()
                        .any(|&(_, h, v)| !(1..=4).contains(&h) || v != 1)
                {
                    return None;
                }
                sof = Some((pos + 5, width, height, components));
            }
            0xDD => {
                if length != 4 {
                    return None;
                }
                restart = u32::from(be16(segment, 0)?);
            }
            0xC4 | 0xDB | 0xE0..=0xEF | 0xFE => {}
            0xDA => {
                let (height_at, width, height, components) = sof?;
                let count = usize::from(*segment.first()?);
                if length != 6 + 2 * count || count != components.len() || restart == 0 {
                    return None;
                }
                let mut ids: Vec<u8> = (0..count)
                    .map(|c| segment.get(1 + 2 * c).copied())
                    .collect::<Option<Vec<_>>>()?;
                let mut frame_ids: Vec<u8> = components.iter().map(|c| c.0).collect();
                ids.sort_unstable();
                frame_ids.sort_unstable();
                if ids != frame_ids || ids.windows(2).any(|w| w.first() == w.get(1)) {
                    return None;
                }
                return Some(Frame {
                    height_at,
                    width,
                    height,
                    sampling: components.iter().map(|&(_, h, v)| (h, v)).collect(),
                    restart,
                    scan: pos + 2 + length,
                });
            }
            _ => return None,
        }
        pos += 2 + length;
    }
}

/// The MCU geometry of a frame (ITU-T T.81, A.1.1, A.2.2, A.2.3): MCUs per row, MCU rows, image
/// rows per MCU row.
fn mcus(frame: &Frame) -> Option<(u64, u64, u64)> {
    let hmax = u64::from(frame.sampling.iter().map(|s| s.0).max()?);
    let vmax = u64::from(frame.sampling.iter().map(|s| s.1).max()?);
    let (width, height) = (u64::from(frame.width), u64::from(frame.height));
    if let [(h, _)] = frame.sampling.as_slice() {
        let columns = (width * u64::from(*h)).div_ceil(hmax);
        Some((columns.div_ceil(8), height.div_ceil(8), 8))
    } else {
        let rows = 8 * vmax;
        Some((width.div_ceil(8 * hmax), height.div_ceil(rows), rows))
    }
}

/// The entropy-coded segments after the SOS: `count` of them, separated by RST0…RST7 in order and
/// ended by EOI; `None` for any other marker or a missing one.
fn segments(data: &[u8], start: usize, count: u64) -> Option<Vec<(usize, usize)>> {
    let mut out = Vec::with_capacity(usize::try_from(count).ok()?);
    let mut begin = start;
    let mut pos = start;
    loop {
        pos += data.get(pos..)?.iter().position(|&b| b == 0xFF)?;
        let marker = *data.get(pos + 1)?;
        match marker {
            0x00 => pos += 2,
            0xD0..=0xD7 => {
                if u64::from(marker - 0xD0) != out.len() as u64 % 8 || out.len() as u64 + 1 >= count
                {
                    return None;
                }
                out.push((begin, pos));
                pos += 2;
                begin = pos;
            }
            0xD9 => {
                out.push((begin, pos));
                return (out.len() as u64 == count).then_some(out);
            }
            _ => return None,
        }
    }
}

/// The band path of [`decode_bands`]; `None` sends the image to [`decode`]. `tried` is set when
/// the bands start to decode.
fn banded(
    data: &[u8],
    limits: &Limits,
    color: Option<JpegColor>,
    threads: usize,
    floor: u64,
    budget: Option<Budget>,
    tried: &mut bool,
) -> Option<(Decoded, usize, u64)> {
    if threads < 2 {
        return None;
    }
    let frame = frame_of(data)?;
    // The checks of `decode` on the whole image, before any band.
    let (memory, scans) = limits.checked().ok()?;
    data_len_check(data).ok()?;
    if color.is_some_and(|c| c.components().is_none()) {
        return None;
    }
    let mut decoder = ffi::Decoder::new(data)?;
    let raw = decoder
        .header(memory, scans, color.map_or(-1, JpegColor::code))
        .ok()?;
    drop(decoder);
    if raw.precision != 8
        || raw.progressive != 0
        || raw.arithmetic != 0
        || raw.lossless != 0
        || (raw.width, raw.height) != (frame.width, frame.height)
        || (raw.out_width, raw.out_height) != (frame.width, frame.height)
        || usize::try_from(raw.components).ok()? != frame.sampling.len()
    {
        return None;
    }
    let components = u8::try_from(raw.out_components).ok().filter(|&c| c > 0)?;
    let stride = u64::from(raw.out_width).checked_mul(u64::from(components))?;
    let size = stride
        .checked_mul(u64::from(raw.out_height))
        .filter(|&n| n <= limits.max_output_bytes)?;
    let size = usize::try_from(size).ok()?;
    let stride = usize::try_from(stride).ok()?;

    let (per_row, mcu_rows, rows_per) = mcus(&frame)?;
    let restart = u64::from(frame.restart);
    // Boundaries: the MCU rows r with r × per_row a multiple of Ri.
    let step = restart / gcd(restart, per_row);
    let steps = mcu_rows.div_ceil(step);
    let threads = u64::try_from(threads).ok()?;
    let bands = threads
        .saturating_mul(4)
        .min(steps)
        .min(size as u64 / floor.max(1));
    if bands < 2 {
        return None;
    }
    let total = per_row.checked_mul(mcu_rows)?;
    let segments = segments(data, frame.scan, total.div_ceil(restart))?;

    // Band k: the steps ⌊k·P/B⌋ … ⌊(k+1)·P/B⌋ − 1. A band after the first also decodes the step
    // before it (the lead-in, rows dropped): the whole image processes the RST marker between them
    // with its leftover bits and bytes, which a band ending in EOI would not (T2).
    let mut plan = Vec::new();
    for k in 0..bands {
        let first = k * steps / bands * step;
        let last = ((k + 1) * steps / bands * step).min(mcu_rows);
        let lead = if k == 0 { 0 } else { step };
        let top = first * rows_per;
        let bottom = if last == mcu_rows {
            u64::from(frame.height)
        } else {
            last * rows_per
        };
        let from = usize::try_from((first - lead) * per_row / restart).ok()?;
        let to = usize::try_from((last * per_row).div_ceil(restart)).ok()?;
        plan.push(Band {
            skip: u32::try_from(lead * rows_per).ok()?,
            rows: u32::try_from(bottom.checked_sub(top)?).ok()?,
            segments: segments.get(from..to)?,
        });
    }

    let mut out = Vec::new();
    out.try_reserve_exact(size).ok()?;
    out.resize(size, 0);
    let mut slices = Vec::with_capacity(plan.len());
    let mut rest = out.as_mut_slice();
    for band in &plan {
        let (head, tail) = rest.split_at_mut_checked(stride.checked_mul(band.rows as usize)?)?;
        slices.push(std::sync::Mutex::new(Some(head)));
        rest = tail;
    }
    if !rest.is_empty() {
        return None;
    }
    let (workers, memory) = share(memory, threads.min(bands))?;
    // The budget split as the memory limit.
    let budget = budget.map(|budget| Budget {
        bytes: (budget.bytes / workers).max(1),
        ..budget
    });
    let job = Job {
        budget,
        whole: data,
        head: data.get(..frame.scan)?,
        height_at: frame.height_at,
        memory,
        scans,
        color: color.map_or(-1, JpegColor::code),
        raw,
    };
    *tried = true;
    let peak = run_bands(&job, &plan, &slices, workers)?;
    drop(slices);
    let color = match raw.out_color {
        ffi::COLOR_GRAY => OutColor::Gray,
        ffi::COLOR_RGB => OutColor::Rgb,
        ffi::COLOR_CMYK => OutColor::Cmyk,
        _ => OutColor::Other { components },
    };
    Some((
        Decoded {
            width: raw.out_width,
            height: raw.out_height,
            color,
            data: out,
            warnings: Vec::new(),
            warning_count: 0,
            warning_codes: Vec::new(),
            fault: None,
        },
        plan.len(),
        peak,
    ))
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// One band: the rows of its lead-in step, its image rows, and the entropy-coded segments of
/// both.
struct Band<'d> {
    skip: u32,
    rows: u32,
    segments: &'d [(usize, usize)],
}

/// What every band decode shares.
struct Job<'d> {
    /// The image's bytes.
    whole: &'d [u8],
    /// The original bytes from SOI to the end of the SOS.
    head: &'d [u8],
    height_at: usize,
    /// The libjpeg memory limit of one band decoder ([`share`]).
    memory: c_long,
    /// The budget of one band decoder: the caller's split as `memory`.
    budget: Option<Budget>,
    scans: c_uint,
    color: i32,
    /// The whole image's header and output, as libjpeg sees them.
    raw: ffi::RawHeader,
}

type Slot<'o> = std::sync::Mutex<Option<&'o mut [u8]>>;

/// Decodes the bands on `workers` threads, the calling one among them; each takes the next band
/// from a counter. `None` when a band failed or warned, or a worker did not return; else the sum
/// over the workers of each one's largest libjpeg peak.
fn run_bands(job: &Job<'_>, plan: &[Band<'_>], slices: &[Slot<'_>], workers: u64) -> Option<u64> {
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    let failed = AtomicBool::new(false);
    let next = AtomicUsize::new(0);
    let peaks = AtomicU64::new(0);
    let work = || {
        #[cfg(test)]
        crate::worker_class::seen();
        let mut largest = 0u64;
        while !failed.load(Ordering::Relaxed) {
            let k = next.fetch_add(1, Ordering::Relaxed);
            let (Some(band), Some(slot)) = (plan.get(k), slices.get(k)) else {
                break;
            };
            let out = slot.lock().ok().and_then(|mut slot| slot.take());
            match out.and_then(|out| decode_band(job, band, out)) {
                Some(peak) => largest = largest.max(peak),
                None => failed.store(true, Ordering::Relaxed),
            }
        }
        peaks.fetch_add(largest, Ordering::Relaxed);
    };
    // The workers take the calling thread's priority class.
    let class = ifpdf_host::ThreadClass::current();
    let worker = || {
        class.apply();
        work();
    };
    std::thread::scope(|scope| {
        let handles: Vec<_> = (1..workers)
            .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, worker).ok())
            .collect();
        work();
        for handle in handles {
            if handle.join().is_err() {
                failed.store(true, Ordering::Relaxed);
            }
        }
    });
    (!failed.load(Ordering::Relaxed)).then(|| peaks.load(Ordering::Relaxed))
}

/// One band as a JPEG of its own into `out`; `true` when it decoded without a warning to the
/// whole image's width, colour and components.
fn decode_band(job: &Job<'_>, band: &Band<'_>, out: &mut [u8]) -> Option<u64> {
    let bytes = band_bytes(job, band)?;
    let mut decoder = ffi::Decoder::new(&bytes)?;
    if let Some(budget) = job.budget {
        decoder.budget(budget.bytes, budget.bound);
    }
    let raw = decoder.header(job.memory, job.scans, job.color).ok()?;
    if (
        raw.out_width,
        raw.out_height,
        raw.out_components,
        raw.out_color,
    ) != (
        job.raw.out_width,
        band.skip.saturating_add(band.rows),
        job.raw.out_components,
        job.raw.out_color,
    ) {
        return None;
    }
    (decoder.start().is_ok()
        && decoder.read_after(band.skip, out).is_ok()
        && decoder.report().warning_count() == 0)
        .then(|| decoder.count().0)
}

/// The band's JPEG: the head with the height of the band and its lead-in in the SOF, their segments
/// with RST markers renumbered from RST0, EOI.
fn band_bytes(job: &Job<'_>, band: &Band<'_>) -> Option<Vec<u8>> {
    let length: usize = band.segments.iter().map(|&(a, b)| b - a + 2).sum();
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(job.head.len() + length).ok()?;
    bytes.extend_from_slice(job.head);
    let height = u16::try_from(band.skip.checked_add(band.rows)?)
        .ok()?
        .to_be_bytes();
    bytes
        .get_mut(job.height_at..job.height_at + 2)?
        .copy_from_slice(&height);
    for (i, &(a, b)) in band.segments.iter().enumerate() {
        if i > 0 {
            bytes.extend_from_slice(&[0xFF, 0xD0 + ((i - 1) % 8) as u8]);
        }
        bytes.extend_from_slice(job.whole.get(a..b)?);
    }
    bytes.extend_from_slice(&[0xFF, 0xD9]);
    Some(bytes)
}

/// Pixel layout for compression.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pixels {
    Gray,
    Rgb,
    Cmyk,
}

impl Pixels {
    fn components(self) -> usize {
        match self {
            Pixels::Gray => 1,
            Pixels::Rgb => 3,
            Pixels::Cmyk => 4,
        }
    }
}

/// Chroma subsampling for YCbCr and YCCK.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subsampling {
    S444,
    S422,
    /// Default of libjpeg and `cjpeg`.
    S420,
}

/// Image to compress: rows from top to bottom without padding.
#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub data: &'a [u8],
}

/// Compression parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EncodeOptions {
    /// 1..=100, default 75, as in `cjpeg`.
    pub quality: u8,
    /// Subsampling of component 0 (and K of YCCK); for gray and without YCC everything is 1×1.
    pub subsampling: Subsampling,
    /// `None`: RGB gives YCbCr, CMYK stays as it is; `Some(true)` is YCbCr/YCCK,
    /// `Some(false)` is no conversion.
    pub ycc: Option<bool>,
    /// JFIF density (`Xdensity` = `Ydensity`) in pixels per inch, written with units 1, which
    /// JFIF 1.02 calls 'dots per inch'; `None` is 1:1 without units, as in `cjpeg`.
    /// JFIF is written for gray and YCbCr only.
    pub ppi: Option<u16>,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        EncodeOptions {
            quality: 75,
            subsampling: Subsampling::S420,
            ycc: None,
            ppi: None,
        }
    }
}

/// Compresses an image into a baseline JPEG (`jpeg_set_defaults`,
/// `jpeg_set_quality(q, TRUE)`). The markers are only those that libjpeg writes: JFIF
/// for gray and YCbCr, Adobe for RGB without YCC, CMYK and YCCK. CMYK is written as given.
/// An output over `c_ulong::MAX` bytes (on Windows, 4 GiB less one byte) gives
/// [`ErrorKind::Limit`]: libjpeg returns the size as `unsigned long`.
pub fn encode(image: &Image<'_>, options: &EncodeOptions) -> Result<Vec<u8>, Error> {
    let usage = |m: String| Error::new(ErrorKind::Usage, m);
    let expected = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|n| n.checked_mul(image.pixels.components()));
    if image.width != 0 && image.height != 0 && expected != Some(image.data.len()) {
        return Err(usage(format!(
            "data length {} is not {}×{}×{}",
            image.data.len(),
            image.width,
            image.height,
            image.pixels.components()
        )));
    }
    let args = encode_args(image.width, image.height, image.pixels, options)?;
    ffi::encode(image.data, &args).map_err(|report| Error::from_report(&report))
}

/// Profile data in one APP2 `ICC_PROFILE` marker: 65 533 bytes of marker data without the
/// 14 bytes of the signature `ICC_PROFILE\0`, the chunk number and the chunk count (ICC.1:2022,
/// Annex B.4).
pub const ICC_CHUNK: usize = 65_519;

/// At most 255 APP2 chunks: the chunk number and the chunk count are one byte each (ICC.1:2022,
/// Annex B.4).
pub const ICC_CHUNKS_MAX: usize = 255;

/// APP2 marker bytes of a profile of length `len`: the profile plus 18 bytes per chunk: marker (2),
/// length (2), signature with the chunk number and the chunk count (14).
pub fn icc_markers_size(len: usize) -> u64 {
    let chunks = len.div_ceil(ICC_CHUNK) as u64;
    (len as u64).saturating_add(18 * chunks)
}

/// An ICC profile for APP2: not empty, at most [`ICC_CHUNKS_MAX`] chunks.
fn check_icc(icc: Option<&[u8]>) -> Result<&[u8], Error> {
    match icc {
        None => Ok(&[]),
        Some([]) => Err(Error::new(ErrorKind::Usage, "ICC profile is empty")),
        Some(icc) if icc.len().div_ceil(ICC_CHUNK) > ICC_CHUNKS_MAX => Err(Error::new(
            ErrorKind::Usage,
            format!(
                "ICC profile of {} bytes exceeds {} APP2 chunks of {ICC_CHUNK}",
                icc.len(),
                ICC_CHUNKS_MAX
            ),
        )),
        Some(icc) => Ok(icc),
    }
}

/// [`encode`] with an ICC profile in APP2 `ICC_PROFILE` markers (ICC.1:2022, Annex B.4): the
/// markers go after JFIF or Adobe, before the tables. `None` gives the same bytes as [`encode`].
/// An empty profile and a profile of more than 255 chunks give [`ErrorKind::Usage`].
///
pub fn encode_with_icc(
    image: &Image<'_>,
    options: &EncodeOptions,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, Error> {
    let icc = check_icc(icc)?;
    if icc.is_empty() {
        return encode(image, options);
    }
    let expected = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|n| n.checked_mul(image.pixels.components()));
    if image.width != 0 && image.height != 0 && expected != Some(image.data.len()) {
        return Err(Error::new(
            ErrorKind::Usage,
            format!(
                "data length {} is not {}×{}×{}",
                image.data.len(),
                image.width,
                image.height,
                image.pixels.components()
            ),
        ));
    }
    let args = encode_args(image.width, image.height, image.pixels, options)?;
    ffi::encode_icc(image.data, &args, icc).map_err(|report| Error::from_report(&report))
}

/// Checking the compression parameters and the shim numbers, shared by [`encode`] and [`Encoder`].
fn encode_args(
    width: u32,
    height: u32,
    pixels: Pixels,
    options: &EncodeOptions,
) -> Result<ffi::EncodeArgs, Error> {
    let usage = |m: String| Error::new(ErrorKind::Usage, m);
    if width == 0 || height == 0 {
        return Err(usage(format!("zero size {width}×{height}")));
    }
    if !(1..=100).contains(&options.quality) {
        return Err(usage(format!(
            "quality {} is outside 1..=100",
            options.quality
        )));
    }
    let jfif = match (pixels, options.ycc) {
        (Pixels::Gray, Some(true)) => {
            return Err(usage("gray has no YCC".to_string()));
        }
        (Pixels::Gray, _) => true,
        (Pixels::Rgb, None | Some(true)) => true,
        (Pixels::Rgb, Some(false)) | (Pixels::Cmyk, _) => false,
    };
    if options.ppi == Some(0) {
        return Err(usage("density is 0 pixels per inch".to_string()));
    }
    if options.ppi.is_some() && !jfif {
        return Err(usage(
            "ppi is written to JFIF, and JFIF exists only for gray and YCbCr".to_string(),
        ));
    }
    Ok(ffi::EncodeArgs {
        width,
        height,
        pixels: match pixels {
            Pixels::Gray => 0,
            Pixels::Rgb => 1,
            Pixels::Cmyk => 2,
        },
        quality: i32::from(options.quality),
        subsampling: match options.subsampling {
            Subsampling::S444 => 0,
            Subsampling::S422 => 1,
            Subsampling::S420 => 2,
        },
        ycc: match options.ycc {
            None => -1,
            Some(false) => 0,
            Some(true) => 1,
        },
        ppi: options.ppi.map_or(0, u32::from),
        progressive: false,
        lossless: false,
        out_cap: 0,
    })
}

/// Row-wise compression: the same parameters and the same bytes as [`encode`] on the whole image,
/// but the rows are fed in parts and the output is taken after each call ([`Encoder::output`],
/// [`Encoder::consume`]), so memory does not grow with the height.
pub struct Encoder {
    stream: ffi::Stream,
    width: u32,
    height: u32,
    components: usize,
    /// Rows fed so far.
    rows: u32,
}

impl Encoder {
    /// Starts compressing an image `width × height` of layout `pixels`.
    pub fn new(
        width: u32,
        height: u32,
        pixels: Pixels,
        options: &EncodeOptions,
    ) -> Result<Encoder, Error> {
        Encoder::with_icc(width, height, pixels, options, None)
    }

    /// [`Encoder::new`] with an ICC profile in APP2 markers: the same bytes as
    /// [`encode_with_icc`]; `None` gives the same as [`Encoder::new`].
    pub fn with_icc(
        width: u32,
        height: u32,
        pixels: Pixels,
        options: &EncodeOptions,
        icc: Option<&[u8]>,
    ) -> Result<Encoder, Error> {
        let icc = check_icc(icc)?;
        let args = encode_args(width, height, pixels, options)?;
        let stream =
            ffi::Stream::start_icc(&args, icc).map_err(|report| Error::from_report(&report))?;
        Ok(Encoder {
            stream,
            width,
            height,
            components: pixels.components(),
            rows: 0,
        })
    }

    /// The next rows from top to bottom in sequence, without padding; the number of rows is the
    /// length of `data` divided by the bytes per row, not more than the rows left.
    pub fn write_rows(&mut self, data: &[u8]) -> Result<(), Error> {
        let usage = |m: String| Error::new(ErrorKind::Usage, m);
        let stride = (self.width as usize).saturating_mul(self.components);
        if stride == 0 || !data.len().is_multiple_of(stride) {
            return Err(usage(format!(
                "length {} is not a multiple of the row of {stride} bytes",
                data.len()
            )));
        }
        let rows = u32::try_from(data.len() / stride).unwrap_or(u32::MAX);
        if rows > self.height - self.rows {
            return Err(usage(format!(
                "rows {rows} exceed the remaining {}",
                self.height - self.rows
            )));
        }
        self.stream.write(data).map_err(Error::from_report)?;
        self.rows += rows;
        Ok(())
    }

    /// End of compression: all rows are fed; the last bytes are in [`Encoder::output`].
    pub fn finish(&mut self) -> Result<(), Error> {
        if self.rows != self.height {
            return Err(Error::new(
                ErrorKind::Usage,
                format!("rows supplied: {} of {}", self.rows, self.height),
            ));
        }
        self.stream.finish().map_err(Error::from_report)
    }

    /// Bytes accumulated since the last [`Encoder::consume`].
    pub fn output(&self) -> &[u8] {
        self.stream.output()
    }

    /// Forgets the accumulated bytes (the caller has already written them).
    pub fn consume(&mut self) {
        self.stream.clear();
    }
}

/// Compression parameters with a table scale, like the DCT of gs `pdfwrite`: the Adobe marker
/// always, no JFIF, standard Huffman tables, baseline JPEG.
///
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScaledOptions {
    /// Scale of the ITU-T T.81 Annex K tables in percent: an element is ⌊(Kᵢ·scale + 50)/100⌋,
    /// clamped to [1, 255] (`jpeg_set_linear_quality(scale, TRUE)`, `libjpeg.txt`).
    pub scale: u16,
    /// Subsampling of components 0 and 3 (Y and K of YCCK, C and K of CMYK, L of Lab); the others
    /// are 1×1,
    /// in any space, as in gs (`[2 1 1 2]` is [`Subsampling::S420`]).
    pub subsampling: Subsampling,
    /// `None`: RGB gives YCbCr, CMYK stays as it is; `Some(true)` is YCbCr/YCCK, `Some(false)` is
    /// no conversion. The transform code is in the Adobe marker.
    pub ycc: Option<bool>,
}

/// Compresses an image with a table scale: the same bytes as [`Encoder::new_scaled`]
/// with all rows at once.
pub fn encode_scaled(image: &Image<'_>, options: &ScaledOptions) -> Result<Vec<u8>, Error> {
    let expected = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|n| n.checked_mul(image.pixels.components()));
    if image.width != 0 && image.height != 0 && expected != Some(image.data.len()) {
        return Err(Error::new(
            ErrorKind::Usage,
            format!(
                "data length {} is not {}×{}×{}",
                image.data.len(),
                image.width,
                image.height,
                image.pixels.components()
            ),
        ));
    }
    let mut encoder = Encoder::new_scaled(image.width, image.height, image.pixels, options)?;
    encoder.write_rows(image.data)?;
    encoder.finish()?;
    Ok(encoder.output().to_vec())
}

impl Encoder {
    /// Starts compression with a table scale ([`ScaledOptions`]); rows and output are as in
    /// [`Encoder::new`].
    pub fn new_scaled(
        width: u32,
        height: u32,
        pixels: Pixels,
        options: &ScaledOptions,
    ) -> Result<Encoder, Error> {
        let usage = |m: String| Error::new(ErrorKind::Usage, m);
        if width == 0 || height == 0 {
            return Err(usage(format!("zero size {width}×{height}")));
        }
        if pixels == Pixels::Gray && options.ycc == Some(true) {
            return Err(usage("gray has no YCC".to_string()));
        }
        let args = ffi::ScaledArgs {
            width,
            height,
            pixels: match pixels {
                Pixels::Gray => 0,
                Pixels::Rgb => 1,
                Pixels::Cmyk => 2,
            },
            scale: i32::from(options.scale),
            subsampling: match options.subsampling {
                Subsampling::S444 => 0,
                Subsampling::S422 => 1,
                Subsampling::S420 => 2,
            },
            ycc: match options.ycc {
                None => -1,
                Some(false) => 0,
                Some(true) => 1,
            },
        };
        let stream =
            ffi::Stream::start_scaled(&args).map_err(|report| Error::from_report(&report))?;
        Ok(Encoder {
            stream,
            width,
            height,
            components: pixels.components(),
            rows: 0,
        })
    }
}
