//! A build of LittleCMS 2.19.1 from the slice `vendor/` and the shim `csrc/shim.c`. The settings
//! are as in Homebrew's `./configure`: of the configuration macros only `HAVE_GMTIME_R` (the
//! reference imports `gmtime_r`; on MSVC `HAVE_GMTIME_S` instead of it), the GPL-3 plugins are not
//! in the slice. `-O2` in any cargo profile: at `-O0` the double functions of lcms2 diverge. The
//! precision flags (`-ffp-contract`, `-ffast-math`, `-march`, `-mfma`, `/fp:*`, `/arch:*`) are not
//! passed, the flags from `RUSTFLAGS` are not inherited.
//!

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// The variables through which `cc` or the compiler itself takes flags from the environment.
const FLAG_VARS: [&str; 3] = ["CC", "CFLAGS", "CRATE_CC_NO_DEFAULTS"];
const COMPILER_VARS: [&str; 2] = ["CL", "_CL_"];

struct Upstream {
    formula: String,
    version: String,
    dir: String,
    patches: usize,
}

fn read_upstream(vendor: &Path) -> Upstream {
    let path = vendor.join("UPSTREAM");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut formula = None;
    let mut version = None;
    let mut dir = None;
    let mut patches = 0;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once(' ') {
            Some(("formula", v)) => formula = Some(v.trim().to_string()),
            Some(("version", v)) => version = Some(v.trim().to_string()),
            Some(("dir", v)) => dir = Some(v.trim().to_string()),
            Some(("patch", _)) => patches += 1,
            _ => {}
        }
    }
    let need = |v: Option<String>, key: &str| {
        v.unwrap_or_else(|| panic!("{}: missing field `{key}`", path.display()))
    };
    Upstream {
        formula: need(formula, "formula"),
        version: need(version, "version"),
        dir: need(dir, "dir"),
        patches,
    }
}

/// A warning about flags from the environment: they may change pixels.
fn warn_env_flags() {
    let target = env::var("TARGET").unwrap_or_default();
    let target_us = target.replace(['-', '.'], "_");
    let mut names = Vec::new();
    for var in FLAG_VARS {
        names.push(format!("{var}_{target}"));
        names.push(format!("{var}_{target_us}"));
        names.push(format!("TARGET_{var}"));
        names.push(format!("HOST_{var}"));
        names.push(var.to_string());
    }
    names.extend(COMPILER_VARS.iter().map(|v| v.to_string()));
    for name in names {
        println!("cargo:rerun-if-env-changed={name}");
        if env::var_os(&name).is_some() {
            println!(
                "cargo:warning=variable {name} is set: flags from the environment may change pixels against the reference"
            );
        }
    }
}

fn c_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "c"))
        .collect();
    files.sort();
    files
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let vendor = root.join("vendor");
    let upstream = read_upstream(&vendor);
    // The patch mechanism is written together with the first patch.
    assert!(
        upstream.patches == 0,
        "vendor/UPSTREAM has patches, but build.rs does not apply them yet"
    );
    warn_env_flags();

    let lib = vendor.join(&upstream.dir);
    // Thread-safe time for `_cmsGetTime` (cmsplugin.c): without the macro lcms2 calls `gmtime`
    // under a shared mutex.
    let gmtime = if env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc") {
        "HAVE_GMTIME_S"
    } else {
        "HAVE_GMTIME_R"
    };
    cc::Build::new()
        .files(c_files(&lib.join("src")))
        .define(gmtime, "1")
        .file(root.join("csrc/shim.c"))
        .include(lib.join("include"))
        .include(lib.join("src"))
        .opt_level(2)
        .warnings(false)
        .inherit_rustflags(false)
        .compile("pdfe_lcms2");

    println!("cargo:rustc-env=PDFE_ICC_LIBRARY_NAME={}", upstream.formula);
    println!(
        "cargo:rustc-env=PDFE_ICC_LIBRARY_VERSION={}",
        upstream.version
    );
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=build.rs");
}
