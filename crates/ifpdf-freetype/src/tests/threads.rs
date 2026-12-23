//! Threads: a library per thread — the same output as in one thread; there is no global state.
//!

use super::golden::{cases, fonts, run_facade};
use crate::{Library, Limits};

#[test]
fn libraries_in_threads_agree() {
    let fonts = fonts();
    let cases: Vec<_> = cases(&fonts).into_iter().step_by(17).collect();
    let single: Vec<Vec<u8>> = {
        let lib = Library::new(&Limits::default()).unwrap();
        cases
            .iter()
            .map(|c| {
                let font = &fonts[c.font];
                run_facade(&lib, font, c)
            })
            .collect()
    };
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let (fonts, cases) = (&fonts, &cases);
                scope.spawn(move || {
                    let lib = Library::new(&Limits::default()).unwrap();
                    cases
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| i % 8 == t)
                        .map(|(i, c)| {
                            let font = &fonts[c.font];
                            (i, run_facade(&lib, font, c))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            for (i, out) in handle.join().unwrap() {
                assert!(
                    out == single[i],
                    "{}: the thread gave a different output",
                    cases[i].name
                );
            }
        }
    });
}

/// A library can be passed to another thread.
#[test]
fn library_is_send() {
    let lib = Library::new(&Limits::default()).unwrap();
    let memory = std::thread::spawn(move || lib.memory()).join().unwrap();
    assert!(memory > 0);
}
