//! A5 of transparency: limits, bombs, a memory comparison. `#[ignore]`, release, one at a time:
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --features probes --test transparency_bombs -- --ignored --test-threads=1
//! ```
//!
//! The counting allocator and the peak formula are as in `bombs.rs`.
//!
//! 16 bits: the same set with `PDFE_BOMBS_BITS=16`: the outcome is by the estimate ×2 (where it
//! is above the limit: `Limit` `memory` before the allocation, otherwise as at 8 bits).
//!
#![allow(unsafe_code)]

#[path = "text/bombfonts.rs"]
mod bombfonts;
mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_render::{Bits, Error, Options, Rendered, Spent, render_measured};

/// A run at 16 bits (`PDFE_BOMBS_BITS=16`).
fn sixteen() -> bool {
    std::env::var("PDFE_BOMBS_BITS").is_ok_and(|v| v == "16")
}

/// The render parameters with the bit depth of the run.
fn opts(ppi: u32) -> Options {
    let mut o = Options::new(ppi);
    if sixteen() {
        o.bits = Bits::Sixteen;
    }
    o
}

/// [`opts`] for the pages of a million objects: they check that the count is the same in two runs
/// and that the peak holds, for which `pixels` of 2^33 do as well as the default.
fn million(ppi: u32) -> Options {
    let mut o = opts(ppi);
    o.limits.pixels = 1 << 33;
    o
}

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

// SAFETY: every call is passed to the system allocator as it is; the counters are atomic.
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
        // SAFETY: `ptr` and `layout` come from this allocator; the new size is not 0.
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

/// Bombs go one at a time: the peak counter is shared.
static SERIAL: Mutex<()> = Mutex::new(());

struct Run {
    result: Result<Rendered, Error>,
    spent: Spent,
    content: ifpdf_content::Spent,
    /// The peak above the memory before the render, in bytes.
    peak: u64,
}

fn run(bytes: &[u8], options: &Options) -> Run {
    run_doc(&open(bytes), options)
}

/// The fastest of five runs of each of `N` scenes with its wall-clock time, the scenes taking
/// turns, so a stretch of load falls on all of them alike; `scene(index)` runs scene `index`
/// once. The wall clock: this crate has no thread CPU clock (`ifpdf-cos` `tests/cpu_time`
/// needs `libc` or `windows-sys`).
fn fastest<const N: usize>(scene: impl Fn(usize) -> Run) -> [(std::time::Duration, Run); N] {
    let mut best: [Option<(std::time::Duration, Run)>; N] = std::array::from_fn(|_| None);
    for _ in 0..5 {
        for (index, slot) in best.iter_mut().enumerate() {
            let start = std::time::Instant::now();
            let run = scene(index);
            let spent = start.elapsed();
            if slot.as_ref().is_none_or(|(least, _)| spent < *least) {
                *slot = Some((spent, run));
            }
        }
    }
    best.map(|slot| slot.expect("five rounds"))
}

fn run_doc(doc: &ifpdf_model::Document, options: &Options) -> Run {
    let page = doc.page(1).unwrap().unwrap();
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, spent, content) = render_measured(doc, &page, options);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    // With `PDFE_BOMBS_DEVICES=1` the same input with the same parameters on the RGB and gray
    // devices, after the peak is measured; the result is `Ok` or `Err`, not a panic.
    if std::env::var("PDFE_BOMBS_DEVICES").is_ok_and(|v| v == "1") {
        for process in [ifpdf_render::Process::Rgb, ifpdf_render::Process::Gray] {
            let o = common::robust::on_device(options, process);
            if let (Err(e), _, _) = render_measured(doc, &page, &o) {
                assert_ne!(e.code(), "render.options", "{process:?}: {e}");
            }
        }
    }
    Run {
        result,
        spent,
        content,
        peak,
    }
}

/// The peak in the formula: with the planes for `Ok`, without them for a refusal before the
/// allocation.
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

const A4: &str = "0 0 595 842";

/// The file: a page `content` with resources `resources` and objects from number 5.
fn file(media: &str, content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf.bytes()
}

fn form(dict: &str, content: &str) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form {dict}"),
        content.as_bytes(),
    )
}

fn pdf_limit(run: &Run) -> bool {
    matches!(&run.result, Err(Error::Pdf(e)) if e.kind == ifpdf_model::ErrorKind::Limit)
}

/// 1 025 nested forms with `/Group`, a 10 × 10 pt frame: `Limit` `depth` of the interpreter.
#[test]
#[ignore]
fn nested_groups_hit_depth() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 1025;
    let objects: Vec<Vec<u8>> = (0..n)
        .map(|i| {
            let next = if i + 1 < n {
                format!("/Resources << /XObject << /F {} 0 R >> >>", 6 + i)
            } else {
                String::new()
            };
            let content = if i + 1 < n {
                "0 0 0 1 k 0 0 10 10 re f /F Do"
            } else {
                ""
            };
            form(
                &format!("/BBox [0 0 10 10] /Group << /S /Transparency >> {next}"),
                content,
            )
        })
        .collect();
    let run = run(
        &file("0 0 10 10", "/F Do", "/XObject << /F 5 0 R >>", objects),
        &opts(72),
    );
    assert!(pdf_limit(&run), "{:?}", run.result.as_ref().err());
}

/// 200 nested groups over the whole A4, a fill of the whole page at each level, 300 ppi, 768 MiB:
/// `Limit` `memory` before the allocation (about the 13th level).
#[test]
#[ignore]
fn nested_full_groups_hit_memory() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 200;
    let objects: Vec<Vec<u8>> = (0..n)
        .map(|i| {
            let next = if i + 1 < n {
                format!("/Resources << /XObject << /F {} 0 R >> >>", 6 + i)
            } else {
                String::new()
            };
            let content = if i + 1 < n {
                "0.1 0 0 0 k 0 0 595 842 re f /F Do"
            } else {
                "0.1 0 0 0 k 0 0 595 842 re f"
            };
            form(
                &format!("/BBox [0 0 595 842] /Group << /S /Transparency >> {next}"),
                content,
            )
        })
        .collect();
    let mut options = opts(300);
    options.limits.memory = 768 << 20;
    let run = run(
        &file(A4, "/F Do", "/XObject << /F 5 0 R >>", objects),
        &options,
    );
    let (what, need, limit) = limit(&run);
    assert_eq!(what, "memory");
    assert!(need > limit);
    check_peak("nested_full_groups_hit_memory", &run, true);
}

/// A form with `/Group` over the whole A4 and a fill of the whole frame, `Do` × 10⁶, 72 ppi:
/// `Limit` `pixels`; the work is the same in the two runs.
#[test]
#[ignore]
fn million_group_calls_hit_pixels() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let objects = vec![form(
        "/BBox [0 0 595 842] /Group << /S /Transparency >>",
        "0 0 0 1 k 0 0 595 842 re f",
    )];
    let content = "/F Do\n".repeat(1_000_000);
    let bytes = file(A4, &content, "/XObject << /F 5 0 R >>", objects);
    let a = run(&bytes, &million(72));
    let b = run(&bytes, &million(72));
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent, b.spent);
    check_peak("million_group_calls_hit_pixels", &a, true);
}

/// `re B` over the whole A4 with `ca` and `CA` 0.5 × 10⁶, 72 ppi (step 5v): each has an implicit
/// knockout group §11.7.4.4 on the frame of the path, every second one under a mask; the frames and
/// the stroke count in the work: `Limit` `pixels`; the work is the same in the two runs.
#[test]
#[ignore]
fn million_fill_strokes_hit_pixels() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let content =
        "/E gs 0 0 0 1 k 1 0 0 0 K 4 w 2 2 591 838 re B /N gs 2 2 591 838 re B\n".repeat(500_000);
    let bytes = file(
        A4,
        &content,
        "/ExtGState << /E << /ca 0.5 /CA 0.5 >> /N << /ca 0.5 /CA 0.3 /SMask << \
         /S /Luminosity /G 5 0 R >> >> >>",
        vec![mask_group()],
    );
    let a = run(&bytes, &million(72));
    let b = run(&bytes, &million(72));
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent, b.spent);
    check_peak("million_fill_strokes_hit_pixels", &a, true);
}

/// 10⁵ strokes with `CA 0.5` dashed `[0.5 0.5]` across A4, 300 ppi (step 5v): a stroke is a union
/// of pieces (2 000 per stroke), the memory of the union is within the fill limit; `Ok` or `Limit`
/// after the planes are allocated, the peak is in the formula, the work is the same in the two
/// runs.
#[test]
#[ignore]
fn dashed_strokes_union_bounded() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/E gs 1 0 0 0 K 1 w [0.5 0.5] 0 d\n");
    for i in 0..100_000u32 {
        let y = 1.0 + f64::from(i % 8_400) * 0.1;
        content.push_str(&format!("0 {y:.1} m 595 {:.1} l S\n", 842.0 - y));
    }
    let bytes = file(A4, &content, "/ExtGState << /E << /CA 0.5 >> >>", vec![]);
    let a = run(&bytes, &opts(300));
    match &a.result {
        Ok(_) | Err(Error::Limit { .. }) => check_peak("dashed_strokes_union_bounded", &a, true),
        Err(e) => panic!("{e}"),
    }
    let b = run(&bytes, &opts(300));
    assert_eq!(a.spent, b.spent);
    eprintln!(
        "dashed_strokes_union_bounded: {:?}, work {}, pixels {}, strokes {}",
        a.result.as_ref().map(|_| ()).map_err(|e| e.to_string()),
        a.spent.work,
        a.spent.pixels,
        a.spent.strokes
    );
}

/// One `S` of ~10⁷ dashes with `CA 0.5`, 72 ppi, `limits.memory` 768 MiB: under the feature the
/// pieces accumulate by one path: its memory is in the count `Spent::memory`, the limit fires on
/// the path before the fill: `Limit` `memory`, the peak is in the formula.
///
#[test]
#[ignore]
fn one_dashed_stroke_path_hits_memory() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/E gs 0 0 0 1 K 1 w 0 J [1 1] 0 d\n");
    // 297 dashes per row × 33 700 rows ≈ 10⁷.
    for i in 0..33_700u32 {
        let y = 1.0 + f64::from(i % 8_400) * 0.1;
        content.push_str(&format!("0 {y:.1} m 595 {y:.1} l\n"));
    }
    content.push_str("S\n");
    let bytes = file(A4, &content, "/ExtGState << /E << /CA 0.5 >> >>", vec![]);
    let mut options = opts(72);
    options.limits.memory = 768 << 20;
    let start = std::time::Instant::now();
    let run = run(&bytes, &options);
    eprintln!(
        "one_dashed_stroke_path_hits_memory: {:?}, {:.1} s, segments {}",
        limit(&run),
        start.elapsed().as_secs_f64(),
        run.spent.stroke_segments
    );
    assert_eq!(limit(&run).0, "memory");
    check_peak("one_dashed_stroke_path_hits_memory", &run, true);
    assert!(
        run.peak <= options.limits.memory + C,
        "peak {} > limits.memory {} + C",
        run.peak,
        options.limits.memory
    );
}

/// An image with its own `/SMask` over the whole A4, `Do` × 10⁶, 72 ppi: `Limit` `pixels`: the
/// mask and the group of the image count in the work; the work is the same in the two runs.
///
#[test]
#[ignore]
fn million_smask_images_hit_pixels() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /SMask 6 0 R",
        &[0, 0, 0, 255, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0],
    );
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[255, 128, 64, 0],
    );
    let content = "q 595 0 0 842 0 0 cm /Im Do Q\n".repeat(1_000_000);
    let bytes = file(A4, &content, "/XObject << /Im 5 0 R >>", vec![image, smask]);
    let a = run(&bytes, &million(72));
    let b = run(&bytes, &million(72));
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent, b.spent);
    check_peak("million_smask_images_hit_pixels", &a, true);
}

/// 10⁵ images with their own `/SMask` under a state mask, interleaved with fills under another mask
/// (10 after each), 72 ppi: each `gs` has its own mask holder; the accounting of masks under an
/// image with its own mask has no scan, the time is bounded. `Ok`, the work is the same in the two
/// runs.
#[test]
#[ignore]
fn smask_images_between_masks_bounded() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /SMask 6 0 R",
        &[0, 0, 0, 255, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0],
    );
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[255, 128, 64, 0],
    );
    let group = |g: &str| {
        form(
            "/BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
            &format!("{g} g 0 0 10 10 re f"),
        )
    };
    let step = format!(
        "/M1 gs q 10 0 0 10 0 0 cm /Im Do Q /M2 gs 0 0 0 1 k\n{}",
        "0 0 3 3 re f\n".repeat(10)
    );
    let content = step.repeat(100_000);
    let resources = "/XObject << /Im 5 0 R >> /ExtGState << \
         /M1 << /SMask << /S /Luminosity /G 7 0 R >> >> \
         /M2 << /SMask << /S /Luminosity /G 8 0 R >> >> >>";
    let bytes = file(
        A4,
        &content,
        resources,
        vec![image, smask, group("0.5"), group("0.8")],
    );
    // The bound is under 10 times the idle time: the fastest of five runs.
    let [(time, a)] = fastest(|_| run(&bytes, &opts(72)));
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    eprintln!(
        "smask_images_between_masks_bounded: {:.2} s",
        time.as_secs_f64()
    );
    // Without accounting by key (a scan of masks for every object): 22 s, with it: 3.9 s (the M
    // series, release).
    assert!(time.as_secs() < 15, "{time:?}");
    check_peak("smask_images_between_masks_bounded", &a, true);
}

/// A Type 3 glyph with `d1` of 10⁶ fills 1 × 1 under a compositor, 72 ppi: the fills of a glyph
/// with a cache accumulate to its end: the parts are merged every 256, the memory is in the
/// formula; `Ok`, the work is the same in the two runs.
#[test]
#[ignore]
fn type3_glyph_million_fills() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut proc = String::from("1000 0 0 0 1000 1000 d1\n");
    for i in 0..1_000_000u32 {
        proc.push_str(&format!("{} {} 1 1 re f\n", (i * 7) % 990, (i * 13) % 990));
    }
    let glyph = stream("", proc.as_bytes());
    let font = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
          /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> \
          /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
          /Widths [1000] /Resources << >> >>"
        .to_vec();
    let content = "/H gs 0 0 0 1 k BT /T 200 Tf 50 300 Td (a) Tj ET\n";
    let bytes = file(
        A4,
        content,
        "/ExtGState << /H << /ca 0.5 >> >> /Font << /T 6 0 R >>",
        vec![glyph, font],
    );
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    check_peak("type3_glyph_million_fills", &a, true);
}

/// The embedded Liberation Sans: objects 5 (program), 6 (descriptor), 7 (font).
fn sans_objects() -> Vec<Vec<u8>> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf");
    let program = std::fs::read(&path).expect("Liberation Sans");
    vec![
        stream(&format!("/Length1 {}", program.len()), &program),
        b"<< /Type /FontDescriptor /FontName /LiberationSans /Flags 32 \
          /FontBBox [-543 -303 1301 980] /ItalicAngle 0 /Ascent 905 /Descent -212 \
          /CapHeight 729 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans \
          /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>"
            .to_vec(),
    ]
}

/// A show of 10⁵ glyphs 'I' of mode 2 under a compositor (`ca CA 0.5`, `TK` false), A4 at 600 ppi;
/// the line is rotated by 45°, `TJ` spreads the glyphs over the whole diagonal of the page: the
/// frame of the show is the size of the page (merging the show by a bitmap of the common frame
/// every 256 glyphs is O(glyphs × area)). The gs mode is the path of the whole show as one object;
/// by the standard it is glyph by glyph with a comparison of overlaps. Both are `Ok`, the peak is
/// in the formula, the time is at most 4 times that of the same page without a compositor plus 2 s
/// (measured: 1.1 and 2.0 s against 0.85 s; merging by bitmap: 10.8 s).
///
#[test]
#[ignore]
fn text_show_scattered_glyphs() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // The glyph 'I' is 278/1000 em (a rectangle: the path of the show is within the limit `edges`);
    // font size 6: the step along the line is (278 − n) · 6 / 1000 pt.
    let mut tj = String::from("[");
    let mut x = 0i64;
    for i in 0..100_000i64 {
        let next = (i * 7919) % 1000;
        let n = 278 - (next - x) * 1000 / 6;
        tj.push_str(&format!("(I) {n} "));
        x = next;
    }
    tj.push_str("(I)] TJ");
    let page = |gstate: &str, resources: &str| {
        let content = format!(
            "{gstate}0 1 0 0 k 0 0 0 1 K 0.5 w BT /F 6 Tf 2 Tr \
             0.7071 0.7071 -0.7071 0.7071 30 20 Tm {tj} ET\n"
        );
        file(
            A4,
            &content,
            &format!("{resources}/Font << /F 7 0 R >>"),
            sans_objects(),
        )
    };
    let plain_bytes = page("", "");
    let bytes = page(
        "/E gs ",
        "/ExtGState << /E << /ca 0.5 /CA 0.5 /TK false >> >> ",
    );
    let [(base, plain), in_gs_mode, by_standard] = fastest(|index| {
        let mut options = opts(600);
        options.gs_mode = index == 1;
        run(if index == 0 { &plain_bytes } else { &bytes }, &options)
    });
    assert!(plain.result.is_ok(), "{:?}", plain.result.as_ref().err());
    eprintln!("without a compositor: {base:?}");
    for (gs, (spent, a)) in [(true, in_gs_mode), (false, by_standard)] {
        eprintln!("gs mode {gs}: {spent:?}");
        assert!(
            a.result.is_ok(),
            "gs mode {gs}: {:?}",
            a.result.as_ref().err()
        );
        check_peak(
            &format!("text_show_scattered_glyphs, gs mode {gs}"),
            &a,
            true,
        );
        assert!(
            spent <= base * 4 + std::time::Duration::from_secs(2),
            "gs mode {gs}: {spent:?} against {base:?} without a compositor"
        );
    }
}

/// One `Tj` of glyphs '@' of mode 2 under a compositor in the gs mode: the path of the whole show
/// is held while it is filled and stroked: its bytes are in the memory of the page. A page 100 ×
/// 100 pt, 72 ppi, the planes are small. 2·10⁴ glyphs below the page: the raster clips them at
/// once, the memory is almost one path (without counting it the peak goes outside the formula); 2
/// 000 glyphs on the page: the path and the raster. Both are `Ok`, the peak is in the formula.
///
#[test]
#[ignore]
fn text_show_path_held() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for (n, y) in [(20_000, -1000), (2_000, 40)] {
        let show = "@".repeat(n);
        let content = format!(
            "/E gs 0 1 0 0 k 0 0 0 1 K 0.2 w BT /F 4 Tf 2 Tr -2.4 Tc 1 0 0 1 10 {y} Tm ({show}) \
             Tj ET\n"
        );
        let bytes = file(
            "0 0 100 100",
            &content,
            "/ExtGState << /E << /ca 0.5 /CA 0.5 >> >> /Font << /F 7 0 R >>",
            sans_objects(),
        );
        let mut options = opts(72);
        options.gs_mode = true;
        let a = run(&bytes, &options);
        assert!(
            a.result.is_ok(),
            "{n} glyphs: {:?}",
            a.result.as_ref().err()
        );
        check_peak(&format!("text_show_path_held, {n} глифов"), &a, true);
    }
}

/// A TrueType from [`bombfonts::tiny_truetype`] whose glyph 1 (code 65) is a comb of `teeth` teeth:
/// a rectangle 2 units wide with a step of 6, height 200 (`glyf`, `loca`, `maxp`: the OpenType
/// specification, `https://learn.microsoft.com/typography/opentype/spec/`).
fn comb_truetype(teeth: u16) -> Vec<u8> {
    let be16 = |v: i32| (v as u16).to_be_bytes();
    let mut glyph = Vec::new();
    for v in [i32::from(teeth), 0, 0, 6 * i32::from(teeth), 200] {
        glyph.extend_from_slice(&be16(v)); // contours, frame
    }
    for i in 0..i32::from(teeth) {
        glyph.extend_from_slice(&be16(4 * i + 3)); // end of contour
    }
    glyph.extend_from_slice(&be16(0)); // instructions
    glyph.extend(std::iter::repeat_n(1u8, 4 * usize::from(teeth))); // on curve, int16
    // The points of tooth i: (6i, 0), (6i + 2, 0), (6i + 2, 200), (6i, 200), as increments.
    let mut x = 0;
    for i in 0..i32::from(teeth) {
        for to in [6 * i, 6 * i + 2, 6 * i + 2, 6 * i] {
            glyph.extend_from_slice(&be16(to - x));
            x = to;
        }
    }
    let mut y = 0;
    for _ in 0..teeth {
        for to in [0, 0, 200, 200] {
            glyph.extend_from_slice(&be16(to - y));
            y = to;
        }
    }
    let tables: Vec<([u8; 4], Vec<u8>)> = bombfonts::tables(&bombfonts::tiny_truetype())
        .into_iter()
        .map(|(tag, mut data)| {
            match &tag {
                b"glyf" => data = glyph.clone(),
                b"loca" => {
                    data = [0u32, 0, glyph.len() as u32]
                        .iter()
                        .flat_map(|v| v.to_be_bytes())
                        .collect();
                }
                b"maxp" => {
                    data[6..8].copy_from_slice(&be16(4 * i32::from(teeth)));
                    data[8..10].copy_from_slice(&be16(i32::from(teeth)));
                }
                _ => {}
            }
            (tag, data)
        })
        .collect();
    bombfonts::assemble(&tables)
}

/// A comparison of glyph overlaps: a 'comb' of 800 teeth (3 200 edges; a tooth 1.7 px with a
/// step of 5 px, 167 rows), 72 glyphs on top of each other (`Tc` = −width), mode 2, `ca CA 0.5`,
/// `0.001 w`, 600 ppi, a page 500 × 40 pt.
/// - `TK` false, one colourant: an overlap at the second glyph: a record, then no comparison;
/// - `TK` true, fill C and stroke K: the fill over the stroke of the previous one is covered by its
///   own stroke: no record, the comparison with the last 64 glyphs goes to the end (their copies
///   are hundreds of MiB): the bytes are in the memory of the page (the peak is in the formula),
///   the intersections are in the work;
/// - the same at `limits.memory` 96 MiB: `Limit` `memory` before the allocation of a copy
///   (measured: TK false 5.8 s, peak 36 MiB; TK true 14.7 s, peak 206 MiB at an estimate of 219; 96
///   MiB: peak 82 MiB).
#[test]
#[ignore]
fn glyph_overlap_comb() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = comb_truetype(800);
    let page = |tk: bool, inks: &str| {
        let show = "A".repeat(72);
        let content = format!(
            "/E gs {inks} 0.001 w BT /F 1 Tf 2 Tr -1 Tc 100 0 0 100 10 10 Tm ({show}) Tj ET\n"
        );
        file(
            "0 0 500 40",
            &content,
            &format!("/ExtGState << /E << /ca 0.5 /CA 0.5 /TK {tk} >> >> /Font << /F 7 0 R >>"),
            vec![
                stream(&format!("/Length1 {}", program.len()), &program),
                b"<< /Type /FontDescriptor /FontName /PdfeComb /Flags 4 \
                  /FontBBox [0 0 4800 200] /ItalicAngle 0 /Ascent 800 /Descent -200 \
                  /CapHeight 200 /StemV 80 /FontFile2 5 0 R >>"
                    .to_vec(),
                b"<< /Type /Font /Subtype /TrueType /BaseFont /PdfeComb /FirstChar 65 \
                  /LastChar 65 /Widths [1000] /FontDescriptor 6 0 R >>"
                    .to_vec(),
            ],
        )
    };
    for (tk, inks) in [
        (false, "0 0 0 1 k 0 0 0 1 K"),
        (true, "1 0 0 0 k 0 0 0 1 K"),
    ] {
        let start = std::time::Instant::now();
        let a = run(&page(tk, inks), &opts(600));
        eprintln!("TK {tk}: {:?}, work {}", start.elapsed(), a.spent.work);
        assert!(a.result.is_ok(), "TK {tk}: {:?}", a.result.as_ref().err());
        check_peak(&format!("glyph_overlap_comb, TK {tk}"), &a, true);
    }
    let mut options = opts(600);
    options.limits.memory = 96 << 20;
    let a = run(&page(true, "1 0 0 0 k 0 0 0 1 K"), &options);
    assert_eq!(limit(&a).0, "memory");
    // The refusal is on a glyph copy: the planes and earlier copies are already allocated, they are
    // in the estimate.
    check_peak("glyph_overlap_comb, 96 MiB", &a, true);
}

/// 10⁵ `sh` under `ca 0.5`, A4 at 72 ppi: each has a temporary knockout group on `R`. The small
/// ones (clip 10 × 10 pt): `Ok`, the peak is in the formula, the time is at most 10 times that of
/// the same `sh` without `ca` plus 2 s. Over the whole page the group and the application count in
/// the compositor's samples (`pixels`): at a limit of 2³³: `Limit` after hundreds of `sh` (at the
/// default limit 2³⁸: after ~3·10⁴, minutes), the peak is in the formula, the work is the same in
/// the two runs.
#[test]
#[ignore]
fn shadings_under_alpha_bounded() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let shading = b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 595 0] \
          /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
          /C1 [1 0 0 1] /N 1 >> >>"
        .to_vec();
    let resources = "/ExtGState << /E << /ca 0.5 >> /On << /ca 0.999 >> >> /Shading << /S 5 0 R >>";
    let small = |gs: &str| {
        let mut content = String::new();
        for i in 0..100_000u32 {
            let (x, y) = ((i * 37) % 580, (i * 53) % 830);
            content.push_str(&format!("q {gs}{x} {y} 10 10 re W n /S sh Q\n"));
        }
        file(A4, &content, resources, vec![shading.clone()])
    };
    let smalls = [small(""), small("/E gs ")];
    let [(base, plain), (spent, a)] = fastest(|index| run(&smalls[index], &opts(72)));
    assert!(plain.result.is_ok(), "{:?}", plain.result.as_ref().err());
    eprintln!("small ones: without ca {base:?}, with ca 0.5 {spent:?}");
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    check_peak("shadings_under_alpha_bounded, small ones", &a, true);
    assert!(
        spent <= base * 10 + std::time::Duration::from_secs(2),
        "{spent:?} against {base:?}"
    );
    let whole = file(
        A4,
        &"/E gs /S sh\n".repeat(100_000),
        resources,
        vec![shading.clone()],
    );
    let mut options = opts(72);
    options.limits.pixels = 1 << 33;
    let start = std::time::Instant::now();
    let a = run(&whole, &options);
    eprintln!(
        "over the whole page: {:?}, {:?}",
        start.elapsed(),
        a.result.as_ref().err()
    );
    let b = run(&whole, &options);
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent, b.spent);
    check_peak(
        "shadings_under_alpha_bounded, over the whole page",
        &a,
        true,
    );
}

/// The price of a compositor call per segment: one `sh` over the whole A4 with `ca 0.5` (a shading
/// group), axial along x: the stripes are vertical, the fill is by columns of one pixel (short
/// segments); the function is tabular, 1 024 noisy CMYK samples, 300 ppi. The compositor's price
/// (the time with `ca 0.5` minus the time without a compositor) against the same `sh` with a smooth
/// function (long segments) at the same `pixels` count: at most 4 times plus 0.2 s (otherwise the
/// price of a call is not in the count). Measured: without a compositor 0.19 and 1.39 s, with it
/// 0.32 and 1.63 s at 2.96·10⁸ samples: 0.44 and 0.81 ns per sample.
#[test]
#[ignore]
fn shading_noisy_columns_counted() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut noise = Vec::with_capacity(4096);
    let mut v: u32 = 12345;
    for _ in 0..4096 {
        v = v.wrapping_mul(1_103_515_245).wrapping_add(12345);
        noise.push((v >> 16) as u8);
    }
    let resources = "/ExtGState << /E << /ca 0.5 >> >> /Shading << /S 5 0 R >>";
    let page = |noisy: bool| {
        let function = if noisy {
            "<< /FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [1024] \
             /BitsPerSample 8 /Length 4096 >>"
                .to_string()
        } else {
            "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 1] /N 1 >>".into()
        };
        let shading = String::from(
            "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 595 0] /Extend [true true] \
             /Function 6 0 R >>",
        );
        let function_obj = if noisy {
            let mut obj = function.into_bytes();
            obj.extend_from_slice(b"\nstream\n");
            obj.extend_from_slice(&noise);
            obj.extend_from_slice(b"\nendstream");
            obj
        } else {
            function.into_bytes()
        };
        file(
            A4,
            "/E gs /S sh\n",
            resources,
            vec![shading.into_bytes(), function_obj],
        )
    };
    // Scenes 0 and 1: without a compositor, smooth and noisy; 2 and 3: with it.
    let scenes = [false, true, false, true].map(page);
    let scenes: [Vec<u8>; 4] = std::array::from_fn(|index| {
        let mut bytes = scenes[index].clone();
        if index < 2 {
            let at = bytes.windows(5).position(|w| w == b"/E gs").expect("/E gs");
            bytes[at..at + 5].copy_from_slice(b"     ");
        }
        bytes
    });
    let [smooth, noisy, with_smooth, with_noisy] = fastest(|index| run(&scenes[index], &opts(300)));
    let mut plain_time = Vec::new();
    for (noisy, (spent, a)) in [(false, smooth), (true, noisy)] {
        assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
        eprintln!("without a compositor, noisy {noisy}: {spent:?}");
        plain_time.push(spent);
    }
    let mut cost = Vec::new();
    for (k, (noisy, (spent, a))) in [(false, with_smooth), (true, with_noisy)]
        .into_iter()
        .enumerate()
    {
        assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
        let own = spent.saturating_sub(plain_time[k]);
        let ns = own.as_nanos() as f64 / a.spent.pixels.max(1) as f64;
        eprintln!(
            "noisy {noisy}: {spent:?}, samples {}, compositor {ns:.2} ns per sample",
            a.spent.pixels
        );
        check_peak(
            &format!("shading_noisy_columns_counted, noisy {noisy}"),
            &a,
            true,
        );
        cost.push(own);
    }
    assert!(
        cost[1] <= cost[0] * 4 + std::time::Duration::from_millis(200),
        "{:?} against {:?}",
        cost[1],
        cost[0]
    );
}

/// The union of the fills of a Type 3 glyph with a cache is in the count of the work: a glyph of
/// 10⁶ fills 1 × 1 under a compositor (the parts are merged every 256 by a bitmap of their common
/// frame, ≥ 150 × 150 px at 200 pt and 72 ppi) against the same without a compositor (the cache, no
/// merges): the work is larger by at least 3 906 frames.
#[test]
#[ignore]
fn type3_glyph_union_counted() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut proc = String::from("1000 0 0 0 1000 1000 d1\n");
    for i in 0..1_000_000u32 {
        proc.push_str(&format!("{} {} 1 1 re f\n", (i * 7) % 990, (i * 13) % 990));
    }
    let glyph = stream("", proc.as_bytes());
    let font = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
          /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> \
          /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
          /Widths [1000] /Resources << >> >>"
        .to_vec();
    let page = |gstate: &str, resources: &str| {
        file(
            A4,
            &format!("{gstate}0 0 0 1 k BT /T 200 Tf 50 300 Td (a) Tj ET\n"),
            &format!("{resources}/Font << /T 6 0 R >>"),
            vec![glyph.clone(), font.clone()],
        )
    };
    let composed = run(
        &page("/H gs ", "/ExtGState << /H << /ca 0.5 >> >> "),
        &opts(72),
    );
    let plain = run(&page("", ""), &opts(72));
    assert!(
        composed.result.is_ok(),
        "{:?}",
        composed.result.as_ref().err()
    );
    assert!(plain.result.is_ok(), "{:?}", plain.result.as_ref().err());
    let merges = 1_000_000 / 256;
    eprintln!(
        "work: with a compositor {}, without {}",
        composed.spent.work, plain.spent.work
    );
    assert!(
        composed.spent.work >= plain.spent.work + merges * 150 * 150,
        "merges outside the count: {} against {}",
        composed.spent.work,
        plain.spent.work
    );
}

/// 2·10⁵ pairs of 'a `gs` with a mask, an image with its own `/SMask`', 72 ppi: each `gs` has
/// its own mask holder, the previous one dies: the mask accounting does not hold them after its
/// own `/SMask`; `Ok`, the memory is in the formula.
#[test]
#[ignore]
fn smask_image_pairs_drop_dead_holders() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8 /SMask 6 0 R",
        &[0, 0, 0, 255, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0],
    );
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[255, 128, 64, 0],
    );
    let group = form(
        "/BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.5 g 0 0 10 10 re f",
    );
    let content = "/M gs q 10 0 0 10 0 0 cm /Im Do Q\n".repeat(200_000);
    let bytes = file(
        A4,
        &content,
        "/XObject << /Im 5 0 R >> /ExtGState << /M << /SMask << /S /Luminosity /G 7 0 R >> >> >>",
        vec![image, smask, group],
    );
    let a = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    check_peak("smask_image_pairs_drop_dead_holders", &a, true);
}

fn mask_resources(group: usize) -> String {
    format!("/ExtGState << /M << /SMask << /S /Luminosity /G {group} 0 R >> >> >>")
}

fn mask_group() -> Vec<u8> {
    form(
        "/BBox [0 0 595 842] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.5 g 0 0 595 842 re f",
    )
}

/// A `gs` with a mask over the whole A4 and a fill of the whole page × 10⁶, 72 ppi: `Limit`
/// `pixels`.
#[test]
#[ignore]
fn million_masked_fills_hit_pixels() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let content = format!(
        "/M gs\n{}",
        "0 0 0 1 k 0 0 595 842 re f\n".repeat(1_000_000)
    );
    let run = run(
        &file(A4, &content, &mask_resources(5), vec![mask_group()]),
        &million(72),
    );
    assert_eq!(limit(&run).0, "pixels");
    check_peak("million_masked_fills_hit_pixels", &run, true);
}

/// A mask in a mask group, 1 100 levels, 10 × 10 pt: `Limit` `depth` of the interpreter.
#[test]
#[ignore]
fn nested_masks_hit_depth() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n = 1100;
    let objects: Vec<Vec<u8>> = (0..n)
        .map(|i| {
            let res = if i + 1 < n {
                format!(
                    "/Resources << /ExtGState << /M << /SMask << /S /Luminosity /G {} 0 R >> >> >> >>",
                    6 + i
                )
            } else {
                String::new()
            };
            let content = if i + 1 < n { "/M gs 1 g 0 0 10 10 re f" } else { "1 g 0 0 10 10 re f" };
            form(
                &format!("/BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >> {res}"),
                content,
            )
        })
        .collect();
    let content = "/M gs 0 0 0 1 k 0 0 10 10 re f";
    let run = run(
        &file("0 0 10 10", content, &mask_resources(5), objects),
        &opts(72),
    );
    assert!(pdf_limit(&run), "{:?}", run.result.as_ref().err());
}

/// 10⁶ small fills under a mask over the whole A4, 72 ppi: the work by the area of the objects.
#[test]
#[ignore]
fn million_small_masked_fills() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/M gs 0 0 0 1 k\n");
    for i in 0..1_000_000u32 {
        content.push_str(&format!("{} {} 0.5 0.5 re f\n", i % 590, (i / 590) % 840));
    }
    let run = run(
        &file(A4, &content, &mask_resources(5), vec![mask_group()]),
        &opts(72),
    );
    match &run.result {
        Ok(_) => check_peak("million_small_masked_fills", &run, true),
        Err(Error::Limit { what: "pixels", .. }) => {}
        Err(e) => panic!("{e}"),
    }
    eprintln!(
        "million_small_masked_fills: pixels {}, touched {}",
        run.spent.pixels, run.spent.touched
    );
}

/// A knockout group over the whole A4, 10⁶ small objects inside, 72 ppi: the work by the touched
/// area.
#[test]
#[ignore]
fn knockout_group_million_objects() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut inner = String::from("0 0 0 1 k\n");
    for i in 0..1_000_000u32 {
        inner.push_str(&format!("{} {} 0.5 0.5 re f\n", i % 590, (i / 590) % 840));
    }
    let objects = vec![form(
        "/BBox [0 0 595 842] /Group << /S /Transparency /K true >>",
        &inner,
    )];
    let run = run(
        &file(
            A4,
            "0.3 0 0 0 k 0 0 595 842 re f /F Do",
            "/XObject << /F 5 0 R >>",
            objects,
        ),
        &opts(72),
    );
    match &run.result {
        Ok(_) => check_peak("knockout_group_million_objects", &run, true),
        Err(Error::Limit { what: "pixels", .. }) => {}
        Err(e) => panic!("{e}"),
    }
    eprintln!(
        "knockout_group_million_objects: pixels {}, touched {}",
        run.spent.pixels, run.spent.touched
    );
}

/// A group with `/BBox` 10⁹ pt; a mask with `/Matrix [0 0 0 0 0 0]`, 72 ppi: the frame is at most
/// the page, an empty frame, no panic.
#[test]
#[ignore]
fn huge_bbox_and_zero_matrix() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let objects = vec![
        form(
            "/BBox [-1000000000 -1000000000 1000000000 1000000000] /Group << /S /Transparency >>",
            "0 0 0 1 k -1000000000 -1000000000 2000000000 2000000000 re f",
        ),
        form(
            "/BBox [0 0 595 842] /Matrix [0 0 0 0 0 0] /Group << /S /Transparency /CS /DeviceGray >>",
            "1 g 0 0 595 842 re f",
        ),
    ];
    let content = "/F Do /M gs 0 1 0 0 k 0 0 595 842 re f";
    let resources =
        "/XObject << /F 5 0 R >> /ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
    let run = run(&file(A4, content, resources, objects), &opts(72));
    let rendered = run.result.as_ref().expect("Ok");
    assert!(run.spent.touched <= 595 * 842 * 4, "{}", run.spent.touched);
    assert_eq!(rendered.plates.width, 595);
    check_peak("huge_bbox_and_zero_matrix", &run, true);
}

/// A Type 3 font `/T` (FontMatrix 0.001): `a` is a square of 700 with `d1`, width 400. Objects
/// `glyph` (the procedure) and `glyph + 1` (the font).
fn type3(glyph: usize) -> [Vec<u8>; 2] {
    [
        stream("", b"700 0 0 0 700 700 d1 0 0 700 700 re f"),
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {glyph} 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
             /LastChar 97 /Widths [400] /Resources << >> >>"
        )
        .into_bytes(),
    ]
}

/// 10⁵ `BT … ET` with `ca 0.5`, `TK` true, a Type 3 glyph (A5, step 5): each `BT` has a `TK` group
/// (§10); the work by the touched area: `Ok`, the work is the same in the two runs.
#[test]
#[ignore]
fn hundred_thousand_texts_ok() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/H gs 0 0 0 1 k\n");
    for i in 0..100_000u32 {
        let (x, y) = (10 + (i * 7) % 570, 10 + (i * 13) % 820);
        content.push_str(&format!("BT /T 12 Tf {x} {y} Td (aa) Tj ET\n"));
    }
    let [glyph, font] = type3(5);
    let bytes = file(
        A4,
        &content,
        "/ExtGState << /H << /ca 0.5 >> >> /Font << /T 6 0 R >>",
        vec![glyph, font],
    );
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    // By the touched area: the `TK` group is the frame of the show, not the page.
    assert!(
        a.spent.touched < 100_000 * 2_000,
        "touched {}",
        a.spent.touched
    );
    check_peak("hundred_thousand_texts_ok", &a, true);
}

/// 10⁴ glyphs `Tr` 1 with a stroke by a shading pattern at `CA` 0.5: under a compositor by the
/// standard a glyph as a shading object (T4), the layout frame `R` as a separate pass over the
/// show. `Ok`, the work is the same in the two runs, the peak is in the formula.
#[test]
#[ignore]
fn ten_thousand_shaded_stroke_glyphs_ok() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("/H gs /Pattern CS /P SCN 0.5 w\n");
    for i in 0..100u32 {
        let y = 10 + (i * 8) % 820;
        content.push_str(&format!(
            "BT /F 6 Tf 1 Tr -1 Tc 10 {y} Td ({}) Tj ET\n",
            "H".repeat(100)
        ));
    }
    let mut objects = sans_objects();
    objects.push(
        b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
          /Coords [0 0 595 0] /Extend [true true] /Function << /FunctionType 2 \
          /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >> >> >>"
            .to_vec(),
    );
    let bytes = file(
        A4,
        &content,
        "/ExtGState << /H << /CA 0.5 >> >> /Font << /F 7 0 R >> /Pattern << /P 8 0 R >>",
        objects,
    );
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    check_peak("ten_thousand_shaded_stroke_glyphs_ok", &a, true);
}

fn spots_group_page(spots: usize, groups: usize) -> Vec<u8> {
    let names: Vec<String> = (0..spots).map(|i| format!("/S{i}")).collect();
    let mut resources = String::from("/ColorSpace << ");
    let mut use_spots = String::new();
    for (i, name) in names.iter().enumerate() {
        resources.push_str(&format!(
            "{name} [/Separation /Spot{i} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] "
        ));
        use_spots.push_str(&format!("{name} cs 0.5 scn {i} 0 1 1 re f\n"));
    }
    resources.push_str(">> /ExtGState << /H << /ca 0.5 >> >> /XObject << /F 5 0 R >>");
    // The Type 3 font comes after the forms; the `TK` text with `ca` is in the inner group (step
    // 5).
    let font_at = 5 + groups;
    let font = format!("/Font << /T {} 0 R >>", font_at + 1);
    let mut objects = Vec::new();
    for g in 0..groups {
        let next = if g + 1 < groups {
            format!(
                "/Resources << /ExtGState << /H << /ca 0.5 >> >> /XObject << /F {} 0 R >> >>",
                6 + g
            )
        } else {
            format!("/Resources << /ExtGState << /H << /ca 0.5 >> >> {font} >>")
        };
        let content = if g + 1 < groups {
            "/H gs 0 0 0 1 k 0 0 595 842 re f /F Do"
        } else {
            "/H gs 0 0 0 1 k 0 0 595 842 re f 1 0 0 0 k BT /T 400 Tf 20 100 Td (aa) Tj ET"
        };
        objects.push(form(
            &format!("/BBox [0 0 595 842] /Group << /S /Transparency >> {next}"),
            content,
        ));
    }
    objects.extend(type3(font_at));
    file(A4, &format!("{use_spots}/F Do"), &resources, objects)
}

/// A4, 600 ppi, 60 spot colourants, one group over the whole page with a fill: `Limit` `memory`.
/// Accounting by the touched area (R12): rows are allocated as they are touched, the limit fires at
/// the last rows: the RSS peak is near `limits.memory`, not below 1 GB (the exception V4); the
/// counter peak is at most `limits.memory` + C.
#[test]
#[ignore]
fn sixty_spots_group_hits_memory() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = opts(600);
    let run = run(&spots_group_page(60, 1), &options);
    assert_eq!(limit(&run).0, "memory");
    check_peak("sixty_spots_group_hits_memory", &run, true);
    assert!(
        run.peak <= options.limits.memory + C,
        "peak {} > limits.memory {} + C",
        run.peak,
        options.limits.memory
    );
}

/// A4, 600 ppi, 20 spot colourants, two groups over the whole page (a fill with `ca` in a group; in
/// the inner one a text with `ca`, a `TK` group): `Ok` at 4 GiB: the plates and the buffer are one
/// estimate. At 16 bits the estimate ×2 (≈ 5.6 GiB) is above the limit: `Limit` `memory`. The
/// plates (×2) count into the limit, and the rows of the groups are allocated as they are touched,
/// so the limit fires on the rows of the groups: the peak is near `limits.memory`, as in
/// `sixty_spots_group_hits_memory` at 8 bits (the exception V4).
#[test]
#[ignore]
fn twenty_spots_two_groups_ok() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = opts(600);
    let run = run(&spots_group_page(20, 2), &options);
    if sixteen() {
        assert_eq!(limit(&run).0, "memory");
        check_peak("twenty_spots_two_groups_ok", &run, true);
        assert!(
            run.peak <= options.limits.memory + C,
            "peak {} > limits.memory {} + C",
            run.peak,
            options.limits.memory
        );
        return;
    }
    assert!(run.result.is_ok(), "{:?}", run.result.as_ref().err());
    check_peak("twenty_spots_two_groups_ok", &run, true);
}

/// The positive case at 16 bits: A4, 600 ppi, 10 spot colourants, two groups: `Ok` at 4 GiB at
/// both bit depths; the peak is in the formula.
#[test]
#[ignore]
fn ten_spots_two_groups_ok() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = opts(600);
    let run = run(&spots_group_page(10, 2), &options);
    assert!(run.result.is_ok(), "{:?}", run.result.as_ref().err());
    eprintln!(
        "ten_spots_two_groups_ok: {:?}, estimate {} MiB",
        options.bits,
        run.spent.memory >> 20
    );
    check_peak("ten_spots_two_groups_ok", &run, true);
}

/// 20 masks, each with a `/TR` of type 4 of 10⁶ operators, 72 ppi: `Limit` `function_ops`. The limit
/// is set to 2³² explicitly: the page needs about 5·10⁹ steps, which the default of 2³⁹ passes.
///
#[test]
#[ignore]
fn transfer_calculators_hit_function_ops() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let program = format!("{{ {} }}", "1 add 1 sub ".repeat(500_000));
    let mut objects = vec![mask_group()];
    objects.push(stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1]",
        program.as_bytes(),
    ));
    let mut gstates = String::new();
    let mut content = String::new();
    for i in 0..20 {
        gstates.push_str(&format!(
            "/M{i} << /SMask << /S /Luminosity /G 5 0 R /TR 6 0 R >> >> "
        ));
        content.push_str(&format!("/M{i} gs 0 0 0 1 k 0 0 10 10 re f\n"));
    }
    let mut options = opts(72);
    options.color.function_ops = 1 << 32;
    let run = run(
        &file(A4, &content, &format!("/ExtGState << {gstates}>>"), objects),
        &options,
    );
    assert_eq!(limit(&run).0, "function_ops");
}

/// The gs mode: a tall fill of A4 at 600 ppi with Multiply, with 128 thin subpaths in one column in
/// the first and the last row (column 100, x = 12 pt): the width of each is 1/256 of a pixel, the
/// gap is 1/256, the edges are at a quarter of a `fixed` unit from the grid. The column pixel in
/// these rows is touched by 128 segments: 127 extra applications per row. The outcome is `Ok` or
/// `Limit`; the peak is in the estimate; the raster list (`ifpdf_raster::fill_twice`) on the same
/// fill: at most the number of records.
#[test]
#[ignore]
fn gs_mode_split_column() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let unit = 72.0 / 600.0 / 256.0;
    let x = |k: f64| 12.0 + k * unit;
    let mut parts = Vec::new();
    for (y0, y1) in [(841.95, 841.99), (0.01, 0.05)] {
        for i in 0..128 {
            let (l, r) = (x(2.0 * f64::from(i) + 0.25), x(2.0 * f64::from(i) + 1.25));
            parts.push([(l, y0), (r, y0), (r, y1), (l, y1)]);
        }
    }
    parts.push([(1.0, 1.0), (594.0, 1.0), (594.0, 841.0), (1.0, 841.0)]);
    let bytes = split_file(A4, &parts);
    let mut options = opts(600);
    options.gs_mode = true;
    let run = run(&bytes, &options);
    match &run.result {
        Ok(_) => check_peak("gs_mode_split_column", &run, true),
        Err(Error::Limit { .. }) => check_peak("gs_mode_split_column", &run, false),
        Err(e) => panic!("expected Ok or Limit, got {e}"),
    }
    let (work, twice) = raster_twice(&parts, (595.0, 842.0));
    eprintln!(
        "gs_mode_split_column: list {}, records {}, double {}",
        twice.len(),
        work.records,
        work.double
    );
    assert!(twice.len() as u64 <= work.records);
    assert!(twice.iter().all(|&(_, c)| c == 100));
    assert!(twice.len() >= 2 * 127, "expected ≥ 254 extra applications");
}

/// A file with one fill `f` of the quadrilaterals `parts` (pt): Multiply, K 0.6, under a
/// compositor.
fn split_file(media: &str, parts: &[[(f64, f64); 4]]) -> Vec<u8> {
    let mut content = String::from("/GM gs 0 0 0 0.6 k\n");
    for p in parts {
        content.push_str(&format!(
            "{:.8} {:.8} m {:.8} {:.8} l {:.8} {:.8} l {:.8} {:.8} l h\n",
            p[0].0, p[0].1, p[1].0, p[1].1, p[2].0, p[2].1, p[3].0, p[3].1
        ));
    }
    content.push_str("f\n");
    file(
        media,
        &content,
        "/ExtGState << /GM << /BM /Multiply >> >>",
        Vec::new(),
    )
}

/// The fill of `parts` by the raster (`ifpdf_raster::fill_twice`): the page matrix `size` (width
/// and height, pt) at 600 ppi (the y axis down), the clip is the whole page, the row-by-row
/// variant.
fn raster_twice(
    parts: &[[(f64, f64); 4]],
    size: (f64, f64),
) -> (ifpdf_raster::Work, ifpdf_raster::Twice) {
    let r = 600.0f32 / 72.0;
    let width = (size.0 * 600.0 / 72.0 + 0.5).floor() as u32;
    let height = (size.1 * 600.0 / 72.0 + 0.5).floor() as u32;
    let mut path = ifpdf_raster::Path::new([r, 0.0, 0.0, -r, 0.0, height as f32]);
    for p in parts {
        path.move_to(p[0].0, p[0].1);
        for &(px, py) in &p[1..] {
            path.line_to(px, py);
        }
        path.close();
    }
    let clip = ifpdf_raster::Area::Rect(ifpdf_raster::PixelRect {
        x0: 0,
        y0: 0,
        x1: width as i32,
        y1: height as i32,
    });
    let frame = ifpdf_raster::Frame::new(width, height).expect("frame");
    let limits = ifpdf_raster::Limits::default();
    let fill = ifpdf_raster::Fill {
        rule: ifpdf_raster::Rule::NonZero,
        coverage: ifpdf_raster::Coverage::AnyPart,
        variant: ifpdf_raster::Variant::Transparent,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let (_, work, twice) = ifpdf_raster::fill_twice(&path, &fill).expect("raster");
    (work, twice)
}

/// The gs mode: many separated pixels in a row. A page 12 000 × 5 pt at 600 ppi (100 000 × 42 px),
/// one fill with Multiply of `N` = 49 990 vertical stripes: stripe i is x from 2i + 0.5 to 2i +
/// 2.25 px, y from 0.5 to 4.5 pt; neighbours share the column 2i + 2 (the gap is a quarter of a
/// pixel inside it). In each row of the fill there are N − 1 extra applications, and each is its
/// own segment of the clipped list. The outcome is `Ok` or `Limit`, the peak is in the estimate.
/// The time of the gs mode (`ifpdf_raster::fill_twice` and the repeated applications) is at most
/// two times that of the standard mode on the same page (`ifpdf_raster::fill`, without a list) plus
/// 1 s: the list is built in time linear in the records. The raster list on the same fill is
/// exactly N − 1 records in each row.
#[test]
#[ignore]
fn gs_mode_split_row() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    const N: u32 = 49_990;
    let px = 72.0 / 600.0;
    let parts: Vec<_> = (0..N)
        .map(|i| {
            let (l, r) = (
                (2.0 * f64::from(i) + 0.5) * px,
                (2.0 * f64::from(i) + 2.25) * px,
            );
            [(l, 0.5), (r, 0.5), (r, 4.5), (l, 4.5)]
        })
        .collect();
    let bytes = split_file("0 0 12000 5", &parts);
    let mut times = Vec::new();
    let runs: [_; 2] = fastest(|index| {
        let mut options = opts(600);
        options.gs_mode = index == 1;
        run(&bytes, &options)
    });
    for (gs_mode, (spent, run)) in [false, true].into_iter().zip(runs) {
        let name = format!("gs_mode_split_row, gs mode {gs_mode}");
        eprintln!("{name}: {spent:?}");
        match &run.result {
            Ok(_) => check_peak(&name, &run, true),
            Err(Error::Limit { .. }) => check_peak(&name, &run, false),
            Err(e) => panic!("{name}: expected Ok or Limit, got {e}"),
        }
        times.push(spent);
    }
    assert!(
        times[1] <= times[0] * 2 + std::time::Duration::from_secs(1),
        "gs mode {:?} against the standard mode {:?}",
        times[1],
        times[0]
    );
    let (work, twice) = raster_twice(&parts, (12_000.0, 5.0));
    let rows: Vec<_> = twice.chunk_by(|a, b| a.0 == b.0).collect();
    eprintln!(
        "gs_mode_split_row: list {}, rows {}, records {}",
        twice.len(),
        rows.len(),
        work.records
    );
    assert!(rows.len() >= 30, "rows with a list fewer than 30");
    assert!(rows.iter().all(|row| row.len() == N as usize - 1));
}

/// 10 000 `B` with a tiling fill and a tiling stroke (solid-colour cells) under `ca` =
/// `CA` = 0.5 on A4 at 72 ppi: one implicit group per `B`, open across its two cells (R3).
/// `Ok`, the same work in two runs, peak in the formula.
#[test]
fn tiling_fill_strokes_one_group_each() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let cell = |paint: &str| {
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 \
             /YStep 10 /Resources << >>",
            format!("{paint} 0 0 10 10 re f").as_bytes(),
        )
    };
    let mut content = String::from("/H gs /Pattern cs /PC scn /Pattern CS /PK SCN 1 w\n");
    for i in 0..10_000u32 {
        let (x, y) = (10 + (i % 100) * 5, 10 + (i / 100) * 8);
        content.push_str(&format!("{x} {y} 4 6 re B\n"));
    }
    let bytes = file(
        A4,
        &content,
        "/Pattern << /PC 5 0 R /PK 6 0 R >> /ExtGState << /H << /ca 0.5 /CA 0.5 >> >>",
        vec![cell("1 0 0 0 k"), cell("0 0 0 1 k")],
    );
    let a = run(&bytes, &opts(72));
    let b = run(&bytes, &opts(72));
    assert!(a.result.is_ok(), "{:?}", a.result.as_ref().err());
    assert_eq!(a.spent, b.spent);
    check_peak("tiling_fill_strokes_one_group_each", &a, true);
}

/// 10 000 glyphs «I» `Tr` 2 with a shading fill (axial, CMYK) and a solid stroke under
/// `ca` = `CA` = 0.5, 100 lines of 100 on A4 at 72 ppi, in the standard (a group per
/// glyph) and in gs mode (a group per show). `Ok`, the same work in two runs, peak in the
/// formula.
#[test]
fn shaded_text_fill_strokes_bounded() {
    let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut objects = sans_objects();
    objects.push(
        b"<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
          /Coords [0 0 595 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] \
          /C1 [0 1 0 0] /N 1 >> >> >>"
            .to_vec(),
    );
    let line = format!("({}) '\n", "I".repeat(100));
    let content = format!(
        "/H gs /Pattern cs /Sh scn 0 0 0 1 K 0.5 w BT /F 6 Tf 2 Tr 8 TL 20 830 Td\n{}ET\n",
        line.repeat(100)
    );
    let bytes = file(
        A4,
        &content,
        "/Font << /F 7 0 R >> /Pattern << /Sh 8 0 R >> \
         /ExtGState << /H << /ca 0.5 /CA 0.5 >> >>",
        objects,
    );
    for gs in [false, true] {
        let mut options = opts(72);
        options.gs_mode = gs;
        let a = run(&bytes, &options);
        let b = run(&bytes, &options);
        assert!(
            a.result.is_ok(),
            "gs mode {gs}: {:?}",
            a.result.as_ref().err()
        );
        assert_eq!(a.spent, b.spent, "gs mode {gs}");
        check_peak(
            &format!("shaded_text_fill_strokes_bounded, gs mode {gs}"),
            &a,
            true,
        );
    }
}
