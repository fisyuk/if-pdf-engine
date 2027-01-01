//! The write window of `PageWriter`.

use super::*;

/// A window without an upper bound (the library's `threads` is unbounded): no strip waits, however
/// many strips are written — without overflow of the sum. A finite window — exactly the strip
/// beyond the window waits.
#[test]
fn unbounded_window_never_waits() {
    // The task number is less than the number of strips, that is, less than `usize::MAX`.
    let tasks = [0, 1, 8, 1000, usize::MAX / 2, usize::MAX - 1];
    for written in [0, 1, 7, usize::MAX / 2, usize::MAX - 1] {
        for task in tasks.into_iter().filter(|&task| task >= written) {
            assert!(!waits(task, written, usize::MAX), "{task} {written}");
        }
    }
    assert!(!waits(10, 3, 8));
    assert!(waits(11, 3, 8));
}

/// A plate PNG with a profile and no `iCCP` name is a usage error that names the missing
/// name, not a keyword error; with the name it starts.
#[test]
fn plate_png_profile_needs_a_name() {
    let plates = vec![PlateSpec {
        bits: Bits::Eight,
        equivalent: None,
    }];
    let icc: Arc<[u8]> = Arc::from(&b"profile"[..]);
    let file = || {
        FileSpec::new(
            FileContent::Plate(0),
            FileFormat::Png,
            std::io::Cursor::new(Vec::new()),
        )
        .with_icc(icc.clone())
    };
    match PageWriter::new(4, 4, 72, plates.clone(), vec![file()], 1, u64::MAX) {
        Err(Error::Usage(text)) => assert!(text.contains("with_icc_name"), "{text}"),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("a profile without a name was accepted"),
    }
    let named = file().with_icc_name(Arc::from(&b"Plate"[..]));
    assert!(PageWriter::new(4, 4, 72, plates, vec![named], 1, u64::MAX).is_ok());
}

/// The result of `f` within `seconds`, else a test failure (a copy of the helper of
/// `tests/stream.rs`): a hung pool is a red test, not an endless run.
fn within<T: Send + 'static>(seconds: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(std::time::Duration::from_secs(seconds)) {
        Ok(value) => value,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            panic!("hung: no result within {seconds} s")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            panic!("a panic instead of a result")
        }
    }
}

/// How strip `task` of the chunk test behaves.
#[derive(Clone, Copy)]
enum Fault {
    /// Every strip succeeds.
    None,
    Fails(usize),
    Panics(usize),
}

/// The `write` calls of a run: (task, bytes) in their order.
type Calls = Vec<(usize, Vec<u8>)>;

/// `run` over strip tasks of raw sizes `raw` in chunks of `chunk` bytes at `threads`: the
/// `write` calls (task, bytes) in their order and the result. The strips of chunk 0 sleep
/// a few milliseconds, so the writer is already waiting when that chunk is stored.
fn chunked(
    threads: usize,
    chunk: usize,
    raw: Vec<usize>,
    fault: Fault,
) -> (Calls, Result<(), Error>) {
    within(60, move || {
        let first = chunk_edges(&raw, chunk).get(1).copied().unwrap_or(0);
        let strip = |task: usize, _: &mut Option<Lzw>, _: &mut Vec<u8>| {
            if task < first {
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            match fault {
                Fault::Fails(at) if at == task => {
                    return Err(Error::Codec(format!("strip {task} fails")));
                }
                Fault::Panics(at) if at == task => panic!("test probe: strip {task} panics"),
                _ => {}
            }
            let size = raw.get(task).copied().unwrap_or(0);
            Ok((0..size).map(|i| (task * 31 + i) as u8).collect())
        };
        let serial = |_: usize, _: &mut Vec<u8>| Ok(());
        let mut calls = Vec::new();
        let write = |task: usize, bytes: Vec<u8>| {
            calls.push((task, bytes));
            Ok(())
        };
        let result = run(threads, chunk, &raw, 0, strip, serial, write);
        (calls, result)
    })
}

/// Raw sizes 10..=14 of 40 strip tasks from a fixed-seed xorshift generator.
fn uneven_raw(seed: u64) -> Vec<usize> {
    let mut state = seed;
    (0..40)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            10 + (state % 5) as usize
        })
        .collect()
}

/// A pool task is a chunk of strips, for chunks of 1, 2 and 3 strips and for a chunk size
/// whose edges fall at uneven places. A strip that fails or panics gives the same error
/// at 1 and 4 threads (`Error::Codec` for the panic), after the same `write` calls,
/// exactly the strips before it in task order. Catches a strip lost, doubled or reordered
/// at a chunk edge before the error, an error reported after later strips were written, a
/// chunk loop without the strip's panic guard and a missed wake-up of the writer (a hang,
/// red by `within`). Without a fault, chunk 1 gives 40 chunks, above the window of `2 ×
/// (threads + 1)` = 10 chunks at 4 threads: every strip is written once, in task order,
/// the same at 1 and 4 threads, which catches a missed wake-up of a worker waiting for
/// room (a hang, red by `within`). Whole-call order at 4 threads against 1 is also the
/// existing `page_writer_is_the_single_file_writers_8` (`tests/stream.rs`): its uncut
/// page is 1 627 576 raw TIFF bytes in one call, so it already crosses a 1 MiB chunk
/// edge.
#[test]
fn chunk_errors_follow_the_strips_of_one_thread() {
    let seed = 0x5187_u64;
    let raw = uneven_raw(seed);
    // Sizes 10..=14: chunk 1 closes after every strip, 20 after two, 30 after three; 37
    // closes after three or four strips.
    for (chunk, strips) in [(1, Some(1)), (20, Some(2)), (30, Some(3)), (37, None)] {
        let edges = chunk_edges(&raw, chunk);
        if let Some(strips) = strips {
            let mut full = edges.windows(2).take(edges.len().saturating_sub(2));
            assert!(full.all(|w| w[1] - w[0] == strips), "seed {seed:#x}");
        }
        // The second strip of chunk 3 fails or panics: at chunks 30 and 37 later strips of
        // its chunk follow it, at 20 it ends its chunk, at 1 it is chunk 4 on its own.
        let at = edges.get(3).copied().unwrap_or(0) + 1;
        for fault in [Fault::Fails(at), Fault::Panics(at)] {
            let (one, err) = chunked(1, chunk, raw.clone(), fault);
            let (four, err4) = chunked(4, chunk, raw.clone(), fault);
            assert!(
                matches!(err, Err(Error::Codec(_))),
                "seed {seed:#x}: {err:?}"
            );
            assert_eq!(err4, err, "seed {seed:#x}, chunk {chunk}");
            let before: Vec<usize> = one.iter().map(|(task, _)| *task).collect();
            assert_eq!(before, (0..at).collect::<Vec<_>>(), "seed {seed:#x}");
            assert!(
                four == one,
                "seed {seed:#x}, chunk {chunk}: 4 threads differ"
            );
        }
    }
    // Without a fault: 40 chunks of one strip, more than the window at 4 threads.
    let chunk = 1;
    assert!(
        chunk_edges(&raw, chunk).len() > 2 * (4 + 1) + 1,
        "seed {seed:#x}"
    );
    let (one, ok) = chunked(1, chunk, raw.clone(), Fault::None);
    let (four, ok4) = chunked(4, chunk, raw.clone(), Fault::None);
    assert!(ok.is_ok() && ok4.is_ok(), "seed {seed:#x}: {ok:?}, {ok4:?}");
    let tasks: Vec<usize> = one.iter().map(|(task, _)| *task).collect();
    assert_eq!(tasks, (0..raw.len()).collect::<Vec<_>>(), "seed {seed:#x}");
    assert!(
        four == one,
        "seed {seed:#x}: 4 threads differ without a fault"
    );
}

/// No strip of a 1-bit file is longer than the bound the page reserve counts it by: runs of one
/// pixel, the same moved by one to three pixels from row to row, byte runs of 1, 2 and 2 with
/// different neighbours (PackBits gives 6 bytes for these 5) and noise, in the six compressions.
///
#[test]
fn onebit_strips_are_within_the_bound() {
    use OneBitCompression as Code;
    const BYTES: usize = 160;
    const ROWS: usize = 48;
    let packed = |on: &dyn Fn(usize, usize) -> bool| -> Vec<u8> {
        let byte = |y: usize, x: usize| (0..8).fold(0, |b, i| b << 1 | u8::from(on(y, x * 8 + i)));
        (0..ROWS)
            .flat_map(|y| (0..BYTES).map(move |x| byte(y, x)))
            .collect()
    };
    let mut state = 0x5429_0004u32;
    let noise: Vec<u8> = (0..BYTES * ROWS)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect();
    let mut patterns = vec![("noise", noise), ("pixels", packed(&|_, x| x % 2 == 0))];
    for step in 1..=3 {
        // Runs of one ink pixel in every four, moved by `step` a row.
        patterns.push(("moved", packed(&|y, x| (x + y * step).is_multiple_of(4))));
        patterns.push(("moved pairs", packed(&|y, x| (x + y * step) % 7 < 3)));
    }
    let runs = |i: usize| [1u8, 2, 2, 3, 3][i % 5] + (i / 5 % 50) as u8 * 4;
    patterns.push(("1, 2, 2", (0..BYTES * ROWS).map(runs).collect()));
    for (name, rows) in &patterns {
        for compression in [
            Code::None,
            Code::PackBits,
            Code::Lzw,
            Code::G3,
            Code::G4,
            Code::Mh,
        ] {
            let len = onebit_strip(compression, 8 * BYTES as u32, rows)
                .unwrap()
                .len();
            let bound = strip_bound(compression, BYTES as u64, ROWS as u64);
            assert!(
                len as u64 <= bound,
                "{name}, {compression:?}: {len}, {bound}"
            );
        }
    }
}

/// 12 plates of a press sheet of 1030 × 790 mm at 2540 ppi, 12.2 GB as 1-bit planes, take a
/// reserve that does not grow with the page.
#[test]
fn bilevel_reserve_is_not_the_page() {
    let file = (FileFormat::Bilevel(OneBitCompression::G4), 12_875);
    let reserve = PageWriter::<std::io::Cursor<Vec<u8>>>::reserve(&[file; 12], 79_000, 18);
    assert!(reserve < 128 << 20, "{reserve}");
}
