//! Comparison by bands at 4000 dpi, A4 `tiffsep` with `Die` and the composite, frame
//! `bands`, `#[ignore]`, release. Check folder: `GSREF_CHECK_DIR`. The first run
//! builds the reference in its cache (one gs process); peak RSS is measured on a run
//! that reads it from the cache:
//!
//! `cargo test --release -p gsref --features probes --test stream_4000 --no-run`, then the
//! binary under `/usr/bin/time -l … --exact c10_4000 --ignored --test-threads=1 --nocapture`.
// The helpers are the same as in `stream_1200.rs`; C10 uses part of them.
#![allow(dead_code)]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use common::{GS, Temp, input, pdf, spot_rect};
use gsref::classes::stream::Options as StreamOptions;
use gsref::{
    Band, Cache, Comparator, Device, Frame, Head, Options, PageRows, Recipe, Rows, Samples,
    Streamed, Thresholds, fetch_rows,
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

#[test]
#[ignore = "C10: 4000 dpi, release, one gs process"]
fn c10_4000() {
    let check = check_dir();
    let spool = check.join("spool");
    clean_spools(&spool);
    let work = Temp(check.join(format!("work-{}", std::process::id())));
    fs::create_dir_all(&work.0).expect("work");
    let input = input(&work, "a4", &a4_pdf());
    let cache =
        Cache::open(&check.join("cache"), Path::new(GS), Options::default()).expect("cache");
    let recipe = Recipe::new(Device::Tiffsep, 4000).with_frame(Frame::Bands);
    let start = Instant::now();
    let fetched = fetch_rows(&cache, &input, 1, &recipe, true, MAX_BYTES).expect("reference");
    eprintln!(
        "C10 reference: {:.1} s, gs peak {} B",
        start.elapsed().as_secs_f64(),
        fetched.peak
    );
    let mut reference = fetched.rows;
    let mut side = fetch_rows(&cache, &input, 1, &recipe, true, MAX_BYTES)
        .expect("side")
        .rows;
    let plates = side.names().count();
    let start = Instant::now();
    let streamed = stream(
        &mut side,
        &mut reference,
        Change::ShiftSpots,
        plates,
        true,
        &spool,
        &mut || 64,
    );
    let units: Vec<String> = streamed
        .results
        .units
        .iter()
        .map(|u| {
            format!(
                "{}: diff {} shift {} real {}",
                String::from_utf8_lossy(&u.name),
                u.diff,
                u.shift,
                u.real
            )
        })
        .collect();
    eprintln!(
        "C10 {}x{}: stream {:.1} s, spool {} B, peak held {} B, {}",
        streamed.results.width,
        streamed.results.height,
        start.elapsed().as_secs_f64(),
        streamed.spool_bytes,
        streamed.peak_held,
        units.join("; ")
    );
    assert!(
        streamed
            .results
            .units
            .iter()
            .any(|u| u.shift > 0 && u.real > 0)
    );
    assert_eq!(fs::read_dir(&spool).map_or(0, |d| d.count()), 0);
}
