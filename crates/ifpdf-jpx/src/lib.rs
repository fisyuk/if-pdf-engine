//! Facade over OpenJPEG 2.5.4 with two patches of the reference (brief S1-17, R1, R11, R13,
//! R15): JPEG 2000 decompression (JP2 and raw J2K) and its own parsing of the `jp2h` boxes.
//! The library is vendored as a slice (`vendor/`, patches applied in advance) and built by
//! `build.rs` without threads; OpenJPEG memory is counted by a thread-local counting
//! allocator (`csrc/alloc.c`). No OpenJPEG type is exposed.
//!
//! Decompression uses the OpenJPEG defaults: all layers, no `reduce`. The output is all components
//! (alpha too) as `i32` samples by planes. The output size is checked against the
//! header before decompression, OpenJPEG memory by the `Limits::max_memory` budget.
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

use std::fmt;

#[allow(unsafe_code)]
mod ffi;
mod jp2h;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vendor_check;

pub use jp2h::Ihdr;

/// Name and version of the vendored library (Homebrew formula with its revision).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Library {
    pub name: &'static str,
    pub version: &'static str,
}

/// Vendored OpenJPEG: `openjpeg` `2.5.4_1`. Reports only.
pub fn library() -> Library {
    Library {
        name: env!("PDFE_JPX_LIBRARY_NAME"),
        version: env!("PDFE_JPX_LIBRARY_VERSION"),
    }
}

/// Flags for contracting `a·b + c` into FMA with which OpenJPEG is built on this target (brief,
/// R15).
pub fn fma_flags() -> &'static str {
    env!("PDFE_JPX_FMA_FLAGS")
}

/// The kind of a facade error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// Broken stream or boxes; an OpenJPEG decompression error.
    Malformed,
    /// Not supported: including x86_64 without FMA3 and AVX (R15).
    Unsupported,
    /// Limit exceeded: output, OpenJPEG memory, number of components.
    Limit,
    /// Invalid call: limits.
    Usage,
}

/// Facade error: kind and text (for OpenJPEG errors, its messages).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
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
            ffi::KIND_MALFORMED | ffi::KIND_OK => ErrorKind::Malformed,
            _ => ErrorKind::Malformed,
        };
        let text = report.message();
        Error::new(
            kind,
            if text.is_empty() {
                "the JPEG 2000 decoder refused without a message".to_string()
            } else {
                text
            },
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for Error {}

/// Limits. Defaults: output and OpenJPEG memory 1 GiB each (brief, R13), up to 32
/// components (the largest DeviceN, ISO 32000-1, Annex C).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Output: Σ width·height·4 bytes over the components.
    pub max_output_bytes: u64,
    /// OpenJPEG memory (counting allocator), inclusive.
    pub max_memory: u64,
    /// Largest number of components; more gives [`ErrorKind::Limit`] before decompression.
    pub max_components: u16,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_output_bytes: 1 << 30,
            max_memory: 1 << 30,
            max_components: 32,
        }
    }
}

/// Component by the codestream (after decompression, by the output).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Component {
    pub precision: u8,
    pub signed: bool,
    pub dx: u32,
    pub dy: u32,
    /// The first sample on the component's own grid (T.800, B-6): `⌈X/dx⌉` of the image area.
    pub x0: u32,
    pub y0: u32,
    pub width: u32,
    pub height: u32,
    /// Alpha by `cdef` (only after decompression without `raw_palette`).
    pub alpha: bool,
}

/// The `colr` box (T.800, I.5.3.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Colr {
    /// METH 1: an enumerated colour space (12 CMYK, 16 sRGB, 17 gray, 18 sYCC…).
    Enumerated(u32),
    /// METH 1, EnumCS 14 (CIELab): the parameter bytes after EnumCS as they are, none for the
    /// defaults (ITU-T T.801, Annex M).
    CieLab(Vec<u8>),
    /// METH 2: a restricted ICC profile.
    Icc(Vec<u8>),
    /// Another METH (part 2 of the standard).
    Other { method: u8 },
}

/// The `pclr` and `cmap` boxes (I.5.3.4, I.5.3.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub entries: u16,
    /// Columns: (bits, sign).
    pub columns: Vec<(u8, bool)>,
    /// Entries by rows: entries × columns.
    pub values: Vec<u32>,
    /// `cmap`: (component, type 0 for direct | 1 for palette, column).
    pub cmap: Vec<(u16, u8, u8)>,
}

/// A `cdef` row (I.5.3.6): channel, type (0 colour, 1 alpha, 2 premultiplied alpha), association.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelDef {
    pub index: u16,
    pub kind: u16,
    pub assoc: u16,
}

/// Its own parsing of `jp2h`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Boxes {
    pub ihdr: Option<Ihdr>,
    /// All `colr` boxes in order; OpenJPEG and gs take the first (measurement M4).
    pub colr: Vec<Colr>,
    pub pclr: Option<Palette>,
    pub cdef: Vec<ChannelDef>,
}

/// Image header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// A raw J2K codestream without JP2 boxes.
    pub codestream_only: bool,
    /// The image area on the reference grid starts here (T.800, B.2).
    pub x0: u32,
    pub y0: u32,
    pub width: u32,
    pub height: u32,
    pub components: Vec<Component>,
    pub boxes: Boxes,
}

/// Decompression parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Without `pclr`, `cmap`, `cdef`: raw indices (for the `Indexed` of a PDF dictionary).
    pub raw_palette: bool,
    /// Strict OpenJPEG mode: a truncated stream is an error, there is no partial output
    /// (measurement M4: gs does not draw a truncated JPX).
    pub strict: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            raw_palette: false,
            strict: true,
        }
    }
}

/// Result of decompression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    /// Components by the output (after the palette and `cdef`).
    pub header: Header,
    /// All components, alpha too: samples by rows.
    pub planes: Vec<Vec<i32>>,
    /// The first 16 OpenJPEG warnings.
    pub warnings: Vec<String>,
    pub warning_count: u64,
    /// Largest OpenJPEG memory during decompression, in bytes.
    pub peak_memory: u64,
}

fn kind_of(data: &[u8]) -> Result<bool, Error> {
    if data.starts_with(&jp2h::SIGNATURE) {
        Ok(true)
    } else if data.starts_with(&jp2h::SOC_SIZ) {
        Ok(false)
    } else {
        Err(Error::new(
            ErrorKind::Malformed,
            "JPX: no JP2 signature and no codestream start",
        ))
    }
}

fn check_limits(limits: &Limits) -> Result<(), Error> {
    if limits.max_memory == 0 || limits.max_output_bytes == 0 || limits.max_components == 0 {
        return Err(Error::new(
            ErrorKind::Usage,
            "JPX limits must be greater than 0",
        ));
    }
    Ok(())
}

fn components(comps: &[ffi::Comp]) -> Vec<Component> {
    comps
        .iter()
        .map(|c| Component {
            precision: u8::try_from(c.prec).unwrap_or(u8::MAX),
            signed: c.sgnd != 0,
            dx: c.dx,
            dy: c.dy,
            x0: c.x0,
            y0: c.y0,
            width: c.w,
            height: c.h,
            alpha: c.alpha != 0,
        })
        .collect()
}

fn header_of(info: &ffi::Info, comps: &[ffi::Comp], jp2: bool, boxes: Boxes) -> Header {
    Header {
        codestream_only: !jp2,
        x0: info.x0,
        y0: info.y0,
        width: info.x1.saturating_sub(info.x0),
        height: info.y1.saturating_sub(info.y0),
        components: components(comps),
        boxes,
    }
}

fn own_boxes(data: &[u8], jp2: bool) -> Result<Boxes, Error> {
    if !jp2 {
        return Ok(Boxes::default());
    }
    let parsed = jp2h::parse(data)?;
    Ok(Boxes {
        ihdr: parsed.ihdr,
        colr: parsed.colr,
        pclr: parsed.pclr,
        cdef: parsed.cdef,
    })
}

/// Header without decompression: SIZ and its own parsing of the boxes. A number of components above
/// `max_components` gives [`ErrorKind::Limit`].
pub fn read_header(data: &[u8], limits: &Limits) -> Result<Header, Error> {
    check_limits(limits)?;
    ffi::cpu_check()?;
    let jp2 = kind_of(data)?;
    let boxes = own_boxes(data, jp2)?;
    let cap = usize::from(limits.max_components);
    let (info, comps, _) =
        ffi::read_header(data, jp2, limits.max_memory, cap).map_err(|r| Error::from_report(&r))?;
    if info.numcomps > u32::from(limits.max_components) {
        return Err(Error::new(
            ErrorKind::Limit,
            format!(
                "JPX: {} components, limit max_components {}",
                info.numcomps, limits.max_components
            ),
        ));
    }
    Ok(header_of(&info, &comps, jp2, boxes))
}

/// Estimate of the output by the header: Σ w·h·4 over the components; with a palette and without
/// `raw_palette`, the palette columns have the size of the component to which it is applied.
/// Bytes of the samples of `Decoded::planes` (i32, after the palette) are the output memory of the
/// facade before
/// the copy into rows; by the header, before decompression.
pub fn planes_memory(header: &Header, options: &Options) -> u64 {
    u64::try_from(estimate(header, options)).unwrap_or(u64::MAX)
}

/// The decode's working memory by the header (brief S1-226, decision 4): OpenJPEG's, the planes
/// ([`planes_memory`]) plus 256 KiB plus an eighth of a byte per component sample, and the planes
/// [`decode`] copies out while OpenJPEG's image lives, [`planes_memory`] again. Counted runs
/// (`docs/tasks/S1-226/design.md`, step 1 (b)): OpenJPEG's peak beyond the planes is 90 to 130 KiB
/// on the fixtures of at most 12 288 samples a component and 3.4 MiB on 8192 × 4096 (0.10 a
/// sample), the counted peak of the whole decode twice the planes and that; an image of many tiles
/// may pass it (`TO MEASURE`), where the budget refuses at the allocation.
pub fn working_memory(header: &Header, options: &Options) -> u64 {
    let samples: u64 = header
        .components
        .iter()
        .map(|c| u64::from(c.width).saturating_mul(u64::from(c.height)))
        .fold(0, u64::saturating_add);
    planes_memory(header, options)
        .saturating_mul(2)
        .saturating_add(256 << 10)
        .saturating_add(samples / 8)
}

fn estimate(header: &Header, options: &Options) -> u128 {
    let plane = |c: &Component| c.width as u128 * c.height as u128 * 4;
    match (&header.boxes.pclr, options.raw_palette) {
        (Some(palette), false) => {
            let biggest = header.components.iter().map(plane).max().unwrap_or(0);
            let columns = palette.columns.len().max(palette.cmap.len()) as u128;
            biggest * columns + header.components.iter().map(plane).sum::<u128>()
        }
        _ => header.components.iter().map(plane).sum(),
    }
}

/// Decompression. An output above `max_output_bytes` gives [`ErrorKind::Limit`] before
/// decompression;
/// OpenJPEG memory above `max_memory` gives [`ErrorKind::Limit`].
pub fn decode(data: &[u8], limits: &Limits, options: &Options) -> Result<Decoded, Error> {
    let header = read_header(data, limits)?;
    let need = estimate(&header, options);
    if need > limits.max_output_bytes as u128 {
        return Err(Error::new(
            ErrorKind::Limit,
            format!(
                "image_bytes: JPX output {need} bytes, limit {}",
                limits.max_output_bytes
            ),
        ));
    }
    let jp2 = !header.codestream_only;
    let cap = usize::from(limits.max_components);
    let max_output = limits.max_output_bytes;
    let result = ffi::decode(
        data,
        jp2,
        limits.max_memory,
        options.raw_palette,
        options.strict,
        cap,
        |_, comps| {
            let total: u128 = comps.iter().map(|c| c.w as u128 * c.h as u128 * 4).sum();
            if total > max_output as u128 {
                Err(Error::new(
                    ErrorKind::Limit,
                    format!("image_bytes: JPX output {total} bytes, limit {max_output}"),
                ))
            } else {
                Ok(())
            }
        },
    );
    match result {
        Ok((info, comps, planes, report)) => Ok(Decoded {
            header: header_of(&info, &comps, jp2, header.boxes),
            planes,
            warnings: report.warnings(),
            warning_count: report.warning_count(),
            peak_memory: report.peak(),
        }),
        Err(Ok(report)) => Err(Error::from_report(&report)),
        Err(Err(error)) => Err(error),
    }
}
