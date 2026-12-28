//! [`decode_bands`] gives what [`decode`] gives, on the band path and on every gate and damage
//! that sends an image back to [`decode`].

use super::XorShift;
use std::ffi::c_long;

use crate::{BAND_FLOOR, Decoded, Error, JpegColor, Limits, decode, decode_bands, ffi, share};

/// A colour case: the encoder's pixels and YCC switch, the decode colour.
#[derive(Clone, Copy, Debug)]
struct Color {
    name: &'static str,
    pixels: i32,
    ycc: i32,
    decode: Option<JpegColor>,
}

const GRAY: Color = Color {
    name: "gray",
    pixels: 0,
    ycc: -1,
    decode: None,
};
const YCBCR: Color = Color {
    name: "YCbCr to RGB",
    pixels: 1,
    ycc: -1,
    decode: None,
};
const CMYK: Color = Color {
    name: "CMYK",
    pixels: 2,
    ycc: 0,
    decode: None,
};
const YCCK: Color = Color {
    name: "YCCK to CMYK",
    pixels: 2,
    ycc: 1,
    decode: None,
};
/// A YCbCr file read as RGB: the guess would convert it.
const AS_RGB: Color = Color {
    name: "YCbCr as Some(Rgb)",
    pixels: 1,
    ycc: -1,
    decode: Some(JpegColor::Rgb),
};

const WIDTH: u32 = 64;

/// A 64-column image of `height` rows: a gradient with noise in every component.
fn pixels(color: Color, height: u32) -> Vec<u8> {
    let components = [1, 3, 4][color.pixels as usize];
    let mut rng = XorShift(0x5203_0000_0000_0001 ^ u64::from(height));
    let mut data = Vec::new();
    for y in 0..height {
        for x in 0..WIDTH {
            for c in 0..components {
                let base = (x * 3 + y * 2 + c * 60) % 256;
                data.push(((base + u32::from(rng.byte() >> 3)) % 256) as u8);
            }
        }
    }
    data
}

/// A baseline JPEG with `restart` MCUs per interval (0: no DRI); `subsampling` as the shim's
/// (0: 1 × 1, 1: 2 × 1, 2: 2 × 2).
fn jpeg(color: Color, height: u32, subsampling: i32, restart: u32) -> Vec<u8> {
    let args = ffi::EncodeArgs {
        width: WIDTH,
        height,
        pixels: color.pixels,
        quality: 75,
        subsampling,
        ycc: color.ycc,
        ppi: 0,
        progressive: false,
        lossless: false,
        out_cap: 0,
    };
    ffi::encode_restart(&pixels(color, height), &args, restart)
        .map_err(|r| r.message())
        .unwrap()
}

/// MCUs per row of a 64-column frame (ITU-T T.81, A.2.2, A.2.3): 8 at H = 1, 4 at Hmax = 2.
fn per_row(subsampling: i32) -> u64 {
    if subsampling == 0 { 8 } else { 4 }
}

/// B of D3 at the floor of 1 byte: min(4 × threads, P), with P the boundary steps of
/// lcm(Ri, MCUs per row) / (MCUs per row) MCU rows over ⌈height / 8⌉ MCU rows.
fn bands(height: u32, per_row: u64, restart: u64, threads: u64) -> usize {
    let mut lcm = per_row;
    while !lcm.is_multiple_of(restart) {
        lcm += per_row;
    }
    let steps = u64::from(height).div_ceil(8).div_ceil(lcm / per_row);
    (4 * threads).min(steps) as usize
}

fn limits() -> Limits {
    Limits::default()
}

/// T1: on the band path the inner function with a floor of 1 byte gives the `Decoded` of `decode`
/// and keeps B bands; each gate sends the image to `decode` (one band). Catches a band boundary,
/// the last band's height, an RST renumbering, a header or a colour that changes a sample or
/// drops the band path.
#[test]
fn bands_equal_whole() {
    let colours: [(Color, &[i32]); 5] = [
        (GRAY, &[0]),
        (YCBCR, &[0, 1]),
        (CMYK, &[0]),
        (YCCK, &[0, 1]),
        (AS_RGB, &[0, 1]),
    ];
    let mut cases = 0;
    for (color, samplings) in colours {
        for &subsampling in samplings {
            let row = per_row(subsampling);
            for height in [64, 131] {
                for restart in [row, 2 * row, 3] {
                    let data = jpeg(color, height, subsampling, restart as u32);
                    let whole = decode(&data, &limits(), color.decode).unwrap();
                    assert!(whole.warnings.is_empty(), "{}", color.name);
                    for threads in [2u64, 7] {
                        let found = decode_bands(
                            &data,
                            &limits(),
                            color.decode,
                            threads as usize,
                            1,
                            &mut || {},
                        )
                        .unwrap();
                        let case = format!(
                            "{} sampling {subsampling} height {height} Ri {restart} threads \
                             {threads}",
                            color.name
                        );
                        assert_eq!(found.0, whole, "{case}");
                        assert_eq!(found.1, bands(height, row, restart, threads), "{case}");
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 96);

    // The gates: one band, the `Decoded` of `decode`.
    let gate = |name: &str, data: &[u8], threads: usize, floor: u64| {
        let whole = decode(data, &limits(), None).unwrap();
        let found = decode_bands(data, &limits(), None, threads, floor, &mut || {}).unwrap();
        assert_eq!(found, (whole, 1), "{name}");
    };
    gate("2 x 2 sampling", &jpeg(YCBCR, 131, 2, 4), 4, 1);
    gate("no DRI", &jpeg(YCCK, 131, 0, 0), 4, 1);
    gate("threads 1", &jpeg(YCCK, 131, 0, 8), 1, 1);
    gate("floor 4 MiB", &jpeg(YCCK, 64, 0, 8), 4, BAND_FLOOR);
}

/// The positions of a JPEG's scan: the end of the SOS, the RST markers, the EOI.
fn layout(data: &[u8]) -> (usize, Vec<usize>, usize) {
    let sos = data.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    let scan = sos + 2 + usize::from(u16::from_be_bytes([data[sos + 2], data[sos + 3]]));
    let mut rst = Vec::new();
    let mut i = scan;
    while i + 1 < data.len() {
        if data[i] == 0xFF && (0xD0..=0xD7).contains(&data[i + 1]) {
            rst.push(i);
        }
        if data[i] == 0xFF && data[i + 1] == 0xD9 {
            return (scan, rst, i);
        }
        i += 1;
    }
    panic!("no EOI");
}

/// `decode`'s outcome as a comparable value.
fn outcome(result: Result<Decoded, Error>) -> Result<Decoded, (crate::ErrorKind, String)> {
    result.map_err(|e| (e.kind, e.message))
}

/// T2: damaged copies of the YCCK and the gray image of T1 (64 × 131, 1 × 1, Ri one MCU row): the
/// inner function with a floor of 1 byte returns what `decode` returns. Catches damage that a band
/// decode reads differently from the whole decode. The second decode runs at every count of several
/// threads or at none, and never for data that decode clean as a whole: the kept records of
/// `ifpdf-render` stand on it. That holds only where each decoder's share of the memory limit
/// covers its working set, `set × threads <= codec_memory`, as here; the test
/// `damaged_bands_are_charged_as_fresh` of `ifpdf-render` guards that condition.
#[test]
fn bands_on_damaged_data() {
    for color in [YCCK, GRAY] {
        let data = jpeg(color, 131, 0, 8);
        let (scan, rst, eoi) = layout(&data);
        assert_eq!(rst.len(), 16, "{}", color.name);
        let middle = rst[rst.len() / 2];
        let mut damaged: Vec<(String, Vec<u8>)> = Vec::new();
        // One middle RST removed.
        let mut copy = data.clone();
        copy.drain(middle..middle + 2);
        damaged.push(("RST removed".into(), copy));
        // One RST out of order.
        let mut copy = data.clone();
        copy[middle + 1] = 0xD0 + (copy[middle + 1] - 0xD0 + 1) % 8;
        damaged.push(("RST out of order".into(), copy));
        // One entropy byte XOR 0x01 at 16 evenly spaced places.
        for n in 0..16 {
            let mut at = scan + 1 + n * (eoi - scan - 2) / 16;
            while data[at] == 0xFF || data[at - 1] == 0xFF || data[at] ^ 0x01 == 0xFF {
                at += 1;
            }
            let mut copy = data.clone();
            copy[at] ^= 0x01;
            damaged.push((format!("byte {at} XOR 1"), copy));
        }
        // The data cut inside a middle interval and inside the last.
        damaged.push((
            "cut in a middle interval".into(),
            data[..middle - 3].to_vec(),
        ));
        let last = rst[rst.len() - 1];
        damaged.push((
            "cut in the last interval".into(),
            data[..(last + eoi) / 2].to_vec(),
        ));
        // Three garbage bytes before one RST.
        let mut copy = data.clone();
        copy.splice(middle..middle, [0x12, 0x34, 0x56]);
        damaged.push(("garbage before RST".into(), copy));
        // One extra RST, next in order, and three bytes before EOI (the RST count check).
        let mut copy = data.clone();
        copy.splice(
            eoi..eoi,
            [0xFF, 0xD0 + (rst.len() % 8) as u8, 0x12, 0x34, 0x56],
        );
        damaged.push(("extra RST before EOI".into(), copy));
        // Bytes after EOI.
        let mut copy = data.clone();
        copy.extend_from_slice(b"\x00\x01trailing");
        damaged.push(("bytes after EOI".into(), copy));

        for (name, copy) in damaged {
            let whole = outcome(decode(&copy, &limits(), None));
            let clean = (whole.as_ref())
                .is_ok_and(|whole| whole.fault.is_none() && whole.warning_codes.is_empty());
            let second = [2, 4, 17].map(|threads| {
                let mut second = 0;
                let found = decode_bands(&copy, &limits(), None, threads, 1, &mut || second += 1);
                let found = outcome(found.map(|(decoded, _)| decoded));
                assert_eq!(found, whole, "{}: {name}, {threads} threads", color.name);
                second
            });
            let at = format!("{}: {name}, second decodes {second:?}", color.name);
            assert!(second == [0; 3] || second == [1; 3], "{at}");
            assert!(!clean || second == [0; 3], "{at}");
        }
    }
}

/// The libjpeg memory limit on the band path: under a limit that `decode` passes, the band path
/// still keeps its B bands and gives the `Decoded` of `decode`; the band decoders that run at once
/// get the limit together, each at least 1 byte (0 is no limit in libjpeg). Catches a split that
/// refuses the band path under a small limit, and band decoders that each get the whole limit.
///
#[test]
fn bands_share_the_memory_limit() {
    let data = jpeg(YCCK, 131, 0, 8);
    for memory in [1u64, 2, 3, 7, 8, 1 << 20] {
        let limits = Limits {
            coefficient_memory: memory,
            ..Limits::default()
        };
        let whole = decode(&data, &limits, None).unwrap();
        for threads in [2u64, 7] {
            let found =
                decode_bands(&data, &limits, None, threads as usize, 1, &mut || {}).unwrap();
            let case = format!("memory {memory} threads {threads}");
            assert_eq!(found.0, whole, "{case}");
            assert_eq!(found.1, bands(131, 8, 8, threads), "{case}");
        }
    }
    for memory in 1..=40 {
        for workers in 1..=30 {
            let (decoders, each) = share(memory, workers).unwrap();
            assert!(
                (1..=workers).contains(&decoders)
                    && each >= 1
                    && c_long::try_from(decoders).unwrap() * each <= memory,
                "memory {memory} workers {workers}: {decoders} x {each}"
            );
        }
    }
}
