//! Error of the plate encoders.

use std::fmt;

/// Encoder failure. `Size` is raised before allocation, by the worst-case estimate; `Cap` is raised
/// by the actual write; `Io` is a failure of the sink.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    /// The file does not fit the format: a TIFF over 2³² − 1 bytes (the operation is
    /// `separate.size`).
    Size {
        /// What exactly.
        what: &'static str,
        /// How much is needed.
        need: u64,
        /// How much is allowed.
        limit: u64,
    },
    /// The output exceeded the cap `cap`, or memory was not allocated (the operation is
    /// `separate.limit`).
    Cap {
        /// The cap.
        cap: u64,
    },
    /// Invalid call: sizes, buffer length, bit depth.
    Usage(String),
    /// Codec error.
    Codec(String),
    /// Error writing to the file sink (disk, volume).
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Size { what, need, limit } => {
                write!(f, "{what}: need {need} bytes, limit {limit}")
            }
            Error::Cap { cap } => write!(f, "output exceeds the cap of {cap} bytes"),
            Error::Usage(text) => write!(f, "invalid call: {text}"),
            Error::Codec(text) => write!(f, "codec: {text}"),
            Error::Io(text) => write!(f, "write: {text}"),
        }
    }
}

impl std::error::Error for Error {}
