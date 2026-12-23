//! The halftone modules against gs 10.08.0 measurements. gs is a black box. K1: the default
//! screen against the measured threshold tiles of `pbmraw` and `tiffsep1`, its output on
//! uniform ramps (`tests/data/onebit/tiles.txt`). K3: the diffusion on gs's own 8-bit raster
//! against gs's 1-bit file of the same page (measure `p5b_fix`, pages `g48` and `c48`).
//!

mod common;

use common::{fixture, strips, tags};
use ifpdf_plates::{Diffuse, Diffusion, Screen, ScreenInk, downscale_add, downscale_side};

/// A measured tile: name, width, height, thresholds row by row.
struct Tile {
    name: String,
    w: u32,
    h: u32,
    thresholds: Vec<u32>,
}

/// The tiles of `tiles.txt`: a line `<name> <W> <H>`, then H lines of W thresholds.
fn tiles() -> Vec<Tile> {
    let text = String::from_utf8(fixture("tiles.txt")).expect("text");
    let mut lines = text.lines();
    let mut out = Vec::new();
    while let Some(head) = lines.next() {
        let head: Vec<&str> = head.split_whitespace().collect();
        let (w, h) = (head[1].parse().expect("W"), head[2].parse().expect("H"));
        let thresholds: Vec<u32> = (0..h)
            .flat_map(|_| {
                lines
                    .next()
                    .expect("row")
                    .split_whitespace()
                    .map(|v| v.parse().expect("threshold"))
                    .collect::<Vec<u32>>()
            })
            .collect();
        assert_eq!(thresholds.len(), (w * h) as usize, "{}", head[0]);
        out.push(Tile {
            name: head[0].to_string(),
            w,
            h,
            thresholds,
        });
    }
    out
}

/// The 16-bit value of ramp step `i`: the ramps were written with 6 decimals, `t1_*` K = i/255
/// and `pbm_*` gray = 1 − i/255 (`gen_ramp.py`, P5r `gen_screen.py`); `w = floor(v·65535)`.
fn ramp_w(gray: bool, i: u32) -> u32 {
    let v = if gray {
        1.0 - f64::from(i) / 255.0
    } else {
        f64::from(i) / 255.0
    };
    let v: f64 = format!("{v:.6}").parse().expect("value");
    (v * 65535.0).floor() as u32
}

/// K1: for every measured tile, the module's threshold tile (the least ramp step whose level
/// puts ink at (x, y), 256 if none) equals gs's.
#[test]
fn k1_screen_tiles_equal_gs() {
    let all = tiles();
    assert_eq!(all.len(), 17);
    let mut failed = Vec::new();
    for tile in &all {
        let parts: Vec<&str> = tile.name.split('_').collect();
        let gray = parts[0] == "pbm";
        let rx: f64 = parts[1].parse().expect("rx");
        let ry: f64 = parts.get(2).map_or(rx, |v| v.parse().expect("ry"));
        let ink = if gray {
            ScreenInk::Gray
        } else {
            ScreenInk::Black
        };
        let screen = Screen::new(rx, ry, ink).expect("screen");
        if screen.tile() != (tile.w, tile.h) {
            failed.push(format!(
                "{}: tile {:?}, gs {} × {}",
                tile.name,
                screen.tile(),
                tile.w,
                tile.h
            ));
            continue;
        }
        let mut off = 0;
        for y in 0..tile.h {
            for x in 0..tile.w {
                let ours = (0..256)
                    .find(|&i| screen.ink_at(x, y, ramp_w(gray, i)))
                    .unwrap_or(256);
                if ours != tile.thresholds[(y * tile.w + x) as usize] {
                    off += 1;
                }
            }
        }
        if off > 0 {
            failed.push(format!(
                "{}: {off} of {} pixels off",
                tile.name,
                tile.w * tile.h
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// Width, height and the joined uncompressed strips of a fixture TIFF.
fn tiff(name: &str) -> (u32, u32, Vec<u8>) {
    let file = fixture(name);
    let t = tags(&file);
    assert_eq!(t[&259], [1], "{name}: uncompressed");
    (t[&256][0], t[&257][0], strips(&file).concat())
}

/// The module on the 8-bit samples of fixture `source` (`comps` per pixel) at factor `n`:
/// one packed plane per component, 1 = ink (gray: 1 = black).
fn diffused(kind: Diffuse, source: &str, n: u32, feature: bool) -> (u32, u32, Vec<Vec<u8>>) {
    let comps = match kind {
        Diffuse::Gray => 1,
        Diffuse::Cmyk => 4,
    };
    let (w, h, samples) = tiff(source);
    let (ow, oh) = (downscale_side(w, n), downscale_side(h, n));
    let bytes = ow.div_ceil(8) as usize;
    let mut planes = vec![Vec::new(); comps];
    let mut diffusion = Diffusion::new(kind, ow, n, feature);
    diffusion.start_page();
    let row = (w as usize) * comps;
    for oy in 0..oh as usize {
        let mut sums = vec![0u32; ow as usize * comps];
        for r in 0..n as usize {
            let at = (oy * n as usize + r) * row;
            downscale_add(&mut sums, &samples[at..at + row], n, comps);
        }
        let mut rows = vec![vec![0u8; bytes]; comps];
        let mut refs: Vec<&mut [u8]> = rows.iter_mut().map(|r| r.as_mut_slice()).collect();
        diffusion.row(&sums, &mut refs);
        for (plane, r) in planes.iter_mut().zip(&rows) {
            plane.extend_from_slice(r);
        }
    }
    (ow, oh, planes)
}

/// The planes of a gs 1-bit fixture in the module's polarity: `tiffscaled` (Photometric 1,
/// 1 = white) inverted; `tiffscaled4` (Photometric 5, chunky C, M, Y, K, 1 = ink) split.
fn gs_planes(kind: Diffuse, name: &str) -> (u32, u32, Vec<Vec<u8>>) {
    let (w, h, data) = tiff(name);
    let bytes = w.div_ceil(8) as usize;
    match kind {
        Diffuse::Gray => (w, h, vec![data.iter().map(|b| !b).collect()]),
        Diffuse::Cmyk => {
            let row = (4 * w).div_ceil(8) as usize;
            let mut planes = vec![vec![0u8; bytes * h as usize]; 4];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    for (c, plane) in planes.iter_mut().enumerate() {
                        let bit = 4 * x + c;
                        if data[y * row + bit / 8] & (0x80 >> (bit % 8)) != 0 {
                            plane[y * bytes + x / 8] |= 0x80 >> (x % 8);
                        }
                    }
                }
            }
            (w, h, planes)
        }
    }
}

/// K3: the module on gs's `tiffgray` (`tiff32nc`) samples gives gs's `tiffscaled`
/// (`tiffscaled4`) bits, at N = 1 and 2, without and with `-dMinFeatureSize=2`.
#[test]
fn k3_diffusion_equals_gs() {
    let mut failed = Vec::new();
    for (kind, page, source, scaled) in [
        (Diffuse::Gray, "g48", "gray", "sc"),
        (Diffuse::Cmyk, "c48", "cmyk", "sc4_"),
    ] {
        for (r, set, n, feature) in [
            ("72", "72", 1, false),
            ("144", "144n2", 2, false),
            ("72", "72m2", 1, true),
            ("144", "144n2m2", 2, true),
        ] {
            let ours = diffused(kind, &format!("{page}-{source}{r}.tif"), n, feature);
            let name = format!("{page}-{scaled}{set}.tif");
            let gs = gs_planes(kind, &name);
            assert_eq!((ours.0, ours.1), (gs.0, gs.1), "{name}: size");
            for (c, (a, b)) in ours.2.iter().zip(&gs.2).enumerate() {
                let off: u32 = a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum();
                if off > 0 {
                    failed.push(format!("{name} component {c}: {off} pixels off"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
