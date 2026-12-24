//! The comparison of `tests/gs_bitmap.rs`, also run over private samples.

use std::fs;
use std::path::Path;

use crate::common::{FontSpec, first_font, open, pdf};
use gsref::inputs::{Resolved, Row, Store};
use gsref::{Cache, Device, Recipe, Samples, reference};
use ifpdf_font::{Fonts, GlyphImage, Library, Limits};

pub const GS: &str = "/opt/homebrew/bin/gs";

pub const SIZES: [u32; 5] = [6, 9, 12, 24, 72];

pub const PPIS: [u32; 3] = [72, 300, 600];

/// A glyph on the page: the code and the origin in points.
pub struct Placed {
    pub code: u32,
    pub size: u32,
    pub x: u32,
    pub y: u32,
}

/// The page: a line per point size, glyphs with a step that is a multiple of 36 pt; `keep` selects
/// (size, code) — glyphs above the §6.2 threshold do not go into the step 2 comparison.
pub fn layout(
    codes: &[u32],
    cid: bool,
    keep: &dyn Fn(u32, u32) -> bool,
) -> (String, Vec<Placed>, u32, u32) {
    let mut content = String::from("0 0 0 1 k\n");
    let mut placed = Vec::new();
    let mut y = 36;
    let mut width = 0;
    for size in SIZES {
        let step = 36 * size.div_ceil(36).max(1);
        let mut x = 36;
        content.push_str(&format!("BT /F1 {size} Tf\n"));
        for &code in codes {
            if !keep(size, code) {
                x += step;
                continue;
            }
            let hex = if cid {
                format!("{code:04x}")
            } else {
                format!("{code:02x}")
            };
            content.push_str(&format!("1 0 0 1 {x} {y} Tm <{hex}> Tj\n"));
            placed.push(Placed { code, size, x, y });
            x += step;
        }
        content.push_str("ET\n");
        width = width.max(x + 36);
        y += 36 * (size * 3 / 2).div_ceil(36).max(1);
    }
    (content, placed, width, y + 36)
}

/// FreeType's 16.16 glyph matrix (§4.2): FontMatrix × fs × diag(1, −1).
pub fn char_tm(matrix: [f64; 6], size: u32) -> [i32; 4] {
    let el = |v: f64| {
        let f = v * 65536.0;
        assert!(
            (f.fract().abs() - 0.5).abs() > 1e-3,
            "input at the rounding boundary: {f}"
        );
        (if f >= 0.0 { f + 0.5 } else { f - 0.5 }).trunc() as i32
    };
    let fs = f64::from(size);
    [
        el(matrix[0] * fs),
        el(matrix[2] * fs),
        el(matrix[1] * fs),
        el(matrix[3] * fs),
    ]
}

/// Our raster of the page: `glyph_at` glyphs at integer origins.
pub fn ours(
    doc: &ifpdf_model::Document,
    placed: &[Placed],
    ppi: u32,
    w: usize,
    h: usize,
    height_pt: u32,
) -> Result<Vec<bool>, String> {
    let font = first_font(doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(doc, &lib, &Limits::default()).unwrap();
    let program = fonts.program(&font).map_err(|e| e.to_string())?;
    let mut out = vec![false; w * h];
    for p in placed {
        let m = char_tm(program.matrix, p.size);
        let ox = (p.x * ppi / 72) as i64;
        let oy = ((height_pt - p.y) * ppi / 72) as i64;
        match fonts
            .glyph_at(&font, p.code, m, ppi)
            .map_err(|e| e.to_string())?
        {
            GlyphImage::Bitmap(b) => {
                for row in 0..b.rows as i64 {
                    for col in 0..b.width as i64 {
                        let byte = b.bits[(row as usize) * b.pitch as usize + (col as usize) / 8];
                        if byte & (0x80 >> (col % 8)) == 0 {
                            continue;
                        }
                        let (px, py) = (ox + i64::from(b.x) + col, oy + i64::from(b.y) + row);
                        if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                            out[py as usize * w + px as usize] = true;
                        }
                    }
                }
            }
            GlyphImage::Empty => {}
            GlyphImage::Outline(_) => {
                return Err(format!("{} pt: контур выше порога §6.2", p.size));
            }
        }
    }
    Ok(out)
}

pub fn input(dir: &Path, name: &str, bytes: &[u8]) -> gsref::Input {
    let source = dir.join(format!("src/{name}.pdf"));
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, bytes).unwrap();
    let store = Store::open(&dir.join("inputs")).unwrap();
    let row = Row {
        line: 1,
        path: source,
        label: Some(name.into()),
        pages: vec![1],
        tags: Vec::new(),
        sha256: None,
    };
    match store.resolve(&row).unwrap() {
        Resolved::Ready(input) => input,
        _ => panic!("the input was not accepted"),
    }
}

/// Comparison of one program at 72, 300, 600 ppi: lines 'ppi, differing, painted, bitmaps, above
/// the threshold, complaint' or 'ppi refusal: …'.
pub fn compare(
    dir: &Path,
    cache: &Cache,
    name: &str,
    spec: &FontSpec,
    codes: &[u32],
    cid: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    for ppi in PPIS {
        // Glyphs above the §6.2 threshold at this resolution are outside step 2.
        let (content, _, width_pt, height_pt) = layout(codes, cid, &|_, _| true);
        let probe = open(&pdf(spec, &content, width_pt, height_pt));
        let font = first_font(&probe);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&probe, &lib, &Limits::default()).unwrap();
        let matrix = match fonts.program(&font) {
            Ok(p) => p.matrix,
            Err(e) => {
                lines.push(format!("{ppi} refusal: {e}"));
                continue;
            }
        };
        let mut outlines = 0;
        let mut keep = std::collections::HashSet::new();
        for size in SIZES {
            for &code in codes {
                match fonts.glyph_at(&font, code, char_tm(matrix, size), ppi) {
                    Ok(GlyphImage::Outline(_)) => outlines += 1,
                    _ => {
                        keep.insert((size, code));
                    }
                }
            }
        }
        let (content, placed, width_pt, height_pt) =
            layout(codes, cid, &|s, c| keep.contains(&(s, c)));
        let bytes = pdf(spec, &content, width_pt, height_pt);
        let doc = open(&bytes);
        let input = input(dir, &format!("{name}-{ppi}"), &bytes);
        let (rendered, complaint) =
            reference(cache, &input, 1, &Recipe::new(Device::Tiffsep, ppi)).unwrap();
        let (w, h) = (rendered.width as usize, rendered.height as usize);
        let black = rendered
            .plates
            .iter()
            .find(|p| p.name == b"Black")
            .expect("Black plate");
        let Samples::U8(gs) = &black.ink else {
            panic!("8 bits")
        };
        lines.push(match ours(&doc, &placed, ppi, w, h, height_pt) {
            Ok(ours) => {
                let diff = gs
                    .iter()
                    .zip(&ours)
                    .filter(|(g, o)| (**g > 127) != **o)
                    .count();
                let inked = gs.iter().filter(|g| **g > 127).count();
                format!(
                    "{ppi}\t{diff}\t{inked}\t{} битмапов, {outlines} выше порога\t{}",
                    placed.len(),
                    if complaint { "gs complaint" } else { "" }
                )
            }
            Err(e) => format!("{ppi} refusal: {e}"),
        });
    }
    lines
}
