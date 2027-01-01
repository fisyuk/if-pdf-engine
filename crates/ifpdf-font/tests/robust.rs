//! Robustness of font programs. Five R15 programs — TrueType, Type 1, CFF, OpenType-CFF, CID-CFF:
//! all prefixes up to 4 KiB and beyond with a step of 509 bytes, 5 000 byte replacements — through
//! `Fonts` up to the glyph raster. Any outcome (`Ok` or a refusal), but without a panic or a
//! process crash.
//!
//!     cargo test --release -p ifpdf-font --features probes --test robust -- --ignored

mod common;

use common::*;
use ifpdf_font::{Fonts, Library, Limits};

/// A program: name, bytes, building a page font and the show.
struct Subject {
    name: &'static str,
    data: Vec<u8>,
    spec: fn(Vec<u8>) -> FontSpec,
    show: &'static str,
}

fn subjects() -> Vec<Subject> {
    const WIN: &str = "/Encoding /WinAnsiEncoding";
    vec![
        Subject {
            name: "TrueType",
            data: fixture("pdfetest-sans.ttf"),
            spec: |d| {
                FontSpec::simple(
                    &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
                    32,
                    Some(Embed::new("FontFile2", "", d)),
                )
            },
            show: "(Hamb)",
        },
        Subject {
            name: "Type 1",
            data: fixture("t1.pfb"),
            spec: |d| {
                FontSpec::simple(
                    &format!("/Subtype /Type1 /BaseFont /PdfeTest {WIN}"),
                    32,
                    Some(Embed::new("FontFile", "", d)),
                )
            },
            show: "(Hamb)",
        },
        Subject {
            name: "CFF",
            data: fixture("cff-nomatrix.cff"),
            spec: |d| {
                FontSpec::simple(
                    &format!("/Subtype /Type1 /BaseFont /PdfeTest {WIN}"),
                    32,
                    Some(Embed::new("FontFile3", "/Subtype /Type1C", d)),
                )
            },
            show: "(Hamb)",
        },
        Subject {
            name: "OpenType-CFF",
            data: fixture("otf-cff.otf"),
            spec: |d| {
                FontSpec::simple(
                    &format!("/Subtype /Type1 /BaseFont /PdfeTest {WIN}"),
                    32,
                    Some(Embed::new("FontFile3", "/Subtype /OpenType", d)),
                )
            },
            show: "(Hamb)",
        },
        Subject {
            name: "CID-CFF",
            data: fixture("cid-fdarray.cff"),
            spec: |d| {
                FontSpec::type0(
                    "PdfeTestCid",
                    "/Subtype /CIDFontType0 /BaseFont /PdfeTestCid \
                     /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>",
                    Some(Embed::new("FontFile3", "/Subtype /CIDFontType0C", d)),
                )
            },
            show: "<002b00440050>",
        },
    ]
}

/// The program `data` through `Fonts`: data, program, the raster of the show's glyphs. The result
/// is the number of rasters without a refusal.
fn exercise(subject: &Subject, data: Vec<u8>) -> usize {
    let bytes = pdf(
        &(subject.spec)(data),
        &format!("BT /F1 12 Tf 10 15 Td {} Tj ET", subject.show),
        200,
        100,
    );
    let doc = open(&bytes);
    let fonts_of_page = page_fonts(&doc);
    let limits = Limits::default();
    let library = Library::new(&limits.freetype).unwrap();
    let Ok(mut fonts) = Fonts::new(&doc, &library, &limits) else {
        return 0;
    };
    let mut drawn = 0;
    for font in &fonts_of_page {
        let _ = fonts.program(font);
        for code in [0x41, 0x48, 0x61, 0x2b, 0x44] {
            let a = fonts.glyph(font, code, [12.0, 0.0, 0.0, 12.0, 10.0, 15.0], 300);
            let b = fonts.glyph(font, code, [0.3, 7.0, -40.0, 0.2, 10.0, 15.0], 72);
            drawn += usize::from(a.is_ok()) + usize::from(b.is_ok());
        }
    }
    drawn
}

/// A deterministic generator (Knuth's LCG).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
}

#[test]
#[ignore]
fn prefixes_and_byte_replacements() {
    let mut rng = Lcg(0x5118_00a9);
    for subject in subjects() {
        let n = subject.data.len();
        // The whole program is drawn: otherwise the check touches nothing.
        assert!(
            exercise(&subject, subject.data.clone()) > 0,
            "{}",
            subject.name
        );
        let mut cuts: Vec<usize> = (0..=n.min(4096)).collect();
        cuts.extend((4096..n).step_by(509));
        for &cut in &cuts {
            let _ = exercise(&subject, subject.data[..cut].to_vec());
        }
        for _ in 0..5_000 {
            let mut data = subject.data.clone();
            let at = (rng.next() as usize) % n;
            data[at] = rng.next() as u8;
            let _ = exercise(&subject, data);
        }
        eprintln!(
            "{}: {} bytes, prefixes {}, replacements 5,000 — no panic",
            subject.name,
            n,
            cuts.len()
        );
    }
}
