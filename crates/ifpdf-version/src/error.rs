//! Refusals and warnings of the version change.
use std::borrow::Cow;

use ifpdf_model::ObjId;

/// Refusal: a feature the change does not convert, a lowering below PDF 1.3, flattening without
/// a CMYK output profile or refused by `ifpdf-flatten`, transfer functions under PDF 2.0.
pub const LOWER: &str = "version.lower";
/// Warning: optional content resolved by the default configuration, with counts (T306).
pub const LAYERS: &str = "version.layers";
/// Warning: what the lowering changed or kept that a reader of the target may show otherwise, one
/// line for a kind with the number of places and the first object.
pub const CHANGED: &str = "version.changed";

/// Refusal: code (`version.lower` or a core code `pdf.*`), text, object and page (from 1). On a
/// refusal of the census the document is unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: Cow<'static, str>,
    pub text: String,
    pub object: Option<ObjId>,
    pub page: Option<usize>,
}

impl Error {
    /// An object the change does not convert; [`crate::lower`] adds the target to the text.
    pub(crate) fn unconvertible(what: &str, why: &str) -> Error {
        Error::new(LOWER, crate::census::unconvertible(what, why))
    }

    pub(crate) fn new(code: &'static str, text: impl Into<String>) -> Error {
        Error {
            code: Cow::Borrowed(code),
            text: text.into(),
            object: None,
            page: None,
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.text)?;
        if let Some(page) = self.page {
            write!(f, "; page {page}")?;
        }
        if let Some(object) = self.object {
            write!(f, "; object {} {}", object.num, object.r#gen)?;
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
            page: None,
        }
    }
}

impl From<ifpdf_flatten::Error> for Error {
    fn from(error: ifpdf_flatten::Error) -> Error {
        let page = error.pages.first().map(|(page, _)| *page as usize + 1);
        Error {
            code: error.code.clone(),
            text: error.text.clone(),
            object: error.object,
            page,
        }
    }
}

/// A warning of the change: its code (`version.layers`, `version.changed` or a code of `ifpdf-flatten`), text, page
/// (from 1) and object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub code: &'static str,
    pub text: String,
    pub page: Option<usize>,
    pub object: Option<ObjId>,
}

impl From<ifpdf_flatten::Warning> for Warning {
    fn from(warning: ifpdf_flatten::Warning) -> Warning {
        Warning {
            code: warning.code,
            text: warning.text,
            page: warning.page.map(|page| page as usize + 1),
            object: warning.object,
        }
    }
}
