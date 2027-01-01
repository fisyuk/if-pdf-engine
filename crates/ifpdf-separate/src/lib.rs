//! API `separate`: the plates of the pages of a PDF by ink into a folder of TIFF, PNG or JPEG files
//! (8 bits; 16 bits for TIFF and PNG) and an 8-bit CMYK TIFF composite by the `tiffsep` rule. There
//! is no render of its own here: `ifpdf-render` gives the plates, `ifpdf-plates` the files.
//!
//!
//! The course (R11, R12):
//! 1. The geometry of all requested pages and a preliminary check of `samples` with n = 0, before
//!    the interpreter: repeats of a page in `/Kids` do not reach it.
//! 2. A census of all pages without a raster (`Interpreter::inks`, what is not ready is
//!    `ifpdf_render::missing_of`) with the same annotations, limits and device matrix that `render`
//!    builds. The interpreter work per call is the sum over pages with the limit [`Limits::work`]:
//!    the census, then the render estimate (two passes per page and per memory pass) before the
//!    raster, then the render fact page by page (the sum over passes).
//! 3. Without 'draft', anything not ready on at least one page is `render.not_ready` as a list by
//!    page, and no raster is allocated.
//! 4. The exact check of `samples` against the spot inks of the census and the worst-case sizes
//!    (the JPEG side) happen before the first raster. A TIFF over 2³² − 1 bytes is BigTIFF.
//!
//! 5. Page by page: the render, then the plate and composite files of the page as a stream
//!    (`ifpdf_plates::PageWriter`): the TIFF bands of all files are compressed on the `threads`
//!    resource threads, the files are written through the sink `ifpdf_host::OutputSink` and
//!    committed as a batch (`ifpdf_host::commit_all`). The cap is 'limit − sum' by the actual
//!    write.
//!
//! A refusal of the whole call: 'a wrong plate is worse than none'. The same input and options give
//! the same bytes of files and result (R13): no time; the bytes do not depend on the number of
//! threads or the memory limit; the order is by the pages of the ticket.
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_host::{MemorySink, Resources};
//! use ifpdf_model::{Bytes, Document, Limits};
//! use ifpdf_separate::{Options, Separate};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let options = Options {
//!     ppi: 150,
//!     ..Options::default()
//! };
//! let sink = MemorySink::new();
//! let done = Separate::default().run(&doc, &options, &sink, Resources::default())?;
//! for page in &done.data.pages {
//!     for plate in &page.plates {
//!         let file = sink.take(&plate.file).ok_or("plate not written")?;
//!         std::fs::write(&plate.file, file)?;
//!     }
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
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

mod downscale;
mod fold;
mod link;
pub mod names;
mod onebit;
mod options;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;

use ifpdf_content::Interpreter;
use ifpdf_host::{CommitError, HostFile, OutputSink, Resources, SinkKind, check_output_name};
use ifpdf_model::{Document, LayerChoiceError, Page, Warning};
use ifpdf_plates::{
    Equivalent, FileContent, FileFormat, FileSpec, Ink, JPEG_MAX_SIDE, PageWriter, PlateSpec,
    PsdChannels, PsdSpot, TiffCompression, jpeg_cmyk_worst, psd_check, psd_size, worst_size,
};
use ifpdf_render::{Geometry, Missing, Options as RenderOptions, Plane, Plates, Samples};
use schemars::JsonSchema;
use serde::Serialize;

pub use downscale::DOWNSCALE_MAX;
pub use ifpdf_model::{AnnotationChoice, LayerChoice};
pub use ifpdf_plates::OneBitCompression;
pub use ifpdf_render::{KeepBlack, KeepCmyk, KeepGray, KeepRgb, Window};
pub use onebit::{OneBit, Screens};
pub use options::{
    Bits, CompositeFormat, Compression, Format, Media, Options, PREFIX_MAX_BYTES, check_pages,
    check_prefix,
};

/// The file names of a page: by default [`Prefix`] (`names.rs`); the caller may give its own rule
/// (gs mode: `tiffsep` names). The name is checked by [`FileNames::check`] before the sink.
///
pub trait FileNames: Sync {
    /// The plate of page `page` (the number in the document): the kind, the spot ink number `spot`
    /// from 1 (0 for a process ink), the bytes of the ink name, the extension without a dot.
    fn plate(&self, page: u32, kind: PlateKind, spot: usize, ink: &[u8], ext: &str) -> String;
    /// The composite of page `page`; the extension without a dot.
    fn composite(&self, page: u32, ext: &str) -> String;
    /// A file name check before the sink (`output.name`); by default
    /// `ifpdf_host::check_output_name`.
    fn check(&self, name: &str) -> Result<(), Error> {
        Ok(check_output_name(name)?)
    }
}

/// Names by prefix (`names.rs`): `<P><N>c<ink>`, `<P><N>s<k>(…)`, `<P><N>.tif`.
pub struct Prefix<'a>(pub &'a str);

impl FileNames for Prefix<'_> {
    fn plate(&self, page: u32, kind: PlateKind, spot: usize, ink: &[u8], ext: &str) -> String {
        let record = names::ink(ink);
        match kind {
            PlateKind::Process => names::process(self.0, page, &record, ext),
            PlateKind::Spot => names::spot(self.0, page, spot, &record, ext),
        }
    }

    fn composite(&self, page: u32, ext: &str) -> String {
        if ext == "tif" {
            names::composite(self.0, page)
        } else {
            format!("{}{page}.{ext}", self.0)
        }
    }
}

/// An API error: a code and a text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub code: Cow<'static, str>,
    pub text: String,
    /// A failure to write a sink file (`output.write`): the text is '{name:?}: {reason}', the
    /// caller sets the folder address.
    ///
    pub sink_write: bool,
}

impl Error {
    pub fn new(code: impl Into<Cow<'static, str>>, text: impl Into<String>) -> Self {
        Error {
            code: code.into(),
            text: text.into(),
            sink_write: false,
        }
    }

    fn sink_write(name: &str, error: &std::io::Error) -> Self {
        Error {
            code: Cow::Borrowed("output.write"),
            text: format!("{name:?}: {error}"),
            sink_write: true,
        }
    }
}

impl From<ifpdf_host::Error> for Error {
    fn from(error: ifpdf_host::Error) -> Self {
        Error::new(error.code, error.text)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.text)
    }
}

impl std::error::Error for Error {}

/// The call limits (R12); they are not part of the options.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// The sum of output bytes in a memory sink ([`SinkKind::Memory`]): 2 GiB.
    pub output_bytes: u64,
    /// The sum of output bytes on disk ([`SinkKind::Disk`]): min(this limit, free space on the
    /// folder's volume − 10 %); 1 TiB.
    pub disk_bytes: u64,
    /// Σ W·H·(4 + n + 4 if the composite is written)·(1 for 8 bits, 2 for 16) over the requested
    /// pages; n is the named spot inks of the page by the census: 2⁴⁰, as
    /// `ifpdf_render::Limits::plate_samples` allows one page. It bounds the raster work a small
    /// hostile file can ask for, not memory or disk; checked before the census (n = 0) and after.
    pub samples: u64,
    /// The interpreter work per call, the sum over pages: 4 page limits `ifpdf_content::Limits` for
    /// each quantity.
    pub work: Work,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            output_bytes: 2 << 30,
            disk_bytes: 1 << 40,
            samples: 1 << 40,
            work: Work::default(),
        }
    }
}

/// The interpreter work per call: the sum of [`ifpdf_content::Spent`] over the passes of all
/// pages: the census of the operation and two `render` passes per page (a census and a run; each
/// is at most the larger of the two that `render` returns in `Rendered::content`). It does not
/// depend on the number of pages: repeats of a page in `/Kids` with a shared heavy stream run into
/// it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Work {
    /// Operators executed, counting form repeats: 2³⁰.
    pub operators: u64,
    /// Bytes through the lexer, with repeats: 2³⁶.
    pub bytes: u64,
    /// The interpreter's work ([`ifpdf_content::Limits::work`]), with repeats: 2³³.
    pub work: u64,
    /// Bytes of decompressed streams (each stream once per page pass): 1 GiB.
    pub decoded: u64,
}

/// How many page limits the default call limit is.
const WORK_PAGES: u64 = 4;

impl Default for Work {
    fn default() -> Self {
        let page = ifpdf_content::Limits::default();
        Work {
            operators: page.operators.saturating_mul(WORK_PAGES),
            bytes: page.bytes.saturating_mul(WORK_PAGES),
            work: page.work.saturating_mul(WORK_PAGES),
            decoded: (page.decoded as u64).saturating_mul(WORK_PAGES),
        }
    }
}

impl Work {
    const ZERO: Work = Work {
        operators: 0,
        bytes: 0,
        work: 0,
        decoded: 0,
    };

    fn of(spent: &ifpdf_content::Spent) -> Work {
        Work {
            operators: spent.operators,
            bytes: spent.bytes,
            work: spent.work,
            decoded: spent.decoded as u64,
        }
    }

    fn plus(self, other: Work) -> Work {
        Work {
            operators: self.operators.saturating_add(other.operators),
            bytes: self.bytes.saturating_add(other.bytes),
            work: self.work.saturating_add(other.work),
            decoded: self.decoded.saturating_add(other.decoded),
        }
    }

    fn times(self, k: u64) -> Work {
        Work {
            operators: self.operators.saturating_mul(k),
            bytes: self.bytes.saturating_mul(k),
            work: self.work.saturating_mul(k),
            decoded: self.decoded.saturating_mul(k),
        }
    }

    /// The first quantity over the limit: name, sum, limit.
    fn over(&self, limit: &Work) -> Option<(&'static str, u64, u64)> {
        [
            ("operators", self.operators, limit.operators),
            ("lexer bytes", self.bytes, limit.bytes),
            ("work", self.work, limit.work),
            ("decompression bytes", self.decoded, limit.decoded),
        ]
        .into_iter()
        .find(|(_, need, limit)| need > limit)
    }
}

/// Separation: the limits and the render passes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Separate {
    pub limits: Limits,
    /// Rows per render pass: 0 means by the resource memory plan; otherwise passes of that many
    /// rows. For tests and measurements: the file bytes do not depend on it.
    pub pass_rows: u32,
    /// The pass budget of the render, bytes: a larger page is rendered in passes of about that
    /// size, served from the record of the first one. 0 means no budget: only the passes the
    /// resource memory asks for. The file bytes do not depend on it.
    pub pass_bytes: u64,
    /// The limits of the render of every page that are not to be those of the resolution
    /// ([`ifpdf_render::Limits::for_ppi`]). They do not act on [`Limits::work`], the sum of a call.
    pub set_limits: ifpdf_render::SetLimits,
    /// A test hook: applied last to the render options of every page; `None` by default. Tests
    /// lower the phase A ceilings through it to see the memory of the passes.
    #[doc(hidden)]
    pub render_tune: Option<fn(&mut ifpdf_render::Options)>,
}

/// The report data (R15).
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Data {
    pub pages: Vec<PageData>,
}

/// A report page.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageData {
    /// The page number in the document from 1.
    pub page: u32,
    pub width: u32,
    pub height: u32,
    /// The plates in file order: C, M, Y, K, then the spot inks.
    pub plates: Vec<PlateData>,
    /// The composite file; `null` means there is no composite.
    pub composite: Option<String>,
    /// What 'draft' skipped, by task.
    pub skipped: Vec<Skipped>,
    /// The records of what the page's render left out ([`ifpdf_render::Rendered::omitted`]): for
    /// callers of the library; the JSON report does not carry them.
    #[serde(skip)]
    #[schemars(skip)]
    pub omitted: ifpdf_render::Omissions,
    /// The records of what the same render drew with a repair
    /// ([`ifpdf_render::Rendered::repaired`]), under the same rule.
    #[serde(skip)]
    #[schemars(skip)]
    pub repaired: ifpdf_render::RepairedSet,
    /// The records of what a warning of the same render concerns that skipped and replaced nothing
    /// ([`ifpdf_render::Rendered::noted`]), under the same rule.
    #[serde(skip)]
    #[schemars(skip)]
    pub noted: ifpdf_render::RepairedSet,
}

/// A report plate.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlateData {
    /// The full spelling of the ink name by R5, without truncation.
    pub ink: String,
    pub kind: PlateKind,
    /// The file name in the folder.
    pub file: String,
}

/// The plate kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PlateKind {
    Process,
    Spot,
}

/// What the page skipped, one entry per phrase.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Skipped {
    /// What was skipped, as a user phrase: "not supported yet", "not supported yet: <what>" (the
    /// subject named, for example "not supported yet: tiling pattern"), "not repaired" or "font
    /// not drawn"; groups with the same phrase are one entry.
    pub task: String,
    /// The census features.
    pub features: Vec<String>,
}

/// The process inks in plate order (R4).
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// No more warnings than this are kept in the result, then one `separate.messages` (R15).
pub const MESSAGES_MAX: usize = 100;

/// No more pages than this are listed as not ready, then 'and N more' (R11).
pub const NOT_READY_PAGES_MAX: usize = 100;

/// The outcome of the call: the data and the warnings in order.
#[derive(Clone, Debug)]
pub struct Separated {
    pub data: Data,
    /// (code, text), no more than [`MESSAGES_MAX`], then one `separate.messages`.
    pub warnings: Vec<(&'static str, String)>,
}

impl Separate {
    /// The plates of the pages of `doc` by `options` into the sink `sink`: the files in page order
    /// (plates, then the composite), each page committed as a batch on `resources.threads` threads.
    /// The limit on output bytes is by the sink kind.
    ///
    /// Cancel: another thread sets `resources.cancel`, and the run returns `render.cancelled`
    /// within a fraction of a second; it returns that code whenever the flag is set when it
    /// returns. Once a poll has seen the flag, nothing more is committed: the files of the page in
    /// progress are dropped without `commit`, and the pages committed before stay in the sink, as
    /// on any error.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use ifpdf_host::{MemorySink, Resources};
    /// use ifpdf_model::{Bytes, Document, Limits};
    /// use ifpdf_separate::{Options, Separate};
    ///
    /// let bytes = std::fs::read("input.pdf")?;
    /// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
    /// let sink = MemorySink::new();
    /// let done = Separate::default().run(&doc, &Options::default(), &sink, Resources::default())?;
    /// for (code, text) in &done.warnings {
    ///     eprintln!("Warning: {code}: {text}");
    /// }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn run(
        &self,
        doc: &Document,
        options: &Options,
        sink: &dyn OutputSink,
        resources: Resources,
    ) -> Result<Separated, Error> {
        self.run_named(doc, options, &Prefix(&options.prefix), sink, resources)
    }

    /// As [`Separate::run`], with the file names by the rule `names`.
    pub fn run_named(
        &self,
        doc: &Document,
        options: &Options,
        names: &dyn FileNames,
        sink: &dyn OutputSink,
        resources: Resources,
    ) -> Result<Separated, Error> {
        options.check()?;
        let mut notes = Notes::default();
        for warning in doc.warnings() {
            notes.add(None, warning);
        }
        // The output byte limit: on disk — min(limit, free − 10 %), in memory — its own.
        let output_limit = match sink.kind() {
            SinkKind::Disk => match sink.free_space() {
                Some(free) => self.limits.disk_bytes.min(free - free / 10),
                None => self.limits.disk_bytes,
            },
            SinkKind::Memory => self.limits.output_bytes,
        };
        let cancel = resources.cancel.clone();
        let data = Job {
            limits: self.limits,
            output_limit,
            threads: resources.threads,
            memory: resources.memory,
            cancel: resources.cancel,
            pass_rows: self.pass_rows,
            pass_bytes: self.pass_bytes,
            set_limits: self.set_limits,
            render_tune: self.render_tune,
            settings: options,
            names,
            doc,
            sink,
        }
        .run(&mut notes);
        // The rule "cancel wins".
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let data = data?;
        Ok(Separated {
            data,
            warnings: notes.flush(),
        })
    }
}

/// The census of a page.
struct Census {
    missing: Vec<Missing>,
    /// Named spot inks by the census.
    spots: u64,
    /// Spot ink names by the census, except `unavailable`: the plates of the page (PSD, 16-bit
    /// composite).
    plates: Vec<Vec<u8>>,
    /// The work of the census interpreter of the page.
    work: Work,
    /// Render passes by the memory plan: phase A — on each.
    passes: u32,
    /// The page reserve of the writer, taken from the render memory ([`Job::page_reserve`]).
    reserve: u64,
}

struct Job<'a> {
    limits: Limits,
    /// The effective output byte limit (in memory or on disk).
    output_limit: u64,
    /// Host resources: write threads and the render memory limit.
    threads: usize,
    memory: u64,
    /// The cancel flag of the run (`Resources::cancel`).
    cancel: ifpdf_host::Cancel,
    /// Rows per render pass; 0 — by the plan ([`Separate::pass_rows`]).
    pass_rows: u32,
    /// The pass budget; 0 — none ([`Separate::pass_bytes`]).
    pass_bytes: u64,
    /// [`Separate::set_limits`].
    set_limits: ifpdf_render::SetLimits,
    /// The test hook of the render options ([`Separate::render_tune`]).
    render_tune: Option<fn(&mut RenderOptions)>,
    settings: &'a Options,
    names: &'a dyn FileNames,
    doc: &'a Document,
    sink: &'a dyn OutputSink,
}

impl Job<'_> {
    fn options(&self) -> RenderOptions {
        let s = self.settings;
        // Limits — from ⌈max(rx, ry)⌉; at `ppi` — the same as before.
        let [rx, ry] = s.axes();
        let mut options = RenderOptions::new(rx.max(ry).ceil() as u32);
        options.resolution = s.resolution;
        options.media = s.media;
        options.threads = self.threads;
        options.limits.memory = self.memory;
        options.cancel = self.cancel.clone();
        options.pass_rows = self.pass_rows;
        options.page_box = s.page_box;
        options.bits = match s.bits {
            Bits::Eight => ifpdf_render::Bits::Eight,
            Bits::Sixteen => ifpdf_render::Bits::Sixteen,
        };
        // The `tiffsep1` plates render as the 16-bit screen input of the default screen; under
        // a device link too, which maps that input at 16 bits.
        if matches!(s.onebit, Some(OneBit::Plates { .. })) {
            options.bits = ifpdf_render::Bits::Sixteen;
            options.screen = true;
        }
        options.annotations = s.annotations;
        options.layers = s.layers.clone();
        options.draft = s.draft;
        options.viewer_appearances = s.viewer_appearances;
        options.bpc = s.bpc;
        options.keep_black = s.keep_black;
        options.unavailable = s.unavailable.clone();
        options.profiles = s.profiles.clone();
        options.keys = s.keys.clone();
        options.window = s.window;
        options.translate = s.translate;
        options.image_filter = s.image_filter;
        // Without plate files the output is a CMYK composite device, and gs keeps the glyph
        // bitmap under the compositor there; with them it fills the glyph path (rule T1).
        options.glyph_bitmap_in_compositor = !s.plates;
        // The same class takes the composite contone samples (rules A, B) at 8 bits; the
        // plates and `tiff64nc` do not. Its 8-bit samples are the nearest level of the 16-bit
        // colour, as gs `tiff32nc`; the plates keep cv >> 8.
        options.contone_samples = !s.plates && s.bits == Bits::Eight;
        // A page that needs memory passes is interpreted once and its later passes are served
        // from the record; a record over its bound costs no work limit. No budget is the largest
        // one here: 0 would tell the render not to serve a pass from the record.
        options.pass_bytes = match self.pass_bytes {
            0 => u64::MAX,
            bytes => bytes,
        };
        options.free_restart = true;
        self.set_limits.apply(&mut options.limits);
        if let Some(tune) = self.render_tune {
            tune(&mut options);
        }
        options
    }

    /// The render options of a page: the memory limit less the page reserve.
    fn page_options(&self, options: &RenderOptions, reserve: u64) -> RenderOptions {
        let mut options = options.clone();
        options.limits.memory = options.limits.memory.saturating_sub(reserve);
        options
    }

    /// The page reserve: what the page writer, the downscale reducer and the 1-bit composite
    /// hold beside the render of a page of geometry `g` with `spots` spot inks by the census,
    /// bytes, from the output size; it does not depend on the passes. The plates are the four
    /// process plates and the spot inks (an upper bound: some may be left out).
    fn page_reserve(&self, g: &Geometry, spots: u64) -> u64 {
        let s = self.settings;
        let (width, height) = self.out_size(g);
        let plates = spots.saturating_add(4);
        if let Some(OneBit::Composite { compression, .. }) = &s.onebit {
            return onebit::reserve(*compression, (width, height), g.width);
        }
        let sample = self.bytes_per_sample() as u64;
        let gray = u64::from(width).saturating_mul(sample);
        let compression = match s.compression {
            options::Compression::Lzw => TiffCompression::Lzw,
            options::Compression::None => TiffCompression::None,
        };
        let format = match s.format {
            Format::Tiff => FileFormat::Tiff(compression),
            Format::Png => FileFormat::Png,
            Format::Jpeg => FileFormat::Jpeg { quality: s.quality },
            Format::Psd => FileFormat::Psd,
        };
        let mut files = Vec::new();
        if s.format == Format::Psd {
            files.push((format, gray.saturating_mul(plates)));
        } else if let Some(OneBit::Plates { compression, .. }) = &s.onebit {
            let file = (
                FileFormat::Bilevel(*compression),
                onebit::row_bytes(width) as u64,
            );
            files.extend((0..plates).map(|_| file));
        } else if s.plates {
            files.extend((0..plates).map(|_| (format, gray)));
        }
        if s.composite {
            let format = match s.composite_format {
                CompositeFormat::Tiff => FileFormat::Tiff(compression),
                CompositeFormat::Pam => FileFormat::Pam,
                CompositeFormat::Jpeg => FileFormat::Jpeg { quality: s.quality },
            };
            files.push((format, gray.saturating_mul(4)));
        }
        let writer = PageWriter::<Named>::reserve(&files, height, self.threads);
        let reducer = if s.downscale > 1 {
            downscale::reserve(plates, (width, height), sample)
        } else {
            0
        };
        writer.saturating_add(reducer)
    }

    fn bytes_per_sample(&self) -> u128 {
        match self.settings.bits {
            Bits::Eight => 1,
            Bits::Sixteen => 2,
        }
    }

    /// Output size of a render raster: ⌊W/N⌋ × ⌊H/N⌋ at the downscale factor N; W × H at N = 1.
    /// Output checks and files use it, render checks use W × H.
    fn out_size(&self, g: &Geometry) -> (u32, u32) {
        let n = self.settings.downscale;
        (downscale::side(g.width, n), downscale::side(g.height, n))
    }

    /// Samples of a page: W·H·(4 + n + 4, if the composite is written)·(1 or 2) (R12).
    fn samples(&self, geometry: &Geometry, spots: u64) -> u128 {
        let composite = if self.settings.composite { 4 } else { 0 };
        u128::from(geometry.width)
            * u128::from(geometry.height)
            * (4 + u128::from(spots) + composite)
            * self.bytes_per_sample()
    }

    fn samples_limit(&self, need: u128, when: &str) -> Error {
        Error::new(
            "separate.limit",
            format!(
                "{when}: plate samples {need} exceed the limit {}; lower the resolution or separate fewer pages at a time",
                self.limits.samples
            ),
        )
    }

    /// The sum of the interpreter work beyond [`Limits::work`] — `separate.limit`.
    fn check_work(&self, work: &Work, at: &str) -> Result<(), Error> {
        match work.over(&self.limits.work) {
            None => Ok(()),
            Some((what, need, limit)) => Err(Error::new(
                "separate.limit",
                format!(
                    "{at}: interpreter work per call: {what} {need} exceeds the operation limit {limit}; split the work into parts with the pages field"
                ),
            )),
        }
    }

    fn page<'d>(&'d self, number: u32) -> Result<Page<'d>, Error> {
        let index = usize::try_from(number).unwrap_or(usize::MAX);
        match self.doc.page(index) {
            Some(Ok(page)) => Ok(page),
            Some(Err(error)) => Err(pdf_error(Some(number), &error)),
            None => Err(Error::new("separate.page", format!("no page {number}"))),
        }
    }

    fn run(&self, notes: &mut Notes) -> Result<Data, Error> {
        let s = self.settings;
        let count = self.doc.page_count();
        let pages: Vec<u32> = match &s.pages {
            Some(pages) => {
                check_pages(pages, Some(count))?;
                pages.clone()
            }
            None => {
                if count == 0 {
                    return Err(Error::new("separate.page", "the document has no pages"));
                }
                (1..=count)
                    .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
                    .collect()
            }
        };
        let options = self.options();

        // 1. Geometry and the preliminary check of `samples` (n = 0) — before the interpreter.
        let mut geometries = Vec::with_capacity(pages.len());
        let mut need: u128 = 0;
        for &number in &pages {
            let page = self.page(number)?;
            // A window: the files and their checks take its size; the device matrix stays
            // the page's.
            let geometry = ifpdf_render::geometry(&page, &options).map(|read| match s.window {
                Some(window) => Geometry {
                    width: window.width,
                    height: window.height,
                    ..read.value
                },
                None => read.value,
            });
            if let Ok(geometry) = &geometry {
                need += self.samples(geometry, 0);
            }
            geometries.push(geometry);
        }
        if need > u128::from(self.limits.samples) {
            return Err(self.samples_limit(need, "before the census"));
        }

        // 2. The census of all pages without a raster; the interpreter work — as a sum.
        let mut work = Work::ZERO;
        let mut census = Vec::with_capacity(pages.len());
        for (&number, geometry) in pages.iter().zip(&geometries) {
            let page = self.page(number)?;
            let device = match geometry {
                Ok(geometry) => geometry.device,
                Err(_) => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            };
            let (layers, _) = self.doc.chosen_layers(&options.layers).map_err(|error| {
                let error = match error {
                    LayerChoiceError::Pdf(error) => ifpdf_render::Error::Pdf(error),
                    unknown => ifpdf_render::Error::Options(unknown.to_string()),
                };
                render_error(number, &error)
            })?;
            let mut interpreter = Interpreter::with_layers(
                self.doc,
                layers,
                ifpdf_content::Options {
                    limits: options.content,
                    annotations: options.annotations,
                    device,
                },
            );
            // The target media of the render: without it a placed `Watermark` with
            // `/FixedPrint` would refuse the page before the raster.
            interpreter.set_target_media(geometry.as_ref().ok().and_then(|g| g.media));
            // The census of the render: `opaque` and `overprint_off` act, nothing is dropped.
            //
            interpreter.set_force(options.keys.force);
            // The census of a drawn page: the gs reading of what gs draws.
            interpreter.set_gs_reading(true);
            // The same page as the render draws.
            interpreter.set_viewer_appearances(options.viewer_appearances);
            interpreter.set_cancel(self.cancel.clone());
            // The tint check of the render's target: the census ends the page content where the
            // render does.
            if let Some(check) = ifpdf_render::tint_check(&options) {
                interpreter.set_tint_check(check);
            }
            let outcome = interpreter
                .inks(&page)
                .map_err(|error| pdf_error(Some(number), &error))?;
            work = work.plus(Work::of(&outcome.spent));
            self.check_work(&work, &format!("page {number}, census"))?;
            // The page reserve of the writer leaves the render the rest of the memory; a
            // reserve over the limit is refused before the render of the page.
            let reserve = geometry
                .as_ref()
                .map_or(0, |g| self.page_reserve(g, outcome.inks.spots.len() as u64));
            // A plan refusal is the render's, in its order; for the estimate — one pass.
            let passes = ifpdf_render::passes(
                self.doc,
                &page,
                &self.page_options(&options, reserve),
                &outcome,
            )
            .unwrap_or(1);
            census.push(Census {
                missing: ifpdf_render::missing_of(&outcome),
                spots: outcome.inks.spots.len() as u64,
                plates: outcome
                    .inks
                    .spots
                    .iter()
                    .map(|n| n.as_bytes().to_vec())
                    .filter(|n| !s.unavailable.contains(n))
                    .collect(),
                work: Work::of(&outcome.spent),
                passes,
                reserve,
            });
        }

        // 3. What is not ready without 'draft' — a refusal before the raster.
        if !s.draft {
            let mut not_ready: Vec<(u32, &[Missing])> = pages
                .iter()
                .zip(&census)
                .filter(|(_, c)| !c.missing.is_empty())
                .map(|(&number, c)| (number, c.missing.as_slice()))
                .collect();
            if !not_ready.is_empty() {
                not_ready.sort_by_key(|(number, _)| *number);
                return Err(Error::new("render.not_ready", not_ready_list(&not_ready)));
            }
        }

        // 4. Geometry with a refusal (after the census, as in `render`), the exact check of
        //    `samples`, the worst sizes — before the first raster.
        let mut sizes = Vec::with_capacity(pages.len());
        let mut need: u128 = 0;
        for ((&number, geometry), c) in pages.iter().zip(&geometries).zip(&census) {
            let geometry = match geometry {
                Ok(geometry) => *geometry,
                Err(error) => return Err(render_error(number, error)),
            };
            need += self.samples(&geometry, c.spots);
            self.check_sizes(number, &geometry, &c.plates)?;
            sizes.push(geometry);
        }
        if need > u128::from(self.limits.samples) {
            return Err(self.samples_limit(need, "after the census"));
        }
        // The page render is two interpreter passes, each — like the census, per pass by the memory
        // plan.
        let predicted = census.iter().fold(work, |sum, c| {
            sum.plus(c.work.times(2u64.saturating_mul(u64::from(c.passes))))
        });
        let how = if census.iter().all(|c| c.passes <= 1) {
            "after the census, by the render estimate (two passes per page)"
        } else {
            "after the census, by the render estimate (two passes per page and a memory pass)"
        };
        self.check_work(&predicted, how)?;
        for (&number, c) in pages.iter().zip(&census) {
            check_passes(number, c, &options.content)?;
        }

        // 5. Page by page.
        let device_link = s.device_link.as_deref().map(link::open).transpose()?;
        if let Some(warning) = device_link.as_ref().and_then(link::damaged) {
            notes.add(None, &warning);
        }
        // The 16-bit rows of `tiffsep1` are the screen input, with the codes of 8-bit plate
        // bytes.
        let screen_input = matches!(s.onebit, Some(OneBit::Plates { .. }));
        let mut used: u64 = 0;
        let mut data = Data { pages: Vec::new() };
        for ((&number, geometry), c) in pages.iter().zip(&sizes).zip(&census) {
            self.poll()?;
            self.check_exact(number, geometry, c, used)?;
            let out = self.out_size(geometry);
            if s.format == Format::Jpeg {
                let one = worst_size(
                    ifpdf_plates::Format::Jpeg,
                    out.0,
                    out.1,
                    ifpdf_plates::Bits::Eight,
                    1,
                );
                let need = u128::from(one) * u128::from(4 + c.spots);
                if u128::from(used) + need > u128::from(self.output_limit) {
                    return Err(self.output_limit(
                        number,
                        u64::try_from(need).unwrap_or(u64::MAX),
                        used,
                        "by the worst JPEG estimate before rendering",
                    ));
                }
            }
            if c.reserve >= options.limits.memory {
                return Err(Error::new(
                    "separate.limit",
                    format!(
                        "page {number}: the page writer needs {} bytes of the memory limit {}",
                        c.reserve, options.limits.memory
                    ),
                ));
            }
            let page_options = self.page_options(&options, c.reserve);
            let page = self.page(number)?;
            for warning in page.warnings() {
                notes.add(Some(number), warning);
            }
            // Pass rows: a page within the memory limit — one pass, written after the render, as
            // before; otherwise rows are written as they go, the first pass too (its rows are
            // fewer than the page's).
            let mut held: Option<Plates> = None;
            let mut open: Option<OpenPage> = None;
            let mut drafts: Vec<Warning> = Vec::new();
            let mut failed: Option<Error> = None;
            let size = (geometry.width, geometry.height);
            // Downscale: render rows pass through the reducer; everything after the sink sees
            // only output rows. The 1-bit composite: the diffusion sums its blocks itself, so the
            // mean never runs before it. The 1-bit plates are files of the page writer.
            //
            let one_composite = matches!(s.onebit, Some(OneBit::Composite { .. }));
            let mut reducer = (s.downscale > 1 && s.onebit.is_none())
                .then(|| downscale::Reducer::new(s.downscale, size));
            let mut one: Option<onebit::OnePage> = None;
            // Where the link or the mean stands before a file of the composite alone, the spot
            // inks are added first.
            let fold = s.composite
                && !s.plates
                && s.format != Format::Psd
                && (device_link.is_some() || reducer.is_some());
            let mut folded: Option<Vec<Warning>> = None;
            let rendered = {
                let mut state = (&mut held, &mut open, &mut drafts);
                let mut sink = |y0: u32, mut rows: Plates| {
                    // A poll per row band.
                    if self.cancel.is_cancelled() {
                        return Err(ifpdf_render::Error::Cancelled);
                    }
                    let whole = match fold {
                        false => Ok(()),
                        true => {
                            if folded.is_none() {
                                let lost = rows.planes.iter().filter(|p| p.equivalent.is_none());
                                let lost = lost.filter(|_| s.draft).map(left_out).collect();
                                folded = Some(lost);
                            }
                            fold::apply(&mut rows, self.threads, &self.cancel)
                                .and_then(|()| self.poll())
                        }
                    };
                    // Device link: on render rows, before the reducer.
                    let linked = whole.and_then(|()| match &device_link {
                        None => Ok(()),
                        Some(link) => link::apply(link, &mut rows, screen_input),
                    });
                    let next = linked.and_then(|()| match reducer.as_mut() {
                        None => Ok(Some((y0, rows))),
                        Some(reducer) => reducer.push(y0, &rows),
                    });
                    next.and_then(|next| match next {
                        Some((y0, rows)) if one_composite => {
                            let page = match one.as_mut() {
                                Some(page) => page,
                                None => one.insert(self.one_open(number, out, size, used, &rows)?),
                            };
                            self.one_rows(page, number, used, y0, &rows)
                        }
                        Some((y0, rows)) => {
                            self.stream_rows(number, (out, size), used, &mut state, y0, rows)
                        }
                        None => Ok(()),
                    })
                    .map_err(|error| {
                        failed = Some(error);
                        ifpdf_render::Error::Pdf(ifpdf_model::Error::new(
                            ifpdf_model::ErrorKind::Unsupported,
                            "writing the page rows".to_string(),
                        ))
                    })
                };
                ifpdf_render::render_rows_measured(self.doc, &page, &page_options, &mut sink)
            };
            // The interpreter work is the sum over passes.
            let (rendered, content) = (rendered.0, rendered.2);
            if let Some(error) = failed {
                return Err(error);
            }
            let rendered = rendered.map_err(|error| render_error(number, &error))?;
            drop(page);
            work = work.plus(Work::of(&content).times(2));
            self.check_work(&work, &format!("page {number}, render"))?;
            for warning in rendered.warnings.iter().chain(&rendered.repairs) {
                // Here the line still has its place; `notes` merges equal lines of a page.
                let place = warning.object.zip(warning.offset);
                if place.is_some_and(|place| s.leftover.contains(&place))
                    && warning.code == "pdf.content"
                    && warning.text.starts_with("extra operands for ")
                {
                    continue;
                }
                notes.add(Some(number), warning);
            }
            for warning in folded.iter().flatten() {
                notes.add(Some(number), warning);
            }
            let (omitted, repaired, noted) = (rendered.omitted, rendered.repaired, rendered.noted);
            let skipped = ifpdf_render::entries(&rendered.skipped)
                .iter()
                .map(|e| Skipped {
                    task: e.words.to_string(),
                    features: e.features.iter().map(|f| f.name().to_string()).collect(),
                })
                .collect();
            let mut page_data = match (one, open) {
                (Some(page), _) => self.one_close(page, number, &mut used, notes)?,
                (None, None) if one_composite => {
                    return Err(Error::new(
                        "internal.encode",
                        format!("page {number}: no rows"),
                    ));
                }
                (None, None) => {
                    let plates = held.ok_or_else(|| {
                        Error::new("internal.encode", format!("page {number}: no rows"))
                    })?;
                    self.write_page(notes, number, plates, size, &mut used)?
                }
                (None, Some(page)) => {
                    for warning in &drafts {
                        notes.add(Some(number), warning);
                    }
                    self.close_page(page, number, &mut used)?
                }
            };
            page_data.skipped = skipped;
            page_data.omitted = omitted;
            page_data.repaired = repaired;
            page_data.noted = noted;
            notes.next_page();
            data.pages.push(page_data);
        }
        Ok(data)
    }

    /// Sizes of PSD and the JPEG composite before the page render: the exact size of the PSD and
    /// the worst of the CMYK JPEG composite with a profile — against the operation's output limit.
    ///
    fn check_exact(&self, number: u32, g: &Geometry, c: &Census, used: u64) -> Result<(), Error> {
        let s = self.settings;
        let icc = s.icc.then(|| s.profiles.bytes().output.len());
        let (need, how) = if s.format == Format::Psd {
            let names: Vec<&[u8]> = c.plates.iter().map(Vec::as_slice).collect();
            let bits = match s.bits {
                Bits::Eight => ifpdf_plates::Bits::Eight,
                Bits::Sixteen => ifpdf_plates::Bits::Sixteen,
            };
            let (w, h) = self.out_size(g);
            let size = psd_size(w, h, bits, &names, icc);
            (size, "exact PSD size before rendering")
        } else if s.composite && s.composite_format == CompositeFormat::Jpeg {
            let (w, h) = self.out_size(g);
            let size = jpeg_cmyk_worst(w, h, icc);
            (
                size,
                "by the worst estimate of the JPEG composite before rendering",
            )
        } else {
            return Ok(());
        };
        if u128::from(used) + u128::from(need) > u128::from(self.output_limit) {
            return Err(self.output_limit(number, need, used, how));
        }
        Ok(())
    }

    /// The worst sizes before the render: a JPEG side larger than 65,500, an empty raster (R7, R9).
    /// A TIFF larger than 2³² − 1 bytes is BigTIFF, not a refusal. PSD — the limits of the format
    /// description.
    fn check_sizes(&self, number: u32, g: &Geometry, plates: &[Vec<u8>]) -> Result<(), Error> {
        let s = self.settings;
        let size = |text: String| Error::new("separate.size", format!("page {number}: {text}"));
        if g.width == 0 || g.height == 0 {
            return Err(size(format!(
                "raster {} × {} is empty; exclude the page with the pages field",
                g.width, g.height
            )));
        }
        // Output checks on the output size.
        let (w, h) = self.out_size(g);
        if w == 0 || h == 0 {
            return Err(size(format!(
                "render raster {} × {} at downscale {}: the output {w} × {h} is empty; exclude \
                 the page with pages or lower the factor",
                g.width, g.height, s.downscale
            )));
        }
        if s.format == Format::Psd {
            let names: Vec<&[u8]> = plates.iter().map(Vec::as_slice).collect();
            if let Err(error) = psd_check(w, h, &names) {
                return Err(match error {
                    ifpdf_plates::Error::Size { what, need, limit } => {
                        size(format!("{what} {need} exceeds {limit}"))
                    }
                    other => size(other.to_string()),
                });
            }
        }
        let jpeg_composite = s.composite && s.composite_format == CompositeFormat::Jpeg;
        if s.format == Format::Jpeg || jpeg_composite {
            let side = w.max(h);
            if side > JPEG_MAX_SIDE {
                return Err(size(format!("JPEG side {side} px exceeds {JPEG_MAX_SIDE}")));
            }
        }
        Ok(())
    }

    fn output_limit(&self, number: u32, need: u64, used: u64, how: &str) -> Error {
        Error::new(
            "separate.limit",
            format!(
                "page {number}: outputs exceed the operation limit of {} bytes ({how}: {used} already, {need} more needed); split the work into parts with the pages field",
                self.output_limit
            ),
        )
    }

    fn plates_error(&self, number: u32, used: u64, error: ifpdf_plates::Error) -> Error {
        match error {
            ifpdf_plates::Error::Size { what, need, limit } => Error::new(
                "separate.size",
                format!("page {number}: {what}: need {need} bytes, limit {limit}"),
            ),
            ifpdf_plates::Error::Cap { cap } => Error::new(
                "separate.limit",
                format!(
                    "page {number}: outputs exceed the operation limit of {} bytes ({used} already, the page files exceed the remainder {cap}); split the work into parts with the pages field",
                    self.output_limit
                ),
            ),
            // The files are [`Named`]: the text has the name of the file.
            ifpdf_plates::Error::Io(text) => Error {
                code: Cow::Borrowed("output.write"),
                text,
                sink_write: true,
            },
            other => Error::new("internal.encode", format!("page {number}: {other}")),
        }
    }

    /// The plates and composite of a page: the files are opened in the port in order — plates,
    /// then the composite — and are written by one row sink (`PageWriter`): the TIFF strips of
    /// all files — on `threads` threads, the same bytes. An empty plate is `Ink::Empty` (white,
    /// R6). The composite — from plates with an equivalent.
    fn write_page(
        &self,
        notes: &mut Notes,
        number: u32,
        plates: Plates,
        render: (u32, u32),
        used: &mut u64,
    ) -> Result<PageData, Error> {
        let mut page = self.open_page(
            number,
            ((plates.width, plates.height), render),
            &plates.planes,
            *used,
            &mut |warning| notes.add(Some(number), &warning),
        )?;
        self.page_rows(&mut page, number, *used, 0, &plates)?;
        drop(plates);
        self.close_page(page, number, used)
    }

    /// The page files and the row sink: by the names, bit depth and equivalents of the plates
    /// `planes`; the 'draft' warnings — in `draft`. Sizes: the output (files) and the render raster
    /// (they differ at a downscale).
    fn open_page(
        &self,
        number: u32,
        ((width, height), render): ((u32, u32), (u32, u32)),
        planes: &[Plane],
        used: u64,
        draft: &mut dyn FnMut(Warning),
    ) -> Result<OpenPage, Error> {
        let s = self.settings;
        // The kind and number of each plate: process by name, spot inks — s1, s2, … in order.
        let mut kinds = Vec::with_capacity(planes.len());
        let mut k = 0usize;
        for plane in planes {
            let name = plane.name.as_bytes();
            match PROCESS.iter().position(|p| p.as_bytes() == name) {
                Some(index) => kinds.push((PlateKind::Process, index)),
                None => {
                    k += 1;
                    kinds.push((PlateKind::Spot, k));
                }
            }
        }

        // Plates and their place in the composite. The equivalent of each plate is the render's
        // (R10): process — 32760 on its own channel, a spot ink — by the first registration.
        let mut specs = Vec::with_capacity(planes.len());
        for plane in planes {
            let bits = match &plane.samples {
                Samples::U8(_) => ifpdf_plates::Bits::Eight,
                Samples::U16(_) => ifpdf_plates::Bits::Sixteen,
            };
            let equivalent = if s.composite {
                // Without an equivalent the render gives a plate in 'draft' (a function refusal;
                // without 'draft' the render refuses that page earlier, R10, R11) and, with or
                // without 'draft', for a tint function that leaves fewer results than outputs
                // and for an alternate of a kind that is not ready. The ink does not enter the
                // composite, which is what gs draws there for D3 (`gssep` = `draftsep`); in
                // 'draft' with a warning.
                //
                match plane.equivalent {
                    Some(equivalent) => {
                        // The 16-bit composite (`tiff64nc`) — from 16-bit plates: the check is in
                        // `ifpdf_plates`.
                        if bits != ifpdf_plates::Bits::Eight && s.bits == Bits::Eight {
                            return Err(Error::new(
                                "internal.encode",
                                format!("page {number}: composite of 16-bit plates"),
                            ));
                        }
                        Some(Equivalent(equivalent))
                    }
                    None => {
                        // Without 'draft' only D3 and a not-ready alternate reach here, and the
                        // render's note (`pdf.gs_repair` drawn, `pdf.content`) already names the
                        // input: no warning of its own.
                        if s.draft {
                            draft(left_out(plane));
                        }
                        None
                    }
                }
            } else {
                None
            };
            specs.push(PlateSpec { bits, equivalent });
        }

        let compression = match s.compression {
            options::Compression::Lzw => TiffCompression::Lzw,
            options::Compression::None => TiffCompression::None,
        };
        let (ext, format) = match s.format {
            Format::Tiff => ("tif", FileFormat::Tiff(compression)),
            Format::Png => ("png", FileFormat::Png),
            Format::Jpeg => ("jpg", FileFormat::Jpeg { quality: s.quality }),
            Format::Psd => ("psd", FileFormat::Psd),
        };
        // `tiffsep1`: a plate goes through the screen of its ink into a 1-bit file.
        let bilevel = match &s.onebit {
            Some(OneBit::Plates {
                compression,
                screens,
            }) => Some((FileFormat::Bilevel(*compression), screens)),
            _ => None,
        };
        let mut psd = None;
        if s.format == Format::Psd {
            let file = self.names.composite(number, ext);
            let mut process = [usize::MAX; 4];
            let mut spots = Vec::new();
            for (index, (plane, (kind, place))) in planes.iter().zip(&kinds).enumerate() {
                if *kind == PlateKind::Process {
                    if let Some(slot) = process.get_mut(*place) {
                        *slot = index;
                    }
                    continue;
                }
                let equivalent = match plane.equivalent {
                    Some(e) => e,
                    // 'Draft': the channel is written, its appearance in 1007 is white; the warning
                    // is as for the composite.
                    None if s.draft => {
                        draft(Warning {
                            code: "render.draft",
                            text: format!(
                                "'draft': ink {} has no CMYK equivalent: the PSD channel is shown white (resource 1007)",
                                names::ink(plane.name.as_bytes())
                            ),
                            object: None,
                            offset: None,
                        });
                        [0; 4]
                    }
                    // So does a plate whose alternate is of a kind that is not ready, named by
                    // the render's `pdf.content` note; its display colour is not decided.
                    //
                    //
                    //
                    //
                    None => [0, 0, 0, ifpdf_plates::FULL],
                };
                spots.push(PsdSpot {
                    plate: index,
                    name: plane.name.as_bytes().to_vec(),
                    equivalent: Equivalent(equivalent),
                });
            }
            let channels = PsdChannels { process, spots };
            let names_list: Vec<&[u8]> = channels.spots.iter().map(|p| p.name.as_slice()).collect();
            psd_check(width, height, &names_list)
                .map_err(|error| self.plates_error(number, used, error))?;
            let named = self.create(&file)?;
            let mut spec = FileSpec::new(FileContent::Composite, FileFormat::Psd, named)
                .with_psd(std::sync::Arc::new(channels));
            if s.downscale > 1 {
                // PSD 1005 keeps the physical size of the render raster: (rx·W′/W, ry·H′/H), as gs
                // (measured).
                let [rx, ry] = s.axes();
                spec = spec.with_resolution([
                    rx * f64::from(width) / f64::from(render.0),
                    ry * f64::from(height) / f64::from(render.1),
                ]);
            }
            if s.icc {
                spec = spec.with_icc(std::sync::Arc::from(s.profiles.bytes().output));
            }
            psd = Some((file, spec));
        }
        let mut files = Vec::with_capacity(planes.len() + 1);
        let mut names_out = Vec::with_capacity(planes.len() + 1);
        let mut out = Vec::with_capacity(planes.len());
        for (index, (plane, (kind, place))) in planes.iter().zip(kinds).enumerate() {
            if let Some((file, _)) = &psd {
                // PSD: the plates are channels of one file.
                out.push(PlateData {
                    ink: names::ink(plane.name.as_bytes()),
                    kind,
                    file: file.clone(),
                });
                continue;
            }
            if !s.plates {
                break;
            }
            let record = names::ink(plane.name.as_bytes());
            let spot = if kind == PlateKind::Spot { place } else { 0 };
            let file = self
                .names
                .plate(number, kind, spot, plane.name.as_bytes(), ext);
            let named = self.create(&file)?;
            names_out.push(file.clone());
            let content = FileContent::Plate(index);
            files.push(match bilevel {
                Some((format, screens)) => {
                    let process = (kind == PlateKind::Process).then_some(place);
                    FileSpec::new(content, format, named).with_screen(screens.of(process))
                }
                None => FileSpec::new(content, format, named),
            });
            out.push(PlateData {
                ink: record,
                kind,
                file,
            });
        }
        if let Some((file, spec)) = psd {
            names_out.push(file);
            files.push(spec);
        }
        let composite = if s.composite {
            let (ext, format) = match s.composite_format {
                CompositeFormat::Tiff => ("tif", FileFormat::Tiff(compression)),
                CompositeFormat::Pam => ("pam", FileFormat::Pam),
                CompositeFormat::Jpeg => ("jpg", FileFormat::Jpeg { quality: s.quality }),
            };
            let file = self.names.composite(number, ext);
            let named = self.create(&file)?;
            names_out.push(file.clone());
            let mut spec = FileSpec::new(FileContent::Composite, format, named);
            if s.icc && s.composite_format != CompositeFormat::Pam {
                spec = spec.with_icc(std::sync::Arc::from(s.profiles.bytes().output));
            }
            files.push(spec);
            Some(file)
        } else {
            None
        };
        let cap = self.output_limit.saturating_sub(used);
        // Tags of the output: (rx/N, ry/N); at N = 1 the pair as is.
        let n = f64::from(s.downscale);
        let [rx, ry] = s.axes();
        let writer = PageWriter::with_resolution(
            width,
            height,
            [rx / n, ry / n],
            specs,
            files,
            self.threads,
            cap,
        )
        .map_err(|error| self.plates_error(number, used, error))?;
        Ok(OpenPage {
            writer,
            names: names_out,
            out,
            composite,
            width,
            height,
        })
    }

    /// Rows `rows` (from `y0`, height — `rows.height`) — into the page files. An empty plate in
    /// these rows is `Ink::Empty` (white, R6).
    fn page_rows(
        &self,
        page: &mut OpenPage,
        number: u32,
        used: u64,
        y0: u32,
        rows: &Plates,
    ) -> Result<(), Error> {
        let empty: Vec<bool> = rows.planes.iter().map(|p| blank(&p.samples)).collect();
        let width = rows.width as usize;
        // The writer gets the rows in parts of `WRITE_ROWS` with a poll before each: a page in
        // one pass hands all its rows at once, and their encoding is the longest step of the
        // write (M2, `big` on `tiffsep`).
        let mut r0 = 0u32;
        while r0 < rows.height {
            self.poll()?;
            let n = (rows.height - r0).min(WRITE_ROWS);
            let (a, b) = (r0 as usize * width, (r0 + n) as usize * width);
            let inks: Vec<Ink<'_>> = rows
                .planes
                .iter()
                .zip(&empty)
                .map(|(plane, &empty)| match &plane.samples {
                    Samples::U8(_) if empty => Ink::Empty(ifpdf_plates::Bits::Eight),
                    Samples::U16(_) if empty => Ink::Empty(ifpdf_plates::Bits::Sixteen),
                    Samples::U8(values) => Ink::U8(values.get(a..b).unwrap_or_default()),
                    Samples::U16(values) => Ink::U16(values.get(a..b).unwrap_or_default()),
                })
                .collect();
            page.writer
                .rows(y0 + r0, n, &inks)
                .map_err(|error| self.plates_error(number, used, error))?;
            r0 += n;
        }
        Ok(())
    }

    /// Rows of a pass of the streaming render: rows that are the whole page (one pass) wait for the
    /// end of the render; the first rows of a page in several passes open the page files at once
    /// and every pass is written as it comes (no partial pass is held beside the next one). Rows
    /// are output rows (after the downscale reducer).
    #[allow(clippy::too_many_arguments)]
    fn stream_rows(
        &self,
        number: u32,
        sizes: ((u32, u32), (u32, u32)),
        used: u64,
        (held, open, drafts): &mut (
            &mut Option<Plates>,
            &mut Option<OpenPage>,
            &mut Vec<Warning>,
        ),
        y0: u32,
        rows: Plates,
    ) -> Result<(), Error> {
        if open.is_none() {
            if y0 == 0 && rows.height == sizes.0.1 {
                **held = Some(rows);
                return Ok(());
            }
            let page =
                self.open_page(number, sizes, &rows.planes, used, &mut |w| drafts.push(w))?;
            **open = Some(page);
        }
        match open.as_mut() {
            Some(page) => self.page_rows(page, number, used, y0, &rows),
            None => Ok(()),
        }
    }

    /// A new sink file: the name is checked before the sink (`output.name`).
    fn create(&self, name: &str) -> Result<Named, Error> {
        self.names.check(name)?;
        Ok(Named {
            name: name.to_owned(),
            file: self.sink.create(name)?,
        })
    }

    /// The end of a page write: the files are committed in a batch in order.
    fn close_page(&self, page: OpenPage, number: u32, used: &mut u64) -> Result<PageData, Error> {
        let written = page
            .writer
            .finish()
            .map_err(|error| self.plates_error(number, *used, error))?;
        // A file without a name or a name without a file — a wrong set of plates: a refusal, not a
        // `zip` truncation.
        if written.len() != page.names.len() {
            return Err(Error::new(
                "internal.encode",
                format!(
                    "page {number}: files {}, names {}",
                    written.len(),
                    page.names.len()
                ),
            ));
        }
        let mut commits = Vec::with_capacity(written.len());
        let mut lengths = Vec::with_capacity(written.len());
        for ((named, _), name) in written.into_iter().zip(page.names) {
            // The file without the name: the errors from here on add it themselves.
            let mut file = named.file;
            let len = std::io::Seek::seek(&mut file, std::io::SeekFrom::End(0))
                .map_err(|error| Error::sink_write(&name, &error))?;
            lengths.push(len);
            commits.push((name, file));
        }
        // Nothing is committed once the flag is seen.
        self.poll()?;
        ifpdf_host::commit_all(commits, self.threads).map_err(|error| match error {
            CommitError::Write(name, error) => Error::sink_write(&name, &error),
            CommitError::NotRun => Error::new("output.write", "file flush was not done"),
        })?;
        for len in lengths {
            *used = used.saturating_add(len);
        }
        Ok(PageData {
            page: number,
            width: page.width,
            height: page.height,
            plates: page.out,
            composite: page.composite,
            skipped: Vec::new(),
            omitted: ifpdf_render::Omissions::default(),
            repaired: ifpdf_render::RepairedSet::default(),
            noted: ifpdf_render::RepairedSet::default(),
        })
    }
}

/// A sink file whose write errors name it: the text of an error is `"<name>": <reason>`, its kind
/// is that of the sink ([`ifpdf_plates`] takes `OutOfMemory` for the output limit).
///
struct Named {
    name: String,
    file: Box<dyn HostFile>,
}

impl Named {
    fn error(&self, error: &std::io::Error) -> std::io::Error {
        std::io::Error::new(error.kind(), format!("{:?}: {error}", self.name))
    }
}

impl std::io::Write for Named {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        match self.file.write(data) {
            // `write_all` would make this error itself, without the name.
            Ok(0) if !data.is_empty() => Err(self.error(&std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "failed to write whole buffer",
            ))),
            Ok(n) => Ok(n),
            Err(error) => Err(self.error(&error)),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush().map_err(|error| self.error(&error))
    }
}

impl std::io::Seek for Named {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.file.seek(pos).map_err(|error| self.error(&error))
    }
}

/// A page being written: the row sink, the plates and the composite.
struct OpenPage {
    writer: PageWriter<Named>,
    /// File names in the order of `writer`.
    names: Vec<String>,
    out: Vec<PlateData>,
    composite: Option<String>,
    width: u32,
    height: u32,
}

/// A plate without ink.
fn blank(samples: &Samples) -> bool {
    match samples {
        Samples::U8(values) => values.iter().all(|&v| v == 0),
        Samples::U16(values) => values.iter().all(|&v| v == 0),
    }
}

/// What is not ready by pages in ascending order, at most 100 pages, then 'and N more' (R11), as
/// in the render (`ifpdf_render::missing_list`), then the draft words.
fn not_ready_list(pages: &[(u32, &[Missing])]) -> String {
    let mut parts: Vec<String> = pages
        .iter()
        .take(NOT_READY_PAGES_MAX)
        .map(|(number, missing)| format!("page {number}: {}", ifpdf_render::missing_list(missing)))
        .collect();
    if pages.len() > NOT_READY_PAGES_MAX {
        parts.push(format!("and {} more", pages.len() - NOT_READY_PAGES_MAX));
    }
    format!("{}{}", parts.join("; "), ifpdf_render::DRAFT_HINT)
}

/// A model or interpreter error — the code as is, the text with the page.
fn pdf_error(number: Option<u32>, error: &ifpdf_model::Error) -> Error {
    let text = match number {
        Some(number) => format!("page {number}: {}", error.message),
        None => error.message.clone(),
    };
    Error::new(error.kind.code(), text)
}

/// Rows handed to the plate writer in one call: a poll of the cancel flag goes before each
/// such part.
const WRITE_ROWS: u32 = 512;

/// The 'draft' line of an ink without a CMYK equivalent, which a composite leaves out.
fn left_out(plane: &Plane) -> Warning {
    let ink = names::ink(plane.name.as_bytes());
    Warning {
        code: "render.draft",
        text: format!(
            "'draft': ink {ink} is not in the composite: its CMYK equivalent was not computed"
        ),
        object: None,
        offset: None,
    }
}

/// The error of a cancelled run.
fn cancelled() -> Error {
    Error::new("render.cancelled", "the run is cancelled")
}

impl Job<'_> {
    /// A poll of the cancel flag: [`cancelled`] once it is set.
    fn poll(&self) -> Result<(), Error> {
        if self.cancel.is_cancelled() {
            Err(cancelled())
        } else {
            Ok(())
        }
    }
}

/// A page whose passes each interpret it again ([`Census::passes`] above one) against the page's own
/// content limits: the render sums the same quantities over its passes and refuses in the middle of
/// the raster what this refuses before it, under the same names. The census counts no more than one
/// pass of the render, so a page the render draws is not refused here.
fn check_passes(number: u32, c: &Census, limits: &ifpdf_content::Limits) -> Result<(), Error> {
    if c.passes <= 1 {
        return Ok(());
    }
    let sum = c.work.times(u64::from(c.passes));
    let over = [
        ("operators", sum.operators, limits.operators),
        ("content_work", sum.work, limits.work),
        ("bytes", sum.bytes, limits.bytes),
        ("decoded", sum.decoded, limits.decoded as u64),
    ]
    .into_iter()
    .find(|(_, need, limit)| need > limit);
    match over {
        None => Ok(()),
        Some((what, need, limit)) => Err(Error::new(
            "render.limit",
            format!(
                "page {number}: {what}: need {need}, limit {limit} (before the raster, {} passes that each interpret the page)",
                c.passes
            ),
        )),
    }
}

/// A page render refusal — the code as is (`render.not_ready`, `render.limit`, `pdf.*`).
fn render_error(number: u32, error: &ifpdf_render::Error) -> Error {
    match error {
        ifpdf_render::Error::NotReady(missing) => Error::new(
            "render.not_ready",
            format!(
                "page {number}: {}{}",
                ifpdf_render::missing_list(missing),
                ifpdf_render::DRAFT_HINT
            ),
        ),
        ifpdf_render::Error::Limit { what, need, limit } => Error::new(
            "render.limit",
            format!("page {number}: {what}: need {need}, limit {limit}"),
        ),
        ifpdf_render::Error::Pdf(error) => pdf_error(Some(number), error),
        other => Error::new(other.code(), format!("page {number}: {other}")),
    }
}

/// The report warnings: 'page N: …', without repeats (code and text), at most [`MESSAGES_MAX`],
/// then one `separate.messages` (R15). The text carries the page number, so a repeat is possible
/// only within a page: the set is per page.
#[derive(Default)]
struct Notes {
    kept: Vec<(&'static str, String)>,
    more: usize,
    page: BTreeSet<(&'static str, String)>,
    document: BTreeSet<(&'static str, String)>,
}

impl Notes {
    fn add(&mut self, number: Option<u32>, warning: &Warning) {
        let (text, seen) = match number {
            Some(number) => (format!("page {number}: {}", warning.text), &mut self.page),
            None => (warning.text.clone(), &mut self.document),
        };
        if !seen.insert((warning.code, text.clone())) {
            return;
        }
        if self.kept.len() < MESSAGES_MAX {
            self.kept.push((warning.code, text));
        } else {
            self.more += 1;
        }
    }

    fn next_page(&mut self) {
        self.page.clear();
    }

    fn flush(&mut self) -> Vec<(&'static str, String)> {
        let mut out = std::mem::take(&mut self.kept);
        if self.more > 0 {
            out.push((
                "separate.messages",
                format!("{} more warnings are not shown", self.more),
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests;
