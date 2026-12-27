//! The memory of the cross-reference index of one open, reckoned and charged before it is
//! allocated. A row costs a file a fraction of a byte and the reader hundreds, so the counts of
//! [`Limits`] do not bound the memory; the allowance here grows with the length of the file, unless
//! [`Limits::by_length`] is off.
//!
//! The constants cover the peak of [`crate::File::open_with`], not what stays after it. The test
//! `reckoned_memory_covers_the_open` (`tests/memory.rs`) proves them.
use std::cell::Cell;

use crate::error::{Error, Limits, limit};

/// A row of a section, or a number the rebuild lists: the entry, its versions by sections and the
/// two public maps.
pub(crate) const ROW: usize = 150;
/// A body an entry points to: its header, extents and place.
pub(crate) const BODY: usize = 200;
/// A compressed object of an `/ObjStm` read on opening.
pub(crate) const MEMBER: usize = 40;
/// An `/ObjStm` read on opening, beside its members and its own row and body.
pub(crate) const CONTAINER: usize = 64;
/// A body outside the sections.
pub(crate) const ORPHAN: usize = 100;
/// The last body of a number in the rebuild.
pub(crate) const WINNER: usize = 36;
/// What a stream takes in the rebuild above any other body.
pub(crate) const REBUILT_STREAM: usize = 28;
/// A header, `trailer` or `startxref` found by the scan.
pub(crate) const POSITION: usize = 140;
/// `endstream` or `endobj` found by the scan.
pub(crate) const KEYWORD: usize = 25;
/// A row of the sections kept before a broken `/Prev`.
pub(crate) const KEPT: usize = 60;
/// A resolved indirect `/Length`.
pub(crate) const LENGTH: usize = 320;
/// A warning or a refusal kept for one row or one body, with its text.
pub(crate) const WARNING: usize = 640;

// The densest file of the writer, compressed objects of a few bytes, opens at every count that
// `Limits::entries` allows.
const _: () = assert!(ROW + MEMBER <= 250);
// 5,000,000 bodies of a classic file open within the default `Limits::index_bytes`, 2^31.
const _: () = assert!(ROW + BODY <= (1 << 31) / 5_000_000);

/// The allowance of a file of any length.
const BASE: usize = 128 * 1024 * 1024;
/// The allowance per byte of the file. The densest output of the writer has 4.6 bytes per object.
const PER_BYTE: usize = 64;

/// What one open has charged; the attempts of an open share it.
#[derive(Debug)]
pub(crate) struct Ledger {
    allowance: usize,
    /// [`Limits::by_length`]: the text of a refusal names the length only then.
    by_length: bool,
    used: Cell<usize>,
    #[cfg(any(test, feature = "testing"))]
    highest: Cell<usize>,
}

impl Ledger {
    /// The ledger of a file of `length` bytes.
    pub(crate) fn new(limits: &Limits, length: usize) -> Self {
        let share = length.saturating_mul(PER_BYTE).saturating_add(BASE);
        let allowance = if limits.by_length {
            share.min(limits.index_bytes)
        } else {
            limits.index_bytes
        };
        Self {
            allowance,
            by_length: limits.by_length,
            used: Cell::new(0),
            #[cfg(any(test, feature = "testing"))]
            highest: Cell::new(0),
        }
    }

    /// Charge `count` things of `bytes` each, claimed at the offset `at`.
    pub(crate) fn charge(&self, bytes: usize, count: usize, at: usize) -> Result<(), Error> {
        let used = bytes.saturating_mul(count).saturating_add(self.used.get());
        if used > self.allowance {
            let text = if self.by_length {
                "the cross-reference index needs more memory than index_bytes or the file length \
                 allows"
            } else {
                "the cross-reference index needs more memory than index_bytes allows"
            };
            return Err(limit(text).offset(at));
        }
        self.used.set(used);
        #[cfg(any(test, feature = "testing"))]
        self.highest.set(self.highest.get().max(used));
        Ok(())
    }

    pub(crate) fn used(&self) -> usize {
        self.used.get()
    }

    /// The memory of a failed attempt is freed; `kept` bytes of it go on to the next one.
    pub(crate) fn back_to(&self, kept: usize) {
        self.used.set(kept);
    }

    /// The highest sum charged at one time.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn highest(&self) -> usize {
        self.highest.get()
    }
}
