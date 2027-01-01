//! The counting allocator of the growth tests, after `ifpdf-cos/tests/memory.rs`: the peak of the
//! memory a run holds, and the sum of all bytes it asks for, where copies show. The counters are of
//! the calling thread, so tests do not disturb each other.
#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static NOW: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

fn count(bytes: isize) {
    let _ = NOW.try_with(|now| {
        now.set(now.get() + bytes);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(now.get())));
    });
    if let Ok(bytes) = usize::try_from(bytes) {
        let _ = ASKED.try_with(|asked| asked.set(asked.get() + bytes));
    }
}

// SAFETY: every call goes to the system allocator unchanged; the counters allocate nothing.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, shape: Layout) -> *mut u8 {
        count(shape.size() as isize);
        // SAFETY: the contract of the caller.
        unsafe { System.alloc(shape) }
    }

    // `realloc` is the default one: an allocation, a copy and a release.
    unsafe fn dealloc(&self, at: *mut u8, shape: Layout) {
        count(-(shape.size() as isize));
        // SAFETY: the contract of the caller.
        unsafe { System.dealloc(at, shape) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The result of `run` and the peak of the memory it held above what was held before.
pub fn peak<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let before = NOW.get();
    PEAK.set(before);
    let result = run();
    (result, (PEAK.get() - before) as usize)
}

/// The result of `run` and the sum of the bytes it asked for.
pub fn asked<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let before = ASKED.get();
    let result = run();
    (result, ASKED.get() - before)
}

/// The bytes `run` asks for at twice both sizes are under 3 times those at `(n, m)`: a sum of the
/// two gives about 2, their product about 4.
pub fn grows_as_a_sum(name: &str, (n, m): (usize, usize), run: impl Fn(usize, usize) -> usize) {
    let (small, large) = (run(n, m), run(2 * n, 2 * m));
    let ratio = large as f64 / small as f64;
    println!("{name}: {small} at ({n}, {m}), {large} at twice both: {ratio:.2}");
    assert!(
        ratio < 3.0,
        "{name}: {small} bytes, then {large}: {ratio:.2}"
    );
}
