//! Information about a PDF without rendering: pages and boxes, inks (plates and visible
//! drawing), drawing colour spaces and the ICC profiles of drawing, transparency and
//! overprint, fonts, images, layers, annotations, the version, `/ID`, `/Info`, XMP, output
//! intents. [`info_cancellable`] stops on the caller's cancel flag.
//!
//! The source of the information is the document model (`ifpdf-model`) and the interpreter census
//! (`ifpdf-content`, [`ifpdf_content::Interpreter::census`]) with an event sink; there is no resource
//! walk of its own (R1). A document the core does not read is a refusal; a page is an entry with an
//! error (R11). The same input gives byte-identical data (R13).
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())?;
//! println!("{}", serde_json::to_string_pretty(&report.data)?);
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

mod data;
mod doc;
mod forms;
mod icc;
mod jpx;
mod layered;
mod mixing;
mod notes;
mod pages;
mod place;
mod read;
mod screen;
mod sink;
mod text;
mod texts;
mod tree;
mod values;
mod xmp;

use std::borrow::Cow;
use std::fmt;

use ifpdf_content::{Interpreter, Options, Spent};
use ifpdf_host::Cancel;
use ifpdf_model::{Document, ErrorKind, LayerChoice, LayerChoiceError, Layers};

pub use ifpdf_model::AnnotationChoice;

pub use data::{
    AlternateConfig, AlternateLayer, AnnotationCount, BoxName, Boxes, ColorSpaceData,
    ComponentData, ComponentHalftone, Context, Data, DeclaredBoxes, DefSource, DotGain, FileData,
    FontData, FormData, FormOc, FormParent, FormPlacement, HalftoneData, HiddenSpot, HintFrom,
    ImageData, InkData, InkDefData, InkKind, InkScreen, InkValue, InkValueData, IntentData,
    LayerConfig, LayerData, LayerInk, LayerInks, LayerValue, LayerValues, MetadataData, MixingData,
    OrderEntry, PageData, PageError, PageIntents, Pages, PieceInfoData, Placed, ProcessingStepData,
    ProfileData, ProfileUseData, RefusalData, Role, SCHEMA, ScreenData, ScreenPage, ShownFeatures,
    Solidity, SpaceData, SpotFunction, State, Transfer, TreesData, ValueKind,
};
pub use forms::FORM_ITEMS;
pub use icc::{Header as IccHeader, parse as icc_header};
pub use layered::LAYER_ITEMS;
pub use mixing::{MIXING_SPACES, ORDER_NAMES};
pub use screen::{BOXES, HALFTONES};
pub use text::{name, name_bytes, text};
pub use tree::{CALL_BYTES, CALL_NODES, TREE_BYTES, TREE_DEPTH, TREE_NODES, Tree};

/// The evaluator of the equivalent of an ink definition: CMYK at tint 1 of the space of the
/// first registration (Separation or DeviceN) and the component number, for the alternates
/// DeviceCMYK and DeviceGray; otherwise `None`. The function evaluator lives outside
/// `ifpdf-info` (`ifpdf_inks::equivalent`): only a hook is here. The last argument is the shared
/// decompression budget for the whole `info` call: the information gathering holds it, the
/// answers of the hook are cached by the value of the definition.
pub type Equivalent = fn(
    &Document,
    &ifpdf_content::ColorSpace,
    usize,
    &mut ifpdf_model::filter::Work,
) -> Option<[f64; 4]>;

/// The sampler of the `/DotGain` functions of the mixing hints: the 256 values of a 1-in, 1-out
/// function at i/255, i = 0…255; otherwise `None`. The evaluator lives outside `ifpdf-info`
/// (`ifpdf_inks::sample`): only a hook is here. The last argument is the shared decompression
/// budget of the call, the one [`Equivalent`] draws on. Answers are cached by the function's
/// object.
pub type Sample =
    fn(&Document, &ifpdf_model::Value, &mut ifpdf_model::filter::Work) -> Option<Vec<f32>>;

/// The evaluator of the functions of shadings for [`Request::ink_values`]: for each output of the
/// function, or of the array of functions with one output each, the least and the greatest value
/// it takes while its inputs stay in the intervals given, one per input. `None` for an output, or
/// for all: not known; never a guess, since a zero told here is told as an empty ink. The
/// evaluator lives outside `ifpdf-info` (`ifpdf_inks::extent`): only a hook is here. The last
/// argument is what is left of the `decoded` ceiling of the call; answers are kept by the
/// shading's object.
pub type Extent = fn(
    &Document,
    &ifpdf_model::Value,
    &[[f64; 2]],
    &mut ifpdf_model::filter::Work,
) -> Option<Vec<Option<[f32; 2]>>>;

/// The converter of the white of a colour space for [`Request::ink_values`]: the decoded bytes of
/// [`Request::output_profile`], the space (RGB, CalGray, CalRGB or Lab, never an ICCBased one) and
/// its white. For Cyan, Magenta, Yellow and Black `true` where the plate gets exactly nothing of
/// it; `None`: not known. It lives outside `ifpdf-info` (`ifpdf_inks::white`). The last argument
/// is what is left of the `decoded` ceiling of the call; a space is asked once in a call.
///
pub type White = fn(
    &Document,
    &[u8],
    &ifpdf_content::ColorSpace,
    &[f64],
    &mut ifpdf_model::filter::Work,
) -> Option<[bool; 4]>;

/// How the inks of a page are told by the values its paintings give them (`Data::ink_values`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum InkValues {
    /// `Data::ink_values` is absent.
    #[default]
    Off,
    /// By the colours, the tables of Indexed spaces and the functions of shadings; images are not
    /// decoded: an image with samples is "unknown".
    Colors,
}

/// How much screening [`info_request`] gathers (`Data::screening`).
///
/// `Pages` gives per page the halftones painted with and the inks painted under each: a repeated
/// region (a form, a glyph, a pattern cell) runs again only where the halftone in effect, or that
/// of a pattern it inherits as a colour, differs from its earlier run, so the cost is about that of `Off` on typical files. Ask it first.
///
/// `Boxes` adds the box of each painted object: no repeat is skipped, so a page's interpretation
/// work grows up to a render's, within the same page limits and call ceiling. A page over them
/// is an entry with `error`, and the work counts toward the call ceiling, so later pages may land
/// in `unread`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Screening {
    /// No screening: `Data::screening` is `null`.
    #[default]
    Off,
    /// The halftones and the inks painted under them per page.
    Pages,
    /// As `Pages`, with the boxes of the painted objects (up to render-level work).
    Boxes,
}

/// What [`info_request`] gathers beyond [`info`]. The default is the work of [`info`]: no
/// hooks, no trees, no screening.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default)]
pub struct Request<'a> {
    /// The call limits.
    pub limits: Limits,
    /// The evaluator of the equivalents of ink definitions (`ifpdf_inks::equivalent`).
    pub equivalent: Option<Equivalent>,
    /// The sampler of the `/DotGain` functions (`ifpdf_inks::sample`); without it the samples
    /// are `null`.
    pub sample: Option<Sample>,
    /// `Data::trees`: the raw catalog, XMP, output-intent and `/PieceInfo` trees.
    pub trees: bool,
    /// `Data::screening`.
    pub screening: Screening,
    /// `Data::layer_inks`: every painting counts whatever its print state; a page where optional
    /// content hides something is run a second time with every optional content shown, for the
    /// layer inks alone.
    pub layer_inks: bool,
    /// `Data::forms`.
    pub forms: bool,
    /// With `forms`: `Data::forms` also lists the forms optional content hides (§8.11.3.3). A
    /// page where optional content hides something is run a second time with every optional
    /// content shown, for the forms alone, as for `layer_inks`. Without `forms` it changes nothing.
    pub forms_hidden: bool,
    /// `Data::features_shown`: a page where optional content hides something is run a second
    /// time with every optional content shown, for its features alone. One second run serves
    /// this switch, `layer_inks` and `forms_hidden`.
    pub features_shown: bool,
    /// `Data::ink_values`. A region that inherits a colour whose values its earlier runs did not
    /// have runs again, and a page where optional content hides something is
    /// run a second time with every optional content shown, the run that also serves `layer_inks`,
    /// `forms_hidden` and `features_shown`.
    pub ink_values: InkValues,
    /// With `ink_values`: the decoded bytes of the profile the caller draws the plates in, the
    /// `output` of `ifpdf_render::Profiles::new`. `zero` holds for the plates drawn so: `cmyk` has
    /// the same bytes, ICCBased CMYK is converted by its profile (the default), and the other
    /// conditions of [`InkValueData`]. With other bytes than those `zero` can be false. An
    /// ICCBased colour or group in these bytes is then read as DeviceCMYK. `None`: every ICCBased
    /// one is taken as converted, so less is known. Without `ink_values` it changes nothing.
    pub output_profile: Option<&'a [u8]>,
    /// With `ink_values`: the evaluator of the functions of shadings (`ifpdf_inks::extent`);
    /// without it the inks of a shading with a function are "unknown".
    pub extent: Option<Extent>,
    /// With `ink_values` and `output_profile`: the converter of the white of a space
    /// (`ifpdf_inks::white`), so that `1 1 1 rg` is told as no ink and not as "unknown". It adds a
    /// condition to those of [`InkValueData`]: the plates are drawn with the built-in gray and RGB
    /// profiles, those of `ifpdf_render::Profiles::default()`, and with the default options of the
    /// colour conversion. Asked for a colour that is exactly the white of its space (DeviceRGB,
    /// CalRGB, CalGray or Lab), under the initial rendering intent and `/UseBlackPtComp`, and for
    /// at most 64 spaces in a call. Not asked for an ICCBased space, whatever its components: each
    /// profile would cost a colour link, so its white stays "unknown", as every other converted
    /// colour does. Without the hook every converted colour is "unknown".
    pub white: Option<White>,
    /// The SHA-256 of the file as given, any bytes before `%PDF-` included, when the host already
    /// holds it: `FileData::sha256` carries it unchecked, and the file is not hashed again.
    /// `None`: computed.
    pub file_sha256: Option<[u8; 32]>,
    /// The annotations whose appearances count into the lists of the page (inks, colour spaces,
    /// fonts, images, profiles, features and the others), in both runs of a page. With
    /// [`AnnotationChoice::WithoutMarkup`] the lists describe the page a viewer reads, without its
    /// comments, and a broken comment does not fail the page. `PageData::annotations` counts the
    /// annotations of the file, whatever the choice; with [`AnnotationChoice::None`] too they are
    /// read, and a broken one fails the page. [`inks_with`] takes no request: the comments count.
    pub annotations: AnnotationChoice,
    /// The layers as `LayerChoice::Screen` reads them, for the conditions of the command line on an
    /// input with `-dPrinted=false`. `LayerData::print` then tells that state.
    #[doc(hidden)]
    pub screen_layers: bool,
    /// `true`: an annotation without `/AP` is read as the file writes it, with nothing drawn: its
    /// page has the feature `annotation_synth` and a `render.unmodelled` note, and lists none of
    /// its inks, spaces, fonts and halftones. `false`, the default: the report reads the
    /// appearance the engine draws for it, as a render does.
    pub annotations_as_written: bool,
}

/// The call limits (R12).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Limits {
    /// The limits of a page run.
    pub content: ifpdf_content::Limits,
    /// The work ceilings of the call: the sum of the census [`Spent`] over pages. The decoded
    /// bytes of the reads of the ICC profiles of drawing (`Data::profiles`) count into `decoded`
    /// too, a failed read included; a profile past the ceiling is not read, with an `info.limit`
    /// note. So do, on every route, [`inks_with`] included, the reads of the profile of
    /// the output intent (the first PDF/X one, else the first) and of the ICCBased CMYK profiles
    /// compared with it for the process inks under overprint mode 1; a profile past the ceiling is
    /// not compared, its colours mark all four process inks, and one `info.limit` note gives the
    /// count. So do the data of a JPEG 2000 image without `/ColorSpace`, read once for its colour;
    /// past the ceiling the image has no colour space and no ink, with an `info.limit` note.
    pub ceiling: Work,
}

/// The interpreter work per call: the sum of the census [`Spent`] over pages for six quantities.
/// The ceiling of a quantity is K × P, where P is the default page limit of this quantity (R12):
/// the worst call by the known measurements is about 35 min.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Work {
    /// Operators, with repeats: 4 × 2^28 = 2^30.
    pub operators: u64,
    /// Bytes through the lexer, with repeats: 1 × 2^34 (about 20 MB/s on numbers).
    pub bytes: u64,
    /// The interpreter's work (`ifpdf_content::Limits::work`), with repeats: 4 × 2^31 = 2^33.
    pub work: u64,
    /// Bytes of decompressed streams: 64 × 256 MiB = 16 GiB.
    pub decoded: u64,
    /// Elements of the objects read: 16 × 4 000 000.
    pub items: u64,
    /// Glyphs shown: 4 × 2^28 = 2^30.
    pub glyphs: u64,
}

impl Default for Work {
    /// The R12 ceilings from the default page limits.
    fn default() -> Self {
        Work::scaled(&ifpdf_content::Limits::default())
    }
}

impl Work {
    /// The R12 ceilings from the limits of page `page`: operators, work and glyphs 4 × P, lexer
    /// bytes 1 × P, decompression 64 × P, elements 16 × P.
    pub fn scaled(page: &ifpdf_content::Limits) -> Work {
        Work {
            operators: page.operators.saturating_mul(4),
            bytes: page.bytes,
            work: page.work.saturating_mul(4),
            decoded: (page.decoded as u64).saturating_mul(64),
            items: (page.items as u64).saturating_mul(16),
            glyphs: page.glyphs.saturating_mul(4),
        }
    }

    pub(crate) const ZERO: Work = Work {
        operators: 0,
        bytes: 0,
        work: 0,
        decoded: 0,
        items: 0,
        glyphs: 0,
    };

    pub(crate) fn of(spent: &Spent) -> Work {
        Work {
            operators: spent.operators,
            bytes: spent.bytes,
            work: spent.work,
            decoded: spent.decoded as u64,
            items: spent.items as u64,
            glyphs: spent.glyphs,
        }
    }

    pub(crate) fn plus(self, other: Work) -> Work {
        Work {
            operators: self.operators.saturating_add(other.operators),
            bytes: self.bytes.saturating_add(other.bytes),
            work: self.work.saturating_add(other.work),
            decoded: self.decoded.saturating_add(other.decoded),
            items: self.items.saturating_add(other.items),
            glyphs: self.glyphs.saturating_add(other.glyphs),
        }
    }

    /// The first quantity over the ceiling: the name, the sum, the ceiling.
    pub(crate) fn over(&self, ceiling: &Work) -> Option<(&'static str, u64, u64)> {
        [
            ("operators", self.operators, ceiling.operators),
            ("lexer bytes", self.bytes, ceiling.bytes),
            ("work", self.work, ceiling.work),
            ("decompression bytes", self.decoded, ceiling.decoded),
            ("object items", self.items, ceiling.items),
            ("glyphs", self.glyphs, ceiling.glyphs),
        ]
        .into_iter()
        .find(|(_, sum, limit)| sum > limit)
    }
}

/// A report note: a model or census warning as is, or its own (`info.value`, `info.limit`,
/// `info.messages`); for a page, 'page N: …'.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Note {
    pub page: Option<u32>,
    pub code: Cow<'static, str>,
    pub text: String,
}

/// The outcome: the data and the notes.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub data: Data,
    /// The notes, without repeats. A repair (`pdf.repair_*`) of a page whose code and text a note
    /// of the document has is not told again: the text names no object, so a page with a repair of
    /// its own of the same number is not named either. `FileData::repairs` has the codes of all.
    pub notes: Vec<Note>,
}

/// The refusal of a cancellable gathering ([`info_cancellable`]).
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum Error {
    /// A refusal of the core, as [`info`] returns it.
    Pdf(ifpdf_model::Error),
    /// The caller set the cancel flag: the call stopped and gives no report. Returned whenever
    /// the flag is set when the call returns, whether its work finished or stopped at a poll.
    Cancelled,
}

impl Error {
    /// `info.cancelled`, or the core code of `Pdf`.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Pdf(error) => error.kind.code(),
            Error::Cancelled => CANCELLED,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Pdf(error) => write!(f, "{}: {}", error.kind.code(), error.message),
            Error::Cancelled => write!(f, "{CANCELLED}: the call is cancelled"),
        }
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_model::Error> for Error {
    fn from(error: ifpdf_model::Error) -> Self {
        Error::Pdf(error)
    }
}

/// The code of a cancelled call.
const CANCELLED: &str = "info.cancelled";

/// The information about a document (R9, R11, R12). The refusals are an edited document and a
/// document without a file (`pdf.unsupported`). A `/OCProperties` or `/OutputIntents` the core
/// refuses is read as absent with a note carrying its code (page `None`, the code of the refusal),
/// as a page the core does not read is an entry with `error`: no layers and all optional content
/// visible ([`Document::layers_absent`]), or no output intents. The pages beyond the call limit
/// are entries with `error` too.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
/// let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())?;
/// for note in &report.notes {
///     eprintln!("Warning: {}: {}", note.code, note.text);
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn info(doc: &Document, limits: &Limits) -> Result<Report, ifpdf_model::Error> {
    info_with(doc, limits, None)
}

/// [`info`] with an evaluator of the equivalents of ink definitions: without it
/// `definitions[].equivalent` is `null`.
pub fn info_with(
    doc: &Document,
    limits: &Limits,
    equivalent: Option<Equivalent>,
) -> Result<Report, ifpdf_model::Error> {
    // An unset flag is never set: the gathering does not return `Cancelled`.
    gather(doc, &basic(limits, equivalent), &Cancel::new()).map_err(|error| match error {
        Error::Pdf(error) => error,
        Error::Cancelled => ifpdf_model::Error::new(ErrorKind::Limit, "the run is cancelled"),
    })
}

/// [`info_with`] that stops when `cancel` is set: it polls the flag before each MiB of the file it
/// hashes, between pages, inside each page's census (every 4,096th unit of the interpreter's
/// work), before each read of an output-intent profile and before each read of a profile of
/// drawing. The rule "cancel wins": a flag set when the call returns gives [`Error::Cancelled`]
/// (`info.cancelled`), whatever the work gave. An unset flag gives the result of [`info_with`].
///
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
/// let cancel = ifpdf_host::Cancel::new();
/// let closing = cancel.clone();
/// // Another thread closes the document: the call returns soon.
/// let closer = std::thread::spawn(move || closing.cancel());
/// match ifpdf_info::info_cancellable(&doc, &ifpdf_info::Limits::default(), None, &cancel) {
///     Ok(report) => println!("{} pages", report.data.page_count),
///     Err(ifpdf_info::Error::Cancelled) => println!("cancelled"),
///     Err(error) => eprintln!("{error}"),
/// }
/// closer.join().ok();
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn info_cancellable(
    doc: &Document,
    limits: &Limits,
    equivalent: Option<Equivalent>,
    cancel: &Cancel,
) -> Result<Report, Error> {
    info_request(doc, &basic(limits, equivalent), cancel)
}

/// The request of the entries before [`info_request`]: no sampler, no trees, no screening.
fn basic(limits: &Limits, equivalent: Option<Equivalent>) -> Request<'static> {
    Request {
        limits: *limits,
        equivalent,
        ..Request::default()
    }
}

/// [`info_cancellable`] with the switches of `request`: the `/DotGain` samples of the mixing
/// hints (`Request::sample`), the raw trees (`Data::trees`) and the screening (`Data::screening`,
/// see [`Screening`] for its cost). The cancel rules are those of [`info_cancellable`]: a flag
/// set when the call returns gives [`Error::Cancelled`]. With the default request it gives what
/// [`info_cancellable`] gives.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
/// let mut request = ifpdf_info::Request::default();
/// request.trees = true;
/// request.screening = ifpdf_info::Screening::Pages;
/// // The hooks: `ifpdf_inks::equivalent` and `ifpdf_inks::sample`, where that crate is a
/// // dependency.
/// let cancel = ifpdf_host::Cancel::new();
/// let report = ifpdf_info::info_request(&doc, &request, &cancel)?;
/// for screen in report.data.screening.iter().flatten() {
///     println!("{:?}: {} pages", screen.halftone.halftone_type, screen.pages.len());
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn info_request(
    doc: &Document,
    request: &Request<'_>,
    cancel: &Cancel,
) -> Result<Report, Error> {
    let result = gather(doc, request, cancel);
    // The rule "cancel wins": no page entry with the census's cancel error reaches the caller.
    //
    if cancel.is_cancelled() {
        Err(Error::Cancelled)
    } else {
        result
    }
}

/// The gathering of [`info_request`]: `cancel` is polled as [`info_cancellable`] says.
fn gather(doc: &Document, request: &Request<'_>, cancel: &Cancel) -> Result<Report, Error> {
    gather_within(doc, request, cancel, &texts::Bounds::default())
}

/// [`gather`] with `bounds` for what the report repeats.
fn gather_within(
    doc: &Document,
    request: &Request<'_>,
    cancel: &Cancel,
    bounds: &texts::Bounds,
) -> Result<Report, Error> {
    let mut budgets = texts::Budgets::new(bounds);
    let limits = &request.limits;
    let bytes = doc::unedited(doc)?;
    let mut notes = notes::Notes::default();
    for warning in doc.warnings() {
        notes.add(None, warning.code, &warning.text);
    }
    let (layers, refused) = layers_or_absent(doc, request.screen_layers, &mut notes);
    for warning in layers.warnings() {
        notes.add(None, warning.code, &warning.text);
    }
    let mut interpreter = Interpreter::with_layers(
        doc,
        layers.clone(),
        Options {
            limits: limits.content,
            annotations: request.annotations,
            ..Options::default()
        },
    );
    // The page report agrees with the render: the gs reading of what gs draws and the
    // appearances a viewer makes.
    interpreter.set_gs_reading(true);
    let appearances = !request.annotations_as_written;
    interpreter.set_viewer_appearances(appearances);
    interpreter.set_cancel(cancel.clone());
    interpreter.set_census_detail(match request.screening {
        Screening::Off => ifpdf_content::CensusDetail::Base,
        Screening::Pages => ifpdf_content::CensusDetail::Halftone,
        Screening::Boxes => ifpdf_content::CensusDetail::Placement,
    });
    interpreter.set_census_layers(request.layer_inks);
    interpreter.set_census_forms(request.forms);
    interpreter.set_ink_definitions(Some(pages::FURTHER_BYTES));
    let values = request.ink_values != InkValues::Off;
    // Without the words a form painted again under another state loses its inks.
    interpreter.set_census_values(true);
    // The forms optional content hides: `forms_hidden` is read only with `forms`.
    //
    let forms_hidden = request.forms && request.forms_hidden;
    // The run with every optional content shown, of the pages where optional content hides
    // something, set up as the first; its detail is the default one.
    let everything = request.layer_inks || forms_hidden || request.features_shown || values;
    let everything = everything.then(|| {
        let mut second = Interpreter::with_layers(
            doc,
            doc.layers_ignored(),
            Options {
                limits: limits.content,
                annotations: request.annotations,
                ..Options::default()
            },
        );
        second.set_gs_reading(true);
        second.set_viewer_appearances(appearances);
        second.set_cancel(cancel.clone());
        second.set_census_detail(ifpdf_content::CensusDetail::Base);
        second.set_census_layers(request.layer_inks);
        second.set_census_forms(forms_hidden);
        second.set_census_values(true);
        // For `hidden_spots` alone.
        second.set_ink_definitions(values.then_some(pages::FURTHER_BYTES));
        second
    });
    // What the entries of the forms say of printing: the layers read a second time, as the
    // call's were, refused or not; the warnings are the call's reading's.
    let verdicts = request
        .forms
        .then(|| read_layers(doc, request.screen_layers).unwrap_or_else(|_| doc.layers_absent()));
    let groups = layers.groups().to_vec();
    // A refused set is read as absent, with a note carrying the refusal code.
    let intents = match doc.output_intents() {
        Ok(intents) => {
            for warning in &intents.warnings {
                notes.add(None, warning.code, &warning.text);
            }
            intents.value
        }
        Err(error) => {
            notes.add(
                None,
                error.kind.code(),
                &format!(
                    "/OutputIntents is refused ({}): read as absent, no output intents",
                    error.message
                ),
            );
            Vec::new()
        }
    };
    let mut reader = read::Reader::new(doc);
    let mut file =
        doc::file(&mut reader, doc, bytes, request.file_sha256, cancel).ok_or(Error::Cancelled)?;
    let (document_info, document_info_kinds) =
        doc::document_info(&mut reader, doc, &mut budgets.texts);
    let (xmp, metadata, packet) = doc::xmp(&mut reader, doc);
    let mut intent_profiles = doc::Profiles::new();
    let output_intents = doc::catalog_intents(&mut reader, &intents, &mut intent_profiles, cancel);
    // The raw trees before the pages: one budget for the call.
    let trees = request.trees.then(|| {
        let mut raw = Vec::new();
        let catalog = tree::catalog(doc, &mut budgets.trees, &mut raw).tree;
        let intent_trees = intents
            .iter()
            .enumerate()
            .map(|(index, intent)| {
                let what = format!("output intent {index}");
                tree::value(doc, &mut budgets.trees, &intent.value, &what, &mut raw).tree
            })
            .collect();
        reader.notes.append(&mut raw);
        (catalog, intent_trees)
    });
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let (layer_config, locked, alternate_configs) =
        doc::layer_config(&mut reader, &layers, refused);
    let layers = doc::layers(&mut reader, &layers, &locked, &mut budgets.texts);
    for (code, text) in reader.notes {
        notes.add(None, code, &text);
    }
    let lists = pages::collect(
        doc,
        &interpreter,
        limits,
        &mut notes,
        &pages::Ask {
            further: pages::FurtherBounds::default(),
            hook: request.equivalent,
            sample: request.sample,
            profiles: true,
            intents: &intents,
            page_intents: Some(pages::PageIntentsAsk {
                profiles: &intent_profiles,
                bytes: pages::PAGE_INTENT_BYTES,
            }),
            trees: request.trees,
            screening: request.screening,
            layer_inks: everything
                .as_ref()
                .filter(|_| request.layer_inks)
                .map(|second| pages::LayerAsk {
                    second,
                    groups: &groups,
                }),
            forms: verdicts.as_ref().map(|verdicts| pages::FormsAsk {
                second: everything.as_ref().filter(|_| forms_hidden),
                groups: &groups,
                verdicts,
            }),
            features_shown: everything.as_ref().filter(|_| request.features_shown),
            values: (everything.as_ref())
                .filter(|_| values)
                .map(|second| pages::ValuesAsk {
                    second,
                    extent: request.extent,
                    white: request.white,
                    output: request.output_profile,
                }),
        },
        cancel,
        budgets,
    );
    // R6: `doc::file` is built before the pages are read — the repair codes come after them.
    file.repairs = notes.repairs();
    Ok(Report {
        data: Data {
            schema: SCHEMA,
            file,
            page_count: u32::try_from(doc.page_count()).unwrap_or(u32::MAX),
            unread: lists.unread,
            document_info,
            document_info_kinds,
            xmp,
            metadata,
            output_intents,
            page_output_intents: lists.page_output_intents,
            layers,
            layer_config,
            alternate_configs,
            pages: lists.pages,
            inks: lists.inks,
            color_spaces: lists.color_spaces,
            profiles: lists.profiles,
            fonts: lists.fonts,
            images: lists.images,
            trees: trees.map(|(catalog, output_intents)| TreesData {
                catalog,
                xmp: packet,
                output_intents,
                piece_info: lists.piece_info.unwrap_or_default(),
            }),
            screening: lists.screening,
            layer_inks: lists.layer_inks,
            forms: lists.forms,
            features_shown: lists.features_shown,
            ink_values: lists.ink_values,
        },
        notes: notes.finish(),
    })
}

/// The inks of [`inks_with`] and the notes of their gathering.
#[derive(Clone, Debug, PartialEq)]
pub struct InkList {
    pub inks: Vec<InkData>,
    /// The gathering notes, as of [`info_with`] without the document-opening notes and without
    /// the notes of the reads of the ICC profiles of drawing (no profile of drawing is read): the
    /// limit of the call, of the Separation bases, of the ink definitions, of the equivalents, of the signatures and of
    /// the profiles compared with the output intent's (`info.limit`), and others. A `/OCProperties` the
    /// core refuses gives the note of [`info`] that carries its code; the warnings of a layer reading
    /// are not kept.
    pub notes: Vec<Note>,
}

/// Only the inks (`Data::inks`) by the same gathering as [`info_with`], but also for an edited
/// document in memory: without the 'document not edited' check and without the file information.
/// The mixing hints of the inks come from the DeviceN spaces only: no output intent's
/// `/MixingHints` is read, and no `/DotGain` is sampled. The output intents are read for the
/// process inks under overprint mode 1: the profile of the first PDF/X intent, else of the first
/// one, and the ICCBased CMYK profiles compared with it, count into the `decoded` ceiling. The
/// gathering notes come with the inks. A `/OCProperties` the core refuses is read as absent, as
/// [`info`] reads it: all optional content visible, and a note in [`InkList::notes`] carries the
/// refusal code.
///
/// An annotation without `/AP` is read as the file writes it, as with
/// [`Request::annotations_as_written`]: the appearance the engine draws for it has no stream to
/// convert, so the list may lack an ink of it that [`info`] lists.
pub fn inks_with(
    doc: &Document,
    limits: &Limits,
    equivalent: Option<Equivalent>,
) -> Result<InkList, ifpdf_model::Error> {
    let mut notes = notes::Notes::default();
    let (layers, _) = layers_or_absent(doc, false, &mut notes);
    let mut interpreter = Interpreter::with_layers(
        doc,
        layers,
        Options {
            limits: limits.content,
            ..Options::default()
        },
    );
    // The gs reading of what gs draws.
    interpreter.set_gs_reading(true);
    interpreter.set_ink_definitions(Some(pages::FURTHER_BYTES));
    interpreter.set_census_values(true);
    let lists = pages::collect(
        doc,
        &interpreter,
        limits,
        &mut notes,
        &pages::Ask {
            further: pages::FurtherBounds::default(),
            hook: equivalent,
            sample: None,
            profiles: false,
            intents: &[],
            page_intents: None,
            trees: false,
            screening: Screening::Off,
            layer_inks: None,
            forms: None,
            features_shown: None,
            values: None,
        },
        &Cancel::new(),
        texts::Budgets::new(&texts::Bounds::default()),
    );
    Ok(InkList {
        inks: lists.inks,
        notes: notes.finish(),
    })
}

/// The layers as printed, or, for `screen`, as a viewer opens them.
fn read_layers(doc: &Document, screen: bool) -> Result<Layers<'_>, ifpdf_model::Error> {
    if !screen {
        return doc.layers();
    }
    match doc.chosen_layers(&LayerChoice::Screen) {
        Ok((layers, _)) => Ok(layers),
        Err(LayerChoiceError::Pdf(error)) => Err(error),
        // Only `LayerChoice::States` and `Configuration` name layers.
        Err(_) => Ok(doc.layers_absent()),
    }
}

/// The layers of the call, read once for the census interpreter and `Data::layers`:
/// [`Document::layers`], or, on a refusal, the absent reading ([`Document::layers_absent`]) and
/// one note in `notes` carrying the refusal code, with the refusal (`LayerConfig::refused`). The
/// warnings of the reading stay with the layers: [`info`] adds them to its notes, [`inks_with`]
/// drops them.
fn layers_or_absent<'d>(
    doc: &'d Document,
    screen: bool,
    notes: &mut notes::Notes,
) -> (Layers<'d>, Option<RefusalData>) {
    match read_layers(doc, screen) {
        Ok(layers) => (layers, None),
        Err(error) => {
            notes.add(
                None,
                error.kind.code(),
                &format!(
                    "/OCProperties is refused ({}): read as absent, no layers, all optional content visible",
                    error.message
                ),
            );
            let refused = RefusalData {
                code: error.kind.code().to_string(),
                text: error.message,
            };
            (doc.layers_absent(), Some(refused))
        }
    }
}

/// The output intents of the catalog, as [`info`] builds them (`Data::output_intents`): the same
/// parsing, cache and profile limit; an edited document is not refused. The notes are the model
/// warnings about the set and the parsing notes. An `/OutputIntents` the core refuses is still
/// refused here, where [`info`] reads it as absent with a note.
pub fn output_intents(doc: &Document) -> Result<(Vec<IntentData>, Vec<Note>), ifpdf_model::Error> {
    let intents = doc.output_intents()?;
    let mut notes = notes::Notes::default();
    for warning in &intents.warnings {
        notes.add(None, warning.code, &warning.text);
    }
    let mut reader = read::Reader::new(doc);
    let mut profiles = doc::Profiles::new();
    let cancel = Cancel::new();
    let data = doc::catalog_intents(&mut reader, &intents.value, &mut profiles, &cancel);
    for (code, text) in reader.notes {
        notes.add(None, code, &text);
    }
    Ok((data, notes.finish()))
}

/// The parsing of the catalog XMP, as [`info`] builds it (`Data::metadata`):
/// `gts_pdfx_version` is the PDF/X claim of the packet.
pub fn metadata(doc: &Document) -> Result<(MetadataData, Vec<Note>), ifpdf_model::Error> {
    let mut reader = read::Reader::new(doc);
    let (_, metadata, _) = doc::xmp(&mut reader, doc);
    let mut notes = notes::Notes::default();
    for (code, text) in reader.notes {
        notes.add(None, code, &text);
    }
    Ok((metadata, notes.finish()))
}
