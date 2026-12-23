//! Building OpenJPEG 2.5.4 from the `vendor/` slice (the patches applied in advance) and the
//! `csrc/` shim: `shim.c` and the counting allocator `alloc.c` instead of `opj_malloc.c`. Exactly
//! `OPENJPEG_SRCS` without JPIP are compiled; no threads (`MUTEX_stub`), `OPJ_STATIC`, `NDEBUG`
//! (as CMake `Release`), `-O2` in any cargo profile, flags from `RUSTFLAGS` are not inherited.
//!
//!
//! The flags that contract `a·b + c` into an FMA are chosen by target and compiler: the goal is
//! the 9/7 hashes as in Homebrew arm64.
//!

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// The variables through which `cc` or the compiler itself takes flags from the environment.
const FLAG_VARS: [&str; 3] = ["CC", "CFLAGS", "CRATE_CC_NO_DEFAULTS"];
const COMPILER_VARS: [&str; 2] = ["CL", "_CL_"];

/// `OPENJPEG_SRCS` from `src/lib/openjp2/CMakeLists.txt` 2.5.4 (the first `set`) without
/// `opj_malloc.c`: its place is taken by `csrc/alloc.c`.
const SOURCES: [&str; 21] = [
    "thread",
    "bio",
    "cio",
    "dwt",
    "event",
    "ht_dec",
    "image",
    "invert",
    "j2k",
    "jp2",
    "mct",
    "mqc",
    "openjpeg",
    "opj_clock",
    "pi",
    "t1",
    "t2",
    "tcd",
    "tgt",
    "function_list",
    "sparse_array",
];

struct Upstream {
    formula: String,
    version: String,
    revision: String,
    dir: String,
}

fn read_upstream(vendor: &Path) -> Upstream {
    let path = vendor.join("UPSTREAM");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let field = |key: &str| {
        text.lines()
            .map(str::trim)
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(' '))
            .map(|v| v.trim().to_string())
            .unwrap_or_else(|| panic!("{}: missing field `{key}`", path.display()))
    };
    Upstream {
        formula: field("formula"),
        version: field("version"),
        revision: field("revision"),
        dir: field("dir"),
    }
}

/// A warning about flags from the environment: they can change pixels.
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

/// The CMake template: `@VAR@` in `#define` lines is from `vars`; `#cmakedefine X` is `#define X`
/// if X is in `defined`, otherwise `/* #undef X */`; other lines as is.
fn configure(template: &str, vars: &[(&str, &str)], defined: &[&str]) -> String {
    let mut out = String::with_capacity(template.len());
    for line in template.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let ending = &line[body.len()..];
        if let Some(rest) = body.strip_prefix("#cmakedefine ") {
            let var = rest.split_whitespace().next().unwrap_or_default();
            if defined.contains(&var) {
                out.push_str(&format!("#define {var}{ending}"));
            } else {
                out.push_str(&format!("/* #undef {var} */{ending}"));
            }
            continue;
        }
        let mut text = body.to_string();
        if text.starts_with("#define") {
            for (name, value) in vars {
                text = text.replace(&format!("@{name}@"), value);
            }
            assert!(!text.contains('@'), "unfilled substitution: {body:?}");
        }
        out.push_str(&text);
        out.push_str(ending);
    }
    out
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let vendor = root.join("vendor");
    let upstream = read_upstream(&vendor);
    warn_env_flags();

    let src = vendor.join(&upstream.dir).join("src/lib/openjp2");
    let mut build = cc::Build::new();
    let compiler = build.get_compiler();
    let msvc = compiler.is_like_msvc();
    let clang = compiler.is_like_clang();
    let gnu = compiler.is_like_gnu() && !clang;
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("CARGO_CFG_TARGET_ARCH");
    let big_endian = env::var("CARGO_CFG_TARGET_ENDIAN").is_ok_and(|e| e == "big");

    let (major, rest) = upstream.version.split_once('.').expect("version");
    let (minor, build_no) = rest.split_once('.').expect("version");
    let vars = [
        ("OPENJPEG_VERSION_MAJOR", major),
        ("OPENJPEG_VERSION_MINOR", minor),
        ("OPENJPEG_VERSION_BUILD", build_no),
        ("PACKAGE_VERSION", upstream.version.as_str()),
    ];
    let mut defined = Vec::new();
    if big_endian {
        defined.push("OPJ_BIG_ENDIAN");
    }
    let include = out_dir.join("include");
    fs::create_dir_all(&include).expect("OUT_DIR/include");
    for (template, header) in [
        ("opj_config.h.cmake.in", "opj_config.h"),
        ("opj_config_private.h.cmake.in", "opj_config_private.h"),
    ] {
        let path = src.join(template);
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        fs::write(include.join(header), configure(&text, &vars, &defined))
            .unwrap_or_else(|e| panic!("{header}: {e}"));
    }

    // FMA. The flags are a measurement: aarch64 clang = Homebrew (Z1); x86_64 clang with -mfma
    // -ffp-contract=fast = arm64 on 18 of 18 9/7 files.
    let fma: &[&str] = match (arch.as_str(), msvc, clang, gnu) {
        ("aarch64", false, true, _) => &["-ffp-contract=on"],
        ("x86_64", false, true, _) => &["-mfma", "-ffp-contract=fast"],
        ("x86_64", false, false, true) => &["-mfma", "-ffp-contract=fast"],
        ("aarch64", false, false, true) => &["-ffp-contract=fast"],
        ("x86_64", true, _, _) => &["/fp:contract", "/arch:AVX2"],
        _ => &[],
    };
    for flag in fma {
        build.flag(flag);
    }
    println!("cargo:rustc-env=PDFE_JPX_FMA_FLAGS={}", fma.join(" "));
    // The CPU check in `ffi.rs` must know whether AVX2 is needed (MSVC `/arch:AVX2`).
    let avx2 = fma.contains(&"/arch:AVX2");
    println!(
        "cargo:rustc-env=PDFE_JPX_NEEDS_AVX2={}",
        if avx2 { "1" } else { "0" }
    );

    build
        .files(SOURCES.iter().map(|name| src.join(format!("{name}.c"))))
        .file(root.join("csrc/alloc.c"))
        .file(root.join("csrc/shim.c"))
        .include(&include)
        .include(&src)
        .define("OPJ_STATIC", None)
        .define("MUTEX_stub", None)
        .define("NDEBUG", None)
        .opt_level(2)
        .warnings(false)
        .inherit_rustflags(false)
        .compile("pdfe_openjp2");

    println!("cargo:rustc-env=PDFE_JPX_LIBRARY_NAME={}", upstream.formula);
    println!(
        "cargo:rustc-env=PDFE_JPX_LIBRARY_VERSION={}_{}",
        upstream.version, upstream.revision
    );
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=build.rs");
}
