//! Colour down to the plate by the Ghostscript 10.08.0 rules (`docs/research/23_gs_color_rules.md`,
//! the measurements of `docs/tasks/S1-15/measurements.md`; briefs S1-14 R1, R9 and S1-15). No
//! raster: quantisation ([`quant`]), functions ([`function`]), conversion of the page colour into
//! the plane values and the overprint mask.
//!
//! S1-20 (step 3): [`mask`] is the gray of a soft mask by its own profiles, [`group`] is colour in
//! the spaces of transparency groups and the group buffer into the parent space, [`link`] is the
//! lcms profiles and links (`docs/research/27_gs_transparency_rules.md` §6.7, §8.3, §11).
//!
//! The `§` references in this crate are to the sections of `research/23`, in the S1-20 modules to
//! `research/27`; where a measurement differs from them, the measurement is in effect (the
//! reference is a section of `measurements.md`). Where gs on a valid input contradicts ISO 32000-1,
//! the engine does it by the standard (decision 2026-11-29; part 4 of S1-15, C1–C10 of the
//! reviewer's table, `measurements.md` section 'C') and writes [`BY_STANDARD`] (`pdf.by_standard`),
//! 'by the standard, gs differs': the type 3 boundary, `/Encode` with `/Order 3`, the clamp of
//! `/Domain` and `/Range` of types 3 and 4, `not` of a boolean, the Indexed entry and index, OPM 1
//! for Indexed and small tones, OP through the alternate.
//! The `ifpdf-icc` types do not go outside.
//!
//! # Examples
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use ifpdf_color::{Profiles, proof_chains, transform_api};
//!
//! let builtin = Profiles::builtin();
//! let press: Arc<[u8]> = Arc::from(std::fs::read("press.icc")?);
//! let profiles = Profiles::new(
//!     Arc::from(transform_api::gray(&builtin)),
//!     Arc::from(transform_api::rgb(&builtin)),
//!     Arc::from(transform_api::cmyk(&builtin)),
//!     press,
//! );
//! println!("output model: {:?}", profiles.output_model()?);
//! let proof = std::fs::read("proof.icc")?;
//! println!("usable as a proof profile: {}", proof_chains(&proof));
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

mod cache;
mod convert;
pub mod function;
pub mod group;
mod icc;
mod iccw;
mod keep;
mod kinds;
pub mod link;
pub mod mask;
mod notes;
mod overrides;
mod planes;
mod profiles;
pub mod quant;
mod targets;
#[cfg(test)]
mod testing;
pub mod transform_api;

pub use convert::fork::{Event, ImageFork};
pub use convert::{
    Converter, Equivalent, Linearity, LinkKey, LinkStore, LinkTable, Op, Options, Painted,
    SHORT_TABLE, ShadeSpace, SharedLink, Spent, blend_process, held_profile, indexed_index,
    intent_of,
};
pub use keep::{KeepBlack, KeepCmyk, KeepGray, KeepRgb};
pub use kinds::{COLOR_KINDS, ColorGs, ColorKind};
pub use link::{Link, LinkError, LinkErrorKind, Model, Space};
pub use notes::{BY_STANDARD, Notes};
pub use overrides::{
    DeviceLink, DeviceLinkError, Kind, KindColor, LinkSample, Overrides, proof_chains,
};
pub use planes::{Ink, MAX_SPOTS, Planes, planes, planes_device, planes_status};
pub use profiles::{
    Profiles, builtin_cmyk_profile, builtin_gray_profile, builtin_rgb_profile,
    builtin_romm_rgb_profile,
};
pub use quant::Intent;
pub use targets::{BufferConvert, GroupSpace, Target, page_group_composes};

/// The profile data equal the default output profile of the renderer (brief S1-43, R11: an ICCBased
/// alternate N = 4 equal to the output one is converted to DeviceCMYK).
pub fn is_output_profile(bytes: &[u8]) -> bool {
    Profiles::builtin().output() == bytes
}

/// File reading (brief R2, D8): `Gs` is as the reference, the default; `Standard` is the rollbacks
/// of table A2 marked 'std.' on an invalid input (type 2 without `/N`, an operator of 8 letters)
/// and nothing beyond them. On a valid input both readings are by the standard (part 4).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum Reading {
    #[default]
    Gs,
    Standard,
}

/// The limits of the page colour conversion (brief R14). All inclusive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Spot colourant planes with their own buffer: the named ones and the common buffer of free
    /// places.
    pub spots: usize,
    /// Profile bytes: the decompression budget of the stream (+1) and the limit before lcms.
    pub profile_bytes: usize,
    /// The lcms memory per object (a link or a profile).
    pub icc_memory: usize,
    /// Link builds per page, with repeats after eviction; the default links are not counted.
    pub links: u32,
    /// Function steps per page (the estimates of [`function::Function::cost`]).
    pub function_ops: u64,
    /// Decompressed bytes of one function or Indexed table.
    pub function_bytes: usize,
    /// The nesting of type 3 subfunctions and type 4 procedures.
    pub function_depth: usize,
    /// Bytes of the page decompressed by colour conversion.
    pub decoded: usize,
    /// The memory estimate of the colour caches.
    pub cache: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            spots: 64,
            profile_bytes: 64 << 20,
            icc_memory: 256 << 20,
            links: 128,
            function_ops: 1 << 32,
            function_bytes: 64 << 20,
            function_depth: 32,
            decoded: 256 << 20,
            cache: 256 << 20,
        }
    }
}

/// A colour conversion error: a limit (before allocation or work) or a file read error.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Limit {
        what: &'static str,
        need: u64,
        limit: u64,
    },
    Pdf(ifpdf_model::Error),
    /// The engine profile is unfit (the output one is unreadable or is not CMYK, RGB, gray).
    Profile(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Limit { what, need, limit } => {
                write!(f, "colour limit {what}: need {need}, limit {limit}")
            }
            Error::Pdf(error) => write!(f, "{error}"),
            Error::Profile(text) => write!(f, "engine profile: {text}"),
        }
    }
}

impl std::error::Error for Error {}
