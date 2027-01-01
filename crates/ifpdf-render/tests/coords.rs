//! Large coordinates without gs. One and the same synthetic — fill, clip, stroke, text, image,
//! shading, group — at the page start and shifted by 2¹⁶ and 2²⁰ px (an integer number of pixels;
//! 9216 ppi — 128 px per pt, the page is shift + 16 pt wide). Coordinates exact in f32 at the
//! shifted place (multiples of 1/128 pt) — the windows are byte-for-byte equal; with fractions
//! (`cm` with a fractional shift and scale) — 'edge shift by 1' (the value of a different pixel is
//! in the 3 × 3 window of the other output, and vice versa — the rule of `gsref::arbiter`) and
//! 'smooth shift' (a shading: the value is between the extremes of the 3 × 3 window of the other
//! output, and vice versa), no others; the numbers are in the output. 8 and 16 bit, one band and a
//! random band height. The 'smooth shift' is at most 1 level of 8 bit (257 in 16 bit): the shading
//! colour field is shifted by a fraction of a pixel (the f32 precision of device coordinates at the
//! shifted place). `#[ignore]`: a page 2²⁰ px wide — 1–2 GB of raster.
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --features probes --test coords -- --ignored --nocapture
//! ```

mod common;

use common::*;
use ifpdf_render::{Bits, Options, Samples, render};

const PPI: u32 = 9216;
const PX: u32 = 128;
/// The width and height of the synthetic, pt.
const W: u32 = 16;
const H: u32 = 2;

/// The synthetic in a 16 × 2 pt field; `prefix` — the `cm` before it (the fractional variant).
fn content(shift_pt: u32, prefix: &str) -> String {
    format!(
        "1 0 0 1 {shift_pt} 0 cm {prefix} \
         0.5 0 0 0 k 0.25 0.25 3 1.5 re f \
         q 4 0.25 3 1.5 re W n 0 0.6 0 0 k 3.5 0 4 2 re f Q \
         0 0 0.8 0 K 0.125 w 8.25 0.25 2.5 1.5 re S \
         q 0 0 0 1 k BT /F1 1.5 Tf 11 0.25 Td (A) Tj ET Q \
         q 1.5 0 0 1.5 12.75 0.25 cm /Im Do Q \
         q 14.5 0.25 1 1.5 re W n /Sh sh Q \
         /Fm Do"
    )
}

fn pdf(shift_pt: u32, prefix: &str) -> Vec<u8> {
    let mut pdf = dots_pdf(
        &format!("0 0 {} {H}", shift_pt + W),
        &content(shift_pt, prefix),
    );
    pdf.resources.push_str(
        " /XObject << /Im 7 0 R /Fm 8 0 R >> /Shading << /Sh << /ShadingType 2 /ColorSpace \
         /DeviceCMYK /Coords [14.5 0 15.5 0] /Function << /FunctionType 2 /Domain [0 1] /C0 \
         [0 0 0 0] /C1 [0.9 0.1 0 0.3] /N 1 >> /Extend [true true] >> >>",
    );
    let image: Vec<u8> = (0..4u8 * 3 * 4).map(|k| k.wrapping_mul(37)).collect();
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8",
        &image,
    ));
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 2] /Group << /S /Transparency >> \
         /Resources << /ExtGState << /G << /ca 0.5 /BM /Multiply >> >> >>",
        b"/G gs 0 0 0.5 0.1 k 1 0.5 13 1 re f",
    ));
    pdf.bytes()
}

/// The window `x0..x0 + W·128` of all planes: samples in u16.
fn window(pdf: &[u8], x0: u32, bits: Bits, band_rows: u32) -> (u32, u32, Vec<Vec<u16>>) {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    let mut o = Options::new(PPI);
    o.bits = bits;
    o.band_rows = band_rows;
    o.threads = 4;
    let r = render(&doc, &page, &o).unwrap_or_else(|e| panic!("render: {e}"));
    let (w, h) = (r.plates.width, r.plates.height);
    let ww = W * PX;
    let planes = r
        .plates
        .planes
        .iter()
        .map(|p| {
            let mut out = Vec::with_capacity((ww * h) as usize);
            for y in 0..h {
                let at = (y * w + x0) as usize..(y * w + x0 + ww) as usize;
                match &p.samples {
                    Samples::U8(v) => out.extend(v[at].iter().map(|&s| u16::from(s))),
                    Samples::U16(v) => out.extend_from_slice(&v[at]),
                }
            }
            out
        })
        .collect();
    (ww, h, planes)
}

/// Different pixels of the windows by class: (different ones, 'edge shift by 1' — the value is in
/// the 3 × 3 window of the other output and vice versa, 'smooth shift' — the value lies between the
/// smallest and the largest of the 3 × 3 window of the other output and vice versa: the colour
/// field is shifted by less than a pixel, others, the largest |Δ| of the 'smooth shift').
fn compare(a: &(u32, u32, Vec<Vec<u16>>), b: &(u32, u32, Vec<Vec<u16>>)) -> [u64; 5] {
    assert_eq!((a.0, a.1, a.2.len()), (b.0, b.1, b.2.len()), "window size");
    let (w, h) = (a.0 as i64, a.1 as i64);
    let mut count = [0u64; 5];
    for (pa, pb) in a.2.iter().zip(&b.2) {
        let at = |p: &Vec<u16>, x: i64, y: i64| {
            (x >= 0 && y >= 0 && x < w && y < h).then(|| p[(y * w + x) as usize])
        };
        let window = |p: &Vec<u16>, x: i64, y: i64| -> Vec<u16> {
            (-1..=1)
                .flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
                .filter_map(|(dx, dy)| at(p, x + dx, y + dy))
                .collect()
        };
        for y in 0..h {
            for x in 0..w {
                let (va, vb) = (pa[(y * w + x) as usize], pb[(y * w + x) as usize]);
                if va == vb {
                    continue;
                }
                count[0] += 1;
                let (wa, wb) = (window(pa, x, y), window(pb, x, y));
                let shift = wb.contains(&va) && wa.contains(&vb);
                let between = |w: &[u16], v: u16| {
                    w.iter().min().is_some_and(|&m| m <= v)
                        && w.iter().max().is_some_and(|&m| m >= v)
                };
                if shift {
                    count[1] += 1;
                } else if between(&wb, va) && between(&wa, vb) {
                    count[2] += 1;
                    count[4] = count[4].max(u64::from(va.abs_diff(vb)));
                } else {
                    if count[3] < 12 {
                        eprintln!("    other: x {x}, y {y}: {va} against {vb}");
                    }
                    count[3] += 1;
                }
            }
        }
    }
    count
}

#[test]
#[ignore]
fn far_coordinates_draw_the_same() {
    let seed = std::env::var("S136_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(36u64);
    let random = 1 + (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 57) as u32;
    eprintln!("seed {seed}: random band height {random}");
    for (name, prefix) in [
        ("точные", ""),
        ("дробные", "1.0007 0.0003 -0.0002 0.9993 0.3001 0.1703 cm"),
    ] {
        for bits in [Bits::Eight, Bits::Sixteen] {
            for band_rows in [u32::MAX, random] {
                let origin = window(&pdf(0, prefix), 0, bits, band_rows);
                for shift in [1u32 << 16, 1 << 20] {
                    let far = window(&pdf(shift / PX, prefix), shift, bits, band_rows);
                    let [differ, edge, smooth, other, delta] = compare(&origin, &far);
                    eprintln!(
                        "{name}, {bits:?}, band {band_rows}, shift {shift} px: different {differ}, 'edge shift by 1' {edge}, 'smooth shift' {smooth} (|Δ| up to {delta}), others {other}"
                    );
                    if prefix.is_empty() {
                        assert_eq!(differ, 0, "{name} {bits:?} {band_rows} {shift}");
                    }
                    assert_eq!(other, 0, "{name} {bits:?} {band_rows} {shift}");
                    let level = if bits == Bits::Eight { 1 } else { 257 };
                    assert!(
                        delta <= level,
                        "{name} {bits:?} {band_rows} {shift}: |Δ| {delta}"
                    );
                }
            }
        }
    }
}

/// The plates of a 200 × 200 pt page at 72 ppi: samples in u16.
fn plates_72(content: &str) -> Vec<Vec<u16>> {
    let doc = open(&Pdf::new("0 0 200 200", content).bytes());
    let page = doc.page(1).unwrap().unwrap();
    let r = render(&doc, &page, &Options::new(72)).unwrap_or_else(|e| panic!("render: {e}"));
    r.plates
        .planes
        .iter()
        .map(|p| match &p.samples {
            Samples::U8(v) => v.iter().map(|&s| u16::from(s)).collect(),
            Samples::U16(v) => v.clone(),
        })
        .collect()
}

/// A far `re` is drawn by the geometry of ISO 32000-2 8.5.2.1 (Table 58: `re` is the path `x y m`,
/// `x+w y l`, `x+w y+h l`, `x y+h l`, `h`), and a far stroke as its path: both equal, pixel for
/// pixel, the `m`/`l` path of the same shape and the shape cut at 1000 pt (the page is 200 pt wide,
/// so the cut is beyond it).
///
/// Catches: a `re` of width 1e17 or more drawn 150 to 630 px off its path. The stroke half is a
/// guard only: no defect is known there (`r_s30` equals its twin before and after the fix).
/// A probe (`probes` feature); the unit row of the `re` fix is `ifpdf-raster`
/// `path::tests::far_rect_keeps_its_last_corner`.
#[test]
fn far_rectangles_and_strokes_as_paths() {
    let cut = plates_72("0 1 1 0 k 20 20 m 1000 20 l 1000 80 l 20 80 l h f");
    for e in [17, 20, 30, 38] {
        let w = format!("1{}.0", "0".repeat(e));
        let re = plates_72(&format!("0 1 1 0 k 20 20 {w} 60 re f"));
        let path = plates_72(&format!("0 1 1 0 k 20 20 m {w} 20 l {w} 80 l 20 80 l h f"));
        assert!(re == path, "1e{e}: re ≠ its m/l path");
        assert!(re == cut, "1e{e}: re ≠ the shape cut at 1000");
    }
    let w = format!("1{}.0", "0".repeat(30));
    let far = plates_72(&format!("0 1 1 0 K 4 w 20 50 m {w} 50 l S"));
    let near = plates_72("0 1 1 0 K 4 w 20 50 m 1000 50 l S");
    assert!(far == near, "the stroke to 1e30 ≠ the stroke to 1000");
}
