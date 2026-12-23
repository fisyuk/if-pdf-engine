//! Building FreeType 2.15.0 from the `vendor/` slice and the shim `csrc/shim.c`.
//!
//!
//! `ftoption.h` is generated from the bundled template by the Homebrew edits, except external
//! libraries and modules not included, and by removing `FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES`
//! (gs does not call `FT_Set_Default_Properties`). Each edit finds its line exactly once,
//! otherwise `panic!`. `ftmodule.h` — its own module list in Homebrew order. Both go to
//! `OUT_DIR/cfg` and are substituted through `FT_CONFIG_OPTIONS_H` and `FT_CONFIG_MODULES_H`.
//!
//!
//! `-O2` in any cargo profile, `warnings(false)`, `inherit_rustflags(false)`, no precision flags
//! are passed; set `CC`/`CFLAGS` — a warning.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// The variables through which `cc` or the compiler itself take flags from the environment.
const FLAG_VARS: [&str; 3] = ["CC", "CFLAGS", "CRATE_CC_NO_DEFAULTS"];
const COMPILER_VARS: [&str; 2] = ["CL", "_CL_"];

/// The compiled files of the slice: the base, the needed extensions and modules.
const SOURCES: [&str; 17] = [
    "src/base/ftsystem.c",
    "src/base/ftinit.c",
    "src/base/ftdebug.c",
    "src/base/ftbase.c",
    "src/base/ftbitmap.c",
    "src/base/ftmm.c",
    "src/truetype/truetype.c",
    "src/type1/type1.c",
    "src/cff/cff.c",
    "src/cid/type1cid.c",
    "src/sfnt/sfnt.c",
    "src/autofit/autofit.c",
    "src/pshinter/pshinter.c",
    "src/smooth/smooth.c",
    "src/raster/raster.c",
    "src/psaux/psaux.c",
    "src/psnames/psnames.c",
];

/// Modules in the order of Homebrew's `ftmodule.h`, without formats outside PDF.
const MODULES: [&str; 11] = [
    "FT_Driver_ClassRec, tt_driver_class",
    "FT_Driver_ClassRec, t1_driver_class",
    "FT_Driver_ClassRec, cff_driver_class",
    "FT_Driver_ClassRec, t1cid_driver_class",
    "FT_Module_Class, sfnt_module_class",
    "FT_Module_Class, autofit_module_class",
    "FT_Module_Class, pshinter_module_class",
    "FT_Renderer_Class, ft_smooth_renderer_class",
    "FT_Renderer_Class, ft_raster1_renderer_class",
    "FT_Module_Class, psaux_module_class",
    "FT_Module_Class, psnames_module_class",
];

/// Edits of the `ftoption.h` template: a template line → a result line.
const OPTION_EDITS: [(&str, &str); 5] = [
    // Our own: gs does not call FT_Set_Default_Properties.
    (
        "#define FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES",
        "/* #define FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES */",
    ),
    // The gzip and lzw modules are not in the slice: no external libraries and no formats outside
    // PDF.
    (
        "#define FT_CONFIG_OPTION_USE_LZW",
        "/* #define FT_CONFIG_OPTION_USE_LZW */",
    ),
    (
        "#define FT_CONFIG_OPTION_USE_ZLIB",
        "/* #define FT_CONFIG_OPTION_USE_ZLIB */",
    ),
    // Homebrew edits (`--without-harfbuzz`).
    (
        "/* #define FT_CONFIG_OPTION_USE_HARFBUZZ */",
        "/* #undef FT_CONFIG_OPTION_USE_HARFBUZZ */",
    ),
    (
        "/* #define FT_CONFIG_OPTION_USE_HARFBUZZ_DYNAMIC */",
        "/* #undef FT_CONFIG_OPTION_USE_HARFBUZZ_DYNAMIC */",
    ),
];

struct Upstream {
    version: String,
    dir: String,
    patches: usize,
}

fn read_upstream(vendor: &Path) -> Upstream {
    let path = vendor.join("UPSTREAM");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut version = None;
    let mut dir = None;
    let mut patches = 0;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once(' ') {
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
        version: need(version, "version"),
        dir: need(dir, "dir"),
        patches,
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

/// `ftoption.h` from the template: each edit is exactly one template line.
fn generate_options(template: &str) -> String {
    let mut lines: Vec<String> = template.lines().map(str::to_string).collect();
    for (from, to) in OPTION_EDITS {
        let hits: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.trim_end() == from)
            .map(|(i, _)| i)
            .collect();
        assert!(
            hits.len() == 1,
            "ftoption.h: line `{from}` found {} times, expected one",
            hits.len()
        );
        lines[hits[0]] = to.to_string();
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn generate_modules() -> String {
    let mut out =
        String::from("/* ifpdf-freetype modules in Homebrew order; written by build.rs. */\n");
    for module in MODULES {
        out.push_str(&format!("FT_USE_MODULE( {module} )\n"));
    }
    out
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let vendor = root.join("vendor");
    let upstream = read_upstream(&vendor);
    // The patch mechanism is written together with the first patch.
    assert!(
        upstream.patches == 0,
        "vendor/UPSTREAM has patches, but build.rs does not apply them yet"
    );
    warn_env_flags();

    let lib = vendor.join(&upstream.dir);
    let template_path = lib.join("include/freetype/config/ftoption.h");
    let template = fs::read_to_string(&template_path)
        .unwrap_or_else(|e| panic!("{}: {e}", template_path.display()));
    let cfg = out.join("cfg");
    fs::create_dir_all(&cfg).expect("OUT_DIR/cfg");
    fs::write(cfg.join("pdfe_ftoption.h"), generate_options(&template)).expect("ftoption.h");
    fs::write(cfg.join("pdfe_ftmodule.h"), generate_modules()).expect("ftmodule.h");

    let mut build = cc::Build::new();
    for source in SOURCES {
        build.file(lib.join(source));
    }
    build
        .file(root.join("csrc/shim.c"))
        .define("FT2_BUILD_LIBRARY", None)
        .define("FT_CONFIG_OPTIONS_H", "<pdfe_ftoption.h>")
        .define("FT_CONFIG_MODULES_H", "<pdfe_ftmodule.h>")
        .include(&cfg)
        .include(lib.join("include"))
        // The shim needs the internal `ttinterp.h` (the bytecode hook, R4).
        .include(lib.join("src/truetype"))
        .opt_level(2)
        .warnings(false)
        .inherit_rustflags(false)
        .compile("pdfe_freetype");

    println!("cargo:rustc-env=PDFE_FREETYPE_VERSION={}", upstream.version);
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=build.rs");
}
