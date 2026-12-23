//! ICC without lcms (§4.3, §4.6, measurements L1, L2): a v4 profile for CalRGB and CalGray, an lcms
//! input for Lab. By the standard: Lab relative to `/WhitePoint` and the Cal profile v4.4 — a
//! linear Bradford to D50 (ICC.1:2022 §6.2.1, Annex E); the earlier rules (CAT02, gamma by
//! truncation, Lab always D50) — the gs rules of the kinds Ts2, Ts3.

/// An s15Fixed16 number from float (§4.6): negative — 0; the high word — ⌊v⌋, the low one — ⌊(v −
/// ⌊v⌋)·65536⌋ in float; truncation, without rounding.
pub(crate) fn s15(v: f32) -> [u8; 4] {
    if v.is_nan() || v <= 0.0 {
        return [0; 4];
    }
    let whole = v.floor();
    let fraction = ((v - whole) * 65536.0).floor();
    let word = ((whole as u32 & 0xFFFF) << 16) | (fraction as u32 & 0xFFFF);
    word.to_be_bytes()
}

/// D50 (§4.6).
const D50: [f32; 3] = [0.9642, 1.0, 0.8249];

/// CAT02 (§4.6); the inverse — four decimal places (§4.6).
const M02: [[f32; 3]; 3] = [
    [0.7328, 0.4296, -0.1624],
    [-0.7036, 1.6975, 0.0061],
    [0.0030, 0.0136, 0.9834],
];
const M02_INVERSE: [[f32; 3]; 3] = [
    [1.0961, -0.2789, 0.1827],
    [0.4544, 0.4735, 0.0721],
    [-0.0096, -0.0057, 1.0153],
];

fn apply(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn product(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let columns = [
        [b[0][0], b[1][0], b[2][0]],
        [b[0][1], b[1][1], b[2][1]],
        [b[0][2], b[1][2], b[2][2]],
    ];
    a.map(|row| columns.map(|column| row[0] * column[0] + row[1] * column[1] + row[2] * column[2]))
}

/// Adaptation to D50 (§4.6): M = M02⁻¹ · diag(L_D50 / L_W) · M02, in float; a component L_W ≤ 0 —
/// the factor 1.
fn adaptation(white: [f32; 3]) -> [[f32; 3]; 3] {
    let factor = |lw: f32, ld: f32| if lw <= 0.0 { 1.0 } else { ld / lw };
    let [l0, l1, l2] = apply(&M02, white);
    let [d0, d1, d2] = apply(&M02, D50);
    let [r0, r1, r2] = M02;
    let (s0, s1, s2) = (factor(l0, d0), factor(l1, d1), factor(l2, d2));
    let scaled = [r0.map(|v| v * s0), r1.map(|v| v * s1), r2.map(|v| v * s2)];
    product(&M02_INVERSE, &scaled)
}

/// The parameters of CalRGB or CalGray (§4.6). CalGray has one gamma and no matrix.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cal {
    pub white: [f32; 3],
    pub black: [f32; 3],
    pub gamma: Vec<f32>,
    /// `/Matrix` CalRGB: Xa Ya Za Xb Yb Zb Xc Yc Zc.
    pub matrix: Option<[f32; 9]>,
}

fn xyz(v: [f32; 3]) -> Vec<u8> {
    let mut out = b"XYZ \0\0\0\0".to_vec();
    for value in v {
        out.extend_from_slice(&s15(value));
    }
    out
}

/// `curv` with one gamma value u8Fixed8 = ⌊γ·256⌋ (truncation).
fn curve(gamma: f32) -> Vec<u8> {
    let value = (gamma * 256.0).floor().clamp(0.0, 65535.0) as u16;
    let mut out = b"curv\0\0\0\0".to_vec();
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&value.to_be_bytes());
    out
}

/// An ICC v4.2 profile of class `scnr`, PCS `XYZ `, by the rule of §4.6 — the gs rule of the kind
/// Ts3 (`cal_gs`): CAT02, gamma u8Fixed8 by truncation, `bkpt`.
pub(crate) fn cal_profile_gs(cal: &Cal) -> Vec<u8> {
    let m = adaptation(cal.white);
    let mut tags: Vec<([u8; 4], Vec<u8>)> =
        vec![(*b"wtpt", xyz(D50)), (*b"bkpt", xyz(apply(&m, cal.black)))];
    let space: &[u8; 4] = match &cal.matrix {
        Some(matrix) => {
            let [xa, ya, za, xb, yb, zb, xc, yc, zc] = *matrix;
            tags.push((*b"rXYZ", xyz(apply(&m, [xa, ya, za]))));
            tags.push((*b"gXYZ", xyz(apply(&m, [xb, yb, zb]))));
            tags.push((*b"bXYZ", xyz(apply(&m, [xc, yc, zc]))));
            for (sig, k) in [(*b"rTRC", 0), (*b"gTRC", 1), (*b"bTRC", 2)] {
                tags.push((sig, curve(cal.gamma.get(k).copied().unwrap_or(1.0))));
            }
            b"RGB "
        }
        None => {
            tags.push((*b"kTRC", curve(cal.gamma.first().copied().unwrap_or(1.0))));
            b"GRAY"
        }
    };
    let table = 4 + 12 * tags.len();
    let mut data = Vec::new();
    let mut entries = Vec::new();
    for (sig, body) in &tags {
        let offset = 128 + table + data.len();
        entries.extend_from_slice(sig);
        entries.extend_from_slice(&(offset as u32).to_be_bytes());
        entries.extend_from_slice(&(body.len() as u32).to_be_bytes());
        data.extend_from_slice(body);
        while data.len() % 4 != 0 {
            data.push(0);
        }
    }
    let size = 128 + table + data.len();
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&(size as u32).to_be_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&0x0420_0000u32.to_be_bytes());
    out.extend_from_slice(b"scnr");
    out.extend_from_slice(space);
    out.extend_from_slice(b"XYZ ");
    out.extend_from_slice(&[0; 12]);
    out.extend_from_slice(b"acsp");
    out.extend_from_slice(&[0; 24]);
    out.extend_from_slice(&3u32.to_be_bytes());
    for value in D50 {
        out.extend_from_slice(&s15(value));
    }
    out.resize(128, 0);
    out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
    out.extend_from_slice(&entries);
    out.extend_from_slice(&data);
    out
}

/// The PCS white D50 (ICC.1:2022 §7.2.16).
pub(crate) const PCS_D50: [f64; 3] = [0.9642, 1.0, 0.8249];

/// A white point exactly equal to the PCS D50: the numbers as they were read from the file against
/// the constants of §7.2.16; there is no 'almost D50' tolerance. The f32 values are compared as
/// read from the file, without conversion to f64 and without rounding: `/WhitePoint [0.9642 1
/// 0.8249]` — the short path, `[0.96422 1 0.82521]` — Bradford
/// (`ifpdf-render/tests/color_standard.rs`, `lab_near_d50_is_adapted`).
pub(crate) fn is_d50(white: [f32; 3]) -> bool {
    white == [0.9642, 1.0, 0.8249]
}

/// The Bradford cone matrix (ICC.1:2022 Annex E, (E.1)).
const BRADFORD: [[f64; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

fn apply64(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn product64(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let columns = [
        [b[0][0], b[1][0], b[2][0]],
        [b[0][1], b[1][1], b[2][1]],
        [b[0][2], b[1][2], b[2][2]],
    ];
    a.map(|row| columns.map(|column| row[0] * column[0] + row[1] * column[1] + row[2] * column[2]))
}

/// The 3×3 inverse (adjugate over the determinant); for Bradford the determinant ≈ 2.2.
fn inverse64(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let [[a, b, c], [d, e, f], [g, h, i]] = *m;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    [
        [e * i - f * h, c * h - b * i, b * f - c * e],
        [f * g - d * i, a * i - c * g, c * d - a * f],
        [d * h - e * g, b * g - a * h, a * e - b * d],
    ]
    .map(|row| row.map(|v| v / det))
}

/// A linear Bradford from the white `white` to the PCS D50 (ICC.1:2022 §6.2.1, (E.2)): M = B⁻¹ ·
/// diag(ρ_D50 / ρ_W) · B, in double. A cone response of the white that is not positive or not
/// finite (a broken `/WhitePoint`) — the factor 1, as in the earlier rule.
pub(crate) fn bradford(white: [f64; 3]) -> [[f64; 3]; 3] {
    let source = apply64(&BRADFORD, white);
    let target = apply64(&BRADFORD, PCS_D50);
    let factor = |w: f64, d: f64| {
        if w.is_finite() && w > 0.0 { d / w } else { 1.0 }
    };
    let s = [
        factor(source[0], target[0]),
        factor(source[1], target[1]),
        factor(source[2], target[2]),
    ];
    let [r0, r1, r2] = BRADFORD;
    let scaled = [
        r0.map(|v| v * s[0]),
        r1.map(|v| v * s[1]),
        r2.map(|v| v * s[2]),
    ];
    product64(&inverse64(&BRADFORD), &scaled)
}

/// Lab relative to `/WhitePoint` (ISO 32000-2 §8.6.5.4): the white and its Bradford adaptation to
/// D50.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LabWhite {
    white: [f64; 3],
    adapt: [[f64; 3]; 3],
}

impl LabWhite {
    pub(crate) fn new(white: [f32; 3]) -> LabWhite {
        let white = white.map(f64::from);
        LabWhite {
            white,
            adapt: bradford(white),
        }
    }

    /// L\*, a\*, b\* of the space → Lab D50 PCS: clamping to `/Range` (L — to [0, 100]) in the
    /// units of the space, XYZ by the white (§8.6.5.4), Bradford to D50, Lab relative to the PCS
    /// white (ICC.1:2022 Annex A); after the adaptation `/Range` does not apply.
    pub(crate) fn d50(&self, lab: [f32; 3], a: (f32, f32), b: (f32, f32)) -> [f32; 3] {
        let clamp = |v: f32, (lo, hi): (f32, f32)| {
            if v < lo {
                lo
            } else if v > hi {
                hi
            } else {
                v
            }
        };
        let l = f64::from(clamp(lab[0], (0.0, 100.0)));
        let a = f64::from(clamp(lab[1], a));
        let b = f64::from(clamp(lab[2], b));
        // §8.6.5.4: M = (L + 16)/116, L = M + a/500, N = M − b/200; g(x) = x³ for x ≥ 6/29,
        // otherwise 108/841·(x − 4/29).
        let g = |x: f64| {
            if x >= 6.0 / 29.0 {
                x * x * x
            } else {
                108.0 / 841.0 * (x - 4.0 / 29.0)
            }
        };
        let m = (l + 16.0) / 116.0;
        let xyz = [
            self.white[0] * g(m + a / 500.0),
            self.white[1] * g(m),
            self.white[2] * g(m - b / 200.0),
        ];
        let d50 = apply64(&self.adapt, xyz);
        // The inverse of g: f(t) = t^(1/3) for t > (6/29)³, otherwise 841/108·t + 4/29.
        let f = |t: f64| {
            if t > (6.0f64 / 29.0).powi(3) {
                t.cbrt()
            } else {
                841.0 / 108.0 * t + 4.0 / 29.0
            }
        };
        let [fx, fy, fz] = [
            f(d50[0] / PCS_D50[0]),
            f(d50[1] / PCS_D50[1]),
            f(d50[2] / PCS_D50[2]),
        ];
        [
            (116.0 * fy - 16.0) as f32,
            (500.0 * (fx - fy)) as f32,
            (200.0 * (fy - fz)) as f32,
        ]
    }
}

/// The CalRGB or CalGray profile by the standard (ISO 32000-2 §8.6.5.2–§8.6.5.3 → ICC.1:2022):
/// v4.4, class `scnr`, PCS `XYZ `; the tags of §8.2 and §8.4.3/§8.4.4 — `desc`, `cprt`, `wtpt`
/// (D50, §9.2.36), `chad` (Bradford, when the white is not D50, §9.2.15), `rXYZ`/`gXYZ`/`bXYZ` —
/// the columns of `/Matrix` adapted by Bradford, and the TRC (`kTRC` for CalGray) —
/// `parametricCurveType` function 0 (§10.18) with the gamma; the numbers — s15Fixed16 with
/// rounding, negative ones are kept. There is no `bkpt` (neither ICC.1:2022 nor ICC.1:2010 has such
/// a tag), `/BlackPoint` does not go into the profile. Open within the crate: part 7 needs it too
/// (test RGB and Gray profiles).
pub(crate) fn cal_profile(cal: &Cal) -> Vec<u8> {
    use crate::iccw::{Tag, mluc, para_gamma, profile_version, sf32, xyz};
    let d50 = is_d50(cal.white);
    let adapt = bradford(cal.white.map(f64::from));
    let column = |v: [f32; 3]| xyz(apply64(&adapt, v.map(f64::from)));
    let trc = |k: usize| {
        let gamma = f64::from(cal.gamma.get(k).copied().unwrap_or(1.0));
        para_gamma(if gamma.is_finite() && gamma > 0.0 {
            gamma
        } else {
            0.0
        })
    };
    let rgb = cal.matrix.is_some();
    let mut tags = vec![
        Tag {
            sig: *b"desc",
            data: mluc(if rgb { "PDF CalRGB" } else { "PDF CalGray" }),
        },
        Tag {
            sig: *b"cprt",
            data: mluc("No copyright, use freely"),
        },
        Tag {
            sig: *b"wtpt",
            data: xyz(PCS_D50),
        },
    ];
    if !d50 {
        tags.push(Tag {
            sig: *b"chad",
            data: sf32(&adapt),
        });
    }
    let space: &[u8; 4] = match &cal.matrix {
        Some(matrix) => {
            let [xa, ya, za, xb, yb, zb, xc, yc, zc] = *matrix;
            for (sig, v) in [
                (*b"rXYZ", [xa, ya, za]),
                (*b"gXYZ", [xb, yb, zb]),
                (*b"bXYZ", [xc, yc, zc]),
            ] {
                tags.push(Tag {
                    sig,
                    data: column(v),
                });
            }
            for (sig, k) in [(*b"rTRC", 0), (*b"gTRC", 1), (*b"bTRC", 2)] {
                tags.push(Tag { sig, data: trc(k) });
            }
            b"RGB "
        }
        None => {
            tags.push(Tag {
                sig: *b"kTRC",
                data: trc(0),
            });
            b"GRAY"
        }
    };
    profile_version(0x0440_0000, b"scnr", space, b"XYZ ", &tags)
}

/// The lcms input of the Lab space and of ICCBased with a Lab profile (§4.3): L in [0, 100], a and
/// b — in their range; u₀ = ⌊L·65535/100⌋, u₁ = ⌊f64(f32(a + 128))/255·65535⌋, u₂ likewise — the
/// sum in float, the rest in double. The second — a value outside the lcms Lab encoding (a range
/// wider than [−128, 127]): clamped, outside the reference.
///
pub(crate) fn lab_input(lab: [f32; 3], a: (f32, f32), b: (f32, f32)) -> ([u16; 3], bool) {
    let clamp = |v: f32, (lo, hi): (f32, f32)| {
        if v < lo {
            lo
        } else if v > hi {
            hi
        } else {
            v
        }
    };
    let l = f64::from(clamp(lab[0], (0.0, 100.0)));
    let a = f64::from(clamp(lab[1], a) + 128.0);
    let b = f64::from(clamp(lab[2], b) + 128.0);
    let u0 = (l * 65535.0 / 100.0).floor();
    let u1 = (a / 255.0 * 65535.0).floor();
    let u2 = (b / 255.0 * 65535.0).floor();
    let outside = [u0, u1, u2].iter().any(|u| !(0.0..=65535.0).contains(u));
    let word = |u: f64| u.clamp(0.0, 65535.0) as u16;
    ([word(u0), word(u1), word(u2)], outside)
}

/// Lab as the alternate (§2.3 item 3, measurement L1): f32(L/100), f32(f32(a + 128)/255), f32(f32(b
/// + 128)/255) — each operation in float, after clamping to the Lab range.
pub(crate) fn lab_alternate(lab: [f32; 3], a: (f32, f32), b: (f32, f32)) -> [f32; 3] {
    let clamp = |v: f32, (lo, hi): (f32, f32)| {
        if v < lo {
            lo
        } else if v > hi {
            hi
        } else {
            v
        }
    };
    let l = clamp(lab[0], (0.0, 100.0));
    let a = clamp(lab[1], a);
    let b = clamp(lab[2], b);
    [l / 100.0, (a + 128.0) / 255.0, (b + 128.0) / 255.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// s15Fixed16 by truncation (§4.6): 0.9642 → 0x0000F6D5 (0.96420288… by rounding would give
    /// F6D6).
    #[test]
    fn s15_truncates() {
        assert_eq!(s15(1.0), [0, 1, 0, 0]);
        assert_eq!(s15(-0.5), [0; 4]);
        let word = u32::from_be_bytes(s15(0.9642));
        assert_eq!(word, (0.9642f32 * 65536.0).floor() as u32);
        assert_eq!(u32::from_be_bytes(s15(1.5)), 0x0001_8000);
    }

    fn word(bytes: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    /// A tag by signature: (offset, length).
    fn tag(bytes: &[u8], sig: &[u8; 4]) -> Option<(usize, usize)> {
        let count = word(bytes, 128) as usize;
        (0..count).find_map(|i| {
            let at = 132 + 12 * i;
            (&bytes[at..at + 4] == sig)
                .then(|| (word(bytes, at + 4) as usize, word(bytes, at + 8) as usize))
        })
    }

    /// The CalRGB and CalGray profile (§4.6): a v4.2 header `scnr`, PCS `XYZ `, intent 3, D50
    /// illuminant; tags and numbers by the rule; lcms reads it.
    #[test]
    fn cal_profile_by_rule() {
        let white = [0.9505, 1.0, 1.089];
        let rgb = cal_profile_gs(&Cal {
            white,
            black: [0.01, 0.02, 0.03],
            gamma: vec![2.2, 1.8, 1.0],
            matrix: Some([
                0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505,
            ]),
        });
        let gray = cal_profile_gs(&Cal {
            white,
            black: [0.0; 3],
            gamma: vec![2.2],
            matrix: None,
        });
        for (bytes, space, model, tags) in [
            (
                &rgb,
                b"RGB ",
                ifpdf_icc::ColorSpace::Rgb,
                &[
                    "wtpt", "bkpt", "rXYZ", "gXYZ", "bXYZ", "rTRC", "gTRC", "bTRC",
                ][..],
            ),
            (
                &gray,
                b"GRAY",
                ifpdf_icc::ColorSpace::Gray,
                &["wtpt", "bkpt", "kTRC"][..],
            ),
        ] {
            assert_eq!(word(bytes, 0) as usize, bytes.len());
            assert_eq!(word(bytes, 8), 0x0420_0000);
            assert_eq!(&bytes[12..16], b"scnr");
            assert_eq!(&bytes[16..20], space);
            assert_eq!(&bytes[20..24], b"XYZ ");
            assert_eq!(&bytes[36..40], b"acsp");
            assert_eq!(word(bytes, 64), 3);
            assert_eq!(
                &bytes[68..80],
                [s15(0.9642), s15(1.0), s15(0.8249)].concat()
            );
            for name in tags {
                let sig: [u8; 4] = name.as_bytes().try_into().unwrap();
                let (at, len) = tag(bytes, &sig).unwrap_or_else(|| panic!("tag {name}"));
                assert!(at % 4 == 0 && at + len <= bytes.len(), "{name}");
            }
            let profile = ifpdf_icc::Profile::from_bytes(bytes, &ifpdf_icc::Limits::default())
                .expect("lcms reads the built profile");
            assert_eq!(profile.color_space(), model);
            assert_eq!(profile.pcs(), ifpdf_icc::ColorSpace::Xyz);
        }
        // Gamma — u8Fixed8 by truncation: ⌊2.2·256⌋ = 563, ⌊1.8·256⌋ = 460.
        let (at, _) = tag(&rgb, b"rTRC").unwrap();
        assert_eq!(&rgb[at..at + 14], b"curv\0\0\0\0\0\0\0\x01\x02\x33");
        let (at, _) = tag(&rgb, b"gTRC").unwrap();
        assert_eq!(&rgb[at + 12..at + 14], 460u16.to_be_bytes());
        // wtpt — D50; bkpt — the adapted black point, negative → 0.
        let (at, _) = tag(&gray, b"wtpt").unwrap();
        assert_eq!(
            &gray[at + 8..at + 20],
            [s15(0.9642), s15(1.0), s15(0.8249)].concat()
        );
        let (at, _) = tag(&gray, b"bkpt").unwrap();
        assert_eq!(&gray[at + 8..at + 20], [0u8; 12]);
        // rXYZ — M applied to the first column of /Matrix.
        let m = adaptation(white);
        let (at, _) = tag(&rgb, b"rXYZ").unwrap();
        let column = apply(&m, [0.4124, 0.2126, 0.0193]);
        assert_eq!(&rgb[at + 8..at + 20], column.map(s15).concat());
    }

    /// The Cal profile by the standard: lcms parses it, version 4.4, PCS XYZ; tags — `desc`,
    /// `cprt`, `wtpt`, `chad` only when the white is not D50, colourants and TRC (`kTRC` for
    /// CalGray), there is no `bkpt`; gamma `para` of function 0 — s15Fixed16 with rounding (2.2 →
    /// 144179 = 2.199997; ICC.1:2022 §10.18). The `chad` bytes are the computed Bradford, the
    /// colourants — the same on the columns of `/Matrix`, s15Fixed16 (§4.6) with rounding; for a
    /// matrix with a negative `Za` the negative is kept.
    ///
    #[test]
    fn cal_profile_standard_tags() {
        let d65 = [0.9505, 1.0, 1.089];
        let rgb = |white| Cal {
            white,
            black: [0.01, 0.02, 0.03],
            gamma: vec![2.2; 3],
            matrix: Some([
                0.4124, 0.2126, -0.05, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505,
            ]),
        };
        let gray = |white| Cal {
            white,
            black: [0.0; 3],
            gamma: vec![2.2],
            matrix: None,
        };
        let fixed = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
        let tags = |bytes: &[u8]| -> String {
            (0..word(bytes, 128) as usize)
                .map(|i| String::from_utf8_lossy(&bytes[132 + 12 * i..136 + 12 * i]).into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        for (cal, want) in [
            (
                rgb(d65),
                "desc cprt wtpt chad rXYZ gXYZ bXYZ rTRC gTRC bTRC",
            ),
            (rgb(D50), "desc cprt wtpt rXYZ gXYZ bXYZ rTRC gTRC bTRC"),
            (gray(d65), "desc cprt wtpt chad kTRC"),
            (gray(D50), "desc cprt wtpt kTRC"),
        ] {
            let bytes = cal_profile(&cal);
            let profile = ifpdf_icc::Profile::from_bytes(&bytes, &ifpdf_icc::Limits::default())
                .expect("lcms reads the Cal profile");
            let (at, _) = tag(
                &bytes,
                if cal.matrix.is_some() {
                    b"rTRC"
                } else {
                    b"kTRC"
                },
            )
            .expect("TRC");
            assert_eq!(
                (
                    tags(&bytes),
                    word(&bytes, 8),
                    profile.pcs(),
                    &bytes[at..at + 16]
                ),
                (
                    want.to_string(),
                    0x0440_0000,
                    ifpdf_icc::ColorSpace::Xyz,
                    &[&b"para\0\0\0\0\0\0\0\0"[..], &144_179u32.to_be_bytes()].concat()[..]
                )
            );
            let adapt = bradford(cal.white.map(f64::from));
            if let Some((at, len)) = tag(&bytes, b"chad") {
                let want: Vec<u8> = adapt.iter().flatten().flat_map(|&v| fixed(v)).collect();
                assert_eq!(
                    (&bytes[at..at + 8], &bytes[at + 8..at + len]),
                    (&b"sf32\0\0\0\0"[..], &want[..])
                );
            }
            if let Some(matrix) = cal.matrix {
                let mut negative = false;
                for (sig, k) in [(b"rXYZ", 0), (b"gXYZ", 3), (b"bXYZ", 6)] {
                    let column = [matrix[k], matrix[k + 1], matrix[k + 2]].map(f64::from);
                    let v = apply64(&adapt, column);
                    negative |= v.iter().any(|&c| c < 0.0);
                    let (at, len) = tag(&bytes, sig).expect("colourant");
                    let want: Vec<u8> = v.iter().flat_map(|&c| fixed(c)).collect();
                    assert_eq!(
                        (&bytes[at..at + 8], &bytes[at + 8..at + len]),
                        (&b"XYZ \0\0\0\0"[..], &want[..]),
                        "{}",
                        String::from_utf8_lossy(sig)
                    );
                }
                assert!(
                    negative,
                    "a colourant with a negative number after adaptation"
                );
            }
        }
    }

    /// M02⁻¹ — four decimal places, as in gs, not the exact inverse: the product with M02 is not
    /// the identity (rollback A2 'exact inverse' distinguishes this).
    #[test]
    fn inverse_is_rounded() {
        let identity = product(&M02_INVERSE, &M02);
        let off: f32 = identity
            .iter()
            .enumerate()
            .map(|(i, row)| (row[i] - 1.0).abs())
            .sum();
        assert!(off > 1e-5, "{off}");
    }

    /// The adaptation of the D50 white point — identity within float accuracy.
    #[test]
    fn adaptation_of_d50_is_near_identity() {
        let m = adaptation(D50);
        for (i, row) in m.iter().enumerate() {
            for (j, &value) in row.iter().enumerate() {
                let expected = if i == j { 1.0 } else { 0.0 };
                assert!((value - expected).abs() < 2e-3, "{i},{j}: {value}");
            }
        }
    }

    /// Scene 17 (a), PSO → CalRGB v4.4 (a relation, no constants): at Perceptual and Saturation
    /// the bypass link to the built profile equals the same link with version 2.1 bytes of the
    /// destination (lcms2 forces black point compensation only on a version 4 destination); the
    /// lcms flag link differs on the same grid, so the pair has a black point effect.
    ///
    #[test]
    fn cal_v4_bypass_equals_version_2_destination() {
        use ifpdf_icc::{BpcMode, Intent, Limits, Model, Options, Precalc, Profile, Transform};
        let pso = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"),
        )
        .unwrap();
        let cal = cal_profile(&Cal {
            white: [0.9505, 1.0, 1.089],
            black: [0.0; 3],
            gamma: vec![2.2; 3],
            matrix: Some([
                0.4124, 0.2126, 0.0193, 0.3576, 0.7152, 0.1192, 0.1805, 0.0722, 0.9505,
            ]),
        });
        assert_eq!(cal[8], 4, "a version 4 profile");
        let mut v2 = cal.clone();
        v2[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
        let limits = Limits::default();
        let profile = |bytes: &[u8]| Profile::from_bytes(bytes, &limits).unwrap();
        let (src, cal4, cal2) = (profile(&pso), profile(&cal), profile(&v2));
        let steps = [0u16, 16384, 32768, 49152, 65535];
        let mut input = Vec::new();
        for c in steps {
            for m in steps {
                for y in steps {
                    for k in steps {
                        input.extend([c, m, y, k]);
                    }
                }
            }
        }
        let run = |dst: &Profile, intent, mode| {
            let options = Options {
                intent,
                black_point_compensation: false,
                precalc: Precalc::High,
            };
            let link =
                Transform::with_bpc(&src, Model::Cmyk, dst, Model::Rgb, &options, mode, &limits)
                    .unwrap();
            let mut out = vec![0u16; input.len() / 4 * 3];
            link.apply(&input, &mut out).unwrap();
            out
        };
        for intent in [Intent::Perceptual, Intent::Saturation] {
            let bypass = run(&cal4, intent, BpcMode::None);
            assert_eq!(bypass, run(&cal2, intent, BpcMode::None), "{intent:?}");
            assert_ne!(
                bypass,
                run(&cal4, intent, BpcMode::Lcms),
                "{intent:?}: effect"
            );
        }
    }
}
