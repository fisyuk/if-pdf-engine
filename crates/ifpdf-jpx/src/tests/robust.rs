//! Robustness and bombs. The result is `Ok` or `Err`, no panic.

use super::{XorShift, fixture_files};
use crate::{ErrorKind, Limits, Options, decode, jp2h, read_header};

fn fixture(name: &str) -> Vec<u8> {
    fixture_files()
        .into_iter()
        .find(|(n, _)| n == name)
        .unwrap()
        .1
}

fn small() -> Limits {
    Limits {
        max_output_bytes: 1 << 24,
        max_memory: 1 << 26,
        max_components: 32,
    }
}

#[test]
fn byte_replacements_do_not_crash() {
    for (index, name) in [
        "gray8_53.jp2",
        "pclr_cmyk.jp2",
        "gray_alpha_cdef.jp2",
        "gray8_raw.j2k",
    ]
    .iter()
    .enumerate()
    {
        let data = fixture(name);
        let mut rng = XorShift(0x5EED_0000 + index as u64);
        for _ in 0..10_000 {
            let mut bad = data.clone();
            let at = (rng.next() % bad.len() as u64) as usize;
            bad[at] = (rng.next() >> 56) as u8;
            for strict in [true, false] {
                let _ = decode(
                    &bad,
                    &small(),
                    &Options {
                        raw_palette: false,
                        strict,
                    },
                );
            }
            let _ = jp2h::parse(&bad);
        }
    }
}

#[test]
fn every_prefix_is_ok_or_err() {
    let data = fixture("gray8_53.jp2");
    for len in 0..data.len() {
        let strict = decode(&data[..len], &small(), &Options::default());
        if len + 2 < data.len() {
            // Strict mode: a truncated stream is an error, there is no partial output (M4).
            assert!(strict.is_err(), "length {len}");
        }
        let _ = decode(
            &data[..len],
            &small(),
            &Options {
                raw_palette: false,
                strict: false,
            },
        );
    }
}

#[test]
fn random_bytes_are_malformed() {
    let mut rng = XorShift(0xBADC0DE);
    for len in [0usize, 1, 11, 12, 100, 1000] {
        let mut data: Vec<u8> = (0..len).map(|_| (rng.next() >> 56) as u8).collect();
        let error = decode(&data, &small(), &Options::default()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{error}");
        // With a JP2 signature, not a panic either.
        data.splice(0..0, jp2h::SIGNATURE);
        let _ = decode(&data, &small(), &Options::default());
    }
}

/// The `gray8_raw.j2k` codestream with substituted SIZ fields (T.800, A.5.1).
fn with_siz(width: u32, height: u32, tile: (u32, u32), components: u16) -> Vec<u8> {
    let base = fixture("gray8_raw.j2k");
    assert_eq!(&base[..4], &[0xFF, 0x4F, 0xFF, 0x51]);
    let lsiz = u16::from_be_bytes([base[4], base[5]]) as usize;
    let rest = &base[4 + lsiz..];
    let mut siz = Vec::new();
    siz.extend_from_slice(&[0, 0]); // Rsiz
    for v in [width, height, 0, 0, tile.0, tile.1, 0, 0] {
        siz.extend_from_slice(&v.to_be_bytes());
    }
    siz.extend_from_slice(&components.to_be_bytes());
    for _ in 0..components {
        siz.extend_from_slice(&[7, 1, 1]);
    }
    let mut out = vec![0xFF, 0x4F, 0xFF, 0x51];
    out.extend_from_slice(&((siz.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&siz);
    out.extend_from_slice(rest);
    out
}

#[test]
fn bomb_huge_siz_is_limit_before_decode() {
    let limits = Limits {
        max_output_bytes: 256 << 20,
        max_memory: 256 << 20,
        max_components: 32,
    };
    let data = with_siz(1 << 30, 1 << 30, (1 << 30, 1 << 30), 1);
    let error = decode(&data, &limits, &Options::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    assert!(error.message.contains("image_bytes"), "{error}");
}

#[test]
fn bomb_many_components_is_limit() {
    let data = with_siz(1, 1, (1, 1), 16_384);
    let error = read_header(&data, &Limits::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
    let error = decode(&data, &Limits::default(), &Options::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
}

#[test]
fn bomb_many_tiles_is_limit_or_malformed() {
    let limits = Limits {
        max_output_bytes: 256 << 20,
        max_memory: 256 << 20,
        max_components: 32,
    };
    let data = with_siz(65_535, 1, (1, 1), 1);
    let error = decode(&data, &limits, &Options::default()).unwrap_err();
    assert!(
        matches!(error.kind, ErrorKind::Limit | ErrorKind::Malformed),
        "{error}"
    );
    assert!(crate::ffi::alloc_used() <= limits.max_memory);
}

#[test]
fn zero_limits_are_usage() {
    let data = fixture("gray8_53.jp2");
    for limits in [
        Limits {
            max_memory: 0,
            ..Limits::default()
        },
        Limits {
            max_output_bytes: 0,
            ..Limits::default()
        },
        Limits {
            max_components: 0,
            ..Limits::default()
        },
    ] {
        let error = decode(&data, &limits, &Options::default()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Usage);
    }
}

#[test]
fn output_limit_counts_palette_columns() {
    let data = fixture("pclr_cmyk.jp2");
    let header = read_header(&data, &Limits::default()).unwrap();
    let plane = 20 * 10 * 4u64;
    assert_eq!(header.components.len(), 1);
    // Raw indices: one plane; with a palette, 4 more columns.
    let raw = Options {
        raw_palette: true,
        strict: true,
    };
    let tight = Limits {
        max_output_bytes: plane,
        ..Limits::default()
    };
    assert!(decode(&data, &tight, &raw).is_ok());
    let error = decode(&data, &tight, &Options::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    let enough = Limits {
        max_output_bytes: plane * 5,
        ..Limits::default()
    };
    assert_eq!(
        decode(&data, &enough, &Options::default())
            .unwrap()
            .planes
            .len(),
        4
    );
}
