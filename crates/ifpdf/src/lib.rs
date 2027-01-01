//! The CLI of the engine `ifpdf`: a command line compatible with the Ghostscript
//! (`gs`) command line, and the `info` subcommand.
//!
//! Parse and execution are functions: the tests call [`run`] without a process. The binary only
//! passes the arguments after `argv[0]` and the gs environment; the file name of the binary does
//! not
//! affect the behaviour.
#![deny(unsafe_code)]

use std::ffi::OsString;
use std::io::{Read, Write};

pub mod error;
mod files;
pub mod gs;
mod info;
pub mod pdfwrite;

pub use error::CliError;

// The examples of the embedding guide compile as doctests of this crate; not in the binary.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide/embedding.md")]
pub struct EmbeddingGuide;

/// The binary name; equal to `[[bin]] name` of the manifest (a test).
pub const BIN: &str = "ifpdf";
/// The name in text: the banner, the help.
pub const NAME: &str = "ifPDF Engine";
/// The start of the own keys of the gs mode: `-d<PREFIX>Draft`, `-d<PREFIX>Strict`,
/// `-d<PREFIX>Proof`.
pub const PREFIX: &str = "ifPDF";
/// The gs version from which the tables and measurements were taken; named only in the help.
///
pub const GS_COMPAT: &str = "10.08.0";
/// The own version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The gs environment (`GS_OPTIONS`, `GS_DEVICE`); the binary always reads it.
#[derive(Clone, Debug, Default)]
pub struct GsEnv {
    pub options: Option<String>,
    pub device: Option<String>,
}

/// The banner of `-v` and of the progress lines: the own name and version, without a gs
/// number.
pub fn banner() -> String {
    format!("{NAME} {VERSION}")
}

/// Execute the arguments after `argv[0]`; return the exit code. stdin, stdout and stderr are
/// the caller's streams. There is one entry: no arguments — the help; the first argument `info` —
/// the `info` subcommand; everything else — a gs command line.
pub fn run(
    args: &[OsString],
    env: &GsEnv,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    match args.first() {
        None => {
            let _ = out.write_all(gs::help().as_bytes());
            0
        }
        Some(first) if first == "info" => match strings(&args[1..]) {
            Ok(rest) => info::run(&rest, out, err),
            Err(e) => fail(&e, err),
        },
        Some(_) => gs::run(args, env, stdin, out, err),
    }
}

/// [`run`] for the binary: on Unix a raster run (the devices of `ifpdf_separate` and
/// `ifpdf_preview`) is cancelled by SIGINT or SIGTERM. It then removes its new files, prints
/// nothing of the error, flushes `out` and `err` and ends the process by the same signal, as
/// Ghostscript 10.08 ends. A `pdfwrite` or `txtwrite` run that writes files ends so too from its
/// first new file on; before that file the default action ends it at once. Before the first rename
/// every target is left as it was. Other commands and devices keep the default signal action.
/// [`run`] installs nothing, for in-process callers.
///
pub fn run_with_signals(
    args: &[OsString],
    env: &GsEnv,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let (code, received) = match args.first() {
        Some(first) if first != "info" => gs::run_signals(args, env, stdin, out, err, true),
        _ => (run(args, env, stdin, out, err), None),
    };
    if let Some(signal) = received {
        let _ = out.flush();
        let _ = err.flush();
        ifpdf_host::end_by_signal(signal);
    }
    code
}

/// Arguments are UTF-8; otherwise the `cli.encoding` error.
pub(crate) fn strings(args: &[OsString]) -> Result<Vec<String>, CliError> {
    args.iter()
        .map(|a| {
            a.to_str().map(str::to_owned).ok_or_else(|| {
                CliError::new("cli.encoding", format!("argument is not UTF-8: {a:?}"))
            })
        })
        .collect()
}

/// Error to stderr, code 1.
pub(crate) fn fail(error: &CliError, err: &mut dyn Write) -> i32 {
    let _ = writeln!(err, "{error}");
    1
}
