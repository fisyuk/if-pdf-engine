//! A rasterizer by the rules of Ghostscript 10.08.0: device geometry with no knowledge of PDF,
//! `std` only.
//!
//! A path arrives as user-space numbers and an `f32` matrix ([`Path`]); a point is converted to the
//! device by §1.5 and to `fixed` 24.8 (signed 32-bit, 1/256 pixel). Edges with a point beyond ±2²³
//! pixels are cropped by the guard box ([`Frame`]) — this is its own rule, gs has an internal limit
//! there. Curves are flattened by §3, the fill is 'any part of the pixel' by §4 or 'centre'
//! ([`Coverage`]), the clip is by §5 ([`clip`]). The result is a set of pixels by rows ([`Runs`]).
//! Everything that grows with data is counted before allocation and bounded by [`Limits`]; the work
//! by [`Work`].
//!
//!
//!
//!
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

pub mod clip;
mod fill;
mod fixed;
mod flatten;
mod guard;
pub mod image;
mod limits;
mod outline;
mod path;
mod region;
pub mod stroke;
#[cfg(test)]
mod testing;

pub use fill::{
    Coverage, FIRST_BLOCK, Fill, Held, Reach, RowCut, Rows, Rule, Twice, Variant, block_rows, fill,
    fill_rows, fill_search, fill_twice, fill_twice_rows, fill_walk, path_memory, reach_cols,
    reach_rows,
};
pub use fixed::{FIXED_LIMIT, device_point, to_fixed};
pub use guard::{FRAME_MARGIN, Frame, MAX_SIDE};
pub use limits::{Error, Limits, Need, Work};
pub use path::Path;
pub use region::{Area, Band, PixelRect, Runs};
/// The flattening tolerance in `fixed` by §3.1 (clamp 0.2…100) — one implementation for the
/// subdivision of shading patches.
pub fn flat_tolerance(flatness: f64) -> i64 {
    flatten::tolerance(flatness)
}

/// k by §3.2: a curve P₀…P₃ in `fixed` needs 2^k segments at tolerance `tolerance`
/// ([`flat_tolerance`]) — the number of samples of a shading patch curve.
///
pub fn curve_split_depth(p: &[(i64, i64); 4], tolerance: i64) -> u32 {
    flatten::split_depth(p, tolerance)
}

pub use stroke::{
    Cap, Dash, Gradient, Grid, Join, STROKE_WIDTH, Stroke, StrokeKinds, StrokeLimits, StrokeWork,
    stroke, stroke_area, stroke_area_rows, stroke_depths, stroke_marks, stroke_reaches,
    stroke_rows, stroke_search, stroke_walk, thin_side,
};
