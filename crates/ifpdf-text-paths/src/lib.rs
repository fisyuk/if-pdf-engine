//! Text to curves: text-showing operations become glyph outlines, one form XObject per glyph, each
//! occurrence a reference to it (principle 3); fonts that become unneeded, and everything
//! unreachable, are released in the same transaction (decision 2026-12-03). Only the text objects
//! and fonts change; the rest is kept byte for byte.
//!
//!
//! - Hidden text is converted like the rest: the run takes every layer as on, the marks of the
//!   layers stay in the stream, so a layer that is off goes on hiding the outlines.
//! - A stroke in a Type 3 `d1` glyph takes the nonstroking colour of the show (ISO 32000-2, Table
//!   111).
//! - Under transparency one object is one group (9.3.8, 11.7.4.4): the glyphs of a text object that
//!   overlap at `TK` true, the paints of a Type 3 glyph, the two paints of a glyph with outline
//!   points become a form with a knockout transparency group, called in the state of the show. What
//!   one call cannot give (glyphs that differ in state, a stroke with `ca` unlike `CA`, a glyph that
//!   sets transparency itself) is refused, [`codes::NOT_READY`].
//! - At `TK` false the paints of a Type 3 `d0` glyph become such a group in an opaque show too, where
//!   the glyph is transparent itself in what prints of it: a paint in a layer that is off for printing
//!   brings no group; under overprint alone they stay one by one, with a warning,
//!   [`codes::KNOCKOUT`].
//! - Text under a matrix without an inverse draws nothing and is not written.
//! - The `/Font` of an ExtGState (Table 57) goes with the fonts; its other keys stay.
//! - A repair inside a text object refuses, [`codes::REPAIR`], unless it changes no text operator
//!   ([`ifpdf_content::keeps_text`]).
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, SaveOptions};
//! use ifpdf_text_paths::{Invisible, Limits, TextPaths, Unembedded};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let mut doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
//! let plan = TextPaths {
//!     invisible: Some(Invisible::Drop),
//!     unembedded: Some(Unembedded::Substitute),
//!     modified: None,
//! };
//! let report = ifpdf_text_paths::run(&mut doc, &plan, &Limits::default())?;
//! println!("{} text objects", report.text_objects);
//! let saved = doc.save(&SaveOptions::default())?;
//! std::fs::write("output.pdf", &*saved.bytes)?;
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

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use ifpdf_model::{Document, ObjId, Warning};

pub use ifpdf_content::edit::Selection;

/// What to do with text. Fields without a default (decision 2026-12-02): `None` where a
/// choice is needed gives a refusal with its own code.
#[derive(Clone, Debug, Default)]
pub struct TextPaths {
    /// Text of mode 3 (§9.3.6).
    pub invisible: Option<Invisible>,
    /// Text of a font that is not embedded.
    pub unembedded: Option<Unembedded>,
    /// Edit date by §7.9.4 from the ticket (`EditOptions::modified`).
    pub modified: Option<Vec<u8>>,
}

/// Invisible text: removed, the position of the following glyphs follows the standard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invisible {
    Drop,
}

/// Font that is not embedded, or whose embedded program is not read: the outlines of the substitute
/// with which the renderer draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unembedded {
    Substitute,
}

/// Codes of errors and warnings (R1).
pub mod codes {
    pub const NOT_READY: &str = "transform.text_not_ready";
    pub const INVISIBLE: &str = "transform.text_invisible";
    pub const UNEMBEDDED: &str = "transform.text_unembedded";
    pub const FONT: &str = "transform.text_font";
    pub const POSITION: &str = "transform.text_position";
    pub const CONTEXT: &str = "transform.text_context";
    pub const REPAIR: &str = "transform.text_repair";
    pub const LIMIT: &str = "transform.limit";
    /// A warning: at `TK` false the paints of a `d0` glyph are written one by one under overprint.
    pub const KNOCKOUT: &str = "transform.text_knockout";
    pub const SUBSTITUTED: &str = "transform.text_substituted";
    pub const KEPT: &str = "transform.text_kept";
    pub const FONTS_REMAIN: &str = "transform.text_fonts_remain";
    /// A list ([`crate::RunOptions::only`]) that names what is no text-showing operator.
    pub const PLAN: &str = "transform.text_plan";
}

/// Place of a refusal: page (from 1), stream, offset in the decompressed stream, operator.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub page: usize,
    pub stream: Option<ObjId>,
    pub offset: Option<u64>,
    pub operator: Option<String>,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "page {}", self.page)?;
        if let Some(id) = self.stream {
            write!(f, ", stream {} {}", id.num, id.r#gen)?;
        }
        if let Some(offset) = self.offset {
            write!(f, ", place {offset}")?;
        }
        if let Some(op) = &self.operator {
            write!(f, ", operator {op}")?;
        }
        Ok(())
    }
}

/// Conversion error: code (`&'static str`), text, places. The document is unchanged.
#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub text: String,
    pub places: Vec<Place>,
}

impl Error {
    pub(crate) fn new(code: &'static str, text: impl Into<String>) -> Error {
        Error {
            code,
            text: text.into(),
            places: Vec::new(),
        }
    }

    pub(crate) fn at(code: &'static str, text: impl Into<String>, place: Place) -> Error {
        Error {
            code,
            text: text.into(),
            places: vec![place],
        }
    }

    pub(crate) fn limit(what: &str, limit: u64) -> Error {
        Error::new(codes::LIMIT, format!("limit {what}: {limit}"))
    }

    /// Model or interpreter error: a limit is `transform.limit`, anything else is
    /// `transform.text_not_ready` with the text of the model.
    pub(crate) fn model(e: &ifpdf_model::Error) -> Error {
        let code = if e.kind == ifpdf_model::ErrorKind::Limit {
            codes::LIMIT
        } else {
            codes::NOT_READY
        };
        Error::new(code, e.to_string())
    }
}

/// At most this many places in the error text.
const SHOWN_PLACES: usize = 8;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.text)?;
        for (i, place) in self.places.iter().take(SHOWN_PLACES).enumerate() {
            write!(f, "{}{place}", if i == 0 { " (" } else { "; " })?;
        }
        if self.places.len() > SHOWN_PLACES {
            write!(f, "; {} more", self.places.len() - SHOWN_PLACES)?;
        }
        if !self.places.is_empty() {
            write!(f, ")")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

/// Result of the conversion (R1).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub text_objects: u64,
    pub shows: u64,
    /// Glyphs by font kind (`Type1`, `TrueType`, `CFF`, `Type3`, `Type0` with a program)
    /// and by `Tr` mode.
    pub glyphs: BTreeMap<(String, u8), u64>,
    /// Removed glyphs of mode 3.
    pub dropped: u64,
    /// Glyphs under a degenerate CTM or with a degenerate glyph matrix (degenerate `Tm`): filled or
    /// stroked, they draw nothing, and nothing is written in their place.
    pub degenerate: u64,
    pub forms: u64,
    pub in_place: u64,
    pub clips: u64,
    /// Transparency groups written for glyphs that knock out one another or for the two paints of a
    /// glyph with points, over all calls of their places.
    pub knockout_groups: u64,
    pub freed: u64,
    pub freed_bytes: u64,
    /// Objects reached by the 'after' walk (R7).
    pub reachable: u64,
    /// Remaining fonts: name (`/BaseFont`) and reason.
    pub fonts_remain: Vec<(String, &'static str)>,
    /// Kinds of annotations with text that the interpreter does not run.
    pub kept_appearances: u64,
    pub warnings: Vec<Warning>,
}

/// Limits of the conversion (R1); exceeding one gives `transform.limit`.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub content: ifpdf_content::Limits,
    pub fonts: ifpdf_font::Limits,
    /// Glyph forms: 2^20.
    pub forms: usize,
    /// Segments and points (`Outline::points`) of all outlines, over the glyph outlines: 2^24.
    pub segments: usize,
    /// Bytes of new streams and replacements, and by themselves those decoded of streams that no page
    /// runs: 1 GiB. Past it for such streams their fonts stay.
    pub bytes: usize,
    /// Bytes of collection memory (estimate): 1 GiB. The names of the pages that the forms avoid, the
    /// direct resources of Type 3 fonts and, for each stream, the pages that run it are in it too.
    pub memory: usize,
    /// Objects of the walk of holders over the input, before the transaction: 2^24.
    pub holders: usize,
    /// Objects of the 'after' walk, inside the transaction: 2^24.
    pub reachable: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            content: ifpdf_content::Limits::default(),
            fonts: ifpdf_font::Limits::default(),
            forms: 1 << 20,
            segments: 1 << 24,
            bytes: 1 << 30,
            memory: 1 << 30,
            holders: 1 << 24,
            reachable: 1 << 24,
        }
    }
}

mod collect;
mod seen;
mod write;

/// How the pages are run: as they print.
pub(crate) fn content_options(limits: &Limits) -> ifpdf_content::Options {
    ifpdf_content::Options {
        limits: limits.content,
        annotations: ifpdf_model::AnnotationChoice::Print,
        ..ifpdf_content::Options::default()
    }
}

/// The stream `id` has a show or `Tf` (a holder with text, R7). A stream that cannot be read counts
/// as with text, and so does one past what `reading` has left: its fonts stay (a refusal, not half).
pub(crate) fn shows_text(reading: &mut ifpdf_content::edit::Reading<'_>, id: ObjId) -> bool {
    use ifpdf_content::edit::{OpTarget, each_operator_within};
    let mut found = false;
    let read = each_operator_within(OpTarget::Stream(id), reading, &mut |o| {
        found = matches!(o.name.as_slice(), b"Tj" | b"TJ" | b"'" | b"\"" | b"Tf");
        !found
    });
    found || read.is_err()
}

/// Converts all text of the document to curves (R1): preparation works on `&Document`, writing is
/// one `edit_pages` transaction; on an error the document is unchanged.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document};
/// use ifpdf_text_paths::{Invisible, Limits, TextPaths, Unembedded};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
/// let plan = TextPaths {
///     invisible: Some(Invisible::Drop),
///     unembedded: Some(Unembedded::Substitute),
///     modified: None,
/// };
/// let report = ifpdf_text_paths::run(&mut doc, &plan, &Limits::default())?;
/// println!("{} invisible glyphs removed", report.dropped);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn run(doc: &mut Document, plan: &TextPaths, limits: &Limits) -> Result<Report, Error> {
    run_with(doc, plan, &RunOptions::default(), limits).map(|run| run.report)
}

/// What [`run_with`] does otherwise than [`run`]; the default is [`run`].
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunOptions {
    /// The text-showing operators that turn, by the object of their stream and their offset in it;
    /// `None` is all text. An object in the list, or an operator that is not `Tj`, `TJ`, `'` or `"`, is
    /// the error [`codes::PLAN`].
    pub only: Option<Selection>,
    /// Free only the objects that this run made unreachable; what no reference of the input reached
    /// stays. For an incremental update, which has entries only for objects "changed, replaced, or
    /// deleted" (ISO 32000-2, 7.5.6).
    pub keep_unreachable: bool,
}

/// Result of [`run_with`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct RunReport {
    /// With a list the counts are those of the items that changed. A warning of a font,
    /// [`codes::SUBSTITUTED`] or [`codes::KNOCKOUT`], comes where the font is met: it may be the font of
    /// an item that is left in the end.
    pub report: Report,
    /// What was done with each operator of the list, by stream and offset; empty without a list.
    pub items: Vec<Item>,
}

/// An operator of the list.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub stream: ObjId,
    pub offset: u64,
    /// The pages it runs on, from 1, ascending.
    pub pages: Vec<usize>,
    pub outcome: Outcome,
}

/// What was done with an operator: one for all pages and all callers of its stream.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Its text is paths now.
    Changed,
    /// It draws nothing and keeps its bytes.
    Unchanged,
    /// No page runs it as it prints.
    NotPainted,
    /// It keeps its bytes, for the reason of the error `code` with the text `text`.
    /// Items with one reason share its text.
    Left { code: &'static str, text: Arc<str> },
}

/// [`run`] with options: of the text a list names alone, with the freeing kept to what the run itself
/// made unreachable.
///
/// A list holds for the document as it is at the call: the offsets are those of its decoded streams,
/// and a run that writes a stream moves them. For a second run, name the operators anew.
///
/// With a list the text that is not named keeps its place, its order in the painting and its fonts, and
/// what it has that [`run`] refuses ends no run: an item that cannot turn is [`Outcome::Left`] with its
/// code. A text object whose shows are all named and turn is written as [`run`] writes it, but that its
/// `Tf` stay; any other is split at the show. No font leaves the document. If no item changes, the
/// document is as before.
///
/// A stream that is rewritten also sets `/LastModified` of its page or form where that has
/// `/PieceInfo`, and `/ModDate` of `/Info` where the catalog has `/PieceInfo`, to
/// [`TextPaths::modified`].
///
/// # Examples
///
/// The text below 6 pt turns, by the spans that a pass of the interpreter gives:
///
/// ```no_run
/// use std::sync::Arc;
///
/// use ifpdf_content::{Flow, Font, Interpreter, Omitted, Options, Paint, PaintKind, Sink};
/// use ifpdf_font::{Fonts, Library};
/// use ifpdf_model::{Bytes, Document};
/// use ifpdf_text_paths::{Limits, Outcome, RunOptions, Selection, TextPaths, run_with};
///
/// struct Small<'d, 'l> {
///     fonts: Fonts<'d, 'l>,
///     list: Selection,
/// }
///
/// impl Sink for Small<'_, '_> {
///     fn omitted(&mut self, _: Omitted) {}
///
///     fn paint(&mut self, paint: &Paint<'_>) -> Flow {
///         if let PaintKind::Text { glyphs, .. } = &paint.kind {
///             let size = |m: &[f64; 6]| m[2].hypot(m[3]);
///             let small = glyphs
///                 .iter()
///                 .filter_map(|glyph| glyph.matrix)
///                 .any(|m| size(&m.exact) < 6.0);
///             if let (true, Some(span)) = (small, paint.spans.first()) {
///                 self.list.add_operator(*span);
///             }
///         }
///         Flow::Continue
///     }
///
///     fn width(&mut self, font: &Arc<Font>, code: u32, _: bool) -> Option<f64> {
///         self.fonts.metrics(font, code).ok().map(|metrics| metrics.advance)
///     }
/// }
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default())?;
/// let limits = Limits::default();
/// let library = Library::new(&limits.fonts.freetype)?;
/// let mut small = Small {
///     fonts: Fonts::new(&doc, &library, &limits.fonts)?,
///     list: Selection::default(),
/// };
/// let interpreter = Interpreter::new(&doc, Options::default())?.value;
/// for page in (1..=doc.page_count()).filter_map(|number| doc.page(number)) {
///     interpreter.run(&page?, &mut small)?;
/// }
///
/// let mut options = RunOptions::default();
/// options.only = Some(small.list);
/// let run = run_with(&mut doc, &TextPaths::default(), &options, &limits)?;
/// for item in &run.items {
///     if let Outcome::Left { code, text } = &item.outcome {
///         println!("{} at {} stays: {code}, {text}", item.stream, item.offset);
///     }
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn run_with(
    doc: &mut Document,
    plan: &TextPaths,
    options: &RunOptions,
    limits: &Limits,
) -> Result<RunReport, Error> {
    let mut report = Report::default();
    let mut collected = collect::Collected::default();
    if let Some(list) = &options.only {
        if *list == Selection::default() {
            return Ok(RunReport {
                report,
                items: Vec::new(),
            });
        }
        let (chosen, bytes) = collect::chosen::Chosen::new(list);
        collected.charge(bytes, limits)?;
        collected.chosen = Some(chosen);
    }
    let library = ifpdf_font::Library::new(&limits.fonts.freetype)
        .map_err(|e| Error::new(codes::LIMIT, e.to_string()))?;
    {
        let doc: &Document = doc;
        // Every layer is on: hidden text is converted like the rest, its marks stay in the stream.
        let interpreter = ifpdf_content::Interpreter::with_layers(
            doc,
            doc.layers_ignored(),
            content_options(limits),
        );
        for number in 1..=doc.page_count() {
            let Some(page) = doc.page(number) else {
                continue;
            };
            let page = match (page, collected.chosen.as_mut()) {
                (Ok(page), None) => page,
                (Ok(page), Some(chosen)) => {
                    let parts = page.contents().map(|read| read.value).unwrap_or_default();
                    let parts = parts
                        .iter()
                        .map(|part| part.id().unwrap_or_else(|| part.holder()));
                    let held = chosen.begin(number, parts.collect());
                    collected.memory = collected.memory.saturating_sub(held);
                    page
                }
                (Err(e), None) => return Err(Error::model(&e)),
                (Err(e), Some(chosen)) => {
                    let bytes = chosen.leave_every(&Error::model(&e));
                    collected.charge(bytes, limits)?;
                    continue;
                }
            };
            let fonts = ifpdf_font::Fonts::new(doc, &library, &limits.fonts)
                .map_err(|e| Error::new(codes::FONT, e.to_string()))?;
            let mut pass = collect::Pass::new(
                doc,
                fonts,
                plan,
                limits,
                number,
                &mut collected,
                &mut report,
            );
            let outcome = interpreter.run(&page, &mut pass);
            if let Some(e) = pass.error.take() {
                return Err(e);
            }
            let outcome = match (outcome, pass.out.chosen.as_mut()) {
                (Ok(outcome), _) => outcome,
                (Err(e), None) => return Err(Error::model(&e)),
                (Err(e), Some(chosen)) => {
                    let bytes = chosen.failed(doc, &page, &Error::model(&e), limits.reachable)?;
                    collected.charge(bytes, limits)?;
                    continue;
                }
            };
            // Interpreter repair inside a text object (principle 7): the place is known, inside
            // BT…ET; unknown, with text on the page, is also a refusal.
            for w in &outcome.repairs {
                // A name taken from the resources of the calling stream, as gs does, is converted as
                // before. So is text in a font with a repaired CMap and a page with a note that
                // changes no text operator; every other repair inside a text object still refuses.
                //
                if ifpdf_content::caller_resources(w)
                    || ifpdf_content::cmap::repaired(w)
                    || ifpdf_content::keeps_text(w)
                {
                    continue;
                }
                if let Some(chosen) = pass.out.chosen.as_mut() {
                    let bytes = chosen.repaired(w);
                    pass.out.charge(bytes, limits)?;
                    continue;
                }
                let inside = match (w.object, w.offset) {
                    (Some(id), Some(at)) => pass
                        .objects
                        .iter()
                        .any(|(s, from, to)| *s == id && (*from..*to).contains(&(at as u64))),
                    _ => !pass.objects.is_empty(),
                };
                if inside {
                    return Err(Error::at(
                        codes::REPAIR,
                        format!("repair inside a text object: {}", w.text),
                        Place {
                            page: number,
                            stream: w.object,
                            offset: w.offset.map(|o| o as u64),
                            operator: None,
                        },
                    ));
                }
            }
        }
    }
    if let (Some(list), Some(mut chosen)) = (&options.only, collected.chosen.take()) {
        chosen.check(doc, list)?;
        let bytes = chosen.settle(&collected.forms, &mut collected.compared)?;
        collected.charge(bytes, limits)?;
        write::commit_chosen(
            doc,
            &mut collected,
            &mut chosen,
            plan.modified.clone(),
            options.keep_unreachable,
            limits,
            &mut report,
        )?;
        let items = chosen.finish(&mut report);
        return Ok(RunReport { report, items });
    }
    // A translation without changes does not touch the document (T7).
    if collected.sites.is_empty() {
        return Ok(RunReport {
            report,
            items: Vec::new(),
        });
    }
    write::commit(
        doc,
        &collected,
        plan.modified.clone(),
        options.keep_unreachable,
        limits,
        &mut report,
    )?;
    Ok(RunReport {
        report,
        items: Vec::new(),
    })
}
