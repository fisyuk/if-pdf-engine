//! Downsampling: the sizes of [`plan`] against the gs 10.08.0 output, the sample relations of
//! [`Resampler`] without gs. The comparison of samples with gs is in `tests/gs_fixtures.rs`.
//!
//!

#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use ifpdf_image::Limits;
use ifpdf_image::resample::{Kind, Method, Resampler, Size, plan, ppi};

const KINDS: [Kind; 3] = [Kind::Subsample, Kind::Average, Kind::Bicubic];

/// The heap counter of the own thread: tests run in different threads and do not disturb each
/// other.
mod heap {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static ON: Cell<bool> = const { Cell::new(false) };
        static NOW: Cell<i64> = const { Cell::new(0) };
        static PEAK: Cell<i64> = const { Cell::new(0) };
    }

    pub struct Count;

    fn add(delta: i64) {
        if ON.try_with(Cell::get).unwrap_or(false) {
            let now = NOW.try_with(Cell::get).unwrap_or(0) + delta;
            let _ = NOW.try_with(|n| n.set(now));
            let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
        }
    }

    unsafe impl GlobalAlloc for Count {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let p = unsafe { System.alloc(layout) };
            if !p.is_null() {
                add(layout.size() as i64);
            }
            p
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let p = unsafe { System.alloc_zeroed(layout) };
            if !p.is_null() {
                add(layout.size() as i64);
            }
            p
        }
        unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
            unsafe { System.dealloc(p, layout) };
            add(-(layout.size() as i64));
        }
        unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            let q = unsafe { System.realloc(p, layout, size) };
            if !q.is_null() {
                add(size as i64 - layout.size() as i64);
            }
            q
        }
    }

    /// The result of `f` and the heap peak of the thread during `f` above the heap before it,
    /// bytes.
    pub fn peak<T>(f: impl FnOnce() -> T) -> (T, u64) {
        NOW.set(0);
        PEAK.set(0);
        ON.set(true);
        let out = f();
        ON.set(false);
        (out, PEAK.get().max(0) as u64)
    }
}

#[global_allocator]
static HEAP: heap::Count = heap::Count;

/// The output width or `None` (not downsampled).
fn width(w: u32, h: u32, matrix: [f64; 6], target: f64, threshold: f64, kind: Kind) -> Option<u32> {
    plan(w, h, ppi(matrix, w, h), target, threshold, kind).map(|s| s.width)
}

fn square(side: f64) -> [f64; 6] {
    [side, 0.0, 0.0, side, 100.0, 100.0]
}

/// M§1: RGB 300×300 in 100 pt (216 ppi), threshold 1.5; the columns are Subsample, Average,
/// Bicubic.
#[test]
fn sizes_measurement_1() {
    let table: [(f64, [Option<u32>; 3]); 11] = [
        (72.0, [Some(100), Some(100), Some(100)]),
        (70.0, [Some(100), Some(100), Some(97)]),
        (74.0, [Some(100), Some(100), Some(102)]),
        (76.0, [Some(105), Some(105), Some(105)]),
        (100.0, [Some(138), Some(138), Some(138)]),
        (102.0, [Some(141), Some(141), Some(141)]),
        (103.0, [Some(150), Some(150), Some(143)]),
        (105.0, [Some(150), Some(150), Some(145)]),
        (140.0, [Some(194), Some(194), Some(194)]),
        (144.0, [None, None, None]),
        (150.0, [None, None, None]),
    ];
    for (target, expected) in table {
        for (kind, want) in KINDS.into_iter().zip(expected) {
            assert_eq!(
                width(300, 300, square(100.0), target, 1.5, kind),
                want,
                "target {target}, {kind:?}"
            );
        }
    }
    // 290, 299, 310 samples in 100 pt down to 72 (f 2.9; 2.99; 3.1).
    for (w, block, bicubic) in [(290, 96, 100), (299, 99, 100), (310, 103, 100)] {
        for kind in [Kind::Subsample, Kind::Average] {
            assert_eq!(
                width(w, w, square(100.0), 72.0, 1.5, kind),
                Some(block),
                "{w} {kind:?}"
            );
        }
        assert_eq!(
            width(w, w, square(100.0), 72.0, 1.5, Kind::Bicubic),
            Some(bicubic),
            "{w}"
        );
    }
}

/// The threshold: in gs f = 216/72 from the matrix is 2.9999999999999996, so the threshold 3.0 does
/// not downsample, 1.0 and 2.0 do (M§1); the threshold is non-strict (§10.4): exactly 2.0 at
/// threshold 2.0 downsamples (10 samples in 5 pt is 144 ppi, target 72).
#[test]
fn threshold() {
    for kind in KINDS {
        assert_eq!(
            width(300, 300, square(100.0), 72.0, 3.0, kind),
            None,
            "{kind:?}"
        );
        assert_eq!(
            width(300, 300, square(100.0), 72.0, 2.0, kind),
            Some(100),
            "{kind:?}"
        );
        assert_eq!(
            width(300, 300, square(100.0), 72.0, 1.0, kind),
            Some(100),
            "{kind:?}"
        );
        assert_eq!(
            width(10, 10, square(5.0), 72.0, 2.0, kind),
            Some(5),
            "{kind:?}"
        );
        // Threshold 0.5 at target 300 (f = 0.72): no upsampling.
        assert_eq!(
            width(300, 300, square(100.0), 300.0, 0.5, kind),
            None,
            "{kind:?}"
        );
    }
}

/// M§2: the drawing resolution is the smaller axis, rotation does not matter, a shift goes through
/// the axis lengths.
#[test]
fn sizes_measurement_2() {
    let average = |matrix: [f64; 6], w: u32, h: u32| {
        plan(w, h, ppi(matrix, w, h), 72.0, 1.5, Kind::Average).map(|s| (s.width, s.height))
    };
    assert_eq!(average([100.0, 0.0, 0.0, 300.0, 0.0, 0.0], 300, 300), None);
    assert_eq!(average([300.0, 0.0, 0.0, 100.0, 0.0, 0.0], 300, 300), None);
    assert_eq!(average(square(100.0), 300, 100), None);
    assert_eq!(
        average([0.0, 100.0, -100.0, 0.0, 0.0, 0.0], 300, 300),
        Some((100, 100))
    );
    let (c, s) = (
        30f64.to_radians().cos() * 100.0,
        30f64.to_radians().sin() * 100.0,
    );
    assert_eq!(average([c, s, -s, c, 0.0, 0.0], 300, 300), Some((100, 100)));
    assert_eq!(
        average([100.0, 0.0, 50.0, 100.0, 0.0, 0.0], 300, 300),
        Some((111, 111))
    );
    // A form with /Matrix [0.5 0 0 0.5 0 0] and a 200 pt image of the form: the final matrix is 100
    // pt.
    assert_eq!(average(square(100.0), 300, 300), Some((100, 100)));
}

/// Step 0 of P1: |f − round f| exactly 0.1 (W samples in 72 pt, target 100): 1.9 is not rounded
/// ('old bicubic', 100), 2.1; 2.9; 3.1; 3.9; 4.1 are rounded.
#[test]
fn rounding_boundary() {
    let matrix = [72.0, 0.0, 0.0, 1.0, 100.0, 100.0];
    for (w, want) in [
        (190, 100),
        (210, 105),
        (290, 96),
        (310, 103),
        (390, 97),
        (410, 102),
    ] {
        for kind in [Kind::Subsample, Kind::Average] {
            let size = plan(w, 8, ppi(matrix, w, 8), 100.0, 1.5, kind).expect("is downsampled");
            assert_eq!(size.width, want, "W = {w}, {kind:?}");
        }
    }
}

/// Step 0 of P1, threshold 1.0 and f = 1.04 (gray 104×104 in 72 pt, target 100): Subsample and
/// Average downsample with k = 1 and the former size (gs rewrote the image, the samples equal the
/// input), Bicubic is 100×100.
#[test]
fn factor_rounded_to_one() {
    let matrix = square(72.0);
    for kind in [Kind::Subsample, Kind::Average] {
        let size = plan(104, 104, ppi(matrix, 104, 104), 100.0, 1.0, kind).expect("k = 1");
        assert_eq!((size.width, size.height), (104, 104), "{kind:?}");
        assert!(matches!(
            size.method,
            Method::Subsample(1) | Method::Average(1)
        ));
    }
    let size = plan(104, 104, ppi(matrix, 104, 104), 100.0, 1.0, Kind::Bicubic).expect("Bicubic");
    assert_eq!((size.width, size.height), (100, 100));
}

/// §10.4: f > W or f > H: do not downsample (2×40 at f = 3); the 'old bicubic' does not start at W
/// or H < 4: the former size (3×40 at f = 2.5); 1 bit and Indexed (`Pick`): the factor is rounded
/// for any fractional part.
#[test]
fn edges() {
    // 2×40 at f = 3: 216 ppi on both axes.
    let narrow = [2.0 * 72.0 / 216.0, 0.0, 0.0, 40.0 * 72.0 / 216.0, 0.0, 0.0];
    for kind in KINDS {
        assert_eq!(
            plan(2, 40, ppi(narrow, 2, 40), 72.0, 1.5, kind),
            None,
            "{kind:?}"
        );
    }
    let three = [3.0 * 72.0 / 180.0, 0.0, 0.0, 40.0 * 72.0 / 180.0, 0.0, 0.0];
    let size = plan(3, 40, ppi(three, 3, 40), 72.0, 1.5, Kind::Average).expect("Aborted");
    assert_eq!(
        (size.width, size.height, size.method),
        (3, 40, Method::Aborted)
    );
    // 300 in 100 pt down to 90 (f = 2.4): Pick is k = 2, Average is the 'old bicubic'.
    let pick = plan(
        300,
        300,
        ppi(square(100.0), 300, 300),
        90.0,
        1.5,
        Kind::Pick,
    )
    .expect("Pick");
    assert_eq!((pick.width, pick.method), (150, Method::Pick(2)));
    let avg = plan(
        300,
        300,
        ppi(square(100.0), 300, 300),
        90.0,
        1.5,
        Kind::Average,
    )
    .expect("Cubic");
    // trunc(f32(300) / f32(2.3999999999999995)) = 124 (§10.4, item 5).
    assert_eq!(avg.width, 124);
    assert!(matches!(avg.method, Method::Cubic(f) if (f - 2.4).abs() < 1e-5));
}

/// An image `w × h`, n components of 8 bits each, through [`Resampler`].
fn run(pixels: &[u8], w: u32, h: u32, n: u8, bits: u8, size: &Size, depth: Option<u8>) -> Vec<u8> {
    let mut resampler =
        Resampler::new(w, h, n, bits, size, depth, &Limits::default()).expect("filter");
    let row = (w as usize * usize::from(n) * usize::from(bits)).div_ceil(8);
    let mut out = Vec::new();
    for line in pixels.chunks(row) {
        resampler
            .push(line, &mut |_, r| out.extend_from_slice(r))
            .expect("row");
    }
    resampler.finish().expect("all rows");
    out
}

fn sized(w: u32, h: u32, factor: f64, kind: Kind) -> Size {
    // Target 72, ppi = 72·factor: the matrix is w/factor pt.
    let matrix = [
        f64::from(w) / factor,
        0.0,
        0.0,
        f64::from(h) / factor,
        0.0,
        0.0,
    ];
    plan(w, h, ppi(matrix, w, h), 72.0, 1.0, kind).expect("is downsampled")
}

/// A constant image stays the same constant for Subsample and Average at all factors (and for the
/// 'old bicubic'). For 8-bit Bicubic it stays within one level: the gs weights with the factors
/// 255/256 and 256/255 (§10.7) give 128 → 129, as gs 10.08.0 does (fixtures
/// `const128_12_Bicubic_t1.5.fix` and `const128_17.5_Bicubic_t1.5.fix`: samples 129). 16 bits is
/// constant for all types.
#[test]
fn constant_stays() {
    for kind in KINDS {
        for factor in [2.0, 3.0, 4.0, 2.057, 2.4, 4.17] {
            for value in [0u8, 1, 77, 128, 200, 255] {
                let size = sized(37, 29, factor, kind);
                let out = run(&vec![value; 37 * 29 * 3], 37, 29, 3, 8, &size, None);
                assert_eq!(out.len(), size.width as usize * size.height as usize * 3);
                let near = |v: u8| match kind {
                    Kind::Bicubic => v.abs_diff(value) <= 1,
                    _ => v == value,
                };
                assert!(
                    out.iter().all(|&v| near(v)),
                    "{kind:?} f {factor} v {value}"
                );
            }
            let value = 0x9A3Cu16;
            let size = sized(37, 29, factor, kind);
            let input: Vec<u8> = (0..37 * 29).flat_map(|_| value.to_be_bytes()).collect();
            let out = run(&input, 37, 29, 1, 16, &size, None);
            assert!(
                out.chunks(2).all(|p| p == value.to_be_bytes()),
                "16 bits {kind:?} f {factor}"
            );
        }
    }
}

/// Average at an integer f is ⌊block sum / f²⌋; Subsample is the sample ⌊f/2⌋ of the block (an
/// image with a position code); 16 bits follow the same rules.
#[test]
fn block_rules() {
    let (w, h) = (23u32, 17u32);
    let code = |x: u32, y: u32| ((x * 7 + y * 31) % 256) as u8;
    let pixels: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).map(move |x| code(x, y)))
        .collect();
    let wide: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).flat_map(move |x| (u16::from(code(x, y)) * 256 + 3).to_be_bytes()))
        .collect();
    for k in [2u32, 3, 4] {
        let size = sized(w, h, f64::from(k), Kind::Subsample);
        assert_eq!((size.width, size.height), (w / k, h / k));
        let out = run(&pixels, w, h, 1, 8, &size, None);
        let out16 = run(&wide, w, h, 1, 16, &size, None);
        for j in 0..h / k {
            for i in 0..w / k {
                let at = (j * (w / k) + i) as usize;
                let src = code(k * i + k / 2, k * j + k / 2);
                assert_eq!(out[at], src, "Subsample k {k} ({i}, {j})");
                let v16 = u16::from_be_bytes([out16[2 * at], out16[2 * at + 1]]);
                assert_eq!(v16, u16::from(src) * 256 + 3, "Subsample 16 bits k {k}");
            }
        }
        let size = sized(w, h, f64::from(k), Kind::Average);
        let out = run(&pixels, w, h, 1, 8, &size, None);
        let out16 = run(&wide, w, h, 1, 16, &size, None);
        for j in 0..h / k {
            for i in 0..w / k {
                let block = (0..k).flat_map(|dy| (0..k).map(move |dx| (k * i + dx, k * j + dy)));
                let sum: u32 = block.clone().map(|(x, y)| u32::from(code(x, y))).sum();
                let sum16: u32 = block.map(|(x, y)| u32::from(code(x, y)) * 256 + 3).sum();
                let at = (j * (w / k) + i) as usize;
                assert_eq!(
                    u32::from(out[at]),
                    sum / (k * k),
                    "Average k {k} ({i}, {j})"
                );
                let v16 = u16::from_be_bytes([out16[2 * at], out16[2 * at + 1]]);
                assert_eq!(u32::from(v16), sum16 / (k * k), "Average 16 bits k {k}");
            }
        }
    }
}

/// `Pick` at 1, 2, 4 bits takes the block sample without stretching: the indices and bits are the
/// same.
#[test]
fn pick_keeps_samples() {
    for bits in [1u8, 2, 4, 8] {
        let (w, h) = (19u32, 11u32);
        let max = (1u32 << bits) - 1;
        let value = |x: u32, y: u32| (x * 3 + y * 5) % (max + 1);
        let mut pixels = Vec::new();
        for y in 0..h {
            let mut row = vec![0u8; (w as usize * usize::from(bits)).div_ceil(8)];
            for x in 0..w {
                let bit = x as usize * usize::from(bits);
                row[bit / 8] |= (value(x, y) as u8) << (8 - usize::from(bits) - bit % 8);
            }
            pixels.extend(row);
        }
        let matrix = [f64::from(w) / 2.4, 0.0, 0.0, f64::from(h) / 2.4, 0.0, 0.0];
        let size = plan(w, h, ppi(matrix, w, h), 72.0, 1.5, Kind::Pick).expect("Pick");
        assert_eq!(size.method, Method::Pick(2));
        let out = run(&pixels, w, h, 1, bits, &size, None);
        let row = (size.width as usize * usize::from(bits)).div_ceil(8);
        for j in 0..size.height {
            for i in 0..size.width {
                let bit = i as usize * usize::from(bits);
                let byte = out[j as usize * row + bit / 8];
                let got = u32::from(byte >> (8 - usize::from(bits) - bit % 8)) & max;
                assert_eq!(got, value(2 * i + 1, 2 * j + 1), "{bits} bits ({i}, {j})");
            }
        }
    }
}

/// Limits: the window and the weights are computed before allocation; f = 1000: time and memory
/// within the limits.
#[test]
fn limits() {
    let small = Limits {
        image_bytes: 1 << 30,
        codec_memory: 1000,
    };
    let size = sized(3000, 3000, 1000.0, Kind::Bicubic);
    assert_eq!((size.width, size.height), (3, 3));
    assert!(Resampler::new(3000, 3000, 1, 8, &size, None, &small).is_err());
    for kind in [Kind::Bicubic, Kind::Average, Kind::Subsample] {
        let size = sized(3000, 3000, 1000.0, kind);
        // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
        // also measures the load of the machine. The filter runs on the calling thread.
        //
        let mut last = 0;
        let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
            let (spent, rows) = cpu_time::spent(|| {
                let mut resampler =
                    Resampler::new(3000, 3000, 1, 8, &size, None, &Limits::default())
                        .expect("filter");
                let row = vec![200u8; 3000];
                let mut rows = 0;
                for _ in 0..3000 {
                    resampler.push(&row, &mut |_, _| rows += 1).expect("row");
                }
                resampler.finish().expect("all rows");
                rows
            });
            last = rows;
            spent
        });
        assert_eq!(last, 3, "{kind:?}");
        assert!(elapsed.as_secs() < 20, "{kind:?}: {elapsed:?}");
    }
}

/// The row window does not grow with the factor: the largest window memory over the run is at most
/// what the limit checked at creation ('old bicubic' and Bicubic at F = 50.5), and a limit one byte
/// lower is a refusal before allocation.
#[test]
fn window_memory_bounded() {
    for kind in [Kind::Average, Kind::Bicubic] {
        let size = sized(2000, 2000, 50.5, kind);
        if kind == Kind::Average {
            assert!(matches!(size.method, Method::Cubic(_)), "{:?}", size.method);
        }
        let mut resampler =
            Resampler::new(2000, 2000, 1, 8, &size, None, &Limits::default()).expect("filter");
        let budget = resampler.budget();
        let row = vec![90u8; 2000];
        let mut peak = 0;
        for _ in 0..2000 {
            resampler.push(&row, &mut |_, _| {}).expect("row");
            peak = peak.max(resampler.memory());
        }
        resampler.finish().expect("all rows");
        assert!(
            peak > 0 && peak <= budget,
            "{kind:?}: peak {peak}, limit {budget}"
        );
        let tight = Limits {
            image_bytes: 1 << 30,
            codec_memory: budget - 1,
        };
        assert!(
            matches!(
                Resampler::new(2000, 2000, 1, 8, &size, None, &tight),
                Err(ifpdf_image::Error::Limit { .. })
            ),
            "{kind:?}"
        );
    }
}

/// The smallest `codec_memory` at which [`Resampler::new`] passes is the memory it checked.
fn checked(w: u32, h: u32, n: u8, bits: u8, size: &Size) -> u64 {
    let (mut lo, mut hi) = (0u64, 1u64 << 40);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let limits = Limits {
            image_bytes: 1 << 40,
            codec_memory: mid,
        };
        if Resampler::new(w, h, n, bits, size, None, &limits).is_ok() {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// The whole heap of the run (creation, all rows, the end) is at most the memory the limit checked
/// at creation; with a limit below it, a refusal, and the heap before the refusal is at most the
/// limit (the Bicubic weights by x and by y together).
///
#[test]
fn heap_within_checked_memory() {
    let cases: [(u32, u32, u8, u8, f64, Kind); 8] = [
        (2000, 2000, 1, 8, 50.5, Kind::Average),
        (2000, 2000, 1, 8, 50.5, Kind::Bicubic),
        (20000, 40, 3, 8, 2.4, Kind::Average),
        (20000, 40, 3, 8, 2.4, Kind::Bicubic),
        (20000, 40, 3, 16, 2.4, Kind::Bicubic),
        (20000, 40, 3, 8, 3.0, Kind::Average),
        (20000, 40, 3, 8, 3.0, Kind::Subsample),
        (20000, 40, 4, 16, 1.2, Kind::Average),
    ];
    for (w, h, n, bits, factor, kind) in cases {
        let what = format!("{w}×{h}×{n} {bits} бит {kind:?} f {factor}");
        let size = sized(w, h, factor, kind);
        let need = checked(w, h, n, bits, &size);
        let limits = Limits {
            image_bytes: 1 << 40,
            codec_memory: need,
        };
        let line = vec![123u8; (w as usize * usize::from(n) * usize::from(bits)).div_ceil(8)];
        let (rows, peak) = heap::peak(|| {
            let mut resampler =
                Resampler::new(w, h, n, bits, &size, None, &limits).expect("filter");
            let mut rows = 0;
            for _ in 0..h {
                resampler.push(&line, &mut |_, _| rows += 1).expect("row");
            }
            resampler.finish().expect("all rows");
            rows
        });
        assert_eq!(rows, size.height, "{what}");
        println!(
            "{what}: {:?}, heap peak {peak}, checked {need}",
            size.method
        );
        assert!(peak <= need, "{what}: heap peak {peak} > checked {need}");
        for part in [1, 2, 3, 4, 5, 6, 7] {
            let tight = Limits {
                image_bytes: 1 << 40,
                codec_memory: need * part / 8,
            };
            let (result, peak) =
                heap::peak(|| Resampler::new(w, h, n, bits, &size, None, &tight).map(|_| ()));
            assert!(
                matches!(result, Err(ifpdf_image::Error::Limit { .. })),
                "{what}: limit {}",
                tight.codec_memory
            );
            assert!(
                peak <= tight.codec_memory,
                "{what}: heap before the refusal {peak} > limit {}",
                tight.codec_memory
            );
        }
    }
}

/// A `Size` assembled by the caller with block 0 or a factor not in [1, ∞) is an error of
/// `Resampler::new`, not a panic in `push` and not an output.
#[test]
fn bad_size_refused() {
    for method in [
        Method::Subsample(0),
        Method::Average(0),
        Method::Pick(0),
        Method::Cubic(0.0),
        Method::Cubic(0.5),
        Method::Cubic(f32::NAN),
        Method::Cubic(f32::INFINITY),
    ] {
        let size = Size {
            width: 4,
            height: 4,
            method,
            factor: 0.0,
        };
        let outcome = std::panic::catch_unwind(|| {
            let mut resampler = Resampler::new(8, 8, 1, 8, &size, None, &Limits::default())?;
            for _ in 0..8 {
                resampler.push(&[7u8; 8], &mut |_, _| {})?;
            }
            resampler.finish()
        });
        assert!(
            matches!(outcome, Ok(Err(ifpdf_image::Error::NotReady(_)))),
            "{method:?}: {outcome:?}"
        );
    }
}

/// A bomb: an image of 2³¹ samples is refused by the `image_bytes` limit before allocation.
#[test]
fn bomb_refused_before_allocation() {
    for kind in [Kind::Average, Kind::Bicubic, Kind::Subsample] {
        let size = sized(65_536, 32_768, 2.0, kind);
        assert!(
            matches!(
                Resampler::new(65_536, 32_768, 1, 8, &size, None, &Limits::default()),
                Err(ifpdf_image::Error::Limit {
                    what: "image_bytes",
                    ..
                })
            ),
            "{kind:?}"
        );
    }
}
