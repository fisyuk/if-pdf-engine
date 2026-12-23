//! Limits, bombs, memory. `#[ignore]`, release, one at a time:
//!
//! ```sh
//! cargo test --release -p ifpdf-separate --test bombs --no-run
//! /usr/bin/time -l <binary> --ignored --exact <test> --nocapture
//! ```
//!
//! `realloc` — `alloc(new)`, then `dealloc(old)`. The peak ≤ K × (the largest `Spent::memory` of
//! the render + the memory and decompressed data of the interpreter + 2 × the largest plate +
//! outputs) + C. The C memory of the JPEG encoder is not seen by this allocator — it is checked by
//! RSS from outside.
#![allow(unsafe_code)]

mod util;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ifpdf_separate::Limits;
use util::*;

/// The factor and reserve of the peak formula (initial).
const K: u64 = 3;
const C: u64 = 16 << 20;

struct Counting;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(size: usize) {
    let now = CURRENT.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: every call is passed to the system allocator as is; the counters are atomic.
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

/// Bombs one at a time: the peak counter is shared.
static SERIAL: Mutex<()> = Mutex::new(());

/// A run with a peak beyond the memory before it, and the time.
fn measured(limits: Limits, options: sep::Options, pdf: &[u8]) -> (Run, u64, f64) {
    let engine = engine_with(limits);
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let started = Instant::now();
    let run = run(&engine, options, pdf);
    let seconds = started.elapsed().as_secs_f64();
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    (run, peak, seconds)
}

/// The terms of the peak formula of one page: the render estimate, the interpreter, the plate.
struct Bound {
    render: u64,
    content: u64,
    plate: u64,
}

/// The render of page `number` outside the measurement: its `Spent::memory`, the memory and
/// decompressed data of the interpreter, the largest plate.
fn bound_of(pdf: &[u8], number: usize, ppi: u32, bits16: bool) -> Bound {
    let doc =
        ifpdf_model::Document::open(ifpdf_model::Bytes::from(pdf.to_vec()), &Default::default())
            .unwrap();
    let page = doc.page(number).unwrap().unwrap();
    let mut options = ifpdf_render::Options::new(ppi);
    if bits16 {
        options.bits = ifpdf_render::Bits::Sixteen;
    }
    let (result, spent, content) = ifpdf_render::render_measured(&doc, &page, &options);
    let plates = result.unwrap().plates;
    let plate = u64::from(plates.width) * u64::from(plates.height) * if bits16 { 2 } else { 1 };
    Bound {
        render: spent.memory,
        content: content.memory as u64 + content.decoded as u64,
        plate,
    }
}

fn check_peak(name: &str, peak: u64, bound: &Bound, outputs: u64) -> u64 {
    let limit = K * (bound.render + bound.content + 2 * bound.plate + outputs) + C;
    eprintln!(
        "{name}: peak {} MiB; render {} MiB, interpreter {} MiB, plate {} MiB, outputs {} MiB; bound {} MiB",
        peak >> 20,
        bound.render >> 20,
        bound.content >> 20,
        bound.plate >> 20,
        outputs >> 20,
        limit >> 20
    );
    assert!(peak <= limit, "{name}: peak {peak} > {limit}");
    limit
}

fn outputs_bytes(run: &Run) -> u64 {
    run.outputs.iter().map(|o| o.bytes.len() as u64).sum()
}

const A4: &str = "0 0 595 842";

/// `output_bytes` = 1 MiB, 50 A4 pages at 300 ppi, `tiff` — `separate.limit` by fact, no outputs.
#[test]
#[ignore]
fn output_limit_one_mib_fifty_a4_pages() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let content =
        "0.2 0.4 0.6 0.8 k 50 50 495 742 re f 0 0 0 1 k 100 100 m 500 700 l 300 800 l h f";
    let pdf = pdf(&vec![page(A4, content); 50]);
    let bound = bound_of(&pdf, 1, 300, false);
    let limits = Limits {
        output_bytes: 1 << 20,
        ..Limits::default()
    };
    let (run, peak, seconds) = measured(
        limits,
        sep::Options {
            ppi: 300,
            format: sep::Format::Tiff,
            ..Default::default()
        },
        &pdf,
    );
    assert_eq!(error_code(&run).as_deref(), Some("separate.limit"));
    assert!(error_text(&run).contains("pages"), "{}", error_text(&run));
    eprintln!("{}; {seconds:.2} s", error_text(&run));
    check_peak("1 MiB, 50 × A4", peak, &bound, 1 << 20);
}

/// A PDF of about 1 KB: one empty A4 repeated in `/Kids` 10,000 times, 300 ppi; the same with a
/// common Flate stream of 256 MiB — `separate.limit` (`samples`) without running the interpreter:
/// the peak is much less than the decompressed stream.
#[test]
#[ignore]
fn kids_repeats_are_samples_limit_before_census() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let empty = kids(4, A4, "", b"");
    eprintln!("file: {} bytes", empty.len());
    assert!(empty.len() < 2_000, "{}", empty.len());
    let flate = kids(4, A4, "/Filter /FlateDecode", &deflated_spaces(256 << 20));
    eprintln!("file with Flate 256 MiB: {} bytes", flate.len());
    for (name, pdf) in [("пустая", &empty), ("Flate 256 MiB", &flate)] {
        let (run, peak, seconds) = measured(
            Limits::default(),
            sep::Options {
                ppi: 300,
                ..Default::default()
            },
            pdf,
        );
        assert_eq!(
            error_code(&run).as_deref(),
            Some("separate.limit"),
            "{name}"
        );
        assert!(
            error_text(&run).starts_with("before the census: "),
            "{name}: {}",
            error_text(&run)
        );
        eprintln!(
            "{name}: {}; peak {} KiB, {seconds:.2} s",
            error_text(&run),
            peak >> 10
        );
        // Without the interpreter: the peak is the model and the geometry, not the 256 MiB stream.
        assert!(peak < 16 << 20, "{name}: peak {peak}");
    }
}

/// 100 pages of 10 × 10 pt — repeats in `/Kids` with a common Flate stream of 64 MiB of spaces, 72
/// ppi. `samples` does not hold them; the interpreter work limit per call — `separate.limit` at the
/// census faster than 5 s (without it — about 20 s: every page decompresses and reads 64 MiB three
/// times).
#[test]
#[ignore]
fn kids_repeats_of_heavy_stream_are_work_limit() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let pdf = kids(
        2,
        "0 0 10 10",
        "/Filter /FlateDecode",
        &deflated_spaces(64 << 20),
    );
    eprintln!("file: {} bytes", pdf.len());
    let (run, peak, seconds) = measured(
        Limits::default(),
        sep::Options {
            ppi: 72,
            ..Default::default()
        },
        &pdf,
    );
    let text = error_text(&run);
    eprintln!("{text}; peak {} MiB, {seconds:.2} s", peak >> 20);
    assert_eq!(
        error_code(&run).as_deref(),
        Some("separate.limit"),
        "{text}"
    );
    assert!(
        text.starts_with("page ") && text.contains(", census: ") && text.contains("pages"),
        "{text}"
    );
    assert!(seconds < 5.0, "{seconds:.2} s");
}

/// 1,100 × 10 pt, 6,000 ppi, `jpeg` — `separate.size` before the render.
#[test]
#[ignore]
fn jpeg_side_is_size_before_render() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let pdf = pdf(&[page("0 0 1100 10", "0 0 0 1 k 0 0 1100 10 re f")]);
    let (run, peak, _) = measured(
        Limits::default(),
        sep::Options {
            ppi: 6000,
            format: sep::Format::Jpeg,
            ..Default::default()
        },
        &pdf,
    );
    assert_eq!(error_code(&run).as_deref(), Some("separate.size"));
    assert!(
        error_text(&run).contains("JPEG side 91667 px"),
        "{}",
        error_text(&run)
    );
    eprintln!("{}; peak {} KiB", error_text(&run), peak >> 10);
    // Neither a plate (91,667 × 833 bytes) nor an encoder buffer.
    assert!(peak < 4 << 20, "peak {peak}");
}

/// 10,000 empty pages of 10 × 10 pt, `png` — `Ok`; the peak does not grow with the number of pages
/// beyond the outputs: the raster and encoder buffers of a page do not accumulate. The outputs here
/// are the file bytes and the report (JSON): the file record in `Ctx`, the page `Data` and its JSON
/// grow with the pages; their growth per page is constant, not more than 8 KiB at 5 files per page.
#[test]
#[ignore]
fn ten_thousand_small_pages_png() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut over = Vec::new();
    for count in [1_000usize, 10_000] {
        let pdf = pdf(&vec![page("0 0 10 10", ""); count]);
        let bound = bound_of(&pdf, 1, 300, false);
        let (run, peak, seconds) = measured(
            Limits::default(),
            sep::Options {
                format: sep::Format::Png,
                ..Default::default()
            },
            &pdf,
        );
        assert_eq!(run.outcome.status, Status::Ok, "{}", error_text(&run));
        assert_eq!(run.outputs.len(), count * 5);
        let files = outputs_bytes(&run);
        let report = serde_json::to_vec(&run.outcome).unwrap().len() as u64;
        let input = pdf.len() as u64;
        check_peak(
            &format!("{count} страниц"),
            peak,
            &bound,
            files + report + 2 * input,
        );
        let rest = peak.saturating_sub(files + report + 2 * input);
        eprintln!(
            "{count} pages: {seconds:.2} s; files {} KiB, report {} KiB, input {} KiB, peak − files − report − 2 × input {} KiB",
            files >> 10,
            report >> 10,
            input >> 10,
            rest >> 10
        );
        over.push(rest);
    }
    let per_page = over[1].saturating_sub(over[0]) / 9_000;
    eprintln!("growth per page beyond files and report: {per_page} bytes");
    assert!(per_page <= 8 << 10, "{per_page}");
}

/// 60 spot inks with a common name start of 252 bytes, A4 at 300 ppi, `tiff` (step 4): `Ok`, 65
/// files with different names — 64 plates and the composite; the spot ink names are truncated (`~`)
/// and differ by the number `s<k>` (R5).
#[test]
#[ignore]
fn sixty_spots_with_common_prefix() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let common = "Spot".repeat(63);
    let mut resources = String::from("/ColorSpace <<");
    let mut content = String::new();
    for k in 0..60u32 {
        let (c, m, y) = (k % 4, (k / 4) % 4, (k / 16) % 4);
        resources.push_str(&format!(
            " /S{k} [/Separation /{common}{k:02} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0.{c} 0.{m} 0.{y} 0.1] /N 1 >>]"
        ));
        let (x, z) = (20 + 70 * (k % 8), 20 + 90 * (k / 8));
        content.push_str(&format!("/S{k} cs 1 scn {x} {z} 120 120 re f "));
    }
    resources.push_str(" >>");
    let pdf = pdf(&[PageSpec {
        media: A4,
        resources: &resources,
        content: &content,
    }]);
    let bound = bound_of(&pdf, 1, 300, false);
    let (run, peak, seconds) = measured(
        Limits::default(),
        sep::Options {
            ppi: 300,
            ..Default::default()
        },
        &pdf,
    );
    assert_eq!(run.outcome.status, Status::Ok, "{}", error_text(&run));
    let files = names(&run);
    assert_eq!(files.len(), 65);
    let unique: std::collections::BTreeSet<String> =
        files.iter().map(|f| f.to_lowercase()).collect();
    assert_eq!(unique.len(), 65, "names repeat without regard to case");
    assert!(files.iter().all(|f| f.len() <= 255));
    let spots: Vec<&String> = files.iter().filter(|f| f.starts_with("p1s")).collect();
    assert_eq!(spots.len(), 60);
    assert!(spots.iter().all(|f| f.ends_with("~).tif")), "{spots:?}");
    assert_eq!(files.last().map(String::as_str), Some("p1.tif"));
    eprintln!("60 spot inks: {seconds:.2} s, files {}", files.len());
    check_peak("60 spot inks", peak, &bound, outputs_bytes(&run));
}

/// A page 60,000² px at `memory` 4 GiB, all threads, TIFF to disk through the host factory — the
/// peak of live bytes of the process (a counting allocator over the system one) is not more than
/// `memory`. The RSS peak — from outside (`/usr/bin/time -l`; with `MallocLargeCache=0` and
/// without); the course of live bytes — samples every 100 ms.
///
#[test]
#[ignore]
fn sixty_thousand_square_live_bytes() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let memory: u64 = 4 << 30;
    let dir = std::env::temp_dir().join(format!("s136-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pdf = pdf(&[page("0 0 14400 14400", "0.5 0 0 0 k 0 0 7200 14400 re f")]);
    let sink = FileSink::new(dir.clone());
    let resources = ifpdf_host::Resources {
        threads: std::thread::available_parallelism().map_or(1, |n| n.get()),
        memory,
        ..ifpdf_host::Resources::default()
    };
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sampler = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let mut samples = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                samples.push((
                    started.elapsed().as_secs_f64(),
                    CURRENT.load(Ordering::Relaxed),
                ));
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            samples
        })
    };
    let started = Instant::now();
    let done = run_with(
        &engine(),
        &sep::Options {
            ppi: 300,
            ..Default::default()
        },
        &pdf,
        &sink,
        resources,
    );
    let seconds = started.elapsed().as_secs_f64();
    stop.store(true, Ordering::Relaxed);
    let samples = sampler.join().unwrap();
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    assert_eq!(done.outcome.status, Status::Ok, "{}", error_text(&done));
    let kept: u64 = done.outputs.iter().map(|o| o.bytes.len() as u64).sum();
    eprintln!(
        "A7 live bytes: 60,000² px, memory {memory}, {seconds:.1} s; live peak {peak} B ({:.3} × memory); output bytes in memory {kept}",
        peak as f64 / memory as f64
    );
    let step = (samples.len() / 40).max(1);
    for (t, now) in samples.iter().step_by(step) {
        eprintln!("  {t:7.1} s  {:>6} MiB", now.saturating_sub(base) >> 20);
    }
    for name in sink.names() {
        let path = dir.join(name);
        eprintln!("  file: {} B", std::fs::metadata(&path).unwrap().len());
    }
    std::fs::remove_dir_all(&dir).unwrap();
    // The `memory` limit is held by the accounting of the render and the write, not by the
    // allocator: live bytes are not more than the limit (RSS beyond it is retention of freed memory
    // by the allocator).
    assert!(peak <= memory, "live peak {peak} > memory {memory}");
}

/// Phase A ceilings of 1 MiB each through the test hook: at the default ceilings phase A reserves
/// about 2.9 GiB and hides the held pass at any limit a test can afford.
fn mib_a(options: &mut ifpdf_render::Options) {
    options.limits.clip_cache = 1 << 20;
    options.limits.image_cache = 1 << 20;
    options.limits.image_bytes = 1 << 20;
    options.limits.codec_memory = 1 << 20;
    options.fonts.cache = 1 << 20;
    options.fonts.memory = 1 << 20;
    options.color.cache = 1 << 20;
}

/// `separate` to disk on 4 threads with phase A's ceilings at 1 MiB and `memory` 48 MiB, a 5,120²
/// pt page at 72 ppi (four 26 Mpx plates, 105 MB: at least three passes): the live peak of the
/// call is within `memory` and the outcome is `Ok`. (a) the `tiffsep` settings (LZW plates and
/// the TIFF composite) catch the held first pass and the writer outside the budget; (b) the
/// `tiffsep1` settings with compression None catch the 1-bit page planes outside the budget
/// beside the render (decision 4). Not G4: the 1-bit files are encoded whole in memory at the
/// close of the page, a holder outside decision 4 with no worst-case bound for the CCITT
/// encodings.
#[test]
#[ignore]
fn separate_peak_within_memory() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let memory: u64 = 48 << 20;
    let pdf = pdf(&[page(
        "0 0 5120 5120",
        "0.2 0.3 0.4 0.1 k 0 0 5120 5120 re f 0 0.5 0 0 k 0 0 2560 5120 re f",
    )]);
    let tiffsep = sep::Options {
        ppi: 72,
        format: sep::Format::Tiff,
        compression: sep::Compression::Lzw,
        plates: true,
        composite: true,
        ..Default::default()
    };
    let tiffsep1 = sep::Options {
        ppi: 72,
        format: sep::Format::Tiff,
        compression: sep::Compression::None,
        plates: true,
        composite: false,
        onebit: Some(sep::OneBit::Plates {
            compression: sep::OneBitCompression::None,
            screens: sep::Screens::new([72.0; 2]).unwrap(),
        }),
        ..Default::default()
    };
    let engine = sep::Separate {
        render_tune: Some(mib_a),
        ..engine()
    };
    // Every case runs and prints before the first assertion: one run shows them all.
    let mut runs = Vec::new();
    for (case, options) in [("(a) tiffsep", tiffsep), ("(b) tiffsep1", tiffsep1)] {
        let dir = std::env::temp_dir().join(format!("s194-t2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sink = FileSink::new(dir.clone());
        let resources = ifpdf_host::Resources {
            threads: 4,
            memory,
            ..ifpdf_host::Resources::default()
        };
        let base = CURRENT.load(Ordering::Relaxed);
        PEAK.store(base, Ordering::Relaxed);
        let started = Instant::now();
        let done = run_with(&engine, &options, &pdf, &sink, resources);
        let seconds = started.elapsed().as_secs_f64();
        let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
        let files = sink.names().len();
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!(
            "T2 {case}: {:?} {}, files {files}, {seconds:.1} s, peak {peak} B, memory {memory} B",
            done.outcome.status,
            error_text(&done)
        );
        runs.push((case, done, peak));
    }
    for (case, done, peak) in runs {
        assert!(peak <= memory, "{case}: live peak {peak} > memory {memory}");
        assert_eq!(
            done.outcome.status,
            Status::Ok,
            "{case}: {}",
            error_text(&done)
        );
    }
}
