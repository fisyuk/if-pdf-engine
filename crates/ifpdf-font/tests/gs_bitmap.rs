//! Comparison of glyph bitmaps with gs: `glyph_at` on an empty plate against the Black plate of
//! `tiffsep` through the `gsref` library, pixel by pixel (threshold 127). The cases —
//! `tests/gs_bitmap.tsv`.
//!
//! `cargo test -p ifpdf-font --features probes --test gs_bitmap -- --ignored --nocapture`; macOS
//! only (the gs reference), `PDFE_GSREF_SKIP=1` — skipped.

mod common;
#[path = "gs_bitmap/shared.rs"]
mod shared;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{Embed, FontSpec, fixture, liberation};
use gsref::{Cache, Options};
use shared::*;

struct Case {
    path: String,
    file: String,
    kind: String,
    text: String,
}

fn cases() -> Vec<Case> {
    let text =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/gs_bitmap.tsv"))
            .unwrap();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            assert_eq!(f.len(), 5, "{l}");
            assert_eq!(f[4], "совпал", "{l}");
            Case {
                path: f[0].into(),
                file: f[1].into(),
                kind: f[2].into(),
                text: f[3].into(),
            }
        })
        .collect()
}

/// CID = GID of Liberation Sans (CID-keyed fixtures, README).
fn cid_of(ch: char) -> u32 {
    let lib = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
    let mut face =
        ifpdf_freetype::Face::new(&lib, Arc::from(liberation("LiberationSans-Regular"))).unwrap();
    face.char_index(ch as u32).unwrap()
}

/// The GID of a character in a TrueType fixture (a CIDFontType2 with `/Identity`: code = GID).
fn gid_of(file: &str, ch: char) -> u32 {
    let lib = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
    let mut face = ifpdf_freetype::Face::new(&lib, Arc::from(fixture(file))).unwrap();
    face.char_index(ch as u32).unwrap()
}

fn spec(case: &Case) -> (FontSpec, bool) {
    let data = fixture(&case.file);
    let win = "/Encoding /WinAnsiEncoding";
    match case.kind.as_str() {
        "tt" => (
            FontSpec::simple(
                &format!("/Subtype /TrueType /BaseFont /PdfeTest {win}"),
                32,
                Some(Embed::new("FontFile2", "", data)),
            ),
            false,
        ),
        "t1" => (
            FontSpec::simple(
                &format!("/Subtype /Type1 /BaseFont /PdfeTest {win}"),
                32,
                Some(Embed::new(
                    "FontFile",
                    "/Length1 0 /Length2 0 /Length3 0",
                    data,
                )),
            ),
            false,
        ),
        "cff" => (
            FontSpec::simple(
                &format!("/Subtype /Type1 /BaseFont /PdfeTest {win}"),
                32,
                Some(Embed::new("FontFile3", "/Subtype /Type1C", data)),
            ),
            false,
        ),
        "otf" => (
            FontSpec::simple(
                &format!("/Subtype /Type1 /BaseFont /PdfeTest {win}"),
                32,
                Some(Embed::new("FontFile3", "/Subtype /OpenType", data)),
            ),
            false,
        ),
        "cid-tt" => (
            FontSpec::type0(
                "PdfeTest",
                "/Subtype /CIDFontType2 /BaseFont /PdfeTest /CIDToGIDMap /Identity",
                Some(Embed::new("FontFile2", "", data)),
            ),
            true,
        ),
        "cid-cff" => (
            FontSpec::type0(
                "PdfeTest",
                "/Subtype /CIDFontType0 /BaseFont /PdfeTest",
                Some(Embed::new("FontFile3", "/Subtype /CIDFontType0C", data)),
            ),
            true,
        ),
        "otf-cid" => (
            FontSpec::type0(
                "PdfeTest",
                "/Subtype /CIDFontType0 /BaseFont /PdfeTest",
                Some(Embed::new("FontFile3", "/Subtype /OpenType", data)),
            ),
            true,
        ),
        other => panic!("kind {other}"),
    }
}

#[test]
#[ignore = "gs reference: cargo test -p ifpdf-font --features probes --test gs_bitmap -- --ignored"]
fn gs_bitmap() {
    if !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1") {
        eprintln!("gs_bitmap: skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdfe-font-gs-bitmap-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let dir = fs::canonicalize(&dir).unwrap();
    let cache = Cache::open(&dir.join("cache"), Path::new(GS), Options::default()).unwrap();
    let mut failed = Vec::new();
    for case in cases() {
        let (spec, cid) = spec(&case);
        let codes: Vec<u32> = case
            .text
            .chars()
            .map(|c| match (cid, case.kind.as_str()) {
                (true, "cid-tt") => gid_of(&case.file, c),
                (true, _) => cid_of(c),
                _ => c as u32,
            })
            .collect();
        for line in compare(&dir, &cache, &case.path, &spec, &codes, cid) {
            eprintln!("{}\t{line}", case.path);
            if !line.starts_with(|c: char| c.is_ascii_digit())
                || line.split('\t').nth(1) != Some("0")
            {
                failed.push(format!("{}: {line}", case.path));
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
    assert!(failed.is_empty(), "did not match: {failed:#?}");
}
