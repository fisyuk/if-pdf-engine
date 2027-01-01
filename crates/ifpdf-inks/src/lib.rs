//! The ink manager of native PDF: the list of inks and the replacement of a spot ink by process
//! inks (`convert`, R9–R14). The order: [`plan()`] reads the document and changes nothing: the
//! census of the name places (R3), the selection of the ticket's inks (R4), the conversion edits;
//! [`apply()`] makes the edits in one `Document::edit_pages` transaction (R8, R12): the
//! `/ColorSpace` entries of the resources in place and the stream edits; an error or a panic inside
//! rolls back and the document stays as it was. [`equivalent`] is the evaluator of the equivalent
//! of an ink definition for `ifpdf_info` (the `Equivalent` hook, R2). The walk over the name places
//! ([`walk`]) and the edit of a value by a path ([`apply::update`]) are open to the caller.
//!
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

// `apply`, `plan`, `walk` — open to the caller: it makes its own edits of ink name
// places by a walk and the engine edit.
pub mod apply;
mod convert;
mod equivalent;
pub mod function;
pub mod plan;
pub mod walk;

use std::borrow::Cow;

use ifpdf_model::ObjId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use apply::{apply, apply_untouched, write};
#[doc(hidden)]
pub use convert::Census;
pub use equivalent::{equivalent, extent, sample, white};
pub use plan::{
    Alternates, Compose, DefinitionKey, Destination, Filter, Output, Place, Plan, Replaced, check,
    definition_key, plan, plan_composed, plan_to, plan_with, space_key, tint_key,
};

/// The ticket of the ink manager (R4). All fields are optional; an empty ticket changes nothing.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    /// The replacement of spot inks by process inks (R9–R14).
    #[serde(default)]
    pub convert: Option<Convert>,
}

/// The replacement of spot inks by process inks (R9–R14): 'as a device without this ink'.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Convert {
    /// The inks: `*` alone is every ink; any other string is one ink name (`#xx` is a byte, `#2a`
    /// a literal `*`). A `*` inside a name is refused; a name the document lacks selects nothing;
    /// a process name, `All` or `None` is refused.
    #[serde(default)]
    pub inks: Vec<String>,
    /// Painting under overprint whose channel of the conversion trace is zero (in the input it
    /// erases the plate of its own ink and leaves the others; after the conversion there is no
    /// exact equivalent): `keep` (the default) — the zero does not paint, `erase` erases the
    /// channel for all objects, `erase_vector` erases only for the vector paintings with a
    /// constant colour (outline, text, stencil mask). Indexed and a pattern, and at `/OPM` ≠ 1 a
    /// vector too, erase at any value. The count of such paintings by kinds is the warning
    /// `inks.convert_overprint_zero` (an image is in the count if a zero sample is possible by its
    /// colour table).
    ///
    #[serde(default)]
    pub overprint_zero: OverprintZero,
}

/// The zero of the trace under overprint. The conversion trace is the process channels that the
/// inks of the space go to (over all spaces of the document where they are named) and the process
/// inks named in it. The named process inks are always painted, with a zero too (the input paints
/// them explicitly); a painting by Indexed or a pattern, and at `/OPM` ≠ 1 by a vector, is the
/// DeviceN of the trace, and the zero erases the channel at any value (otherwise the space would
/// have to change for every painting).
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OverprintZero {
    /// The zero of the trace paints nothing: what was under the object stays (the window in the
    /// spot ink disappears, the process background is intact). An image and a shading are the
    /// DeviceN of the channels that are not zero somewhere in the object. A reservation: a painting
    /// by a DeviceN with a named process ink whose named one is zero under `/OPM 1` converts the
    /// space to the DeviceN of the whole trace, and its zeros erase as with `erase` (the set of
    /// inks is chosen when the space is written, not when painting). The default.
    ///
    #[default]
    Keep,
    /// The zero of the trace erases the channel for all objects: vector, image, shading, pattern,
    /// as the DeviceN of the whole trace (the window in the spot ink stays, the process background
    /// under the object is erased in the channels of the trace).
    Erase,
    /// As `erase` for the vector paintings with a constant colour (outline, text, stencil mask), as
    /// `keep` for images and shadings.
    EraseVector,
}

/// A warning: the code `inks.*`, `edit.*`, the text and the object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// The object the warning is about; for the warnings of a conversion, `None`. In the data of an operation the object is named in the text.
    pub object: Option<ObjId>,
    pub code: &'static str,
    pub text: String,
}

/// An error: the code (`ticket.invalid`, `inks.*`, the core codes `pdf.*`, `edit.*`), the text and
/// the object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: Cow<'static, str>,
    pub text: String,
    pub object: Option<ObjId>,
}

impl Error {
    pub(crate) fn new(code: &'static str, text: impl Into<String>) -> Error {
        Error {
            code: Cow::Borrowed(code),
            text: text.into(),
            object: None,
        }
    }

    pub(crate) fn at(mut self, object: ObjId) -> Error {
        self.object = Some(object);
        self
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.text)
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_model::Error> for Error {
    fn from(error: ifpdf_model::Error) -> Error {
        Error {
            code: Cow::Borrowed(error.code()),
            text: error.message.clone(),
            object: error.object,
        }
    }
}

/// The edit limits that the caller sets ([`plan_with`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The estimate of the memory of the stream edits per document, in bytes: the colour edits, the
    /// places without an edit, the places of `Do`/`sh`/`BI` calls and the places collected by the
    /// interpreter, for the whole document at once (the part is atomic); with the Type 3 glyphs
    /// taken in, the keys of the overprint pass and of direct shadings, and the copies of base
    /// colour spaces for converted Indexed and pattern spaces and images. 256 MiB is about 1.6·10⁶
    /// colour edits or 2.4·10⁶ call places. Above it, `pdf.limit` before the growth.
    ///
    pub edit_memory: usize,
    /// The repeated decompression of the streams that the edit passes more than once (a shared part
    /// of the `/Contents` of several pages, a glyph of several fonts), in bytes decompressed above
    /// the first pass, shared per document. The repeated parts of `/Contents`, counted at 64 bytes
    /// each, stay within the same bound, so that empty ones count too. Above it, `pdf.limit` before
    /// the pass. 1 GiB is, for example, a shared part of 1 MiB on 1,024 pages.
    ///
    pub repeat_decoded: usize,
    /// The work of reading the pages for one conversion, in the quantities of
    /// [`ifpdf_content::Spent`]: each ceiling is on the sum over all page runs. The conversion runs
    /// the interpreter over every page once or twice, and up to four times where it starts again
    /// without the colour step. `items` also counts the elements of the `/Annots` and `/Contents`
    /// arrays that a page names by a reference. Above a ceiling, `pdf.limit` after the page that
    /// passed it. The ink list read at the start of the same call has its own ceilings of the same
    /// kind, [`ifpdf_info::Limits::ceiling`].
    pub page_work: ifpdf_info::Work,
    /// The census of overprint (item 10; `examples/overprint.rs`): the overprint pass for every
    /// document with a conversion, the result is [`Plan::overprint_census`].
    #[doc(hidden)]
    pub overprint_census: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            edit_memory: 256 << 20,
            repeat_decoded: 1 << 30,
            // Numbers, not multiples of the page limits: a unit test holds them against
            // those.
            page_work: ifpdf_info::Work {
                operators: 1 << 32,
                bytes: 1 << 36,
                work: 1 << 35,
                decoded: 1 << 36,
                items: 1 << 29,
                glyphs: 1 << 30,
            },
            overprint_census: false,
        }
    }
}

/// The result of [`apply()`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// The warnings of the plan and of the edit (`edit.piece_info`).
    pub warnings: Vec<Warning>,
    /// The objects that the edit rewrote or added, the resource entries and the streams among
    /// them. A page or a form of which only `/LastModified` changed is not in the list.
    pub objects: Vec<ObjId>,
    /// The pages and forms that need `/LastModified`, for [`apply_untouched`]; for [`apply()`] it
    /// is empty (it sets the date itself).
    pub touched: Touched,
}

/// The pages (numbers from 1) and forms that need `/LastModified`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Touched {
    pub pages: Vec<usize>,
    pub forms: Vec<ObjId>,
}

#[cfg(test)]
mod tests {
    /// A file of one page is not refused by `page_work`: the page runs up to four times, each within
    /// the limits of a page; in `items` with two arrays of the parser's largest length behind
    /// references. Catches a page limit raised later.
    #[test]
    fn page_work_holds_four_runs_of_any_page() {
        let page = ifpdf_content::Limits::default();
        let arrays = 2 * ifpdf_model::Limits::default().items;
        let work = super::Limits::default().page_work;
        for (name, ceiling, one) in [
            ("operators", work.operators, page.operators),
            ("bytes", work.bytes, page.bytes),
            ("work", work.work, page.work),
            ("decoded", work.decoded, page.decoded as u64),
            ("items", work.items, (page.items + arrays) as u64),
            ("glyphs", work.glyphs, page.glyphs),
        ] {
            assert!(ceiling >= 4 * one, "{name}: {ceiling} under 4 x {one}");
        }
    }
}
