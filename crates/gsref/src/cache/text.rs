//! Cache of gs runs whose result is text: the exit code and both output streams, for tests
//! that read what gs prints, not what it draws.
//!
//! Layout: `<root>/text/<manifest hash, 12>/<sha256 of the input>/<flags key, 16>/` with
//! `code.txt`, `stdout`, `stderr`. `text` is a name no manifest-hash folder takes. The key is the
//! flags alone: the input and the output file lie in a fresh scratch folder whose name changes
//! every run, so keying them would never hit. A write is atomic, as for the raster entries: the
//! entry is built in `<root>/tmp/<pid>-<counter>/` and moved in by `rename`.
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::Instant;

use sha2::{Digest, Sha256};

use super::{Cache, cache_error, io_error};
use crate::{Error, hex, sha256};

/// The folder of the text runs in the cache root.
const TEXT: &str = "text";

/// A gs run read by its text ([`Cache::text_run`]): the exit code and both streams as gs gave
/// them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextRun {
    /// The exit code; `-1` — gs ended by a signal.
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Cache {
    /// gs with `flags` on `pdf`; the files gs writes (`-sOutputFile=<scratch>/out/<output>`) are
    /// discarded, its text output is returned. gs runs only on a miss of the entry keyed by the
    /// manifest, the input's sha256 and `flags`; with [`Options::rebuild`](super::Options) the
    /// entry is built anew, with `no_cache` gs runs every time and nothing is written. A gs ended
    /// by a signal is returned (`code` -1) and not stored.
    pub fn text_run(&self, pdf: &[u8], flags: &[&str], output: &str) -> Result<TextRun, Error> {
        let dir = self
            .root
            .join(TEXT)
            .join(self.manifest.short())
            .join(hex(&sha256(pdf)))
            .join(flags_key(flags));
        let cached = !self.options.no_cache;
        if cached
            && !self.options.rebuild
            && let Some(run) = read_entry(&dir)
        {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(run);
        }
        let scratch = self.scratch()?;
        let result = self.run_into(&scratch, pdf, flags, output, cached.then_some(&dir));
        let _ = fs::remove_dir_all(&scratch);
        result
    }

    /// The gs run of [`Cache::text_run`] in `scratch`; with `entry` — written there.
    fn run_into(
        &self,
        scratch: &Path,
        pdf: &[u8],
        flags: &[&str],
        output: &str,
        entry: Option<&Path>,
    ) -> Result<TextRun, Error> {
        let input = scratch.join("in.pdf");
        fs::write(&input, pdf).map_err(|e| io_error(&input, e))?;
        let out = scratch.join("out");
        fs::create_dir(&out).map_err(|e| io_error(&out, e))?;
        let started = Instant::now();
        let ran = Command::new(&self.gs)
            .args(flags)
            .arg(format!("-sOutputFile={}", out.join(output).display()))
            .arg(&input)
            .output()
            .map_err(|e| cache_error(format!("{}: {e}", self.gs.display())))?;
        let nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.gs_runs.fetch_add(1, Ordering::Relaxed);
        self.gs_nanos.fetch_add(nanos, Ordering::Relaxed);
        // A gs ended by a signal (no exit code) left cut streams: such a run is returned, never
        // stored, else every later hit would repeat it.
        let signalled = ran.status.code().is_none();
        let run = TextRun {
            code: ran.status.code().unwrap_or(-1),
            stdout: ran.stdout,
            stderr: ran.stderr,
        };
        let Some(dir) = entry.filter(|_| !signalled) else {
            return Ok(run);
        };
        let built = scratch.join("entry");
        fs::create_dir(&built).map_err(|e| io_error(&built, e))?;
        for (name, bytes) in [
            ("code.txt", run.code.to_string().as_bytes()),
            ("stdout", run.stdout.as_slice()),
            ("stderr", run.stderr.as_slice()),
        ] {
            let path = built.join(name);
            fs::write(&path, bytes).map_err(|e| io_error(&path, e))?;
        }
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error(parent, e))?;
        }
        if self.options.rebuild && dir.is_dir() {
            fs::rename(dir, scratch.join("old")).map_err(|e| io_error(dir, e))?;
        }
        match fs::rename(&built, dir) {
            Ok(()) => Ok(run),
            // An existing folder: a parallel run wrote the same entry first.
            Err(_) if dir.is_dir() => Ok(run),
            Err(e) => Err(io_error(dir, e)),
        }
    }
}

/// The key of the flags: the first 8 bytes of sha256 over the flags, each ended by a zero byte.
fn flags_key(flags: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for flag in flags {
        hasher.update(flag.as_bytes());
        hasher.update([0]);
    }
    let digest: Vec<u8> = hasher.finalize().into_iter().take(8).collect();
    hex(&digest)
}

/// A written entry; `None` if it is missing or not whole.
fn read_entry(dir: &Path) -> Option<TextRun> {
    let code = fs::read_to_string(dir.join("code.txt")).ok()?;
    Some(TextRun {
        code: code.trim().parse().ok()?,
        stdout: fs::read(dir.join("stdout")).ok()?,
        stderr: fs::read(dir.join("stderr")).ok()?,
    })
}
