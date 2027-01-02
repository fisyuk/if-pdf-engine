//! A `run` refusal: the code, the text, the places; `Display` is `<code>: <message>`.
//!
use std::fmt;

/// Codes of refusals and warnings of `ifpdf-transform`.
pub mod code {
    /// The part does not support the kind yet: the document is unchanged, the places are in the
    /// refusal.
    pub const NOT_READY: &str = "transform.not_ready";
    /// One place gets different written bytes across calls (T9), or `/DefaultCMYK` ≠ P in an
    /// incomplete area (T2).
    pub const CONTEXT: &str = "transform.context";
    /// The destination profile is not CMYK or its class is not `prtr`.
    pub const DESTINATION: &str = "transform.destination";
    /// `output_intent: None` with an intent whose profile ≠ P (T10).
    pub const INTENT_MISMATCH: &str = "transform.intent_mismatch";
    /// A list of chosen objects that names what has no colour of its own, or a plan that does not go
    /// with a list.
    pub const COLOR_PLAN: &str = "transform.color_plan";
    /// A chosen object in a spot colour whose alternate space would have to be converted: the
    /// definition belongs to all objects in that ink.
    pub const SPOT_DEFINITION: &str = "transform.spot_definition";
    /// A group with `/CS` ≠ the target with `blend: None`.
    pub const GROUP_SPACE: &str = "transform.group_space";
    /// An image with `image_encode: None` (P2).
    pub const IMAGE_ENCODE: &str = "transform.image_encode";
    /// `/Matte` (T12, P2).
    pub const MATTE: &str = "transform.matte";
    /// A note of the `/SMask` reading the render shares: a warning with the render's text,
    /// placed at the mask.
    pub const CONTENT: &str = "pdf.content";
    /// The standard is read as Ghostscript reads it.
    pub const GS_READING: &str = "pdf.gs_reading";
    /// The data of an image violate the standard: written as Ghostscript draws them.
    pub const GS_REPAIR: &str = "pdf.gs_repair";
    /// The same where Ghostscript gives no message.
    pub const IMAGE: &str = "pdf.image";
    /// The standard is followed where Ghostscript differs.
    pub const BY_STANDARD: &str = "pdf.by_standard";
    /// The colour key of an inline image (T16, P2).
    pub const COLOR_KEY: &str = "transform.color_key";
    /// A `BlackPaint` threshold is not a finite number.
    pub const BLACK_THRESHOLD: &str = "transform.black_threshold";
    /// `Limits` limit exceeded.
    pub const LIMIT: &str = "pdf.limit";
    /// Warning: `overprint: Gs` under `OPM 1` with a zero (T5).
    pub const OPM_ZERO: &str = "transform.opm_zero";
    /// `output_intent: Drop` with a PDF/X or PDF/A claim: without `claims_guarded`, a refusal;
    /// with it, a warning with the claims that the guard removes.
    pub const CLAIM: &str = "transform.claim";
    /// Warning: a tint function sampled at the node ceiling.
    pub const SAMPLED: &str = "transform.sampled";
    /// Warning: forms and images that nothing paints are left out of the output.
    pub const UNCALLED: &str = "transform.uncalled";
}

/// Refusal of `run`: the document is unchanged (T14).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// Code: [`code`] or an error code of `ifpdf-model` (`pdf.*`).
    pub code: String,
    pub message: String,
    /// Places in ascending order (object, page, stream), without repeats.
    pub places: Vec<String>,
}

impl Error {
    pub(crate) fn new(code: &str, message: impl Into<String>) -> Error {
        Error {
            code: code.to_string(),
            message: message.into(),
            places: Vec::new(),
        }
    }

    pub(crate) fn with_places(mut self, places: impl IntoIterator<Item = String>) -> Error {
        let mut places: Vec<String> = places.into_iter().collect();
        places.sort();
        places.dedup();
        self.places = places;
        self
    }
}

impl From<ifpdf_model::Error> for Error {
    fn from(error: ifpdf_model::Error) -> Error {
        let place = error
            .object
            .map(|id| format!("obj {} {}", id.num, id.r#gen));
        Error::new(error.kind.code(), error.message).with_places(place)
    }
}

impl From<ifpdf_flatten::Error> for Error {
    /// Code (`flatten.*` or `pdf.*`) and text, as for flattening; places are the object `obj N G`
    /// and the pages `page {n + 1}`, reasons by pages are in the text joined by `; ` (a reason
    /// equal to the text is not repeated).
    ///
    fn from(error: ifpdf_flatten::Error) -> Error {
        let mut message = error.text.clone();
        for (page, reason) in &error.pages {
            if *reason != error.text {
                message.push_str(&format!("; page {}: {reason}", u64::from(*page) + 1));
            }
        }
        let places = error
            .object
            .map(|id| format!("obj {} {}", id.num, id.r#gen))
            .into_iter()
            .chain(
                error
                    .pages
                    .iter()
                    .map(|(page, _)| format!("page {}", u64::from(*page) + 1)),
            );
        Error::new(&error.code, message).with_places(places)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}
