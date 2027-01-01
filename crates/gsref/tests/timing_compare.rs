//! Release timing of the whole `compare` on a large page (`#[ignore]`).
//!
//! Run: `cargo test --release -p gsref --features probes --test timing_compare -- --ignored
//! --nocapture`.
//!
use std::time::Instant;

use gsref::{Bits, Plane, Rendered, Samples, Thresholds, compare};

const WIDTH: u32 = 5000;
const HEIGHT: u32 = 7000;
const PLATES: usize = 4;

/// Ink of plate `k` at (x, y): a gradient, rectangles moved by `dx`, spots when `spots`.
fn ink(k: usize, x: u32, y: u32, dx: u32, spots: bool) -> u8 {
    let mut v = ((x / 7 + y / 11 + k as u32 * 37) % 200) as u8;
    for (n, (x0, y0)) in [(400u32, 300u32), (2100, 1800), (3700, 5200), (900, 6100)]
        .iter()
        .enumerate()
    {
        let (x0, y0) = (x0 + dx + k as u32 * 3, y0 + n as u32);
        if (x0..x0 + 600).contains(&x) && (y0..y0 + 450).contains(&y) {
            v = 250;
        }
    }
    if spots && x % 997 == 13 && y % 991 == 29 {
        v = v.wrapping_add(90);
    }
    v
}

fn page(dx: u32, spots: bool) -> Rendered {
    let plates = (0..PLATES)
        .map(|k| {
            let mut values = Vec::with_capacity((WIDTH * HEIGHT) as usize);
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    values.push(ink(k, x, y, dx, spots));
                }
            }
            Plane {
                name: format!("P{k}").into_bytes(),
                ink: Samples::U8(values),
            }
        })
        .collect();
    Rendered {
        width: WIDTH,
        height: HEIGHT,
        bits: Bits::Eight,
        plates,
        rgb: None,
        composite: None,
    }
}

#[test]
#[ignore = "release timing"]
fn whole_compare_timing() {
    let reference = page(0, false);
    let side = page(1, true);
    let t = Thresholds::default();
    let start = Instant::now();
    let results = compare(&side, &reference, &t);
    let secs = start.elapsed().as_secs_f64();
    eprintln!("gsref timing: compare {WIDTH}x{HEIGHT}x{PLATES} 8 bit: {secs:.3} s");
    // Rectangles moved by one pixel give shift pixels, spots give real ones on every plate.
    assert_eq!(results.units.len(), PLATES);
    for unit in &results.units {
        assert!(unit.shift > 0, "{unit:?}");
        assert!(unit.real > 0, "{unit:?}");
    }
}
