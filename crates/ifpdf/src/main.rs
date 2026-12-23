//! The `ifpdf` binary: passes the gs arguments and environment to [`ifpdf::run`].
//!
//! Rule: the global allocator of this binary is `mimalloc`; library crates and tests keep the
//! system one (not applied yet).
#![deny(unsafe_code)]

use ifpdf::{GsEnv, run_with_signals};

fn main() {
    // The binary file name (`argv[0]`) does not affect behaviour.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // The gs environment is always read.
    let env = GsEnv {
        options: std::env::var("GS_OPTIONS").ok(),
        device: std::env::var("GS_DEVICE").ok(),
    };
    let stdout = std::io::stdout();
    let stderr = std::io::stderr();
    let stdin = std::io::stdin();
    // SIGINT and SIGTERM cancel a raster run.
    let code = run_with_signals(
        &args,
        &env,
        &mut stdin.lock(),
        &mut stdout.lock(),
        &mut stderr.lock(),
    );
    std::process::exit(code);
}
