//! The wide RGB of the 16-bit composite: the primaries of Rec.2020 (ITU-R BT.2020-2, Table 3), the
//! white D65 adapted to the D50 of the ICC connection space by the linear Bradford transform
//! (ICC.1:2022, Annex E), the curve of sRGB (IEC 61966-2-1). The profile and the matrix from sRGB
//! both follow from the constants below.
use std::sync::OnceLock;

use crate::iccw::{self, D50, Tag};

type V3 = [f64; 3];
type M3 = [V3; 3];

/// The chromaticities (x, y) of red, green and blue of Rec.2020.
const PRIMARIES: [[f64; 2]; 3] = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]];
/// Those of sRGB (IEC 61966-2-1).
const SRGB: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
/// The white of both, D65.
const D65: [f64; 2] = [0.3127, 0.3290];
/// The linear Bradford cone matrix (ICC.1:2022, Annex E).
const BRADFORD: M3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

/// XYZ with Y = 1 of a chromaticity.
fn xyz([x, y]: [f64; 2]) -> V3 {
    [x / y, 1.0, (1.0 - x - y) / y]
}

fn times(m: &M3, v: V3) -> V3 {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn transposed([a, b, c]: M3) -> M3 {
    [[a[0], b[0], c[0]], [a[1], b[1], c[1]], [a[2], b[2], c[2]]]
}

/// `a` · `b`.
fn product(a: &M3, b: M3) -> M3 {
    transposed(transposed(b).map(|column| times(a, column)))
}

fn inverse([a, b, c]: M3) -> M3 {
    let cross = |u: V3, v: V3| {
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    };
    let [bc, ca, ab] = [cross(b, c), cross(c, a), cross(a, b)];
    let whole = a[0] * bc[0] + a[1] * bc[1] + a[2] * bc[2];
    transposed([bc, ca, ab].map(|column| column.map(|v| v / whole)))
}

/// Linear RGB → XYZ under D65: the primaries are the columns, scaled to add up to the white.
fn to_xyz(primaries: [[f64; 2]; 3]) -> M3 {
    let columns = transposed(primaries.map(xyz));
    let scale = times(&inverse(columns), xyz(D65));
    columns.map(|row| [row[0] * scale[0], row[1] * scale[1], row[2] * scale[2]])
}

/// XYZ under D65 → XYZ under the D50 of the connection space.
fn adaptation() -> M3 {
    let [from, to] = [xyz(D65), D50].map(|white| times(&BRADFORD, white));
    let scale = [to[0] / from[0], to[1] / from[1], to[2] / from[2]];
    let [a, b, c] = BRADFORD;
    let scaled = [
        a.map(|v| v * scale[0]),
        b.map(|v| v * scale[1]),
        c.map(|v| v * scale[2]),
    ];
    product(&inverse(BRADFORD), scaled)
}

/// The wide RGB as an ICC profile (version 4, matrix and curves), built once. The colorants, as
/// the profile rounds them, add up to its D50, so paper is (1, 1, 1) and greys stay neutral.
pub fn profile() -> &'static [u8] {
    static WIDE: OnceLock<Vec<u8>> = OnceLock::new();
    WIDE.get_or_init(|| {
        let round = |v: f64| (v * 65536.0 + 0.5).floor();
        let adaptation = adaptation();
        let [red, _, blue] =
            transposed(product(&adaptation, to_xyz(PRIMARIES))).map(|c| c.map(round));
        let white = D50.map(round);
        // Green is what red and blue leave of the white, so the roundings cannot tint paper.
        let green = [
            white[0] - red[0] - blue[0],
            white[1] - red[1] - blue[1],
            white[2] - red[2] - blue[2],
        ];
        let colorant = |v: V3| iccw::xyz(v.map(|v| v / 65536.0));
        let curve = || iccw::para_type3(2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045);
        let tags = [
            (
                b"desc",
                iccw::mluc("ifPDF wide RGB (Rec.2020 primaries, sRGB curve)"),
            ),
            (b"cprt", iccw::mluc("ifPDF Engine, public domain")),
            (b"wtpt", iccw::xyz(D50)),
            (b"chad", iccw::sf32(&adaptation)),
            (b"rXYZ", colorant(red)),
            (b"gXYZ", colorant(green)),
            (b"bXYZ", colorant(blue)),
            (b"rTRC", curve()),
            (b"gTRC", curve()),
            (b"bTRC", curve()),
        ]
        .map(|(sig, data)| Tag { sig: *sig, data });
        iccw::profile(b"mntr", b"RGB ", b"XYZ ", &tags)
    })
}

/// An encoded value 0…1 in linear light.
fn linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        libm::pow((v + 0.055) / 1.055, 2.4)
    }
}

/// A word of the wide RGB in linear light, 0…1.
pub fn light(word: u16) -> f64 {
    linear(f64::from(word) / 65535.0)
}

/// The word of the wide RGB nearest to a value in linear light, cut to 0…1.
pub fn word(light: f64) -> u16 {
    let v = light.clamp(0.0, 1.0);
    let v = if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * libm::pow(v, 1.0 / 2.4) - 0.055
    };
    (v * 65535.0 + 0.5) as u16
}

/// An sRGB colour, encoded, 0…1 a channel, as words of the wide RGB. A value outside 0…1 is cut to
/// it; NaN reads as 0.
pub fn from_srgb(rgb: [f32; 3]) -> [u16; 3] {
    static MATRIX: OnceLock<M3> = OnceLock::new();
    // Both spaces have the white D65, so the adaptation cancels out.
    let matrix = MATRIX.get_or_init(|| product(&inverse(to_xyz(PRIMARIES)), to_xyz(SRGB)));
    let rgb = rgb.map(|v| {
        if v.is_nan() {
            0.0
        } else {
            linear(f64::from(v).clamp(0.0, 1.0))
        }
    });
    times(matrix, rgb).map(word)
}
