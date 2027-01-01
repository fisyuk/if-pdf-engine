//! Simple antialiasing (R6) — the k × ppi raster and averaging of k × k blocks.
//!
//! - `block_average`: known values, raster edges, the grid shift d, k = 1, 2, 4.
//! - The choice of k under limits: the estimate before allocation, the census of spot inks,
//!   `Error::Limit` in the middle of a run, k = 1 with `render.aa`.
//! - A transparent background at k > 1: the colour is the composite over the painted subpixels
//!   (S2).
//! - The family **SG** (`sg_cases`) at 72 and 150 ppi: `sg_hashes` — everywhere, without gs: our
//!   own antialiased composite against `tests/aa.tsv`, the colour of the transparent background at
//!   α = 255 is the colour on paper; `sg_with_gs` — on macOS: the exact check (our composite and
//!   alpha = the same path from the `tiffsep` plates at k × ppi, 'matched'; the pixels those plates
//!   hold in part, [`without_cut`], are out of it and of the file) and the class
//!   'antialiasing edge' against `tiffsep` and `png16m -dOverprint=/simulate` with
//!   `-dGraphicsAlphaBits=4 -dTextAlphaBits=4`: for vector cases — no 'real' ones, for the rest — a
//!   count with a reason (R6). In `png16m` our real pixel is accepted if in the same place a real
//!   one is also in gs against itself (M2); a sign test — by count (M1). References — with the map
//!   of non-embedded fonts of the engine. Regenerating the file — only from the gs references:
//!   `PDFE_RENDER_REGEN=1`.
//!
//! Catches: an anti-aliased composite ≠ the block average of the own `tiffsep` plates at k × ppi,
//! or edge pixels gs does not have (SG); axes: 72 and 150 ppi — the block grid at k × ppi.
//!

#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex, OnceLock};

use common::*;
use ifpdf_model::Name;
use ifpdf_plates::{Equivalent, composite_row8};
use ifpdf_preview::{
    NO_AA, Preview, PreviewOptions, block_average, compose, preview, preview_max_k,
    srgb_from_composite,
};
use ifpdf_render::{Bits, Error, Limits, Plane, Plates, Samples};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/aa.tsv");
const HINT: &str =
    "regenerate — PDFE_RENDER_REGEN=1 cargo test --release -p ifpdf-preview --test aa sg_with_gs";
const FULL: u16 = 32760;
const PPIS: [u32; 2] = [72, 150];

// ---------- block_average ----------

/// v = ⌊(Σ + k²/2) / k²⌋ on known blocks; k = 1 — the identity.
#[test]
fn block_average_known() {
    // 4 × 2, k = 2 → 2 × 1: Σ = 2 → 1 (⌊4/4⌋), Σ = 1 → 0, Σ = 6 → 2, Σ = 1020 → 255.
    let plane = [1, 1, 255, 255, 0, 0, 255, 255];
    assert_eq!(block_average(&plane, 4, 2, 2, 2, 1), [1, 255]);
    let plane = [1, 0, 3, 3, 0, 0, 0, 0];
    assert_eq!(block_average(&plane, 4, 2, 2, 2, 1), [0, 2]);
    // k = 4: Σ = 8 → 1, Σ = 7 → 0, Σ = 24 → 2 (⌊32/16⌋), Σ = 23 → 1.
    let mut plane = [0u8; 16];
    plane[0] = 8;
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [1]);
    plane[0] = 7;
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [0]);
    plane[0] = 24;
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [2]);
    plane[0] = 23;
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [1]);
    // k = 4, 12 subpixels of 16 are painted: ⌊(12·255 + 8) / 16⌋ = 191.
    let mut plane = [255u8; 16];
    plane[..4].fill(0);
    assert_eq!(block_average(&plane, 4, 4, 4, 1, 1), [191]);
    // k = 1 — the identity.
    let plane: Vec<u8> = (0..12).map(|v| v * 20).collect();
    assert_eq!(block_average(&plane, 4, 3, 1, 4, 3), plane);
}

/// The grid shift d = h − k·out_h: row i takes rows k·i + d … k·i + d + k − 1, outside the raster —
/// paper.
#[test]
fn block_average_shift() {
    // A 4 × h raster: a row is four equal samples; k = 4, output 1 × 2.
    let rows = |values: &[u8]| -> Vec<u8> { values.iter().flat_map(|&v| [v; 4]).collect() };
    let h = |values: &[u8]| values.len() as u32;
    // d = 1: row 0 of the raster drops out.
    let v = [255, 0, 0, 0, 0, 16, 16, 16, 16];
    assert_eq!(block_average(&rows(&v), 4, h(&v), 4, 1, 2), [0, 16]);
    // d = 2: rows 2…5 and 6…9.
    let v = [255, 255, 40, 40, 40, 40, 80, 80, 80, 80];
    assert_eq!(block_average(&rows(&v), 4, h(&v), 4, 1, 2), [40, 80]);
    // d = −1: output row 0 is paper, 0, 1, 2: ⌊(12·255 + 8) / 16⌋ = 191; row 1 — 3…6.
    let v = [255, 255, 255, 20, 20, 20, 20];
    assert_eq!(block_average(&rows(&v), 4, h(&v), 4, 1, 2), [191, 20]);
    // d = −2: paper, paper, 0, 1: ⌊(8·255 + 8) / 16⌋ = 128.
    let v = [255, 255, 60, 60, 60, 60];
    assert_eq!(block_average(&rows(&v), 4, h(&v), 4, 1, 2), [128, 60]);
    // k = 2, d = 1: rows 1, 2 and 3, 4.
    let v = [255, 10, 10, 30, 30];
    let plane: Vec<u8> = v.iter().flat_map(|&x| [x; 2]).collect();
    assert_eq!(block_average(&plane, 2, 5, 2, 1, 2), [10, 30]);
}

/// Columns outside the raster are paper, the excess on the right is dropped; there is no shift
/// horizontally.
#[test]
fn block_average_edges() {
    // w = 3 < k·out_w = 4: column 3 is paper.
    let plane = [255, 255, 255, 255, 255, 255];
    assert_eq!(block_average(&plane, 3, 2, 2, 2, 1), [255, 128]);
    // w = 5 > 4: column 4 is dropped.
    let plane = [0, 0, 0, 0, 255, 0, 0, 0, 0, 255];
    assert_eq!(block_average(&plane, 5, 2, 2, 2, 1), [0, 0]);
    // Fewer samples than w × h — the missing ones are 0.
    assert_eq!(block_average(&[255], 2, 2, 2, 1, 1), [64]);
}

// ---------- transparent background at k > 1 ----------

/// The composite over painted subpixels: a plane is ⌊(Σ + n/2) / n⌋ over the n subpixels where at
/// least one plane (and the common buffer) is > 0, at n = 0 — 0; the composite on paper and the
/// alpha — as before.
#[test]
fn transparent_ink_known() {
    // 6 × 2, k = 2 → 3 × 1. Block 0: cyan 255 and 100 in two subpixels of four; block 1 — the same
    // and the common buffer 60 in the third; block 2 is empty.
    let cyan = vec![0, 255, 0, 255, 0, 0, 100, 0, 100, 0, 0, 0];
    let shared = vec![0, 0, 60, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut planes = vec![Plane {
        name: Name::new("Cyan"),
        samples: Samples::U8(cyan),
        equivalent: Some([FULL, 0, 0, 0]),
    }];
    for (name, e) in [
        ("Magenta", [0, FULL, 0, 0]),
        ("Yellow", [0, 0, FULL, 0]),
        ("Black", [0, 0, 0, FULL]),
    ] {
        planes.push(Plane {
            name: Name::new(name),
            samples: Samples::U8(vec![0; 12]),
            equivalent: Some(e),
        });
    }
    let plates = Plates {
        width: 6,
        height: 2,
        bits: Bits::Eight,
        planes,
        capacity: 1,
        free: 1,
        shared: Some(Samples::U8(shared)),
    };
    let out = compose(&plates, 2, 3, 1, true);
    let cyan_of = |cmyk: &[u8]| -> Vec<u8> { cmyk.chunks(4).map(|p| p[0]).collect() };
    // Σ = 355: on paper ⌊(355 + 2) / 4⌋ = 89; by ink ⌊(355 + 1) / 2⌋ = 178 (n = 2) and ⌊(355 + 1) /
    // 3⌋ = 118 (n = 3 with the common buffer).
    assert_eq!(cyan_of(&out.cmyk), [89, 89, 0]);
    assert_eq!(out.ink.as_deref().map(cyan_of), Some(vec![178, 118, 0]));
    assert_eq!(out.alpha.as_deref(), Some(&[128, 191, 0][..]));
    // Without a transparent background there is no composite by ink.
    assert_eq!(compose(&plates, 2, 3, 1, false).ink, None);
}

/// K 100 % with fractional edges at k = 4 and a transparent background: every pixel with α > 0 has
/// the colour of sRGB K 100 %, without paper (PNG stores alpha unassociated, W3C PNG §6.2); the
/// composite on paper is lighter at the edges.
#[test]
fn transparent_k100_edges() {
    let pdf = page(
        "0 0 60 40",
        "0 0 0 1 k 10.3 5.4 30.35 20.2 re f 45.6 8.15 0.3 22.7 re f\n",
        "",
    );
    let mut o = aa_options(72);
    o.transparent = true;
    let p = run(&pdf, &o).unwrap();
    assert_eq!(p.k, 4);
    let black = srgb_from_composite(&[0, 0, 0, 255], &o.render.profiles).unwrap();
    let alpha = p.alpha.as_deref().unwrap();
    let mut partial = 0;
    for (i, &a) in alpha.iter().enumerate() {
        if a == 0 {
            continue;
        }
        assert_eq!(&p.rgb[3 * i..3 * i + 3], &black[..], "pixel {i}, α {a}");
        if a < 255 {
            partial += 1;
            assert!(p.cmyk[4 * i + 3] < 255, "pixel {i}: K on paper");
        }
    }
    assert!(partial > 50, "edges {partial}");
}

// ---------- choice of k ----------

fn page(media: &str, content: &str, resources: &str) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = resources.to_string();
    pdf.bytes()
}

fn run(pdf: &[u8], o: &PreviewOptions) -> Result<Preview, Error> {
    let doc = open(pdf);
    let page = doc.page(1).unwrap().unwrap();
    preview(&doc, &page, o)
}

fn aa_options(ppi: u32) -> PreviewOptions {
    let mut render = common::gs_options(ppi);
    render.profiles = Set::Gsref.render();
    PreviewOptions {
        render,
        antialias: true,
        transparent: false,
        keep_faint: false,
        target: None,
    }
}

fn codes(p: &Preview) -> Vec<&'static str> {
    p.warnings.iter().map(|w| w.code).collect()
}

/// The text of `render.aa`: the limits at which k = 4 and 2 stopped.
fn no_aa_text(p: &Preview) -> &str {
    let warning = p.warnings.iter().find(|w| w.code == NO_AA);
    &warning.expect("render.aa").text
}

/// k comes from the parameters (4 with antialiasing), not by memory: the least render memory at k
/// × ppi (two rows of the pass plan) and the preview memory are larger than the limit — the
/// refusal `memory` before the render at the same k, without a repeat with a smaller one
/// (otherwise the output would depend on the machine).
#[test]
fn k_is_not_chosen_by_memory() {
    let pdf = page("0 0 100 100", "0 0 0 1 k 10.3 10.3 50 50 re f\n", "");
    // 100 × 100 at 72 ppi: preview memory 7·10⁴; a row of the plan — the four plates twice:
    // k = 4 — 2·(2·4·400) + 7·10⁴ = 76,400; k = 2 — 73,200; k = 1 — 71,600.
    let with = |memory: u64| {
        let mut o = aa_options(72);
        o.render.limits.memory = memory;
        run(&pdf, &o)
    };
    let p = with(1_000_000).unwrap();
    assert_eq!((p.k, codes(&p).contains(&NO_AA)), (4, false));
    for memory in [76_399, 73_199, 71_599] {
        match with(memory) {
            Err(Error::Limit {
                what: "memory",
                need: 76_400,
                limit,
            }) if limit == memory => {}
            other => panic!(
                "{memory}: expected Limit memory, got {:?}",
                other.map(|p| p.k)
            ),
        }
    }
    // Without antialiasing — k = 1 without a warning; the least memory at k = 1 is 71,600 (the
    // render asks for more beyond the two rows — the limit has a reserve).
    let mut o = aa_options(72);
    o.antialias = false;
    o.render.limits.memory = 200_000;
    let p = run(&pdf, &o).unwrap();
    assert_eq!((p.k, codes(&p).contains(&NO_AA)), (1, false));
    o.render.limits.memory = 71_599;
    assert!(matches!(
        run(&pdf, &o),
        Err(Error::Limit {
            what: "memory",
            need: 71_600,
            ..
        })
    ));
    // By default antialiasing is on.
    assert!(PreviewOptions::default().antialias);
}

/// Spot inks — the render's estimate by the census (before allocation) at k = 4 is larger than the
/// limit — the refusal `memory` with the full estimate, without a repeat at k = 2.
///
#[test]
fn census_memory_refusal_is_final() {
    let mut resources = String::from("/ColorSpace <<");
    let mut content = String::new();
    for s in 0..20 {
        resources.push_str(&format!(
            " /S{s} [/Separation /Spot{s} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>]"
        ));
        content.push_str(&format!("/S{s} cs 1 scn {s} {s} 10 10 re f\n"));
    }
    resources.push_str(" >>");
    let pdf = page("0 0 100 100", &content, &resources);
    let mut o = aa_options(72);
    // 24 planes at k = 4: two rows of the plan 2·(2·24·400) = 38,400 > 108,399 − 70,000; at k = 2
    // it would be 19,200.
    o.render.limits.memory = 108_399;
    match run(&pdf, &o) {
        Err(Error::Limit {
            what: "memory",
            need: 108_400,
            limit: 108_399,
        }) => {}
        other => panic!("expected Limit memory, got {:?}", other.map(|p| p.k)),
    }
    o.render.limits.memory = 4_000_000;
    assert_eq!(run(&pdf, &o).unwrap().k, 4);
}

/// R6, A8: `Error::Limit` in the middle of a run at k > 1 — a repeat with a smaller k; at k = 1 —
/// an error.
#[test]
fn k_after_limit_in_run() {
    // A fill of the whole page writes W_k·H_k samples and counts 8 for the span of each row
    // (`Limits::pixels`): H_k·(W_k + 8) is 163,200 at k = 4, 41,600 at 2, 10,800 at 1.
    let pdf = page("0 0 100 100", "0 0 0 1 k 0 0 100 100 re f\n", "");
    let with = |pixels: u64| {
        let mut o = aa_options(72);
        o.render.limits = Limits {
            pixels,
            ..Limits::default()
        };
        run(&pdf, &o)
    };
    assert_eq!(with(163_200).unwrap().k, 4);
    assert_eq!(with(163_199).unwrap().k, 2);
    let p = with(41_599).unwrap();
    assert_eq!((p.k, codes(&p).contains(&NO_AA)), (1, true));
    let text = no_aa_text(&p);
    for k in [4, 2] {
        assert!(text.contains(&format!("k = {k}: pixels: need ")), "{text}");
    }
    assert_eq!(text.matches("limit 41599").count(), 2, "{text}");
    match with(10_799) {
        Err(Error::Limit { what: "pixels", .. }) => {}
        other => panic!("expected Limit pixels, got {:?}", other.map(|p| p.k)),
    }
}

/// The largest k. 4 — the same as [`preview`] with antialiasing, 1 — without it (the field
/// `antialias` is not read); 2 — k = 2, on a refusal by a limit that grows with the resolution — 1
/// with `render.aa`; memory — a refusal at any k.
#[test]
fn max_k_bounds_k() {
    let pdf = page(
        "0 0 100 100",
        "0 0 0 1 k 10.3 10.3 50 50 re 0.5 0 0 0 k 20 70 m 90 20 l 90 90 l f\n",
        "",
    );
    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    let same = |a: &Preview, b: &Preview| {
        (a.k, &a.rgb, &a.cmyk, codes(a)) == (b.k, &b.rgb, &b.cmyk, codes(b))
    };
    for antialias in [true, false] {
        let mut o = aa_options(72);
        o.antialias = antialias;
        let p = preview(&doc, &page, &o).unwrap();
        o.antialias = !antialias;
        let four = preview_max_k(&doc, &page, &o, 4).unwrap();
        let one = preview_max_k(&doc, &page, &o, 1).unwrap();
        assert!(
            same(&p, if antialias { &four } else { &one }),
            "{antialias}"
        );
        assert_eq!((four.k, one.k), (4, 1));
    }
    let o = aa_options(72);
    let two = preview_max_k(&doc, &page, &o, 2).unwrap();
    let four = preview_max_k(&doc, &page, &o, 4).unwrap();
    assert_eq!((two.k, codes(&two).contains(&NO_AA)), (2, false));
    assert_ne!(two.rgb, four.rgb);
    assert_eq!(preview_max_k(&doc, &page, &o, 3).unwrap().rgb, two.rgb);
    // A rollback at k ≤ 2: a page fill — 40,000 samples at k = 2, 10,000 at 1.
    let full = self::page("0 0 100 100", "0 0 0 1 k 0 0 100 100 re f\n", "");
    let doc = open(&full);
    let page = doc.page(1).unwrap().unwrap();
    let mut o = aa_options(72);
    o.render.limits = Limits {
        pixels: 39_999,
        ..Limits::default()
    };
    let p = preview_max_k(&doc, &page, &o, 2).unwrap();
    assert_eq!((p.k, codes(&p).contains(&NO_AA)), (1, true));
    assert!(no_aa_text(&p).contains("k = 2: pixels: need "));
    assert!(!no_aa_text(&p).contains("k = 4"));
    let mut o = aa_options(72);
    o.render.limits.memory = 1_000;
    assert!(matches!(
        preview_max_k(&doc, &page, &o, 2),
        Err(Error::Limit { what: "memory", .. })
    ));
}

/// With `render.resolution` the k-raster is drawn at k × that resolution and its limits scale from
/// ⌈max(rx, ry)⌉, not from `ppi` (which the render ignores): `resolution` 300 at `ppi` 72 gives the
/// same preview as `ppi` 300. The `pixels` limit admits the 1200 ppi raster of a full-page fill
/// only once scaled from 300 to 1200 ppi.
///
/// Catches: the k-attempt keeping the base resolution (R1); the limits scaled from `ppi` 72 to 288,
/// which leaves them as they are and stops k = 4 (R2).
#[test]
fn resolution_scales_with_k() {
    let pdf = page("0 0 100 100", "0 0 0 1 k 0 0 100 100 re f\n", "");
    // A fill of the whole page writes W_k·H_k samples and counts 8 for the span of each row
    // (`Limits::pixels`); W_k = H_k = trunc(100 · 1200 / 72 + ½).
    let side = (100.0 * 1200.0 / 72.0 + 0.5_f64).trunc() as u64;
    let need = side * (side + 8);
    let ratio = Limits::for_ppi(1200).pixels / Limits::for_ppi(300).pixels;
    let pixels = need.div_ceil(ratio);
    assert!(pixels < need, "the limit must bind before scaling");
    let with = |ppi: u32, resolution: Option<[f64; 2]>| {
        let mut o = aa_options(ppi);
        o.render.resolution = resolution;
        o.render.limits = Limits {
            pixels,
            ..Limits::for_ppi(300)
        };
        run(&pdf, &o).unwrap()
    };
    let by_axes = with(72, Some([300.0, 300.0]));
    let by_ppi = with(300, None);
    assert_eq!((by_axes.k, by_ppi.k), (4, 4));
    assert!(by_axes.cmyk == by_ppi.cmyk, "cmyk");
    assert!(by_axes.rgb == by_ppi.rgb, "rgb");
    assert_eq!(codes(&by_axes), codes(&by_ppi));
}

/// A fractional resolution per axis (100.5, 75.25) at `max_k` 2 gives the k-raster at (201, 150.5):
/// the preview's composite equals [`compose`] of a direct render at those axes, with the render
/// options the preview's k-attempt derives (8 bits, no smooth mask; the limits stay as given, since
/// [`Limits::for_ppi`] of 101 and 201 are both the default ones).
///
/// Catches: a k-raster scaled on one axis only, or by one factor on both, or not at all (R1).
#[test]
fn resolution_axes_scale_apart() {
    let pdf = page(
        "0 0 100 100",
        "0 0 0 1 k 10.3 10.3 50 50 re 0.5 0 0 0 k 20 70 m 90 20 l 90 90 l f\n",
        "",
    );
    let doc = open(&pdf);
    let page = doc.page(1).unwrap().unwrap();
    let mut o = aa_options(72);
    o.render.resolution = Some([100.5, 75.25]);
    let p = preview_max_k(&doc, &page, &o, 2).unwrap();
    assert_eq!(p.k, 2);
    let mut direct = o.render.clone();
    direct.resolution = Some([201.0, 150.5]);
    direct.bits = Bits::Eight;
    direct.smooth_mask = false;
    let k_raster = ifpdf_render::render(&doc, &page, &direct).unwrap();
    let composed = compose(&k_raster.plates, 2, p.width, p.height, false);
    assert!(composed.cmyk == p.cmyk, "cmyk");
}

// ---------- lines of width 0 ----------

/// Under smoothing a line of width 0 is one pixel of the picture wide (ISO 32000-2 8.4.3.2), not
/// one of the k-raster. On the middle of a pixel it has the bytes of k 1, the two end pixels aside;
/// on an edge it is the one pixel of k 1; a slanted line has the ink of k 1 within a pixel at each
/// end. The blocks of the averaging and the pixels the lines stand on begin at one row: on a page
/// whose k-raster is not k times as high (80.4 pt: 322 rows and 161) an axial line is that of k 1,
/// and `1 w` with `/SA true` is one full pixel wherever it lies.
#[test]
fn zero_width_is_one_pixel_at_any_k() {
    let on = |media: &str, line: &str, k: u8| {
        let pdf = sg(
            media,
            &format!("0 0 0 1 K 0 w {line} S\n"),
            "/ExtGState << /Sa << /SA true >> >>",
            Vec::new(),
        );
        let doc = open(&pdf);
        let page = doc.page(1).unwrap().unwrap();
        let options = PreviewOptions {
            render: ifpdf_render::Options::new(72),
            ..PreviewOptions::default()
        };
        let p = preview_max_k(&doc, &page, &options, k).unwrap();
        assert_eq!((p.k, p.width, p.height), (k, 120, 80));
        p.cmyk
    };
    let drawn = |line: &str, k: u8| on("0 0 120 80", line, k);
    let black = |cmyk: &[u8], x: usize, y: usize| cmyk[(y * 120 + x) * 4 + 3];
    let ink = |cmyk: &[u8]| cmyk.iter().map(|&v| f64::from(v)).sum::<f64>() / 255.0;
    for k in [2, 4] {
        let middle = "10.5 40.5 m 100.5 40.5 l";
        let (one, got) = (drawn(middle, 1), drawn(middle, k));
        let differ: Vec<usize> = (0..120 * 80)
            .filter(|at| one[at * 4..at * 4 + 4] != got[at * 4..at * 4 + 4])
            .collect();
        let ends = [39 * 120 + 10, 39 * 120 + 100];
        assert!(
            differ.iter().all(|at| ends.contains(at)),
            "k {k}: {differ:?}"
        );
        assert_eq!(black(&got, 50, 39), 255);

        let edge = drawn("10.5 40 m 100.5 40 l", k);
        for x in 11..100 {
            let column = [38, 39, 40, 41].map(|y| black(&edge, x, y));
            assert_eq!(column, [0, 0, 255, 0], "k {k}: column {x}");
        }

        let high = |line: &str, k: u8| on("0 0 120 80.4", line, k);
        for f in ["0", "25", "5", "75"] {
            for line in [
                format!("10.3 40.{f} m 100.8 40.{f} l"),
                format!("30.{f} 10.3 m 30.{f} 60.8 l"),
            ] {
                assert!(high(&line, 1) == high(&line, k), "k {k}: {line}");
                // One pixel, 91 or 51 long, all of it.
                let got = high(&format!("/Sa gs 1 w {line}"), k);
                assert!(got == high(&line, 1), "k {k}: 1 w {line}");
                // And at k 1, where the raster is the picture.
                for width in ["1", "2.5"] {
                    let line = format!("/Sa gs {width} w {line}");
                    assert!(high(&line, 1) == high(&line, k), "k {k}: {line}");
                }
            }
        }

        for line in ["5 10.5 m 115 12.7 l", "10 70.3 m 100 20.6 l"] {
            let (one, got) = (ink(&drawn(line, 1)), ink(&drawn(line, k)));
            assert!(
                (one - got).abs() <= 2.0,
                "k {k}: {line}: {got} against {one}"
            );
        }
    }
}

// ---------- the SG family ----------

const CIRCLE: &str = "60 20 m 82.09 20 100 37.91 100 60 c 100 82.09 82.09 100 60 100 c \
                      37.91 100 20 82.09 20 60 c 20 37.91 37.91 20 60 20 c";

fn sg(media: &str, content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = resources.to_string();
    pdf.objects = objects;
    pdf.bytes()
}

const SPOT: &str = "/ColorSpace << /S0 [/Separation /Orange /DeviceCMYK << /FunctionType 2 \
                    /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>] >>";
const OP: &str = "/ExtGState << /OPon << /OP true /op true >> /Half << /ca 0.5 /CA 0.5 >> >>";
const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

/// An SG case: name, input, whether it is vector (class against gs — 100 %), otherwise a reason
/// (R6); `waits` — the task label while the page is not ready (`NotReady` of the preview).
struct Sg {
    name: &'static str,
    pdf: Vec<u8>,
    reason: Option<&'static str>,
    waits: Option<&'static str>,
}

fn vector(name: &'static str, pdf: Vec<u8>) -> Sg {
    Sg {
        name,
        pdf,
        reason: None,
        waits: None,
    }
}

fn other(name: &'static str, pdf: Vec<u8>, reason: &'static str) -> Sg {
    Sg {
        reason: Some(reason),
        ..vector(name, pdf)
    }
}

/// A circle of four curves.
fn circle(cx: f64, cy: f64, r: f64) -> String {
    let k = 0.5523 * r;
    let p = |x: f64, y: f64| format!("{} {}", fmt(x), fmt(y));
    format!(
        "{} m {} {} {} c {} {} {} c {} {} {} c {} {} {} c",
        p(cx + r, cy),
        p(cx + r, cy + k),
        p(cx + k, cy + r),
        p(cx, cy + r),
        p(cx - k, cy + r),
        p(cx - r, cy + k),
        p(cx - r, cy),
        p(cx - r, cy - k),
        p(cx - k, cy - r),
        p(cx, cy - r),
        p(cx + k, cy - r),
        p(cx + r, cy - k),
        p(cx + r, cy),
    )
}

/// A page of height `h` pt (d ≠ 0 at 72 ppi: 80.45 — +2, 80.55 — −2, 80.3 — +1, 80.7 — −1) with a
/// rectangle and a circle inside the page: the page edge is not touched.
fn tall(h: &str) -> Vec<u8> {
    sg(
        &format!("0 0 120 {h}"),
        &format!(
            "0 0 0 1 k 10.3 5.4 40.4 30.2 re f 0.7 0.2 0 0 k {} f\n",
            circle(80.3, 45.6, 25.3)
        ),
        "",
        Vec::new(),
    )
}

/// Text is an R6 reason. gs AA4 fills the glyph outline built at ppi, simple antialiasing averages
/// glyphs built at k × ppi; our composite is byte for byte equal to the path from the gs plates
/// (the exact check), so the difference is a property of the method. Three mechanisms: the glyph
/// origin — a whole pixel at ppi against a whole pixel at k × ppi (|Δ| up to 255 — a row shift);
/// TrueType hinting at ppi against k × ppi; the rounding of P0 of quadratic curves to a whole pixel
/// at their own resolution. The non-embedded `Helvetica` of the engine and of the reference is
/// TrueType Liberation Sans (`crates/ifpdf-content/data/fontmap.txt`). Measurement `SG-text_px`
/// (embedded Type 1, origins on whole pixels, d = 0): at 72 ppi — 'matched within tolerance', at
/// 150 — 25 real ones up to 72; the remainder is the outline at ppi at the subpixel centre against
/// the FreeType bitmap at k × ppi.
///
///
const TEXT: &str = "text: the glyph origin is a whole pixel at ppi and at k × ppi, TrueType hinting and P0 of quadratics, the outline at ppi against the bitmap at k × ppi";

/// An edge 1/1024 of a pixel short of a whole one at 72 ppi: in gs AA4 the path at ppi is in fixed
/// point 1/256 of a pixel, ⌊256·X + ½⌋, and the edge lies on a whole subpixel boundary, which does
/// not touch the neighbouring subpixel on the left and above; with the 4 × ppi raster the quantum
/// is 1/256 of a subpixel, and the edge touches subpixel 4n − 1. Measurement `SG-subpixel_edge`:
/// the left and top edges — ours has one more row of subpixels (|Δ| 64 per edge pixel, sign
/// +59/−0), the right and bottom are equal; against `tiffsep` AA4 — 2 real ones of 64 in the
/// corners, as in `GenericBusinessIcon.pdf` of the corpus.
///
const SUBPIXEL: &str = "subpixel boundary: the path quantum of gs AA4 is 1/256 of a pixel at ppi, for the k × ppi raster — 1/256 of a subpixel";

/// A simple Type 1 with the embedded program `crates/ifpdf-font/tests/fixtures/t1.pfb` (SIL OFL
/// 1.1, `README.md` there): objects 5 (font), 6 (descriptor), 7 (program).
fn type1_font() -> Vec<Vec<u8>> {
    let program = include_bytes!("../../ifpdf-font/tests/fixtures/t1.pfb");
    let widths = vec!["600"; 95].join(" ");
    vec![
        format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /PdfeTest /FirstChar 32 /LastChar 126 \
             /Widths [{widths}] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>"
        )
        .into_bytes(),
        b"<< /Type /FontDescriptor /FontName /PdfeTest /Flags 32 /FontBBox [-200 -300 1200 1000] \
          /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile 7 0 R >>"
            .to_vec(),
        stream("/Length1 0 /Length2 0 /Length3 0", program),
    ]
}

fn sg_cases() -> Vec<Sg> {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceCMYK \
         /BitsPerComponent 8",
        &[255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255],
    );
    let shading = "/Shading << /Sh << /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [10 0 110 0] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0 1 0.2] /N 1 \
                   >> /Extend [true true] >> >>";
    vec![
        vector(
            "СГ-rect_frac",
            sg(
                "0 0 120 80",
                "0 0 0 1 k 10.3 5.4 40.3 29.2 re f\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-rect_rot",
            sg(
                "0 0 120 80",
                "q 0.866 0.5 -0.5 0.866 50 5 cm 0.2 0.9 0 0 k 0 0 50.5 30.25 re f Q\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-triangle",
            sg(
                "0 0 120 80",
                "0.9 0.1 0.6 0 k 5.5 5.2 m 110.3 20.7 l 40.6 75.1 l h f\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-circle",
            sg(
                "0 0 120 120",
                &format!("0 0.8 0.8 0 k {CIRCLE} f\n"),
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-curves_eo",
            sg(
                "0 0 120 80",
                "0.5 0 0 0.5 k 10 10 m 40 90 70 -30 110 60 c 60 70 l 20 40 50 0 90 10 c h f*\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-stroke_w03",
            sg(
                "0 0 120 80",
                "0 0 0 1 K 0.3 w 5 10.5 m 115 12.7 l S 10 70.3 m 100 20.6 l S\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-stroke_w1",
            sg(
                "0 0 120 80",
                "0.8 0 0.2 0 K 1 w 5 10.25 m 115 40.75 l S 20 75 m 60.4 5 l S\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-stroke_round",
            sg(
                "0 0 120 80",
                "0 0.9 0.3 0 K 3.3 w 1 J 1 j 10 10 m 40 70 l 70 15 l 110 65 l S\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-dash",
            sg(
                "0 0 120 80",
                "0 0 0 0.8 K 1.5 w [6 3.5] 1.2 d 5 40.3 m 115 45.6 l S 60 5 m 62 75 l S\n",
                "",
                Vec::new(),
            ),
        ),
        other(
            "СГ-text",
            sg(
                "0 0 160 80",
                "0 0 0 1 k BT /F1 12 Tf 5.3 60.4 Td (Sglazhivanie 12) Tj /F1 40 Tf 0 -45 Td \
                 (AaWg) Tj ET\n",
                FONT,
                Vec::new(),
            ),
            TEXT,
        ),
        other(
            "СГ-text_small",
            sg(
                "0 0 120 40",
                "0.9 0.6 0 0 k BT /F1 6 Tf 3.7 20.2 Td (small text 6 pt, 0123456789) Tj ET\n",
                FONT,
                Vec::new(),
            ),
            TEXT,
        ),
        vector(
            "СГ-spot_edges",
            sg(
                "0 0 120 80",
                "0.3 0 0 0 k 5 5 100 60 re f /S0 cs 0.7 scn 20.4 10.6 60.3 40.2 re f \
                 /S0 cs 1 scn 70.15 30.35 40.5 40.5 re f\n",
                SPOT,
                Vec::new(),
            ),
        ),
        vector(
            "СГ-ca",
            sg(
                "0 0 120 80",
                "0 0 0 1 k 10.3 10.3 60 40 re f /Half gs 0.8 0.2 0 0 k 40.6 20.6 60 40 re f\n",
                OP,
                Vec::new(),
            ),
        ),
        other(
            "СГ-op",
            sg(
                "0 0 120 80",
                "0.6 0 0 0 k 10.3 10.3 60 40 re f /OPon gs /S0 cs 1 scn 40.6 20.6 60 40 re f\n",
                &format!("{OP} {SPOT}"),
                Vec::new(),
            ),
            "overprint edge (R6)",
        ),
        other(
            "СГ-image",
            sg(
                "0 0 120 80",
                "q 50.3 0 0 30.6 10.4 20.2 cm /Im0 Do Q\n",
                "/XObject << /Im0 5 0 R >>",
                vec![image],
            ),
            "image: gs does not antialias",
        ),
        // Axial shading (type 2) in a clip with fractional edges. gs AA4 antialiases neither `sh`
        // nor the clip edge: the real ones are on the extreme columns and rows of the clip and,
        // with `png16m` at 150 ppi, one column inside with |Δ| 3.
        //
        other(
            "СГ-sh",
            sg(
                "0 0 120 80",
                "q 10.3 10.6 90.4 50.2 re W n /Sh sh Q\n",
                shading,
                Vec::new(),
            ),
            "sh and the clip edge: gs does not antialias",
        ),
        // Content beyond the top of the page at d = −2: gs cuts it by the page clip in whole pixels
        // and paints the top row whole, and so does the preview.
        vector(
            "СГ-page_edge",
            sg(
                "0 0 120 80.55",
                &format!("0.7 0.2 0 0 k {CIRCLE} f\n"),
                "",
                Vec::new(),
            ),
        ),
        other(
            "СГ-clip",
            sg(
                "0 0 120 120",
                &format!("q {CIRCLE} W n 0 0 0 1 k 0 0 120 120 re f Q\n"),
                "",
                Vec::new(),
            ),
            "clip edge: gs does not antialias",
        ),
        vector("СГ-h_plus2", tall("80.45")),
        vector("СГ-h_minus2", tall("80.55")),
        vector("СГ-h_plus1", tall("80.3")),
        vector("СГ-h_minus1", tall("80.7")),
        vector(
            "СГ-thin_fill",
            sg(
                "0 0 120 80",
                "0 0 0 1 k 10.4 5 0.3 70 re f 20.1 5 0.6 70 re f 5 40.35 110 0.2 re f\n",
                "",
                Vec::new(),
            ),
        ),
        vector(
            "СГ-star_eo",
            sg(
                "0 0 120 120",
                "0.1 0.7 0 0 k 60 110.3 m 85.5 15.2 l 10.7 75.4 l 109.6 75.4 l 34.4 15.2 l h f*\n",
                "",
                Vec::new(),
            ),
        ),
        other(
            "СГ-text_rot",
            sg(
                "0 0 120 120",
                "0 0.9 0.9 0 k BT /F1 18 Tf 0.94 0.34 -0.34 0.94 20.3 15.7 Tm (Rotated 20) Tj \
                 ET\n",
                FONT,
                Vec::new(),
            ),
            TEXT,
        ),
        // An embedded Type 1 (`t1.pfb` — Liberation Sans outlines, cubic, without bytecode): a
        // height of 84 pt gives d = 0 at 72 and 150 ppi (84 and 175 rows, at 4 × ppi — 336 and
        // 700); the origin of every glyph and the baseline are on a whole pixel at ppi and at 4 ×
        // ppi (x a multiple of 24 pt, y 60 pt: 24 and 50 pixels from the top). Neither glyph
        // origins nor TrueType.
        other(
            "СГ-text_px",
            sg(
                "0 0 168 84",
                "0 0 0 1 k BT /T1 24 Tf 24 60 Td (H) Tj 24 0 Td (a) Tj 24 0 Td (m) Tj 24 0 Td \
                 (b) Tj 24 0 Td (g) Tj 24 0 Td (e) Tj ET\n",
                "/Font << /T1 5 0 R >>",
                type1_font(),
            ),
            TEXT,
        ),
        // All four edges are 1/1024 of a pixel short of a whole one at 72 ppi: x 19.999… and
        // 49.999…, device y 60 − 50.000… = 39.999… and 60 − 20.000… = 69.999….
        other(
            "СГ-subpixel_edge",
            sg(
                "0 0 80 60",
                "0 0 0 1 k 19.9990234375 20.0009765625 30 30 re f\n",
                "",
                Vec::new(),
            ),
            SUBPIXEL,
        ),
        vector(
            "СГ-spot_tints",
            sg(
                "0 0 120 80",
                "/S0 cs 0.15 scn 5.5 5.5 50.3 50.3 re f /S0 cs 0.45 scn 30.25 20.75 50.3 40.1 re f \
                 /S0 cs 0.85 scn 60.6 30.6 50.2 40.2 re f\n",
                SPOT,
                Vec::new(),
            ),
        ),
        vector("СГ-rotate90", {
            let mut pdf = Pdf::new("0 0 80.45 120", "0 0 0 1 k 10.3 5.4 40.4 30.2 re f\n");
            pdf.page.push_str(" /Rotate 90");
            pdf.bytes()
        }),
    ]
}

fn sg_options(ppi: u32) -> PreviewOptions {
    let mut o = aa_options(ppi);
    o.transparent = true;
    o
}

/// Own preview of an input at a resolution (and the label it waits for), the outcome of [`own_once`].
type Own = Result<Option<Preview>, String>;

/// The preview of a case: for a waiting one — `NotReady` with its label (`None`); for a ready one —
/// k = 4. One preview per input and resolution for `sg_hashes` and `sg_with_gs`.
///
fn own(case: &Sg, ppi: u32) -> Own {
    type Cell = Arc<OnceLock<Own>>;
    type Key = (Vec<u8>, u32, Option<&'static str>);
    static MEMO: Mutex<BTreeMap<Key, Cell>> = Mutex::new(BTreeMap::new());
    let cell = MEMO
        .lock()
        .unwrap()
        .entry((case.pdf.clone(), ppi, case.waits))
        .or_default()
        .clone();
    cell.get_or_init(|| own_once(case, ppi)).clone()
}

/// [`own`] without the memo.
fn own_once(case: &Sg, ppi: u32) -> Own {
    match (run(&case.pdf, &sg_options(ppi)), case.waits) {
        (Err(Error::NotReady(missing)), Some(label)) if missing.iter().any(|m| m.task == label) => {
            Ok(None)
        }
        (Ok(p), None) if p.k == 4 => Ok(Some(p)),
        (Ok(p), None) => Err(format!("k = {} instead of 4", p.k)),
        (other, waits) => Err(format!(
            "ждали {}, вышло {:?}",
            waits.map_or("превью".into(), |w| format!("NotReady «{w}»")),
            other.map(|p| p.k)
        )),
    }
}

/// The memo of [`own`] gives what [`own_once`] gives: every fifth SG case at every resolution; the
/// second call takes the memo.
#[test]
fn own_memo_equals_preview() {
    type Seen = (
        u32,
        u32,
        u8,
        Vec<u8>,
        Vec<u8>,
        Option<Vec<u8>>,
        Vec<&'static str>,
    );
    let seen = |o: Own| -> Result<Option<Seen>, String> {
        o.map(|p| {
            p.map(|p| {
                let codes = codes(&p);
                (p.width, p.height, p.k, p.cmyk, p.rgb, p.alpha, codes)
            })
        })
    };
    let mut checked = 0;
    for case in sg_cases().into_iter().step_by(5) {
        for ppi in PPIS {
            let direct = seen(own_once(&case, ppi));
            for _ in 0..2 {
                assert_eq!(seen(own(&case, ppi)), direct, "{} {ppi}", case.name);
            }
            checked += 1;
        }
    }
    eprintln!("preview memo: {checked} = preview without it");
}

fn composite_hash(w: u32, h: u32, cmyk: &[u8]) -> String {
    gsref::hex(&gsref::composite_hash(&gsref::Composite {
        width: w,
        height: h,
        cmyk: cmyk.to_vec(),
        colors: Vec::new(),
    }))
}

fn regen() -> bool {
    std::env::var_os("PDFE_RENDER_REGEN").is_some_and(|v| v == "1")
}

type Row = (String, String, String, String);

fn read_file() -> BTreeMap<String, Row> {
    let text = fs::read_to_string(FILE).unwrap_or_default();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let [name, ppi, sha, size, composite, alpha] = cols[..] else {
                panic!("line of {FILE}: {line}")
            };
            (
                format!("{name}\t{ppi}"),
                (
                    sha.to_string(),
                    size.to_string(),
                    composite.to_string(),
                    alpha.to_string(),
                ),
            )
        })
        .collect()
}

#[test]
fn sg_family_is_complete() {
    let cases = sg_cases();
    let ready = cases.iter().filter(|c| c.waits.is_none()).count();
    assert!(ready >= 20, "SG — {ready} ready cases");
    let mut names: Vec<&str> = cases.iter().map(|c| c.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), cases.len(), "a repeated name");
}

/// The SG rows that run, `(index in sg_cases, ppi)` in the order of the file: all, or the sample
/// of `PDFE_SUITE_SAMPLE` by the row's index ([`gsref::sample::Sample`]). Under a sample the count
/// of rows run is printed, and a rewrite of the file (`PDFE_RENDER_REGEN=1`) stops: it needs every
/// row.
fn sg_rows(suite: &str, cases: &[Sg]) -> Vec<(usize, u32)> {
    let sample = gsref::sample::Sample::from_env().unwrap_or_else(|e| panic!("{suite}: {e}"));
    assert!(
        !(sample != gsref::sample::Sample::ALL && regen()),
        "{suite}: PDFE_RENDER_REGEN=1 rewrites the whole file — unset {}",
        gsref::sample::VAR
    );
    let rows: Vec<(usize, u32)> = (0..cases.len())
        .flat_map(|c| PPIS.map(|ppi| (c, ppi)))
        .collect();
    let total = rows.len();
    let rows = sample.pick(rows);
    sample.note(suite, rows.len(), total);
    rows
}

/// `samples`, `n` per pixel of the output `size`, with 0 in the pixels a raster of `raster` samples
/// at 4 × ppi holds in part: row 0 where the raster has fewer rows than 4 × the output, the last
/// column where it has fewer columns. The preview takes them whole or leaves them out, by the page
/// at ppi; the comparison with gs at alpha bits 4 has them.
fn without_cut(samples: &[u8], n: usize, size: (u32, u32), raster: (u32, u32)) -> Vec<u8> {
    let mut out = samples.to_vec();
    let row = n * size.0 as usize;
    if raster.1 < 4 * size.1 {
        out[..row].fill(0);
    }
    if raster.0 < 4 * size.0 {
        for line in out.chunks_exact_mut(row) {
            line[row - n..].fill(0);
        }
    }
    out
}

/// Our own antialiased composite and alpha of SG against the file (without gs).
#[test]
fn sg_hashes() {
    if regen() {
        eprintln!("sg_hashes: skipped — the file is being regenerated");
        return;
    }
    let file = read_file();
    let profiles = Set::Gsref.render();
    let mut errors = Vec::new();
    let cases = sg_cases();
    for (c, ppi) in sg_rows("aa sg_hashes", &cases) {
        let case = &cases[c];
        let key = format!("{}\t{ppi}", case.name);
        let p = match own(case, ppi) {
            Ok(Some(p)) => p,
            Ok(None) => continue,
            Err(e) => {
                errors.push(format!("{key}: {e}"));
                continue;
            }
        };
        // A transparent background (S2): where all subpixels are painted, the colour is the
        // same as on paper.
        let opaque = srgb_from_composite(&p.cmyk, &profiles).unwrap();
        let alpha = p.alpha.as_deref().unwrap();
        let full = (0..alpha.len())
            .filter(|&i| alpha[i] == 255 && p.rgb[3 * i..3 * i + 3] != opaque[3 * i..3 * i + 3])
            .count();
        if full > 0 {
            errors.push(format!(
                "{key}: at α = 255 the colour ≠ the colour on paper in {full}"
            ));
        }
        // The sides of the plates at 4 × ppi, those of gs.
        let doc = open(&case.pdf);
        let page = doc.page(1).unwrap().unwrap();
        let plates = ifpdf_render::geometry(&page, &common::gs_options(4 * ppi)).unwrap();
        let raster = (plates.value.width, plates.value.height);
        let size = (p.width, p.height);
        let sha = gsref::hex(&gsref::sha256(&case.pdf));
        let row = (
            sha,
            format!("{}x{}", p.width, p.height),
            composite_hash(p.width, p.height, &without_cut(&p.cmyk, 4, size, raster)),
            gsref::hex(&gsref::sha256(&without_cut(alpha, 1, size, raster))),
        );
        match file.get(&key) {
            None => errors.push(format!("{key}: no row; {HINT}")),
            Some(r) if r.0 != row.0 => errors.push(format!("{key}: вход изменился; {HINT}")),
            Some(r) if *r != row => errors.push(format!("{key}: свой ≠ файл")),
            _ => {}
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// The reference recipe of the preview: the set's profiles and the engine's map of non-embedded
/// fonts for all devices — `png16m` has none by default (Hayro base), and the preview draws
/// non-embedded fonts by it (`crates/ifpdf-content/data/fontmap.txt`).
fn recipe(device: gsref::Device, ppi: u32) -> gsref::Recipe {
    let mut r = gsref::Recipe::new(device, ppi);
    r.profiles = Some(Set::Gsref.recipe());
    r.fonts = true;
    r
}

fn u8_ink(plane: &gsref::Plane) -> &[u8] {
    match &plane.ink {
        gsref::Samples::U8(v) => v,
        gsref::Samples::U16(_) => panic!("16 bit"),
    }
}

/// The same path from the `tiffsep` plates at k × ppi (R6, Check 1): averaging of every plate onto
/// the `w × h` grid, the composite by the equivalents of `%%SeparationColor`; alpha — the share of
/// subpixels where at least one plate is > 0.
fn from_plates(k_raster: &gsref::Rendered, w: u32, h: u32) -> (Vec<u8>, Vec<u8>) {
    let colors = &k_raster
        .composite
        .as_ref()
        .expect("tiffsep composite")
        .colors;
    let process = [b"Cyan".as_slice(), b"Magenta", b"Yellow", b"Black"];
    let mut spots = colors.iter();
    let (kw, kh) = (k_raster.width, k_raster.height);
    let mut averaged = Vec::new();
    let mut mask = vec![0u8; (kw * kh) as usize];
    for plate in &k_raster.plates {
        let ink = u8_ink(plate);
        let e = match process.iter().position(|p| *p == plate.name.as_slice()) {
            Some(c) => {
                let mut e = [0; 4];
                e[c] = FULL;
                e
            }
            None => *spots.next().expect("spot ink equivalent"),
        };
        for (m, &v) in mask.iter_mut().zip(ink) {
            if v > 0 {
                *m = 255;
            }
        }
        averaged.push((block_average(ink, kw, kh, 4, w, h), Equivalent(e)));
    }
    let mut cmyk = vec![0u8; (4 * w * h) as usize];
    for (y, out) in cmyk.chunks_exact_mut((4 * w) as usize).enumerate() {
        let rows: Vec<(&[u8], Equivalent)> = averaged
            .iter()
            .map(|(p, e)| (&p[y * w as usize..(y + 1) * w as usize], *e))
            .collect();
        composite_row8(&rows, out);
    }
    (cmyk, block_average(&mask, kw, kh, 4, w, h))
}

/// The RGB of the reference by pixels (the `gsref` plane is 255 − v, `gsref::read::png`).
fn interleave(r: &gsref::Rendered) -> Vec<u8> {
    let planes = r.rgb.as_ref().expect("reference RGB");
    let (a, b, c) = (u8_ink(&planes[0]), u8_ink(&planes[1]), u8_ink(&planes[2]));
    a.iter()
        .zip(b)
        .zip(c)
        .flat_map(|((r, g), b)| [255 - r, 255 - g, 255 - b])
        .collect()
}

/// The class result in one line.
fn class_line(r: &gsref::AaResult) -> String {
    format!(
        "{} (отличий {}, край {} до {}, внутри {}, настоящих {} до {}{}{})",
        r.verdict().russian(),
        r.diff,
        r.edge,
        r.edge_maxd,
        r.inside,
        r.real,
        r.real_maxd,
        if r.excused > 0 {
            format!(", accepted by gs against itself (Z4b) {}", r.excused)
        } else {
            String::new()
        },
        if r.real > 0 {
            format!(", the first (x, y, |Δ|) {:?}", r.first_real(4))
        } else {
            String::new()
        },
    )
}

/// A sign test.
fn sign_line(s: &gsref::SignTest) -> String {
    let first = s
        .first_failed
        .first()
        .map(|g| {
            format!(
                ", the first ({}, {})–({}, {}) +{}/−{}",
                g.x0, g.y0, g.x1, g.y1, g.plus, g.minus
            )
        })
        .unwrap_or_default();
    format!(
        "; sign: +{}/−{}{}, groups {}, failed {}{first}",
        s.plus,
        s.minus,
        if s.whole_fails { " (skew)" } else { "" },
        s.groups,
        s.failed
    )
}

/// A5 with gs: the exact check and the class 'antialiasing edge'.
#[test]
fn sg_with_gs() {
    if !gs_ready("sg_with_gs") {
        assert!(!regen(), "regenerating the file — only with gs on macOS");
        return;
    }
    let cache = cache();
    let inputs = Temp::new("s121-sg");
    let file = read_file();
    let thresholds = gsref::AaThresholds::default();
    let profiles = Set::Gsref.render();
    let mut errors = Vec::new();
    let mut lines = Vec::new();
    let mut report = Vec::new();
    let mut shifts = Vec::new();
    let cases = sg_cases();
    for (c, ppi) in sg_rows("aa sg_with_gs", &cases) {
        let case = &cases[c];
        let input = input(&inputs.0, case.name, &case.pdf);
        let key = format!("{}\t{ppi}", case.name);
        let mut fail = |e: String| errors.push(format!("{key}: {e}"));
        let p = match own(case, ppi) {
            Ok(Some(p)) => p,
            Ok(None) => continue,
            Err(e) => {
                fail(e);
                continue;
            }
        };
        let (w, h) = (p.width, p.height);
        let reference = |r: &gsref::Recipe| {
            let (rendered, complaint) =
                gsref::reference_full(&cache, &input, 1, r).expect("gs reference");
            (rendered, complaint)
        };
        // The exact check: the same path from the `tiffsep` plates at 4 × ppi.
        let (k_raster, complaint) = reference(&recipe(gsref::Device::Tiffsep, 4 * ppi));
        if complaint {
            fail("gs complaint at tiffsep".into());
        }
        shifts.push(format!(
            "{key}: d = {}",
            ifpdf_preview::shift(k_raster.height, 4, h)
        ));
        let cut = |samples: &[u8], n: usize| {
            without_cut(samples, n, (w, h), (k_raster.width, k_raster.height))
        };
        let (cmyk, alpha) = from_plates(&k_raster, w, h);
        let (cmyk, alpha) = (cut(&cmyk, 4), cut(&alpha, 1));
        let diff = |a: &[u8], b: &[u8], n: usize| {
            a.chunks(n).zip(b.chunks(n)).filter(|(x, y)| x != y).count()
        };
        let d = diff(&cut(&p.cmyk, 4), &cmyk, 4);
        if d > 0 {
            fail(format!(
                "the composite ≠ the path from tiffsep at k × ppi in {d} pixels"
            ));
        }
        let d = diff(&cut(p.alpha.as_deref().unwrap(), 1), &alpha, 1);
        if d > 0 {
            fail(format!(
                "the alpha ≠ the path from tiffsep at k × ppi in {d} pixels"
            ));
        }
        // The class 'antialiasing edge' against gs AA 4.
        let mut aa = recipe(gsref::Device::Tiffsep, ppi);
        aa.aa = 4;
        let (tiffsep_aa, _) = reference(&aa);
        let theirs = tiffsep_aa.composite.as_ref().expect("tiffsep AA composite");
        let on_plates = gsref::compare_aa(
            (&p.cmyk, w, h),
            (&theirs.cmyk, theirs.width, theirs.height),
            4,
            &thresholds,
        );
        let mut sim = recipe(gsref::Device::Png16m, ppi);
        sim.aa = 4;
        sim.simulate = true;
        let (png, _) = reference(&sim);
        let theirs_rgb = interleave(&png);
        // `png16m` is on white paper: our RGB is from the composite on paper (in SG the
        // background is transparent, `p.rgb` is the ink colour, S2).
        let on_rgb = gsref::compare_aa(
            (&srgb_from_composite(&p.cmyk, &profiles).unwrap(), w, h),
            (&theirs_rgb, png.width, png.height),
            3,
            &thresholds,
        );
        // `png16m /simulate` itself differs from its `tiffsep` composite (Z4b): the same class
        // for gs — sRGB of the `tiffsep` composite AA 4 against `png16m` AA 4; our real pixel
        // is accepted only if in the same place a real one is also in gs.
        //
        let gs_self = gsref::compare_aa(
            (
                &srgb_from_composite(&theirs.cmyk, &profiles).unwrap(),
                theirs.width,
                theirs.height,
            ),
            (&theirs_rgb, png.width, png.height),
            3,
            &thresholds,
        );
        let on_rgb = on_rgb.excuse(&gs_self);
        for (label, r) in [
            ("tiffsep AA4", &on_plates),
            ("png16m /simulate AA4", &on_rgb),
        ] {
            report.push(format!(
                "{key}: {label} — {}{}{}",
                class_line(r),
                sign_line(&r.sign),
                case.reason
                    .map(|c| format!("; reason: {c}"))
                    .unwrap_or_default()
            ));
            if case.reason.is_none() && r.verdict() == gsref::Verdict::Divergence {
                fail(format!(
                    "{label}: divergence, real ones {} up to {}, the first {:?}",
                    r.real,
                    r.real_maxd,
                    r.first_real(8)
                ));
            }
        }
        let sha = gsref::hex(&gsref::sha256(&case.pdf));
        let row = (
            sha.clone(),
            format!("{w}x{h}"),
            composite_hash(w, h, &cmyk),
            gsref::hex(&gsref::sha256(&alpha)),
        );
        if !regen() {
            match file.get(&key) {
                None => fail(format!("no row; {HINT}")),
                Some(r) if r.0 != row.0 => fail(format!("вход изменился; {HINT}")),
                Some(r) if *r != row => fail(format!("gs reference ≠ file; {HINT}")),
                _ => {}
            }
        }
        lines.push(format!("{key}\t{}\t{}\t{}\t{}", row.0, row.1, row.2, row.3));
    }
    if regen() {
        let mut text = String::from(
            "# СГ: имя\tppi\tsha256 входа\tразмер\tхеш композита и sha256 \
             альфы пути от пластин tiffsep при 4 × ppi. Пересчёт — только из эталонов gs.\n",
        );
        for line in &lines {
            text.push_str(line);
            text.push('\n');
        }
        fs::write(FILE, text).unwrap();
        eprintln!("{FILE} regenerated");
    }
    for line in shifts.iter().chain(&report) {
        eprintln!("{line}");
    }
    let kept = if errors.is_empty() {
        String::new()
    } else {
        format!(" (inputs — {})", inputs.keep().display())
    };
    assert!(
        errors.is_empty(),
        "SG with gs{kept}:\n{}",
        errors.join("\n")
    );
    eprintln!("SG with gs: {} of {}", lines.len(), lines.len());
}

// ---------- A8: preview limits (release, one at a time, `--ignored`) ----------

/// A page `w × h` pt: a fill of the whole page with K, then `spots` spot inks as small squares.
fn big(w: u32, h: u32, spots: usize) -> Vec<u8> {
    let mut resources = String::from("/ColorSpace <<");
    let mut content = format!("0 0 0 1 k 0 0 {w} {h} re f\n");
    for s in 0..spots {
        resources.push_str(&format!(
            " /S{s} [/Separation /Spot{s} /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>]"
        ));
        content.push_str(&format!(
            "/S{s} cs 1 scn {} {} 5 5 re f\n",
            10 + 6 * (s % 60),
            10 + 6 * (s / 60)
        ));
    }
    resources.push_str(" >>");
    page(&format!("0 0 {w} {h}"), &content, &resources)
}

/// A8: A4 at 300 ppi, antialiasing, memory limit 1 GiB — k = 4.
#[test]
#[ignore]
fn a8_a4_300_k4_in_1gib() {
    let mut o = aa_options(300);
    o.render.limits.memory = 1 << 30;
    let started = std::time::Instant::now();
    let p = run(&big(595, 842, 0), &o).unwrap();
    assert_eq!(p.k, 4);
    eprintln!("A4 300 ppi: k = 4, {} ms", started.elapsed().as_millis());
}
