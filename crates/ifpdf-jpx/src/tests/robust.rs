//! Robustness and bombs. The result is `Ok` or `Err`, no panic.

use super::{XorShift, fixture_files};
use crate::{ErrorKind, Limits, Options, decode, header_memory, jp2h, read_header};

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

/// The memory of the header is known from SIZ before OpenJPEG takes it. Two points, one for the
/// tiles and one for the tiles of several components: OpenJPEG structures of another size, as after
/// an update of the vendored copy, leave these bounds.
#[test]
fn header_memory_bounds_the_counted_memory() {
    for (side, components) in [(8, 1), (16, 4)] {
        let data = with_siz(side, side, (1, 1), components);
        let counted = read_header(&data, &Limits::default()).unwrap().memory;
        let bound = header_memory(&data).unwrap();
        assert!(
            (counted..=counted + (128 << 10)).contains(&bound),
            "{side} x {side} tiles, {components} components: {counted} counted, {bound}"
        );
    }
}

/// A declared tile without a tile-part is drawn, as gs draws it, but not silently.
#[test]
fn a_tile_without_data_is_a_warning() {
    let data = fixture("gray8_tiles.jp2");
    let soc = data
        .windows(4)
        .position(|at| at == jp2h::SOC_SIZ.as_slice());
    let whole = &data[soc.unwrap()..];
    let last = whole.windows(4).rposition(|at| at == [0xFF, 0x90, 0, 10]);
    let cut = [&whole[..last.unwrap()], &[0xFF, 0xD9]].concat();
    for (stream, warnings) in [
        (whole, vec![]),
        (&cut, vec!["1 of 12 tiles have no data".to_string()]),
    ] {
        let decoded = decode(stream, &Limits::default(), &Options::default()).unwrap();
        assert_eq!(decoded.warning_count, warnings.len() as u64);
        assert_eq!(decoded.warnings, warnings);
    }
}

/// OpenJPEG reads on where the segments fill a tile-part, or Psot is 12, the SOT alone: the COD
/// there holds, so the estimate counts it too. The main header has a COD of fewer levels.
#[test]
fn a_cod_behind_the_end_of_a_tile_part_counts() {
    let data = fixture("gray8_raw.j2k");
    let place = |marker: [u8; 4]| data.windows(4).position(|at| at == marker).unwrap();
    let (cod, sot) = (place([0xFF, 0x52, 0, 12]), place([0xFF, 0x90, 0, 10]));
    let options = Options::default();
    let whole = decode(&data, &Limits::default(), &options).unwrap();
    let tables = |data: &[u8]| read_header(data, &Limits::default()).unwrap().tables;
    for length in [12, 26] {
        let mut stream = data[..sot].to_vec();
        stream[cod + 9] = 0;
        // Isot, Psot, TPsot 0 of TNsot 2, the COD of the file, no data.
        stream.extend_from_slice(&[0xFF, 0x90, 0, 10, 0, 0, 0, 0, 0, length, 0, 2]);
        stream.extend_from_slice(&data[cod..cod + 14]);
        stream.extend_from_slice(&[0xFF, 0x93]);
        let second = stream.len();
        stream.extend_from_slice(&data[sot..]);
        stream[second + 10..second + 12].copy_from_slice(&[1, 2]);
        let decoded = decode(&stream, &Limits::default(), &options).unwrap();
        assert_eq!(decoded.planes, whole.planes, "Psot {length}");
        assert_eq!(tables(&stream), tables(&data), "Psot {length}");
    }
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
