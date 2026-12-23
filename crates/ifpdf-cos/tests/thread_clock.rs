//! The thread CPU clock of the linearity tests (`cpu_time`) counts the work of the calling
//! thread only: time asleep or waiting for another thread is not in it.
mod cpu_time;

use std::time::{Duration, Instant};

/// Sleeping 200 ms of wall time adds far less CPU time to the thread than it sleeps.
#[test]
fn sleep_is_not_cpu_time() {
    let wall = Instant::now();
    let (cpu, ()) = cpu_time::spent(|| std::thread::sleep(Duration::from_millis(200)));
    assert!(wall.elapsed() >= Duration::from_millis(200));
    assert!(cpu < Duration::from_millis(50), "{cpu:?}");
}

/// A worker spins until its own clock shows 200 ms; the thread that waits for it gets far
/// less: the clock is per thread, not per process.
#[test]
fn other_thread_work_is_not_counted() {
    let (waiting, worker) = cpu_time::spent(|| {
        std::thread::spawn(|| {
            let wall = Instant::now();
            let (cpu, ()) = cpu_time::spent(|| {
                let start = cpu_time::now();
                while cpu_time::now() - start < Duration::from_millis(200) {
                    assert!(wall.elapsed() < Duration::from_secs(60), "clock stands");
                }
            });
            cpu
        })
        .join()
        .expect("worker")
    });
    assert!(worker >= Duration::from_millis(200), "{worker:?}");
    assert!(waiting < Duration::from_millis(50), "{waiting:?}");
}

/// The clock resolves a millisecond: of five 1 ms spins of wall time, the largest reading is
/// between 0.5 ms and 5 ms. A clock that advances in 15.625 ms steps (`GetThreadTimes` on the
/// Windows CI machine, bundle 25) reads 0 or 15.625 ms; a cycle rate calibrated wrong by more
/// than 2× reads outside the range too.
#[test]
fn clock_resolves_a_millisecond() {
    let readings: Vec<Duration> = (0..5)
        .map(|_| {
            let (cpu, ()) = cpu_time::spent(|| {
                let wall = Instant::now();
                while wall.elapsed() < Duration::from_millis(1) {}
            });
            cpu
        })
        .collect();
    let largest = readings.iter().max().copied().unwrap_or_default();
    assert!(
        (Duration::from_micros(500)..=Duration::from_millis(5)).contains(&largest),
        "{readings:?}"
    );
}
