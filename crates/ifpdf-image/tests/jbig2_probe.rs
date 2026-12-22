//! The probe of brief S1-280-P3i, I4: the heap peak of `hayro-jbig2` 0.4 on two symbol dictionary
//! bombs, for a bound of symbol dictionaries from their header. A counting global allocator aborts
//! the process once the live heap passes the page's image work limit (`ifpdf-render`
//! `Limits::image_work`, 2^35), a watchdog thread after 300 s. `#[ignore]`, release, one bomb a
//! process, in the background:
//!
//! ```sh
//! cargo test --release -p ifpdf-image --test jbig2_probe -- --ignored --exact one_huge_symbol
//! cargo test --release -p ifpdf-image --test jbig2_probe -- --ignored --exact many_tall_symbols
//! ```
//!
//! The figures go to stderr and to `docs/tasks/S1-280-P3i/measurements.md`.

#![allow(unsafe_code)]

#[path = "jbig2_enc/mod.rs"]
mod enc;

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use enc::{Bits, Mq, contexts, integer, page_info, segment};
use hayro_jbig2::{DecodeSettings, Decoder, Page};

/// `ifpdf-render` `Limits::default().image_work`.
const LIMIT: usize = 1 << 35;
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

struct Null;

impl Decoder for Null {
    fn push_pixel(&mut self, _: bool) {}
    fn push_pixel_chunk(&mut self, _: bool, _: u32) {}
    fn next_line(&mut self) {}
}

/// Decodes `data` (lax, as the engine's first parse) and prints the peak and the time.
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
    let settings = DecodeSettings { strict: false };
    let outcome = match Page::new_embedded(data, None, &settings) {
        Ok(page) => page.decode(&mut Null).map_err(|e| format!("decode: {e}")),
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

/// Bomb 2: 2^20 − 16 symbols of the largest height classes. Huffman coding (tables B.4, B.2, B.1):
/// 16 height classes 65 520…65 535 high, each of 65 535 symbols 1 wide, each class's collective
/// bitmap coded by MMR as 65 535 white rows (the vertical mode V0, one bit a row).
#[test]
#[ignore]
fn many_tall_symbols() {
    const CLASSES: u32 = 16;
    const PER_CLASS: u32 = 65_535;
    let mut data = symbol_header(0x0001, false, 1, CLASSES * PER_CLASS);
    let mut bits = Bits::default();
    let mmr = vec![0xFFu8; 8192];
    for class in 0..CLASSES {
        // Height class delta, table B.4: 76 and above "11111" and 32 bits; 1 is "0".
        if class == 0 {
            bits.put(0b11111, 5);
            bits.put(u64::from(65_520u32 - 76), 32);
        } else {
            bits.put(0, 1);
        }
        // Width deltas, table B.2: 1 is "10", 0 is "0", OOB "111111".
        bits.put(0b10, 2);
        for _ in 1..PER_CLASS {
            bits.put(0, 1);
        }
        bits.put(0b11_1111, 6);
        // BMSIZE, table B.1: 272…65 807 is "110" and 16 bits.
        bits.put(0b110, 3);
        bits.put(mmr.len() as u64 - 272, 16);
        bits.align();
        for &b in &mmr {
            bits.put(u64::from(b), 8);
        }
    }
    data.extend(bits.out);
    let stream = [page_info(0, 1, 1), segment(1, 0, &[], &data)].concat();
    probe("2^20 - 16 symbols 1 wide, 65520..65535 high", &stream);
}
