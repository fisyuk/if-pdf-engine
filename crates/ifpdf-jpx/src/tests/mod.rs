//! Tests of `ifpdf-jpx`. The fixtures are in `tests/fixtures/`; the reference for parsing and
//! decompression is `tests/fixtures/jp2h.tsv` (Homebrew libopenjp2).
//!
//!

mod boxes;
mod component;
mod golden;
mod robust;
mod threads;

use std::fs;
use std::path::{Path, PathBuf};

use crate::{Decoded, Options, decode};

pub(crate) fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The JPX fixture files by name.
pub(crate) fn fixture_files() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(fixtures()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".jp2") || name.ends_with(".j2k") {
            out.push((name, fs::read(&path).unwrap()));
        }
    }
    out.sort();
    out
}

//
pub(crate) fn fnv(plane: &[i32]) -> u64 {
    let mut h: u64 = 1469598103934665603;
    for v in plane {
        for b in v.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(1099511628211);
        }
    }
    h
}

pub(crate) fn fnv_bytes(bytes: &[u8]) -> u64 {
    let mut h: u64 = 1469598103934665603;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}

//
pub(crate) fn describe(name: &str, decoded: &Decoded, color_space: i32, icc: &[u8]) -> String {
    let mut line = format!(
        "{name}\t{color_space}\t{}\t{:016x}\t{}",
        icc.len(),
        fnv_bytes(icc),
        decoded.planes.len()
    );
    for (comp, plane) in decoded.header.components.iter().zip(&decoded.planes) {
        line.push_str(&format!(
            "\t{}:{}:{}:{}:{}:{:016x}",
            comp.precision,
            u8::from(comp.signed),
            u8::from(comp.alpha),
            comp.width,
            comp.height,
            fnv(plane)
        ));
    }
    line
}

pub(crate) fn decode_fixture(data: &[u8], raw_palette: bool) -> Result<Decoded, crate::Error> {
    decode(
        data,
        &crate::Limits::default(),
        &Options {
            raw_palette,
            strict: true,
        },
    )
}

/// An xorshift64 generator with a seed in the test.
pub(crate) struct XorShift(pub u64);

impl XorShift {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}
