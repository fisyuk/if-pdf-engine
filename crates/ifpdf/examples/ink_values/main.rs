//! The stand of `Request::ink_values`, over lists of files: a line is a name, a tab and a path.
//!
//!
//! ```text
//! cargo run --release -p ifpdf --example ink_values -- truth built-in|own <jobs> <list>...
//! cargo run --release -p ifpdf --example ink_values -- price built-in|own <list>...
//! ```
//!
//! `own`: the plates are drawn in the file's own profile, that of the first output intent with
//! one of 4 components; a file without it is left out.
//!
//! `truth` draws every page by `Separate` at 72 ppi. It prints a line `BAD` for an ink that is told
//! empty and has ink on its plate, `E` for a process ink that is painted and has none (with what is
//! told of it), `MISSING` for a page that is not told, `SKIP` for a file or a page that is not
//! drawn, and last the counts. The exit code is 1 with a line `BAD`.
//!
//! `price` prints for each file the pages, the instructions retired and the CPU microseconds of
//! the call of a viewer (`layer_inks`, `forms`, `forms_hidden`), without `ink_values` and with it,
//! each on a document opened for it, after a call that is not counted.

mod check;

use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ifpdf_info::{InkValues, Report, Request, info_request};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Document, Limits, Object, Value};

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
        _ => Err("truth built-in|own <jobs> <list>... or price built-in|own <list>...".into()),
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

/// The profile of 4 components of the first output intent that has one.
fn own_profile(doc: &Document) -> Option<Vec<u8>> {
    let resolved = |object: &Object| -> Option<Object> {
        match object {
            Object::Ref(id) => doc.value(*id).ok()??.object().cloned(),
            object => Some(object.clone()),
        }
    };
    let Object::Array(intents) = resolved(doc.catalog().get(b"OutputIntents")?)? else {
        return None;
    };
    intents.iter().find_map(|intent| {
        let Object::Dict(intent) = resolved(intent)? else {
            return None;
        };
        let Object::Ref(id) = intent.get(b"DestOutputProfile")? else {
            return None;
        };
        let profile: Value = doc.value(*id).ok()??;
        if !matches!(profile.key(b"N")?.object(), Some(Object::Int(4))) {
            return None;
        }
        let mut bytes = Vec::new();
        doc.decode(
            profile.stream()?,
            1 << 20,
            &mut Work::new(64 << 20),
            |part| {
                bytes.extend_from_slice(part);
            },
        )
        .ok()?;
        Some(bytes)
    })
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

/// M2 and the files of M3; false: a line `BAD`.
fn truth(files: &[(String, String)], own: bool, jobs: usize) -> bool {
    let built_in = check::profiles(None);
    let next = AtomicUsize::new(0);
    // Files, pages told, inks told empty, `BAD`, above over an empty plate, `E`, pages missing.
    let sum = Mutex::new([0usize; 7]);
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
        "SUM\tfiles {}\tpages told {}\tplates told empty {}\tBAD {}\tabove over an empty plate {}\tE inks {}\tpages missing {}",
        sum[0], sum[1], sum[2], sum[3], sum[4], sum[5], sum[6]
    );
    sum[3] == 0
}

fn file_truth(
    name: &str,
    path: &str,
    own: bool,
    built_in: &ifpdf_render::Profiles,
) -> (String, [usize; 7]) {
    let mut lines = String::new();
    let mut count = [0; 7];
    let skip = |what: String| (format!("SKIP\t{name}\t{what}\n"), [0; 7]);
    let doc = match open(path) {
        Ok(doc) => doc,
        Err(error) => return skip(error),
    };
    let profile = match own.then(|| own_profile(&doc)) {
        Some(None) => return (String::new(), count),
        Some(Some(bytes)) => Some(bytes),
        None => None,
    };
    let drawn = check::profiles(profile.as_deref());
    let output = profile.as_deref().unwrap_or(built_in.bytes().output);
    let report = match report(&doc, output, true) {
        Ok(report) => report,
        Err(error) => return skip(error),
    };
    count[0] = 1;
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
        let profile = if own { own_profile(&doc) } else { None };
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
