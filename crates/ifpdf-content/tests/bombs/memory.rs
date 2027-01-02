//! The memory check of `tests/bombs.rs` and of the test over the stand corpus: a counting allocator and the
//! bound of its peak by the memory estimate of a page run.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use ifpdf_content::{Interpreter, NoSink, Outcome, Spent};
use ifpdf_model::{Error, Page as DocPage};

/// An allocator that counts what is allocated now and the largest.
pub struct Counting;

pub static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub static PEAK: AtomicUsize = AtomicUsize::new(0);

/// All that was allocated, also what was given back since: what is copied shows here alone.
pub static SUM: AtomicUsize = AtomicUsize::new(0);

pub fn grow(bytes: usize) {
    SUM.fetch_add(bytes, Ordering::Relaxed);
    let now = CURRENT.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

pub fn shrink(bytes: usize) {
    CURRENT.fetch_sub(bytes, Ordering::Relaxed);
}

// SAFETY: all calls are passed to `System` unchanged; the counters only count.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the contract of `GlobalAlloc::alloc` is passed to `System` as it is.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as for `alloc`.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            grow(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the block was allocated by this same allocator with the same `layout`.
        unsafe { System.dealloc(pointer, layout) };
        shrink(layout.size());
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: as for `dealloc` and `alloc`.
        let moved = unsafe { System.realloc(pointer, layout, size) };
        if !moved.is_null() {
            if size >= layout.size() {
                grow(size - layout.size());
            } else {
                shrink(layout.size() - size);
            }
        }
        moved
    }
}

#[global_allocator]
pub static ALLOCATOR: Counting = Counting;

pub static SERIAL: Mutex<()> = Mutex::new(());

/// The tests of this binary go one at a time: the allocator counter is shared.
pub fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The factor and the reserve of the memory check: chosen by the measurement of the bombs and the
/// corpus.
pub const K: usize = 3;

pub const C: usize = 16 * 1024 * 1024;

/// A page run (`run` without a sink or `inks`) with the memory check.
pub fn measured(
    page: &DocPage<'_>,
    interpreter: &Interpreter<'_>,
    file: usize,
    inks: bool,
) -> Result<Outcome, Error> {
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, spent) = if inks {
        interpreter.inks_measured(page)
    } else {
        interpreter.run_measured(page, &mut NoSink)
    };
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    check_memory(peak, &spent, file);
    result
}

/// The peak of the allocated is not more than `K × (the memory estimate + the decompression + the
/// file) + C`.
pub fn check_memory(peak: usize, spent: &Spent, file: usize) {
    let basis = spent.memory + spent.decoded + file;
    let budget = K * basis + C;
    eprintln!(
        "memory: peak {peak}, estimate {}, decompression {}, file {file}, peak / base {:.2}",
        spent.memory,
        spent.decoded,
        peak as f64 / basis.max(1) as f64
    );
    assert!(
        peak <= budget,
        "the allocation peak {peak} is more than {K} × ({} + {} + {file}) + {C} = {budget}: memory beyond \
         the estimate",
        spent.memory,
        spent.decoded
    );
}
