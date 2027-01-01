//! PDF/A (ISO 19005-1, -2, -3, level B): the check by the set `"pdfa"` of the shared mechanism
//! `ifpdf-conform`.
//!
//! Every rule has a part, a clause and a check number, as in the veraPDF 1.30.4 profiles:
//! id `pdfa<part>:<clause>-<number>` (`pdfa2:6.2.4.3-2`); own rules with no pair in a profile
//! have the same form (`pdfa1:5.1-1`). The table of rules is [`RULES`]: the conversion class.
//! The check does not render (engine principle 2): bytes and objects, the walk of the
//! content, font programs, ICC headers, XMP.
//!
//!
//! The conversion ([`convert()`], then [`write()`] or [`write_with()`]) is `-dPDFA` of the command
//! line.
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits};
//! use ifpdf_pdfa::{PdfaTarget, Policy};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let target = PdfaTarget {
//!     part: &ifpdf_pdfa::A2B,
//!     policy: Policy::Keep,
//!     output_intent: None,
//!     device_defaults: None,
//!     date: None,
//!     flatten: None,
//!     fonts: None,
//! };
//! let limits = ifpdf_conform::Limits::default();
//! let converted = ifpdf_pdfa::convert(&mut doc, &target, &limits)?;
//! let written = ifpdf_pdfa::write(&mut doc, &converted, &limits)?;
//! std::fs::write("output.pdf", &*written.saved.bytes)?;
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

mod chain;
mod checks;
mod claim;
mod convert;
mod parts;
mod predefined;
mod rules;
mod set;
mod table;
mod tally;
mod value_type;
mod way;
mod write;
mod xmp_lists;

use ifpdf_conform::{Error, Finding, Level, Options, Place, Report, SCHEMA, Verdict};
use ifpdf_cos::{Bytes, ErrorKind, Repair};
use ifpdf_host::Cancel;
use ifpdf_model::Document;

pub use claim::{PDFAID, drop_unknown_claim, unknown_claim};
pub use convert::{
    CANNOT_CONFORM, Converted, DeviceDefaults, FIELD, FIXED, Item, KEPT, LEVEL_CHANGED, NO_CLAIM,
    PART_CHANGED, PdfaIntent, PdfaTarget, Policy, REMOVED, SIGNED, Step, TARGET, VERSION, convert,
    info_into_packet, packet_keys,
};
pub use parts::{A1A, A1B, A2A, A2B, A2U, A3A, A3B, A3U, A4, A4E, A4F};
pub use rules::{Class, Entry, Field, NOT_CHECKED_LINKS, entry};
pub use set::{Pdfa, SET};
pub use table::RULES;
pub use write::{write, write_with};

/// The pass time of the content over the pages and of the P3a-1b rules by its result — for the
/// stand `pdfa_stand content-times`. Not an API.
#[doc(hidden)]
pub use checks::{ContentTimes, PageTime, times as content_times};

/// Check the document by the part `options.part`, otherwise by the claim of the file
/// (`ifpdf_conform::check` with the set [`SET`]).
pub fn check(doc: &Document, options: &Options) -> Result<Report, Error> {
    check_cancellable(doc, options, &Cancel::new())
}

/// [`check`] that a flag stops: the caller keeps a clone of `cancel` and sets it from any thread. A
/// flag set by the time the call returns gives an error of the code `conform.cancelled`, whatever
/// the check found.
///
/// Not interrupted: the decompression of one stream, the parse of one object, of one XMP packet (at
/// most 16 MiB), of one font program or of one ICC profile, the opening of one embedded PDF, and
/// the sort of the findings.
pub fn check_cancellable(
    doc: &Document,
    options: &Options,
    cancel: &Cancel,
) -> Result<Report, Error> {
    ifpdf_conform::check_cancellable(doc, &SET, options, cancel)
}

/// [`check_bytes_with`] with the default limits of the open.
pub fn check_bytes(bytes: Bytes, options: &Options) -> Result<Report, Error> {
    check_bytes_with(bytes, &ifpdf_model::Limits::default(), options)
}

/// [`check_bytes`] that a flag stops, as [`check_cancellable`]. A flag set before the call opens
/// nothing. `Document::open`, a repair included, is not interrupted: a caller who needs it apart
/// opens the document and calls [`check_cancellable`].
pub fn check_bytes_cancellable(
    bytes: Bytes,
    options: &Options,
    cancel: &Cancel,
) -> Result<Report, Error> {
    if cancel.is_cancelled() {
        return Err(Error::cancelled());
    }
    let found = open_and_check(bytes, &ifpdf_model::Limits::default(), options, cancel);
    // The one place that decides, for the ways out without a run too.
    match cancel.is_cancelled() {
        true => Err(Error::cancelled()),
        false => found,
    }
}

/// Check the bytes of a file (T4) opened with `limits`. A malformed file is opened again with every
/// repair and checked as it is then read; the repairs break ISO 32000-1, so the verdict is `Fails`
/// (rule 5.1-1; part 1 — 5.1-2). A file no repair opens is the error of the first open.
///
/// An encrypted input is not opened: with a given part 1–3 the report has one finding of the
/// `/Encrypt` rule (6.1.3-2), the other rules do not run, the verdict is `Fails`; without a part,
/// `Err(pdf.encrypted)`: the claim cannot be read.
pub fn check_bytes_with(
    bytes: Bytes,
    limits: &ifpdf_model::Limits,
    options: &Options,
) -> Result<Report, Error> {
    open_and_check(bytes, limits, options, &Cancel::new())
}

/// [`check_bytes_with`] under `cancel`: a flag set during the first open starts no repair.
fn open_and_check(
    bytes: Bytes,
    limits: &ifpdf_model::Limits,
    options: &Options,
    cancel: &Cancel,
) -> Result<Report, Error> {
    let opened = Document::open(bytes.clone(), limits).or_else(|error| {
        if error.kind != ErrorKind::Malformed || cancel.is_cancelled() {
            return Err(error);
        }
        Document::open_with(bytes, limits, Repair::gs()).map_err(|second| match second.kind {
            ErrorKind::Encrypted => second,
            _ => error,
        })
    });
    match opened {
        Ok(doc) => check_cancellable(&doc, options, cancel),
        Err(error) if error.kind == ErrorKind::Encrypted => {
            let Some(part) = options.part else {
                return Err(error.into());
            };
            let Some(number) = parts::number(part) else {
                return Err(error.into());
            };
            let id = format!("pdfa{number}:6.1.3-2");
            let Some(entry) = entry(&id) else {
                return Err(error.into());
            };
            let finding = Finding {
                rule: entry.rule.id,
                clause: "6.1.3",
                level: Level::Error,
                place: Place {
                    key: Some("Encrypt".to_owned()),
                    ..Place::default()
                },
                text: "trailer has /Encrypt".to_owned(),
            };
            Ok(Report {
                schema: SCHEMA,
                set: "pdfa",
                claims: Vec::new(),
                part: Some(part),
                verdict: Verdict::Fails,
                findings: vec![finding],
                unchecked: Vec::new(),
                not_checked: Vec::new(),
                notes: Vec::new(),
            })
        }
        Err(error) => Err(error.into()),
    }
}
