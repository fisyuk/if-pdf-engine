//! Class 'smooth colour' (Contract item 1).
//!
//! The side gives a mask M: per pixel — a source of 'smooth colour' or nothing. Inside M for each
//! unit: |Δ| = 0 — 'equal'; 1 ≤ |Δ| ≤ the threshold of the source for the bit depth of the raster —
//! 'smooth colour'; greater — 'above the threshold'. Pixels above the threshold are candidates of
//! the tolerance. A blob is an 8-connected set of candidates of one source in one unit. Blobs of
//! not more than [`Thresholds::smooth_spot`] pixels (single ones and pairs) go into the tolerance;
//! if there is a larger blob, all candidates of the source in the unit are 'real'. Then the share:
//! more than one candidate per [`Thresholds::smooth_per`] pixels of M of the source in the unit —
//! also all are 'real'; otherwise they are 'smooth colour'. A pixel outside M is never a candidate
//! (except a 'crack' below) — its own class judges it. There is no rounding, shift, sign test, and
//! no marks 'systematic rounding' and '16 bit' inside M; there is no erosion. 'Smooth colour' is
//! accepted as rounding: the result is 'match within tolerance'.
//!
//!
//! The edge of M of patches ([`Source::Patch`], types 6–7): pixels whose window of the shift radius
//! has both an M pixel and a pixel outside M. On the edge a pixel that a 'shift' explains is an
//! 'edge shift': it does not go into the sign test (groups, page skew, 'scattered skew'); inside M
//! before that — only above the threshold. What an exact 'shift' did not explain is a 'smooth
//! shift': A(i) has in the window of B and B(i) has in the window of A a sample that differs by not
//! more than the threshold T of the same bit depth; also without a sign test, counted separately. A
//! 'crack' of the side: a pixel outside M both of whose neighbours in one of the four directions
//! are in the M of patches (a gap of exactly 1 pixel), and the sample of the reference is explained
//! by the neighbour of the side from the M of patches (not more than T). 'Cracks' are also
//! candidates of the tolerance of their source, under the same rule of blobs and share: a crack and
//! a neighbouring pixel above the threshold are one blob; in the tolerance — 'match within
//! tolerance' without a sign test, counted separately. Outside M — the earlier classes. No mask —
//! the result is the same as for [`compare`](crate::compare).
//!
//!
use std::collections::BTreeMap;

use crate::classes::{self, Thresholds, UnitResults};
use crate::{Bits, Rendered};

/// Source of 'smooth colour' on a pixel of the side.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Source {
    /// Shading of types 1, 4, 5.
    Shade,
    /// Patch shading of types 6, 7: the edge of M — by 'shift' without a sign test.
    Patch,
    /// The `/Interpolate` filter of an image: the filter gave the last pixel value; the smoothing
    /// enlargement of the mask by the nearest neighbour is not part of M.
    Interpolate,
}

impl Source {
    /// Machine name in `report.json`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Shade => "shade",
            Self::Patch => "patch",
            Self::Interpolate => "interpolate",
        }
    }

    pub fn russian(self) -> &'static str {
        match self {
            Self::Shade => "шейдинг",
            Self::Patch => "шейдинг-патчи",
            Self::Interpolate => "интерполяция",
        }
    }

    /// The edge of M is compared by 'shift' without a sign test.
    pub fn edge(self) -> bool {
        matches!(self, Self::Patch)
    }
}

/// Threshold in device units: (8 bit, 16 bit), as `rounding` and `wide16`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Levels {
    pub eight: u32,
    pub sixteen: u32,
}

impl Levels {
    /// (T, 257·T): a level of 8 bit is 257 levels of 16 bit (65535 = 257·255).
    pub const fn of_eight(t: u32) -> Self {
        Self {
            eight: t,
            sixteen: t.saturating_mul(257),
        }
    }

    /// Threshold for the bit depth of the raster.
    pub fn at(self, bits: Bits) -> u32 {
        match bits {
            Bits::Eight => self.eight,
            Bits::Sixteen => self.sixteen,
        }
    }
}

/// T of shadings — the maintainer's decision 2026-11-28, variant (B): 13 is the largest |Δ| of
/// types 1, 4, 5 in the measurement of step 0 'gs against gs'.
///
pub const SMOOTH_SHADE: u32 = 13;

/// Tolerance of shadings — the same decision: not more than 1 pixel above the threshold per 10 000
/// pixels of M.
pub const SMOOTH_SHADE_PER: u64 = 10_000;

/// Blob of shadings in the tolerance — the maintainer's decisions 2026-11-29, variants (A) and
/// (1): a connected set of candidates of up to 2 pixels goes into the tolerance, from 3 — an
/// error. 2 is the largest blob in the measurement 'gs against gs'.
pub const SMOOTH_SHADE_SPOT: u64 = 2;
/// Interpolation threshold: 8 bit — 0, 16 bit — 2 (the K-curve path of DeviceGray on
/// `psdcmyk16`, §4.4 'Check'). No tolerance (a threshold without tolerance;
/// [`Thresholds::smooth_per`] is 0).
///
pub const INTERPOLATE: Levels = Levels {
    eight: 0,
    sixteen: 2,
};

/// Mask of the side: a source per pixel of the raster of the side, by rows from top to bottom.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Smooth {
    pub width: u32,
    pub height: u32,
    /// `width × height` samples; `None` — the pixel is outside M.
    pub sources: Vec<Option<Source>>,
}

impl Smooth {
    /// An empty mask: no pixel in M.
    pub fn new(width: u32, height: u32) -> Self {
        let area = u64::from(width) * u64::from(height);
        Self {
            width,
            height,
            sources: vec![None; usize::try_from(area).unwrap_or(0)],
        }
    }

    fn index(&self, x: u32, y: u32) -> Option<usize> {
        (x < self.width && y < self.height).then(|| y as usize * self.width as usize + x as usize)
    }

    /// Source of a pixel; outside the raster — `None`.
    pub fn get(&self, x: u32, y: u32) -> Option<Source> {
        self.index(x, y)
            .and_then(|i| self.sources.get(i).copied().flatten())
    }

    /// Set the source of a pixel; outside the raster — nothing.
    pub fn set(&mut self, x: u32, y: u32, source: Option<Source>) {
        if let Some(slot) = self.index(x, y).and_then(|i| self.sources.get_mut(i)) {
            *slot = source;
        }
    }

    /// The mask size equals the raster of the side.
    pub(crate) fn fits(&self, side: &Rendered) -> bool {
        self.width == side.width
            && self.height == side.height
            && u64::try_from(self.sources.len()).is_ok_and(|n| n == side.area())
    }
}

/// Count of 'smooth colour' of one unit by one source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SmoothStats {
    pub source: Source,
    /// Threshold of the source for the bit depth of the raster.
    pub threshold: u32,
    /// Pixels of M in the common part.
    pub mask: u64,
    /// Pixels of 'smooth colour': 1 ≤ |Δ| ≤ `threshold`.
    pub smooth: u64,
    /// Pixels of M above the threshold (without 'edge shift'): candidates of the tolerance.
    pub above: u64,
    /// The candidates of the tolerance ('above the threshold' and 'cracks') are 'real': there is a
    /// blob larger than [`Thresholds::smooth_spot`] or there are more of them than the tolerance.
    pub over: bool,
    /// Blobs: 8-connected sets of 2 or more candidates of the tolerance of this source, including
    /// those in the tolerance.
    pub spots: u64,
    /// Pixels in the largest connected set of candidates (a single one is 1). 0 — there are no
    /// candidates or blobs were not searched: the result of the source is decided by the share (no
    /// tolerance or the share is exceeded), all candidates are 'real' anyway.
    pub spot_max: u64,
    /// 'Edge shift' of M ([`Source::edge`]), inside M and nearby: without a sign test.
    pub edge_shift: u64,
    /// 'Smooth shift' on the edge: a neighbour of the other side within the shift radius differs by
    /// not more than `threshold` (there is no exact match); also without a sign test.
    pub edge_smooth: u64,
    /// 'Crack' of the side at patches: a gap of exactly 1 pixel outside M, the reference sample is
    /// explained by a neighbour from M (not more than `threshold`); a tolerance candidate, like
    /// `above`; within the tolerance — without a sign test.
    pub edge_crack: u64,
    /// The largest |Δ| in M (together with the 'real' ones) and the number of pixels at it.
    pub max_delta: u32,
    pub at_max: u64,
    /// Histogram of |Δ| from 1 to `threshold`: non-empty bins only.
    pub histogram: BTreeMap<u32, u64>,
}

impl SmoothStats {
    pub(crate) fn new(source: Source, threshold: u32) -> Self {
        Self {
            source,
            threshold,
            mask: 0,
            smooth: 0,
            above: 0,
            over: false,
            spots: 0,
            spot_max: 0,
            edge_shift: 0,
            edge_smooth: 0,
            edge_crack: 0,
            max_delta: 0,
            at_max: 0,
            histogram: BTreeMap::new(),
        }
    }

    /// Count an M pixel with |Δ| = `delta`; `true` — 'smooth colour'.
    pub(crate) fn note(&mut self, delta: u32) -> bool {
        self.mask += 1;
        match delta.cmp(&self.max_delta) {
            std::cmp::Ordering::Greater => {
                self.max_delta = delta;
                self.at_max = 1;
            }
            std::cmp::Ordering::Equal => self.at_max += 1,
            std::cmp::Ordering::Less => {}
        }
        if delta == 0 || delta > self.threshold {
            return false;
        }
        self.smooth += 1;
        *self.histogram.entry(delta).or_default() += 1;
        true
    }
}

/// Compare the raster of the side with the reference using the 'smooth colour' mask of the side.
/// `compare(s, r, t) == compare_smooth(s, r, None, t)`; a mask of a size other than the raster of
/// the side — refusal `side.format`.
pub fn compare_smooth(
    side: &Rendered,
    reference: &Rendered,
    smooth: Option<&Smooth>,
    t: &Thresholds,
) -> UnitResults {
    classes::compare_masked(side, reference, smooth, t)
}

#[cfg(test)]
mod tests;
