//! Facade over OpenJPEG 2.5.4 with two patches of the reference: JPEG 2000 decompression
//! (JP2 and raw J2K) and its own parsing of the `jp2h` boxes. The library is vendored as a
//! slice (`vendor/`, patches applied in advance) and built by `build.rs` without threads;
//! OpenJPEG memory is counted by a thread-local counting allocator (`csrc/alloc.c`). No
//! OpenJPEG type is exposed.
//!
//! Decompression uses the OpenJPEG defaults: all layers, no `reduce`. The output is all components
//! (alpha too) as `i32` samples by planes, read in OpenJPEG's memory ([`decode_view`]) or copied
//! ([`decode`]), or one component alone ([`decode_component`]). The output size is checked against the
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

mod codestream;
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

/// Flags for contracting `a·b + c` into FMA with which OpenJPEG is built on this target.
///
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

/// Limits. Defaults: output and OpenJPEG memory 1 GiB each, up to 32 components
/// (the largest DeviceN, ISO 32000-1, Annex C).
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
    /// The `colr` boxes in the order a PDF processor tries them (ISO 32000-2, 7.4.9): by PREC and
    /// APPROX in a file with the `ftyp` brand `jpx ` or `jpxb`, in file order in another one, where
    /// both fields are reserved (ITU-T T.801, M.11.7.2).
    pub colr: Vec<Colr>,
    /// The place in `colr` of the file's first box, the one OpenJPEG and gs take.
    pub colr_first: usize,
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
    /// The nominal tile size (T.800, B.3), and whether the image has several tiles.
    pub tile: (u32, u32),
    pub tiled: bool,
    /// The bytes of the whole stream.
    pub coded: u64,
    /// The memory OpenJPEG took to read this header, tables for every tile among it.
    pub memory: u64,
    /// Rsiz (T.800, A.5.1) names an extension of Part 2, or cannot be read.
    pub part2: bool,
    /// The declared tiles, and those of them without a tile-part.
    tiles: u32,
    empty_tiles: u32,
    /// OpenJPEG's tables for the code blocks and precincts of one tile.
    tables: u64,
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
    /// The first 16 OpenJPEG warnings, behind the facade's own one on tiles without data.
    pub warnings: Vec<String>,
    pub warning_count: u64,
    /// Largest OpenJPEG memory during decompression, in bytes.
    pub peak_memory: u64,
}

/// Result of decompression in OpenJPEG's own memory ([`decode_view`]).
#[derive(Clone, Debug)]
pub struct View<'a> {
    /// Components by the output, as in [`Decoded`].
    pub header: Header,
    /// Their samples by rows, not copied.
    pub planes: &'a [&'a [i32]],
    /// The first 16 OpenJPEG warnings, behind the facade's own one on tiles without data.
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

fn own_boxes(data: &[u8], jp2: bool) -> Result<Boxes, Error> {
    if !jp2 {
        return Ok(Boxes::default());
    }
    let parsed = jp2h::parse(data)?;
    Ok(Boxes {
        ihdr: parsed.ihdr,
        colr: parsed.colr,
        colr_first: parsed.colr_first,
        pclr: parsed.pclr,
        cdef: parsed.cdef,
    })
}

/// What OpenJPEG takes at most to read the header of `data`, by the SIZ segment: its tables for every
/// declared tile. `None` where there is no such segment, or OpenJPEG refuses it before its tables.
pub fn header_memory(data: &[u8]) -> Option<u64> {
    codestream::siz(data).map(|siz| siz.header_memory())
}

/// Header without decompression: SIZ and its own parsing of the boxes. A number of components above
/// `max_components` and a [`header_memory`] above `max_memory` give [`ErrorKind::Limit`] before
/// OpenJPEG makes its tables.
pub fn read_header(data: &[u8], limits: &Limits) -> Result<Header, Error> {
    check_limits(limits)?;
    ffi::cpu_check()?;
    let jp2 = kind_of(data)?;
    let boxes = own_boxes(data, jp2)?;
    let cap = usize::from(limits.max_components);
    let check_components = |count: u32| match count > u32::from(limits.max_components) {
        true => Err(Error::new(
            ErrorKind::Limit,
            format!(
                "JPX: {count} components, limit max_components {}",
                limits.max_components
            ),
        )),
        false => Ok(()),
    };
    let siz = codestream::siz(data);
    if let Some(siz) = &siz {
        check_components(siz.components.into())?;
        let need = siz.header_memory();
        if need > limits.max_memory {
            return Err(Error::new(
                ErrorKind::Limit,
                format!(
                    "codec_memory: JPX header with {} tiles takes {need} bytes, limit {}",
                    siz.tiles, limits.max_memory
                ),
            ));
        }
    }
    let (info, comps, report) =
        ffi::read_header(data, jp2, limits.max_memory, cap).map_err(|r| Error::from_report(&r))?;
    check_components(info.numcomps)?;
    let read = siz.as_ref().map(|siz| siz.read());
    Ok(Header {
        codestream_only: !jp2,
        x0: info.x0,
        y0: info.y0,
        width: info.x1.saturating_sub(info.x0),
        height: info.y1.saturating_sub(info.y0),
        components: components(&comps),
        boxes,
        tile: (info.tdx, info.tdy),
        tiled: u64::from(info.tw) * u64::from(info.th) > 1,
        coded: data.len() as u64,
        memory: report.peak(),
        part2: jp2h::rsiz(data).is_none_or(|rsiz| rsiz & jp2h::PART2 != 0),
        tiles: siz.map_or(0, |siz| siz.tiles),
        empty_tiles: read.as_ref().map_or(0, |read| read.empty_tiles),
        tables: read.map_or(0, |read| read.tables(data.len() as u64)),
    })
}

/// Estimate of the output by the header: Σ w·h·4 over the components; with a palette and without
/// `raw_palette`, the palette columns have the size of the component to which it is applied.
/// Bytes of the samples of `Decoded::planes` (i32, after the palette) are the output memory of the
/// facade before
/// the copy into rows; by the header, before decompression.
pub fn planes_memory(header: &Header, options: &Options) -> u64 {
    u64::try_from(estimate(header, options)).unwrap_or(u64::MAX)
}

/// The decode's working memory by the header: what OpenJPEG holds, for its planes are read in place
/// ([`decode_view`]). The planes of the decoded components ([`planes_memory`]), the coded stream
/// (with interleaved tile-parts all of it can be alive), the planes of one tile when the image has
/// several (a single one is moved into the image, several are copied), [`Header::memory`], the
/// tables of every tile, and the larger of two numbers: 256 KiB with an eighth of a byte per sample
/// of the components, or 128 KiB with the tables for the code blocks and precincts of one tile.
/// Counted on 31 streams of 1 to 4 components, 1 to 4,096 tiles and code blocks of 64 × 64: 1 to
/// 19 % above the peak. It is an upper bound: with small code blocks that end a segment on each
/// pass it can be several times the peak, 3.2 on the twelve files of probe `tables`, 4 and more
/// with other blocks and layers.
///
pub fn working_memory(header: &Header, options: &Options) -> u64 {
    working(header, planes_memory(header, options), &header.components)
}

/// [`working_memory`] of [`decode_component`]: the planes and the tile are those of the component
/// alone, the eighth of a byte per sample counts all components of the header, for OpenJPEG's peak
/// grows with the skipped ones too.
pub fn component_memory(header: &Header, component: usize) -> u64 {
    let planes = component_planes(header, component);
    let decoded = header.components.get(component..).unwrap_or_default();
    working(header, planes, decoded.get(..1).unwrap_or_default())
}

/// [`planes_memory`] of [`decode_component`].
pub fn component_planes(header: &Header, component: usize) -> u64 {
    let plane = header.components.get(component).map_or(0, |c| plane(c, 1));
    u64::try_from(plane).unwrap_or(u64::MAX)
}

/// W with `planes` bytes of output, `decoded` being the components of `header` that are decoded.
fn working(header: &Header, planes: u64, decoded: &[Component]) -> u64 {
    let samples = header.components.iter().fold(0u64, |sum, c| {
        sum.saturating_add(u64::from(c.width).saturating_mul(u64::from(c.height)))
    });
    let mut tile = 0u64;
    for c in decoded {
        if header.tiled {
            let side =
                |tile: u32, image: u32, step: u32| u64::from(tile.min(image).div_ceil(step.max(1)));
            let (w, h) = (
                side(header.tile.0, header.width, c.dx),
                side(header.tile.1, header.height, c.dy),
            );
            tile = tile.saturating_add(w.saturating_mul(h).saturating_mul(4));
        }
    }
    let beside = (256 << 10) + samples / 8;
    planes
        .saturating_add(beside.max(header.tables.saturating_add(128 << 10)))
        .saturating_add(header.coded)
        .saturating_add(tile)
        .saturating_add(header.memory)
}

/// The bytes of `count` planes of the size of `c`.
fn plane(c: &Component, count: u128) -> u128 {
    u128::from(c.width) * u128::from(c.height) * 4 * count
}

fn estimate(header: &Header, options: &Options) -> u128 {
    let all = header.components.iter().map(|c| plane(c, 1));
    match (&header.boxes.pclr, options.raw_palette) {
        (Some(palette), false) => {
            let biggest = all.clone().max().unwrap_or(0);
            let columns = palette.columns.len().max(palette.cmap.len()) as u128;
            biggest * columns + all.sum::<u128>()
        }
        _ => all.sum(),
    }
}

/// Whether [`decode_component`] gives the codestream component `component` as the whole decode
/// does: no component transform takes it (T.800, Annex G: the first three; T.801 has transforms of
/// any).
pub fn stands_alone(header: &Header, component: usize) -> bool {
    let count = header.components.len();
    !header.part2 && component < count && (component >= 3 || count < 3)
}

/// Decompression. An output above `max_output_bytes` gives [`ErrorKind::Limit`] before
/// decompression;
/// OpenJPEG memory above `max_memory` gives [`ErrorKind::Limit`]. The planes are copied:
/// [`decode_view`] reads them in place.
pub fn decode(data: &[u8], limits: &Limits, options: &Options) -> Result<Decoded, Error> {
    decode_view(data, limits, options, |view| Decoded {
        planes: view.planes.iter().map(|plane| plane.to_vec()).collect(),
        header: view.header,
        warnings: view.warnings,
        warning_count: view.warning_count,
        peak_memory: view.peak_memory,
    })
}

/// [`decode`] whose planes `view` reads in OpenJPEG's memory, which is freed after it.
pub fn decode_view<R>(
    data: &[u8],
    limits: &Limits,
    options: &Options,
    view: impl FnOnce(View<'_>) -> R,
) -> Result<R, Error> {
    let header = read_header(data, limits)?;
    let need = estimate(&header, options);
    run(data, limits, options, header, need, None, view)
}

/// The codestream component `component` alone, the only one of [`View::planes`]: strict mode,
/// without `pclr`, `cmap` and `cdef`. Only for one that [`stands_alone`]; another gives
/// [`ErrorKind::Usage`].
pub fn decode_component<R>(
    data: &[u8],
    limits: &Limits,
    component: usize,
    view: impl FnOnce(View<'_>) -> R,
) -> Result<R, Error> {
    let header = read_header(data, limits)?;
    let index = u32::try_from(component)
        .ok()
        .filter(|_| stands_alone(&header, component))
        .ok_or_else(|| {
            Error::new(
                ErrorKind::Usage,
                format!("JPX component {component} is not decoded alone"),
            )
        })?;
    let need = u128::from(component_planes(&header, component));
    let options = Options {
        raw_palette: true,
        strict: true,
    };
    run(data, limits, &options, header, need, Some(index), view)
}

/// The decompression: `need` is the output by the header.
fn run<R>(
    data: &[u8],
    limits: &Limits,
    options: &Options,
    header: Header,
    need: u128,
    component: Option<u32>,
    view: impl FnOnce(View<'_>) -> R,
) -> Result<R, Error> {
    let max_output = limits.max_output_bytes;
    let check = |bytes: u128| match bytes > u128::from(max_output) {
        true => Err(Error::new(
            ErrorKind::Limit,
            format!("image_bytes: JPX output {bytes} bytes, limit {max_output}"),
        )),
        false => Ok(()),
    };
    check(need)?;
    let request = ffi::Request {
        data,
        is_jp2: !header.codestream_only,
        budget: limits.max_memory,
        raw_palette: options.raw_palette,
        strict: options.strict,
        component,
        cap: usize::from(limits.max_components),
    };
    let own = (header.empty_tiles > 0).then(|| {
        format!(
            "{} of {} tiles have no data",
            header.empty_tiles, header.tiles
        )
    });
    ffi::decode(&request, |info, comps, planes, report| {
        let components = components(comps);
        check(components.iter().map(|c| plane(c, 1)).sum())?;
        Ok(view(View {
            header: Header {
                x0: info.x0,
                y0: info.y0,
                width: info.x1.saturating_sub(info.x0),
                height: info.y1.saturating_sub(info.y0),
                components,
                ..header
            },
            planes,
            warning_count: report.warning_count() + u64::from(own.is_some()),
            warnings: own.into_iter().chain(report.warnings()).collect(),
            peak_memory: report.peak(),
        }))
    })
    .map_err(|failure| match failure {
        Ok(report) => Error::from_report(&report),
        Err(error) => error,
    })
}
