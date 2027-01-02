//! Frames, work and memory counts, errors.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A rectangle of device pixels `[x0, x1) × [y0, y1)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Rect {
    pub fn new(x0: u32, y0: u32, x1: u32, y1: u32) -> Rect {
        Rect { x0, y0, x1, y1 }
    }

    pub fn width(&self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    pub fn height(&self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }

    pub fn is_empty(&self) -> bool {
        self.width() == 0 || self.height() == 0
    }

    pub fn area(&self) -> u64 {
        u64::from(self.width()) * u64::from(self.height())
    }

    /// The intersection; an empty one — with zero width at the point `x0`, `y0` of the first.
    pub fn intersect(&self, other: &Rect) -> Rect {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1).max(x0);
        let y1 = self.y1.min(other.y1).max(y0);
        Rect { x0, y0, x1, y1 }
    }

    pub fn contains(&self, x: u32, y: u32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

/// The number of kinds of gs errors O1–O13 in [`Work::gs_differs`].
pub const GS_ERRORS: usize = 13;

/// The count of the compositor's work and memory. Every [`crate::Stack`] call counts memory and
/// samples here before allocation and before the work; exceeding gives [`Error::Limit`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// The limit of live buffer memory, in bytes.
    pub memory_limit: u64,
    /// The work limit, in samples (pixels × planes).
    pub pixels_limit: u64,
    /// Live memory of buffers and masks now, in bytes.
    pub memory: u64,
    /// The largest live memory over the run, in bytes.
    pub peak: u64,
    /// Work, in samples; a row made, closed or marked counts 64 more, a row made in more than 64
    /// nested groups 1 more for each level past them that it looks at for its backdrop, a pixel under
    /// a non-separable mode 32 ([`Work::spend_row`]).
    pub pixels: u64,
    /// Masks built.
    pub masks: u64,
    /// The touched area of groups and masks (rows created in buffers), in pixels.
    pub touched: u64,
    /// Points where a gs error would give another value, by kind: index i — kind O(i+1)
    /// (O1–O7 — 16 bits only, O8–O10 — both bit depths, O11 — 16 bits only, at 8 bits instead of a
    /// count — a record; O12 — both bit depths; O13 — SoftLight, 16 bits only). Counted only while
    /// the error is off (work, [`crate::Rules::ENGINE`]); in the gs mode — zeros. O9–O11 are counted
    /// by the caller by the object area (an upper estimate).
    ///
    pub gs_differs: [u64; GS_ERRORS],
    /// The Ts8 count: blended points of non-separable modes (backdrop alpha > 0, the blend set is
    /// not empty) where β by ISO 32000-2 §11.3.5.3 and by the gs rule differ in at least one of
    /// the first three channels at the buffer bit depth. An upper estimate of pixels with another
    /// result, like O13. Counted only while the gs rule is off ([`crate::Rules::luminosity_int`] =
    /// `false`); otherwise 0.
    pub luminosity_differs: u64,
    /// The pixels of shape 1 and opacity 0 of an isolated group closed into a knockout group at an
    /// alpha (group alpha × mask) other than 1: by ISO 32000-2 §11.4.6 they knock out to the initial
    /// backdrop, gs leaves the pixel as it was (at alpha 1 gs knocks out as well). Only the pixels
    /// the two rules leave different, and only while the gs rule is off
    /// ([`crate::Rules::gs_ko_iso_zero`] = `false`); otherwise 0.
    ///
    pub ko_iso_zero: u64,
    /// A budget shared with the counts of other stacks that live at the same time (the band stacks
    /// of a pass): every growth of [`Work::peak`] is charged there before the allocation.
    pub shared: Option<Arc<Shared>>,
}

/// A memory budget shared by the counts of several stacks that live at the same time (the band
/// stacks of a pass): the sum of their peaks, each growth charged before its allocation, so that
/// the live memory of the stacks stays within `limit` on any number of threads. A refused charge
/// stays in the sum: every later growth is refused too.
#[derive(Debug)]
pub struct Shared {
    used: AtomicU64,
    limit: u64,
}

impl Shared {
    pub fn new(limit: u64) -> Shared {
        Shared {
            used: AtomicU64::new(0),
            limit,
        }
    }

    /// The sum of the charged peak growths, refused ones included, in bytes.
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    /// The limit of the sum, in bytes.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Charge `bytes` before an allocation; beyond the limit — [`Error::Limit`] `memory`.
    fn charge(&self, bytes: u64) -> Result<(), Error> {
        let used = self
            .used
            .fetch_add(bytes, Ordering::Relaxed)
            .saturating_add(bytes);
        if used > self.limit {
            return Err(Error::Limit {
                what: "memory",
                need: used,
                limit: self.limit,
            });
        }
        Ok(())
    }
}

/// One budget is equal only to itself.
impl PartialEq for Shared {
    fn eq(&self, other: &Shared) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Shared {}

impl Work {
    pub fn new(memory_limit: u64, pixels_limit: u64) -> Work {
        Work {
            memory_limit,
            pixels_limit,
            ..Work::default()
        }
    }

    /// Account an allocation of `bytes` before it.
    pub fn alloc(&mut self, bytes: u64) -> Result<(), Error> {
        let need = self.memory.saturating_add(bytes);
        if need > self.memory_limit {
            return Err(Error::Limit {
                what: "memory",
                need,
                limit: self.memory_limit,
            });
        }
        if let Some(shared) = &self.shared
            && need > self.peak
        {
            shared.charge(need - self.peak)?;
        }
        self.memory = need;
        self.peak = self.peak.max(need);
        Ok(())
    }

    /// Account a release.
    pub fn free(&mut self, bytes: u64) {
        self.memory = self.memory.saturating_sub(bytes);
    }

    /// Account the work of `samples` samples before it.
    pub fn spend(&mut self, samples: u64) -> Result<(), Error> {
        let need = self.pixels.saturating_add(samples);
        if need > self.pixels_limit {
            return Err(Error::Limit {
                what: "pixels",
                need,
                limit: self.pixels_limit,
            });
        }
        self.pixels = need;
        Ok(())
    }

    /// [`Work::spend`] of one row, or of one mark: its `samples` and the price of reaching them,
    /// which a narrow row hides: about 100 ns, where a sample takes 1 to 3.
    pub fn spend_row(&mut self, samples: u64) -> Result<(), Error> {
        self.spend(samples.saturating_add(ROW))
    }
}

/// The samples that a row counts beside its own ([`Work::spend_row`]).
const ROW: u64 = 64;

/// The samples that a pixel counts beside its own under a mode of ISO 32000-2, 11.3.5.3, which
/// needs all three components at once.
pub(crate) const NON_SEPARABLE: u64 = 32;

/// OS refusal of memory for `count` values of `T` — the `memory` limit, not a process abort;
/// `limit` 0 — the limit was set by the OS, not by [`Work`].
fn refused<T>(count: usize) -> Error {
    Error::Limit {
        what: "memory",
        need: (count as u64).saturating_mul(std::mem::size_of::<T>() as u64),
        limit: 0,
    }
}

/// Reserve memory for `additional` more values; OS refusal — [`Error::Limit`] `memory`.
pub(crate) fn reserve<T>(vec: &mut Vec<T>, additional: usize) -> Result<(), Error> {
    vec.try_reserve_exact(additional)
        .map_err(|_| refused::<T>(additional))
}

/// A new vector of `len` values of `fill()`; OS refusal — [`Error::Limit`] `memory`.
pub(crate) fn filled<T>(len: usize, fill: impl FnMut() -> T) -> Result<Vec<T>, Error> {
    let mut vec = Vec::new();
    reserve(&mut vec, len)?;
    vec.resize_with(len, fill);
    Ok(vec)
}

/// A new buffer of `len` zeros; OS refusal — [`Error::Limit`] `memory`.
pub(crate) fn zeros<S: Default>(len: usize) -> Result<Vec<S>, Error> {
    filled(len, S::default)
}

/// A compositor error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The memory (`memory`) or work (`pixels`) limit.
    Limit {
        what: &'static str,
        need: u64,
        limit: u64,
    },
    /// Calls out of order (closing a group that does not exist, and the like) — an error of the
    /// caller, not of the file.
    Order(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Limit { what, need, limit } => {
                write!(f, "compositor limit {what}: need {need}, limit {limit}")
            }
            Error::Order(what) => write!(f, "compositor: {what}"),
        }
    }
}

impl std::error::Error for Error {}
