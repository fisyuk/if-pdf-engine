//! A transparency compositor like Ghostscript 10.08.0 (pdf14 on `tiffsep`, 8 bits, and on
//! `psdcmyk16`, 16 bits — §19, brief S1-30; the bit depth is a type parameter [`Depth`]): numbers
//! (§3), modes (§5), marking (§4), groups (§6), soft masks (§8), `CompatibleOverprint` (§9.2) and
//! output to plates (§11) by `docs/research/27_gs_transparency_rules.md` (§N — its paragraphs).
//!
//! The crate knows no PDF: events, colour and enabling the compositor belong to `ifpdf-render`. The
//! page buffer is planar, plates are its colour planes (output in place); group and mask buffers
//! create rows on touch (a lazy backdrop). Memory and work are counted in [`Work`] before
//! allocation.
//!
//! The module [`scene`] is the scene notation of §15 (R15 of brief S1-20) and a pixel model for
//! tests.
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

mod depth;
mod depth16;
mod fixed;
mod mode;
mod num;
mod pixel;
mod rules;
pub mod scene;
mod softlight;
mod span;
mod stack;
mod work;

pub use depth::{D8, D16, Depth, Sample};
pub use mode::{Layout, Mode, blend};
pub use num::{group_alpha, object_alpha};
pub use rules::Rules;
pub use stack::{Convert, Drawn, Ink, Mask, PageGroup, Params, Source, Stack, unmatte};
pub use work::{Error, GS_ERRORS, Rect, Shared, Work};
