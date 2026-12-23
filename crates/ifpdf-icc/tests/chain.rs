//
//
//
//

use std::collections::HashMap;
use std::path::Path;

use ifpdf_icc::{
    BlackPreservation, Class, ColorSpace, Intent, Limits, Model, Options, Precalc, Profile,
    Transform,
};

const SRGB: &str = "sRGB.icc";
const ISO: &str = "ISOcoated_v2_bas.ICC";
const PSO: &str = "PSO_Uncoated_ISO12647_bas.ICC";

fn profile(name: &str) -> Profile {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/icc")
        .join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Profile::from_bytes(&bytes, &Limits::default()).unwrap()
}

const INTENTS: [Intent; 4] = [
    Intent::Perceptual,
    Intent::RelativeColorimetric,
    Intent::Saturation,
    Intent::AbsoluteColorimetric,
];

fn options(intent: Intent, bpc: bool) -> Options {
    Options {
        intent,
        black_point_compensation: bpc,
        precalc: Precalc::High,
    }
}

/// Every combination of 0, 1/4, 1/2, 3/4, 1 and a few odd values per channel.
fn samples(channels: usize) -> Vec<u16> {
    const LEVELS: [u16; 6] = [0, 16_384, 32_767, 49_151, 65_535, 6_553];
    let mut out = Vec::new();
    let count = LEVELS.len().pow(channels as u32);
    for index in 0..count {
        let mut rest = index;
        for _ in 0..channels {
            out.push(LEVELS[rest % LEVELS.len()]);
            rest /= LEVELS.len();
        }
    }
    out
}

fn run(transform: &Transform, input: &[u16], in_channels: usize, out_channels: usize) -> Vec<u16> {
    let mut output = vec![0u16; input.len() / in_channels * out_channels];
    transform.apply(input, &mut output).unwrap();
    output
}

/// A chain of two profiles is the ordinary link: the same output, sample for
/// sample, at every intent, with and without black point compensation.
#[test]
fn chain_of_two_equals_new() {
    let limits = Limits::default();
    let pairs = [
        (SRGB, Model::Rgb, ISO, Model::Cmyk),
        (ISO, Model::Cmyk, PSO, Model::Cmyk),
    ];
    for (src, src_model, dst, dst_model) in pairs {
        let (a, b) = (profile(src), profile(dst));
        let input = samples(src_model.channels());
        for intent in INTENTS {
            for bpc in [false, true] {
                let options = options(intent, bpc);
                let plain =
                    Transform::new(&a, src_model, &b, dst_model, &options, &limits).unwrap();
                let chain =
                    Transform::chain(&[&a, &b], src_model, dst_model, &options, &limits).unwrap();
                assert_eq!(
                    run(&plain, &input, src_model.channels(), dst_model.channels()),
                    run(&chain, &input, src_model.channels(), dst_model.channels()),
                    "{src} -> {dst}, {intent:?}, bpc {bpc}"
                );
            }
        }
    }
}

/// The four-entry chain and the frozen first leg under a three-entry chain build
/// and end in CMYK; the frozen leg is a device link from the source space to the
/// space of the profile it ends in.
#[test]
fn proof_chains_build() {
    let limits = Limits::default();
    let (srgb, pso, iso) = (profile(SRGB), profile(PSO), profile(ISO));
    let relative = options(Intent::RelativeColorimetric, true);
    let input = samples(3);

    let four = Transform::chain(
        &[&srgb, &pso, &pso, &iso],
        Model::Rgb,
        Model::Cmyk,
        &relative,
        &limits,
    )
    .unwrap();
    assert_eq!(run(&four, &input, 3, 4).len(), input.len() / 3 * 4);

    let first = Transform::new(
        &srgb,
        Model::Rgb,
        &pso,
        Model::Cmyk,
        &options(Intent::Perceptual, true),
        &limits,
    )
    .unwrap();
    let frozen = first.freeze(&limits).unwrap();
    assert_eq!(frozen.class(), Class::Link);
    assert_eq!(frozen.color_space(), ColorSpace::Rgb);
    assert_eq!(frozen.pcs(), ColorSpace::Cmyk);
    let back = Transform::chain(
        &[&frozen, &pso, &iso],
        Model::Rgb,
        Model::Cmyk,
        &relative,
        &limits,
    )
    .unwrap();
    assert_eq!(run(&back, &input, 3, 4).len(), input.len() / 3 * 4);

    // The frozen leg alone is the first leg sampled into a table: on the nodes
    // both give the same device values within the table's rounding.
    let alone = Transform::chain(&[&frozen], Model::Rgb, Model::Cmyk, &relative, &limits).unwrap();
    let corners: Vec<u16> = (0..8u16)
        .flat_map(|i| {
            [
                (i & 1) * 65_535,
                ((i >> 1) & 1) * 65_535,
                ((i >> 2) & 1) * 65_535,
            ]
        })
        .collect();
    for (a, b) in run(&first, &corners, 3, 4)
        .iter()
        .zip(run(&alone, &corners, 3, 4))
    {
        assert!(a.abs_diff(b) <= 1, "{a} against {b}");
    }
}

/// A chain is 1 to `CHAIN_MAX` profiles.
#[test]
fn chain_length_is_checked() {
    let limits = Limits::default();
    let iso = profile(ISO);
    let relative = options(Intent::RelativeColorimetric, true);
    let empty = Transform::chain(&[], Model::Cmyk, Model::Cmyk, &relative, &limits);
    assert_eq!(empty.unwrap_err().kind, ifpdf_icc::ErrorKind::Usage);
    let long = vec![&iso; Transform::CHAIN_MAX + 1];
    let long = Transform::chain(&long, Model::Cmyk, Model::Cmyk, &relative, &limits);
    assert_eq!(long.unwrap_err().kind, ifpdf_icc::ErrorKind::Usage);
}

/// A chain of one `link` profile is the device link, and `Precalc::Off` applies
/// its own tables: `link_swap.icc` (lut8, 2 grid points, identity curves, the
/// corners with C and M exchanged) maps the 16 corners and a 16-bit ramp of
/// each channel to (m, c, y, k) exactly.
#[test]
fn link_alone_is_applied_exactly() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-separate/tests/data/link_swap.icc");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let link = Profile::from_bytes(&bytes, &Limits::default()).unwrap();
    assert_eq!(link.class(), Class::Link);
    assert_eq!(link.color_space(), ColorSpace::Cmyk);
    assert_eq!(link.pcs(), ColorSpace::Cmyk);
    let off = Options {
        intent: Intent::RelativeColorimetric,
        black_point_compensation: false,
        precalc: Precalc::Off,
    };
    let transform =
        Transform::chain(&[&link], Model::Cmyk, Model::Cmyk, &off, &Limits::default()).unwrap();
    let mut input = Vec::new();
    for corner in 0..16u16 {
        for channel in 0..4 {
            input.push(if corner >> channel & 1 == 1 {
                65_535
            } else {
                0
            });
        }
    }
    for channel in 0..4 {
        for value in (0..=65_535u16).step_by(251).chain([65_535]) {
            let mut pixel = [0u16; 4];
            pixel[channel] = value;
            input.extend_from_slice(&pixel);
        }
    }
    let output = run(&transform, &input, 4, 4);
    let pairs = input
        .as_chunks::<4>()
        .0
        .iter()
        .zip(output.as_chunks::<4>().0);
    for (a, b) in pairs {
        assert_eq!([a[1], a[0], a[2], a[3]], *b, "input {a:?}");
    }
}

// ---- the proof table ---------------------------------------------------------

/// The keys of a gs variant: intent `-dRenderIntent`, `-dBlackPtComp`,
/// `-dKPreserve=1`.
#[derive(Clone, Copy)]
struct Keys {
    name: &'static str,
    intent: Intent,
    bpc: bool,
    keep: bool,
}

const fn keys(name: &'static str, intent: Intent, bpc: bool, keep: bool) -> Keys {
    Keys {
        name,
        intent,
        bpc,
        keep,
    }
}

const E_PROOF: Keys = keys("e_proof", Intent::RelativeColorimetric, true, false);
const E_RI0: Keys = keys("e_proof_ri0", Intent::Perceptual, true, false);
const E_RI1: Keys = keys("e_proof_ri1", Intent::RelativeColorimetric, true, false);
const E_RI2: Keys = keys("e_proof_ri2", Intent::Saturation, true, false);
const E_RI3: Keys = keys("e_proof_ri3", Intent::AbsoluteColorimetric, true, false);
const E_BP0: Keys = keys("e_proof_bp0", Intent::RelativeColorimetric, false, false);
const E_RI0_BP0: Keys = keys("e_proof_ri0_bp0", Intent::Perceptual, false, false);
const E_RI3_BP0: Keys = keys(
    "e_proof_ri3_bp0",
    Intent::AbsoluteColorimetric,
    false,
    false,
);
const E_RI0_K1: Keys = keys("e_proof_ri0_k1", Intent::Perceptual, true, true);

/// A source colour: DeviceRGB (profile sRGB) or DeviceCMYK (profile ISO).
#[derive(Clone, Copy)]
enum Color {
    Rgb([f64; 3]),
    Cmyk([f64; 4]),
}

/// Case `kinds`: every slot is DeviceRGB 0.1 0.9 0.2; `kindsk`: DeviceCMYK
/// 0.2 0.7 0.1 0.3; `grid`: eight strokes.
///
const KINDS: [Color; 7] = [Color::Rgb([0.1, 0.9, 0.2]); 7];
const KINDSK: [Color; 7] = [Color::Cmyk([0.2, 0.7, 0.1, 0.3]); 7];
const GRID: [Color; 8] = [
    Color::Rgb([1.0, 0.0, 0.0]),
    Color::Rgb([0.0, 0.0, 1.0]),
    Color::Rgb([0.5, 0.5, 0.5]),
    Color::Rgb([0.0, 0.0, 0.0]),
    Color::Rgb([1.0, 1.0, 1.0]),
    Color::Cmyk([1.0, 0.0, 0.0, 0.0]),
    Color::Cmyk([0.0, 0.0, 0.0, 1.0]),
    Color::Cmyk([0.4, 0.3, 0.3, 1.0]),
];

type Px = [u8; 4];

/// gs 10.08.0, `tiff32nc`, probe pixels of the slots in order (C, M, Y, K ink).
///
///
///
const ROWS: &[(&str, &[Color], Keys, &[Px])] = &[
    (
        "kinds",
        &KINDS,
        E_PROOF,
        &[
            [163, 10, 226, 0],
            [163, 10, 226, 0],
            [163, 10, 227, 0],
            [163, 10, 226, 0],
            [163, 10, 226, 0],
            [163, 10, 226, 0],
            [163, 10, 226, 0],
        ],
    ),
    ("kinds", &KINDS, E_BP0, &[[152, 11, 200, 0]; 7]),
    ("kinds", &KINDS, E_RI0, &[[151, 9, 219, 0]; 7]),
    (
        "kinds",
        &KINDS,
        E_RI1,
        &[
            [163, 10, 226, 0],
            [163, 10, 226, 0],
            [163, 10, 227, 0],
            [163, 10, 226, 0],
            [163, 10, 226, 0],
            [163, 10, 226, 0],
            [163, 10, 226, 0],
        ],
    ),
    (
        "kinds",
        &KINDS,
        E_RI2,
        &[
            [148, 9, 218, 0],
            [148, 9, 218, 0],
            [148, 8, 218, 0],
            [148, 9, 218, 0],
            [148, 9, 218, 0],
            [148, 9, 218, 0],
            [148, 9, 218, 0],
        ],
    ),
    ("kinds", &KINDS, E_RI3, &[[157, 10, 227, 0]; 7]),
    (
        "kindsk",
        &KINDSK,
        E_PROOF,
        &[
            [93, 190, 63, 31],
            [93, 190, 63, 31],
            [93, 190, 63, 32],
            [93, 190, 63, 31],
            [93, 190, 63, 31],
            [93, 190, 63, 31],
            [93, 190, 63, 31],
        ],
    ),
    (
        "kindsk",
        &KINDSK,
        E_BP0,
        &[
            [93, 186, 63, 32],
            [93, 186, 63, 32],
            [94, 186, 64, 32],
            [93, 186, 63, 32],
            [93, 186, 63, 32],
            [93, 186, 63, 32],
            [93, 186, 63, 32],
        ],
    ),
    (
        "kindsk",
        &KINDSK,
        E_RI0,
        &[
            [81, 188, 50, 19],
            [81, 188, 50, 19],
            [82, 188, 51, 20],
            [81, 188, 50, 19],
            [81, 188, 50, 19],
            [81, 188, 50, 19],
            [81, 188, 50, 19],
        ],
    ),
    (
        "kindsk",
        &KINDSK,
        E_RI1,
        &[
            [93, 190, 63, 31],
            [93, 190, 63, 31],
            [93, 190, 63, 32],
            [93, 190, 63, 31],
            [93, 190, 63, 31],
            [93, 190, 63, 31],
            [93, 190, 63, 31],
        ],
    ),
    (
        "kindsk",
        &KINDSK,
        E_RI2,
        &[
            [93, 184, 66, 33],
            [93, 184, 66, 33],
            [93, 184, 66, 34],
            [93, 184, 66, 33],
            [93, 184, 66, 33],
            [93, 184, 66, 33],
            [93, 184, 66, 33],
        ],
    ),
    (
        "kindsk",
        &KINDSK,
        E_RI3,
        &[
            [101, 216, 62, 35],
            [101, 216, 62, 35],
            [101, 216, 63, 35],
            [101, 216, 62, 35],
            [101, 216, 62, 35],
            [101, 216, 62, 35],
            [101, 216, 62, 35],
        ],
    ),
    (
        "grid",
        &GRID,
        E_PROOF,
        &[
            [6, 224, 183, 0],
            [230, 186, 22, 3],
            [124, 100, 99, 52],
            [205, 191, 172, 227],
            [0, 0, 0, 0],
            [229, 17, 8, 0],
            [194, 171, 160, 209],
            [202, 183, 168, 222],
        ],
    ),
    (
        "grid",
        &GRID,
        E_BP0,
        &[
            [7, 200, 151, 0],
            [197, 169, 35, 20],
            [127, 102, 101, 55],
            [165, 142, 140, 150],
            [0, 0, 0, 0],
            [208, 21, 15, 0],
            [165, 142, 140, 150],
            [165, 142, 140, 150],
        ],
    ),
    (
        "grid",
        &GRID,
        E_RI0,
        &[
            [7, 219, 187, 0],
            [221, 159, 17, 0],
            [117, 93, 92, 41],
            [207, 198, 179, 233],
            [0, 0, 0, 0],
            [229, 16, 3, 0],
            [181, 163, 164, 198],
            [198, 182, 171, 221],
        ],
    ),
    (
        "grid",
        &GRID,
        E_RI1,
        &[
            [6, 224, 183, 0],
            [230, 186, 22, 3],
            [124, 100, 99, 52],
            [205, 191, 172, 227],
            [0, 0, 0, 0],
            [229, 17, 8, 0],
            [194, 171, 160, 209],
            [202, 183, 168, 222],
        ],
    ),
    (
        "grid",
        &GRID,
        E_RI2,
        &[
            [6, 221, 185, 0],
            [225, 167, 18, 1],
            [116, 94, 97, 43],
            [207, 198, 179, 233],
            [0, 0, 0, 0],
            [228, 22, 16, 0],
            [184, 165, 165, 201],
            [198, 184, 173, 222],
        ],
    ),
    (
        "grid",
        &GRID,
        E_RI3,
        &[
            [7, 220, 188, 0],
            [235, 206, 27, 9],
            [126, 103, 107, 59],
            [207, 198, 179, 233],
            [0, 0, 0, 0],
            [229, 19, 17, 0],
            [207, 198, 179, 233],
            [207, 198, 179, 233],
        ],
    ),
    (
        "grid",
        &GRID,
        E_RI0_BP0,
        &[
            [7, 198, 152, 0],
            [193, 139, 20, 6],
            [110, 87, 87, 33],
            [165, 142, 140, 150],
            [0, 0, 0, 0],
            [208, 19, 5, 0],
            [160, 136, 135, 135],
            [164, 140, 137, 145],
        ],
    ),
    (
        "grid",
        &GRID,
        E_RI3_BP0,
        &[
            [8, 198, 153, 0],
            [197, 169, 34, 20],
            [119, 96, 99, 47],
            [165, 142, 140, 150],
            [0, 0, 0, 0],
            [208, 21, 15, 0],
            [165, 142, 140, 150],
            [165, 142, 140, 150],
        ],
    ),
    (
        "grid",
        &GRID,
        E_RI0_K1,
        &[
            [7, 219, 187, 0],
            [221, 159, 17, 0],
            [117, 93, 92, 41],
            [207, 198, 179, 233],
            [0, 0, 0, 0],
            [229, 16, 3, 0],
            [169, 168, 177, 197],
            [198, 182, 171, 221],
        ],
    ),
];

/// The transforms of the rule for one source profile and one set of keys.
struct Proof {
    /// Applied in a row: one chain at RelativeColorimetric, else the first leg
    /// and the return leg.
    legs: Vec<Transform>,
}

/// The rule of item 6 with source `s`, proof `r`, output `d`: at RelativeColorimetric one
/// chain `[S, R, R, D]`; otherwise the ordinary link S → R with the object's intent (and
/// `keep` at Perceptual and Saturation), frozen, then `[frozen, R, D]` at
/// RelativeColorimetric. Every transform is 16 bit with the high-resolution precalculation.
fn proof(s: &Profile, model: Model, r: &Profile, d: &Profile, keys: Keys) -> Proof {
    let limits = Limits::default();
    let relative = options(Intent::RelativeColorimetric, keys.bpc);
    if keys.intent == Intent::RelativeColorimetric {
        let chain = Transform::chain(&[s, r, r, d], model, Model::Cmyk, &relative, &limits);
        return Proof {
            legs: vec![chain.unwrap()],
        };
    }
    let first_options = options(keys.intent, keys.bpc);
    let first = if keys.keep {
        Transform::new_preserving_black(
            s,
            model,
            r,
            Model::Cmyk,
            &first_options,
            BlackPreservation::KOnly,
            &limits,
        )
    } else {
        Transform::new(s, model, r, Model::Cmyk, &first_options, &limits)
    }
    .unwrap();
    let frozen = first.freeze(&limits).unwrap();
    let back = Transform::chain(&[&frozen, r, d], model, Model::Cmyk, &relative, &limits).unwrap();
    Proof {
        legs: vec![first, back],
    }
}

impl Proof {
    /// 16-bit output of the rule for 16-bit input. With two legs the frozen
    /// table already holds the first leg, so only the return leg is applied.
    fn apply(&self, input: &[u16]) -> [u16; 4] {
        let mut out = [0u16; 4];
        self.legs.last().unwrap().apply(input, &mut out).unwrap();
        out
    }
}

/// A source component as 16 bit.
fn unit(c: f64) -> u16 {
    (c * 65_535.0).floor() as u16
}

/// The 16-bit value gs keeps of a transform output.
fn cv(u: u16) -> u32 {
    let u = u32::from(u);
    let q = (u >> 1) - (u >> 13);
    2 * q + (q >> 11)
}

/// The `tiff32nc` sample of `cv`.
fn sample8(cv: u32) -> u8 {
    ((cv * 255 + 32_767) / 65_535) as u8
}

struct Table {
    srgb: Profile,
    iso: Profile,
    pso: Profile,
    built: HashMap<(bool, &'static str), Proof>,
}

impl Table {
    fn new() -> Table {
        Table {
            srgb: profile(SRGB),
            iso: profile(ISO),
            pso: profile(PSO),
            built: HashMap::new(),
        }
    }

    /// `cv` of a colour under the proof PSO with output ISO.
    fn cv(&mut self, color: Color, keys: Keys) -> [u32; 4] {
        let (cmyk, input): (bool, Vec<u16>) = match color {
            Color::Rgb(c) => (false, c.iter().map(|&c| unit(c)).collect()),
            Color::Cmyk(c) => (true, c.iter().map(|&c| unit(c)).collect()),
        };
        let (srgb, iso, pso) = (&self.srgb, &self.iso, &self.pso);
        let proof = self.built.entry((cmyk, keys.name)).or_insert_with(|| {
            if cmyk {
                proof(iso, Model::Cmyk, pso, iso, keys)
            } else {
                proof(srgb, Model::Rgb, pso, iso, keys)
            }
        });
        proof.apply(&input).map(cv)
    }
}

/// The proof table: every slot of the 21 gs rows is within 1 of 255 of the rule.
/// `cargo test -p ifpdf-icc --test chain proof_table -- --nocapture` prints it.
#[test]
fn proof_table() {
    let mut table = Table::new();
    let mut worst = 0u8;
    let mut off = Vec::new();
    for &(case, colors, keys, gs) in ROWS {
        assert_eq!(colors.len(), gs.len(), "{case} {}", keys.name);
        let mut line = Vec::new();
        for (slot, (&color, want)) in colors.iter().zip(gs).enumerate() {
            let got = table.cv(color, keys).map(sample8);
            let diff = (0..4).map(|i| got[i].abs_diff(want[i])).max().unwrap();
            worst = worst.max(diff);
            if diff > 1 {
                off.push(format!(
                    "{case} {} slot {slot}: {got:?}, gs {want:?}",
                    keys.name
                ));
            }
            line.push(format!("{},{},{},{}", got[0], got[1], got[2], got[3]));
        }
        println!("{case}\t{}\t{}", keys.name, line.join(" | "));
    }
    println!("largest difference from gs: {worst}");
    assert!(off.is_empty(), "{}", off.join("\n"));
}

/// The 16-bit values gs keeps for two colours under the proof PSO with output
/// ISO, at RelativeColorimetric and at Perceptual.
///
#[test]
fn proof_sixteen_bit() {
    let mut table = Table::new();
    let rgb = Color::Rgb([0.1, 0.9, 0.2]);
    let cmyk = Color::Cmyk([0.2, 0.7, 0.1, 0.3]);
    assert_eq!(table.cv(rgb, E_PROOF), [41_858, 2_694, 58_204, 0]);
    assert_eq!(table.cv(rgb, E_RI0), [38_857, 2_408, 56_303, 0]);
    assert_eq!(table.cv(cmyk, E_PROOF), [23_999, 48_753, 16_067, 8_069]);
    assert_eq!(table.cv(cmyk, E_RI0), [20_931, 48_283, 12_897, 5_001]);
}
