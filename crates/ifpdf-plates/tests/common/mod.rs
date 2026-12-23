//! Readers of the gs fixtures in `tests/data/onebit/`, shared by `onebit.rs` and
//! `halftone.rs`.
#![allow(dead_code)]

use std::collections::BTreeMap;

pub const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/onebit/");

pub fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{DATA}{name}")).expect(name)
}

/// The tags of the first IFD of a classic TIFF (TIFF 6.0, section 2): SHORT, LONG and RATIONAL
/// values; other types are kept by key with no values.
pub fn tags(t: &[u8]) -> BTreeMap<u16, Vec<u32>> {
    let le = &t[..2] == b"II";
    let u16_at = |at: usize| {
        let b = [t[at], t[at + 1]];
        if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    };
    let u32_at = |at: usize| {
        let b: [u8; 4] = t[at..at + 4].try_into().unwrap();
        if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    };
    let ifd = u32_at(4) as usize;
    let mut out = BTreeMap::new();
    for i in 0..usize::from(u16_at(ifd)) {
        let e = ifd + 2 + 12 * i;
        let (kind, count) = (u16_at(e + 2), u32_at(e + 4) as usize);
        let (size, n) = match kind {
            3 => (2, count),
            4 => (4, count),
            5 => (4, 2 * count),
            _ => (0, 0),
        };
        let at = if size * n <= 4 {
            e + 8
        } else {
            u32_at(e + 8) as usize
        };
        let values = (0..n)
            .map(|k| {
                if size == 2 {
                    u32::from(u16_at(at + 2 * k))
                } else {
                    u32_at(at + 4 * k)
                }
            })
            .collect();
        out.insert(u16_at(e), values);
    }
    out
}

/// The strips of a TIFF file, in order.
pub fn strips(t: &[u8]) -> Vec<Vec<u8>> {
    let tags = tags(t);
    tags[&273]
        .iter()
        .zip(&tags[&279])
        .map(|(&o, &n)| t[o as usize..(o + n) as usize].to_vec())
        .collect()
}
