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

/// A node of a clip chain, paid where its area is looked up past the cache of clips, whether it
/// is built or served by a record: 0.36 µs, a unit being about 64 ns.
pub(crate) const CLIP_NODE: u64 = 4;

#[cfg(test)]
thread_local! {
    /// The segments compared or walked by the loops over the pieces of a clip and the pixels asked of
    /// a patch.
    pub(crate) static LOOKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A segment is compared or walked; only the tests count it.
#[inline]
pub(crate) fn looked() {
    #[cfg(test)]
    LOOKED.with(|n| n.set(n.get() + 1));
}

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
        let met = runs.met(y, held.x0, held.x1).len() as u64;
        sum.saturating_add(met.saturating_sub(1))
    })
}
