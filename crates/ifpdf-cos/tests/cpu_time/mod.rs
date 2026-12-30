//! CPU time of the calling thread for the linearity tests of several crates: work of
//! size N and 2N compared by the time the test's own thread spent on the processor, not
//! by the wall clock, so other processes that load the machine do not enter the
//! measurement. The engine calls measured with it run on the calling thread.
//!
//! Included by `#[path]` from the tests of `ifpdf-color`, `ifpdf-content`, `ifpdf-cos`,
//! `ifpdf-flatten`, `ifpdf-geometry`, `ifpdf-image`, `ifpdf-info`, `ifpdf-inks`,
//! `ifpdf-pdfa`, `ifpdf-pdfx` and `ifpdf-render`, and from the unit tests of `ifpdf`
//! (`src/gs/pdfmark.rs`), `ifpdf-cos`, `ifpdf-freetype`, `ifpdf-info` and `ifpdf-raster`;
//! each of them has `libc` (Unix) and `windows-sys` (Windows) as dev-dependencies.
//!
//! - Linux, macOS: `clock_gettime(CLOCK_THREAD_CPUTIME_ID)`, the CPU-time clock of the
//!   calling thread (POSIX:
//!   <https://pubs.opengroup.org/onlinepubs/9799919799/functions/clock_getres.html>;
//!   Linux: <https://man7.org/linux/man-pages/man2/clock_gettime.2.html>; on macOS the
//!   constant is in `libc` for Apple targets).
//!
//! - Windows: `QueryThreadCycleTime` of the current thread, the CPU clock cycles charged to
//!   it in user and kernel mode
//!   (<https://learn.microsoft.com/en-us/windows/win32/api/realtimeapiset/nf-realtimeapiset-querythreadcycletime>).
//!   `GetThreadTimes`, used before, advanced in steps of 15.625 ms on the CI machine (every
//!   sample of the bundle 25 run was a multiple of it), so a short sample read 0.
//!   Microsoft warns that the cycle rate may follow the CPU frequency on some processors;
//!   cycles become a [`Duration`] by one calibration per process ([`now`]): a ratio of two
//!   samples does not depend on it, an absolute limit (`ifpdf-content/tests/cmap_bombs.rs`)
//!   holds only as well as the rate is constant.
//!
//! A sample that is a ratio's denominator comes from [`per_run`]: the run repeats until the
//! thread has spent at least [`FLOOR`] in it, so a clock that advances in coarse steps
//! cannot read 0 and turn the ratio infinite.
//!
//! A ratio or a bound is taken on the least of [`ROUNDS`] samples per size ([`least`]), not
//! on one sample: under the load of a shared machine (another CI run, a full run) single
//! samples of this clock still moved far (`catalog_index_is_built_once`: the difference of
//! two samples 1.28 s on Linux CI); the least sample of several is the one load disturbed
//! least.
//!
//!
//! A ratio bound is asserted by [`assert_ratio_below`]: even the least of [`ROUNDS`] samples
//! per size moved under the load of four CI runs on one node (Linux CI, `ifpdf-pdfx`
//! `escaped_names_in_one_object_are_linear`: 93.3 ms and 255.4 ms, ratio 2.74 against the
//! bound 2.5; on the Mac at most 2.16 in debug under 36 copies). A ratio at or above its
//! bound is measured again, up to [`TRIES`] pairs, and passes on the first below: a stretch
//! of load passes, a defect that changes the growth fails on every try (a scan of the held
//! names: 3.47 to 4.04 on each of three tries).
//!
#![allow(dead_code)]

use std::time::Duration;

/// Least CPU time the runs of one [`per_run`] sample add up to, so the sample is never 0.
/// On a clock that advances in coarse steps the mean is unbiased, but its error grows with
/// the number of runs: each run's reading is rounded on its own.
pub const FLOOR: Duration = Duration::from_millis(100);

/// Most runs [`per_run`] makes before it calls the sample too short.
const MAX_RUNS: u32 = 1_000;

//
pub const ROUNDS: u32 = 5;

/// Most [`least`] pairs [`assert_ratio_below`] measures for one ratio. Only a ratio at or
/// above its bound on every try costs them all, as a scan does: the test is red after three
/// full measurements.
pub const TRIES: u32 = 3;

/// The least of `rounds` samples of each of `N` measurements. The measurements take turns
/// (the first sample of each, then the second of each, ...), so a stretch of load falls on all
/// of them alike; `sample(index)` takes one sample of measurement `index`.
pub fn least<const N: usize>(
    rounds: u32,
    mut sample: impl FnMut(usize) -> Duration,
) -> [Duration; N] {
    assert!(rounds >= 1, "no samples");
    let mut least = [Duration::MAX; N];
    for _ in 0..rounds {
        for (index, best) in least.iter_mut().enumerate() {
            *best = (*best).min(sample(index));
        }
    }
    least
}

/// Asserts that the ratio of measurement 1 to measurement 0 of `sample` (each the [`least`]
/// of [`ROUNDS`] samples) is below `bound`. A ratio at or above the bound is measured again,
/// a fresh [`least`] pair each time, at most [`TRIES`] times in all, and the first ratio below
/// the bound passes; when none is below, the test fails with every try. Each try is printed as
/// `<sizes[0]>: <least>, <sizes[1]>: <least>, ratio <ratio>`. `sizes` only label the output.
pub fn assert_ratio_below(
    sizes: [usize; 2],
    bound: f64,
    mut sample: impl FnMut(usize) -> Duration,
) {
    let mut tries = Vec::new();
    for _ in 0..TRIES {
        let [first, second] = least(ROUNDS, &mut sample);
        let ratio = second.as_secs_f64() / first.as_secs_f64();
        let line = format!(
            "{}: {first:?}, {}: {second:?}, ratio {ratio:.2}",
            sizes[0], sizes[1]
        );
        println!("{line}");
        if ratio < bound {
            return;
        }
        tries.push(line);
    }
    panic!(
        "ratio at or above {bound} in all {TRIES} tries: {}",
        tries.join("; ")
    );
}

/// CPU time the calling thread has used so far, user and system together.
#[cfg(unix)]
pub fn now() -> Duration {
    let mut spec = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `spec` is a valid place for the result; the clock id is a constant of `libc`.
    let code = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut spec) };
    assert_eq!(code, 0, "clock_gettime(CLOCK_THREAD_CPUTIME_ID) failed");
    let seconds = u64::try_from(spec.tv_sec).expect("non-negative seconds");
    let nanos = u32::try_from(spec.tv_nsec).expect("nanoseconds below 10^9");
    Duration::new(seconds, nanos)
}

/// CPU time the calling thread has used so far, user and kernel together: its cycles at the
/// rate [`cycles_per_second`] measured once per process.
#[cfg(windows)]
pub fn now() -> Duration {
    // The rate first: the calibration spins, and its time must not enter a sample.
    let rate = cycles_per_second();
    let nanos = u128::from(cycles()) * 1_000_000_000 / u128::from(rate);
    Duration::from_nanos(u64::try_from(nanos).expect("thread CPU time fits in u64 ns"))
}

/// CPU clock cycles charged to the calling thread so far.
#[cfg(windows)]
fn cycles() -> u64 {
    use windows_sys::Win32::System::Threading::GetCurrentThread;
    use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;
    let mut cycles = 0u64;
    // SAFETY: the pseudo handle of the current thread and a valid place for the result.
    let ok = unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    assert_ne!(ok, 0, "QueryThreadCycleTime failed");
    cycles
}

/// Cycles of [`cycles`] per second, measured once per process: three spins of 20 ms of
/// `Instant` (`QueryPerformanceCounter` on Windows,
/// <https://doc.rust-lang.org/std/time/struct.Instant.html#underlying-system-calls>); the
/// highest rate wins, because a spin preempted by another thread gets fewer cycles, never
/// more.
#[cfg(windows)]
fn cycles_per_second() -> u64 {
    use std::time::Instant;
    static RATE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *RATE.get_or_init(|| {
        let spin = || {
            let wall = Instant::now();
            let start = cycles();
            while wall.elapsed() < Duration::from_millis(20) {}
            let spun = cycles() - start;
            let rate = u128::from(spun) * 1_000_000_000 / wall.elapsed().as_nanos();
            u64::try_from(rate).expect("cycle rate fits in u64")
        };
        let rate = (0..3).map(|_| spin()).max().unwrap_or(0);
        assert!(rate > 0, "QueryThreadCycleTime does not advance");
        rate
    })
}

/// CPU time of the calling thread spent in `run`, and the result of `run`.
pub fn spent<T>(run: impl FnOnce() -> T) -> (Duration, T) {
    let start = now();
    let result = run();
    (now().saturating_sub(start), result)
}

/// CPU time of one run, for a ratio's denominator or numerator, and the result of the last
/// run. Each run gets a fresh input from `prepare`, outside the measurement; the runs repeat
/// until their CPU time adds up to [`FLOOR`], and the mean is returned, so it is never 0.
/// A clock that does not reach the floor in [`MAX_RUNS`] runs fails the test: a sample that
/// short is a failed measurement, not a fast one.
pub fn per_run<S, T>(mut prepare: impl FnMut() -> S, mut run: impl FnMut(S) -> T) -> (Duration, T) {
    let (mut total, mut runs) = (Duration::ZERO, 0u32);
    loop {
        let input = prepare();
        let (time, result) = spent(|| run(input));
        total += time;
        runs += 1;
        if total >= FLOOR {
            return (total / runs, result);
        }
        assert!(
            runs < MAX_RUNS,
            "sample too short: {runs} runs took {total:?} of thread CPU time, below the floor \
             {FLOOR:?}"
        );
    }
}
