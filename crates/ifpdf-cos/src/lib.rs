//! Own PDF parsing following ISO 32000-1:2008: bytes → revision index → values.
//!
//! The defect rule is the 'four cases': what the standard allows
//! and Ghostscript reads silently is opened; what the standard violates while Ghostscript reads
//! silently is opened with a `pdf.*` warning and read the same way; everything that Ghostscript
//! repairs with a message, and everything not measured, is a failure.
//!
//! Boundaries (header, tail, xref sections, trailers, `/ObjStm` headers, body frames) are checked
//! in [`File::open`]; object values in [`File::get`].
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

mod bytes;
mod error;
mod file;
pub mod filter;
mod indirect;
mod ledger;
pub mod lexer;
mod object;
mod objstm;
mod repair;
mod scan;
mod store;
pub mod write;
mod xref;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use bytes::{Bytes, Slice};
pub use error::{Error, ErrorKind, Limits, Warning, quote};
pub use file::{Decoded, Entry, ExternalFiles, File, ImageFilter, Index, Revision, SectionKind};
pub use ifpdf_host::Permit;
pub use object::{Body, Dict, Name, ObjId, Object, Parsed, Real, Stream, Version, operand};
pub use repair::{REPAIRED_COPY, Repair, RepairKind};
pub use store::{Put, Store, StreamData, Touched, Txn};
pub use write::{Dropped, Layout, SaveOptions, Saved, Spool, Spools, Summary};
#[doc(hidden)]
pub use write::{Inherited, Linear, LinearPage, LinearShared};
