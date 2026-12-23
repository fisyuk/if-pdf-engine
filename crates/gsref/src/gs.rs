//! Running gs and parsing its output.
//!
//! The environment is empty except `PATH=/usr/bin:/bin` and `TMPDIR`: `GS_OPTIONS`, `GS_LIB`,
//! `GS_FONTPATH`, `GS_DEVICE` change the work of gs (documentation, 'Summary of environment
//! variables'; Z5). stdout and stderr go to files, not to pipes: otherwise output over 64 KB would
//! hang gs. Only the code and the complaint flag are kept from the output: the text may hold
//! `Producer` (Z4).
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::inks;
use crate::{Error, Recipe};

/// Service lines of gs: they say nothing about a file.
///
///
///
/// `libpng warning: keyword truncated`: `png16m` writes the path of `-sOutputICCProfile` as the
/// keyword `iCCP`, libpng cuts it to 79 bytes and warns. The line is about the length of the
/// recipe profile path, not about a file; without it the complaint flag of `png16m` with profiles
/// would depend on the directory (measurement Z4).
pub const SERVICE: [&str; 9] = [
    "Copyright (C)",
    "This software is supplied",
    "see the file COPYING",
    "Processing pages",
    "Page ",
    "Loading ",
    "Querying ",
    "Can't find (or can't open) font",
    "libpng warning: keyword truncated",
];

/// A page beyond the number of pages (Z4): code 0, no files.
const BEYOND: &str = "Requested FirstPage is greater than the number of pages";

/// Limit of gs spot colourants: the rest go to CMYK (Z1, Z3).
const MAX_SPOTS: &str = "Max spot colorants reached";

/// Refusal lines: the page is not drawn or not drawn entirely.
const FAILURES: [&str; 4] = [
    "Error: /",
    "Could not open the file",
    "Page drawing error occurred",
    "Couldn't initialise file",
];

/// What gs said.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Said {
    /// Spot colourant names from `%%SeparationColor` in order.
    pub spots: Vec<Vec<u8>>,
    /// The `%%SeparationColor` numbers (frac 0…32760) in the order of `spots`; for an unreadable
    /// entry — zeros and the flag `bad_colors`.
    pub colors: Vec<[u16; 4]>,
    /// A `%%SeparationColor` number greater than 32 760: the gs output is unreadable
    /// (`gs.unreadable`).
    pub bad_colors: bool,
    /// `Max spot colorants reached`.
    pub max_spots: bool,
    /// Refusal line.
    pub failure: bool,
    /// `Requested FirstPage is greater than the number of pages`.
    pub beyond: bool,
    /// A non-empty line beyond the service ones and `%%SeparationColor`.
    pub complaint: bool,
    /// Lines `Loading font X … from P`: name and path. Only in the memory of the run: they are not
    /// written to the cache.
    pub loaded: Vec<(Vec<u8>, Vec<u8>)>,
    /// Lines `Loading CIDFont X substitute from P`: name and path. Only in the memory of the
    /// run.
    pub cid_loaded: Vec<(Vec<u8>, Vec<u8>)>,
}

/// Parsing the gs output (R5). First the `%%SeparationColor` entries are cut from the output (the
/// name may hold `"` and a line feed, Z1), then each line is searched for refusal substrings —
/// before the service ones are cut off. Other non-empty lines, except service ones, set the
/// complaint flag; messages with the prefix `GPL Ghostscript <version>:` are also a complaint.
///
pub fn parse(stdout: &[u8], stderr: &[u8]) -> Said {
    let mut said = Said::default();
    for stream in [stdout, stderr] {
        for (name, numbers) in inks::separation_records(stream) {
            said.spots.push(name);
            said.colors.push(numbers.unwrap_or_default());
            said.bad_colors |= numbers.is_none();
        }
        let mut rest = Vec::with_capacity(stream.len());
        let mut at = 0;
        for (start, end) in inks::separation_spans(stream) {
            rest.extend_from_slice(stream.get(at..start).unwrap_or_default());
            at = end;
        }
        rest.extend_from_slice(stream.get(at..).unwrap_or_default());
        for line in rest.split(|&b| b == b'\n') {
            if contains(line, MAX_SPOTS.as_bytes()) {
                said.max_spots = true;
            }
            if FAILURES.iter().any(|f| contains(line, f.as_bytes())) {
                said.failure = true;
            }
            if contains(line, BEYOND.as_bytes()) {
                said.beyond = true;
            }
            if let Some(load) = crate::fonts::loading(line) {
                said.loaded.push(load);
            }
            if let Some(load) = crate::fonts::loading_cid(line) {
                said.cid_loaded.push(load);
            }
            if line.trim_ascii().is_empty() || is_service(line) {
                continue;
            }
            said.complaint = true;
        }
    }
    said
}

/// Wait for the process started in `started`, not longer than `timeout`. `None` — timeout: the
/// process is killed.
pub fn wait(
    child: &mut Child,
    started: Instant,
    timeout: Duration,
) -> std::io::Result<Option<ExitStatus>> {
    let mut pause = Duration::from_millis(2);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    }
}

/// Service line: the banner `GPL Ghostscript <version> (` or a prefix from `SERVICE`.
pub fn is_service(line: &[u8]) -> bool {
    if let Some(rest) = line.strip_prefix(b"GPL Ghostscript ") {
        let version = rest.iter().take_while(|&&b| b != b' ').count();
        return rest
            .get(version..)
            .is_some_and(|tail| tail.starts_with(b" ("));
    }
    SERVICE
        .iter()
        .any(|prefix| line.starts_with(prefix.as_bytes()))
}

/// The result 'no reference' by the end of gs and the composition of the output: the code and
/// whether it is stable (cached). `None` — there are files, the caller reads them. An empty output
/// is `gs.nopage` only with the line `Requested FirstPage…`, otherwise `gs.error`.
///
pub fn refusal(exit: Exit, said: &Said, no_files: bool) -> Option<(&'static str, bool)> {
    match exit {
        Exit::Timeout => Some(("gs.timeout", false)),
        Exit::Memory => Some(("gs.memory", false)),
        Exit::Signal => Some(("gs.signal", false)),
        Exit::Code(_) if said.max_spots => Some(("gs.spots", true)),
        Exit::Code(code) if code != 0 => Some(("gs.exit", true)),
        Exit::Code(_) if said.failure => Some(("gs.error", false)),
        Exit::Code(_) if said.bad_colors => Some(("gs.unreadable", false)),
        Exit::Code(_) if no_files && said.beyond => Some(("gs.nopage", true)),
        Exit::Code(_) if no_files => Some(("gs.error", false)),
        Exit::Code(_) => None,
    }
}

fn contains(line: &[u8], needle: &[u8]) -> bool {
    line.windows(needle.len()).any(|w| w == needle)
}

/// How gs ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exit {
    Code(i32),
    Signal,
    Timeout,
    /// Killed by the watchdog: RSS above the budget.
    Memory,
}

/// Result of the run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    pub exit: Exit,
    pub said: Said,
    pub elapsed: Duration,
    /// The largest measured RSS of gs, bytes (`ps` poll; 0 — not measured).
    pub peak: u64,
}

/// The gs watchdog: the RSS budget and the directory of PID files.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Watch {
    /// RSS budget of the gs process, bytes: above it — kill, result `gs.memory`.
    pub memory: u64,
    /// Directory of PID files (`<cache root>/gs-pids`); `None` — no file.
    pub pids: Option<PathBuf>,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            memory: u64::MAX,
            pids: None,
        }
    }
}

/// How the process under the watchdog ended.
pub enum Ended {
    Status(ExitStatus),
    Timeout,
    Memory,
}

/// RSS poll by the watchdog.
const POLL: Duration = Duration::from_millis(250);

/// RSS of the process, bytes (`ps -o rss=`, KiB); `None` — there is no process.
pub fn rss(pid: u32) -> Option<u64> {
    let out = ps(&["-o", "rss=", "-p", &pid.to_string()])?;
    out.trim().parse::<u64>().ok().map(|kib| kib * 1024)
}

/// Start time and name of the process (`ps -o lstart=,comm=`): by them a PID file recognizes its
/// process (a PID number is reused). `None` — there is no process.
pub fn identity(pid: u32) -> Option<String> {
    ps(&["-o", "lstart=,comm=", "-p", &pid.to_string()])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn ps(args: &[&str]) -> Option<String> {
    let out = Command::new("/bin/ps")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Wait for the process not longer than `timeout`, killing it when RSS is greater than `memory` (a
/// `ps` poll once per [`POLL`]). The second is the largest measured RSS.
pub fn wait_watched(
    child: &mut Child,
    started: Instant,
    timeout: Duration,
    memory: u64,
) -> std::io::Result<(Ended, u64)> {
    let mut pause = Duration::from_millis(2);
    let mut peak = 0u64;
    let mut polled = started;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((Ended::Status(status), peak));
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Ok((Ended::Timeout, peak));
        }
        if polled.elapsed() >= POLL || peak == 0 {
            polled = Instant::now();
            let now = rss(child.id()).unwrap_or(0);
            peak = peak.max(now);
            if now > memory {
                let _ = child.kill();
                let _ = child.wait();
                return Ok((Ended::Memory, peak));
            }
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    }
}

/// PID file of a gs process: `<directory>/<stand pid>-<gs pid>.pid` — lines `gs <pid>\t<start time
/// and name>` and `stand <pid>\t<…>`. Deleted when gs has ended.
struct PidFile(Option<PathBuf>);

impl PidFile {
    fn new(dir: Option<&Path>, pid: u32) -> Self {
        let Some(dir) = dir else { return Self(None) };
        let own = std::process::id();
        let (Some(gs), Some(stand)) = (identity(pid), identity(own)) else {
            return Self(None);
        };
        let path = dir.join(format!("{own}-{pid}.pid"));
        let text = format!("gs {pid}\t{gs}\nstand {own}\t{stand}\n");
        match fs::create_dir_all(dir).and_then(|()| fs::write(&path, text)) {
            Ok(()) => Self(Some(path)),
            Err(_) => Self(None),
        }
    }
}

impl Drop for PidFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// Kill the gs processes left from earlier runs (an orphan after the death of a session): by the
/// PID files in `dir`, only if the name and start time of gs match and the stand that wrote the
/// file is no longer the current one (a live stand waits for its own gs itself). The result is
/// the number killed.
pub fn reap(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut killed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "pid") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap_or_default();
        let line = |who: &str| -> Option<(u32, String)> {
            let rest = text.lines().find_map(|l| l.strip_prefix(who))?;
            let (pid, id) = rest.trim_start().split_once('\t')?;
            Some((pid.parse().ok()?, id.to_string()))
        };
        let (Some((gs, gs_ident)), Some((stand, stand_id))) = (line("gs "), line("stand ")) else {
            let _ = fs::remove_file(&path);
            continue;
        };
        if identity(stand).as_deref() == Some(stand_id.as_str()) {
            continue;
        }
        if identity(gs).as_deref() == Some(gs_ident.as_str()) {
            let done = Command::new("/bin/kill")
                .args(["-KILL", &gs.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            killed += usize::from(done);
        }
        let _ = fs::remove_file(&path);
    }
    killed
}

/// Fonts of the gs run: the map file (`-sFONTMAP`) and the TTF of the CID substitution for the twin
/// (`-sCIDFSubstFont`) — paths of the cache copies.
#[derive(Clone, Copy, Debug, Default)]
pub struct FontPaths<'a> {
    pub map: Option<&'a Path>,
    pub cid: Option<&'a Path>,
}

/// Run gs on one page. The output goes to `out/p%d.<ext>`, the logs and `TMPDIR` — to `log/`; this
/// function reads and parses the logs, the caller deletes the `log/` directory.
#[allow(clippy::too_many_arguments)]
pub fn run(
    gs: &Path,
    input: &Path,
    page: u32,
    recipe: &Recipe,
    fonts: FontPaths<'_>,
    out: &Path,
    log: &Path,
    timeout: Duration,
    watch: &Watch,
) -> Result<Run, Error> {
    let io = |what: &str, e: std::io::Error| Error::new("gs", format!("{what}: {e}"));
    let stdout_path = log.join("stdout");
    let stderr_path = log.join("stderr");
    let stdout = File::create(&stdout_path).map_err(|e| io("gs log", e))?;
    let stderr = File::create(&stderr_path).map_err(|e| io("gs log", e))?;
    let output = out.join(format!("p%d.{}", recipe.device.extension()));
    let mut command = Command::new(gs);
    command
        .args(recipe.gs_args())
        .args(fonts.map.map(|map| format!("-sFONTMAP={}", map.display())))
        .args(
            fonts
                .cid
                .map(|cid| format!("-sCIDFSubstFont={}", cid.display())),
        )
        .arg(format!("-dFirstPage={page}"))
        .arg(format!("-dLastPage={page}"))
        .arg(format!("-sOutputFile={}", output.display()))
        .arg(input)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", log)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
    let started = Instant::now();
    let mut child = command
        .spawn()
        .map_err(|e| io(&format!("запуск {}", gs.display()), e))?;
    let pid_file = PidFile::new(watch.pids.as_deref(), child.id());
    let (ended, peak) = wait_watched(&mut child, started, timeout, watch.memory)
        .map_err(|e| io("waiting for gs", e))?;
    drop(pid_file);
    let exit = match ended {
        Ended::Status(status) => status.code().map_or(Exit::Signal, Exit::Code),
        Ended::Timeout => Exit::Timeout,
        Ended::Memory => Exit::Memory,
    };
    let elapsed = started.elapsed();
    let stdout = fs::read(&stdout_path).map_err(|e| io("gs log", e))?;
    let stderr = fs::read(&stderr_path).map_err(|e| io("gs log", e))?;
    Ok(Run {
        exit,
        said: parse(&stdout, &stderr),
        elapsed,
        peak,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_lines_and_complaints() {
        let banner = b"GPL Ghostscript 10.08.0 (2026-09-08)\nCopyright (C) 2026 Artifex Software, Inc.  All rights reserved.\n\
This software is supplied under the GNU AGPLv3 and comes with NO WARRANTY:\nsee the file COPYING for details.\n\
Processing pages 1 through 1.\nPage 1\nLoading font Helv (or substitute) from x\n";
        let clean = parse(
            banner,
            b"%%SeparationColor: \"Die\" 100% ink = 0 1 2 3 CMYK\n",
        );
        assert_eq!(
            clean,
            Said {
                spots: vec![b"Die".to_vec()],
                colors: vec![[0, 1, 2, 3]],
                loaded: vec![(b"Helv".to_vec(), b"x".to_vec())],
                ..Said::default()
            }
        );
        // The repair summary and `warning:` — only the flag.
        let repaired = parse(
            banner,
            b"   **** Error: something repaired\nwarning: ignoring zlib error\n",
        );
        assert!(repaired.complaint && !repaired.failure && !repaired.max_spots);
        // A refusal line with the prefix `GPL Ghostscript <version>:` — a refusal and a complaint.
        let prefixed = parse(
            b"GPL Ghostscript 10.08.0: **** Could not open the file x\n",
            b"",
        );
        assert!(prefixed.failure);
        assert!(prefixed.complaint);
        let message = parse(b"GPL Ghostscript 10.08.0: Some warning\n", b"");
        assert!(message.complaint && !message.failure);
        assert!(is_service(b"GPL Ghostscript 10.08.0 (2026-09-08)"));
        assert!(!is_service(b"GPL Ghostscript 10.08.0: x"));
        assert!(!is_service(b"GPL Ghostscript"));
        let beyond = parse(
            b"",
            b"Requested FirstPage is greater than the number of pages in the file: 2\n",
        );
        assert!(beyond.beyond && beyond.complaint);
        let error = parse(b"", b"Error: /undefined in --runpdf--\n");
        assert!(error.failure && error.complaint);
        let spots = parse(b"", b"   **** Max spot colorants reached.\n");
        assert!(spots.max_spots && spots.complaint);
        // A spot colourant name with a line feed gives no complaint.
        let named = parse(
            b"",
            b"%%SeparationColor: \"a\nb\" 100% ink = 0 0 0 0 CMYK\n",
        );
        assert_eq!(named.spots, [b"a\nb".to_vec()]);
        assert!(!named.complaint);
        // A long profile path in `iCCP` of `png16m` is not a complaint; other libpng lines are.
        assert!(!parse(b"", b"libpng warning: keyword truncated\n").complaint);
        assert!(parse(b"", b"libpng warning: iCCP: known incorrect sRGB profile\n").complaint);
    }

    /// The watchdog: a process above the budget is killed, the peak is measured; the PID file of
    /// an orphan — the process is killed when the name and start time match, and the file of a
    /// live stand is not touched.
    #[test]
    fn watchdog_and_orphans() {
        if !Path::new("/bin/ps").exists() || identity(std::process::id()).is_none() {
            eprintln!("skipped: no /bin/ps");
            return;
        }
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let started = Instant::now();
        let (ended, peak) = wait_watched(&mut child, started, Duration::from_secs(20), 1).unwrap();
        assert!(matches!(ended, Ended::Memory));
        assert!(peak > 1);
        assert!(started.elapsed() < Duration::from_secs(10));

        let dir = std::env::temp_dir().join(format!("gsref-pids-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut orphan = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let own = std::process::id();
        let orphan_pid = orphan.id();
        let gs_ident = identity(orphan_pid).unwrap();
        let stand_id = identity(own).unwrap();
        // A live stand — the file and the process stay.
        let live = dir.join("live.pid");
        let text = |stand: &str| format!("gs {orphan_pid}\t{gs_ident}\nstand {own}\t{stand}\n");
        fs::write(&live, text(&stand_id)).unwrap();
        assert_eq!(reap(&dir), 0);
        assert!(live.exists());
        assert!(orphan.try_wait().unwrap().is_none());
        // Not the same stand (another start time) — the orphan is killed, the file is deleted.
        fs::remove_file(&live).unwrap();
        fs::write(dir.join("dead.pid"), text("Thu Jan  1 00:00:00 1970 stand")).unwrap();
        // The name or time of gs did not match — the process is not touched.
        fs::write(
            dir.join("other.pid"),
            format!("gs {orphan_pid}\tчужой\nstand 1\tнет\n"),
        )
        .unwrap();
        assert_eq!(reap(&dir), 1);
        let status = orphan.wait().unwrap();
        assert!(!status.success());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refusal_codes() {
        let said = Said::default();
        // A `%%SeparationColor` number greater than 32 760 — unreadable, not into the cache.
        //
        let over = parse(
            b"%%SeparationColor: \"Die\" 100% ink = 0 0 40000 0 CMYK\n",
            b"",
        );
        assert!(over.bad_colors);
        assert_eq!(over.spots, [b"Die".to_vec()]);
        assert_eq!(
            refusal(Exit::Code(0), &over, false),
            Some(("gs.unreadable", false))
        );
        let beyond = Said {
            beyond: true,
            ..Said::default()
        };
        assert_eq!(refusal(Exit::Code(0), &said, false), None);
        assert_eq!(
            refusal(Exit::Code(0), &beyond, true),
            Some(("gs.nopage", true))
        );
        // An empty output without a page line — a non-cacheable `gs.error`.
        assert_eq!(
            refusal(Exit::Code(0), &said, true),
            Some(("gs.error", false))
        );
        assert_eq!(refusal(Exit::Code(1), &said, true), Some(("gs.exit", true)));
        assert_eq!(
            refusal(Exit::Timeout, &said, false),
            Some(("gs.timeout", false))
        );
        assert_eq!(
            refusal(Exit::Signal, &said, false),
            Some(("gs.signal", false))
        );
        // Killed by the memory watchdog — not into the cache.
        assert_eq!(
            refusal(Exit::Memory, &said, false),
            Some(("gs.memory", false))
        );
        let spots = Said {
            max_spots: true,
            ..Said::default()
        };
        assert_eq!(
            refusal(Exit::Code(0), &spots, false),
            Some(("gs.spots", true))
        );
        let failure = Said {
            failure: true,
            ..Said::default()
        };
        assert_eq!(
            refusal(Exit::Code(0), &failure, false),
            Some(("gs.error", false))
        );
    }
}
