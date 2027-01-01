//! The live peak of a budget render. A counting global allocator, as in `bombs.rs` (`realloc`
//! counted as `alloc(new)`, then `dealloc(old)`); the tests run one at a time, the peak counter is
//! shared.
//!
//! A page of 1500 × 1500 px with 4 plates and a record of a few hundred commands, far below the
//! raster: with `pass_bytes` about an eighth of the one-pass buffers the budget render's live peak
//! is at most half the memory plan's (`pass_bytes` 0, one pass). The pixels are the same either
//! way (T3, `bands.rs`); this catches planes, bands or the compositor page buffer allocated for
//! the whole page in the budget mode, and the record cloned per pass. The served memory plan
//! (B = `u64::MAX`, `limits.memory` for four passes of today's plan) holds at most today's peak
//! at that memory, with 5 % and 1 MiB of margin.
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::robust::on_device;
use common::*;
use ifpdf_render::{Options, Process};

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

/// One at a time: the peak counter is shared.
static SERIAL: Mutex<()> = Mutex::new(());

/// The page side in pixels at 72 ppi.
const SIDE: u64 = 1500;

/// A few hundred commands over the page: rectangles in four inks and a stroked diagonal.
fn content() -> String {
    let mut content = String::from("0 0 1 0 k 0 0 1500 1500 re f ");
    for i in 0..300u64 {
        let ink = ["1 0 0 0", "0 1 0 0", "0 0 0 1", "0.2 0.5 0 0.1"][(i % 4) as usize];
        content.push_str(&format!(
            "{ink} k {} {} 40 30 re f ",
            (i * 37) % 1450,
            (i * 53) % 1460
        ));
    }
    content.push_str("1 0 0 0 K 6 w 10 10 m 1490 1490 l S");
    content
}

/// The live peak of a streaming render into a sink that drops its rows, above the live bytes
/// before it, and the sink calls.
fn peak(doc: &ifpdf_model::Document, options: &Options) -> (usize, u32) {
    let page = doc.page(1).expect("page 1").expect("page");
    let mut calls = 0u32;
    let mut drop_rows = |_: u32, _: ifpdf_render::Plates| {
        calls += 1;
        Ok(())
    };
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let result = ifpdf_render::render_rows(doc, &page, options, &mut drop_rows);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    result.expect("rows");
    (peak, calls)
}

/// The budget render's live peak against the memory plan's; `row` — the bytes of a pass row by
/// the plan (the plates twice and the compositor page buffer).
fn half_of_plan(doc: &ifpdf_model::Document, row: u64) {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut options = Options::new(72);
    options.threads = 2;
    let (plan, one) = peak(doc, &options);
    options.pass_bytes = SIDE * row / 8;
    let (budget, passes) = peak(doc, &options);
    assert!(one == 1 && passes >= 8, "passes {one}, {passes}");
    assert!(
        budget * 2 <= plan,
        "the budget render's peak {budget} > half the memory plan's {plan}"
    );
}

/// Fills and a stroke without transparency: a row is the 4 plates twice.
#[test]
fn budget_peak_fills() {
    let pdf = Pdf::new("0 0 1500 1500", &content());
    half_of_plan(&open(&pdf.bytes()), SIDE * 4 * 2);
}

/// The same under a transparency group at `/ca 0.5` over half the page: a row adds the
/// compositor page buffer (4 process channels and an alpha, a byte each).
#[test]
fn budget_peak_group() {
    let mut pdf = Pdf::new("0 0 1500 1500", "0 0 1 0 k 0 0 1500 1500 re f /G gs /Fm Do");
    pdf.resources = "/ExtGState << /G << /ca 0.5 >> >> /XObject << /Fm 5 0 R >>".into();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 1500 750] /Group << /S /Transparency >>",
        content().as_bytes(),
    ));
    half_of_plan(&open(&pdf.bytes()), SIDE * (4 * 2 + 5));
}

/// The phase A reserve a of the plan: the glyph cache, FreeType, the colour caches and
/// `image_bytes`, as `a_memory` of `ifpdf-render`. The main rule takes R = ⌊(memory − a) / (row +
/// ⌊row / 3⌋)⌋ (a pass row and its resident share) only from the ceilings C and two rows (decision
/// 2), C adding the clip cache, the image colour cache and codec memory, 1.4 GB at the defaults.
/// Those three are set to 256 bytes here (C − a = 768, below two rows of every page that calls
/// this), so a memory of a and R such rows plans R rows as before.
///
fn a_memory(o: &mut Options) -> u64 {
    o.limits.clip_cache = 256;
    o.limits.image_cache = 256;
    o.limits.codec_memory = 256;
    [
        o.fonts.cache as u64,
        o.fonts.memory as u64,
        o.color.cache as u64,
        o.limits.image_bytes,
    ]
    .iter()
    .fold(0u64, |a, b| a.saturating_add(*b))
}

/// The served memory plan: fills and a stroke with `limits.memory` for four passes of 375 rows
/// by today's plan; with B = `u64::MAX` the live peak stays within today's at that memory.
#[test]
fn memory_plan_peak() {
    let doc = open(&Pdf::new("0 0 1500 1500", &content()).bytes());
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut options = Options::new(72);
    options.threads = 2;
    let row = SIDE * 4 * 2;
    options.limits.memory = a_memory(&mut options) + 375 * (row + row / 3);
    let (plan, passes) = peak(&doc, &options);
    options.pass_bytes = u64::MAX;
    let (served, calls) = peak(&doc, &options);
    assert!(passes == 4 && calls > passes, "passes {passes}, {calls}");
    assert!(
        served as u64 <= plan as u64 * 105 / 100 + (1 << 20),
        "the served memory plan's peak {served} > today's {plan}"
    );
}

/// The ceilings of `mib_a` in `ifpdf-separate`'s `tests/bombs.rs`: every phase A ceiling 1 MiB.
fn mib_a(options: &mut Options) {
    options.limits.clip_cache = 1 << 20;
    options.limits.image_cache = 1 << 20;
    options.limits.image_bytes = 1 << 20;
    options.limits.codec_memory = 1 << 20;
    options.fonts.cache = 1 << 20;
    options.fonts.memory = 1 << 20;
    options.color.cache = 1 << 20;
}

/// The outcome of a one-pass render ([`ifpdf_render::render_measured`]: no plan, no retry) and
/// its live peak above the live bytes before it.
fn measured(
    doc: &ifpdf_model::Document,
    options: &Options,
) -> (Result<ifpdf_render::Rendered, ifpdf_render::Error>, u64) {
    let page = doc.page(1).expect("page 1").expect("page");
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, _, _) = ifpdf_render::render_measured(doc, &page, options);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    (result, peak as u64)
}

/// The headers of a progressive gray `w × h` JPEG and of its first DC scan, without entropy data
/// (`bare_jpeg` of `image_bombs.rs`): libjpeg makes the coefficient buffer of w · h / 64 blocks of
/// 64 two-byte coefficients, then reaches the end of the data.
fn bare_progressive(w: u16, h: u16) -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00];
    j.extend_from_slice(&[1u8; 64]);
    j.extend_from_slice(&[0xFF, 0xC2, 0x00, 11, 8]);
    j.extend_from_slice(&h.to_be_bytes());
    j.extend_from_slice(&w.to_be_bytes());
    j.extend_from_slice(&[1, 1, 0x11, 0x00]);
    for class in [0x00u8, 0x10] {
        j.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, class, 1]);
        j.extend_from_slice(&[0u8; 15]);
        j.push(0);
    }
    j.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 0, 0, 0xFF, 0xD9]);
    j
}

/// A 200 × 200 pt page (planes under 1 MiB at 72 ppi) with the image `dict`, `data` over it;
/// `objects` follow the image as objects 6, 7, ….
fn image_page(dict: &str, data: &[u8], objects: &[Vec<u8>]) -> ifpdf_model::Document {
    let mut pdf = Pdf::new("0 0 200 200", "q 200 0 0 200 0 0 cm /Im Do Q");
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!("/Type /XObject /Subtype /Image {dict}"),
        data,
    ));
    pdf.objects.extend_from_slice(objects);
    open(&pdf.bytes())
}

/// The limit holds near it, for one counted part of X bytes. At `memory` 4 GiB the render gives P =
/// `Spent::memory` less `Spent::color.memory` (the colour caches, in the phase A reserve and
/// outside the live checks, decision 5, are added to `Spent::memory` at the render's end); at P it
/// is `Ok` with the same plates, at P − 1 it is `Limit memory`, and at both the counted peak is
/// within `memory` and 1 MiB (the margin of `memory_plan_peak` for bytes outside the estimate). At
/// 4 GiB the counted peak is at least P − X / 2. Catches a counted part allocated before its check
/// or outside the counter (the peak passes the limit by the part) and a part counted twice (P
/// passes the counted peak by X). `beside`: the bytes of P counted outside the checks, 0 but for an
/// image with its own mask, whose compositor planes of this page (any `/SMask`, not JPX alone) are
/// added after the last check: the refusal is then at P − 1 − `beside`.
///
fn limit_holds(name: &str, doc: &ifpdf_model::Document, x: u64, beside: u64) {
    let mut options = Options::new(72);
    options.threads = 1;
    mib_a(&mut options);
    options.limits.image_bytes = 256 << 20;
    options.limits.image_cache = 256 << 20;
    options.limits.codec_memory = 256 << 20;
    options.limits.memory = 4 << 30;
    let (full, top) = measured(doc, &options);
    let full = full.unwrap_or_else(|e| panic!("{name} at 4 GiB: {e:?}"));
    let p = full.spent.memory - full.spent.color.memory;
    eprintln!(
        "{name}: P {p}, counted peak {top}, P − counted peak {}",
        p as i64 - top as i64
    );
    assert!(
        top + x / 2 >= p,
        "{name}: counted peak {top} below P {p} − X / 2, X {x}"
    );
    for memory in [p, p - 1 - beside] {
        options.limits.memory = memory;
        let (got, top) = measured(doc, &options);
        if memory == p {
            let got = got.unwrap_or_else(|e| panic!("{name} at P: {e:?}"));
            assert!(got.plates == full.plates, "{name} at P: other plates");
        } else {
            assert!(
                matches!(got, Err(ifpdf_render::Error::Limit { what: "memory", .. })),
                "{name} at P − 1 − {beside}: {:?}",
                got.map(|r| r.spent.memory)
            );
        }
        assert!(
            top <= memory + (1 << 20),
            "{name} at {memory}: counted peak {top}"
        );
    }
}

/// The refusal of a page in memory names every buffer of the page: at `need` − 1 it is refused, at
/// `need` and the ceilings of phase A drawn, and the peak is at least `need`. Plain: the plates (4
/// bytes a pixel); under a transparency group: the compositor's page buffer that holds them (5
/// bytes); each with the mask of "smooth colour" (a byte) and without. A page group of another
/// space than the device's also takes the output planes of its conversion: an RGB one on CMYK
/// plates 3 + 4 bytes, without its alpha, a CMYK one on an RGB device 5 + 3; an RGB proof profile
/// takes what an RGB group does. The pages are so large that each part left out is more than the
/// ceilings. Catches a first refusal by a part of the buffers, after which the compositor refuses
/// again.
#[test]
fn need_of_a_whole_page_is_enough() {
    const SIDE: u64 = 2000;
    let plain = Pdf::new("0 0 2000 2000", &content());
    let composed = |group: &str| {
        let mut pdf = Pdf::new("0 0 2000 2000", &format!("/G gs {}", content()));
        pdf.resources = "/ExtGState << /G << /ca 0.5 >> >>".into();
        pdf.page.push_str(group);
        pdf
    };
    let rgb = " /Group << /S /Transparency /CS /DeviceRGB >>";
    let cmyk = " /Group << /S /Transparency /CS /DeviceCMYK >>";
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // `first`: every buffer is there from the start, so `need` − 1 is refused before the raster.
    for (name, pdf, process, pixel, first) in [
        ("plain", plain, Process::Cmyk, 4, true),
        ("composed", composed(""), Process::Cmyk, 5, true),
        ("RGB group", composed(rgb), Process::Cmyk, 7, false),
        ("CMYK group", composed(cmyk), Process::Rgb, 8, false),
        ("RGB proof", composed(""), Process::Cmyk, 7, false),
    ] {
        let doc = open(&pdf.bytes());
        for smooth in [false, true] {
            let mut options = on_device(&Options::new(72), process);
            options.threads = 1;
            options.smooth_mask = smooth;
            if name == "RGB proof" {
                let mut keys = ifpdf_color::Overrides::default();
                keys.proof = Some(Arc::from(SRGB));
                options.keys.color = Some(Arc::new(keys));
            }
            mib_a(&mut options);
            let refused = |options: &Options| match measured(&doc, options).0 {
                Err(ifpdf_render::Error::Limit {
                    what: "memory",
                    need,
                    ..
                }) => need,
                other => panic!("{name}: {:?}", other.map(|r| r.spent.memory)),
            };
            options.limits.memory = 1;
            let need = refused(&options);
            assert_eq!(need, SIDE * SIDE * (pixel + u64::from(smooth)), "{name}");
            options.limits.memory = need - 1;
            let again = refused(&options);
            assert!(!first || again == need, "{name}: {again}, not {need}");
            // The seven ceilings of `mib_a`.
            options.limits.memory = need + (7 << 20);
            let (drawn, peak) = measured(&doc, &options);
            drawn.unwrap_or_else(|e| panic!("{name} at need and ceilings: {e:?}"));
            assert!(peak >= need, "{name}: need {need}, peak {peak}");
        }
    }
}

/// T2 (a): a progressive DCT gray 4096 × 4096, X its coefficient buffer, 32 MiB.
#[test]
fn limit_holds_dct() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = image_page(
        "/Width 4096 /Height 4096 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode",
        &bare_progressive(4096, 4096),
        &[],
    );
    limit_holds("DCT", &doc, 32 << 20, 0);
}

/// T2 (b): the JPX gray 8192 × 4096, X its planes of 4 bytes a sample, 128 MiB.
#[test]
fn limit_holds_jpx() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = image_page(
        "/Width 8192 /Height 4096 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode",
        include_bytes!("fixtures/jpx_gray8_8192x4096.jp2"),
        &[],
    );
    limit_holds("JPX", &doc, 128 << 20, 0);
    // The same size with an opacity channel, drawn by two decodes of the stream: the opacity, a
    // component alone, then both components. Catches both alive at once (the counted peak passes the
    // limit) and the first one's memory not given back (P passes the counted peak).
    let doc = image_page(
        "/Width 8192 /Height 4096 /SMaskInData 1 /Filter /JPXDecode",
        include_bytes!("fixtures/jpx_gray_alpha_8192x4096.jp2"),
        &[],
    );
    limit_holds("JPX with opacity", &doc, 128 << 20, 1 << 20);
}

/// T2 (c): an 8-bit DeviceN image of 10 colourants, 1024 × 1024, whose spots become plates: X the
/// image colour cache, 2^16 slots of 10 · 4 + 14 · 3 + 1 = 83 bytes.
#[test]
fn limit_holds_image_colour_cache() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let names: String = (1..=10).map(|i| format!("/S{i} ")).collect();
    let data: Vec<u8> = (0..10 * 1024 * 1024u32)
        .map(|i| (i.wrapping_mul(7) % 251) as u8)
        .collect();
    let domain = "0 1 ".repeat(10);
    let doc = image_page(
        &format!(
            "/Width 1024 /Height 1024 /ColorSpace [/DeviceN [{names}] /DeviceCMYK 6 0 R] \
             /BitsPerComponent 8"
        ),
        &data,
        &[stream(
            &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
            b"{ pop pop pop pop pop pop }",
        )],
    );
    limit_holds("image colour cache", &doc, (1 << 16) * 83, 0);
}

/// Whether `rows`, a pass from row `y0`, are those rows of `whole`.
fn same_rows(whole: &ifpdf_render::Plates, y0: u32, rows: &ifpdf_render::Plates) -> bool {
    let width = whole.width as usize;
    let (from, to) = (y0 as usize * width, (y0 + rows.height) as usize * width);
    whole.planes.len() == rows.planes.len()
        && whole.planes.iter().zip(&rows.planes).all(|(w, r)| {
            w.name == r.name
                && match (&w.samples, &r.samples) {
                    (ifpdf_render::Samples::U8(w), ifpdf_render::Samples::U8(r)) => {
                        w[from..to] == r[..]
                    }
                    _ => false,
                }
        })
}

/// The retry takes a codec refusal. A streaming render of an opaque 4096² px page with T2 (a)'s
/// image over it, the `mib_a` ceilings with `image_bytes` 1 MiB above the image's output and
/// `codec_memory` 256 MiB. `memory` M lies in the fallback band (below the ceilings and two rows),
/// R = ⌊M / row⌋ rows, and room(R) < W ≤ room(⌊R / 2⌋), room(r) = M − r · L − out less the bytes
/// before the pass, L the plates once a row: the first pass's decode is refused by W, the retry at
/// R / 2 decodes. `Ok`, the plates of a one-pass render, more passes than planned, the counted
/// peak within M and 1 MiB. Catches W's refusal raised with a kind the retry does not take.
///
#[test]
fn codec_refusal_is_retried() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let side = 4096u64;
    let mut pdf = Pdf::new("0 0 4096 4096", "q 4096 0 0 4096 0 0 cm /Im Do Q");
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 4096 /Height 4096 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /DCTDecode",
        &bare_progressive(4096, 4096),
    ));
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(72);
    options.threads = 1;
    let whole = ifpdf_render::render(&doc, &page, &options).expect("one pass");
    assert_eq!((whole.plates.width, whole.plates.planes.len()), (4096, 4));
    mib_a(&mut options);
    // The output, gray 8-bit; W by `working_bytes` of `ifpdf-image`: the coefficient buffer, 32
    // KiB and the main buffer of 8 rows; L the four plates once, a row the plates twice.
    let out = side * side;
    let w = (32 << 20) + (32 << 10) + 8 * side;
    let (l, row) = (4 * side, 8 * side);
    options.limits.image_bytes = out + (1 << 20);
    options.limits.codec_memory = 256 << 20;
    let m = 5 * (w + out) / 3;
    options.limits.memory = m;
    let r = m / row;
    let ceilings = [
        options.limits.clip_cache,
        options.fonts.cache as u64,
        options.fonts.memory as u64,
        options.limits.image_cache,
        options.color.cache as u64,
        options.limits.image_bytes,
        options.limits.codec_memory,
    ]
    .iter()
    .sum::<u64>();
    let room = |rows: u64| m - rows * l - out;
    eprintln!("T3: L {l}, W {w}, out {out}, M {m}, R {r}");
    assert!(
        m < ceilings + 2 * row && side * row > m,
        "the fallback band"
    );
    assert!(room(r) < w && w <= room(r / 2), "room(R) < W ≤ room(R / 2)");
    let mut calls = 0u64;
    let mut same = true;
    let mut sink = |y0: u32, rows: ifpdf_render::Plates| {
        calls += 1;
        same &= same_rows(&whole.plates, y0, &rows);
        Ok(())
    };
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let result = ifpdf_render::render_rows(&doc, &page, &options, &mut sink);
    let top = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    result.expect("the retry takes the codec's refusal");
    assert!(
        same,
        "the rows of the passes differ from the one-pass render"
    );
    assert!(
        calls > side.div_ceil(r),
        "passes {calls}, planned {}",
        side.div_ceil(r)
    );
    assert!(top <= m + (1 << 20), "counted peak {top}, M {m}");
}
