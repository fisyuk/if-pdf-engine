//! Comparison by bands at 1200 dpi against the whole path (`#[ignore]`, release, gs
//! 10.08.0). Check folder: `GSREF_CHECK_DIR`. `b3-43`: `GSREF_C9_B3_43` (the PDF) and
//! `GSREF_C9_HI_ROOT` (the high-resolution cache root).
//!
//! `cargo test --release -p gsref --features probes --test stream_1200 -- --ignored --nocapture --test-threads=1`
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use common::{GS, Temp, input, pdf, spot_rect};
use gsref::cache::fetch;
use gsref::classes::stream::Options as StreamOptions;
use gsref::report::windows;
use gsref::{
    Band, Cache, Comparator, Device, Frame, Head, Input, Options, PageRows, Recipe, Rendered, Rows,
    Samples, Streamed, Thresholds, check_rows, compare, fetch_rows,
};

const MAX_BYTES: u64 = 1 << 28;

/// The check folder: `GSREF_CHECK_DIR`.
fn check_dir() -> PathBuf {
    let Some(dir) = std::env::var_os("GSREF_CHECK_DIR") else {
        panic!("set GSREF_CHECK_DIR to the check folder");
    };
    let dir = PathBuf::from(dir);
    fs::create_dir_all(&dir).expect("check folder");
    dir
}

/// Remove spool files (`gsref-spool-<pid>-<n>`) of processes not running or older than
/// 24 h.
fn clean_spools(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(gsref::classes::stream::SPOOL_PREFIX) else {
            continue;
        };
        let pid = rest.split('-').next().unwrap_or_default();
        let running = std::process::Command::new("ps")
            .args(["-p", pid])
            .stdout(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 24 * 3600);
        if !running || old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Free bytes on the disk of `dir` (`df -k`).
fn free_bytes(dir: &Path) -> u64 {
    let out = std::process::Command::new("df")
        .arg("-k")
        .arg(dir)
        .output()
        .expect("df");
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1).unwrap_or_default();
    line.split_whitespace()
        .nth(3)
        .and_then(|k| k.parse::<u64>().ok())
        .map_or(0, |k| k * 1024)
}

/// How the side differs from the reference.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    /// Two rectangles moved right by 1 px, spots every 397 rows and 401 columns.
    ShiftSpots,
    /// ±1 on every sample.
    Everywhere,
    /// The rows as they are.
    Keep,
}

/// Change rows `y0..y0 + n` of a plane `w` wide in place.
fn change(samples: &mut Samples, w: u32, height: u32, y0: u32, change: Change, k: usize) {
    let (w, h) = (w as usize, height as usize);
    let rects = [
        (w / 10 + k, h / 10, w / 3, h / 4),
        (w / 2, h / 2 + k, w * 3 / 4, h * 2 / 3),
    ];
    fn apply<T: Copy>(
        row: &mut [T],
        y: usize,
        rects: &[(usize, usize, usize, usize)],
        mode: Change,
        bump: impl Fn(T) -> T,
        one: impl Fn(T) -> T,
    ) {
        match mode {
            Change::Keep => {}
            Change::Everywhere => {
                for v in row.iter_mut() {
                    *v = one(*v);
                }
            }
            Change::ShiftSpots => {
                for &(x0, r0, x1, r1) in rects {
                    if (r0..r1).contains(&y) && x1 <= row.len() && x0 < x1 {
                        row.copy_within(x0..x1 - 1, x0 + 1);
                    }
                }
                if y % 397 == 11 {
                    for (x, v) in row.iter_mut().enumerate() {
                        if x % 401 == 17 {
                            *v = bump(*v);
                        }
                    }
                }
            }
        }
    }
    match samples {
        Samples::U8(values) => {
            for (r, row) in values.chunks_exact_mut(w.max(1)).enumerate() {
                apply(
                    row,
                    y0 as usize + r,
                    &rects,
                    change,
                    |v| if v < 128 { v + 90 } else { v - 90 },
                    |v| if v < 255 { v + 1 } else { v - 1 },
                );
            }
        }
        Samples::U16(values) => {
            for (r, row) in values.chunks_exact_mut(w.max(1)).enumerate() {
                apply(
                    row,
                    y0 as usize + r,
                    &rects,
                    change,
                    |v| if v < 32768 { v + 23130 } else { v - 23130 },
                    |v| if v < 65535 { v + 1 } else { v - 1 },
                );
            }
        }
    }
}

/// A seeded sequence of band heights 1–200.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        1 + ((self.0 >> 33) % 200) as u32
    }
}

/// Stream the side read by `side` (changed by `mode`, without the plates past `plates`)
/// against `reference`, by bands from `bands`.
fn stream(
    side: &mut PageRows,
    reference: &mut PageRows,
    mode: Change,
    plates: usize,
    composite: bool,
    spool: &Path,
    bands: &mut dyn FnMut() -> u32,
) -> Streamed {
    let (w, h) = (side.width(), side.height());
    let head = Head {
        width: w,
        height: h,
        bits: side.bits(),
        names: side.names().take(plates).map(<[u8]>::to_vec).collect(),
        composite,
        mask: false,
    };
    let options = StreamOptions {
        thresholds: Thresholds::default(),
        band: 64,
        spool_dir: spool.to_path_buf(),
        spool_max: 16 << 30,
    };
    let mut comparator = Comparator::new(head, reference, options);
    // D10: the held bytes stay under the upper estimate at real widths too (C7 checks a
    // narrow page).
    let bound = comparator.bound();
    let mut band = Band::new();
    let mut y = 0;
    while y < h {
        let n = bands().min(h - y);
        side.read(y, n, &mut band).expect("side rows");
        let mut rows: Vec<Samples> = band.planes().iter().take(plates).cloned().collect();
        for (k, plane) in rows.iter_mut().enumerate() {
            change(plane, w, h, y, mode, k);
        }
        let cmyk = band.composite().filter(|_| composite);
        comparator
            .push(
                y,
                &Rows {
                    rows: n,
                    plates: &rows,
                    composite: cmyk,
                    mask: None,
                },
            )
            .expect("push");
        y += n;
    }
    let streamed = comparator.finish().expect("finish");
    assert!(
        streamed.peak_held <= bound,
        "peak held {} > bound {bound}",
        streamed.peak_held
    );
    streamed
}

//
fn a4_pdf() -> Vec<u8> {
    let content = format!(
        "0.2 0.4 0 0.1 k 40 60 500 700 re f\n0 0 0 1 k 300 100 200 200 re f\n{}",
        spot_rect(0, 0.7, 100, 200, 300, 400)
    );
    pdf(&[&content], 595, 842, &[b"Die"])
}

/// The whole side: the reference changed as the stream changes it.
fn whole_side(reference: &Rendered, mode: Change, plates: usize) -> Rendered {
    let mut side = reference.clone();
    side.plates.truncate(plates);
    for (k, plate) in side.plates.iter_mut().enumerate() {
        change(&mut plate.ink, side.width, side.height, 0, mode, k);
    }
    side
}

fn report(case: &str, whole: f64, streamed: &Streamed, stream_secs: f64) {
    let diff: u64 = streamed.results.units.iter().map(|u| u.diff).sum();
    let per: Vec<String> = streamed
        .results
        .units
        .iter()
        .map(|u| format!("{}={}", String::from_utf8_lossy(&u.name), u.diff))
        .collect();
    eprintln!(
        "C9 {case}: whole {whole:.1} s, stream {stream_secs:.1} s, spool {} B, diff {}, bytes per differing pixel {:.3}, peak held {} B",
        streamed.spool_bytes,
        per.join(" "),
        streamed.spool_bytes as f64 / diff.max(1) as f64,
        streamed.peak_held
    );
}

#[test]
#[ignore = "C9: 1200 dpi, release"]
fn c9_synthetic_1200() {
    let check = check_dir();
    let spool = check.join("spool");
    clean_spools(&spool);
    let work = Temp(check.join(format!("work-{}", std::process::id())));
    fs::create_dir_all(&work.0).expect("work");
    let input = input(&work, "a4", &a4_pdf());
    let cache =
        Cache::open(&check.join("cache"), Path::new(GS), Options::default()).expect("cache");
    for (device, composite) in [(Device::Tiffsep, true), (Device::Psdcmyk16, false)] {
        let recipe = Recipe::new(device, 1200).with_frame(Frame::Single);
        let reference = fetch(&cache, &input, 1, &recipe, composite)
            .expect("reference")
            .rendered;
        let all = reference.plates.len();
        let mut seed = Lcg(7);
        let cases: [(&str, Change, usize, u32); 4] = [
            ("shift 7", Change::ShiftSpots, all, 7),
            ("shift 64", Change::ShiftSpots, all, 64),
            ("shift random", Change::ShiftSpots, all, 0),
            (
                "everywhere, a plate missing",
                Change::Everywhere,
                all - 1,
                64,
            ),
        ];
        for (name, mode, plates, rows) in cases {
            if mode == Change::Everywhere {
                let free = free_bytes(&check);
                assert!(free >= 20_000_000_000, "{free} B free: under 20 GB");
            }
            let side = whole_side(&reference, mode, plates);
            let start = Instant::now();
            let whole = compare(&side, &reference, &Thresholds::default());
            let whole_secs = start.elapsed().as_secs_f64();
            let crops = windows(&side, &reference, &whole);
            drop(side);
            let mut side_rows = fetch_rows(&cache, &input, 1, &recipe, composite, MAX_BYTES)
                .expect("side rows")
                .rows;
            let mut ref_rows = fetch_rows(&cache, &input, 1, &recipe, composite, MAX_BYTES)
                .expect("reference rows")
                .rows;
            let start = Instant::now();
            let streamed = stream(
                &mut side_rows,
                &mut ref_rows,
                mode,
                plates,
                composite,
                &spool,
                &mut || if rows == 0 { seed.next() } else { rows },
            );
            let stream_secs = start.elapsed().as_secs_f64();
            report(
                &format!("{device:?} {name}"),
                whole_secs,
                &streamed,
                stream_secs,
            );
            assert_eq!(streamed.results, whole, "{device:?} {name}");
            assert_eq!(streamed.windows, crops, "{device:?} {name}");
            assert_eq!(fs::read_dir(&spool).map_or(0, |d| d.count()), 0);
        }
    }
}

#[test]
#[ignore = "C9: b3-43 at 1200 dpi, release"]
fn c9_b3_43_1200() {
    let check = check_dir();
    let spool = check.join("spool");
    clean_spools(&spool);
    let (Some(pdf), Some(hi)) = (
        std::env::var_os("GSREF_C9_B3_43"),
        std::env::var_os("GSREF_C9_HI_ROOT"),
    ) else {
        panic!("set GSREF_C9_B3_43 (the PDF) and GSREF_C9_HI_ROOT (the cache root)");
    };
    let path = PathBuf::from(pdf);
    let input = Input {
        sha256: gsref::sha256(&fs::read(&path).expect("pdf")),
        path,
        label: None,
        tags: Vec::new(),
    };
    let options = Options {
        hi_root: Some(PathBuf::from(hi)),
        ..Options::default()
    };
    let cache = Cache::open(&check.join("cache"), Path::new(GS), options).expect("cache");
    let recipe = |frame| Recipe::new(Device::Tiffsep, 1200).with_frame(frame);
    let (single, bands) = (recipe(Frame::Single), recipe(Frame::Bands));
    let whole_single = fetch(&cache, &input, 1, &single, true)
        .expect("single")
        .rendered;
    let whole_bands = fetch(&cache, &input, 1, &bands, true)
        .expect("bands")
        .rendered;
    // `check` by bands against the whole one.
    let rows = |recipe: &Recipe| {
        fetch_rows(&cache, &input, 1, recipe, true, MAX_BYTES)
            .expect("rows")
            .rows
    };
    let start = Instant::now();
    let whole_check = gsref::arbiter::check(&whole_single, &whole_bands);
    let whole_secs = start.elapsed().as_secs_f64();
    let start = Instant::now();
    let streamed_check = check_rows(&mut rows(&single), &mut rows(&bands)).expect("check rows");
    eprintln!(
        "C9 b3-43 check: whole {whole_secs:.1} s, by bands {:.1} s, {:?}",
        start.elapsed().as_secs_f64(),
        whole_check
    );
    assert_eq!(streamed_check, whole_check);
    // Bands as the side against the single pass.
    let start = Instant::now();
    let whole = compare(&whole_bands, &whole_single, &Thresholds::default());
    let whole_secs = start.elapsed().as_secs_f64();
    let crops = windows(&whole_bands, &whole_single, &whole);
    drop((whole_single, whole_bands));
    let mut seed = Lcg(43);
    for kind in [7, 64, 0] {
        let start = Instant::now();
        let plates = rows(&bands).names().count();
        let streamed = stream(
            &mut rows(&bands),
            &mut rows(&single),
            Change::Keep,
            plates,
            true,
            &spool,
            &mut || if kind == 0 { seed.next() } else { kind },
        );
        let stream_secs = start.elapsed().as_secs_f64();
        report(
            &format!("b3-43 bands as side, bands {kind}"),
            whole_secs,
            &streamed,
            stream_secs,
        );
        assert_eq!(streamed.windows, crops);
        assert_eq!(streamed.results, whole);
    }
}
