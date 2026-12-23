//! A5 of the stroke: limits, bombs, the memory check. `#[ignore]`, release, one at a time:
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test stroke_bombs -- --ignored --test-threads=1
//! ```
//!
//! `huge_half_width_joins` runs without `--ignored` too: in debug, with the overflow check (R13
//! item 4).
//!
//!
//!
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use common::*;
use ifpdf_render::{Error, Options, Rendered, Spent, render_measured};

/// The multiplier and the margin of the peak formula (as in `tests/bombs.rs`).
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

/// Bombs go one at a time: the peak counter is shared.
static SERIAL: Mutex<()> = Mutex::new(());

struct Run {
    result: Result<Rendered, Error>,
    spent: Spent,
    content: ifpdf_content::Spent,
    peak: u64,
    seconds: f64,
}

fn run(bytes: &[u8], options: &Options) -> Run {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let start = Instant::now();
    let (result, spent, content) = render_measured(&doc, &page, options);
    let seconds = start.elapsed().as_secs_f64();
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    Run {
        result,
        spent,
        content,
        peak,
        seconds,
    }
}

/// The peak in the formula (with planes) and the summary of the run.
fn check_peak(name: &str, run: &Run) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let bound = K * (run.spent.memory + content) + C;
    eprintln!(
        "{name}: {:.2} s; peak {} MiB, render estimate {} MiB, interpreter {} MiB, bound {} MiB; strokes {}, segments {}, piece edges {}, thin pixels {}, result {}",
        run.seconds,
        run.peak >> 20,
        run.spent.memory >> 20,
        content >> 20,
        bound >> 20,
        run.spent.strokes,
        run.spent.stroke_segments,
        run.spent.stroke_edges,
        run.spent.stroke_thin_pixels,
        match &run.result {
            Ok(_) => "Ok".to_string(),
            Err(e) => format!("{e}"),
        }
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

fn gs_limit(rendered: &Rendered) -> bool {
    rendered.warnings.iter().any(|w| w.code == "pdf.gs_limit")
}

const PAGE: &str = "0 0 100 100";

fn page(content: &str) -> Vec<u8> {
    Pdf::new(PAGE, content).bytes()
}

fn plates(r: &Run) -> String {
    plates_hash(&to_gsref(&r.result.as_ref().unwrap().plates))
}

/// Dash: an element a little above the §10.2 threshold (0.07 pt = 0.58 px at 600 ppi and `1 w`) and
/// a thousand zeros; a line of 10⁶ pt (8.3·10⁶ px, within the gs range).
fn dash_with_zeros() -> String {
    let mut d = String::from("[0.07");
    for _ in 0..1000 {
        d.push_str(" 0");
    }
    d.push_str("] 0 d");
    d
}

#[test]
#[ignore]
fn dash_estimate_over_limit_before_split() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let content = format!("0 G 1 w {} 0 50 m 1000000 50 l S", dash_with_zeros());
    let r = run(&page(&content), &Options::new(600));
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "stroke_segments");
    assert!(need > limit);
    // Before the split: no pieces at all.
    assert_eq!(r.spent.stroke_edges, 0);
    check_peak("dash 0.07 + 1000 zeros on 10⁶ pt", &r);
}

/// A dash finer than the gs threshold (§10.2): in gs it is solid, in the engine strokes by ISO
/// 32000-1 §8.4.3.6 (the standard wins over gs). `[0.001]` on 10⁶ pt is 10⁹ strokes: the estimate
/// exceeds `stroke_segments` before the split (it was: solid, as in gs).
///
#[test]
#[ignore]
fn tiny_dash_over_limit_before_split() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(
        &page("0 G 1 w [0.001] 0 d 0 50 m 1000000 50 l S"),
        &Options::new(600),
    );
    assert!(
        matches!(
            r.result,
            Err(Error::Limit {
                what: "stroke_segments",
                ..
            })
        ),
        "{:?}",
        r.result.as_ref().err()
    );
    assert_eq!(r.spent.stroke_edges, 0);
    check_peak("[0.001] on 10⁶ pt", &r);
}

#[test]
#[ignore]
fn repeated_dash_strokes_hit_page_sum() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // The estimate of one stroke: ⌈2^19⌉·2 + 2 and 2 array elements = 2^20 + 4, below the limit;
    // the 64th crosses 2^26.
    let mut content = String::from("0 G 1 w [0.5 0.5] 0 d ");
    for i in 0..100 {
        content.push_str(&format!("0 {} m 524288 {} l S ", 1 + i % 98, 1 + i % 98));
    }
    let pdf = page(&content);
    let first = run(&pdf, &Options::new(600));
    let (what, need, limit) = limit(&first);
    assert_eq!(what, "stroke_segments");
    assert!(need > limit);
    // The count of strokes includes the failed one: the limit is on the 64th.
    assert_eq!(first.spent.strokes, 64, "the limit is at the 64th stroke");
    let second = run(&pdf, &Options::new(600));
    assert_eq!(first.spent, second.spent);
    check_peak("100 × dash 2^19 pt", &first);
}

#[test]
#[ignore]
fn stroke_just_under_segments_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // `40 w` (hw 20 pt, the §10.2 threshold 0.025 px), `[0.007]` (0.058 px; odd, the period is
    // 0.014 pt): the estimate ⌈L/0.014⌉ + 2 and an array element; L = 939 524 pt (7.8·10⁶ px): the
    // estimate ≈ 2^26 − 1.
    let r = run(
        &page("0 G 40 w [0.007] 0 d 0 50 m 939524 50 l S"),
        &Options::new(600),
    );
    match &r.result {
        Ok(_) => {}
        Err(Error::Limit { what, .. }) => assert_eq!(*what, "stroke_segments"),
        Err(e) => panic!("{e}"),
    }
    check_peak("one S with an estimate ≈ 2^26", &r);
}

#[test]
#[ignore]
fn huge_width_round_polyline() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut content = String::from("0 G 1000000 w 1 J 1 j 10 10 m ");
    for i in 0..1 << 12 {
        let (x, y) = if i % 2 == 0 {
            (90, 10 + i % 80)
        } else {
            (10, 10 + i % 80)
        };
        content.push_str(&format!("{x} {y} l "));
    }
    content.push('S');
    let r = run(&page(&content), &Options::new(600));
    match &r.result {
        Ok(_) => {}
        Err(Error::Limit { what, .. }) => assert_eq!(*what, "stroke_edges"),
        Err(e) => panic!("{e}"),
    }
    check_peak("10⁶ pt, 1 J 1 j, 2^12 segments", &r);
}

#[test]
#[ignore]
fn interpreter_segment_limit_round_joins() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // At the limit of `segments` of the interpreter (2^20): a polyline of 2^20 − 2 segments.
    let mut content = String::from("0 G 2 w 1 j 1 0 0 1 0 0 cm 5 5 m ");
    for i in 0..(1 << 20) - 2 {
        let x = 5 + (i * 7) % 90;
        let y = 5 + (i * 13) % 90;
        content.push_str(&format!("{x} {y} l "));
    }
    content.push('S');
    let r = run(&page(&content), &Options::new(600));
    match &r.result {
        Ok(_) => {}
        Err(Error::Limit { what, .. }) => assert_eq!(*what, "stroke_edges"),
        Err(e) => panic!("{e}"),
    }
    check_peak("2^20 segments, 1 j", &r);
}

#[test]
#[ignore]
fn wide_curves_hit_segments_before_flattening() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // A curve with control points beyond ±5·10⁴ pt (4·10⁵ px) at `/FL 0.2`: k ≥ 11 (§9.1); 2^17
    // curves in one subpath: the sum is above 2^26, the estimate of the subpath is made before
    // flattening. (Curves across the page height give k = 6: the sum 2^23, `Ok` in 85 s.)
    let mut s = String::from("/F gs 0 G 20 w 0 0 m ");
    for i in 0..1 << 17 {
        let y = if i % 2 == 0 { 100 } else { 0 };
        s.push_str(&format!("50000 {} -50000 {} 100 {y} c ", 100 - y, y));
    }
    s.push('S');
    let mut pdf = Pdf::new(PAGE, &s);
    pdf.resources = "/ExtGState << /F << /FL 0.2 >> >>".into();
    let r = run(&pdf.bytes(), &Options::new(600));
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "stroke_segments");
    assert!(need > limit);
    assert_eq!(
        r.spent.stroke_edges, 0,
        "before flattening, not a single piece"
    );
    check_peak("2^17 широких кривых, /FL 0.2", &r);
}

#[test]
#[ignore]
fn half_width_over_2_40_is_width_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // hw in device space: 5000 × 10⁹ × 600/72 ≈ 4·10¹³ px > 2^40.
    let r = run(
        &page("0 G 1000000000 0 0 1000000000 0 0 cm 10000 w 0 0 m 0.00000001 0.00000001 l S"),
        &Options::new(600),
    );
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "stroke_width");
    assert!(need > limit);
    assert_eq!(r.spent.stroke_segments, 0, "before the split");
    check_peak("hw > 2^40 px", &r);
}

#[test]
#[ignore]
fn huge_miter_limit_thin_line_is_ok() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 1 px at 600 ppi; `M` is not part of R (R13): sharp and obtuse corners give `Ok`.
    let r = run(
        &page(
            "0 G 0.12 w 0 j 10000000000000 M 10 10 m 90 12 l 10 14 l 90 50 l 20 90 l 21 10 l \
             60 60 l 61 10.5 l S",
        ),
        &Options::new(600),
    );
    assert!(r.result.is_ok(), "{:?}", r.result.as_ref().err());
    check_peak("1 px, 1e13 M", &r);
}

#[test]
#[ignore]
fn sharp_miter_over_2_40_is_width_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // A turn-back over 10⁶ pt (8.3·10⁶ px) with a shift of 1 pt: θ ≈ 10⁻⁶. A sharp join exists only
    // if the outer corners X and N are in different half-pixel cells (§7.4 item 1): |X − N| ≈
    // 2·hw·sin(θ/2) ≥ 0.5 px, hence hw/sin(θ/2) ≤ 4·hw² and hw > 5·10⁵ px is needed. `240000 w` is
    // hw 10⁶ px: |X − N| ≈ 1 px, the reach hw/sin(θ/2) ≈ 2·10¹² px > 2^40, while R = hw·√2 is
    // within the limit. (With hw in thousands of pixels X and N are in one cell: a cut, `Ok`.)
    let r = run(
        &page("0 G 240000 w 0 j 10000000000000 M 0 50 m 1000000 50 l 0 51 l S"),
        &Options::new(600),
    );
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "stroke_width");
    assert!(need > limit);
    check_peak("sharp cut > 2^40 px", &r);
}

/// R13 item 4: hw = 2^30 px, joins `0 j` and `4 j`: no panic and no overflow (in debug too).
#[test]
fn huge_half_width_joins() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 2·2^30 px / (600/72) = 257 698 037,76 pt.
    for join in [0, 4] {
        let content =
            format!("0 G 257698037.76 w {join} j 10 10 m 90 20 l 10 30 l 90 90 l 50 10 l S");
        let r = run(&page(&content), &Options::new(600));
        match &r.result {
            Ok(rendered) => assert!(gs_limit(rendered), "{join} j: expected pdf.gs_limit"),
            Err(Error::Limit { .. }) => {}
            Err(e) => panic!("{join} j: {e}"),
        }
        check_peak(&format!("hw 2^30 px, {join} j"), &r);
    }
}

#[test]
#[ignore]
fn thin_lines_hit_pixel_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // A0, 600 ppi (19 866 × 28 087): 60 thin horizontals across the whole width: 1.2·10⁶ pixels
    // against the limit of 10⁶. The horizontals touch only their own rows of the planes: the RSS
    // peak does not grow to the size of the planes (verticals would touch every memory page).
    let mut content = String::from("0 G 0 w ");
    for i in 0..60 {
        content.push_str(&format!("0 {} m 2383.94 {} l S ", 20 + i * 50, 20 + i * 50));
    }
    let mut o = Options::new(600);
    o.limits.pixels = 1_000_000;
    let r = run(&Pdf::new("0 0 2383.94 3370.39", &content).bytes(), &o);
    let (what, need, limit) = limit(&r);
    assert_eq!(what, "pixels");
    assert!(need > limit);
    assert!(r.spent.pixels <= limit, "before drawing over the limit");
    check_peak("A0, 600 ppi, 0 w", &r);
}

#[test]
#[ignore]
fn far_piece_is_ok_with_warning() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // A line from the page to 1.2·10⁸ pt (10⁹ px), width 10⁵ pt; the pixels are as for the same
    // line cut to the range (A2 `far_line_equals_cut_line`).
    let far = run(
        &page("0 G 100000 w 50 50 m 120000000 50 l S"),
        &Options::new(600),
    );
    let rendered = far.result.as_ref().unwrap();
    assert!(gs_limit(rendered));
    let cut = run(
        &page("0 G 100000 w 50 50 m 1000 50 l S"),
        &Options::new(600),
    );
    assert_eq!(plates(&far), plates(&cut));
    check_peak("a piece beyond ±2^23 px", &far);
}

/// One `S` at defaults: `w = 1e11`, a curve with a point of 9·10⁶ px, `[3 0 2] -7 d`, `0 j`, `1e6
/// M`.
#[test]
#[ignore]
fn review_six_single_stroke() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let r = run(
        &page("0 G 100000000000 w [3 0 2] -7 d 0 j 1000000 M 10 10 m 1080000 50 -20 90 90 90 c S"),
        &Options::new(600),
    );
    match &r.result {
        Ok(_) | Err(Error::Limit { .. }) => {}
        Err(e) => panic!("{e}"),
    }
    check_peak("item 6 of the review: one S", &r);
}

/// A finding of A6 (`stroke_robust.rs`, page 89 of the first edition of the generator): one `B*` on
/// 20 × 20 pt at 300 ppi: `8·10⁸ w`, `3 J 1 j`, a curve and points beyond 10⁸ pt.
///
#[test]
#[ignore]
fn wide_far_round_curve() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut pdf = Pdf::new(
        "0 0 20 20",
        "0 G q /LN gs 814545028 w 3 J 1 j 44684.234 M -0.828208499 -329564361 m 793715445 92 \
         621354871 82 -410180519 126 c -6.836 -0.157170035 20 -0.722893930 re -0.074336756 \
         7032037.8605360 m 1556479.5502266 9298257.8104951 m B* Q",
    );
    pdf.resources = "/ExtGState << /LN << /LW 3 /LC 1 /LJ 2 /ML 1.5 /D [[2 1] 0.5] >> >>".into();
    let r = run(&pdf.bytes(), &Options::new(300));
    match &r.result {
        Ok(_) | Err(Error::Limit { .. }) => {}
        Err(e) => panic!("{e}"),
    }
    check_peak("8·10⁸ pt, 3 J 1 j, far curve", &r);
}
