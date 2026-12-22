//! Text to curves (brief S1-55): text-showing operations become glyph outlines, one form
//! XObject per glyph, each occurrence a reference to it (principle 3); fonts that become unneeded,
//! and everything
//! unreachable, are released in the same transaction (decision 2026-12-03). Only the
//! text objects and fonts change; the rest is kept byte for byte.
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

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ifpdf_model::{Document, ObjId, Warning};

/// What to do with text (brief S1-55, R1). Fields without a default (decision 2026-12-02):
/// `None` where a choice is needed gives a refusal with its own code.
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

/// Font that is not embedded: the outlines of the substitute with which the renderer draws it.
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
    pub const SUBSTITUTED: &str = "transform.text_substituted";
    pub const KEPT: &str = "transform.text_kept";
    pub const FONTS_REMAIN: &str = "transform.text_fonts_remain";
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
    /// Glyphs of hidden optional content (counted in `glyphs` too).
    pub hidden_glyphs: u64,
    /// Removed glyphs of mode 3.
    pub dropped: u64,
    /// Glyphs under a degenerate CTM or with a degenerate glyph matrix (degenerate `Tm`):
    /// they draw nothing, and nothing is written in their place.
    pub degenerate: u64,
    pub forms: u64,
    pub in_place: u64,
    pub clips: u64,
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
    /// Bytes of new streams and replacements: 1 GiB.
    pub bytes: usize,
    /// Bytes of collection memory (estimate): 1 GiB.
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
mod write;

/// The stream `id` has a show or `Tf` (a holder with text, R7). A stream that cannot be read counts
/// as with text: its fonts stay (a refusal, not half).
pub(crate) fn shows_text(doc: &Document, id: ObjId) -> bool {
    match ifpdf_content::edit::operators(doc, ifpdf_content::edit::OpTarget::Stream(id)) {
        Ok(ops) => ops
            .iter()
            .any(|o| matches!(o.name.as_slice(), b"Tj" | b"TJ" | b"'" | b"\"" | b"Tf")),
        Err(_) => true,
    }
}

/// The form `id` or the forms of its `/Resources /XObject` (in depth) have a show or `Tf`: a hidden
/// form with text (T16). The walk is without recursion, at most `limit` streams.
pub(crate) fn shows_text_deep(doc: &Document, id: ObjId, limit: usize) -> Result<bool, Error> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![id];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > limit {
            return Err(Error::limit("holders", limit as u64));
        }
        if shows_text(doc, id) {
            return Ok(true);
        }
        let Ok(Some(p)) = doc.get(id) else {
            continue;
        };
        let ifpdf_model::Body::Stream(s) = &p.body else {
            continue;
        };
        let Some(x) = s
            .dict
            .get(b"Resources")
            .and_then(|r| write::get_dict(doc, r))
            .and_then(|r| r.get(b"XObject").and_then(|x| write::get_dict(doc, x)))
        else {
            continue;
        };
        for (_, v) in x.iter() {
            if let Some(r) = v.as_ref_id()
                && let Ok(Some(p)) = doc.get(r)
                && let ifpdf_model::Body::Stream(f) = &p.body
                && f.dict
                    .get(b"Subtype")
                    .and_then(ifpdf_model::Object::as_name)
                    == Some(b"Form")
            {
                stack.push(r);
            }
        }
    }
    Ok(false)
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
    let mut report = Report::default();
    let mut collected = collect::Collected::default();
    let library = ifpdf_font::Library::new(&limits.fonts.freetype)
        .map_err(|e| Error::new(codes::LIMIT, e.to_string()))?;
    {
        let doc: &Document = doc;
        let options = ifpdf_content::Options {
            limits: limits.content,
            annotations: true,
            ..ifpdf_content::Options::default()
        };
        let interpreter = ifpdf_content::Interpreter::new(doc, options)
            .map_err(|e| Error::model(&e))?
            .value;
        for number in 1..=doc.page_count() {
            let Some(page) = doc.page(number) else {
                continue;
            };
            let page = page.map_err(|e| Error::model(&e))?;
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
            let outcome = outcome.map_err(|e| Error::model(&e))?;
            // Interpreter repair inside a text object (principle 7): the place is known, inside
            // BT…ET; unknown, with text on the page, is also a refusal.
            for w in &outcome.repairs {
                // K15 (brief S1-102, D3, the coordinator's ruling on Q1): a name taken from the
                // resources of the calling stream, as gs does, is converted as before. So is text in
                // a font with a repaired CMap (S1-296 P2); every other repair inside a text object
                // still refuses.
                if ifpdf_content::caller_resources(w) || ifpdf_content::cmap::repaired(w) {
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
    // A translation without changes does not touch the document (T7).
    if collected.sites.is_empty() {
        return Ok(report);
    }
    write::commit(doc, &collected, plan.modified.clone(), limits, &mut report)?;
    Ok(report)
}
