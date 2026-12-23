//! Non-separable modes per ISO 32000-2 §11.3.5.3: the oracle is its own writing of the
//! standard's formulas (Lum, SetLum, ClipColor, Sat, SetSat, Table 135) in `f64` from the text
//! of the standard, not from the crate's code; the T2 constants calculated outside the crate.
//!
//!
//! Call order — `non_separable(mode, Cb, Cs)`, as in blending: the first argument is the backdrop,
//! the second the source.

use ifpdf_blend::{D8, D16, Depth, Mode, Rules};

/// Standard: operation without the gs integer-luminosity rule.
const ISO: Rules = Rules {
    luminosity_int: false,
    ..Rules::ENGINE
};

const MODES: [Mode; 4] = [Mode::Hue, Mode::Saturation, Mode::Color, Mode::Luminosity];

type Rgb = [f64; 3];

/// Lum(C) = 0.3 × Cred + 0.59 × Cgreen + 0.11 × Cblue.
fn lum(c: Rgb) -> f64 {
    let [r, g, b] = c;
    0.3 * r + 0.59 * g + 0.11 * b
}

/// Sat(C) = max(C) − min(C).
fn sat(c: Rgb) -> f64 {
    let [r, g, b] = c;
    r.max(g).max(b) - r.min(g).min(b)
}

/// ClipColor(C): l, n, x — of the input; the n < 0.0 branch, then the x > 1.0 branch.
fn clip_color(mut c: Rgb) -> Rgb {
    let l = lum(c);
    let n = c.iter().copied().fold(f64::INFINITY, f64::min);
    let x = c.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if n < 0.0 {
        for v in c.iter_mut() {
            *v = l + (((*v - l) * l) / (l - n));
        }
    }
    if x > 1.0 {
        for v in c.iter_mut() {
            *v = l + (((*v - l) * (1.0 - l)) / (x - l));
        }
    }
    c
}

/// SetLum(C, l): d = l − Lum(C), C + d, ClipColor. Grey (C_red = C_green = C_blue) in real numbers
/// goes to (l, l, l) exactly (0.3 + 0.59 + 0.11 = 1): this is how it is taken, so that `f64` noise
/// does not give a 0/0 division in ClipColor.
fn set_lum(c: Rgb, l: f64) -> Rgb {
    if c[0] == c[1] && c[1] == c[2] {
        return [l; 3];
    }
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

/// SetSat(C, s): the min, mid, max indices — by the input values.
fn set_sat(c: Rgb, s: f64) -> Rgb {
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&i, &j| c[i].total_cmp(&c[j]));
    let [min, mid, max] = idx;
    let mut out = c;
    if c[max] > c[min] {
        out[mid] = ((c[mid] - c[min]) * s) / (c[max] - c[min]);
        out[max] = s;
    } else {
        out[mid] = 0.0;
        out[max] = 0.0;
    }
    out[min] = 0.0;
    out
}

/// B(Cb, Cs) Table 135.
fn table135(mode: Mode, cb: Rgb, cs: Rgb) -> Rgb {
    match mode {
        Mode::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        Mode::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        Mode::Color => set_lum(cs, lum(cb)),
        Mode::Luminosity => set_lum(cb, lum(cs)),
        _ => unreachable!("not a non-separable mode {mode:?}"),
    }
}

/// Comparison of one pair: |own − max·B| ≤ 0.5 + 10⁻⁹ for every channel.
fn check<D: Depth>(mode: Mode, b: [i32; 3], s: [i32; 3], max: f64, bad: &mut Vec<String>) {
    let got = D::non_separable(mode, b, s, &ISO);
    let cb = b.map(|v| f64::from(v) / max);
    let cs = s.map(|v| f64::from(v) / max);
    let want = table135(mode, cb, cs);
    for (g, w) in got.iter().zip(want) {
        let w = w * max;
        if (f64::from(*g) - w).abs() > 0.5 + 1e-9 && bad.len() < 20 {
            bad.push(format!("{mode:?} Cb {b:?} Cs {s:?}: свой {got:?}, ISO {w}"));
        }
    }
}

/// SplitMix64 — a seeded PRNG.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: i32) -> i32 {
        (self.next() % n as u64) as i32
    }
}

fn oracle<D: Depth>(max: i32, seed: u64) {
    let step = max / 5;
    let grid: Vec<i32> = (0..6).map(|i| i * step).collect();
    assert_eq!(grid.last(), Some(&max));
    let maxf = f64::from(max);
    let mut bad = Vec::new();
    let mut n = 0u64;
    for mode in MODES {
        for &b0 in &grid {
            for &b1 in &grid {
                for &b2 in &grid {
                    for &s0 in &grid {
                        for &s1 in &grid {
                            for &s2 in &grid {
                                check::<D>(mode, [b0, b1, b2], [s0, s1, s2], maxf, &mut bad);
                                n += 1;
                            }
                        }
                    }
                }
            }
        }
        let mut rng = Rng(seed ^ mode as u64);
        for _ in 0..1_000_000 {
            let mut v = || rng.below(max + 1);
            let (b, s) = ([v(), v(), v()], [v(), v(), v()]);
            check::<D>(mode, b, s, maxf, &mut bad);
            n += 1;
        }
    }
    assert_eq!(n, 4 * (46_656 + 1_000_000));
    assert!(bad.is_empty(), "{} bits:\n{}", D::BITS, bad.join("\n"));
}

/// T1, 8 bits: the grid {0, 51, …, 255}⁶ and 10⁶ random pairs per mode.
#[test]
fn oracle8() {
    oracle::<D8>(255, 0x5150_c8a8);
}

/// T1, 16 bits: the grid {0, 13107, …, 65535}⁶ and 10⁶ random pairs per mode.
#[test]
fn oracle16() {
    oracle::<D16>(65535, 0x5150_c8a6);
}

/// A T2 row: mode, Cb, Cs, expectation round(255·B).
type Row = (Mode, [i32; 3], [i32; 3], [i32; 3]);

/// T2: RGB 8 bits, the §11.3.5.3 constants calculated outside the crate; in the comments of
/// the rows — 255·B.
const T2: [Row; 6] = [
    // 56,1; 0; 0
    (Mode::Hue, [0, 0, 153], [51, 0, 0], [56, 0, 0]),
    // 65,28; 65,28; 167,28
    (Mode::Luminosity, [0, 0, 102], [255, 0, 0], [65, 65, 167]),
    // 255; 66,81; 160,91
    (
        Mode::Luminosity,
        [255, 51, 153],
        [51, 153, 255],
        [255, 67, 161],
    ),
    // 129,2; 255; 255
    (Mode::Color, [204, 255, 51], [0, 204, 204], [129, 255, 255]),
    // 255; 86,7; 86,7
    (Mode::Hue, [0, 204, 153], [204, 0, 0], [255, 87, 87]),
    // 9,34; 255; 132,17
    (
        Mode::Saturation,
        [102, 204, 153],
        [204, 0, 255],
        [9, 255, 132],
    ),
];

#[test]
fn constants() {
    for (mode, cb, cs, want) in T2 {
        assert_eq!(
            <D8 as Depth>::non_separable(mode, cb, cs, &ISO),
            want,
            "{mode:?} Cb {cb:?} Cs {cs:?}"
        );
    }
}
