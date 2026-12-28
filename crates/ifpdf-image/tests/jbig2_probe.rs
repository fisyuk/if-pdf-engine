//! The heap peak of `hayro-jbig2` without a budget on a symbol dictionary bomb. A counting
//! global allocator aborts the process once the live heap passes 2 GB, a watchdog thread after
//! 300 s. `#[ignore]`, release, in the background:
//!
//! ```sh
//! cargo test --release -p ifpdf-image --test jbig2_probe -- --ignored --exact one_huge_symbol
//! ```
//!
//!

#![allow(unsafe_code)]

#[path = "jbig2_enc/mod.rs"]
mod enc;

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use enc::{Mq, contexts, integer, page_info, segment};
use hayro_jbig2::{DecodeSettings, Page};

//
const LIMIT: usize = 1 << 31;
const WATCHDOG: Duration = Duration::from_secs(300);

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// Set before the abort message: what stderr allocates passes unchecked.
static ABORTING: AtomicBool = AtomicBool::new(false);

/// Writes `text` and `value` to stderr without allocating, then aborts.
fn abort_with(text: &[u8], value: usize) -> ! {
    ABORTING.store(true, Ordering::Relaxed);
    let mut digits = [0u8; 24];
    let mut at = digits.len();
    let mut v = value;
    loop {
        at -= 1;
        digits[at] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let mut err = std::io::stderr();
    let _ = err.write_all(text);
    let _ = err.write_all(&digits[at..]);
    let _ = err.write_all(b"\n");
    std::process::abort()
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = CURRENT.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        PEAK.fetch_max(now, Ordering::Relaxed);
        if now > LIMIT && !ABORTING.load(Ordering::Relaxed) {
            abort_with(b"probe: live heap past the image work limit, bytes: ", now);
        }
        // SAFETY: the `GlobalAlloc::alloc` contract is passed to `System` as is.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let now = CURRENT.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        PEAK.fetch_max(now, Ordering::Relaxed);
        if now > LIMIT && !ABORTING.load(Ordering::Relaxed) {
            abort_with(b"probe: live heap past the image work limit, bytes: ", now);
        }
        // SAFETY: as `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the pointer came from `System` with this layout.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if size >= layout.size() {
            let grow = size - layout.size();
            let now = CURRENT.fetch_add(grow, Ordering::Relaxed) + grow;
            PEAK.fetch_max(now, Ordering::Relaxed);
            if now > LIMIT && !ABORTING.load(Ordering::Relaxed) {
                abort_with(b"probe: live heap past the image work limit, bytes: ", now);
            }
        } else {
            CURRENT.fetch_sub(layout.size() - size, Ordering::Relaxed);
        }
        // SAFETY: as `alloc`.
        unsafe { System.realloc(pointer, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Decodes `data` (lax) and prints the peak and the time.
fn probe(name: &str, data: &[u8]) {
    std::thread::spawn(|| {
        std::thread::sleep(WATCHDOG);
        abort_with(
            b"probe: watchdog, live heap bytes: ",
            CURRENT.load(Ordering::Relaxed),
        );
    });
    let start = Instant::now();
    let before = CURRENT.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let settings = DecodeSettings {
        strict: false,
        memory_limit: None,
        cancel: None,
    };
    let outcome = match Page::new_embedded(data, None, &settings) {
        Ok(page) => page
            .decode()
            .map(|_| ())
            .map_err(|e| format!("decode: {e}")),
        Err(e) => Err(format!("parse: {e}")),
    };
    let peak = PEAK.load(Ordering::Relaxed) - before;
    eprintln!(
        "probe {name}: {} data bytes, outcome {outcome:?}, peak {peak} bytes ({:.1} MiB), {:.2} s",
        data.len(),
        peak as f64 / (1u64 << 20) as f64,
        start.elapsed().as_secs_f64()
    );
}

/// The header of a symbol dictionary (T.88 7.4.2.1.1): `flags`, AT pixels for arithmetic coding,
/// SDNUMEXSYMS, SDNUMNEWSYMS.
fn symbol_header(flags: u16, at: bool, exported: u32, new: u32) -> Vec<u8> {
    let mut data = flags.to_be_bytes().to_vec();
    if at {
        for (dx, dy) in enc::AT0 {
            data.push(dx as i8 as u8);
            data.push(dy as i8 as u8);
        }
    }
    data.extend_from_slice(&exported.to_be_bytes());
    data.extend_from_slice(&new.to_be_bytes());
    data
}

/// Bomb 1: one symbol of 65 535 × 65 535 in a few bytes. Arithmetic coding, template 0: the
/// height class delta 65 535 and the width delta 65 535 coded, the bitmap left to the data's end.
#[test]
#[ignore]
fn one_huge_symbol() {
    let mut data = symbol_header(0, true, 1, 1);
    let mut mq = Mq::new();
    integer(&mut mq, &mut contexts(512), Some(65_535));
    integer(&mut mq, &mut contexts(512), Some(65_535));
    data.extend(mq.finish());
    let stream = [page_info(0, 1, 1), segment(1, 0, &[], &data)].concat();
    probe("one 65535 x 65535 symbol", &stream);
}
