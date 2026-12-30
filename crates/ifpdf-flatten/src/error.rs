//! Refusals and warnings of flattening.
use std::borrow::Cow;

use ifpdf_model::ObjId;

/// The profile of the target's space has another data space or cannot be parsed (T4).
pub const TARGET: &str = "flatten.target";
/// `ppi` is outside the allowed range (T3).
pub const PPI: &str = "flatten.ppi";
/// A spot colourant does not fit into the CMYK raster: it fell out of the renderer capacity or exceeds
/// `max_channels`
/// (T13).
pub const SPOTS: &str = "flatten.spots";
/// A drawn transparent annotation with `Annotations::Keep` (T10).
pub const ANNOTATION: &str = "flatten.annotation";
/// The renderer refused a flattenable page (T1, T10).
pub const RENDER: &str = "flatten.render";
/// A limit of [`crate::Limits`] (T16).
pub const LIMIT: &str = "flatten.limit";
/// What the part cannot do yet: pages and reasons in [`Error::pages`]. At `Render`: a form
/// field structure that the removal of a painted widget does not support (P4, D7); the
/// error names the object.
pub const NOT_READY: &str = "flatten.not_ready";
/// Invalid call: the page number `force` is outside the document, `max_channels` is outside 4…32.
pub const INPUT: &str = "flatten.input";

/// An undrawn annotation with a transparent appearance was removed (T10).
pub const ANNOTATION_DROPPED: &str = "flatten.annotation_dropped";
/// An appearance that is visible on screen was neutralized: the `/R`, `/D` streams and other
/// states, the appearance
/// of undrawn Widget and Popup annotations, the keys `/CA`, `/ca`, `/BM` of an annotation without
/// an appearance (T2, T10).
pub const ANNOTATION_VIEW: &str = "flatten.annotation_view";
/// The content of a hidden layer or the appearance of an annotation hidden by a layer was
/// neutralized (T15).
pub const LAYERS: &str = "flatten.layers";
/// The flattened page loses structure marks (T15).
pub const STRUCTURE: &str = "flatten.structure";
/// Nodes of the form field tree were taken out with their widgets painted into the raster
/// at `Render`; whether `/AcroForm` was removed (P4, D8).
pub const FORM: &str = "flatten.form";
/// A widget is painted into the raster while `/AcroForm /NeedAppearances` is true: the
/// code, the condition and the meaning are those of the edit of annotations.
pub const NEED_APPEARANCES: &str = "annots.need_appearances";

/// Refusal: code (`flatten.*` or a core code `pdf.*`), text, object and, for
/// `flatten.not_ready` and refusals by pages, pages (from 0) with reasons. On a refusal the
/// document is unchanged (T12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: Cow<'static, str>,
    pub text: String,
    pub object: Option<ObjId>,
    pub pages: Vec<(u32, String)>,
}

impl Error {
    pub(crate) fn new(code: &'static str, text: impl Into<String>) -> Error {
        Error {
            code: Cow::Borrowed(code),
            text: text.into(),
            object: None,
            pages: Vec::new(),
        }
    }

    /// Address of the refusal — page `page` (from 0), if it has no pages yet.
    ///
    pub(crate) fn on_page(mut self, page: u32) -> Error {
        if self.pages.is_empty() {
            self.pages.push((page, self.text.clone()));
        }
        self
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.text)?;
        for (page, reason) in &self.pages {
            write!(f, "; page {page}: {reason}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_model::Error> for Error {
    fn from(error: ifpdf_model::Error) -> Error {
        Error {
            code: Cow::Borrowed(error.code()),
            text: error.message.clone(),
            object: error.object,
            pages: Vec::new(),
        }
    }
}

/// Warning: code `flatten.*`, text, page (from 0) and object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub code: &'static str,
    pub text: String,
    pub page: Option<u32>,
    pub object: Option<ObjId>,
}
