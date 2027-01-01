//! Downsampling and recompression of the document images.
//!
//! An image changes only if it is downsampled or explicitly asked to be recompressed; one
//! result per object, by the lowest resolution among all its drawings (T1);
//! a changed one is written in place of the former object, the rest byte for byte (principles 1, 3,
//! 5).
//! The plan has no behavioural defaults (decision 2026-12-02): the CLI fills in the gs values.
//!
//! # Examples
//!
//! ```no_run
//! use std::collections::BTreeSet;
//!
//! use ifpdf_downsample::{
//!     ClassEncode, ClassRule, Downsample, ImagePlan, Kind, Limits, MonoEncode, MonoRule,
//!     Recompress, Reencode,
//! };
//! use ifpdf_model::{Bytes, Document, SaveOptions};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let mut doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
//! // Colour and gray images at 1.5 times 150 ppi or above go to 150 ppi, bicubic, Flate.
//! let class = ClassRule {
//!     downsample: Some(Downsample {
//!         target: 150.0,
//!         threshold: 1.5,
//!         kind: Kind::Bicubic,
//!     }),
//!     encode: ClassEncode::Flate,
//!     depth: None,
//!     recompress: Recompress::Off,
//! };
//! let plan = ImagePlan {
//!     color: class.clone(),
//!     gray: class,
//!     mono: MonoRule {
//!         downsample: None,
//!         encode: MonoEncode::Ccitt,
//!     },
//!     reencode_dct: Reencode::Off,
//!     reencode_jpx: false,
//!     skip: BTreeSet::new(),
//!     keep_unconverted: false,
//! };
//! let report = ifpdf_downsample::run(&mut doc, &plan, &Limits::default())?;
//! println!("{} images replaced", report.replaced.len());
//! let saved = doc.save(&SaveOptions::default())?;
//! std::fs::write("output.pdf", &*saved.bytes)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
use std::collections::BTreeSet;
use std::fmt;

use ifpdf_model::{Document, ObjId};

pub use ifpdf_content::edit::Selection;
pub use ifpdf_image::encode::Dct;
pub use ifpdf_jpeg::Subsampling;

mod decide;
mod inline;
mod plan;
mod reads;
mod scan;
mod shared;
mod write;

use decide::Chosen;

/// Error codes of `run`.
pub mod codes {
    /// Invalid plan: `target` ≤ 0, `depth` not 1, 2, 4, 8, `scale` outside 1…5000. Also an item of
    /// [`crate::RunOptions::only`] that is not in the document or is no image, with the item as the
    /// place.
    pub const IMAGE_PLAN: &str = "transform.image_plan";
    /// A `Limits` limit.
    pub const LIMIT: &str = "transform.limit";
    /// An inline image reads back differently from what was written (a code error, T10).
    pub const IMAGE_INLINE: &str = "transform.image_inline";
    /// An image the plan would change and the step cannot convert (a D1): the run's error without
    /// [`crate::ImagePlan::keep_unconverted`]; with it the image is left as written and named in
    /// [`crate::Report::kept`].
    pub const IMAGE_KEPT: &str = "transform.image_kept";
}

/// Plan of the image step: class rules (T4), recompression without downsampling (T8),
/// numbers that are not touched (T16). There are no defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct ImagePlan {
    pub color: ClassRule,
    pub gray: ClassRule,
    pub mono: MonoRule,
    /// Recompress DCT without downsampling (T8).
    pub reencode_dct: Reencode,
    /// Rewrite JPX without downsampling (T8, T9).
    pub reencode_jpx: bool,
    /// Object numbers that `run` does not touch.
    pub skip: BTreeSet<ObjId>,
    /// Leave an image the plan would change and the step cannot convert (a D1, D2 or D4
    /// [`Reason`]) as written, named in
    /// [`Report::kept`]; false: such an image fails the run with [`codes::IMAGE_KEPT`].
    ///
    pub keep_unconverted: bool,
}

/// Rule of class C or G.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassRule {
    /// Downsampling; `None` means do not downsample.
    pub downsample: Option<Downsample>,
    /// Filter of the rewritten images of the class (T7).
    pub encode: ClassEncode,
    /// Bit depth of the downsampled ones (1, 2, 4, 8); `None` is the bit depth of the source (T6).
    pub depth: Option<u8>,
    /// Recompression of lossless images (T8).
    pub recompress: Recompress,
}

/// Downsampling of class C or G (T2, T3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Downsample {
    /// Target resolution, ppi; > 0.
    pub target: f64,
    /// Threshold: downsample if f = ppi / `target` is not less than f32(threshold),
    /// non-strict.
    pub threshold: f64,
    pub kind: Kind,
}

/// Kind of downsampling of class C or G. The choice of a sample (1 bit, Indexed, colour key: T4)
/// is made by the engine itself, it is not in the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Subsample,
    Average,
    Bicubic,
}

/// Rule of class M: sample choice only (T4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonoRule {
    pub downsample: Option<MonoDownsample>,
    pub encode: MonoEncode,
}

/// Downsampling of class M.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonoDownsample {
    pub target: f64,
    pub threshold: f64,
}

/// Filter of class M (T7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonoEncode {
    /// CCITT G4 (`/K -1`).
    Ccitt,
    Flate,
    /// No filter.
    Plain,
}

/// Filter of class C or G (T7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassEncode {
    /// The gs AutoFilter rule: DCT with these parameters or Flate.
    Auto(Dct),
    Flate,
    Dct(Dct),
    /// No filter.
    Plain,
}

/// Recompression of images of the lossless class, 8 and 16 bits (T8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recompress {
    Off,
    /// To DCT with the `encode` parameters (if `encode` is `Dct`).
    Lossy,
    /// By the `Auto` rule: if it chose DCT, recompress; if it chose Flate, leave it alone.
    Auto,
}

/// Recompression of DCT without downsampling (T8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reencode {
    Off,
    /// DCT with `/SMask` or a colour key.
    Masked,
    All,
}

/// An image: an XObject by number or an inline image by the place of `BI` in the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    Object(ObjId),
    Inline { stream: ObjId, offset: u64 },
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::Object(id) => write!(f, "object {} {}", id.num, id.r#gen),
            Target::Inline { stream, offset } => write!(
                f,
                "inline: stream {} {}, place {offset}",
                stream.num, stream.r#gen
            ),
        }
    }
}

/// Why the image was left as it was.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// JPX without `/ColorSpace` whose codestream space is neither CMYK nor RGB (T9).
    Jpx,
    /// JPX with `SMaskInData` ≠ 0 (T9).
    SMaskInData,
    /// Damaged: decompression gave `repairs` or `not_ready`, or it did not open (T17). Also an
    /// inline image that is to change and whose bytes cannot be replaced as one span: `EI` not at
    /// its W·H bytes, or a boundary of the `/Contents` parts inside it; the second is valid (Table 31),
    /// so its text does not say "damaged". Nor does that of an inline image on a page whose shared
    /// content is not read again past the limit `image_work`.
    Damaged(String),
    /// Drawn on a page with an incomplete run (T1).
    IncompleteRun,
    /// In a form or annotation with `/OC` switched off (T1).
    HiddenLayer,
    /// The new data of an inline image contain an `EI` end (T10).
    FalseEi,
    /// A mask with `/Matte` under parents with different f, or a mask that cannot be rewritten
    /// (T5).
    Matte,
    /// In `ImagePlan::skip` (T16).
    Skip,
    /// The encoder does not take the image (CCITT wider than 32 767, etc.; P1, 'Result', (v)).
    Unfit(String),
    /// Not drawn by any reader: its `/SMask` or `/Mask` stream is a shape the standard forbids
    /// (Tables 143, 87, 5), counted as `unpainted`.
    NotDrawn,
}

impl Reason {
    /// An image the step cannot convert, refused without [`ImagePlan::keep_unconverted`] (D1
    /// `Jpx`, `SMaskInData`; D2 `Damaged`; D4 `FalseEi`, `Matte`, `IncompleteRun`). [`run`] gives
    /// such a reason only to an image the plan would change if it could be converted, or may
    /// change where its class or resolution is not known.
    pub fn refuses(&self) -> bool {
        matches!(
            self,
            Reason::Jpx
                | Reason::SMaskInData
                | Reason::Damaged(_)
                | Reason::FalseEi
                | Reason::Matte
                | Reason::IncompleteRun
        )
    }
}

/// The text of [`Reason::Damaged`] for an inline image with a boundary of the
/// `/Contents` parts inside it (before its `ID` or its `EI`): shown alone, since the image is not damaged.
pub(crate) const TWO_PARTS: &str = "inline image lies in two parts of /Contents";

/// The text of [`Reason::Damaged`] for an inline image of a page that is not read once more, since the
/// count of [`shared`] is spent: shown alone too.
pub(crate) const READ_AGAIN: &str =
    "inline image on a page whose shared content is read again past the limit (image_work)";

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Jpx => f.write_str("JPX whose codestream space is neither CMYK nor RGB"),
            Reason::SMaskInData => f.write_str("JPX with /SMaskInData"),
            Reason::Damaged(text) if [TWO_PARTS, READ_AGAIN].contains(&text.as_str()) => {
                f.write_str(text)
            }
            Reason::Damaged(text) => write!(f, "image data damaged: {text}"),
            Reason::IncompleteRun => f.write_str("drawn on a page with an incomplete run"),
            Reason::HiddenLayer => f.write_str("in a hidden layer"),
            Reason::FalseEi => f.write_str("new inline image data would hold EI"),
            Reason::Matte => {
                f.write_str("soft mask /Matte under parents of different scales, or not rewritable")
            }
            Reason::Skip => f.write_str("in the plan's skip list"),
            Reason::Unfit(text) => write!(f, "the encoder does not take it: {text}"),
            Reason::NotDrawn => f.write_str("not drawn: its mask is a forbidden shape"),
        }
    }
}

/// Count by class.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClassReport {
    pub downsampled: u64,
    /// Rewritten without downsampling (T8).
    pub reencoded: u64,
    /// Drawn and not rewritten: f is below the threshold, the class has no downsampling
    /// (`downsample: None`) and no recompression, or `Recompress::Auto` chose Flate (T8).
    pub below: u64,
    /// Not drawn (T13).
    pub unpainted: u64,
    /// `depth` not applied: Indexed, colour key (T6).
    pub depth_skipped: u64,
    /// Filter replaced with Flate: Indexed, colour key, DCT with another number of components (T7).
    pub flate_instead: u64,
}

/// Result of `run`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub color: ClassReport,
    pub gray: ClassReport,
    pub mono: ClassReport,
    /// Those left, with the reason, in ascending order. An image the step cannot convert and the
    /// plan would not change is not among them: it is in `below` or `unpainted`.
    pub kept: Vec<(Target, Reason)>,
    /// Those rewritten with a Flate filter instead of the requested one, with the reason (T7; P1,
    /// 'Result', (v)).
    pub replaced: Vec<(Target, Reason)>,
    /// Pairs 'parent and mask with `/Matte`' downsampled together (T5).
    pub matte_pairs: u64,
    /// Inline images rewritten (T10).
    pub inline: u64,
    /// JPX images that received `/ColorSpace` (T9).
    pub jpx_new_space: u64,
    /// The notes of the `/SMask` reading the render shares: the render's `pdf.content` texts
    /// at the mask, once each.
    pub notes: Vec<(Target, String)>,
    /// Objects freed that became unreachable (T18).
    pub freed_became: u64,
    /// Objects freed that were unreachable in the input (T18).
    pub freed_input: u64,
    /// Bytes of data of the rewritten images before and after.
    pub bytes_before: u64,
    pub bytes_after: u64,
}

/// Place of the error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A plan field (`color.downsample.target`, etc.).
    Plan(&'static str),
    Image(Target),
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Place::Plan(field) => write!(f, "plan: {field}"),
            Place::Image(target) => target.fmt(f),
        }
    }
}

/// Error of `run`: code, text, places.
#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub text: String,
    pub places: Vec<Place>,
}

impl Error {
    pub(crate) fn at(code: &'static str, text: impl Into<String>, place: Place) -> Error {
        Error {
            code,
            text: text.into(),
            places: vec![place],
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.text)?;
        for place in &self.places {
            write!(f, " ({place})")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

/// Limits of `run`; exceeding one gives `transform.limit`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Run of the pages by the interpreter.
    pub content: ifpdf_content::Limits,
    /// One image: data, codec output, codec and downsampling memory.
    pub image: ifpdf_image::Limits,
    /// Objects of the reachability walk (T18): 2^24. By a count of its own each, also: the elements
    /// of the optional content arrays read for the `/OC` of the annotations of the document; the
    /// values walked from its hidden annotations, its hidden forms and the pages whose run is
    /// incomplete; the drawings of its images, 8 for each matrix that is new for an image and, in a
    /// run over a list, 1 for each range of pages.
    pub reachable: usize,
    /// New data of the whole document before writing, in bytes: XObject edits, deferred parents
    /// with `/Matte` and inline images are held in memory until the transaction, and the colour
    /// space arrays copied into the new dictionaries; 2^32. Exceeding it gives `transform.limit`,
    /// the document is untouched.
    pub document: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            content: ifpdf_content::Limits::default(),
            image: ifpdf_image::Limits::default(),
            reachable: 1 << 24,
            document: 1 << 32,
        }
    }
}

/// Downsamples and recompresses the document images by the plan: a pass over the drawings (T1),
/// decisions and new bytes on `&Document` (all refusals before writing), writing by one
/// `edit_pages` transaction with release of the unreachable (T18). Without changes the document is
/// not touched.
///
/// # Examples
///
/// ```no_run
/// use std::collections::BTreeSet;
///
/// use ifpdf_downsample::{
///     ClassEncode, ClassRule, Downsample, ImagePlan, Kind, Limits, MonoEncode, MonoRule,
///     Recompress, Reencode,
/// };
/// use ifpdf_model::{Bytes, Document};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
/// // Colour and gray images at 1.5 times 150 ppi or above go to 150 ppi, bicubic, Flate.
/// let class = ClassRule {
///     downsample: Some(Downsample {
///         target: 150.0,
///         threshold: 1.5,
///         kind: Kind::Bicubic,
///     }),
///     encode: ClassEncode::Flate,
///     depth: None,
///     recompress: Recompress::Off,
/// };
/// let plan = ImagePlan {
///     color: class.clone(),
///     gray: class,
///     mono: MonoRule {
///         downsample: None,
///         encode: MonoEncode::Ccitt,
///     },
///     reencode_dct: Reencode::Off,
///     reencode_jpx: false,
///     skip: BTreeSet::new(),
///     keep_unconverted: false,
/// };
/// let report = ifpdf_downsample::run(&mut doc, &plan, &Limits::default())?;
/// println!("{} replaced, {} kept", report.replaced.len(), report.kept.len());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn run(doc: &mut Document, plan: &ImagePlan, limits: &Limits) -> Result<Report, Error> {
    run_with(doc, plan, &RunOptions::default(), limits).map(|run| run.report)
}

/// What [`run_with`] does otherwise than [`run`]; the default is [`run`].
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunOptions {
    /// The images to change, and nothing else; `None`: every image of the document, an empty list:
    /// none. Image XObjects are named by number ([`Selection::add_object`]), inline images by the
    /// span from `BI` to `EI` ([`Selection::add_operator`]). An image goes with its `/SMask` and
    /// `/Mask`, which need not be named. [`ImagePlan::skip`] wins over the list.
    pub only: Option<Selection>,
    /// Free only the objects that this run made unreachable; what no reference of the input reached
    /// stays, and [`Report::freed_input`] is 0. For an incremental update, which has entries only
    /// for objects "changed, replaced, or deleted" (ISO 32000-2, 7.5.6).
    pub keep_unreachable: bool,
}

/// Result of [`run_with`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunReport {
    /// With a list its counts and lists are of the items alone; an item left as shared is in none.
    pub report: Report,
    /// Each image of the list and each mask that such an image is drawn with, once, in ascending
    /// order; empty without a list.
    pub items: Vec<Item>,
}

/// One image of a list and what became of it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub target: Target,
    /// The pages that draw it (from 1), in ascending order; for a mask also those that draw an image
    /// with it, named or not.
    pub pages: Vec<usize>,
    pub outcome: Outcome,
}

/// What became of an image of a list.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Written anew.
    Changed,
    /// The plan asks nothing of it.
    Unchanged,
    /// No page draws it.
    NotPainted,
    /// Left, though the plan may change it: this object, which is not in the list, uses it too, or
    /// uses an image or a mask whose size has to stay the same as its own (`/Matte`, ISO 32000-2,
    /// Table 143). The number of the mask itself: a `Do` of its own draws it.
    Shared(ObjId),
    /// Left for a reason of its own.
    Left(Reason),
}

/// [`run`] with options: over a list of chosen images, and with the freeing kept to what the run
/// itself made unreachable.
///
/// An image that is not in the list is not opened, not counted and refuses nothing, so a damaged one
/// does not stop the change of another. The exception is an inline image of the list: where the
/// content of its page or form cannot be edited, for example because another inline image there has
/// no readable end, it is left as [`Reason::Damaged`], or the run fails without
/// [`ImagePlan::keep_unconverted`]. A mask changes with its image, unless an image outside the list
/// uses it too ([`Outcome::Shared`]). Each item has its outcome in [`RunReport::items`]; a
/// caller that wants them all although an image cannot be converted sets
/// [`ImagePlan::keep_unconverted`]. An item that is not there or is no image is
/// [`codes::IMAGE_PLAN`], and nothing is changed. An empty list changes and frees nothing.
///
/// Beside the images: a stream whose inline image is rewritten also sets `/LastModified` of its page
/// or form where that has `/PieceInfo`, and `/ModDate` of `/Info` where the catalog has
/// `/PieceInfo`.
///
/// # Examples
///
/// Image 12 and the first inline image of page 1:
///
/// ```no_run
/// use ifpdf_content::edit::{OpTarget, operators};
/// use ifpdf_downsample::{ImagePlan, Limits, Outcome, RunOptions, Selection, run_with};
/// use ifpdf_model::{Document, ObjId};
///
/// fn two_images(doc: &mut Document, plan: &ImagePlan) -> Result<(), Box<dyn std::error::Error>> {
///     let mut list = Selection::default();
///     list.add_object(ObjId::new(12, 0));
///     let page = doc.page(1).ok_or("no page 1")??;
///     let records = operators(doc, OpTarget::Page(&page))?;
///     if let Some(image) = records.iter().find(|record| record.inline.is_some()) {
///         list.add_operator(image.span);
///     }
///     let mut options = RunOptions::default();
///     options.only = Some(list);
///     options.keep_unreachable = true;
///     let run = run_with(doc, plan, &options, &Limits::default())?;
///     for item in &run.items {
///         match &item.outcome {
///             Outcome::Changed => println!("{}: changed, pages {:?}", item.target, item.pages),
///             Outcome::Shared(by) => println!("{}: object {} uses it too", item.target, by.num),
///             other => println!("{}: {other:?}", item.target),
///         }
///     }
///     Ok(())
/// }
/// ```
pub fn run_with(
    doc: &mut Document,
    plan: &ImagePlan,
    options: &RunOptions,
    limits: &Limits,
) -> Result<RunReport, Error> {
    plan.validate()?;
    let only = options.only.as_ref();
    let mut report = Report::default();
    if only.is_some_and(|list| *list == Selection::default()) {
        return Ok(RunReport {
            report,
            items: Vec::new(),
        });
    }
    let scan = scan::scan(doc, limits, only.is_some())?;
    let reads = reads::Reads::default();
    let chosen = only
        .map(|list| Chosen::new(doc, plan, limits, &scan, list, &reads))
        .transpose()?;
    let decided = decide::decide(
        doc,
        plan,
        limits,
        &scan,
        chosen.as_ref(),
        &reads,
        &mut report,
    )?;
    if !plan.keep_unconverted
        && let Some(error) = unconverted(&report)
    {
        return Err(error);
    }
    let items = match &chosen {
        Some(chosen) => chosen.items(doc, plan, limits, &scan, &decided, &reads, &report)?,
        None => Vec::new(),
    };
    write::write(
        doc,
        decided.changes,
        decided.inline,
        options.keep_unreachable,
        limits.reachable,
        &mut report,
    )?;
    Ok(RunReport { report, items })
}

/// The refusal of the images the step cannot convert: the distinct D1, D2 and D4 reasons of
/// `report.kept`, the images as places; `None` when there is none.
fn unconverted(report: &Report) -> Option<Error> {
    let mut reasons: Vec<String> = Vec::new();
    let mut places = Vec::new();
    for (target, reason) in report.kept.iter().filter(|(_, r)| r.refuses()) {
        let text = reason.to_string();
        if !reasons.contains(&text) {
            reasons.push(text);
        }
        places.push(Place::Image(*target));
    }
    (!places.is_empty()).then(|| Error {
        code: codes::IMAGE_KEPT,
        text: format!(
            "images that downsampling cannot convert: {}",
            reasons.join("; ")
        ),
        places,
    })
}
