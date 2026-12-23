//! The memory of the 'centre' rule: the peak of the fill allocations is no more than its estimate
//! `Work::memory` and the result with a growth reserve ×2 — rows, trapezoid groups and group keys
//! enter the estimate before allocation. The result in the limit check is estimated at 8 bytes per
//! point, and there are no fewer than two points per segment: no fewer than two results. The
//! counting allocator is only in this binary; `realloc` is counted as `alloc(new)`, then
//! `dealloc(old)`.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_raster::{Area, Coverage, Fill, Frame, Limits, Path, PixelRect, Rule, fill};

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(size: usize) {
    let now = CURRENT.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: each call is passed to the system allocator as is; the counters are atomic.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` was allocated by this same allocator with this `layout`.
        unsafe { System.dealloc(ptr, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `ptr` and `layout` are from this allocator; the new size is not 0.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            grow(new_size);
            CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// `stripes` strips 1 pixel wide through `rows` rows: each row has the same number of spans. With
/// `curves` — each strip has a degenerate curve (the row-by-row variant at flatness 0.5), without —
/// only segments (trapezoids).
fn stripes(stripes: u32, rows: u32, curves: bool) -> Path {
    let mut path = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let h = f64::from(rows);
    for k in 0..stripes {
        let x = f64::from(k) * 2.0 + 0.25;
        path.move_to(x, 0.0);
        path.line_to(x + 1.0, 0.0);
        path.line_to(x + 1.0, h);
        if curves {
            path.curve_to(x + 1.0, h, x, h, x, h);
        } else {
            path.line_to(x, h);
        }
        path.close();
    }
    path
}

#[test]
fn center_peak_within_estimate() {
    let (n, h) = (2_000u32, 1_000u32);
    let frame = Frame::new(2 * n + 8, h + 8).unwrap();
    let clip = Area::Rect(PixelRect {
        x0: 0,
        y0: 0,
        x1: (2 * n + 8) as i32,
        y1: (h + 8) as i32,
    });
    let limits = Limits::default();
    for (curves, flatness) in [(false, 1.0), (true, 0.5)] {
        let path = stripes(n, h, curves);
        let f = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::Center,
            variant: ifpdf_raster::Variant::Opaque,
            flatness,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        let base = CURRENT.load(Ordering::Relaxed);
        PEAK.store(base, Ordering::Relaxed);
        let (runs, work) = fill(&path, &f).unwrap();
        let peak = (PEAK.load(Ordering::Relaxed) - base) as u64;
        let bound = work.memory + 2 * runs.memory();
        eprintln!(
            "curves {curves}: peak {peak}, estimate {}, result {}, segments {}",
            work.memory,
            runs.memory(),
            runs.spans()
        );
        assert_eq!(runs.spans(), (n * h) as usize, "curves {curves}");
        assert!(peak <= bound, "curves {curves}: peak {peak} > {bound}");
    }
}
