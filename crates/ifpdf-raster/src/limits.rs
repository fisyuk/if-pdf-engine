//! Limits and work of the rasterizer: everything that grows with the path data is counted before
//! allocation.

/// Limits of one fill or clip region, inclusive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Edges after flattening and the guard box.
    pub edges: usize,
    /// Row records: the sum over edges of the number of rows that an edge crosses (§4.3). The
    /// prices that [`Work::records`] holds beside them are not held to this limit but to `work`.
    pub records: u64,
    /// The work of this fill or region: edges plus records ([`Work::total`]). The page count is
    /// kept by the caller: it puts the remainder of the page limit here, and afterwards adds
    /// [`Work::total`] to its count. The work of foreign drawing is added the same way — a stroke
    /// sums the work of the fills of its pieces. By default — no limit.
    ///
    pub work: u64,
    /// Bytes of the working structures of this fill or region (points, records, segments, the
    /// result) — checked before allocation. The caller puts the remainder of the page memory limit.
    /// By default — no limit.
    pub memory: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            edges: 1 << 22,
            records: 1 << 25,
            work: u64::MAX,
            memory: u64::MAX,
        }
    }
}

/// The work of one fill or clip region.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Work {
    pub edges: usize,
    /// The row records, and beside them an eighth of the segments of the result where the clip is
    /// no rectangle, with the rows of a rectangle painted under it; the items and subpaths of a
    /// clip path that lies beside the old clip; the edges again for each further round of a search
    /// for a pixel; of a text clip that leaves no path, the segments of the outlines read.
    pub records: u64,
    /// An estimate of bytes of the working structures: points, records, rows, the result.
    pub memory: u64,
    /// Pixels inside the clip painted twice by the per-row variant (a narrow cut-out): the result
    /// does not repeat them, but gs composes them twice.
    pub double: u64,
    /// The subpaths without an area that [`crate::Coverage::Touched`] paints and gs does not.
    pub touched: usize,
    /// The need of the walk against the limits it was given ([`Need`]).
    pub need: Need,
}

/// The need of a walk: per kind, the least [`Limits::work`] and [`Limits::memory`] at which
/// every comparison of the walk against a limit derived from them passes. Each comparison
/// records its slack (its limit less its compared value) where it compares; the need is the
/// limit given less the smallest slack. Under limits at least the need in each kind every such
/// comparison passes with the same values, so the walk gives the same answer and work; under
/// less in a kind, one of them refuses in that kind.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Need {
    pub work: u64,
    pub memory: u64,
}

impl Need {
    /// The largest of each kind.
    pub fn max(self, other: Need) -> Need {
        Need {
            work: self.work.max(other.work),
            memory: self.memory.max(other.memory),
        }
    }

    /// The need against the limits `room` of an inner walk that ran under `limits`, each kind
    /// `room` less what was used before it, and needed `inner` of `limits`: per kind the room
    /// less the inner walk's smallest slack (`limits − inner`). Where a kind of `limits` is the
    /// room itself, that is `inner`; where it is the room less `used`, `inner + used`.
    pub(crate) fn within(room: &Limits, limits: &Limits, inner: Need) -> Need {
        Need {
            work: room
                .work
                .saturating_sub(limits.work.saturating_sub(inner.work)),
            memory: room
                .memory
                .saturating_sub(limits.memory.saturating_sub(inner.memory)),
        }
    }
}

impl Work {
    /// The work for the page count: edges plus records.
    pub fn total(&self) -> u64 {
        (self.edges as u64).saturating_add(self.records)
    }

    /// The largest of each field.
    pub fn max(self, other: Work) -> Work {
        Work {
            edges: self.edges.max(other.edges),
            records: self.records.max(other.records),
            memory: self.memory.max(other.memory),
            double: self.double.max(other.double),
            touched: self.touched.max(other.touched),
            need: self.need.max(other.need),
        }
    }
}

/// A rasterizer failure: the limit `what` (`edges`, `records`, `work`, `memory`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Limit {
        what: &'static str,
        need: u64,
        limit: u64,
    },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Limit { what, need, limit } => {
                write!(f, "{what} limit: need {need}, limit {limit}")
            }
        }
    }
}

impl std::error::Error for Error {}

pub(crate) fn check(what: &'static str, need: u64, limit: u64) -> Result<(), Error> {
    if need > limit {
        Err(Error::Limit { what, need, limit })
    } else {
        Ok(())
    }
}

/// [`check`] of `value` against `limit`, the walk's own [`Limits::work`] or [`Limits::memory`]: a
/// pass records the comparison's need in `need`, the limit less its slack `limit − value`, which is
/// `value`.
pub(crate) fn check_need(
    what: &'static str,
    value: u64,
    limit: u64,
    need: &mut u64,
) -> Result<(), Error> {
    check(what, value, limit)?;
    *need = (*need).max(value);
    Ok(())
}

/// Reserve memory for `count` elements; an OS refusal is the `memory` limit.
pub(crate) fn reserve<T>(vec: &mut Vec<T>, count: usize) -> Result<(), Error> {
    vec.try_reserve_exact(count).map_err(|_| Error::Limit {
        what: "memory",
        need: (count as u64).saturating_mul(std::mem::size_of::<T>() as u64),
        limit: 0,
    })
}
