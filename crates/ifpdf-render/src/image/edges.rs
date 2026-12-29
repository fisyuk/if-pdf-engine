//! The places of an upright draw's row by their edges, and the runs of equal values over them.
//!

use std::ops::Range;

use ifpdf_raster::PixelRect;
use ifpdf_raster::image::{Orientation, Placement};

/// The plan of an upright draw over its held area ([`Placement::portrait_plan`],
/// [`Placement::row_plan`]): place k, the k-th painted sample in paint order, covers the device
/// columns (`Portrait`) or rows (`Landscape`) `[edge k, edge k + 1)`. Its spans abut, so n places
/// have n + 1 edges, rising: the paint order follows the device.
#[derive(Clone, Debug)]
pub(crate) struct Edges(Box<[i32]>);

impl Edges {
    /// `None` for a `Skew` placement or an empty `vis`.
    pub(super) fn new(placement: &Placement, vis: &PixelRect) -> Option<Edges> {
        let mut edges: Vec<i32> = Vec::new();
        let mut end = None;
        match placement.orientation {
            Orientation::Portrait => {
                let spans = placement.portrait_plan(vis)?.spans;
                edges.reserve_exact(spans.len() + 1);
                for (x0, x1, _) in spans {
                    if end.is_some_and(|end| end != x0) {
                        return None;
                    }
                    edges.push(x0);
                    end = Some(x1);
                }
            }
            Orientation::Landscape => {
                let plan = placement.row_plan(vis)?;
                let mut last = None;
                for (y, sample) in (plan.y0..).zip(plan.samples) {
                    // Every device row of the plan takes a sample.
                    let sample = Some(sample?);
                    if last != sample {
                        edges.push(y);
                        last = sample;
                    }
                    end = Some(y + 1);
                }
            }
            Orientation::Skew => return None,
        }
        edges.extend(end);
        Some(Edges(crate::kept::boxed(edges)))
    }

    /// Of a draw without a plan (`Skew`).
    pub(super) fn none() -> Edges {
        Edges(Box::new([]))
    }

    /// The places.
    pub(super) fn places(&self) -> usize {
        self.0.len().saturating_sub(1)
    }

    /// The device columns or rows of all places.
    pub(super) fn extent(&self) -> (i32, i32) {
        match (self.0.first(), self.0.last()) {
            (Some(&a), Some(&b)) => (a, b),
            _ => (0, 0),
        }
    }

    /// The device rows of a `Landscape` draw (the routing to the bands).
    pub(crate) fn rows(&self) -> (i64, i64) {
        let (a, b) = self.extent();
        (i64::from(a), i64::from(b))
    }

    /// Where place `k` begins, and where the one before it ends.
    fn at(&self, k: usize) -> i32 {
        self.0.get(k).copied().unwrap_or(i32::MAX)
    }

    /// The places that meet `[lo, hi)`.
    fn meeting(&self, (lo, hi): (i32, i32)) -> Range<usize> {
        let (a, b) = self.extent();
        if lo.max(a) >= hi.min(b) {
            return 0..0;
        }
        let from = self.0.partition_point(|&x| x <= lo).saturating_sub(1);
        from..self.0.partition_point(|&x| x < hi).min(self.places())
    }

    /// `piece(a, b, k)` for each place k that meets `cut`, its part of `cut`, in order; the first
    /// error stops.
    pub(super) fn pieces<E>(
        &self,
        cut: (i32, i32),
        mut piece: impl FnMut(i32, i32, usize) -> Result<(), E>,
    ) -> Result<(), E> {
        for k in self.meeting(cut) {
            piece(self.at(k).max(cut.0), self.at(k + 1).min(cut.1), k)?;
        }
        Ok(())
    }

    /// `run(a, b, v)` for each run of places of the equal value `v` in `samples`, one a place, its
    /// part of `cut`, in order; the first error stops (D4: the one scanner of a row).
    pub(super) fn runs<T: Copy + PartialEq, E>(
        &self,
        cut: (i32, i32),
        samples: &[T],
        mut run: impl FnMut(i32, i32, T) -> Result<(), E>,
    ) -> Result<(), E> {
        let places = self.meeting(cut);
        let (mut next, mut start) = (places.start, self.at(places.start).max(cut.0));
        let samples = samples.get(places).unwrap_or_default();
        for equal in samples.chunk_by(|a, b| a == b) {
            next += equal.len();
            let end = self.at(next).min(cut.1);
            if let Some(&value) = equal.first() {
                run(start, end, value)?;
            }
            start = end;
        }
        Ok(())
    }

    /// The bytes of the edges, and the allocator's block of them.
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.0)
    }

    pub(crate) fn block(&self) -> u64 {
        crate::kept::block_of::<i32>(self.0.len())
    }
}
