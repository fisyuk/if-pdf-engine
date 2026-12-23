//! `gsref` — the stand for comparing with Ghostscript; parsing and the run — `gsref::cli`.
//!
//!
//! Exit codes of `run` — by the worst result, checked in order: 1 — there is a 'divergence' or
//! 'side refusal'; otherwise 7 — 'review'; 3 — 'no reference'; 4 — 'not ready'; 5 — 'gs bands'; 9 —
//! 'by decision'; 6 — 'by the standard'; 8 — 'checked against gs bands'; otherwise 0; 2 — the run
//! is impossible. `ref`: 0, 3, 2.
#![deny(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    ExitCode::from(gsref::cli::main(&args, &[]))
}
