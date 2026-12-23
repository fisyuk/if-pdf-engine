//! The work and memory of an edit — deterministically, by the counting allocator of this binary.
//! The allocated per call (the sum, bytes) and the peak of the live allocated grow with the work
//! of copies: the square of copies is seen as a number, not as a time. The tests go one at a time
//! (`serial`): the counter is shared per process.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use common::Doc;
use ifpdf_inks::plan;
use support::*;

/// An allocator that counts the allocated over all time, now and the largest.
struct Counting;

static TOTAL: AtomicUsize = AtomicUsize::new(0);
static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(bytes: usize) {
    TOTAL.fetch_add(bytes, Ordering::Relaxed);
    let now = CURRENT.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

fn shrink(bytes: usize) {
    CURRENT.fetch_sub(bytes, Ordering::Relaxed);
}

// SAFETY: all calls are passed to `System` unchanged; the counters only count.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the contract of `GlobalAlloc::alloc` is passed to `System` as is.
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
static ALLOCATOR: Counting = Counting;

static SERIAL: Mutex<()> = Mutex::new(());

/// Tests of this binary — one at a time: the allocator counter is shared.
fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Allocated per call of `f`: the sum of bytes and the peak of the live beyond the start.
fn measured<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let total = TOTAL.load(Ordering::Relaxed);
    let value = f();
    let spent = TOTAL.load(Ordering::Relaxed) - total;
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    (value, spent, peak)
}

/// Zh4: 4 DeviceN arrays of 25,000 different names each (10⁵ names); the peak of the allocated per
/// plan by the ticket `ticket` per name.
fn plan_peak_per_name(ticket: &ifpdf_inks::Ticket) -> usize {
    let (arrays, names) = (4u32, 25_000u32);
    let mut doc = Doc::one(b"0 0 10 10 re f", "<<>>").obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>",
    );
    for a in 0..arrays {
        let list: String = (0..names).map(|k| format!("/N{a}x{k} ")).collect();
        doc = doc.obj(
            10 + a,
            format!("[/DeviceN [{list}] /DeviceGray 100 0 R]").as_bytes(),
        );
    }
    let doc = open(&doc.bytes());
    let total = (arrays * names) as usize;
    let (planned, _, peak) = measured(|| plan(&doc, ticket));
    planned.expect("plan");
    eprintln!(
        "Zh4: {total} names, plan peak {peak} B, {} B per name",
        peak / total
    );
    peak / total
}

/// Zh4: an empty ticket — the plan builds no indexes of places and current names: the peak is not
/// more than 230 B per name (measured 191 B; with indexes — 264 B).
#[test]
fn empty_ticket_plan_memory_per_name() {
    let _serial = serial();
    let per_name = plan_peak_per_name(&ifpdf_inks::Ticket::default());
    assert!(per_name <= 230, "{per_name} B per name");
}
