//! The engine identity of image records outside the process (brief S1-266-P4, D3):
//! `records_identity()` names the engine's sources and its build settings, never the build itself
//! (no time, path, user or embedder input), so two builds of one revision with the same
//! compilers, target and flags share records, and an engine change that touches a hashed file
//! misses them.
//!
//! The identity is SHA-256 of a tag, the source digest and the settings:
//! - the source digest: the packages `ifpdf-render` reaches, itself included, through the non-dev
//!   dependency tables of their manifests, an `ifpdf-` key; each in `../<name>` beside this
//!   package (a workspace, a git checkout, `cargo vendor`), else `../<name>-<version>` (a
//!   registry, the engine's packages sharing one version); per package in name order its digest
//!   (`src/kept_identity.rs`). A package in neither (the verify build of `cargo publish -p`, which
//!   holds the packed crate alone; any layout not foreseen) enters by its name and version, a
//!   tagged digest in place of its files' digest, and its own dependencies are not walked: a
//!   published package's name and version name immutable registry source, and its exact `=`
//!   requirements fix its engine dependencies;
//! - the settings: the target, its features, the optimisation level, debug assertions, the
//!   encoded Rust flags, `$RUSTC -vV`, the C compiler the engine's C code is built with (its
//!   arguments and its version text) and the variables that change its flags.
//!
//! Versions of third-party crates (resolved by the embedder's `Cargo.lock`) are not in it: no
//! build script can read them; the embedder adds them.
//!
//! Writes `OUT_DIR/identity.txt` (the packages, a `fallback` line per package entered by name and
//! version, the file count, the source digest, the settings, this script's time) and passes the
//! identity as `IFPDF_RECORDS_IDENTITY`.
//!
//! One exception: a documentation build on docs.rs (`DOCS_RS` set,
//! <https://docs.rs/about/builds>) never renders, so the identity is 32 zero bytes and no source
//! is read.

#[path = "src/kept_identity.rs"]
mod kept_identity;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use sha2::{Digest as _, Sha256};

const SOURCE_TAG: &[u8] = b"ifpdf-render records source 1";
const IDENTITY_TAG: &[u8] = b"ifpdf-render records identity 1";

/// The variables of the engine's C builds that change their flags (the build scripts of
/// `ifpdf-jpx`, `ifpdf-jpeg`, `ifpdf-icc` and `ifpdf-freetype` warn they change pixels).
const C_VARIABLES: [&str; 3] = ["CRATE_CC_NO_DEFAULTS", "CL", "_CL_"];

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// The output of `program args`, stdout then stderr, or the error's text.
fn run(program: &Path, args: &[&str]) -> String {
    match Command::new(program).args(args).output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            text
        }
        Err(e) => format!("not run: {e}"),
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=DOCS_RS");
    if std::env::var_os("DOCS_RS").is_some() {
        let identity = hex(&[0u8; 32]);
        let out = PathBuf::from(env("OUT_DIR")).join("identity.txt");
        std::fs::write(
            &out,
            format!("docs.rs build: no source read, the identity is fixed\nidentity\t{identity}\n"),
        )
        .unwrap_or_else(|e| panic!("ifpdf-render build: {}: {e}", out.display()));
        println!("cargo:rustc-env=IFPDF_RECORDS_IDENTITY={identity}");
        return;
    }
    let t0 = Instant::now();
    let own = PathBuf::from(env("CARGO_MANIFEST_DIR"));
    let version = env("CARGO_PKG_VERSION");

    // The closure of engine packages, each with its folder, or none (entered by name and version).
    let mut packages: BTreeMap<String, Option<PathBuf>> = BTreeMap::new();
    packages.insert(env("CARGO_PKG_NAME"), Some(own.clone()));
    let mut queue: Vec<PathBuf> = vec![own.clone()];
    while let Some(dir) = queue.pop() {
        let manifest = dir.join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest)
            .unwrap_or_else(|e| panic!("ifpdf-render build: {}: {e}", manifest.display()));
        for name in kept_identity::engine_dependencies(&text) {
            if let std::collections::btree_map::Entry::Vacant(slot) = packages.entry(name) {
                let found = kept_identity::package_folder(&own, slot.key(), &version);
                queue.extend(found.clone());
                slot.insert(found);
            }
        }
    }

    // The source digest.
    let mut source = Sha256::new();
    source.update(SOURCE_TAG);
    let mut report = String::new();
    let mut files = 0usize;
    for (name, dir) in &packages {
        let Some(dir) = dir else {
            let digest = kept_identity::fallback_digest(name, &version);
            kept_identity::text(&mut source, name.as_bytes());
            source.update(digest);
            let _ = writeln!(report, "fallback\t{name}\t{version}\t{}", hex(&digest));
            continue;
        };
        let (digest, count) = kept_identity::package_digest(name, dir)
            .unwrap_or_else(|e| panic!("ifpdf-render build: package {name}: {e}"));
        kept_identity::text(&mut source, name.as_bytes());
        source.update(digest);
        files += count;
        let _ = writeln!(report, "package\t{name}\t{count}\t{}", hex(&digest));
        for entry in kept_identity::top_entries(dir)
            .unwrap_or_else(|e| panic!("ifpdf-render build: package {name}: {e}"))
        {
            println!("cargo:rerun-if-changed={}", entry.display());
        }
    }
    let source: [u8; 32] = source.finalize().into();

    // The settings.
    let mut settings: Vec<(&str, String)> = vec![
        ("TARGET", env("TARGET")),
        ("CARGO_CFG_TARGET_FEATURE", env("CARGO_CFG_TARGET_FEATURE")),
        ("OPT_LEVEL", env("OPT_LEVEL")),
        (
            "CARGO_CFG_DEBUG_ASSERTIONS",
            u8::from(std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some()).to_string(),
        ),
        ("CARGO_ENCODED_RUSTFLAGS", env("CARGO_ENCODED_RUSTFLAGS")),
        ("rustc -vV", run(Path::new(&env("RUSTC")), &["-vV"])),
    ];
    let compiler = cc::Build::new().get_compiler();
    let args: Vec<String> = compiler
        .args()
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    settings.push(("cc args", args.join("\u{1f}")));
    let banner = if compiler.is_like_msvc() {
        run(compiler.path(), &[])
    } else {
        run(compiler.path(), &["--version"])
    };
    settings.push(("cc version", banner));
    for name in C_VARIABLES {
        settings.push((name, env(name)));
    }
    for name in [
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTC",
        "CC",
        "CFLAGS",
        "CRATE_CC_NO_DEFAULTS",
        "CL",
        "_CL_",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }

    let mut identity = Sha256::new();
    identity.update(IDENTITY_TAG);
    identity.update(source);
    for (name, value) in &settings {
        kept_identity::text(&mut identity, name.as_bytes());
        kept_identity::text(&mut identity, value.as_bytes());
    }
    let identity: [u8; 32] = identity.finalize().into();

    let _ = writeln!(report, "packages\t{}", packages.len());
    let _ = writeln!(report, "files\t{files}");
    let _ = writeln!(report, "source\t{}", hex(&source));
    for (name, value) in &settings {
        let _ = writeln!(
            report,
            "setting\t{name}\t{}",
            value.trim().replace('\n', " | ")
        );
    }
    let _ = writeln!(report, "identity\t{}", hex(&identity));
    let _ = writeln!(report, "time_ms\t{}", t0.elapsed().as_millis());
    let out = PathBuf::from(env("OUT_DIR")).join("identity.txt");
    std::fs::write(&out, report)
        .unwrap_or_else(|e| panic!("ifpdf-render build: {}: {e}", out.display()));
    println!("cargo:rustc-env=IFPDF_RECORDS_IDENTITY={}", hex(&identity));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
