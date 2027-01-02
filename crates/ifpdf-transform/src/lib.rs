//! In-place transformations of a document: conversion of colour to the CMYK of the output
//! condition; only the converted colours change, the rest is kept byte for byte (principles 1, 5,
//! 6). `run` prepares on `&Document` and writes with one `commit` (T14).
//!
//!
//!
//! # Examples
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use ifpdf_color::{Profiles, transform_api};
//! use ifpdf_model::{Bytes, Document, Limits, SaveOptions};
//! use ifpdf_transform::{ColorTarget, Plan, Sources};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let builtin = Profiles::builtin();
//! let sources = Sources::new(
//!     Arc::from(transform_api::gray(&builtin)),
//!     Arc::from(transform_api::rgb(&builtin)),
//!     Arc::from(transform_api::cmyk(&builtin)),
//! );
//! let destination: Arc<[u8]> = Arc::from(std::fs::read("press.icc")?);
//! let mut plan = Plan::default();
//! plan.colors = Some(ColorTarget::new(destination, sources));
//! let report = ifpdf_transform::run(&mut doc, &plan, &ifpdf_transform::Limits::default())?;
//! println!("{} warnings", report.warnings.len());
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

mod annots;
mod attributes;
mod black;
mod calls;
mod chosen;
mod copies;
mod entries;
mod error;
mod images;
mod inks;
mod lexical;
mod mesh;
mod numbers;
mod pass;
mod plan;
mod report;
mod rows;
mod run;
mod settings;
mod shadings;
mod spaces;
mod tint;
mod workers;

pub use annots::GlyphGauge;
pub use black::{BlackPaint, BlackReport};
pub use chosen::{Item, Outcome, RunOptions, RunReport, Target, run_with};
pub use error::{Error, code};
pub use ifpdf_color::{KeepBlack, KeepCmyk, KeepGray, KeepRgb};
pub use ifpdf_content::edit::{Selection, Side};
/// The inks step's options ([`Plan::inks`]), for callers without `ifpdf-inks` of their own.
pub use ifpdf_inks::Convert as InksConvert;
pub use inks::Inks;
/// The 'profile = P' rule (T3) — for the census and the stand; outside the 'API'.
///
#[doc(hidden)]
pub use pass::same_profile;
pub use plan::{
    Blend, ColorTarget, ImageEncode, InksScope, Model, OutputIntentRule, Overprint, Plan, Settings,
    Sources,
};
pub use report::{AnnotationEntries, Groups, Report, Uncalled, Warning};
pub use run::{Limits, run, run_gauged};
