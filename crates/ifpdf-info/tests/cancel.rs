//! A stoppable `info`: `info_cancellable` polls the cancel flag between pages and inside each
//! page's census, and a flag set when the call returns gives `info.cancelled`.
//!
mod common;

use std::cell::{Cell, RefCell};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{Doc, Page, open, sep, stream};
use ifpdf_content::ColorSpace;
use ifpdf_host::Cancel;
use ifpdf_info::{Error, Limits, info_cancellable};
use ifpdf_model::Document;
use ifpdf_model::filter::Work;

thread_local! {
    /// The flag the hook sets at its first call.
    static FLAG: RefCell<Option<Cancel>> = const { RefCell::new(None) };
    /// The calls of the hook on this thread.
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

/// The test `Equivalent`: counts its calls and sets the thread's flag at the first one.
fn hook(_: &Document, _: &ColorSpace, _: usize, _: &mut Work) -> Option<[f64; 4]> {
    CALLS.with(|calls| calls.set(calls.get() + 1));
    FLAG.with(|flag| {
        if let Some(cancel) = &*flag.borrow() {
            cancel.cancel();
        }
    });
    None
}

/// `info_cancellable` with the hook on a thread of its own: the result and the hook's calls.
fn run_with_hook(bytes: Vec<u8>) -> (Result<(), Error>, usize) {
    std::thread::spawn(move || {
        let cancel = Cancel::new();
        FLAG.with(|flag| *flag.borrow_mut() = Some(cancel.clone()));
        let doc = open(&bytes);
        let result = info_cancellable(&doc, &Limits::default(), Some(hook), &cancel).map(|_| ());
        (result, CALLS.with(Cell::get))
    })
    .join()
    .expect("the test thread")
}

/// A Separation `/S{index}` with a type 2 function whose `/C1` is `c1`, not `common::sep`.
fn separation(index: usize, c1: &str) -> String {
    format!(
        "[/Separation /S{index} /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N 1>>]"
    )
}

/// T1 (a): the hook sets the flag during the only page, after its census; no poll follows it but
/// the rule "cancel wins" at the return.
#[test]
fn cancel_wins_at_the_return() {
    let bytes = Doc::one(
        b"/S cs 1 scn 0 0 10 10 re f",
        &format!("<</ColorSpace <</S {}>>>>", sep("Spot")),
    )
    .bytes();
    let (result, calls) = run_with_hook(bytes);
    assert_eq!(calls, 1, "the hook sets the flag");
    let error = result.expect_err("a cancelled call");
    assert_eq!(error.code(), "info.cancelled");
    assert!(error.to_string().starts_with("info.cancelled: "), "{error}");
    assert!(matches!(error, Error::Cancelled), "{error:?}");
}

/// T1 (b): three pages each first-register a Separation of their own definition; the flag set by
/// the hook on page 1 stops the call at the top of page 2, so the hook is called once.
#[test]
fn page_loop_polls_the_flag() {
    let pages = ["1 0 0 0", "0 1 0 0", "0 0 1 0"]
        .iter()
        .enumerate()
        .map(|(index, c1)| {
            Page::new(
                b"/S cs 1 scn 0 0 10 10 re f",
                &format!("<</ColorSpace <</S {}>>>>", separation(index, c1)),
            )
        })
        .collect();
    let (result, calls) = run_with_hook(Doc::new(pages).bytes());
    assert_eq!(
        result.expect_err("a cancelled call").code(),
        "info.cancelled"
    );
    assert_eq!(calls, 1, "pages 2 and 3 are not read");
}

/// The copies of the content stream of T1 (c).
const COPIES: usize = 2048;

/// T1 (c): one page whose `/Contents` names one stream of 8192 `q Q` pairs 2048 times (2^25
/// counted operators, 64 MiB decoded); the flag is set at 50 ms, and the census stops at its next
/// poll.
#[test]
fn census_polls_the_flag() {
    let mut contents = String::from("[");
    for _ in 0..COPIES {
        contents.push_str("100 0 R ");
    }
    contents.push(']');
    let bytes = Doc::one(b"", "")
        .obj(
            3,
            format!("<</Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents {contents}>>")
                .as_bytes(),
        )
        .obj(100, &stream("", "q Q\n".repeat(8192).as_bytes()))
        .bytes();
    let cancel = Cancel::new();
    let flag = cancel.clone();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let doc = open(&bytes);
        let result = info_cancellable(&doc, &Limits::default(), None, &flag).map(|_| ());
        sender.send(result).ok();
    });
    std::thread::sleep(Duration::from_millis(50));
    cancel.cancel();
    let set = Instant::now();
    let result = receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("the call returns within the 60 s watchdog");
    let latency = set.elapsed();
    assert_eq!(
        result.expect_err("a cancelled call").code(),
        "info.cancelled"
    );
    assert!(
        latency < Duration::from_secs(5),
        "{latency:?} from the flag"
    );
}

/// The time from the flag to the return of `info_cancellable` on `bytes`, the flag set at
/// `flag`, and the code of the result.
fn flag_to_return(bytes: &[u8], flag: Duration) -> (Duration, String) {
    let bytes = bytes.to_vec();
    let cancel = Cancel::new();
    let shared = cancel.clone();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let doc = open(&bytes);
        let result = info_cancellable(&doc, &Limits::default(), None, &shared);
        let code = match result {
            Ok(_) => "ok".to_string(),
            Err(error) => error.code().to_string(),
        };
        sender.send(code).ok();
    });
    std::thread::sleep(flag);
    cancel.cancel();
    let set = Instant::now();
    let code = receiver
        .recv_timeout(Duration::from_secs(600))
        .expect("the call returns");
    (set.elapsed(), code)
}

/// The peak resident memory of the process in MiB (`getrusage`: bytes on macOS, KiB elsewhere).
#[cfg(unix)]
#[allow(unsafe_code)]
fn peak_mib() -> u64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `getrusage` fills the structure it is given; it was zeroed, so it is initialised
    // whatever the call returns.
    let usage = unsafe {
        libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr());
        usage.assume_init()
    };
    let peak = u64::try_from(usage.ru_maxrss).unwrap_or(0);
    if cfg!(target_os = "macos") {
        peak >> 20
    } else {
        peak >> 10
    }
}

#[cfg(not(unix))]
fn peak_mib() -> u64 {
    0
}

/// The time from the flag to the return where only the polls of the profile reads stop the call,
/// the census apart, and the 240-profile page with no flag.
///
#[test]
#[ignore = "a release measurement"]
fn latency() {
    let profile = stream(
        "/N 3 /Filter /FlateDecode",
        &ifpdf_cos::testing::zlib(&vec![0u8; 64 << 20]),
    );
    let mut content = String::new();
    let mut spaces = String::new();
    for index in 0..240 {
        content.push_str(&format!("/C{index} cs 1 0 0 sc 0 0 1 1 re f\n"));
        spaces.push_str(&format!("/C{index} [/ICCBased {} 0 R] ", 100 + index));
    }
    let mut drawing = Doc::one(content.as_bytes(), &format!("<</ColorSpace <<{spaces}>>>>"));
    for index in 0..240 {
        drawing = drawing.obj(100 + index, &profile);
    }
    let drawing = drawing.bytes();
    let mut list = String::new();
    for index in 0..16 {
        list.push_str(&format!(
            "<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X{index}) /DestOutputProfile {} 0 R>> ",
            100 + index
        ));
    }
    let mut intents =
        Doc::one(b"0 0 1 1 re f", "<<>>").catalog(&format!(" /OutputIntents [{list}]"));
    for index in 0..16 {
        intents = intents.obj(100 + index, &profile);
    }
    let intents = intents.bytes();
    println!(
        "files: {} and {} bytes; peak before the runs {} MiB",
        drawing.len(),
        intents.len(),
        peak_mib()
    );
    let started = Instant::now();
    let report = ifpdf_info::info(&open(&drawing), &Limits::default()).expect("info");
    let limit = report
        .notes
        .iter()
        .filter(|note| note.code == "info.limit")
        .count();
    println!(
        "240 profiles, no flag: {:?}, {} profiles entries, {} info.limit notes, peak {} MiB",
        started.elapsed(),
        report.data.profiles.len(),
        limit,
        peak_mib()
    );
    let census = Limits {
        ceiling: ifpdf_info::Work {
            decoded: 1,
            ..ifpdf_info::Work::default()
        },
        ..Limits::default()
    };
    let started = Instant::now();
    let report = ifpdf_info::info(&open(&drawing), &census).expect("info");
    println!(
        "the census apart (`ceiling.decoded` 1): {:?}, {} profiles entries",
        started.elapsed(),
        report.data.profiles.len()
    );
    println!("| Case | Flag | Poll | From the flag to the return | Code | Bound |");
    println!("|---|---|---|---|---|---|");
    let mut over = Vec::new();
    for (case, bytes, flag, poll) in [
        (
            "240 profiles of drawing",
            &drawing,
            Duration::from_secs(1),
            "profile of drawing",
        ),
        (
            "16 output intents",
            &intents,
            Duration::from_millis(50),
            "intents",
        ),
    ] {
        let (latency, code) = flag_to_return(bytes, flag);
        println!("| {case} | {flag:?} | {poll} | {latency:?} | `{code}` | 0.5 s |");
        if latency > Duration::from_millis(500) || code != "info.cancelled" {
            over.push(case);
        }
    }
    assert!(over.is_empty(), "over the 0.5 s bound: {over:?}");
}
