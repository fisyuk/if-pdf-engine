//! Build settings against Homebrew: the difference between the generated `ftoption.h` and the keg's
//! `ftoption.h` is exactly the listed options; `ftmodule.h` is a subsequence of the Homebrew list;
//! `ENVIRONMENT_PROPERTIES` and `USE_HARFBUZZ` are not defined in our `ftoption.h`.
//!

use std::fs;

use crate::vendor_check::homebrew_ready;

const OPTIONS: &str = include_str!(concat!(env!("OUT_DIR"), "/cfg/pdfe_ftoption.h"));
const MODULES: &str = include_str!(concat!(env!("OUT_DIR"), "/cfg/pdfe_ftmodule.h"));

/// The options by which our `ftoption.h` differs from Homebrew's.
const DIFFERENT: [&str; 8] = [
    "FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES",
    "FT_CONFIG_OPTION_USE_LZW",
    "FT_CONFIG_OPTION_USE_ZLIB",
    "FT_CONFIG_OPTION_SYSTEM_ZLIB",
    "FT_CONFIG_OPTION_USE_BZIP2",
    "FT_CONFIG_OPTION_USE_PNG",
    "FT_CONFIG_OPTION_USE_BROTLI",
    "FT_CONFIG_OPTION_HVF",
];

const KEG: &str = "/opt/homebrew/opt/freetype/include/freetype2/freetype/config";

/// Options defined by a `#define X` line (without a comment).
fn defined(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let rest = line.trim_start().strip_prefix("#define")?;
            Some(rest.split_whitespace().next()?.to_string())
        })
        .collect()
}

#[test]
fn generated_options_have_no_environment_or_harfbuzz() {
    let names = defined(OPTIONS);
    for name in [
        "FT_CONFIG_OPTION_ENVIRONMENT_PROPERTIES",
        "FT_CONFIG_OPTION_USE_HARFBUZZ",
        "FT_CONFIG_OPTION_USE_HARFBUZZ_DYNAMIC",
        "FT_CONFIG_OPTION_USE_ZLIB",
        "FT_CONFIG_OPTION_USE_LZW",
    ] {
        assert!(!names.iter().any(|n| n == name), "{name} is defined");
    }
    for name in [
        "TT_CONFIG_OPTION_BYTECODE_INTERPRETER",
        "TT_CONFIG_OPTION_SUBPIXEL_HINTING",
        "FT_CONFIG_OPTION_INCREMENTAL",
        "FT_CONFIG_OPTION_INLINE_MULFIX",
    ] {
        assert!(names.iter().any(|n| n == name), "{name} is not defined");
    }
    assert!(OPTIONS.contains("#define TT_CONFIG_OPTION_MAX_RUNNABLE_OPCODES  1000000L"));
}

#[test]
fn options_differ_from_homebrew_only_as_listed() {
    if !homebrew_ready("options_differ_from_homebrew_only_as_listed") {
        return;
    }
    let path = format!("{KEG}/ftoption.h");
    let keg = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let ours: Vec<&str> = OPTIONS.lines().collect();
    let theirs: Vec<&str> = keg.lines().collect();
    assert_eq!(ours.len(), theirs.len(), "number of lines of ftoption.h");
    let mut changed = Vec::new();
    for (a, b) in ours.iter().zip(&theirs) {
        if a != b {
            let name = DIFFERENT
                .iter()
                .find(|n| a.contains(&format!("{n} ")) || a.ends_with(*n))
                .unwrap_or_else(|| panic!("extra difference: `{a}` against `{b}`"));
            assert!(b.contains(name), "`{a}` against `{b}`");
            changed.push(*name);
        }
    }
    changed.sort_unstable();
    let mut want = DIFFERENT.to_vec();
    want.sort_unstable();
    assert_eq!(changed, want);
}

#[test]
fn modules_are_subsequence_of_homebrew() {
    if !homebrew_ready("modules_are_subsequence_of_homebrew") {
        return;
    }
    let path = format!("{KEG}/ftmodule.h");
    let keg = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let take = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.starts_with("FT_USE_MODULE"))
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    };
    let ours = take(MODULES);
    let theirs = take(&keg);
    assert_eq!(ours.len(), 11);
    let mut rest = theirs.iter();
    for module in &ours {
        assert!(
            rest.any(|m| m == module),
            "{module} is not in the Homebrew ftmodule.h or the order differs"
        );
    }
}

/// The Homebrew side's structure mirrors match the bundled headers.
#[cfg(target_os = "macos")]
#[test]
fn homebrew_mirrors_match_vendored_headers() {
    assert_eq!(crate::ffi::homebrew::mirror_layout(), crate::ffi::layout());
}

#[test]
fn long_width() {
    let want = if cfg!(windows) { 32 } else { 64 };
    assert_eq!(crate::long_bits(), want);
}
