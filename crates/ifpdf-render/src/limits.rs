//! What an object costs in [`crate::Limits::work`] before anything of it is painted.
//!
//! A unit of `work` is about 13 to 190 ns of one core (Apple M-series, release). A draw is charged
//! once, in phase A and before it runs, whether or not the page holds a pixel of it and also where
//! a record or a cache serves it: no price depends on threads, bands or caches.
//!

use ifpdf_raster::{Area, PixelRect};

/// An image: 8 to 12 µs for one of a few samples, its dictionary read, its data opened and its
/// placement worked out.
pub(crate) const IMAGE: u64 = 128;

/// The `/SMask` or the `/Mask` of an image: 11 to 13 µs more than the image alone.
pub(crate) const MASK: u64 = 128;

/// A stencil mask: 3 to 6 µs.
pub(crate) const STENCIL: u64 = 128;

/// An `sh`, or a paint with a pattern of type 2: 5 to 7 µs.
pub(crate) const SHADING: u64 = 64;

/// A glyph shown: 1 to 7 µs, from the cache or drawn as an outline.
pub(crate) const GLYPH: u64 = 64;

/// The pieces that the clip `area` cuts out of the rows of `held`, the box an image or a stencil is
/// painted in: for each row the segments that meet the columns of the box, less one. A piece is
/// painted on its own, while the span it is cut from counts as one.
pub(crate) fn clip_pieces(area: &Area, held: &PixelRect) -> u64 {
    let runs = match area {
        Area::Rect(_) => return 0,
        Area::Runs(runs) | Area::Cut { runs, .. } => runs,
    };
    let Some(bounds) = runs.bounds() else {
        return 0;
    };
    (held.y0.max(bounds.y0)..held.y1.min(bounds.y1)).fold(0, |sum: u64, y| {
        let row = runs.row(y);
        let first = row.partition_point(|&[_, b]| b <= held.x0);
        let end = row.partition_point(|&[a, _]| a < held.x1);
        sum.saturating_add((end.saturating_sub(first) as u64).saturating_sub(1))
    })
}
