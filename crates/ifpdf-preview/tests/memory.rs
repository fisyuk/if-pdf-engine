//! What `proof_image_max_k` holds. The reference is `render_rows` of the same options into a sink
//! that drops its rows, with `limits.memory` less `own_memory` as the preview's loop over k sets
//! it (one pass in both). The new function may hold on top of it the image and buffers of a few
//! rows: its live peak is at most the reference's plus w × h × channels plus 1 MiB, and the blocks
//! of at least w × h bytes allocated during the call are the reference's plus one (the image). A
//! whole composite, ink composite, alpha or sRGB, or a copy of the image, kept or dropped before
//! the return, is one block more.
//!
//! `proof_rows_max_k` and `device_rows_max_k` into a consumer that drops its rows hold no image.
//! Against the same kind of reference (for the device, `render_rows` with `device_max_k`'s options
//! and `limits.memory` less `device_memory`) the large blocks are the reference's, and the live
//! peak is at most the reference's plus the row buffers plus 1 MiB.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_model::{Bytes, Document, Limits};
use ifpdf_preview::{
    ImageRows, PreviewOptions, Samples, device_memory, device_rows_max_k, own_memory,
    proof_image_max_k, proof_rows_max_k,
};
use ifpdf_render::{Bits, Error, Options, Plates, Process, Profiles, geometry, render_rows};

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// Blocks of at least `LARGE` bytes allocated (`usize::MAX`: none counted).
static LARGE: AtomicUsize = AtomicUsize::new(usize::MAX);
static BLOCKS: AtomicUsize = AtomicUsize::new(0);

fn grow(size: usize) {
    let now = CURRENT.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(now, Ordering::Relaxed);
    if size >= LARGE.load(Ordering::Relaxed) {
        BLOCKS.fetch_add(1, Ordering::Relaxed);
    }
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

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the same `layout` as the caller's.
        let p = unsafe { System.alloc_zeroed(layout) };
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

/// The measured calls run one at a time: the counters are global.
static SERIAL: Mutex<()> = Mutex::new(());

/// The live peak above the start and the large blocks allocated during `f`.
fn measured<T>(large: usize, f: impl FnOnce() -> T) -> (T, usize, usize) {
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    BLOCKS.store(0, Ordering::Relaxed);
    LARGE.store(large, Ordering::Relaxed);
    let out = f();
    LARGE.store(usize::MAX, Ordering::Relaxed);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    (out, peak, BLOCKS.load(Ordering::Relaxed))
}

/// One page of 1500 × 1500 pt with the four process plates painted.
fn pdf() -> Vec<u8> {
    let content = "0.6 0 0 0 k 0 0 1500 900 re f 0 0.5 0 0 k 300 200 1000 1200 re f \
        0 0 0.7 0 k 100 600 1300 700 re f 0 0 0 0.4 k 0 0 700 1500 re f \
        0 0 0 1 K 9 w 20 20 m 1480 1480 l S";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1500 1500] /Contents 4 0 R >>".to_string(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        ),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn open() -> Document {
    Document::open(Bytes::from(pdf()), &Limits::default()).unwrap()
}

fn check(samples: Samples) {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let transparent = samples == Samples::Rgba;
    let mut render = Options::new(72);
    render.limits.memory = ifpdf_host::LIBRARY_MEMORY;
    render.threads = 1;
    let o = PreviewOptions {
        render,
        antialias: false,
        transparent,
        keep_faint: false,
        target: None,
    };
    let (w, h) = {
        let doc = open();
        let page = doc.page(1).unwrap().unwrap();
        let size = geometry(&page, &o.render).unwrap().value;
        (size.width as usize, size.height as usize)
    };
    let large = w * h;
    // The reference: the render as the preview's loop over k draws it at k = 1.
    let (passes, reference, reference_blocks) = {
        let doc = open();
        let page = doc.page(1).unwrap().unwrap();
        let mut options = o.render.clone();
        options.bits = Bits::Eight;
        options.smooth_mask = false;
        options.limits.memory -= own_memory(w as u32, h as u32, transparent);
        measured(large, || {
            let mut passes = 0u32;
            let mut sink = |_y0: u32, _rows: Plates| {
                passes += 1;
                Ok(())
            };
            render_rows(&doc, &page, &options, &mut sink).unwrap();
            passes
        })
    };
    assert_eq!(passes, 1, "{samples:?}: the reference takes one pass");
    let doc = open();
    let page = doc.page(1).unwrap().unwrap();
    let (proof, peak, blocks) = measured(large, || {
        proof_image_max_k(&doc, &page, &o, 1, samples).unwrap()
    });
    assert_eq!(
        (proof.image.width as usize, proof.image.height as usize),
        (w, h)
    );
    let bound = reference + large * samples.channels() + (1 << 20);
    assert!(
        peak <= bound,
        "{samples:?}: the live peak {peak} is above {bound} (the reference {reference})"
    );
    assert_eq!(
        blocks,
        reference_blocks + 1,
        "{samples:?}: large blocks against the reference's {reference_blocks} and the image"
    );
}

#[test]
fn rgb_holds_the_image_only() {
    check(Samples::Rgb);
}

#[test]
fn rgba_holds_the_image_only() {
    check(Samples::Rgba);
}

#[test]
fn gray_holds_the_image_only() {
    check(Samples::Gray);
}

/// A consumer that drops its rows.
struct Dropped;

impl ImageRows for Dropped {
    fn begin(&mut self, _k: u8, _w: u32, _h: u32, _samples: Samples) -> Result<(), Error> {
        Ok(())
    }

    fn row(&mut self, _row: &[u8]) -> Result<(), Error> {
        Ok(())
    }
}

/// The options of a rows test at k = 1: one thread, the library's memory; with `Rgb` the sRGB
/// output profile.
fn rows_options(process: Process) -> PreviewOptions {
    let mut render = Options::new(72);
    render.limits.memory = ifpdf_host::LIBRARY_MEMORY;
    render.threads = 1;
    if process == Process::Rgb {
        let profile = |bytes: &[u8]| std::sync::Arc::<[u8]>::from(bytes);
        let srgb = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
        render.profiles = Profiles::new(
            profile(include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")),
            profile(srgb),
            profile(include_bytes!(
                "../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"
            )),
            profile(srgb),
        );
    }
    render.process = process;
    PreviewOptions {
        render,
        antialias: false,
        transparent: false,
        keep_faint: false,
        target: None,
    }
}

/// The live peak and large blocks of `render_rows` with `options` into a dropping sink: one pass.
fn reference(options: &Options, large: usize) -> (usize, usize) {
    let doc = open();
    let page = doc.page(1).unwrap().unwrap();
    let (passes, peak, blocks) = measured(large, || {
        let mut passes = 0u32;
        let mut sink = |_y0: u32, _rows: Plates| {
            passes += 1;
            Ok(())
        };
        render_rows(&doc, &page, options, &mut sink).unwrap();
        passes
    });
    assert_eq!(passes, 1, "the reference takes one pass");
    (peak, blocks)
}

/// The grid of the page at `o`.
fn grid(o: &PreviewOptions) -> (usize, usize) {
    let doc = open();
    let page = doc.page(1).unwrap().unwrap();
    let size = geometry(&page, &o.render).unwrap().value;
    (size.width as usize, size.height as usize)
}

/// Asserts the rows path's peak and blocks against the reference's, with `buffers` the row
/// buffers it may hold.
fn rows_hold_no_image(
    name: &str,
    measured: (usize, usize),
    reference: (usize, usize),
    buffers: usize,
) {
    let (peak, blocks) = measured;
    let bound = reference.0 + buffers + (1 << 20);
    assert!(
        peak <= bound,
        "{name}: the live peak {peak} is above {bound} (the reference {})",
        reference.0
    );
    assert_eq!(
        blocks, reference.1,
        "{name}: large blocks against the reference's"
    );
}

#[test]
fn proof_rows_hold_no_image() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let o = rows_options(Process::Cmyk);
    let (w, h) = grid(&o);
    let large = w * h;
    let mut options = o.render.clone();
    options.bits = Bits::Eight;
    options.smooth_mask = false;
    options.limits.memory -= own_memory(w as u32, h as u32, false);
    let reference = reference(&options, large);
    let doc = open();
    let page = doc.page(1).unwrap().unwrap();
    let (rows, peak, blocks) = measured(large, || {
        proof_rows_max_k(&doc, &page, &o, 1, Samples::Rgb, &mut Dropped).unwrap()
    });
    assert_eq!(rows.k, 1);
    // P1's bound 2 for RGB without alpha: a row of C, M, Y, K (4·w) and the composer's rows
    // (9 + P)·w with P = 4 plates.
    rows_hold_no_image("proof", (peak, blocks), reference, (4 + 9 + 4) * w);
}

#[test]
fn device_rows_hold_no_image() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let o = rows_options(Process::Rgb);
    let (w, h) = grid(&o);
    let large = w * h;
    let channels = Samples::Rgb.channels();
    let mut options = o.render.clone();
    options.bits = Bits::Eight;
    options.smooth_mask = false;
    options.alpha = o.transparent;
    options.limits.memory -= device_memory(w as u32, h as u32, channels);
    let reference = reference(&options, large);
    let doc = open();
    let page = doc.page(1).unwrap().unwrap();
    let (rows, peak, blocks) = measured(large, || {
        device_rows_max_k(&doc, &page, &o, 1, &mut Dropped).unwrap()
    });
    assert_eq!(rows.k, 1);
    // The averager's line buffer (k·w·channels at k = 1), its row sums 4·w·channels and the
    // output row w·channels.
    let buffers = w * channels + 4 * w * channels + w * channels;
    rows_hold_no_image("device", (peak, blocks), reference, buffers);
}
