//! Limits and bombs of shadings. `#[ignore]`, release, one at a time:
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test shading_bombs -- --ignored --test-threads=1
//! ```
//!
//! The counting allocator and the peak formula are as in `tests/bombs.rs`: with `Ok` the peak is
//! not more than K × (`Spent::memory` + `content.memory` + `content.decoded`) + C. The rows of the
//! A5 brief for meshes (types 4–7) are part 3, at the end of the file.
#![allow(unsafe_code)]

#[allow(dead_code)]
#[path = "shading/cases.rs"]
mod cases;
mod common;
#[allow(dead_code)]
#[path = "shading/meshes.rs"]
mod meshes;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use ifpdf_model::{Bytes, Document, Limits, Repair};
use ifpdf_render::{Error, Options, Rendered, Spent, render_measured};

/// The multiplier and the margin of the peak formula (initial).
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

/// Bombs one at a time: the peak counter is shared.
static SERIAL: Mutex<()> = Mutex::new(());

struct Run {
    result: Result<Rendered, Error>,
    spent: Spent,
    content: ifpdf_content::Spent,
    /// The peak above the memory before the render, bytes.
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

/// The peak in the formula: with planes for `Ok`, without them for a refusal before allocation.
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

fn page(media: &str, content: &str, shading: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    cases::sh_page(media, content, shading, objects, "")
}

/// A type 4 function of 10^4 operators, A0 at 300 ppi, `/SM 0`: `Limit` `function_ops`. The limit
/// is set to 2³² explicitly: under the default of 2³⁹ the trip takes 128 times longer.
///
#[test]
#[ignore]
fn calculator_function_hits_ops_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut program = String::from("{ ");
    for _ in 0..5_000 {
        program.push_str("dup pop ");
    }
    program.push_str("0 0 0 }");
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        program.as_bytes(),
    );
    let shading = cases::t2("/DeviceCMYK", "0 0 2384 3370", "true true", "6 0 R", "");
    let bytes = cases::sh_page(
        "0 0 2384 3370",
        "/GS0 gs /Sh0 sh",
        &shading,
        vec![function],
        " /ExtGState << /GS0 << /SM 0 >> >>",
    );
    let mut options = Options::new(300);
    options.color.function_ops = 1 << 32;
    let r = run(&bytes, &options);
    assert_eq!(limit(&r).0, "function_ops");
}

/// An axis of 10^9 pt (§7.6) and radii of 10^9 with the centre outside the page: no panic, `Ok` or
/// `Limit`; with `Ok` the peak is in the formula.
#[test]
#[ignore]
fn huge_axis_and_radii() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let list = [
        cases::t2(
            "/DeviceCMYK",
            "-1000000000 0 1000000000 50",
            "true true",
            cases::FL,
            "",
        ),
        cases::t2(
            "/DeviceCMYK",
            "0 0 1000000000 0",
            "false false",
            cases::FL,
            "",
        ),
        cases::t3(
            "/DeviceCMYK",
            "-500 300 1000000000 -400 300 1000000000",
            "true true",
            cases::FL,
            "",
        ),
        cases::t3(
            "/DeviceCMYK",
            "1000000000 1000000000 0 -1000000000 5 1000000000",
            "true true",
            cases::FL,
            "",
        ),
    ];
    for (i, shading) in list.iter().enumerate() {
        for ppi in [72, 600] {
            let r = run(
                &page("0 0 595 842", "", shading, Vec::new()),
                &Options::new(ppi),
            );
            match &r.result {
                Ok(_) => check_peak(&format!("huge {i} at {ppi}"), &r, true),
                Err(Error::Limit { .. }) => {}
                Err(e) => panic!("huge {i} at {ppi}: {e}"),
            }
        }
    }
}

/// `/Sh0 sh` × 10^6 on a page of 100 × 100 pt: `Limit` `pixels`, `spent` is the same in two runs.
#[test]
#[ignore]
fn million_shadings_hit_pixel_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let shading = cases::t2("/DeviceCMYK", "0 0 100 0", "true true", cases::FL, "");
    let bytes = page(
        "0 0 100 100",
        &"/Sh0 sh ".repeat(1_000_000),
        &shading,
        Vec::new(),
    );
    let mut o = Options::new(72);
    o.limits.pixels = 100_000_000;
    let a = run(&bytes, &o);
    let b = run(&bytes, &o);
    assert_eq!(limit(&a).0, "pixels");
    assert_eq!(a.spent.pixels, b.spent.pixels);
    assert_eq!(limit(&a), limit(&b));
    check_peak("10^6 sh", &a, true);
}

/// 4·10⁵ small table functions (1 bit, 512 nodes, 64 bytes of data; a shading per function, `sh` of
/// each). Two runs: a 'sawtooth' with a kink in every node (the markup is ~4 KiB per function, ~1.6
/// GiB over all) and a monotonic step (the markup is empty), the rest the same. The colour
/// conversion limit shared per page holds the markup: the peak of the first run is larger than that
/// of the second by at most `cache` and the margin `C` of the peak formula; the colour conversion
/// memory (cache and markup) is at most two `cache`.
#[test]
#[ignore]
fn many_small_marked_functions_bounded() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let count = 400_000usize;
    let mut o = Options::new(72);
    // The colour conversion limit is 16 MiB: the markup suffices for ~4·10³ functions.
    o.color.cache = 16 << 20;
    o.content.items = 32_000_000;
    let cache = o.color.cache as u64;
    let run_with = |data: &[u8]| {
        let mut pdf = Pdf::new(
            "0 0 1 1",
            &(0..count).map(|k| format!("/S{k} sh ")).collect::<String>(),
        );
        let names: String = (0..count)
            .map(|k| format!("/S{k} {} 0 R ", 5 + 2 * k))
            .collect();
        pdf.resources = format!("/Shading << {names}>>");
        for k in 0..count {
            pdf.objects.push(
                format!(
                    "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] \
                     /Extend [true true] /Function {} 0 R >>",
                    6 + 2 * k
                )
                .into_bytes(),
            );
            pdf.objects.push(stream(
                "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [512] /BitsPerSample 1",
                data,
            ));
        }
        let limits = ifpdf_model::Limits {
            entries: 1_000_000,
            chain_entries: 1_000_000,
            ..ifpdf_model::Limits::default()
        };
        let doc =
            ifpdf_model::Document::open(ifpdf_model::Bytes::from(pdf.bytes()), &limits).unwrap();
        let start = std::time::Instant::now();
        let r = run_doc(&doc, &o);
        eprintln!("4·10⁵ functions: {:?}", start.elapsed());
        assert!(r.result.is_ok(), "{:?}", r.result.as_ref().err());
        assert!(
            r.spent.color.memory <= 2 * cache,
            "colour conversion memory {} > 2 × cache {cache}",
            r.spent.color.memory
        );
        check_peak("4·10⁵ functions", &r, true);
        r
    };
    let saw = run_with(&[0x55; 64]);
    let step: Vec<u8> = (0..64).map(|k| if k < 32 { 0 } else { 0xff }).collect();
    let flat = run_with(&step);
    eprintln!(
        "peak: 'sawtooth' {} MiB, step {} MiB",
        saw.peak >> 20,
        flat.peak >> 20
    );
    assert!(
        saw.peak <= flat.peak + cache + C,
        "peak of the 'sawtooth' {} > step {} + cache {cache} + {C}",
        saw.peak,
        flat.peak
    );
}

/// A table function on 64 MiB of samples and `/Sh0 sh` × 10^3 on 100 × 100 pt: the monotonicity
/// check at each division level does not walk the samples of a piece: the markup is computed once,
/// at the first request, a request is a binary search (a walk of the samples would be about 64·2^20
/// reads per request of each `sh`). Four kinds: `/Order 1` with one output and 9 outputs ('grid',
/// DeviceN) at 8 bits, a 'sawtooth' with a period of 2^20 nodes (non-monotonic on pieces wider than
/// a half-period); `/Order 1` with 1 bit per sample (2^29 nodes, a 'square wave' with the same
/// period); `/Order 3` ('grid') at 32 bits, strictly increasing (the walk does not stop at
/// 'unknown' at a cubic overshoot). 'Grid' is in the 'draft'. The time of each is bounded, `Ok` or
/// `Limit`; with `Ok` the peak is in the formula.
///
///
#[test]
#[ignore]
fn huge_sampled_function_time_bounded() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let half = 1usize << 19;
    let saw = |k: usize| {
        let phase = k % (2 * half);
        let rise = if phase < half {
            phase
        } else {
            2 * half - phase
        };
        (rise * 255 / half) as u8
    };
    let inks: Vec<String> = (0..9).map(|j| format!("/Ink{j}")).collect();
    let nine = format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", inks.join(" "));
    for (name, outputs, bits, space) in [
        ("Order 1", 1, 8, "/DeviceGray"),
        ("1 бит", 1, 1, "/DeviceGray"),
        ("Order 3", 1, 32, "/DeviceGray"),
        ("9 outputs", 9, 8, nine.as_str()),
    ] {
        let size = (64usize << 20) * 8 / outputs / bits;
        let data: Vec<u8> = match bits {
            32 => (0..size as u32)
                .flat_map(|k| (k * 255).to_be_bytes())
                .collect(),
            // A square wave: the nodes k with (k / 2^19) odd are 1; a byte is eight nodes.
            1 => (0..size / 8)
                .map(|byte| if (byte * 8 / half) % 2 == 1 { 0xff } else { 0 })
                .collect(),
            _ => (0..size * outputs).map(|k| saw(k / outputs)).collect(),
        };
        let range = vec!["0 1"; outputs].join(" ");
        let extra = if bits == 32 { " /Order 3" } else { "" };
        let function = stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [{range}] /Size [{size}] /BitsPerSample {bits}{extra}"
            ),
            &data,
        );
        drop(data);
        // The alternate function of DeviceN: 9 inputs → 4 outputs.
        let tint = stream(
            &format!(
                "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
                ["0 1"; 9].join(" ")
            ),
            b"{ pop pop pop pop pop }",
        );
        let shading = cases::t2(space, "0 0 100 0", "true true", "6 0 R", "");
        let bytes = page(
            "0 0 100 100",
            &"/Sh0 sh ".repeat(1_000),
            &shading,
            vec![function, tint],
        );
        let mut o = Options::new(72);
        o.draft = outputs > 1 || bits == 32;
        let start = std::time::Instant::now();
        let r = run(&bytes, &o);
        let elapsed = start.elapsed();
        eprintln!("64 MiB of samples, {name} × 10^3 sh: {elapsed:?}");
        match &r.result {
            Ok(_) => check_peak(name, &r, true),
            Err(Error::Limit { what, need, limit }) => {
                eprintln!("{name}: limit {what}, needed {need}, limit {limit}");
            }
            Err(e) => panic!("{name}: {e}"),
        }
        assert!(
            elapsed < std::time::Duration::from_secs(60),
            "64 MiB of samples, {name} × 10^3 sh: {elapsed:?}"
        );
    }
}

/// A table function, 4 outputs, a 'sawtooth' with a kink in every node: the markup for
/// monotonicity is computed only on a shading request and is not part of the function's memory
/// estimate. The Separation tint transform on a page without shading gives `Ok` at the `cache`
/// limit, which holds the data but would not hold the markup; the same function of a DeviceCMYK
/// shading: the markup does not fit in the remainder of the shared page limit, monotonicity is
/// 'unknown', also `Ok`.
#[test]
fn sampled_marks_lazy() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let size = 1usize << 16;
    let data: Vec<u8> = (0..size * 4)
        .map(|k| if (k / 4) % 2 == 0 { 0 } else { 255 })
        .collect();
    let function = stream(
        &format!(
            "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [{size}] /BitsPerSample 8"
        ),
        &data,
    );
    // The data is 256 KiB; the kinks are 4·(2^16 − 2) pairs of 8 bytes, 2 MiB.
    let mut o = Options::new(72);
    o.color.cache = 1 << 20;
    let mut pdf = Pdf::new("0 0 100 100", "/CS0 cs 0.5 scn 10 10 80 80 re f");
    pdf.resources = "/ColorSpace << /CS0 [/Separation /Spot /DeviceCMYK 5 0 R] >>".into();
    pdf.objects.push(function.clone());
    let fill = run(&pdf.bytes(), &o);
    assert!(
        fill.result.is_ok(),
        "without shading: {:?}",
        fill.result.err()
    );
    // Non-monotonic everywhere: division down to the pixel: a page of 4 × 4 pt.
    let shading = cases::t2("/DeviceCMYK", "0 0 4 0", "false false", "6 0 R", "");
    let bytes = page("0 0 4 4", "", &shading, vec![function]);
    let shaded = run(&bytes, &o);
    assert!(
        shaded.result.is_ok(),
        "with shading: {:?}",
        shaded.result.err()
    );
}

/// The nesting of shading recursions has one limit for all; in a thread with a 2 MB stack,
/// without a stack overflow, `Ok` or `Limit`: (1) the fallback path of §7.6 with an axis of
/// ~10^27 pixels (CTM 10^18, `Coords` ±10^9); (2) the deepest of the inputs found: internal
/// tangency on A0, a type 4 function (division down to the pixel), `/SM 0`, 150 ppi: nesting 24
/// of [`ifpdf_render::SHADE_DEPTH`].
#[test]
#[ignore]
fn deep_nesting_in_2mb_stack() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let far = page(
        "0 0 595 842",
        "1000000000 0 0 1000000000 0 0 cm 1000000000 0 0 1000000000 0 0 cm /Sh0 sh",
        &cases::t2(
            "/DeviceCMYK",
            "-1000000000 0 1000000000 1",
            "true true",
            cases::FL,
            "",
        ),
        Vec::new(),
    );
    let calc = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup mul dup 0.5 mul 0 0 }",
    );
    let tangent = cases::sh_page(
        "0 0 2384 3370",
        "/GS0 gs /Sh0 sh",
        &cases::t3(
            "/DeviceCMYK",
            "1192 1685 1000 1192 2685 10",
            "true true",
            "6 0 R",
            "",
        ),
        vec![calc],
        " /ExtGState << /GS0 << /SM 0 >> >>",
    );
    for (name, bytes, ppi) in [
        ("§7.6, 72 ppi", far.clone(), 72),
        ("§7.6, 600 ppi", far, 600),
        ("tangent on A0, 150 ppi", tangent, 150),
    ] {
        let outcome = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || match run(&bytes, &Options::new(ppi)).result {
                Ok(_) => "Ok".to_string(),
                Err(Error::Limit { what, .. }) => format!("Limit {what}"),
                Err(e) => format!("ошибка {e}"),
            })
            .unwrap()
            .join()
            .expect("thread with a 2 MB stack");
        eprintln!("nesting, {name}: {outcome}");
        assert!(
            outcome == "Ok" || outcome.starts_with("Limit"),
            "{name}: {outcome}"
        );
    }
}

// ---------- part 3: meshes 4–7 ----------

/// The data and the dictionary (without `/Length`) of a stream built by [`meshes::Mesh::stream`].
fn split_stream(obj: &[u8]) -> (String, Vec<u8>) {
    let find = |needle: &[u8]| obj.windows(needle.len()).position(|w| w == needle);
    let start = find(b"stream\n").unwrap() + 7;
    let end = find(b"\nendstream").unwrap();
    let dict_end = find(b" /Length").unwrap();
    (
        String::from_utf8_lossy(&obj[3..dict_end]).into_owned(),
        obj[start..end].to_vec(),
    )
}

/// A page `media` with a shading stream `dict` + `data` (object 5) and the content `content`.
fn mesh_page(media: &str, content: &str, dict: &str, data: &[u8]) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects.push(stream(dict, data));
    pdf.bytes()
}

/// A type 6 patch on a rectangle with four colours.
fn rect_patch(x0: f64, y0: f64, x1: f64, y1: f64) -> meshes::Record {
    meshes::Record {
        flag: Some(0),
        points: meshes::rect_points(x0, y0, x1, y1),
        colors: vec![
            vec![0.2, 0.0, 0.0, 0.0],
            vec![0.8, 0.0, 0.0, 0.0],
            vec![0.0, 0.6, 0.0, 0.0],
            vec![0.0, 0.0, 0.5, 0.0],
        ],
    }
}

/// Type 6: 10^6 patches over a whole A4 at 600 ppi: `Limit` `pixels` or `shade_pieces`; the peak is
/// in the formula. The `pixels` limit is lowered to 2^33 so that the run takes seconds, not
/// minutes.
#[test]
#[ignore]
fn million_patches_hit_limit() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let m = meshes::Mesh {
        xy: (0.0, 1000.0),
        ..meshes::Mesh::cmyk(6)
    };
    let (dict, one) = split_stream(&m.stream(&[rect_patch(0.0, 0.0, 595.0, 842.0)]));
    let data = one.repeat(1_000_000);
    let bytes = mesh_page("0 0 595 842", "/Sh0 sh", &dict, &data);
    drop(data);
    let mut o = Options::new(600);
    o.limits.pixels = 1 << 33;
    let r = run(&bytes, &o);
    let (what, _, _) = limit(&r);
    assert!(what == "pixels" || what == "shade_pieces", "{what}");
    check_peak("10^6 patches", &r, true);
}

/// Type 4: a triangle with sides larger than 2^21 `fixed` at 600 ppi (§11.3): `Ok` or `Limit`
/// `shade_pieces`, no panic.
#[test]
#[ignore]
fn huge_triangle() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let m = meshes::Mesh {
        bpc: 32,
        xy: (-200000.0, 200000.0),
        ..meshes::Mesh::cmyk(4)
    };
    let records = meshes::triangles(&[[
        ((-100000.0, -100000.0), vec![0.1, 0.0, 0.0, 0.0]),
        ((100000.0, -90000.0), vec![0.9, 0.3, 0.0, 0.0]),
        ((300.0, 100000.0), vec![0.0, 0.8, 0.2, 0.0]),
    ]]);
    let (dict, data) = split_stream(&m.stream(&records));
    let bytes = mesh_page("0 0 595 842", "/Sh0 sh", &dict, &data);
    let r = run(&bytes, &Options::new(600));
    match &r.result {
        Ok(_) => check_peak("triangle 2^21", &r, true),
        Err(Error::Limit { what, .. }) => assert_eq!(*what, "shade_pieces"),
        Err(e) => panic!("triangle 2^21: {e}"),
    }
}

/// Type 5: `VerticesPerRow` 2 147 483 647 with 1 KB of data fails before allocation (a complaint, as
/// in gs: data shorter than a row): the shading is left out with a `pdf.gs_repair` note, in the
/// 'draft' too, and under `-dPDFSTOPONERROR` the page is refused.
#[test]
#[ignore]
fn huge_row_fails_before_allocation() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dict = "/ShadingType 5 /ColorSpace /DeviceCMYK /BitsPerCoordinate 16 \
                /BitsPerComponent 16 /Decode [0 100 0 100 0 1 0 1 0 1 0 1] \
                /VerticesPerRow 2147483647";
    let bytes = mesh_page("0 0 100 100", "/Sh0 sh", dict, &[0x5a; 1024]);
    let kind = "a lattice row is longer than the data";
    let stop = Document::open_gs_reading_stop(
        Bytes::from(bytes.clone()),
        &Limits::default(),
        Repair::off(),
    )
    .unwrap();
    match &run_doc(&stop, &Options::new(72)).result {
        Err(e @ Error::NotReady(_)) => assert!(e.to_string().contains(kind), "{e}"),
        other => panic!("expected a refusal, got {:?}", other.as_ref().err()),
    }
    let r = run(&bytes, &Options::new(72));
    match &r.result {
        Ok(drawn) => assert!(
            drawn
                .repairs
                .iter()
                .any(|w| w.code == "pdf.gs_repair" && w.text.contains(kind)),
            "{:?}",
            drawn.repairs
        ),
        Err(e) => panic!("VerticesPerRow 2^31: {e}"),
    }
    check_peak("VerticesPerRow 2^31", &r, false);
    let mut draft = Options::new(72);
    draft.draft = true;
    let r = run(&bytes, &draft);
    assert!(r.result.is_ok(), "{:?}", r.result.err());
    check_peak("VerticesPerRow 2^31, draft", &r, true);
}

/// The mesh is a Flate bomb of 10^9 bytes: `Limit` `shade_bytes`, decompressed at most the limit +
/// 1.
#[test]
#[ignore]
fn flate_mesh_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dict = "/ShadingType 4 /ColorSpace /DeviceCMYK /BitsPerCoordinate 16 \
                /BitsPerComponent 16 /BitsPerFlag 8 /Decode [0 100 0 100 0 1 0 1 0 1 0 1] \
                /Filter /FlateDecode";
    let bytes = mesh_page("0 0 100 100", "/Sh0 sh", dict, &zeros_zlib(1_000_000_000));
    let r = run(&bytes, &Options::new(72));
    let (what, _, limit_value) = limit(&r);
    assert_eq!(what, "shade_bytes");
    assert!(
        r.spent.shade_bytes <= limit_value + 1,
        "{}",
        r.spent.shade_bytes
    );
    check_peak("Flate-сетка", &r, true);
}

/// A type 6 shading pattern (a mesh of ~10 MB) filling 10^5 paths: `Ok` or `Limit` (`shade_bytes`
/// counts with repeats, R13); the page's mesh cache is within the memory limit.
#[test]
#[ignore]
fn pattern_mesh_many_fills() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let m = meshes::Mesh {
        xy: (0.0, 1000.0),
        ..meshes::Mesh::cmyk(6)
    };
    let (dict, one) = split_stream(&m.stream(&[rect_patch(10.0, 10.0, 11.0, 11.0)]));
    let data = one.repeat(10_000_000 / one.len());
    let mut content = String::from("/Pattern cs /P0 scn");
    for i in 0..100_000 {
        let x = (i % 300) as f64 * 0.3;
        let y = (i / 300) as f64 * 0.3;
        content.push_str(&format!(" {x:.1} {y:.1} 5 5 re f"));
    }
    let mut pdf = Pdf::new("0 0 100 100", &content);
    pdf.resources = "/Pattern << /P0 5 0 R >>".into();
    pdf.objects
        .push(b"<< /PatternType 2 /Shading 6 0 R >>".to_vec());
    pdf.objects.push(stream(&dict, &data));
    let bytes = pdf.bytes();
    drop(data);
    let r = run(&bytes, &Options::new(72));
    match &r.result {
        Ok(_) => check_peak("mesh pattern × 10^5", &r, true),
        Err(Error::Limit { what, .. }) => {
            eprintln!("mesh pattern × 10^5: Limit {what}");
            check_peak("mesh pattern × 10^5", &r, false);
        }
        Err(e) => panic!("mesh pattern × 10^5: {e}"),
    }
}

/// 10^5 folded and degenerate patches of type 7: no panic.
#[test]
#[ignore]
fn folded_tensor_patches() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let m = meshes::Mesh {
        xy: (0.0, 1000.0),
        ..meshes::Mesh::cmyk(7)
    };
    let mut rng = Lcg(0x5119_00a5);
    let mut records = Vec::new();
    for i in 0..100_000u32 {
        let mut points: Vec<(f64, f64)> = (0..16)
            .map(|_| (rng.unit() * 100.0, rng.unit() * 100.0))
            .collect();
        if i % 3 == 0 {
            // Degenerate: all points in one.
            points = vec![(50.0, 50.0); 16];
        }
        records.push(meshes::Record {
            flag: Some(0),
            points,
            colors: (0..4)
                .map(|k| vec![0.25 * k as f64, 0.5, 0.0, 0.0])
                .collect(),
        });
    }
    let (dict, data) = split_stream(&m.stream(&records));
    let bytes = mesh_page("0 0 100 100", "/Sh0 sh", &dict, &data);
    for ppi in [72, 300] {
        let r = run(&bytes, &Options::new(ppi));
        match &r.result {
            Ok(_) => check_peak("10^5 folded patches", &r, true),
            Err(Error::Limit { .. }) => {}
            Err(e) => panic!("10^5 folded patches at {ppi}: {e}"),
        }
    }
}

/// Type 5: a Flate mesh of 16 MiB of zeros, a vertex is one byte (`BitsPerCoordinate 1`,
/// `BitsPerComponent 1`, `DeviceGray`), `VerticesPerRow` = N/2: two rows of 2^23 vertices. The
/// drawing rows are a device point (16 bytes) and a component (4 bytes) per vertex, two rows are in
/// the memory estimate before reading: `Ok` with the peak in the formula; a `memory` limit below
/// the estimate gives `Limit memory` before the rows are allocated.
#[test]
#[ignore]
fn lattice_long_rows_counted() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let n: u64 = 16 << 20;
    let dict = format!(
        "/ShadingType 5 /ColorSpace /DeviceGray /BitsPerCoordinate 1 /BitsPerComponent 1 \
         /Decode [0 1 0 1 0 1] /VerticesPerRow {} /Filter /FlateDecode",
        n / 2
    );
    let bytes = mesh_page("0 0 100 100", "/Sh0 sh", &dict, &zeros_zlib(n));
    let rows = 2 * (n / 2) * (16 + 4);
    let r = run(&bytes, &Options::new(72));
    assert!(r.result.is_ok(), "{:?}", r.result.as_ref().err());
    assert!(
        r.spent.memory >= rows,
        "estimate {} < rows {rows}",
        r.spent.memory
    );
    check_peak("lattice 2 × 2^23", &r, true);
    let mut o = Options::new(72);
    o.limits.memory = rows;
    let r = run(&bytes, &o);
    let (what, need, _) = limit(&r);
    assert_eq!(what, "memory");
    assert!(need > rows, "{need}");
    eprintln!(
        "lattice 2 × 2^23, memory limit {} MiB: Limit memory, peak {} MiB",
        rows >> 20,
        r.peak >> 20
    );
    assert!(
        r.peak < rows,
        "rows allocated before the refusal: peak {}",
        r.peak
    );
}

/// A zlib stream of `n` zeros (as `tests/image_bombs.rs`): fixed Huffman, literal 0 and copies of
/// 258 bytes at distance 1 (RFC 1951, §3.2.6); the adler32 of the zeros is (n mod 65521) << 16 | 1.
fn zeros_zlib(n: u64) -> Vec<u8> {
    struct Bits(Vec<u8>, u64, u32);
    impl Bits {
        fn put(&mut self, value: u64, len: u32) {
            self.1 |= value << self.2;
            self.2 += len;
            while self.2 >= 8 {
                self.0.push(self.1 as u8);
                self.1 >>= 8;
                self.2 -= 8;
            }
        }
        fn code(&mut self, code: u32, len: u32) {
            let reversed = code.reverse_bits() >> (32 - len);
            self.put(u64::from(reversed), len);
        }
    }
    let mut bits = Bits(vec![0x78, 0x01], 0, 0);
    bits.put(1, 1);
    bits.put(1, 2);
    bits.code(0x30, 8);
    let mut left = n - 1;
    while left > 0 {
        let len = left.min(258);
        if len == 258 {
            bits.code(0xC5, 8);
            bits.code(0, 5);
        } else {
            for _ in 0..len {
                bits.code(0x30, 8);
            }
        }
        left -= len;
    }
    bits.code(0, 7);
    if bits.2 > 0 {
        bits.put(0, 8 - bits.2);
    }
    let mut out = bits.0;
    out.extend_from_slice(&((((n % 65521) as u32) << 16) | 1).to_be_bytes());
    out
}

// Grid (F1, Ts9, F3) ----

/// An RSS substitute: the peak of the counting allocator is below 1 GiB.
const GIB: u64 = 1 << 30;

/// A table function of `n` zero bytes of samples in FlateDecode (`zeros_zlib`).
fn zero_table(domain: &str, range: &str, size: &str, bits: u32, extra: &str, n: u64) -> Vec<u8> {
    stream(
        &format!(
            "/FunctionType 0 /Domain [{domain}] /Range [{range}] /Size [{size}] \
             /BitsPerSample {bits}{extra} /Filter /FlateDecode"
        ),
        &zeros_zlib(n),
    )
}

/// DeviceN with `n` colourants `/Bn…` with an alternate DeviceCMYK (object 7: `n − 4` times `pop`).
fn devicen(n: usize) -> (String, Vec<u8>) {
    let names: Vec<String> = (0..n).map(|j| format!("/Bn{j}")).collect();
    let tint = stream(
        &format!(
            "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
            vec!["0 1"; n].join(" ")
        ),
        format!("{{ {}}}", "pop ".repeat(n - 4)).as_bytes(),
    );
    (
        format!("[/DeviceN [{}] /DeviceCMYK 7 0 R]", names.join(" ")),
        tint,
    )
}

/// An A4 page with the shading `shading` at `/SM 0`.
fn a4(shading: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    cases::sh_page(
        "0 0 595 842",
        "/S0 gs",
        shading,
        objects,
        " /ExtGState << /S0 << /SM 0 >> >>",
    )
}

fn type1(space: &str) -> String {
    format!(
        "<< /ShadingType 1 /ColorSpace {space} /Domain [0 1 0 1] /Matrix [595 0 0 842 0 0] \
         /Function 6 0 R >>"
    )
}

/// `Limit` `function_ops` or `Ok` (the peak is in the formula); the peak < 1 GiB.
fn ops_or_ok(name: &str, r: &Run) {
    match &r.result {
        Ok(_) => check_peak(name, r, true),
        Err(Error::Limit { what, need, limit }) => {
            assert_eq!(*what, "function_ops", "{name}");
            eprintln!("{name}: limit {what}, needed {need}, limit {limit}");
        }
        Err(e) => panic!("{name}: {e}"),
    }
    assert!(r.peak < GIB, "{name}: peak {}", r.peak);
}

/// F1: type 1, `Size [4096 4096]`, 8 bits; `Size [2 16777216]`, 1 bit (2²⁴ rows); `Size [256 256]`,
/// n = 64, 1 bit (enumeration of outputs). A4 at 300 ppi, `/SM 0`.
#[test]
#[ignore]
fn f1_lattice_bombs() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let o = Options::new(300);
    let gray = zero_table("0 1 0 1", "0 1", "4096 4096", 8, "", 4096 * 4096);
    let r = run(&a4(&type1("/DeviceGray"), vec![gray]), &o);
    ops_or_ok("F1 4096 × 4096", &r);
    let rows = zero_table("0 1 0 1", "0 1", "2 16777216", 1, "", 2 * (1 << 24) / 8);
    let r = run(&a4(&type1("/DeviceGray"), vec![rows]), &o);
    ops_or_ok("F1 2 × 2²⁴", &r);
    let (space, tint) = devicen(64);
    let range = vec!["0 1"; 64].join(" ");
    let outputs = zero_table("0 1 0 1", &range, "256 256", 1, "", 256 * 256 * 64 / 8);
    let r = run(&a4(&type1(&space), vec![outputs, tint]), &o);
    match &r.result {
        // DeviceN wider than 32 colourants (ISO 32000-1 Annex C): an own refusal before the
        // function.
        Err(Error::NotReady(m)) => eprintln!("F1 n = 64: {m:?}"),
        _ => ops_or_ok("F1 n = 64", &r),
    }
    assert!(r.peak < GIB);
}

/// Ts9: type 2, `Size [1048576]`, n = 32, 1 bit; A4 at 300 ppi, `/SM 0`.
#[test]
#[ignore]
fn c9_lattice_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (space, tint) = devicen(32);
    let range = vec!["0 1"; 32].join(" ");
    let f = zero_table("0 1", &range, "1048576", 1, "", (1 << 20) * 32 / 8);
    let shading = cases::t2(&space, "0 0 595 0", "true true", "6 0 R", "");
    let r = run(&a4(&shading, vec![f, tint]), &Options::new(300));
    ops_or_ok("Ts9 2²⁰ × 32", &r);
}

/// F3: `Size [4096 4096]`, n = 32, 1 bit, `Order 3` (the gs cache ≈ 38.6 GB: do not run gs). A
/// type 1 shading is ready with a cubic table: the normal mode is `Limit` `function_ops` or
/// `Ok`; the peak < 1 GiB.
#[test]
#[ignore]
fn f3_lattice_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (space, tint) = devicen(32);
    let range = vec!["0 1"; 32].join(" ");
    let f = zero_table(
        "0 1 0 1",
        &range,
        "4096 4096",
        1,
        " /Order 3",
        4096 * 4096 * 32 / 8,
    );
    let r = run(&a4(&type1(&space), vec![f, tint]), &Options::new(300));
    ops_or_ok("F3", &r);
}

/// F3 with `Decode` wider than `Range`: `Order 3`, `Size [4096 4096]`, n = 32, 1 bit, `Decode [0 2
/// …]`, `Range [0 1 …]`, zeros (all nodes inside: the `ORDER3_DECODE` check enumerates all 2²⁴·32
/// samples). The normal mode on a small page: the work of the check is in `function_ops` before the
/// enumeration, exactly 2²⁴ nodes × 32 outputs × 5 (a node and its read) more than for the same
/// table at `Decode` = `Range` (the evaluations are the same: the nodes are zeros).
///
#[test]
#[ignore]
fn f3_decode_scan_bomb() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (space, tint) = devicen(32);
    let range = vec!["0 1"; 32].join(" ");
    let table = |decode: &str| {
        zero_table(
            "0 1 0 1",
            &range,
            "4096 4096",
            1,
            &format!(" /Order 3 /Decode [{decode}]"),
            4096 * 4096 * 32 / 8,
        )
    };
    let wide = table(&vec!["0 2"; 32].join(" "));
    let plain = table(&range);
    // A page of 20 × 20 pt at 72 ppi: few evaluations, the result is `Ok`.
    let o = Options::new(72);
    let shading = |space: &str| {
        format!(
            "<< /ShadingType 1 /ColorSpace {space} /Domain [0 1 0 1] /Matrix [20 0 0 20 0 0] \
             /Function 6 0 R >>"
        )
    };
    let small = |f: &[u8]| {
        run(
            &page(
                "0 0 20 20",
                "",
                &shading(&space),
                vec![f.to_vec(), tint.clone()],
            ),
            &o,
        )
    };
    let (a, b) = (small(&wide), small(&plain));
    assert!(
        a.result.is_ok() && b.result.is_ok(),
        "{:?} {:?}",
        a.result.as_ref().err(),
        b.result.as_ref().err()
    );
    eprintln!(
        "F3 Decode is wider: function_ops {} against {}",
        a.spent.color.function_ops, b.spent.color.function_ops
    );
    assert_eq!(
        a.spent.color.function_ops - b.spent.color.function_ops,
        (1u64 << 24) * 32 * 5,
        "the work of the node check is not in function_ops"
    );
}

/// `/Sh0 sh` × 10 000 with an F1 function `Size [64 64]` on a page of 100 × 100 pt: the result
/// (`Ok` or the page limit) and `spent` are the same in two runs, the peak at 10 000 `sh` is not
/// more than at 100 (+1 MiB).
#[test]
#[ignore]
fn many_f1_shadings_bounded() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let data: Vec<u8> = (0..64 * 64).map(|k| ((k * 37) % 251) as u8).collect();
    let f = stream(
        "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1] /Size [64 64] /BitsPerSample 8",
        &data,
    );
    let shading = "<< /ShadingType 1 /ColorSpace /DeviceGray /Domain [0 1 0 1] \
                   /Matrix [100 0 0 100 0 0] /Function 6 0 R >>";
    let o = Options::new(72);
    let page_of = |n: usize| {
        page(
            "0 0 100 100",
            &"/Sh0 sh ".repeat(n),
            shading,
            vec![f.clone()],
        )
    };
    let small = run(&page_of(100), &o);
    let first = run(&page_of(10_000), &o);
    let second = run(&page_of(10_000), &o);
    assert!(small.result.is_ok(), "{:?}", small.result.as_ref().err());
    // 10 000 `sh`: `Ok` or the page limit, the same in two runs.
    for r in [&first, &second] {
        match &r.result {
            Ok(_) => {}
            Err(Error::Limit { what, need, limit }) => {
                eprintln!("10 000 sh: limit {what}, needed {need}, limit {limit}")
            }
            Err(e) => panic!("10 000 sh: {e}"),
        }
    }
    let text = |r: &Run| r.result.as_ref().err().map(|e| e.to_string());
    assert_eq!(text(&first), text(&second));
    assert_eq!(first.spent, second.spent);
    eprintln!(
        "10 000 sh: peak {} KiB, 100 sh: {} KiB",
        first.peak >> 10,
        small.peak >> 10
    );
    assert!(
        first.peak <= small.peak + (1 << 20),
        "{} > {}",
        first.peak,
        small.peak
    );
}
