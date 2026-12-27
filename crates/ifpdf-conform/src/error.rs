//! Mechanism error: code (`conform.*` or a kernel code `pdf.*`, `edit.*`), text, object.
use std::fmt;

use ifpdf_model::ObjId;

/// A call refusal. The codes of the mechanism: `conform.part` (the part is not from the set),
/// `conform.guard`, `conform.broken`, `conform.writer`, `conform.date`, `conform.cancelled` (the
/// caller's flag stopped a check); core errors keep their own
/// code. Only the mechanism adds new fields, so the structure is built through [`Error::new`].
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Error {
    pub code: &'static str,
    pub message: String,
    pub object: Option<ObjId>,
    /// The broken rules (only for `conform.broken`): pairs (part name, rule id) in the order of the
    /// claims, within a claim by id.
    pub broken: Vec<(&'static str, &'static str)>,
}

impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Error {
        Error {
            code,
            message: message.into(),
            object: None,
            broken: Vec::new(),
        }
    }

    /// The refusal of a check whose flag is set ([`crate::check_cancellable`]).
    pub fn cancelled() -> Error {
        Error::new("conform.cancelled", "the check is cancelled")
    }

    /// The same error with the list of broken rules ([`Error::broken`]).
    pub fn with_broken(mut self, broken: Vec<(&'static str, &'static str)>) -> Error {
        self.broken = broken;
        self
    }

    /// The same error with an object.
    pub fn at(mut self, object: ObjId) -> Error {
        self.object = Some(object);
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)?;
        if let Some(object) = self.object {
            write!(formatter, " (object {} {})", object.num, object.r#gen)?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

impl From<ifpdf_model::Error> for Error {
    /// The core code goes in `code`; the offset in the text.
    fn from(error: ifpdf_model::Error) -> Error {
        let mut message = error.message.clone();
        if let Some(offset) = error.offset {
            message.push_str(&format!(" (offset {offset})"));
        }
        Error {
            code: error.code(),
            message,
            object: error.object,
            broken: Vec::new(),
        }
    }
}
