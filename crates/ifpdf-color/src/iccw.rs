//! Writing ICC v4.2 profiles for profiles built in code (brief S1-20, R8; `research/27` §8.3). Only
//! what they need: a header, `XYZ `, `curv` with one gamma and `mft2` (lut16) with linear curves.
//! The format — ICC.1:2010 (v4), §7 and §10.
//!
//! The header fields that lcms2 does not read in a conversion (date, creator, ID) are zeros: the
//! profile bytes are deterministic.

/// An s15Fixed16 number: ⌊v·65536 + ½⌋, most significant byte first.
///
/// Rounding, not the truncation of `icc::s15`: that rule (`research/23` §4.6) is how gs builds a
/// CalRGB and CalGray profile from the parameters of the file, while the gs mask profiles are
/// ready-made (`research/27` §8.3), their numbers are profile data. The Y row of the RGB mask by
/// rounding gives 20388, 41003, 4143 (of 65536), by truncation — each one less and 9 of the 2 304
/// RGB fills Z1 broken; a neighbour ±1/65536 of any of the three — 3–6 (`measurements.md`, 'Step
/// 3').
pub(crate) fn s15(v: f64) -> [u8; 4] {
    ((v * 65536.0 + 0.5).floor() as i32).to_be_bytes()
}

/// The illuminant and the white point D50 of the mask profiles: (0.9642; 1; 0.8249).
pub(crate) const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

/// A tag: the signature and the data (a type with a header).
pub(crate) struct Tag {
    pub sig: [u8; 4],
    pub data: Vec<u8>,
}

/// `XYZType` with one value.
pub(crate) fn xyz(v: [f64; 3]) -> Vec<u8> {
    let mut d = b"XYZ \0\0\0\0".to_vec();
    for c in v {
        d.extend_from_slice(&s15(c));
    }
    d
}

/// `curveType` with one value — gamma in u8Fixed8 (1.0 → 0x0100).
pub(crate) fn curv_gamma(gamma: f64) -> Vec<u8> {
    let mut d = b"curv\0\0\0\0".to_vec();
    d.extend_from_slice(&1u32.to_be_bytes());
    d.extend_from_slice(&((gamma * 256.0 + 0.5).floor() as u16).to_be_bytes());
    d.extend_from_slice(&[0, 0]);
    d
}

/// `lut16Type` (`mft2`): the identity matrix, the input and output curves are linear from two
/// points (0 and 65535), a grid of `grid` nodes per input; `clut` — the nodes, the first input
/// changes slowest, `outputs` values per node.
pub(crate) fn mft2(inputs: u8, outputs: u8, grid: u8, clut: &[u16]) -> Vec<u8> {
    let mut d = b"mft2\0\0\0\0".to_vec();
    d.extend_from_slice(&[inputs, outputs, grid, 0]);
    for e in [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
        d.extend_from_slice(&s15(e));
    }
    d.extend_from_slice(&2u16.to_be_bytes());
    d.extend_from_slice(&2u16.to_be_bytes());
    let linear = |d: &mut Vec<u8>, n: u8| {
        for _ in 0..n {
            d.extend_from_slice(&0u16.to_be_bytes());
            d.extend_from_slice(&u16::MAX.to_be_bytes());
        }
    };
    linear(&mut d, inputs);
    for v in clut {
        d.extend_from_slice(&v.to_be_bytes());
    }
    linear(&mut d, outputs);
    d
}

/// `parametricCurveType` (`para`) function 0: Y = X^γ (ICC.1:2022 §10.18), γ — s15Fixed16 with
/// rounding.
pub(crate) fn para_gamma(gamma: f64) -> Vec<u8> {
    let mut d = b"para\0\0\0\0".to_vec();
    d.extend_from_slice(&[0; 4]); // function 0 and reserved
    d.extend_from_slice(&s15(gamma));
    d
}

/// `parametricCurveType` (`para`) function 3: Y = (aX + b)^γ from X = d on, Y = cX below it
/// (ICC.1:2022 §10.18); the parameters are s15Fixed16 with rounding.
pub(crate) fn para_type3(gamma: f64, a: f64, b: f64, c: f64, d: f64) -> Vec<u8> {
    let mut data = b"para\0\0\0\0".to_vec();
    data.extend_from_slice(&[0, 3, 0, 0]); // function 3 and reserved
    for v in [gamma, a, b, c, d] {
        data.extend_from_slice(&s15(v));
    }
    data
}

/// `s15Fixed16ArrayType` (`sf32`) of a 3×3 matrix by rows (ICC.1:2022 §10.22; `chad` — §9.2.15).
pub(crate) fn sf32(m: &[[f64; 3]; 3]) -> Vec<u8> {
    let mut d = b"sf32\0\0\0\0".to_vec();
    for v in m.iter().flatten() {
        d.extend_from_slice(&s15(*v));
    }
    d
}

/// `multiLocalizedUnicodeType` (`mluc`) with one en-US record (ICC.1:2022 §10.15).
pub(crate) fn mluc(text: &str) -> Vec<u8> {
    let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut d = b"mluc\0\0\0\0".to_vec();
    d.extend_from_slice(&1u32.to_be_bytes());
    d.extend_from_slice(&12u32.to_be_bytes());
    d.extend_from_slice(b"enUS");
    d.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
    d.extend_from_slice(&28u32.to_be_bytes());
    d.extend_from_slice(&utf16);
    d
}

/// A v4.2 profile: the class, the data space, the PCS and the tags in order.
pub(crate) fn profile(class: &[u8; 4], space: &[u8; 4], pcs: &[u8; 4], tags: &[Tag]) -> Vec<u8> {
    profile_version(0x0420_0000, class, space, pcs, tags)
}

/// A profile of version `version` (a header field, ICC.1:2022 §7.2.4): the class, the data space,
/// the PCS and the tags in order.
pub(crate) fn profile_version(
    version: u32,
    class: &[u8; 4],
    space: &[u8; 4],
    pcs: &[u8; 4],
    tags: &[Tag],
) -> Vec<u8> {
    let table = 4 + 12 * tags.len();
    let mut offsets = Vec::with_capacity(tags.len());
    let mut at = 128 + table;
    for t in tags {
        offsets.push(at);
        at += t.data.len().div_ceil(4) * 4;
    }
    let size = at;
    let mut p = Vec::with_capacity(size);
    p.extend_from_slice(&(size as u32).to_be_bytes());
    p.extend_from_slice(&[0; 4]); // CMM
    p.extend_from_slice(&version.to_be_bytes()); // version
    p.extend_from_slice(class);
    p.extend_from_slice(space);
    p.extend_from_slice(pcs);
    p.extend_from_slice(&[0; 12]); // date and time
    p.extend_from_slice(b"acsp");
    p.extend_from_slice(&[0; 4]); // platform
    p.extend_from_slice(&[0; 4]); // flags
    p.extend_from_slice(&[0; 4]); // device manufacturer
    p.extend_from_slice(&[0; 4]); // device model
    p.extend_from_slice(&[0; 8]); // attributes
    p.extend_from_slice(&[0; 4]); // intent
    for c in D50 {
        p.extend_from_slice(&s15(c));
    }
    p.extend_from_slice(&[0; 4]); // creator
    p.extend_from_slice(&[0; 16]); // ID
    p.extend_from_slice(&[0; 28]); // reserved
    p.extend_from_slice(&(tags.len() as u32).to_be_bytes());
    for (t, off) in tags.iter().zip(&offsets) {
        p.extend_from_slice(&t.sig);
        p.extend_from_slice(&(*off as u32).to_be_bytes());
        p.extend_from_slice(&(t.data.len() as u32).to_be_bytes());
    }
    for t in tags {
        p.extend_from_slice(&t.data);
        p.resize(p.len().div_ceil(4) * 4, 0);
    }
    p
}
