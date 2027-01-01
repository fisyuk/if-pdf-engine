//! A5: limits, bombs, memory check. `#[ignore]`, release, one at a time:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test bombs -- --ignored --test-threads=1
//! ```
//!
//! The counting allocator is only in this binary: `realloc` is counted as `alloc(new)`, then
//! `dealloc(old)`. Each render checks the peak: for `Ok` — no more than K × (`Spent::memory` +
//! `content.memory` + `content.decoded`) + C; for a refusal before the planes are allocated — no
//! more than K × (`content.memory` + `content.decoded`) + C, there were no planes (`pixels` = 0).
//!
//!
//! The RSS peak is measured from outside: `/usr/bin/time -l <binary> --ignored --exact <test>`.
#![allow(unsafe_code)]

#[path = "text/bombfonts.rs"]
mod bombfonts;
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Bits, Error, FontLimits, Options, Rendered, Spent, render_measured};

/// The multiplier and the reserve of the peak formula (initial).
const K: u64 = 3;
const C: u64 = 16 << 20;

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

/// Bombs — one at a time: the peak counter is shared.
static SERIAL: Mutex<()> = Mutex::new(());

struct Run {
    result: Result<Rendered, Error>,
    spent: Spent,
    content: ifpdf_content::Spent,
    /// The peak beyond the memory before the render, bytes.
    peak: u64,
}

fn run(bytes: &[u8], options: &Options) -> Run {
    run_doc(&open(bytes), options)
}

fn run_doc(doc: &ifpdf_model::Document, options: &Options) -> Run {
    let page = doc.page(1).unwrap().unwrap();
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, spent, content) = render_measured(doc, &page, options);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    Run {
        result,
        spent,
        content,
        peak,
    }
}

/// The peak in the formula: with planes — for `Ok`, without them — for a refusal before the planes
/// are allocated.
fn check_peak(name: &str, run: &Run, planes: bool) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let bound = if planes {
        K * (run.spent.memory + content) + C
    } else {
        K * content + C
    };
    eprintln!(
        "{name}: peak {} MiB, render estimate {} MiB, interpreter {} MiB, bound {} MiB",
        run.peak >> 20,
        run.spent.memory >> 20,
        content >> 20,
        bound >> 20
    );
    assert!(run.peak <= bound, "{name}: peak {} > {bound}", run.peak);
}

fn limit(run: &Run) -> (&'static str, u64, u64) {
    match &run.result {
        Err(Error::Limit { what, need, limit }) => (what, *need, *limit),
        Err(e) => panic!("expected render.limit, got {e}"),
        Ok(_) => panic!("expected render.limit, got Ok"),
    }
}

/// A refusal before allocation: there were no planes.
fn before_planes(name: &str, run: &Run) {
    assert_eq!(run.spent.pixels, 0, "{name}");
    check_peak(name, run, false);
}

fn page(media: &str, content: &str) -> Vec<u8> {
    Pdf::new(media, content).bytes()
}

#[test]
#[ignore]
fn media_14400_at_600_is_memory_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(
        &page("0 0 14400 14400", "0 g 0 0 14400 14400 re f"),
        &Options::new(600),
    );
    let (what, need, _) = limit(&r);
    assert_eq!(what, "memory");
    assert_eq!(need, 4 * 120_000 * 120_000);
    before_planes("14400 pt, 600 ppi", &r);
}

#[test]
#[ignore]
fn wide_page_beyond_gs_is_ok_with_warning() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(
        &page("0 0 524293 10", "0 g 0 0 524293 10 re f"),
        &Options::new(72),
    );
    let rendered = r.result.as_ref().unwrap();
    assert_eq!(
        (rendered.plates.width, rendered.plates.height),
        (524_293, 10)
    );
    assert!(rendered.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
    check_peak("524 293 × 10 pt", &r, true);
}

#[test]
#[ignore]
fn page_wider_than_frame_is_size_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(
        &page("0 0 1100000 10", "0 g 0 0 1100000 10 re f"),
        &Options::new(600),
    );
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "size");
    assert!(need > limit);
    before_planes("1 100 000 × 10 pt, 600 ppi", &r);
}

const A0: &str = "0 0 2383.94 3370.39";

fn a0_content() -> String {
    let mut s = String::from("0 0 0 1 k ");
    for i in 0..200 {
        let x = 10 + (i * 37) % 2300;
        let y = 10 + (i * 53) % 3300;
        s.push_str(&format!(
            "{x} {y} m {} {} l {} {} l h f ",
            x + 300,
            y + 40,
            x + 90,
            y + 500
        ));
    }
    s
}

#[test]
#[ignore]
fn a0_at_300_eight_bits_in_768_mib() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut o = Options::new(300);
    o.limits.memory = 768 << 20;
    let r = run(&page(A0, &a0_content()), &o);
    let rendered = r.result.as_ref().unwrap();
    assert_eq!(
        (rendered.plates.width, rendered.plates.height),
        (9933, 14043)
    );
    check_peak("A0, 300 ppi, 8 bits", &r, true);
}

#[test]
#[ignore]
fn a0_at_300_sixteen_bits_is_memory_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut o = Options::new(300);
    o.limits.memory = 768 << 20;
    o.bits = Bits::Sixteen;
    let r = run(&page(A0, &a0_content()), &o);
    assert_eq!(limit(&r).0, "memory");
    before_planes("A0, 300 ppi, 16 bits", &r);
}

const NARROW: &str = "0 0 10 3370.39";

#[test]
#[ignore]
fn curves_through_height_are_edge_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = String::from("/F gs 0 g 0 0 m ");
    for i in 0..1 << 16 {
        let y = if i % 2 == 0 { 3370 } else { 0 };
        s.push_str(&format!("10 {} 0 {} 10 {y} c ", 3370 - y, y));
    }
    s.push('f');
    let mut pdf = Pdf::new(NARROW, &s);
    pdf.resources = "/ExtGState << /F << /FL 0.2 >> >>".into();
    let r = run(&pdf.bytes(), &Options::new(600));
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "edges");
    assert!(need > limit);
    check_peak("2^16 curves", &r, true);
}

#[test]
#[ignore]
fn polyline_through_height_is_record_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = String::from("0 g 0 0 m ");
    for i in 0..1 << 12 {
        let y = if i % 2 == 0 { 3370 } else { 0 };
        s.push_str(&format!("{} {y} l ", (i % 10) as f64 + 0.5));
    }
    s.push('f');
    let r = run(&page(NARROW, &s), &Options::new(600));
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "records");
    assert!(need > 100_000_000 && need > limit);
    check_peak("2^12 segments", &r, true);
}

#[test]
#[ignore]
fn many_clip_nodes_hit_pixel_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = String::from("0 g ");
    for i in 0..1 << 16 {
        let x = (i % 97) as f64 / 7.0;
        s.push_str(&format!(
            "q {x} {} 50 50 re W n 0 0 100 100 re f Q ",
            (i % 89) as f64 / 5.0
        ));
    }
    let mut o = Options::new(72);
    o.limits.pixels = 100_000_000;
    let r = run(&page("0 0 100 100", &s), &o);
    assert_eq!(limit(&r).0, "pixels");
    // The clip cache within the limit: the estimate — the planes and no more than the cache budget.
    assert!(r.spent.memory < (100 << 20), "{}", r.spent.memory);
    check_peak("2^16 clip nodes", &r, true);
}

#[test]
#[ignore]
fn form_bbox_repeated_keeps_cache_small() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut pdf = Pdf::new("0 0 100 100", &"/F Do ".repeat(1_000_000));
    pdf.resources = "/XObject << /F 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [10.5 10.5 40.25 60.75]",
        b"0 g 0 0 100 100 re f",
    )];
    let r = run(&pdf.bytes(), &Options::new(72));
    match &r.result {
        Ok(_) => {}
        Err(Error::Pdf(e)) if e.kind == ifpdf_model::ErrorKind::Limit => {}
        Err(e) => panic!("expected Ok or the operator limit, got {e}"),
    }
    assert!(r.spent.memory < (100 << 20), "{}", r.spent.memory);
    check_peak("form × 10^6", &r, r.result.is_ok());
}

#[test]
#[ignore]
fn million_fills_hit_pixel_limit_deterministically() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = page("0 0 100 100", &"0 0 100 100 re f ".repeat(1_000_000));
    let mut o = Options::new(72);
    o.limits.pixels = 100_000_000;
    let a = run(&bytes, &o);
    let b = run(&bytes, &o);
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent.pixels, b.spent.pixels);
    assert_eq!(limit(&a), limit(&b));
    check_peak("10^6 fills", &a, true);
}

/// A huge CTM — the whole page and `pdf.gs_limit` (R4); a degenerate one — by the
/// measurement.
#[test]
#[ignore]
fn huge_and_zero_ctm() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let c = "1000000000 0 0 1000000000 0 0 cm ";
    let huge = format!("0 g {c}{c}{c}{c}-1 -1 m 1 -1 l 0 1 l h f");
    let r = run(&page("0 0 100 100", &huge), &Options::new(72));
    let rendered = r.result.as_ref().unwrap();
    // A row is one span: its samples and 8 for the span.
    assert_eq!(rendered.spent.pixels, 100 * (100 + 8));
    assert!(rendered.warnings.iter().any(|w| w.code == "pdf.gs_limit"));
    check_peak("CTM 10^36", &r, true);
    let zero = run(
        &page("0 0 60 60", "0 g 0 0 0 0 0 0 cm 0 0 10 10 re f"),
        &Options::new(72),
    );
    assert_eq!(zero.result.unwrap().spent.pixels, 0);
    let point = run(
        &page("0 0 60 60", "0 g 0 0 0 0 30.5 30.5 cm 0 0 10 10 re f"),
        &Options::new(72),
    );
    let point = point.result.unwrap();
    assert_eq!(point.spent.pixels, 1 + 8);
    let ifpdf_render::Samples::U8(k) = &point.plates.planes[3].samples else {
        panic!("8 bits")
    };
    assert_eq!(k[29 * 60 + 30], 255);
}

/// A `NotReady` refusal on a page whose planes would take ≈ 10 GB: a refusal before allocation, the
/// peak is in the formula without planes. No object of a page is refused so any more: what is left
/// is a proof profile on an RGB device.
#[test]
#[ignore]
fn not_ready_before_planes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut proof = ifpdf_color::Overrides::default();
    proof.proof = Some(PSO.into());
    let mut options = Options::new(600);
    options.process = ifpdf_render::Process::Rgb;
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    options.profiles =
        ifpdf_render::Profiles::new(b.gray.into(), b.rgb.into(), b.cmyk.into(), SRGB.into());
    options.keys.color = Some(std::sync::Arc::new(proof));
    let r = run(
        &page("0 0 6000 6000", "1 0 0 rg 0 0 10 10 re f 2 w 0 0 m 9 9 l S"),
        &options,
    );
    let Err(Error::NotReady(missing)) = &r.result else {
        panic!("expected NotReady, got {:?}", r.result.as_ref().err())
    };
    assert_eq!(missing[0].kinds, [ifpdf_render::PROOF_ON_DEVICE]);
    before_planes("NotReady, 6000 pt, 600 ppi", &r);
}

// Colour conversion limits ----------

/// The peak in the formula with the unpacked colour conversion: for `Ok` — K × (`Spent::memory`
/// (the colour caches are in it) + the interpreter + unpacked by colour) + C; for a refusal before
/// the planes — without `Spent::memory`.
fn check_color_peak(name: &str, run: &Run) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let bound = K * (run.spent.memory + content + run.spent.color.decoded) + C;
    eprintln!(
        "{name}: peak {} MiB, render estimate {} MiB (colour caches {} KiB), decoded by colour {} KiB, bound {} MiB",
        run.peak >> 20,
        run.spent.memory >> 20,
        run.spent.color.memory >> 10,
        run.spent.color.decoded >> 10,
        bound >> 20
    );
    assert!(run.peak <= bound, "{name}: peak {} > {bound}", run.peak);
}

/// A zlib stream of `1 + 258 · matches` zeros: the literal 0 and repeats of length 258 at distance
/// 1 by fixed Huffman codes (RFC 1951, §3.2.6), adler32 (RFC 1950).
fn zlib_zeros(matches: usize) -> (Vec<u8>, u64) {
    struct Bits {
        out: Vec<u8>,
        acc: u64,
        count: u32,
    }
    impl Bits {
        fn put(&mut self, value: u64, width: u32) {
            self.acc |= value << self.count;
            self.count += width;
            while self.count >= 8 {
                self.out.push(self.acc as u8);
                self.acc >>= 8;
                self.count -= 8;
            }
        }
        /// A Huffman code — most significant bit first.
        fn code(&mut self, code: u64, width: u32) {
            let mut reversed = 0;
            for bit in 0..width {
                reversed |= ((code >> bit) & 1) << (width - 1 - bit);
            }
            self.put(reversed, width);
        }
    }
    let mut bits = Bits {
        out: vec![0x78, 0x01],
        acc: 0,
        count: 0,
    };
    bits.put(1, 1); // BFINAL
    bits.put(1, 2); // BTYPE = 01, fixed codes
    bits.code(0x30, 8); // literal 0
    for _ in 0..matches {
        bits.code(0xC5, 8); // length 258 — symbol 285
        bits.code(0, 5); // distance 1 — code 0
    }
    bits.code(0, 7); // end of block — symbol 256
    if bits.count > 0 {
        bits.put(0, 8 - bits.count);
    }
    let total = 1 + 258 * matches as u64;
    let adler = ((total % 65_521) << 16) | 1;
    bits.out.extend_from_slice(&(adler as u32).to_be_bytes());
    (bits.out, total)
}

/// A 10 × 10 pt page with the resource `/X` = `space` and objects from number 5.
fn color_page(content: &str, space: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 10 10", content);
    pdf.resources = format!("/ColorSpace << /X {space} >>");
    pdf.objects = objects;
    pdf.bytes()
}

/// Fills of `/X` with tints (k + 1)/(n + 1), k = 0…n − 1: all tints are different.
fn tone_fills(n: usize) -> String {
    (0..n)
        .map(|k| format!("{:.7} scn 0 0 1 1 re f ", (k + 1) as f64 / (n + 1) as f64))
        .fold(String::from("/X cs "), |mut s, f| {
            s.push_str(&f);
            s
        })
}

/// 10⁵ different ICCBased (its own byte in the `desc` string of sGrey-v4), drawn in a circle: the
/// 129th link build — `Limit links` (R14: a file link is one per profile bytes and intent); the
/// colour cache is within the `cache` limit.
#[test]
#[ignore]
fn distinct_profiles_hit_links() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let n = 100_000usize;
    let mut pdf = Pdf::new("0 0 10 10", "");
    let mut spaces = String::new();
    let mut content = String::new();
    for i in 1..=n {
        // The string 'sGry' of the `desc` tag (mluc, UTF-16BE) — from the 220th byte: the high
        // bytes of three characters are the profile number.
        let mut profile = GREY.to_vec();
        profile[220] = (i >> 16) as u8;
        profile[222] = (i >> 8) as u8;
        profile[224] = i as u8;
        pdf.objects.push(stream("/N 1", &profile));
        spaces.push_str(&format!("/C{i} [/ICCBased {} 0 R] ", 4 + i));
        content.push_str(&format!("/C{i} cs 0.5 sc 0 0 1 1 re f "));
    }
    pdf.resources = format!("/ColorSpace << {spaces}>>");
    pdf.content = content.into_bytes();
    // 10⁵ streams and the objects 0…4: a limit of its own, whatever the default is.
    let limits = ifpdf_model::Limits {
        entries: 2 * n,
        ..Default::default()
    };
    let doc = ifpdf_model::Document::open(ifpdf_model::Bytes::from(pdf.bytes()), &limits)
        .expect("the file opens");
    let r = run_doc(&doc, &Options::new(72));
    assert_eq!(limit(&r), ("links", 129, 128));
    assert_eq!(r.spent.color.links, 128);
    let cache = Options::default().color.cache as u64;
    assert!(r.spent.color.memory <= cache, "{}", r.spent.color.memory);
    check_color_peak("10⁵ ICCBased", &r);
    eprintln!("10⁵ ICCBased: {:?}", start.elapsed());
}

/// An ICCBased profile of exactly `profile_bytes` (64 MiB) is not over the limit (zeros are a
/// broken profile: the page draws by the space's alternate, with a note); at 64 MiB + 1 byte — `Limit profile_bytes` before
/// lcms.
#[test]
#[ignore]
fn profile_beyond_profile_bytes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let limit_bytes = Options::default().color.profile_bytes;
    for size in [limit_bytes, limit_bytes + 1] {
        let start = std::time::Instant::now();
        let bytes = color_page(
            "/X cs 0.5 sc 0 0 10 10 re f",
            "[/ICCBased 5 0 R]",
            vec![stream("/N 1", &vec![0u8; size])],
        );
        let r = run(&bytes, &Options::new(72));
        if size > limit_bytes {
            assert_eq!(
                limit(&r),
                ("profile_bytes", size as u64, limit_bytes as u64)
            );
        } else {
            let Ok(rendered) = &r.result else {
                panic!("expected a page, got {:?}", r.result.as_ref().err())
            };
            let mut notes = rendered.warnings.iter().chain(&rendered.repairs);
            assert!(
                notes.any(|w| w.text.contains("profile")),
                "{:?}, {:?}",
                rendered.warnings,
                rendered.repairs
            );
        }
        assert!(r.spent.color.decoded <= limit_bytes as u64 + 1);
        check_color_peak(&format!("профиль {size} байт"), &r);
        eprintln!("профиль {size} байт: {:?}", start.elapsed());
    }
}

/// ICCBased — a Flate bomb of 1 GiB of zeros: `Limit`, no more than `profile_bytes` + 1 unpacked.
#[test]
#[ignore]
fn profile_flate_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let (data, total) = zlib_zeros(4_161_790);
    assert!(total >= (1 << 30) - 258);
    let bytes = color_page(
        "/X cs 0.5 sc 0 0 10 10 re f",
        "[/ICCBased 5 0 R]",
        vec![stream("/N 1 /Filter /FlateDecode", &data)],
    );
    let r = run(&bytes, &Options::new(72));
    let profile_bytes = Options::default().color.profile_bytes as u64;
    assert_eq!(limit(&r).0, "profile_bytes");
    assert!(r.spent.color.decoded <= profile_bytes + 1);
    check_color_peak("ICCBased, Flate 1 GiB", &r);
    eprintln!("ICCBased, Flate 1 GiB: {:?}", start.elapsed());
}

/// A type 4 of 10⁶ operators, 10⁵ drawings with different tints (Separation `/Non` — through the
/// alternate): `Limit function_ops` before the evaluation — at the first drawing whose estimate
/// does not fit the remainder. The limit is set to 2³² explicitly: under the default of 2³⁹ the
/// trip takes 128 times longer.
#[test]
#[ignore]
fn calculator_million_operators() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let mut program = String::from("{ ");
    program.push_str(&"dup pop ".repeat(499_998));
    program.push_str("0 0 0 }");
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    );
    let bytes = color_page(
        &tone_fills(100_000),
        "[/Separation /Non /DeviceCMYK 5 0 R]",
        vec![function],
    );
    let mut options = means(72);
    options.color.function_ops = 1 << 32;
    let r = run(&bytes, &options);
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "function_ops");
    // The function estimate — a call and the operator count: 2 · 499,998 + 3.
    let cost = 16 + 2 * 499_998 + 3;
    assert_eq!(need, (limit / cost + 1) * cost);
    assert_eq!(r.spent.color.function_ops, limit / cost * cost);
    check_color_peak("type 4, 10⁶ operators", &r);
    eprintln!(
        "type 4, 10⁶ operators: {:?}, drawings up to the limit {}",
        start.elapsed(),
        limit / cost
    );
}

/// Indexed with a table stream of 256 MiB of zeros (Flate): `Ok`, taken (hival + 1)·m = 1,024 bytes
/// (R8, measurement V5: the excess does not act), unpacked no more than them and the budget reserve
/// (`DECODE_SLACK` of `ifpdf-color`, 64 KiB: the `ifpdf-cos` unpacking goes in portions of up to 8
/// KiB and is interrupted only by a budget error).
#[test]
#[ignore]
fn indexed_lookup_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let (data, total) = zlib_zeros(1_040_447);
    assert!(total >= (256 << 20) - 258);
    let bytes = color_page(
        "/X cs 7 sc 0 0 10 10 re f",
        "[/Indexed /DeviceCMYK 255 5 0 R]",
        vec![stream("/Filter /FlateDecode", &data)],
    );
    let r = run(&bytes, &Options::new(72));
    let rendered = r.result.as_ref().expect("Ok");
    let decoded = rendered.spent.color.decoded;
    assert!(
        (256 * 4..=256 * 4 + (64 << 10)).contains(&decoded),
        "{decoded}"
    );
    assert!(rendered.plates.planes.iter().all(|p| match &p.samples {
        ifpdf_render::Samples::U8(v) => v.iter().all(|&x| x == 0),
        ifpdf_render::Samples::U16(v) => v.iter().all(|&x| x == 0),
    }));
    check_color_peak("Indexed, 256 MiB table", &r);
    eprintln!("Indexed, 256 MiB table: {:?}", start.elapsed());
}

/// A function parsed larger than the `cache` limit (1 MiB): a type 0 of 1 MiB of samples — `Limit
/// cache`, not a parse at every drawing.
#[test]
#[ignore]
fn function_beyond_cache() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (data, total) = zlib_zeros(4_065);
    assert!(total >= 1 << 20);
    let function = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [131072] \
         /BitsPerSample 16 /Filter /FlateDecode",
        &data,
    );
    let bytes = color_page(
        &tone_fills(3),
        "[/Separation /Non /DeviceCMYK 5 0 R]",
        vec![function],
    );
    let mut o = means(72);
    o.color.cache = 1 << 20;
    let r = run(&bytes, &o);
    let (what, need, limit) = limit(&r);
    assert_eq!((what, limit), ("cache", 1 << 20));
    assert!(need > 1 << 20);
    check_color_peak("function larger than the cache", &r);
}

/// An A4 page with `n` Separation spot colourants in the resources, `used` of them registered (`cs`
/// and a fill); `all` — also `All`.
fn spots_page(n: usize, used: usize, all: bool) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 595.28 841.89", "");
    let mut spaces = String::new();
    let mut content = String::new();
    for i in 0..n {
        spaces.push_str(&format!("/S{i} [/Separation /Spot{i} /DeviceCMYK 5 0 R] "));
        if i < used {
            content.push_str(&format!("/S{i} cs 0.5 scn {} 10 20 20 re f ", 10 + 25 * i));
        }
    }
    if all {
        spaces.push_str("/SAll [/Separation /All /DeviceCMYK 5 0 R] ");
        content.push_str("/SAll cs 0.3 scn 300 300 100 100 re f ");
    }
    pdf.resources = format!("/ColorSpace << {spaces}>>");
    pdf.content = content.into_bytes();
    pdf.objects =
        vec![b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>".to_vec()];
    pdf.bytes()
}

/// A4 at 600 ppi, 16 bits, 64 spot colourants: the planes 4 + 64 of W·H·2 bytes (≈ 4.7 GB) — `Limit
/// memory` before allocation.
#[test]
#[ignore]
fn a4_600_sixteen_bits_64_spots_is_memory_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut o = Options::new(600);
    o.bits = Bits::Sixteen;
    let r = run(&spots_page(64, 64, false), &o);
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "memory");
    assert!(need > limit && need % (2 * 68) == 0, "{need}");
    eprintln!("A4, 600 ppi, 16 bits, 64 spot colourants: need {need} bytes");
    before_planes("A4, 600 ppi, 16 bits, 64 spot colourants", &r);
}

/// 65 spot colourants: `Limit spots` (64) before the planes are allocated.
#[test]
#[ignore]
fn sixty_five_spots_is_spots_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(&spots_page(65, 65, false), &Options::new(72));
    assert_eq!(limit(&r), ("spots", 65, 64));
    before_planes("65 spot colourants", &r);
}

/// `All` and 60 names in the resources with 5 registered spot colourants, A4 at 600 ppi, 16 bits:
/// the free places (55) — one common buffer; `Ok` within the `memory` limit: the planes 4 + 5 + the
/// common buffer.
#[test]
#[ignore]
fn all_with_sixty_names_shares_one_buffer() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let start = std::time::Instant::now();
    let mut o = Options::new(600);
    o.bits = Bits::Sixteen;
    let r = run(&spots_page(60, 5, true), &o);
    let rendered = r.result.as_ref().expect("Ok");
    let plates = &rendered.plates;
    assert_eq!((plates.capacity, plates.free), (60, 55));
    assert_eq!(plates.planes.len(), 9);
    assert!(plates.shared.is_some());
    let pixels = u64::from(plates.width) * u64::from(plates.height);
    assert!(rendered.spent.memory >= pixels * 2 * 10);
    assert!(rendered.spent.memory <= o.limits.memory);
    check_color_peak("All and 60 names, A4, 600 ppi, 16 bits", &r);
    eprintln!(
        "All and 60 names, A4, 600 ppi, 16 bits: {:?}",
        start.elapsed()
    );
}

/// 10⁶ drawings with different DeviceRGB: the result cache — the last colour per space, the cache
/// memory is the same as for 10³ drawings.
#[test]
#[ignore]
fn million_rgb_fills_keep_cache_small() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let fills = |n: usize| -> Vec<u8> {
        let mut s = String::new();
        for k in 0..n {
            let r = (k % 1000) as f64 / 1000.0;
            let g = (k / 1000 % 1000) as f64 / 1000.0;
            s.push_str(&format!("{r:.3} {g:.3} 0.5 rg 0 0 1 1 re f "));
        }
        page("0 0 10 10", &s)
    };
    let small = run(&fills(1_000), &Options::new(72));
    let start = std::time::Instant::now();
    let big = run(&fills(1_000_000), &Options::new(72));
    let elapsed = start.elapsed();
    let rendered = big.result.as_ref().expect("Ok");
    let small_memory = small.result.as_ref().expect("Ok").spent.color.memory;
    assert_eq!(rendered.spent.color.memory, small_memory);
    check_color_peak("10⁶ RGB fills", &big);
    eprintln!("10⁶ RGB fills: {elapsed:?}, colour caches {small_memory} bytes");
}

/// A text clip of 2^20 'H': the clip path accumulates up to the `edges` limits and the render
/// memory — `Limit` before the clip raster; the allocator peak — no more than 600 MiB (the RSS
/// peak is from outside, `result.draft.md`).
///
#[test]
#[ignore]
fn text_clip_of_million_glyphs_is_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 2^20 − 8 glyphs: with a fill rectangle — within the interpreter segment limit.
    let glyphs = "H".repeat((1 << 20) - 8);
    let content = format!("BT /F1 1 Tf 7 Tr ({glyphs}) Tj ET 0 0 595 842 re f");
    let mut pdf = Pdf::new("0 0 595 842", &content);
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into();
    let r = run(&pdf.bytes(), &Options::new(72));
    eprintln!(
        "clip of 2^20 'H': {:?}, peak {} MiB",
        r.result.as_ref().err(),
        r.peak >> 20
    );
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "edges");
    assert!(need > limit, "{need} ≤ {limit}");
    assert!(r.peak <= 600 << 20, "peak {} MiB", r.peak >> 20);
}

/// A text clip by glyphs of [`DOTS`] one-point contours: a subpath per segment; more than 2^22
/// segments — `Limit` `edges` on the way, before the raster, the allocator peak no more than 600
/// MiB.
#[test]
#[ignore]
fn text_clip_of_dot_glyphs_is_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = (1 << 22) / DOTS + 1;
    let glyphs = "A".repeat(n as usize);
    let content = format!("BT /F1 100 Tf 7 Tr ({glyphs}) Tj ET 0 0 595 842 re f");
    let r = run(
        &dots_pdf("0 0 595 842", &content).bytes(),
        &Options::new(72),
    );
    eprintln!(
        "clip by points: {:?}, peak {} MiB",
        r.result.as_ref().err(),
        r.peak >> 20
    );
    let (what, need, limit) = limit(&r);
    // The limit — by the path segments before the raster: all n glyphs of `DOTS` segments each.
    assert_eq!((what, need, limit), ("edges", n * DOTS, 1 << 22));
    assert!(r.peak <= 600 << 20, "peak {} MiB", r.peak >> 20);
}

/// Empty text clips: 2 × 10⁶ objects `q BT 7 Tr ET … f Q` (without glyphs — a read record) and `q
/// BT … 7 Tr( )Tj ET … f Q` (a glyph without an outline — a render record; the clip area is counted
/// at the fill under it). There is no clip (ISO 32000-1 §9.3.6), `pdf.by_standard` — one per page:
/// the peak is in the formula, the time — seconds. The rollback 'a record per clip' — the peak
/// above the formula.
#[test]
#[ignore]
fn empty_text_clips_say_once() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 1_000_000;
    // The clip area is counted at the drawing under it: in each `q … Q` — a fill.
    let content = "q BT 7 Tr ET 0 0 1 1 re f Q q BT/F1 9 Tf 7 Tr( )Tj ET 0 0 1 1 re f Q ".repeat(n)
        + "0 0 0 1 k 0 0 595 842 re f";
    let mut pdf = Pdf::new("0 0 595 842", &content);
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into();
    let start = std::time::Instant::now();
    let r = run(&pdf.bytes(), &Options::new(72));
    let took = start.elapsed();
    eprintln!("empty clips: {took:?}");
    let Ok(rendered) = &r.result else {
        panic!("{:?}", r.result.err())
    };
    let said: Vec<&str> = rendered
        .warnings
        .iter()
        .filter(|w| w.code == ifpdf_content::BY_STANDARD)
        .map(|w| w.text.as_str())
        .collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("§9.3.6"), "{said:?}");
    check_peak("empty clips", &r, true);
    assert!(took.as_secs() < 60, "{took:?}");
}

//

/// K × (`Spent::memory` + the font memory + the interpreter's memory and unpacked) + C.
///
fn check_text_peak(name: &str, run: &Run) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let fonts = run.spent.fonts.memory;
    let bound = K * (run.spent.memory + fonts + content) + C;
    eprintln!(
        "{name}: peak {} MiB, render {} MiB, fonts {} MiB (caches {} MiB), interpreter {} MiB, bound {} MiB",
        run.peak >> 20,
        run.spent.memory >> 20,
        fonts >> 20,
        run.spent.fonts.cache >> 20,
        content >> 20,
        bound >> 20
    );
    assert!(run.peak <= bound, "{name}: peak {} > {bound}", run.peak);
}

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// An A4 page with an embedded TrueType `/F1` (`/FontFile2` — `program`, objects 5 and 6), codes
/// 32…126 of width 500.
fn truetype_page(program: &[u8], content: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 595 842", content);
    pdf.resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestBomb \
         /FirstChar 32 /LastChar 126 /Widths [{}] /FontDescriptor 6 0 R >> >>",
        "500 ".repeat(95)
    );
    pdf.objects = vec![
        stream(&format!("/Length1 {}", program.len()), program),
        b"<< /Type /FontDescriptor /FontName /PdfeTestBomb /Flags 32 \
           /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
           /CapHeight 700 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
    ];
    pdf
}

/// The render font limit: the kind and the count.
fn font_limit(run: &Run) -> &'static str {
    let (what, need, limit) = limit(run);
    assert!(need > limit, "{what}: {need} ≤ {limit}");
    what
}

/// A TrueType whose `prep` and the program of each glyph are ≈ 9.3·10⁵ opcodes each (a `CALL`
/// tree, [`bombfonts::call_tree`]), and a string of 10⁵ different sizes: each size change — `prep`
/// and a glyph, ≈ 1.86·10⁶ opcodes per call; at the 538th size — the page opcode limit 10⁹
/// (`Limit` `font_freetype`). The time of one call is in stderr.
#[test]
#[ignore]
fn bytecode_sizes_hit_page_opcodes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = bombfonts::looping(&fixture("pdfetest-sans.ttf"), 9);
    let shows: String = (0..100_000)
        .map(|i| {
            format!(
                "/F1 {} Tf 1 0 0 1 100 400 Tm (A) Tj ",
                4.0 + f64::from(i) * 0.001
            )
        })
        .collect();
    let pdf = truetype_page(&program, &format!("BT {shows}ET"));
    let start = std::time::Instant::now();
    let r = run(&pdf.bytes(), &Options::new(300));
    let took = start.elapsed();
    let f = r.spent.fonts;
    let call = bombfonts::call_tree_opcodes(9);
    eprintln!(
        "type sizes with bytecode: {:?}, {took:?}, opcodes {}, runs {}, sizes {}, glyphs {}; per call (prep + glyph, {} opcodes) — {:.1} ms",
        r.result.as_ref().err(),
        f.opcodes,
        f.runs,
        f.sizes,
        f.loads,
        2 * call,
        took.as_secs_f64() * 1e3 / f.sizes.max(1) as f64
    );
    assert_eq!(font_limit(&r), "font_freetype");
    assert_eq!(f.opcodes, 1_000_000_000, "page opcode limit");
    assert!(f.sizes < 1000, "{}", f.sizes);
    check_text_peak("type sizes with bytecode", &r);
}

/// A composite glyph of 8,000 glyph references whose program is ≈ 9.3·10⁵ opcodes
/// (`FT_LOAD_PEDANTIC` is not set here: a part up to 10⁶ passes, and FreeType hints each part,
/// `ttgload.c`): at the 11th part — the single-call opcode limit 10⁷ (`Limit` `font_freetype`). The
/// time of the worst call is in stderr.
#[test]
#[ignore]
fn composite_parts_hit_call_opcodes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let sans = fixture("pdfetest-sans.ttf");
    let a = bombfonts::gid_of(&sans, u16::from(b'A'));
    let b = bombfonts::gid_of(&sans, u16::from(b'B'));
    let program = bombfonts::composite(&sans, 9, usize::from(b), a, 8_000);
    let pdf = truetype_page(&program, "BT /F1 12 Tf 100 400 Td (B) Tj ET");
    let start = std::time::Instant::now();
    let r = run(&pdf.bytes(), &Options::new(300));
    let took = start.elapsed();
    let f = r.spent.fonts;
    eprintln!(
        "composite of 8 000: {:?}, {took:?}, opcodes {}, runs {}",
        r.result.as_ref().err(),
        f.opcodes,
        f.runs
    );
    assert_eq!(font_limit(&r), "font_freetype");
    assert_eq!(f.opcodes, 10_000_000, "call opcode limit");
    assert!(f.runs <= 13, "prep and no more than 11 parts: {}", f.runs);
    check_text_peak("composite of 8 000", &r);
}

/// The outline work of the font library reaches the page, both budgets and the count. One glyph of
/// a few points is over a budget of 0.
#[test]
fn outline_work_is_a_limit_of_the_page() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let pdf = truetype_page(
        &fixture("pdfetest-sans.ttf"),
        "BT /F1 12 Tf 100 400 Td (A) Tj ET",
    );
    let r = run(&pdf.bytes(), &Options::new(300));
    assert!(r.result.is_ok(), "{:?}", r.result.as_ref().err());
    assert!(r.spent.fonts.outline_work > 0);
    for (name, set) in [
        (
            "outline_work",
            (|f| f.outline_work = 0) as fn(&mut FontLimits),
        ),
        ("call_outline_work", |f| f.call_outline_work = 0),
    ] {
        let mut options = Options::new(300);
        set(&mut options.fonts);
        let r = run(&pdf.bytes(), &options);
        assert_eq!(font_limit(&r), "font_freetype", "{name}");
        assert_eq!(r.spent.fonts.outline_work, 0, "{name}");
    }
}

/// `maxp` with 65,535 in all fields — `Ok` or an error, the FreeType memory is within the budget,
/// the peak is in the formula.
#[test]
#[ignore]
fn maxp_all_max() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = bombfonts::maxp_all_max(&fixture("pdfetest-sans.ttf"));
    let pdf = truetype_page(
        &program,
        "BT /F1 12 Tf 100 400 Td (AB) Tj /F1 200 Tf (A) Tj ET",
    );
    let r = run(&pdf.bytes(), &Options::new(300));
    eprintln!(
        "maxp 65 535: {:?}, fonts {} bytes",
        r.result.as_ref().err(),
        r.spent.fonts.memory
    );
    let budget = Options::new(300).fonts;
    assert!(
        r.spent.fonts.memory <= (budget.memory + budget.cache + budget.held) as u64,
        "{}",
        r.spent.fonts.memory
    );
    check_text_peak("maxp 65 535", &r);
}

/// A 100 MB program (a Flate bomb in `/FontFile2`) — the limit before FreeType: the model's
/// FlateDecode budget or `font_program_bytes`.
#[test]
#[ignore]
fn program_flate_bomb_is_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (zlib, total) = zlib_zeros(100_000_000 / 258 + 1);
    assert!(total >= 100_000_000);
    let mut pdf = truetype_page(&[], "BT /F1 12 Tf 100 400 Td (A) Tj ET");
    pdf.objects[0] = stream(&format!("/Filter /FlateDecode /Length1 {total}"), &zlib);
    let r = run(&pdf.bytes(), &Options::new(72));
    eprintln!(
        "program 100 MB: {:?}, peak {} MiB",
        r.result.as_ref().err(),
        r.peak >> 20
    );
    // The unpacking is stopped by the model's FlateDecode budget (the stream limit) or the font
    // program limit — both before FreeType.
    match &r.result {
        Err(Error::Pdf(e)) => assert_eq!(e.kind, ifpdf_model::ErrorKind::Limit, "{e}"),
        _ => assert_eq!(font_limit(&r), "font_program_bytes"),
    }
    assert_eq!(r.spent.fonts.opcodes, 0);
    check_text_peak("program 100 MB", &r);
}

/// A page with `n` TrueType fonts `/F<i>` (`/BaseFont /PdfeTest<i>`), each with its own program
/// [`bombfonts::tiny_truetype`] under `/FontFile3 /Type1C` (the type does not match the key — a
/// class 2 warning with the font name) and showing 'A'.
fn many_fonts_page(n: usize) -> Vec<u8> {
    let program = bombfonts::tiny_truetype();
    let mut pdf = Pdf::new("0 0 595 842", "");
    let mut resources = String::from("/Font <<");
    let mut content = String::from("BT ");
    for i in 0..n {
        let font = 5 + 3 * i;
        resources.push_str(&format!(" /F{i} {font} 0 R"));
        content.push_str(&format!("/F{i} 12 Tf 1 0 0 1 100 400 Tm (A) Tj "));
        pdf.objects.push(
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /PdfeTest{i} /FirstChar 65 \
                 /LastChar 65 /Widths [1000] /FontDescriptor {} 0 R >>",
                font + 1
            )
            .into_bytes(),
        );
        pdf.objects.push(
            format!(
                "<< /Type /FontDescriptor /FontName /PdfeTest{i} /Flags 4 \
                 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 \
                 /CapHeight 700 /StemV 80 /FontFile3 {} 0 R >>",
                font + 2
            )
            .into_bytes(),
        );
        pdf.objects.push(stream("/Subtype /Type1C", &program));
    }
    resources.push_str(" >>");
    content.push_str("ET");
    pdf.resources = resources;
    pdf.content = content.into_bytes();
    pdf.bytes()
}

/// 10⁵ fonts with their own programs on a page — `Limit` `font_held` (or `font_sizes`), the face
/// cache in capacity, the peak in the formula. At 5,000 fonts — `Ok` and the font warnings are 100
/// different and a count line.
#[test]
#[ignore]
fn hundred_thousand_programs() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 100_000;
    let bytes = many_fonts_page(n);
    // 3·10⁵ objects: the model's xref entry limit (10⁵ per section) is raised for the bomb.
    let doc = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(bytes),
        &ifpdf_model::Limits {
            entries: 1 << 20,
            chain_entries: 1 << 20,
            ..ifpdf_model::Limits::default()
        },
    )
    .expect("the file opens");
    eprintln!(
        "10⁵ fonts: before the render (file and model) {} MiB",
        CURRENT.load(Ordering::Relaxed) >> 20
    );
    let r = run_doc(&doc, &Options::new(72));
    eprintln!(
        "10⁵ fonts, default limit: {:?}, fonts up to the limit {}, peak {} MiB, fonts {} MiB, interpreter {} MiB",
        r.result.as_ref().err(),
        r.spent.fonts.loads,
        r.peak >> 20,
        r.spent.fonts.memory >> 20,
        (r.content.memory + r.content.decoded) >> 20
    );
    // The font information limit (`held`, 128 MiB) or the size changes triggers first.
    let what = font_limit(&r);
    assert!(what == "font_held" || what == "font_sizes", "{what}");
    assert!(r.spent.fonts.cache <= Options::new(72).fonts.cache as u64);
    check_text_peak("10⁵ fonts, limit", &r);
    drop(doc);
    // The warning count — at 5,000 fonts: the font information ≈ 15 KiB, the `held` limit (128 MiB)
    // — at ≈ 9,000th.
    let n = 5_000;
    let options = Options::new(72);
    let start = std::time::Instant::now();
    let r = run(&many_fonts_page(n), &options);
    let took = start.elapsed();
    let Ok(rendered) = &r.result else {
        panic!("{:?}, fonts {}", r.result.err(), r.spent.fonts.loads)
    };
    let notes: Vec<&str> = rendered
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.content")
        .map(|w| w.text.as_str())
        .collect();
    let typed = notes
        .iter()
        .filter(|t| t.contains("is not of the type"))
        .count();
    let more: Vec<&&str> = notes
        .iter()
        .filter(|t| t.contains(" more font warnings"))
        .collect();
    eprintln!(
        "5 000 fonts: {took:?}, type warnings {typed}, count line {more:?}, faces in the cache {} bytes",
        rendered.spent.fonts.cache
    );
    assert_eq!(typed, 100);
    assert_eq!(more.len(), 1);
    assert!(more[0].contains(&format!("{}", n - 100)), "{more:?}");
    assert!(rendered.spent.fonts.cache <= options.fonts.cache as u64);
    assert_eq!(rendered.spent.fonts.loads, n as u64);
    check_text_peak("5 000 fonts", &r);
}

/// 10⁶ glyphs, every line of 1,000 glyphs has its own Tm (1,000 font sizes from 4 to 54 pt) —
/// `Ok`: `loads` 10⁶ within the 2^22 limit, the glyph cache within capacity, the peak within the
/// formula.
#[test]
#[ignore]
fn million_glyphs_keep_glyph_cache() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let line: String = (0..1000u32)
        .map(|i| char::from(b'!' + (i % 93) as u8))
        .map(|c| match c {
            '(' | ')' | '\\' => format!("\\{c}"),
            c => c.to_string(),
        })
        .collect();
    let content: String = (0..1000u32)
        .map(|i| {
            let s = 4.0 + f64::from(i) * 0.05;
            format!("{s} 0 0 {s} 10 {} Tm ({line}) Tj ", 20 + (i * 7) % 800)
        })
        .collect();
    let mut pdf = Pdf::new("0 0 595 842", &format!("BT /F1 1 Tf {content}ET"));
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into();
    let start = std::time::Instant::now();
    let r = run(&pdf.bytes(), &Options::new(300));
    let took = start.elapsed();
    let Ok(rendered) = &r.result else {
        panic!("{:?}", r.result.err())
    };
    let f = rendered.spent.fonts;
    eprintln!(
        "10⁶ glyphs: {took:?}, glyphs {}, sizes {}, cache {} MiB",
        f.loads,
        f.sizes,
        f.cache >> 20
    );
    // Without `/Widths` (a non-embedded Helvetica): per glyph — a width request (`metrics`) and a
    // glyph request, both counted in `loads`.
    assert_eq!(f.loads, 2_000_000);
    assert!(f.cache <= Options::new(300).fonts.cache as u64);
    check_text_peak("10⁶ glyphs", &r);
}

/// An A4 page with a Type0 `/F1` (CIDFontType0, `/FontFile3 /CIDFontType0C` — `program`,
/// `Identity-H`).
fn cid_page(program: &[u8], content: &str) -> Pdf {
    let mut pdf = Pdf::new("0 0 595 842", content);
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /PdfeTestCid \
                     /Encoding /Identity-H /DescendantFonts [7 0 R] >> >>"
        .into();
    pdf.objects = vec![
        stream("/Subtype /CIDFontType0C", program),
        b"<< /Type /FontDescriptor /FontName /PdfeTestCid /Flags 4 \
           /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
           /CapHeight 700 /StemV 80 /FontFile3 5 0 R >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /PdfeTestCid \
           /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
           /FontDescriptor 6 0 R /DW 1000 >>"
            .to_vec(),
    ];
    pdf
}

/// The FreeType budget of 1 MiB on a large CID program (a CID-keyed CFF of 65 535 glyphs and 65
/// 535 local and global subroutines each) — `Limit` `font_freetype`, without a partial result;
/// with the default budget the same page — `Ok`.
#[test]
#[ignore]
fn freetype_budget_on_big_cid() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = bombfonts::cid_cff(u16::MAX, 65_535, false);
    let bytes = cid_page(&program, "BT /F1 12 Tf 100 400 Td <0001fffe> Tj ET").bytes();
    let whole = run(&bytes, &Options::new(300));
    let Ok(rendered) = &whole.result else {
        panic!("{:?}", whole.result.err())
    };
    eprintln!(
        "CID 65 535, default budget: fonts {} MiB",
        rendered.spent.fonts.memory >> 20
    );
    check_text_peak("CID 65 535", &whole);
    let mut options = Options::new(300);
    options.fonts.memory = 1 << 20;
    let r = run(&bytes, &options);
    eprintln!("CID 65 535, budget 1 MiB: {:?}", r.result.as_ref().err());
    assert_eq!(font_limit(&r), "font_freetype");
    check_text_peak("CID 65 535, 1 MiB", &r);
}

/// Text of 10⁵ pt (16.16 overflow, outline) — `Ok` or `Limit` `edges`, no panic.
#[test]
#[ignore]
fn huge_text_size() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut pdf = Pdf::new(
        "0 0 595 842",
        "BT /F1 100000 Tf -20000 -20000 Td (AW@) Tj ET",
    );
    pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into();
    for ppi in [72, 300] {
        let r = run(&pdf.bytes(), &Options::new(ppi));
        eprintln!("10⁵ pt at {ppi} ppi: {:?}", r.result.as_ref().err());
        // The 16.16 overflow of the glyph matrix draws through `Fonts::overflow`: either `Ok` or
        // `Limit` `edges`, never a panic or `NotReady`.
        match &r.result {
            Ok(_) => {}
            Err(Error::Limit { what, .. }) => assert_eq!(*what, "edges"),
            Err(e) => panic!("{e}"),
        }
        check_text_peak("10⁵ pt", &r);
    }
}

/// A chain of 100 Type 3 fonts (the glyph of each shows the glyph of the next) and the last one
/// has a `d1` with a box of 10⁹ — `Ok`, the peak in the formula.
#[test]
#[ignore]
fn type3_chain_and_huge_d1() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let count = 100usize;
    let mut pdf = Pdf::new("0 0 595 842", "BT /T0 100 Tf 100 400 Td (a) Tj ET");
    let mut resources = String::from("/Font <<");
    for index in 0..count {
        let font = 5 + 2 * index;
        resources.push_str(&format!(" /T{index} {font} 0 R"));
        pdf.objects.push(
            format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                 /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R >> \
                 /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
                 /LastChar 97 /Widths [1000] /Resources << /Font << /T{} {} 0 R >> >> >>",
                font + 1,
                index + 1,
                font + 2
            )
            .into_bytes(),
        );
        let body = if index + 1 < count {
            format!(
                "1000 0 d0 BT /T{} 900 Tf (a) Tj ET 0 0 50 50 re f",
                index + 1
            )
        } else {
            "1000 0 -1000000000 -1000000000 1000000000 1000000000 d1 0 0 500 500 re f".to_string()
        };
        pdf.objects.push(stream("", body.as_bytes()));
    }
    resources.push_str(" >>");
    pdf.resources = resources;
    let r = run(&pdf.bytes(), &Options::new(300));
    let Ok(rendered) = &r.result else {
        panic!("{:?}", r.result.err())
    };
    eprintln!("Type 3 chain: pixels {}", rendered.spent.pixels);
    check_text_peak("Type 3 chain", &r);
}

/// A CFF with a `CharStrings` INDEX of 65 535 elements and the last offset beyond the end —
/// `Broken` before FreeType: under the stop variant of the gs reading the show is left out with the
/// record `font` (ISO 32000-2, 9.9), FreeType was not called (the RSS peak — outside, < 64 MB).
/// Without it the font is read as not embedded, as gs does: the page is drawn with the D1 note in
/// `repairs`, within the same peak bound.
#[test]
#[ignore]
fn cff_index_beyond_end_is_broken() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = bombfonts::cid_cff(u16::MAX, 0, true);
    let bytes = cid_page(&program, "BT /F1 12 Tf 100 400 Td <0001> Tj ET").bytes();
    let stop = ifpdf_model::Document::open_gs_reading_stop(
        ifpdf_model::Bytes::from(bytes.clone()),
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .expect("the file opens");
    let r = run_doc(&stop, &Options::new(72));
    let Ok(rendered) = &r.result else {
        panic!("{:?}", r.result.as_ref().err())
    };
    let left_out = |o: &ifpdf_render::Omitted| o.reason == "font" && o.text.contains("broken");
    assert!(
        rendered.omitted.list.iter().any(left_out),
        "{:?}",
        rendered.omitted.list
    );
    assert_eq!((r.spent.fonts.opcodes, r.spent.fonts.runs), (0, 0));
    eprintln!("CFF beyond the end: peak {} MiB", r.peak >> 20);
    check_text_peak("CFF beyond the end", &r);
    let r = run(&bytes, &Options::new(72));
    let Ok(rendered) = &r.result else {
        panic!("{:?}", r.result.err())
    };
    assert!(
        rendered.repairs.iter().any(|w| w.code == "pdf.gs_repair"
            && w.text
                .contains("embedded program not read (CFF: INDEX past the end of the program)")),
        "{:?}",
        rendered.repairs
    );
    check_text_peak("CFF beyond the end, read as not embedded", &r);
}

/// A 200 × 200 in page at 4000 ppi — empty and with one fill — the refusal `plate_samples`
/// before the pass: 800 000² pixels × 4 planes more than 2⁴⁰, without planes, faster than a
/// second.
#[test]
fn plate_samples_refuses_huge_page_before_pass() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for content in ["", "0 g 0 0 14400 14400 re f"] {
        // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
        // also measures the load of the machine. The render runs on the calling thread (`threads`
        // 1).
        let mut last = None;
        let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
            let (spent, r) =
                cpu_time::spent(|| run(&page("0 0 14400 14400", content), &Options::new(4000)));
            last = Some(r);
            spent
        });
        let r = last.expect("cpu_time::least takes at least one sample");
        let (what, need, limit) = limit(&r);
        assert_eq!(what, "plate_samples", "{content:?}");
        assert_eq!(need, 4 * 800_000 * 800_000);
        assert_eq!(limit, 1 << 40);
        before_planes("200 × 200 in, 4000 ppi", &r);
        assert!(elapsed.as_secs_f64() < 1.0, "{content:?}: {elapsed:?}");
    }
}

/// zlib without compression (RFC 1950, 'stored' blocks).
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let last = data.chunks(65535).len();
    for (at, chunk) in data.chunks(65535).enumerate() {
        out.push(u8::from(at + 1 == last));
        out.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
        out.extend_from_slice(&(!(chunk.len() as u16)).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

/// The chain before an image codec counts to the page also where it ends in nothing. One image of a
/// DCT codec that gets no data (1 MiB of spaces between Flate and ASCIIHex), drawn 16 times: over
/// `image_work` the page is refused, under it drawn without the image, each draw counted.
///
#[test]
fn image_chain_that_ends_in_nothing_is_counted() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut spaces = vec![b' '; 1 << 20];
    spaces.push(b'>');
    let mut pdf = Pdf::new("0 0 100 100", &"q 10 0 0 10 0 0 cm /Im Do Q\n".repeat(16));
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter [/FlateDecode /ASCIIHexDecode /DCTDecode]",
        &zlib_stored(&spaces),
    ));
    let bytes = pdf.bytes();
    let mut options = Options::new(72);
    options.limits.image_work = 8 << 20;
    let (what, _, _) = limit(&run(&bytes, &options));
    assert_eq!(what, "image_work");
    options.limits.image_work = 64 << 20;
    let r = run(&bytes, &options);
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    assert!(r.spent.image_work >= 16 << 20, "{}", r.spent.image_work);
}

/// R4: the work limits by resolution — up to 600 ppi the old ones, above that the area ones as (ppi
/// / 600)², the row ones as ppi / 600, the others the old ones; `Options::new` takes them.
#[test]
fn limits_grow_with_ppi() {
    let base = ifpdf_render::Limits::default();
    for ppi in [1, 72, 300, 600] {
        assert_eq!(ifpdf_render::Limits::for_ppi(ppi), base, "{ppi}");
    }
    let hi = ifpdf_render::Limits::for_ppi(1200);
    assert_eq!(hi.pixels, 4 * base.pixels);
    assert_eq!(hi.work, 2 * base.work);
    assert_eq!(hi.records, 2 * base.records);
    assert_eq!(hi.shade_pieces, 2 * base.shade_pieces);
    assert_eq!(hi.stroke_thin_pixels, 2 * base.stroke_thin_pixels);
    let same = ifpdf_render::Limits {
        pixels: base.pixels,
        work: base.work,
        records: base.records,
        shade_pieces: base.shade_pieces,
        stroke_thin_pixels: base.stroke_thin_pixels,
        ..hi
    };
    assert_eq!(same, base, "the other limits — the old ones");
    let odd = ifpdf_render::Limits::for_ppi(2540);
    assert_eq!(
        u128::from(odd.pixels),
        u128::from(base.pixels) * 2540 * 2540 / 360_000
    );
    assert_eq!(u128::from(odd.work), u128::from(base.work) * 2540 / 600);
    assert_eq!(Options::new(2540).limits, odd);
    assert_eq!(Options::new(300).limits, base);
    // The colour `function_ops` grows as `pixels`, the other colour limits stay.
    let color = ifpdf_render::ColorLimits::default();
    for ppi in [1, 72, 300, 600] {
        assert_eq!(ifpdf_render::ColorLimits::for_ppi(ppi), color, "{ppi}");
    }
    let hi = ifpdf_render::ColorLimits::for_ppi(1200);
    assert_eq!(hi.function_ops, 4 * color.function_ops);
    assert_eq!(
        ifpdf_render::ColorLimits {
            function_ops: color.function_ops,
            ..hi
        },
        color,
        "the other colour limits — the old ones"
    );
    assert_eq!(
        Options::new(2540).color,
        ifpdf_render::ColorLimits::for_ppi(2540)
    );
}

// A7 and A9 with bands and passes ----------

/// A streaming render of page 1 ([`ifpdf_render::render_rows_measured`]) with a sink that discards
/// the rows: the peak over the memory before the render, the passes, the time.
fn run_rows(doc: &ifpdf_model::Document, options: &Options) -> (Run, u32, f64) {
    let page = doc.page(1).unwrap().unwrap();
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let started = std::time::Instant::now();
    let mut passes = 0u32;
    let (result, spent, content) = {
        let mut sink = |_: u32, _: ifpdf_render::Plates| {
            passes += 1;
            Ok(())
        };
        ifpdf_render::render_rows_measured(doc, &page, options, &mut sink)
    };
    let seconds = started.elapsed().as_secs_f64();
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    let run = Run {
        result,
        spent,
        content,
        peak,
    };
    (run, passes, seconds)
}

fn all_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

fn outcome(run: &Run) -> String {
    match &run.result {
        Ok(_) => "Ok".into(),
        Err(Error::Limit { what, need, limit }) => format!("render.limit {what} {need} > {limit}"),
        Err(e) => e.code().to_string(),
    }
}

/// Limits with a small memory of phase A (the ceilings of the caches and buffers 1 KiB each): the
/// plan of passes is visible on a page of hundreds of MB (as `tests/bands.rs`).
fn small_a(options: &mut Options) {
    options.limits.image_cache = 1 << 10;
    options.limits.image_bytes = 1 << 10;
    options.limits.codec_memory = 1 << 10;
    options.fonts.cache = 1 << 10;
    options.fonts.memory = 1 << 10;
    options.color.cache = 1 << 10;
    options.limits.clip_cache = 1 << 10;
}

/// 10⁵ fills over the full height of a 1000 × 1000 pt page at 2540 ppi (35 278² px, 4 planes —
/// more than the `memory` of 4 GiB: passes), all threads — a refusal or a result, the peak of
/// live bytes not above `memory`.
#[test]
#[ignore]
fn hundred_thousand_fills_through_height_at_2540() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("0.5 0 0 0 k ");
    for k in 0..100_000u32 {
        content.push_str(&format!("{} 0 0.004 1000 re f ", f64::from(k) * 0.01));
    }
    let doc = open(&page("0 0 1000 1000", &content));
    let mut o = Options::new(2540);
    o.threads = all_threads();
    let (r, passes, seconds) = run_rows(&doc, &o);
    eprintln!(
        "10⁵ fills, 2540 ppi: {}, passes {passes}, {seconds:.1} s, peak {} MiB, memory {} MiB",
        outcome(&r),
        r.peak >> 20,
        o.limits.memory >> 20
    );
    assert!(r.result.is_ok() || matches!(r.result, Err(Error::Limit { .. })));
    assert!(r.peak <= o.limits.memory, "peak {} > memory", r.peak);
}

/// Nested forms with a transparency group: `depth` levels, each with a fill over the full height of
/// a 100 × 100 pt page.
fn nested_groups(depth: usize) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", "/F0 Do");
    pdf.resources = "/XObject << /F0 5 0 R >>".into();
    for k in 0..depth {
        let next = if k + 1 < depth {
            format!(" /XObject << /N {} 0 R >>", k + 6)
        } else {
            String::new()
        };
        let body = format!(
            "/G gs {:.4} 0 0 0.01 k {} 0 2 100 re f{}",
            (k % 10) as f64 / 10.0,
            k % 98,
            if next.is_empty() { "" } else { " /N Do" }
        );
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S \
                 /Transparency >> /Resources << /ExtGState << /G << /ca 0.9 /BM /Multiply >> \
                 >>{next} >>"
            ),
            body.as_bytes(),
        ));
    }
    pdf.bytes()
}

/// 1 000 nested groups crossing all bands, — A2 (bands 1, 2, 3, 7, 64 and a random one, 1 and
/// 4 threads, 2–3 passes — `common::render`) and the peak by the formula.
#[test]
#[ignore]
fn thousand_nested_groups_cross_all_bands() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = open(&nested_groups(1000));
    let page1 = doc.page(1).unwrap().unwrap();
    let o = Options::new(600);
    let started = std::time::Instant::now();
    let a2 = common::render(&doc, &page1, &o);
    let a2_seconds = started.elapsed().as_secs_f64();
    let r = run_doc(&doc, &o);
    eprintln!(
        "1 000 nested groups, 600 ppi: {}, A2 {a2_seconds:.1} s, peak {} MiB",
        outcome(&r),
        r.peak >> 20
    );
    assert_eq!(a2.is_ok(), r.result.is_ok());
    check_peak("1 000 групп", &r, r.result.is_ok());
}

/// A 16 384 × 16 383 CMYK 8-bit image (1 GiB decompressed) on a 100 × 100 pt page at 300 ppi —
/// decompressed and walked once per page: `image_work` and the other work with bands of 7 rows and
/// 4 threads — the same as with one band.
#[test]
#[ignore]
fn one_gib_image_is_decoded_once_per_page() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 16 384 × 16 383 × 4 = 1 GiB − 64 KiB: at 16 384² — an `image_bytes` refusal 1 073 741 825 >
    // 2³⁰ (measurement).
    let (side, height) = (16_384u64, 16_383u64);
    let need = side * height * 4;
    let (data, total) = zlib_zeros(need.div_ceil(258) as usize);
    assert!(total >= need);
    let mut pdf = Pdf::new("0 0 100 100", "q 100 0 0 100 0 0 cm /Im Do Q");
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {side} /Height {height} /ColorSpace \
             /DeviceCMYK /BitsPerComponent 8 /Filter /FlateDecode"
        ),
        &data,
    ));
    let doc = open(&pdf.bytes());
    let mut one = Options::new(300);
    one.band_rows = u32::MAX;
    let mut banded = one.clone();
    banded.band_rows = 7;
    banded.threads = 4;
    let started = std::time::Instant::now();
    let a = run_doc(&doc, &one);
    let one_seconds = started.elapsed().as_secs_f64();
    let started = std::time::Instant::now();
    let b = run_doc(&doc, &banded);
    let banded_seconds = started.elapsed().as_secs_f64();
    eprintln!(
        "1 GiB image: one band {} ({one_seconds:.1} s, image_work {}), bands of 7 rows, 4 threads {} ({banded_seconds:.1} s, image_work {}); peak {} MiB",
        outcome(&a),
        a.spent.image_work,
        outcome(&b),
        b.spent.image_work,
        b.peak >> 20
    );
    assert!(a.result.is_ok(), "{}", outcome(&a));
    assert!(a.spent.image_work >= need, "{}", a.spent.image_work);
    let view = |r: &Run| {
        let mut s = r.spent;
        s.memory = 0;
        format!("{s:?} {:?}", r.content)
    };
    assert_eq!(view(&a), view(&b), "the work with bands ≠ with one band");
    check_peak("1 GiB image", &b, true);
}

/// The time to the refusal by the work limit at 4000 ppi — 10⁶ fills over a whole 100 × 100 pt
/// page, all threads.
#[test]
#[ignore]
fn work_limit_time_at_4000() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = open(&page("0 0 100 100", &"0 0 100 100 re f ".repeat(1_000_000)));
    let mut o = Options::new(4000);
    o.threads = all_threads();
    let (r, passes, seconds) = run_rows(&doc, &o);
    eprintln!(
        "10⁶ fills, 4000 ppi: {} in {seconds:.2} s, passes {passes}, peak {} MiB",
        outcome(&r),
        r.peak >> 20
    );
    assert!(
        matches!(r.result, Err(Error::Limit { .. })),
        "{}",
        outcome(&r)
    );
    check_peak("10⁶ fills, 4000 ppi", &r, true);
}

/// A dense path over the full height of a 10 × 1000 pt page at 4000 ppi. The border — the memory
/// named by the `memory` refusal (the rasterizer's request before the allocation, not the actual
/// peak of the render in memory). The refusal names the memory of the first failed check, a repeat
/// with it reaches the next one; the last one named — the border. Below the border (from the least
/// memory: memory A and two rows with a twofold reserve) — a `memory` refusal before the pass,
/// `need` — the nearest link of the chain above the limit, at any number of threads; at a limit ≥
/// the border — it is drawn, the rows of the passes — as the render in memory; the peak is not
/// above the limit. The work limits of a page, which each pass spends (the interpreter and `work`),
/// are removed here: at the border there are hundreds of passes, and with the defaults the page
/// runs into them — this is a work refusal, not a memory one (checked at the end).
///
#[test]
#[ignore]
fn dense_path_through_height_at_4000() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("0 0 0 1 k 0.1 0.1 m ");
    for i in 0..20_000u32 {
        let x = if i % 2 == 0 { 9.9 } else { 0.1 };
        content.push_str(&format!("{x} {:.3} l ", 0.1 + f64::from(i) * 0.04995));
    }
    content.push_str("h f");
    let doc = open(&page("0 0 10 1000", &content));
    let pg = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(4000);
    small_a(&mut options);
    options.limits.memory = 64 << 30;
    let whole = ifpdf_render::render(&doc, &pg, &options).expect("in memory");
    let (w, h) = (
        u64::from(whole.plates.width),
        u64::from(whole.plates.height),
    );
    let planes = whole.plates.planes.len() as u64;
    let page_bytes = w * h * planes;
    let live = whole.spent.memory.saturating_sub(page_bytes);
    let row = w * planes;
    let least = 7 * 1024 + 4 * row;
    let hash = |p: &ifpdf_render::Plates| {
        use std::hash::{Hash, Hasher};
        let mut s = std::collections::hash_map::DefaultHasher::new();
        for plane in &p.planes {
            if let ifpdf_render::Samples::U8(v) = &plane.samples {
                v.hash(&mut s);
            }
        }
        s.finish()
    };
    let want = hash(&whole.plates);
    let defaults = options.clone();
    options.content.operators = u64::MAX;
    options.content.work = u64::MAX;
    options.content.bytes = u64::MAX;
    options.content.decoded = usize::MAX;
    options.limits.work = u64::MAX;
    // The chain of refusals from the least memory: each names the memory of its check.
    let mut chain = Vec::new();
    let mut at = least;
    let border = loop {
        let mut probe = options.clone();
        probe.limits.memory = at;
        let (r, passes, _) = run_rows(&doc, &probe);
        if r.result.is_ok() {
            break at;
        }
        let (what, need, _) = limit(&r);
        assert_eq!((what, passes), ("memory", 0), "{at}");
        assert!(
            need > at && chain.len() < 8,
            "{at}: {need}, chain {chain:?}"
        );
        chain.push(need);
        at = need;
    };
    eprintln!(
        "dense path, 4000 ppi: {w} × {h} px, entries {}, the actual peak of the fill {live} B, the least memory {least} B, the refusals name {chain:?}; border − least − actual = {} B",
        whole.spent.records,
        i128::from(border) - i128::from(least) - i128::from(live)
    );
    let mut levels = vec![
        least - 1,
        least,
        least + 2 * row,
        least + (border - least) / 2,
    ];
    for &c in &chain {
        levels.extend([c - 1, c]);
    }
    levels.extend([border + 50 * row, page_bytes + live]);
    for memory in levels {
        for threads in [1, all_threads()] {
            let mut o = options.clone();
            o.limits.memory = memory;
            o.threads = threads;
            let (r, passes, seconds) = run_rows(&doc, &o);
            eprintln!(
                "  memory {memory}, threads {threads}: {}, passes {passes}, {seconds:.1} s, peak {} B",
                outcome(&r),
                r.peak
            );
            if memory < least {
                assert_eq!((limit(&r).0, passes), ("memory", 0));
            } else if memory < border {
                let next = chain.iter().copied().find(|&c| c > memory);
                let (what, got, _) = limit(&r);
                assert_eq!((what, Some(got), passes), ("memory", next, 0), "{memory}");
            } else {
                assert!(r.result.is_ok(), "{memory}: {}", outcome(&r));
                let (got, _, _) = rows_measured(&doc, &pg, &o);
                assert_eq!(
                    hash(&got.unwrap().plates),
                    want,
                    "{memory}: rows ≠ in memory"
                );
            }
            if let Err(Error::Limit { what, .. }) = &r.result {
                assert_eq!(*what, "memory", "{memory}");
            }
            // Above the render limit — only the interpreter (its memory and the decoded, as in the
            // peak formula of this binary) and the reserve C.
            let content = r.content.memory as u64 + r.content.decoded as u64;
            let bound = memory + K * content + C;
            assert!(r.peak <= bound, "peak {} > {bound}", r.peak);
        }
    }
    // With the default work limits at the border — not a memory refusal.
    let mut o = defaults;
    o.limits.memory = border;
    o.threads = all_threads();
    let (r, passes, seconds) = run_rows(&doc, &o);
    eprintln!(
        "  border {border}, default work limits: {}, passes {passes}, {seconds:.1} s",
        outcome(&r)
    );
    assert!(
        !matches!(r.result, Err(Error::Limit { what: "memory", .. })),
        "{}",
        outcome(&r)
    );
}

/// A limit smaller than a row — a wide 14 400 × 10 pt page at 4000 ppi (800 000 px), `memory` of 1
/// MiB — a `memory` refusal before the pass faster than a second, the peak less than 100 MB (RSS —
/// outside, `/usr/bin/time -l … --exact`).
#[test]
#[ignore]
fn memory_below_one_row_refuses_fast() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = open(&page("0 0 14400 10", "0 0 0 1 k 0 0 14400 10 re f"));
    let mut o = Options::new(4000);
    o.limits.memory = 1 << 20;
    o.threads = all_threads();
    // The least of `cpu_time::ROUNDS` wall-clock samples: the render spawns its workers
    // (`threads` = all cores), so the thread clock would undercount, and one wall-clock sample
    // also measures the load of the machine.
    let mut last = None;
    let [least] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (r, passes, seconds) = run_rows(&doc, &o);
        last = Some((r, passes));
        std::time::Duration::from_secs_f64(seconds)
    });
    let (r, passes) = last.expect("cpu_time::least takes at least one sample");
    let seconds = least.as_secs_f64();
    eprintln!(
        "memory 1 MiB, row 800 000 px: {}, {seconds:.3} s, peak {} B",
        outcome(&r),
        r.peak
    );
    assert_eq!((limit(&r).0, passes), ("memory", 0));
    assert!(seconds < 1.0 && r.peak < 100_000_000);
}

//
//
fn means(ppi: u32) -> Options {
    let mut options = Options::new(ppi);
    options.unavailable = common::names_means();
    options
}

// The live peak of a streaming render within `memory` ----------

/// Phase A ceilings of 1 MiB each: at the default ceilings phase A reserves about 2.9 GiB and
/// hides the copies of a pass at any limit a test can afford.
fn mib_a(options: &mut Options) {
    for ceiling in [
        &mut options.limits.clip_cache,
        &mut options.limits.image_cache,
        &mut options.limits.image_bytes,
        &mut options.limits.codec_memory,
    ] {
        *ceiling = 1 << 20;
    }
    options.fonts.cache = 1 << 20;
    options.fonts.memory = 1 << 20;
    options.color.cache = 1 << 20;
}

/// T1 (a): a `width` × `height` pt page with CMYK and two Separation spot fills over it in
/// turn, no transparency: bands and their join, no compositor. 120 fills put the phase A work
/// `pixels` of a 5.8 Mpx page over the cheap-page bound (2²⁹, `list.rs`), so the page goes by
/// bands, not by one band for the whole pass.
fn spots_over_page(width: u32, height: u32) -> Vec<u8> {
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";
    let rect = format!("0 0 {width} {height} re f");
    let mut content = String::new();
    for k in 0..40 {
        let t = f64::from(k % 10) / 10.0;
        content.push_str(&format!(
            "{t} 0.3 0.4 0.1 k {rect} /S0 cs {t} scn {rect} /S1 cs {t} scn {rect} "
        ));
    }
    let mut pdf = Pdf::new(&format!("0 0 {width} {height}"), &content);
    pdf.resources = format!(
        "/ColorSpace << /S0 [/Separation /SpotA /DeviceCMYK {tint}] \
         /S1 [/Separation /SpotB /DeviceCMYK {tint}] >>"
    );
    pdf.bytes()
}

/// T1 (b): a `width` × `height` pt page with a CMYK page `/Group` and two nested transparency
/// groups, each a fill over the page under `ca` 0.5: the compositor page buffer and its stack.
fn groups_over_page(width: u32, height: u32) -> Vec<u8> {
    let rect = format!("0 0 {width} {height} re f");
    let mut pdf = Pdf::new(
        &format!("0 0 {width} {height}"),
        &format!("0.1 0.2 0.3 0 k {rect} /G gs /F0 Do"),
    );
    pdf.page
        .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
    pdf.resources = "/ExtGState << /G << /ca 0.5 >> >> /XObject << /F0 5 0 R >>".into();
    let form = |next: &str| {
        format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 {width} {height}] /Group << /S \
             /Transparency >> /Resources << /ExtGState << /G << /ca 0.5 >> >>{next} >>"
        )
    };
    pdf.objects = vec![
        stream(
            &form(" /XObject << /F1 6 0 R >>"),
            format!("0.5 0 0 0 k {rect} /G gs /F1 Do").as_bytes(),
        ),
        stream(&form(""), format!("0 0.5 0 0 k {rect}").as_bytes()),
    ];
    pdf.bytes()
}

/// `render_rows` on 4 threads with phase A's ceilings at 1 MiB and `memory` 40 MiB, on a page
/// that the plan of the base put in one pass: the live peak of the call is within `memory`, the
/// outcome is `Ok`, and the page goes in passes (else the case proves nothing). (a) catches the
/// join copy of the bands outside the plan and the fills' budget; (b) catches the compositor
/// budget that ignores the join copy.
#[test]
fn streaming_peak_within_memory() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let memory: u64 = 40 << 20;
    let cases: [(&str, Vec<u8>); 2] = [
        ("(a) CMYK and two spot fills", spots_over_page(2600, 2218)),
        (
            "(b) page group and two nested groups",
            groups_over_page(2000, 1600),
        ),
    ];
    // Every case runs and prints before the first assertion: one run shows them all.
    let runs: Vec<(&str, Run, u32)> = cases
        .into_iter()
        .map(|(case, bytes)| {
            let doc = open(&bytes);
            let mut o = Options::new(72);
            o.threads = 4;
            mib_a(&mut o);
            o.limits.memory = memory;
            let (r, passes, seconds) = run_rows(&doc, &o);
            eprintln!(
                "T1 {case}: {}, passes {passes}, {seconds:.2} s, peak {} B, memory {memory} B",
                outcome(&r),
                r.peak
            );
            (case, r, passes)
        })
        .collect();
    for (case, r, passes) in runs {
        assert!(
            r.peak <= memory,
            "{case}: peak {} > memory {memory}",
            r.peak
        );
        assert!(r.result.is_ok(), "{case}: {}", outcome(&r));
        assert!(passes >= 2, "{case}: passes {passes}");
    }
}
