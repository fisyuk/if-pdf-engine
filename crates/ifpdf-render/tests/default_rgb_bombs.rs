//! `/DefaultRGB` bombs. `#[ignore]`, release, one at a time:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test default_rgb_bombs -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The counting allocator and the peak formula — as `shading_bombs.rs`: for `Ok` the peak is at
//! most K × (`Spent::memory` + `content.memory` + `content.decoded`) + C, for a refusal — K ×
//! (`content.memory` + `content.decoded`) + C; a peak below 1 GiB is an RSS substitute.
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_model::{Bytes, Document, ErrorKind, Limits};
use ifpdf_render::{Error, Options, Rendered, Spent, render_measured};

/// The multiplier and the margin of the peak formula.
const K: u64 = 3;
const C: u64 = 16 << 20;
/// An RSS substitute: the counting allocator's peak below 1 GiB.
const GIB: u64 = 1 << 30;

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
    /// The peak above the memory before the render, bytes.
    peak: u64,
}

fn run(bytes: &[u8], options: &Options) -> Run {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let base = CURRENT.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let (result, spent, content) = render_measured(&doc, &page, options);
    let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base) as u64;
    Run {
        result,
        spent,
        content,
        peak,
    }
}

/// The outcome code: `Ok` or an error code.
fn outcome(run: &Run) -> String {
    match &run.result {
        Ok(_) => "Ok".into(),
        Err(e) => e.code().to_string(),
    }
}

/// The outcome with the error text — for the output.
fn told(run: &Run) -> String {
    match &run.result {
        Ok(_) => "Ok".into(),
        Err(e) => e.to_string(),
    }
}

/// The plate hash of an `Ok`.
fn hash(run: &Run) -> Option<String> {
    run.result
        .as_ref()
        .ok()
        .map(|r| plates_hash(&to_gsref(&r.plates)))
}

/// The peak within the formula and below 1 GiB: with planes — for an `Ok`, without them — for a
/// refusal.
fn check_peak(name: &str, run: &Run) {
    let content = run.content.memory as u64 + run.content.decoded as u64;
    let bound = if run.result.is_ok() {
        K * (run.spent.memory + content) + C
    } else {
        K * content + C
    };
    eprintln!(
        "{name}: {}; peak {} KiB, render estimate {} KiB, interpreter {} KiB, bound {} KiB, function_ops {}",
        told(run),
        run.peak >> 10,
        run.spent.memory >> 10,
        content >> 10,
        bound >> 10,
        run.spent.color.function_ops
    );
    assert!(run.peak <= bound, "{name}: peak {} > {bound}", run.peak);
    assert!(run.peak < GIB, "{name}: peak {} ≥ 1 GiB", run.peak);
}

/// The outcome is `Ok` or a limit (the render's `render.limit` or the model's and the interpreter's
/// `Limit`).
fn ok_or_limit(name: &str, run: &Run) {
    match &run.result {
        Ok(_) | Err(Error::Limit { .. }) => {}
        Err(Error::Pdf(e)) if e.kind == ErrorKind::Limit => {}
        Err(e) => panic!("{name}: expected Ok or Limit, got {e}"),
    }
}

/// `n` fills of 1 × 1 pt with different colours: `rg` (`twin` — `/X cs … scn`) on a 100 × 100 pt
/// page.
fn fills(n: usize, twin: bool) -> String {
    let mut out = String::new();
    for k in 0..n {
        let (r, g, b) = (
            (k % 101) as f64 / 100.0,
            ((k / 101) % 99) as f64 / 98.0,
            (k % 7) as f64 / 6.0,
        );
        let (x, y) = (k % 100, (k / 100) % 100);
        if twin {
            out.push_str(&format!(
                "/X cs {r:.4} {g:.4} {b:.4} scn {x} {y} 1 1 re f\n"
            ));
        } else {
            out.push_str(&format!("{r:.4} {g:.4} {b:.4} rg {x} {y} 1 1 re f\n"));
        }
    }
    out
}

/// The page: `/DefaultRGB` (or `/X` in the twin) is object 5, the other objects from 6.
fn page(content: &str, twin: bool, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", content);
    let key = if twin { "X" } else { "DefaultRGB" };
    pdf.resources = format!("/ColorSpace << /{key} 5 0 R >>");
    pdf.objects = objects;
    pdf.bytes()
}

/// A6, row 1: `/DefaultRGB` = a DeviceN of 3 colourants with a type 4 function of 1,000 operations
/// (`add add`, 497 × `dup pop`, `abs`, `dup dup dup`), 10,000 `rg` with different colours. The
/// outcome is `Ok` or `Limit`; the peak within the formula; the function's work is counted in
/// `function_ops` — as much as for the twin `/X cs … scn` with the same DeviceN, and the render is
/// the same.
#[test]
#[ignore]
fn device_n_calculator_default() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut program = String::from("{ add add ");
    program.push_str(&"dup pop ".repeat(497));
    program.push_str("abs dup dup dup }");
    let objects = || {
        vec![
            b"[/DeviceN [/DA /DB /DC] /DeviceCMYK 6 0 R]".to_vec(),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                program.as_bytes(),
            ),
        ]
    };
    let options = Options::new(72);
    let start = std::time::Instant::now();
    let bomb = run(&page(&fills(10_000, false), false, objects()), &options);
    let t_bomb = start.elapsed();
    check_peak("DeviceN, type 4 of 1 000 operations, 10 000 rg", &bomb);
    ok_or_limit("DeviceN, type 4", &bomb);
    let twin = run(&page(&fills(10_000, true), true, objects()), &options);
    check_peak("двойник /X cs … scn", &twin);
    eprintln!("time: {t_bomb:?}");
    assert_eq!(outcome(&bomb), outcome(&twin));
    assert_eq!(hash(&bomb), hash(&twin), "the render — as the twin's");
    assert_eq!(
        bomb.spent.color.function_ops, twin.spent.color.function_ops,
        "the function work — as the twin's"
    );
}

/// A6, row 2: `/DefaultRGB` = a DeviceN of 3 colourants with the alternate DeviceRGB (the function
/// is the identity): inside the default space there is no replacement — no recursion, the outcome
/// by R10 (as for the twin `/X cs … scn`). Also — a DeviceN alternate referring to the space itself
/// (`5 0 R`): no stack overflow, any outcome except a panic.
#[test]
#[ignore]
fn device_n_with_rgb_alternate() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = Options::new(72);
    let objects = |alternate: &str| {
        vec![
            format!("[/DeviceN [/DA /DB /DC] {alternate} 6 0 R]").into_bytes(),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
                b"{ }",
            ),
        ]
    };
    let bomb = run(
        &page(&fills(10_000, false), false, objects("/DeviceRGB")),
        &options,
    );
    check_peak("DeviceN with an alternate DeviceRGB", &bomb);
    let twin = run(
        &page(&fills(10_000, true), true, objects("/DeviceRGB")),
        &options,
    );
    check_peak("двойник /X cs … scn", &twin);
    assert_eq!(outcome(&bomb), "Ok");
    assert_eq!(hash(&bomb), hash(&twin), "the R10 total — as the twin's");
    let cycle = run(&page(&fills(100, false), false, objects("5 0 R")), &options);
    check_peak("DeviceN with an alternate — itself", &cycle);
}

/// A chain of references `/DefaultRGB 5 0 R` → `6 0 R` → … of length `length`; at the end —
/// `/DeviceRGB`.
fn chain(length: usize) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = (0..length - 1)
        .map(|k| format!("{} 0 R", 6 + k).into_bytes())
        .collect();
    objects.push(b"/DeviceRGB".to_vec());
    page("1 0 0 rg 0 0 10 10 re f", false, objects)
}

/// A6, row 3: `/DefaultRGB` through a chain of 10⁵ references — `Limit` or `Err`, no stack
/// overflow. 10⁵ references exceed the xref entry limit (`Limits::entries`, 10⁵): the document does
/// not open (`Limit`); a chain of 99,990 references opens, the render outcome is `Limit` or `Err`.
#[test]
#[ignore]
fn default_by_long_reference_chain() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let long = Document::open(Bytes::from(chain(100_000)), &Limits::default());
    match long {
        Err(e) => {
            eprintln!("chain of 10⁵: opening — {}", e.kind.code());
            assert!(
                e.kind == ErrorKind::Limit || e.kind == ErrorKind::Malformed,
                "{e:?}"
            );
        }
        Ok(doc) => {
            let page = doc.page(1).unwrap().unwrap();
            let (result, _, _) = render_measured(&doc, &page, &Options::new(72));
            eprintln!("chain of 10⁵: {:?}", result.as_ref().map(|_| ()));
            assert!(result.is_err(), "the chain of 10⁵ was drawn");
        }
    }
    let r = run(&chain(99_990), &Options::new(72));
    check_peak("chain of 99 990", &r);
    assert!(r.result.is_err(), "the chain of 99 990 was drawn");
}

/// Form 5 calls itself; each level has its own `/DefaultRGB` (`own`) or not.
fn recursive_form(own: bool) -> Vec<u8> {
    let default = if own {
        "/ColorSpace << /DefaultRGB 6 0 R >>"
    } else {
        ""
    };
    let mut pdf = Pdf::new("0 0 100 100", "/F Do");
    pdf.resources = "/XObject << /F 5 0 R >>".into();
    pdf.objects = vec![
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << \
                 /F 5 0 R >> {default} >>"
            ),
            b"1 0 0 rg 0 0 10 10 re f /F Do",
        ),
        b"[/DeviceN [/DA /DB /DC] /DeviceCMYK 7 0 R]".to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop pop pop 0 0 0 1 }",
        ),
    ];
    pdf.bytes()
}

/// A chain of `depth` forms 5…; form k has its own `/DefaultRGB` (an array object `[/ICCBased P]`,
/// the shared sRGB profile) or not; the last one draws.
fn form_chain(depth: usize, own: bool) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", "/F Do");
    pdf.resources = "/XObject << /F 5 0 R >>".into();
    let profile = 5 + 2 * depth;
    for level in 0..depth {
        let form = 5 + 2 * level;
        let default = if own {
            format!("/ColorSpace << /DefaultRGB {} 0 R >>", form + 1)
        } else {
            String::new()
        };
        let (xobject, content) = if level + 1 < depth {
            (
                format!("/XObject << /F {} 0 R >>", form + 2),
                "0.5 0 0 rg /F Do",
            )
        } else {
            (String::new(), "0.5 0 0 rg 0 0 10 10 re f")
        };
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {xobject} \
                 {default} >>"
            ),
            content.as_bytes(),
        ));
        pdf.objects
            .push(format!("[/ICCBased {profile} 0 R]").into_bytes());
    }
    pdf.objects.push(stream("/N 3", SRGB));
    pdf.bytes()
}

/// A6, row 4: a form that recursively calls itself, with its own `/DefaultRGB` at each level — the
/// old rule, as for a form without `/DefaultRGB`: the self-call is caught not by the nesting limit
/// but by cycle recognition — without 'draft' a census refusal ('Ilya: gs_repair' — gs repairs the
/// recursion), in 'draft' the cycle is skipped, `Ok`. The nesting limit — a chain of 1,025
/// different forms with its own `/DefaultRGB` (ICCBased) each: `Limit` at the default `depth`
/// limit, and with a limit twice as high — `Ok`, as for a chain without `/DefaultRGB`.
#[test]
#[ignore]
fn recursive_form_with_own_default() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = Options::new(72);
    let own = run(&recursive_form(true), &options);
    check_peak("форма вызывает себя, свой /DefaultRGB", &own);
    let plain = run(&recursive_form(false), &options);
    check_peak("форма вызывает себя, без /DefaultRGB", &plain);
    assert_eq!(
        told(&own),
        told(&plain),
        "a refusal — as without /DefaultRGB"
    );
    let mut draft = options.clone();
    draft.draft = true;
    let own = run(&recursive_form(true), &draft);
    check_peak("черновик: форма вызывает себя, свой /DefaultRGB", &own);
    let plain = run(&recursive_form(false), &draft);
    check_peak("черновик: форма вызывает себя, без /DefaultRGB", &plain);
    assert_eq!(told(&own), told(&plain), "'draft' — as without /DefaultRGB");

    const DEPTH: usize = 1_025;
    assert!(options.content.depth < DEPTH, "default limit");
    let deep = run(&form_chain(DEPTH, true), &options);
    check_peak("1 025 форм со своим /DefaultRGB", &deep);
    match &deep.result {
        Err(Error::Pdf(e)) => assert_eq!(e.kind, ErrorKind::Limit, "{e}"),
        Err(e) => panic!("expected Limit, got {e}"),
        Ok(_) => panic!("expected Limit, got Ok"),
    }
    let mut wide = options.clone();
    wide.content.depth = 2 * DEPTH;
    let deeper = run(&form_chain(DEPTH, true), &wide);
    check_peak("1 025 форм со своим /DefaultRGB, предел вдвое", &deeper);
    assert_eq!(outcome(&deeper), "Ok");
    let deeper_plain = run(&form_chain(DEPTH, false), &wide);
    assert_eq!(outcome(&deeper_plain), "Ok");
}

/// A chain of `depth` forms 7…: each has its own `/Resources` without `/DefaultRGB`; the innermost
/// has `0.5 0.5 0.5 rg` `n` times without drawing. The page's `/DefaultRGB` is a DeviceN (object 5,
/// function 6) at `default`.
fn nested_rg(depth: usize, n: usize, default: bool) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", "/F Do");
    let key = if default {
        "/ColorSpace << /DefaultRGB 5 0 R >>"
    } else {
        ""
    };
    pdf.resources = format!("{key} /XObject << /F 7 0 R >>");
    pdf.objects = vec![
        b"[/DeviceN [/DA /DB /DC] /DeviceCMYK 6 0 R]".to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop pop pop 0 0 0 1 }",
        ),
    ];
    for level in 0..depth {
        let form = 7 + level;
        let (xobject, content) = if level + 1 < depth {
            (
                format!("/XObject << /F {} 0 R >>", form + 1),
                "/F Do".to_string(),
            )
        } else {
            (String::new(), "0.5 0.5 0.5 rg\n".repeat(n))
        };
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {xobject} >>"
            ),
            content.as_bytes(),
        ));
    }
    pdf.bytes()
}

/// The best of three render times.
fn best_time(bytes: &[u8], options: &Options) -> (std::time::Duration, Run) {
    let mut best = None;
    let mut last = None;
    for _ in 0..3 {
        let start = std::time::Instant::now();
        let r = run(bytes, options);
        let t = start.elapsed();
        best = Some(best.map_or(t, |b: std::time::Duration| b.min(t)));
        last = Some(r);
    }
    (best.unwrap(), last.unwrap())
}

/// Choosing DeviceRGB does not walk gs's stream chain at each `rg` — 1,000 nested forms and 10⁶
/// `rg` in the innermost are drawn in no more than two times of the same page with one form;
/// without `/DefaultRGB` and with the page's DeviceN `/DefaultRGB` (for gs — at the bottom of the
/// chain).
#[test]
#[ignore]
fn nested_forms_select_in_constant_time() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let options = Options::new(72);
    const N: usize = 1_000_000;
    for default in [false, true] {
        let (flat_t, flat) = best_time(&nested_rg(1, N, default), &options);
        check_peak("1 form, 10⁶ rg", &flat);
        let (deep_t, deep) = best_time(&nested_rg(1_000, N, default), &options);
        check_peak("1 000 forms, 10⁶ rg", &deep);
        eprintln!("/DefaultRGB {default}: 1 form {flat_t:?}, 1 000 forms {deep_t:?}");
        assert_eq!(outcome(&flat), "Ok", "{}", told(&flat));
        assert_eq!(outcome(&deep), "Ok", "{}", told(&deep));
        assert!(
            deep_t <= 2 * flat_t,
            "/DefaultRGB {default}: 1 000 forms {deep_t:?} > 2 × {flat_t:?}"
        );
    }
}
