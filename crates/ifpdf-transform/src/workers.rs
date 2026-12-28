//! Work in fixed pieces on several threads: the pieces do not depend on the number of threads and
//! their results come back in the order of the pieces, so neither does the output.
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_host::ThreadClass;

/// `work` on every piece of `piece` items out of `count`; the results in the order of the pieces.
/// Each thread has a state of its own from `state`, made on the calling thread, which works too:
/// a thread the system refuses only leaves more pieces to the others.
pub(crate) fn pieces<S: Send, T: Send>(
    threads: usize,
    count: usize,
    piece: usize,
    mut state: impl FnMut() -> S,
    work: impl Fn(&mut S, Range<usize>) -> T + Sync,
) -> Vec<T> {
    let piece = piece.max(1);
    let total = count.div_ceil(piece);
    let workers = threads.min(total).max(1);
    let next = AtomicUsize::new(0);
    let run = |mut state: S| {
        let mut done: Vec<(usize, T)> = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            if at >= total {
                return done;
            }
            let start = at * piece;
            let result = work(&mut state, start..(start + piece).min(count));
            done.push((at, result));
        }
    };
    let class = ThreadClass::current();
    let mut done = std::thread::scope(|scope| {
        let run = &run;
        let mut handles = Vec::with_capacity(workers - 1);
        for _ in 1..workers {
            let own = state();
            let spawned = std::thread::Builder::new().spawn_scoped(scope, move || {
                class.apply();
                run(own)
            });
            match spawned {
                Ok(handle) => handles.push(handle),
                Err(_) => break,
            }
        }
        let mut done = run(state());
        for handle in handles {
            match handle.join() {
                Ok(part) => done.extend(part),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        done
    });
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}
