//! Determinism and the thread-local allocator budget.

use std::thread;

use super::{fixture_files, fnv};
use crate::{ErrorKind, Limits, Options, decode};

fn fixture(name: &str) -> Vec<u8> {
    fixture_files()
        .into_iter()
        .find(|(n, _)| n == name)
        .unwrap()
        .1
}

#[test]
fn twice_and_in_threads_is_identical() {
    let data = fixture("cmyk8_97.jp2");
    let first = decode(&data, &Limits::default(), &Options::default()).unwrap();
    let second = decode(&data, &Limits::default(), &Options::default()).unwrap();
    assert_eq!(first, second);
    let hashes: Vec<u64> = first.planes.iter().map(|p| fnv(p)).collect();
    thread::scope(|s| {
        let handles: Vec<_> = (0..4)
            .map(|_| s.spawn(|| decode(&data, &Limits::default(), &Options::default()).unwrap()))
            .collect();
        for h in handles {
            let d = h.join().unwrap();
            assert_eq!(d.planes.iter().map(|p| fnv(p)).collect::<Vec<_>>(), hashes);
        }
    });
}

#[test]
fn budget_is_per_thread() {
    let data = fixture("gray8_97_0.jp2");
    let need = decode(&data, &Limits::default(), &Options::default())
        .unwrap()
        .peak_memory;
    assert!(need > 0);
    let exact = Limits {
        max_memory: need,
        ..Limits::default()
    };
    let short = Limits {
        max_memory: need - 1,
        ..Limits::default()
    };
    thread::scope(|s| {
        let ok: Vec<_> = (0..4)
            .map(|_| s.spawn(|| decode(&data, &exact, &Options::default())))
            .collect();
        let over = s.spawn(|| decode(&data, &short, &Options::default()));
        for h in ok {
            let d = h.join().unwrap().unwrap();
            assert_eq!(d.peak_memory, need);
        }
        let error = over.join().unwrap().unwrap_err();
        assert_eq!(error.kind, ErrorKind::Limit, "{error}");
        assert!(error.message.contains("codec_memory"), "{error}");
    });
}

#[test]
fn counter_returns_to_zero() {
    let data = fixture("gray8_53.jp2");
    decode(&data, &Limits::default(), &Options::default()).unwrap();
    // The shim session has ended: everything OpenJPEG allocated is freed.
    assert_eq!(crate::ffi::alloc_used(), 0);
    crate::ffi::alloc_session(0);
}
