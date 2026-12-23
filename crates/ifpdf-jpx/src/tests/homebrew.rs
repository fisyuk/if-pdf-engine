//! Our own build against Homebrew libopenjp2 on this machine.
//!
//!

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{decode_fixture, describe, fixture_files, fixtures};

pub(crate) fn homebrew_ready(test: &str) -> bool {
    if !cfg!(target_os = "macos") {
        eprintln!("{test}: skipped — Homebrew libopenjp2 exists only on macOS");
        return false;
    }
    if std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("{test}: skipped — PDFE_GSREF_SKIP=1");
        return false;
    }
    true
}

/// Build the harness; the result is the path to the program.
pub(crate) fn harness(tag: &str) -> PathBuf {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/tasks/S1-17/method/jpx_ref.c");
    let dir = std::env::temp_dir().join(format!("pdfe-jpx-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("jpx_ref");
    let status = Command::new("cc")
        .args(["-O0", "-I/opt/homebrew/include/openjpeg-2.5"])
        .arg(&source)
        .args(["-L/opt/homebrew/lib", "-lopenjp2", "-o"])
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success(), "build {}", source.display());
    out
}

#[test]
fn fixtures_match_installed_homebrew() {
    if closed_absent("docs/tasks/S1-17/method/jpx_ref.c") {
        return;
    }
    if !homebrew_ready("fixtures_match_installed_homebrew") {
        return;
    }
    let program = harness("fixtures");
    let files = fixture_files();
    for raw in [false, true] {
        let output = Command::new(&program)
            .arg(if raw { "1" } else { "0" })
            .args(files.iter().map(|(name, _)| fixtures().join(name)))
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        for ((name, data), line) in files.iter().zip(text.lines()) {
            let decoded = decode_fixture(data, raw).unwrap();
            let fields: Vec<&str> = line.split('\t').collect();
            let cs: i32 = fields[1].parse().unwrap();
            let ours = describe(name, &decoded, cs, &[]);
            // The ICC profile is compared by boxes.rs; here the components and samples.
            let tail = |s: &str| s.split('\t').skip(4).collect::<Vec<_>>().join("\t");
            assert_eq!(tail(&ours), tail(line), "{name}, raw {raw}");
        }
    }
}

/// Whether the closed directory `path` starts with is absent, as in the public tree; if
/// so, prints the skip line.
fn closed_absent(path: &str) -> bool {
    let dir: String = path.split_inclusive('/').take(2).collect();
    let absent = !Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir)
        .is_dir();
    if absent {
        eprintln!("skipped: {path} is not in this tree");
    }
    absent
}
