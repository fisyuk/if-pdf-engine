//! The stand of `Request::ink_values`, over lists of files: a line is a name, a tab and a path.
//!
//!
//! ```text
//! cargo run --release -p ifpdf --example ink_values -- truth built-in|own <jobs> <list>...
//! cargo run --release -p ifpdf --example ink_values -- price built-in|own <list>...
//! cargo run --release -p ifpdf --example ink_values -- lists <list>...
//! ```
//!
//! `own`: the plates are drawn in the file's own profile, that of the first output intent with
//! one of 4 components, a PDF/X intent before the others; a file without it is left out.
//!
//! `truth` draws every page by `Separate` at 72 ppi. It prints a line `BAD` for an ink that is told
//! empty and has ink on its plate, `LOST` for one that has ink on its plate and is not in `painted`
//! of the page, nor is `All`, `E` for a process ink that is painted and has none (with what is told
//! of it), `MISSING` for a page that is not told, `SKIP` for a file or a page that is not drawn, and
//! last the counts. `painted` compares with the profile of the first PDF/X output intent, else of the first
//! one, so `LOST` is looked for only where that one is drawn in, or where no intent has a profile of 4 components. The
//! exit code is 1 with a line `BAD` or `LOST`.
//!
//! `price` prints for each file the pages, the instructions retired and the CPU microseconds of
//! the call of a viewer (`layer_inks`, `forms`, `forms_hidden`), without `ink_values` and with it,
//! each on a document opened for it, after a call that is not counted.
//!
//! `lists` prints two lines for each file, to compare those of two builds: `LISTS`, the operators of
//! `Interpreter::inks` over the pages, then the notes and the data of a call with `layer_inks`,
//! `forms` (their number in place of the list) and `Screening::Pages`; `VALUES`, the `ink_values` of
//! a call of a viewer in the built-in profile.

mod check;

use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_content::{Interpreter, Options};
use ifpdf_info::{InkValues, Report, Request, Screening, info_request};
use ifpdf_model::{Bytes, Document, Limits};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["truth", profile @ ("built-in" | "own"), jobs, lists @ ..] if !lists.is_empty() => {
            (jobs.parse().map_err(|_| "the number of jobs".to_string()))
                .and_then(|jobs| Ok(truth(&files(lists)?, *profile == "own", jobs)))
        }
        ["price", profile @ ("built-in" | "own"), lists @ ..] if !lists.is_empty() => {
            files(lists).and_then(|files| price(&files, *profile == "own"))
        }
        ["lists", lists @ ..] if !lists.is_empty() => files(lists).and_then(|files| print(&files)),
        _ => Err(
            "truth built-in|own <jobs> <list>..., price built-in|own <list>... or lists <list>..."
                .into(),
        ),
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(text) => {
            eprintln!("{text}");
            ExitCode::from(2)
        }
    }
}

/// The names and the paths of the lists.
fn files(lists: &[&str]) -> Result<Vec<(String, String)>, String> {
    let mut files = Vec::new();
    for list in lists {
        let text = std::fs::read_to_string(list).map_err(|error| format!("{list}: {error}"))?;
        for line in text.lines().filter(|line| !line.is_empty()) {
            let mut parts = line.split('\t');
            let (Some(name), Some(path)) = (parts.next(), parts.next()) else {
                return Err(format!("{list}: a line without a tab"));
            };
            files.push((name.to_string(), path.to_string()));
        }
    }
    Ok(files)
}

fn open(path: &str) -> Result<Document, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    Document::open(Bytes::from(bytes), &Limits::default()).map_err(|error| error.to_string())
}

/// The report of a viewer's call.
fn report(doc: &Document, output: &[u8], values: bool) -> Result<Report, String> {
    let mut request = Request::default();
    request.layer_inks = true;
    request.forms = true;
    request.forms_hidden = true;
    if values {
        request.ink_values = InkValues::Colors;
        request.output_profile = Some(output);
        request.extent = Some(ifpdf_inks::extent);
        request.white = Some(ifpdf_inks::white);
    }
    info_request(doc, &request, &ifpdf_host::Cancel::new()).map_err(|error| error.to_string())
}

/// M2 and the files of M3; false: a line `BAD` or `LOST`.
fn truth(files: &[(String, String)], own: bool, jobs: usize) -> bool {
    let built_in = check::profiles(None);
    let next = AtomicUsize::new(0);
    // Files, pages told, inks told empty, `BAD`, above over an empty plate, `E`, pages missing,
    // `LOST`, painted over an empty plate, files left out of `LOST`.
    let sum = Mutex::new([0usize; 10]);
    std::thread::scope(|scope| {
        for _ in 0..jobs.max(1) {
            scope.spawn(|| {
                while let Some((name, path)) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let (lines, count) = file_truth(name, path, own, &built_in);
                    let mut sum = sum.lock().expect("no panic in a thread");
                    for (sum, count) in sum.iter_mut().zip(count) {
                        *sum += count;
                    }
                    print!("{lines}");
                }
            });
        }
    });
    let sum = *sum.lock().expect("no panic in a thread");
    println!(
        "SUM\tfiles {}\tpages told {}\tplates told empty {}\tBAD {}\tabove over an empty plate {}\tE inks {}\tpages missing {}\tLOST {}\tpainted over an empty plate {}\tfiles without LOST {}",
        sum[0], sum[1], sum[2], sum[3], sum[4], sum[5], sum[6], sum[7], sum[8], sum[9]
    );
    sum[3] + sum[7] == 0
}

fn file_truth(
    name: &str,
    path: &str,
    own: bool,
    built_in: &ifpdf_render::Profiles,
) -> (String, [usize; 10]) {
    let mut lines = String::new();
    let mut count = [0; 10];
    let skip = |what: String| (format!("SKIP\t{name}\t{what}\n"), [0; 10]);
    let doc = match open(path) {
        Ok(doc) => doc,
        Err(error) => return skip(error),
    };
    let found = check::own_profile(&doc);
    let compared = match (&found, own) {
        (None, true) => return (String::new(), count),
        (found, false) => found.is_none(),
        (Some((place, _)), true) => *place == 0,
    };
    let profile = found.filter(|_| own).map(|(_, bytes)| bytes);
    let drawn = check::profiles(profile.as_deref());
    let output = profile.as_deref().unwrap_or(built_in.bytes().output);
    let report = match report(&doc, output, true) {
        Ok(report) => report,
        Err(error) => return skip(error),
    };
    count[0] = 1;
    count[9] = usize::from(!compared);
    for page in 1..=u32::try_from(doc.page_count()).unwrap_or(u32::MAX) {
        let plates = match check::plates(&doc, page, 72, &drawn, 1) {
            Ok(plates) => plates,
            Err(error) => {
                lines.push_str(&format!("SKIP\t{name}\tpage {page}\t{error}\n"));
                continue;
            }
        };
        let Some(inks) = check::told(&report.data, page, &plates) else {
            count[6] += 1;
            lines.push_str(&format!("MISSING\t{name}\t{page}\n"));
            continue;
        };
        count[1] += 1;
        for told in inks {
            count[2] += usize::from(told.empty);
            if told.empty && told.most > 0 {
                count[3] += 1;
                lines.push_str(&format!(
                    "BAD\t{name}\t{page}\t{}\t{}\n",
                    told.ink, told.most
                ));
            }
            if compared && told.lost {
                count[7] += 1;
                lines.push_str(&format!(
                    "LOST\t{name}\t{page}\t{}\t{}\n",
                    told.ink, told.most
                ));
            }
            count[8] += usize::from(told.painted && told.most == 0);
            count[4] += usize::from(told.above && told.most == 0);
            if told.process && told.painted && told.most == 0 {
                count[5] += 1;
                let fact = match (told.above, told.unknown) {
                    (true, _) => "above",
                    (_, true) => "unknown",
                    _ => "zero",
                };
                lines.push_str(&format!("E\t{name}\t{page}\t{}\t{fact}\n", told.ink));
            }
        }
    }
    (lines, count)
}

/// M1, `ink_values` on; one file after another, since the count is of the process.
fn price(files: &[(String, String)], own: bool) -> Result<bool, String> {
    let built_in = check::profiles(None);
    println!("file\tpages\tinstructions\twith\tcpu us\twith");
    for (name, path) in files {
        let Ok(doc) = open(path) else { continue };
        let profile = if own {
            check::own_profile(&doc).map(|(_, bytes)| bytes)
        } else {
            None
        };
        if own && profile.is_none() {
            continue;
        }
        let output = profile.as_deref().unwrap_or(built_in.bytes().output);
        // A document keeps what a call has read of it, so each call gets one of its own.
        let run = |values: bool| -> Result<[u64; 2], String> {
            let doc = open(path)?;
            let before = spent().ok_or("no count of instructions on this system")?;
            report(&doc, output, values)?;
            let after = spent().ok_or("no count of instructions on this system")?;
            Ok([after[0] - before[0], after[1] - before[1]])
        };
        // What a call finds warm in the process goes to neither.
        let warm = run(true);
        match (warm.and_then(|_| run(false)), run(true)) {
            (Ok(off), Ok(on)) => println!(
                "{name}\t{}\t{}\t{}\t{}\t{}",
                doc.page_count(),
                off[0],
                on[0],
                off[1],
                on[1]
            ),
            (off, on) => eprintln!("{name}: {:?}", off.err().or(on.err())),
        }
    }
    Ok(true)
}

/// What a call tells, a file at a time.
fn print(files: &[(String, String)]) -> Result<bool, String> {
    let built_in = check::profiles(None);
    for (name, path) in files {
        match file_lists(path, built_in.bytes().output) {
            Ok([lists, values]) => println!("LISTS\t{name}\t{lists}\nVALUES\t{name}\t{values}"),
            Err(error) => println!("SKIP\t{name}\t{error}"),
        }
    }
    Ok(true)
}

fn file_lists(path: &str, output: &[u8]) -> Result<[String; 2], String> {
    let text = |error: serde_json::Error| error.to_string();
    let doc = open(path)?;
    let interpreter = Interpreter::new(&doc, Options::default())
        .map_err(|error| error.to_string())?
        .value;
    let mut operators = 0;
    for number in 1..=doc.page_count() {
        if let Some(Ok(page)) = doc.page(number) {
            operators += interpreter.inks_measured(&page).1.operators;
        }
    }
    let mut request = Request::default();
    request.layer_inks = true;
    request.forms = true;
    request.screening = Screening::Pages;
    let told = info_request(&doc, &request, &ifpdf_host::Cancel::new())
        .map_err(|error| error.to_string())?;
    let mut data = serde_json::to_value(&told.data).map_err(text)?;
    if let Some(forms) = data.get_mut("forms") {
        *forms = forms.as_array().map(Vec::len).into();
    }
    let values = report(&open(path)?, output, true)?;
    Ok([
        format!("{operators}\t{:?}\t{data}", told.notes),
        serde_json::to_string(&values.data.ink_values).map_err(text)?,
    ])
}

/// The instructions retired and the CPU microseconds of the process.
#[cfg(target_os = "macos")]
fn spent() -> Option<[u64; 2]> {
    // SAFETY: `rusage_info_v4` is plain data; `proc_pid_rusage` fills it.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let pid = libc::c_int::try_from(std::process::id()).ok()?;
    let buffer = std::ptr::from_mut(&mut info).cast::<libc::rusage_info_t>();
    // SAFETY: a valid pointer to a `rusage_info_v4`, the struct of flavor `RUSAGE_INFO_V4`.
    if unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, buffer) } != 0 {
        return None;
    }
    // SAFETY: `rusage` is plain data; `getrusage` fills it.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: a valid pointer to a `rusage`.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
    let micros = |time: libc::timeval| -> Option<u64> {
        Some(u64::try_from(time.tv_sec).ok()? * 1_000_000 + u64::try_from(time.tv_usec).ok()?)
    };
    let cpu = micros(usage.ru_utime)? + micros(usage.ru_stime)?;
    Some([info.ri_instructions, cpu])
}

#[cfg(not(target_os = "macos"))]
fn spent() -> Option<[u64; 2]> {
    None
}
