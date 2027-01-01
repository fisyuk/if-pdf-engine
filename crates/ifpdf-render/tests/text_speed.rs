//! Text speed against gs. Two A4 pages: 10 000 TrueType glyphs of different sizes; 5 000 Type 1 and
//! CFF glyphs with rotations: at 300 and 600 ppi, release, the best of three. gs is the reference
//! recipe (`tiffsep`, the profiles `gsref.txt`), one process each. Twice as slow as gs is a
//! failure. Separately: the font load of a page (a page with one glyph of each font) and the share
//! of the bytecode hook (the glyphs of a TrueType page through `Fonts::glyph` with the hook and
//! without).
//!
//!     cargo test --release -p ifpdf-render --features probes --test text_speed -- --ignored --nocapture

mod common;

use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_content::{Flow, Font, Interpreter, Paint, PaintKind, Sink};
use ifpdf_render::{Options, render};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");

fn best(mut f: impl FnMut()) -> Duration {
    (0..3)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .min()
        .unwrap_or_default()
}

fn read(path: &str) -> Vec<u8> {
    std::fs::read(format!("{ROOT}/{path}")).unwrap()
}

/// Parts of a PFB: the open one, the encrypted one, the tail.
fn pfb(data: &[u8]) -> Vec<Vec<u8>> {
    let mut parts = Vec::new();
    let mut at = 0;
    while at + 6 <= data.len() && data[at] == 0x80 && matches!(data[at + 1], 1 | 2) {
        let n = u32::from_le_bytes(data[at + 2..at + 6].try_into().unwrap()) as usize;
        parts.push(data[at + 6..at + 6 + n].to_vec());
        at += 6 + n;
    }
    parts
}

/// A simple font `/F<i>` with the objects `first`, `first + 1`, `first + 2`: dictionary,
/// descriptor, program.
fn font(pdf: &mut Pdf, first: usize, subtype: &str, key: &str, program: Vec<u8>, dict: &str) {
    let widths = vec!["556"; 95].join(" ");
    pdf.objects.push(
        format!(
            "<< /Type /Font /Subtype /{subtype} /BaseFont /PdfeTest /Encoding /WinAnsiEncoding \
             /FirstChar 32 /LastChar 126 /Widths [{widths}] /FontDescriptor {} 0 R >>",
            first + 1
        )
        .into_bytes(),
    );
    pdf.objects.push(
        format!(
            "<< /Type /FontDescriptor /FontName /PdfeTest /Flags 32 /FontBBox [-200 -300 1200 1000] \
             /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /{key} {} 0 R >>",
            first + 2
        )
        .into_bytes(),
    );
    pdf.objects.push(stream(dict, &program));
}

/// A page: `/F0` TrueType (Liberation Sans 2.1.5), `/F1` Type 1 (`t1.pfb`), `/F2` CFF.
fn page(content: String) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 595 842", &content);
    pdf.resources = "/Font << /F0 5 0 R /F1 8 0 R /F2 11 0 R >>".into();
    let ls = read("ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf");
    font(&mut pdf, 5, "TrueType", "FontFile2", ls, "");
    let parts = pfb(&read("ifpdf-font/tests/fixtures/t1.pfb"));
    let lengths = format!(
        "/Length1 {} /Length2 {} /Length3 {}",
        parts[0].len(),
        parts[1].len(),
        parts.get(2).map_or(0, Vec::len)
    );
    font(&mut pdf, 8, "Type1", "FontFile", parts.concat(), &lengths);
    let cff = read("ifpdf-font/tests/fixtures/cff-nomatrix.cff");
    font(&mut pdf, 11, "Type1", "FontFile3", cff, "/Subtype /Type1C");
    pdf.bytes()
}

const TEXT: &str = "Hamburgefonstiv 0123456789 ABCDEFGHIJKLMNOPQRSTUVW";

/// 10 000 TrueType glyphs: 200 rows of 50, sizes 4–23.5 pt.
fn truetype() -> Vec<u8> {
    let mut c = String::from("BT ");
    for line in 0..200u32 {
        let size = 4.0 + f64::from(line % 40) * 0.5;
        let (x, y) = (20 + (line % 3) * 10, 20 + (line * 4) % 800);
        c.push_str(&format!("/F0 {size} Tf 1 0 0 1 {x} {y} Tm ({TEXT}) Tj "));
    }
    c.push_str("ET");
    page(c)
}

/// 5 000 Type 1 and CFF glyphs: 100 rows of 50, sizes 6–25 pt, rotation 3.6° per row.
fn type1_cff() -> Vec<u8> {
    let mut c = String::from("BT ");
    for line in 0..100u32 {
        let size = 6.0 + f64::from(line % 20);
        let (s, k) = (f64::from(line) * 3.6f64.to_radians()).sin_cos();
        let font = 1 + line % 2;
        let (x, y) = (150 + (line * 37) % 300, 150 + (line * 53) % 550);
        c.push_str(&format!(
            "/F{font} {size} Tf {k:.5} {s:.5} {:.5} {k:.5} {x} {y} Tm ({TEXT}) Tj ",
            -s
        ));
    }
    c.push_str("ET");
    page(c)
}

/// A page with one glyph of each font: font loading.
fn one_each() -> Vec<u8> {
    page(
        "BT /F0 12 Tf 50 700 Td (A) Tj /F1 12 Tf 50 0 Td (A) Tj /F2 12 Tf 50 0 Td (A) Tj ET".into(),
    )
}

#[derive(Default)]
struct Shown(Vec<(Arc<Font>, u32, [f32; 6])>);

impl Sink for Shown {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Text { font, glyphs } = &paint.kind {
            for g in glyphs.iter() {
                if let Some(gs) = g.gs {
                    self.0.push((Arc::clone(font), g.code, gs.matrix));
                }
            }
        }
        Flow::Continue
    }
}

/// The page glyphs through `Fonts::glyph` with the bytecode hook and without: the time of each
/// pass.
fn hook_share(bytes: &[u8], ppi: u32) -> (Duration, Duration) {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let mut shown = Shown::default();
    interpreter.run(&page, &mut shown).unwrap();
    let limits = ifpdf_font::Limits::default();
    let pass = |stepping: bool| {
        best(|| {
            let lib = ifpdf_font::Library::with_stepping(&limits.freetype, stepping).unwrap();
            let mut fonts = ifpdf_font::Fonts::new(&doc, &lib, &limits).unwrap();
            for (font, code, matrix) in &shown.0 {
                let _ = fonts.glyph(font, *code, *matrix, ppi);
            }
        })
    };
    (pass(true), pass(false))
}

#[test]
#[ignore]
fn text_against_gs() {
    if !gs_ready("text_against_gs") {
        return;
    }
    let dir = Temp::new("text-speed");
    let mut slow = Vec::new();
    for (name, bytes) in [("truetype", truetype()), ("type1-cff", type1_cff())] {
        let path = dir.0.join(format!("{name}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        for ppi in [300, 600] {
            let mut glyphs = 0;
            let ours = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(ppi)).unwrap();
                glyphs = r.spent.fonts.loads;
            });
            let out = dir.0.join(format!("{name}-{ppi}"));
            std::fs::create_dir_all(&out).unwrap();
            let mut recipe = gsref::Recipe::new(gsref::Device::Tiffsep, ppi);
            recipe.profiles = Some(Set::Gsref.recipe());
            let gs = best(|| {
                let status = Command::new(GS)
                    .args(recipe.gs_args())
                    .args(["-dFirstPage=1", "-dLastPage=1"])
                    .arg(format!("-sOutputFile={}", out.join("p.tif").display()))
                    .arg(&path)
                    .status()
                    .unwrap();
                assert!(status.success());
            });
            let ratio = ours.as_secs_f64() / gs.as_secs_f64();
            eprintln!(
                "{name}, {ppi} ppi: own {:.3} s, gs {:.3} s, ratio {ratio:.2}, glyph requests {glyphs}",
                ours.as_secs_f64(),
                gs.as_secs_f64()
            );
            if ratio >= 2.0 {
                slow.push(format!("{name} {ppi}"));
            }
        }
    }
    let load = one_each();
    let fonts = best(|| {
        let doc = open(&load);
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &Options::new(300)).unwrap();
    });
    let blank = page(String::new());
    let empty = best(|| {
        let doc = open(&blank);
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &Options::new(300)).unwrap();
    });
    eprintln!(
        "loading three fonts of a page (by a glyph of each, 300 ppi): {:.1} ms, an empty page {:.1} ms",
        fonts.as_secs_f64() * 1e3,
        empty.as_secs_f64() * 1e3
    );
    let (with, without) = hook_share(&truetype(), 300);
    eprintln!(
        "10 000 TrueType glyphs through Fonts::glyph, 300 ppi: with the hook {:.1} ms, without {:.1} ms, share of the hook {:.0} %",
        with.as_secs_f64() * 1e3,
        without.as_secs_f64() * 1e3,
        100.0 * (1.0 - without.as_secs_f64() / with.as_secs_f64())
    );
    assert!(
        slow.is_empty(),
        "slower than gs by a factor of two or more: {slow:?}"
    );
}
