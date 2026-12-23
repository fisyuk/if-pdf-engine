//! The encoders of the rewritten image (T7): the round 'compression → `ifpdf-image`
//! decompression', the DCT tables by ITU-T T.81 Annex K, the CCITT G4 EOFB by ITU-T T.6, the
//! comparison of the DCT and of the filter choice with gs 10.08.0 (the fixtures
//! `tests/fixtures/downsample/`, the example `examples/gs_fixtures.rs`).

mod common;

#[allow(dead_code)]
#[path = "../examples/gs_fixtures.rs"]
mod example;

use common::{Got, xobject};
use example::synth::{self, Fixture, Space};
use ifpdf_image::encode::{
    self, Dct, Encode, Encoded, Encoder, Error, Estimator, Shape, Subsampling, Verdict,
};
use ifpdf_image::resample::{Kind, Resampler, plan, ppi};
use ifpdf_image::{Limits, Notes};
use sha2::{Digest, Sha256};

/// The heap counter of the own thread: tests run in different threads and do not disturb each
/// other.
mod heap {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static ON: Cell<bool> = const { Cell::new(false) };
        static NOW: Cell<i64> = const { Cell::new(0) };
        static PEAK: Cell<i64> = const { Cell::new(0) };
    }

    pub struct Count;

    fn add(delta: i64) {
        if ON.try_with(Cell::get).unwrap_or(false) {
            let now = NOW.try_with(Cell::get).unwrap_or(0) + delta;
            let _ = NOW.try_with(|n| n.set(now));
            let _ = PEAK.try_with(|p| p.set(p.get().max(now)));
        }
    }

    unsafe impl GlobalAlloc for Count {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let p = unsafe { System.alloc(layout) };
            if !p.is_null() {
                add(layout.size() as i64);
            }
            p
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let p = unsafe { System.alloc_zeroed(layout) };
            if !p.is_null() {
                add(layout.size() as i64);
            }
            p
        }
        unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
            unsafe { System.dealloc(p, layout) };
            add(-(layout.size() as i64));
        }
        unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            let q = unsafe { System.realloc(p, layout, size) };
            if !q.is_null() {
                add(size as i64 - layout.size() as i64);
            }
            q
        }
    }

    /// The result of `f` and the heap peak of the thread during `f` above the heap before it,
    /// bytes.
    pub fn peak<T>(f: impl FnOnce() -> T) -> (T, u64) {
        NOW.set(0);
        PEAK.set(0);
        ON.set(true);
        let out = f();
        ON.set(false);
        (out, PEAK.get().max(0) as u64)
    }
}

#[global_allocator]
static HEAP: heap::Count = heap::Count;

/// xorshift64 with a seed in the test.
struct Rng(u64);

impl Rng {
    fn byte(&mut self) -> u8 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 56) as u8
    }
}

fn space(components: u8) -> &'static str {
    match components {
        1 => "/DeviceGray",
        3 => "/DeviceRGB",
        _ => "/DeviceCMYK",
    }
}

/// The `/Filter …` and `/DecodeParms << … >>` of the result.
fn filter_text(encoded: &Encoded) -> String {
    let mut out = String::new();
    if let Some(filter) = &encoded.filter {
        out.push_str(&format!(
            " /Filter /{}",
            String::from_utf8_lossy(filter.as_bytes())
        ));
    }
    if let Some(parms) = &encoded.parms {
        out.push_str(" /DecodeParms <<");
        for (key, value) in parms.iter() {
            let value = value.as_int().expect("whole");
            out.push_str(&format!(
                " /{} {value}",
                String::from_utf8_lossy(key.as_bytes())
            ));
        }
        out.push_str(" >>");
    }
    out
}

/// The decompression of an `ifpdf-image` result as an XObject of the space `space`.
fn unpack(shape: &Shape, space: &str, encoded: &Encoded) -> Got {
    let dict = format!(
        "/Width {} /Height {} /ColorSpace {space} /BitsPerComponent {}{}",
        shape.width,
        shape.height,
        encoded.bits,
        filter_text(encoded)
    );
    xobject(dict.as_bytes(), &encoded.data).expect("decompression")
}

/// The image rows: noise or a ramp; the bits past the end of a row are zeros.
fn rows(shape: &Shape, noise: bool, rng: &mut Rng) -> Vec<Vec<u8>> {
    let samples = shape.width as usize * usize::from(shape.components);
    let bits = usize::from(shape.bits);
    (0..shape.height)
        .map(|y| {
            let mut row = vec![0u8; shape.row_bytes()];
            for i in 0..samples {
                let v: u32 = if noise {
                    u32::from(rng.byte()) << 8 | u32::from(rng.byte())
                } else {
                    (i as u32 * 37 + y * 11) * 97
                };
                let v = v & ((1u32 << bits) - 1);
                if bits == 16 {
                    row[2 * i] = (v >> 8) as u8;
                    row[2 * i + 1] = v as u8;
                } else {
                    let at = i * bits;
                    row[at / 8] |= (v << (8 - bits - at % 8)) as u8;
                }
            }
            row
        })
        .collect()
}

fn encode_rows(how: &Encode, shape: &Shape, rows: &[Vec<u8>]) -> Result<Encoded, Error> {
    let mut encoder = Encoder::new(how, shape, &Limits::default())?;
    for row in rows {
        encoder.push(row)?;
    }
    encoder.finish()
}

/// Flate and no filter: the `ifpdf-image` decompression returns the input without notes: noise and
/// ramps, 1×1, a width not a multiple of 8, a height of 1, 1–16 bits, 1, 3, 4 components.
#[test]
fn flate_and_plain_round_trip() {
    let mut rng = Rng(0x5156_0003);
    let mut cases = 0;
    for bits in [1u8, 2, 4, 8, 16] {
        for components in [1u8, 3, 4] {
            for (width, height) in [(1, 1), (13, 1), (8, 5), (9, 7), (37, 11)] {
                for noise in [true, false] {
                    let shape = Shape {
                        width,
                        height,
                        components,
                        bits,
                        rgb: components == 3,
                    };
                    let input = rows(&shape, noise, &mut rng);
                    for how in [Encode::Flate, Encode::Plain] {
                        let what = format!("{how:?} {width}×{height}×{components} {bits} бит");
                        let encoded = encode_rows(&how, &shape, &input).expect(&what);
                        assert_eq!(encoded.bits, bits, "{what}");
                        let got = unpack(&shape, space(components), &encoded);
                        assert_eq!(got.rows, input, "{what}");
                        assert_eq!(got.notes, Notes::default(), "{what}");
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 300);
}

/// CCITT G4: the round equals the input, no notes; the stream ends with the EOFB `000000000001
/// 000000000001` (ITU-T T.6 §2.4.4) and zero padding to a byte.
#[test]
fn ccitt_round_trip_and_eofb() {
    let mut rng = Rng(0x5156_0004);
    for width in [1u32, 7, 8, 9, 31, 100, 1728, 32_767] {
        for height in [1u32, 3, 17] {
            for pattern in ["white", "black", "noise", "stripes", "checker"] {
                let shape = Shape {
                    width,
                    height,
                    components: 1,
                    bits: 1,
                    rgb: false,
                };
                let mut input = vec![vec![0u8; shape.row_bytes()]; height as usize];
                for (y, row) in input.iter_mut().enumerate() {
                    for x in 0..width as usize {
                        let bit = match pattern {
                            "white" => 1,
                            "black" => 0,
                            "noise" => rng.byte() & 1,
                            "stripes" => u8::from((x / 5) % 2 == 0),
                            _ => u8::from((x / 3 + y / 2) % 2 == 0),
                        };
                        row[x / 8] |= bit << (7 - x % 8);
                    }
                }
                let what = format!("{width}×{height} {pattern}");
                let encoded = encode_rows(&Encode::Ccitt, &shape, &input).expect(&what);
                let got = unpack(&shape, "/DeviceGray", &encoded);
                // The CCITT decompression fills the bits past the end of a row with white; we do
                // not look at them.
                let pad = if width % 8 == 0 {
                    0xFF
                } else {
                    0xFFu8 << (8 - width % 8)
                };
                let masked: Vec<Vec<u8>> = got
                    .rows
                    .iter()
                    .map(|r| {
                        let mut r = r.clone();
                        if let Some(last) = r.last_mut() {
                            *last &= pad;
                        }
                        r
                    })
                    .collect();
                assert_eq!(masked, input, "{what}");
                assert_eq!(got.notes, Notes::default(), "{what}");
                assert!(ends_with_eofb(&encoded.data), "{what}: no EOFB at the end");
            }
        }
    }
}

/// The CCITT output limit acts inside a row, as for Flate and no filter: G4 inflates the
/// alternation '0x55 stripes, a white row' 4 times. With a limit equal to the raw size, the refusal
/// comes from `push`, and the heap over the whole run is at most the limit plus the working memory
/// of a row, two `fax` transition lists (at most W u32 numbers each, with room for capacity
/// doubling: 2·W): 16·(W + 1) bytes.
#[test]
fn ccitt_limit_per_row() {
    let shape = Shape {
        width: 16_000,
        height: 1_000,
        components: 1,
        bits: 1,
        rgb: false,
    };
    let stripes = vec![0x55u8; shape.row_bytes()];
    let white = vec![0xFFu8; shape.row_bytes()];
    let input: Vec<Vec<u8>> = (0..shape.height)
        .map(|y| {
            if y % 2 == 0 {
                stripes.clone()
            } else {
                white.clone()
            }
        })
        .collect();
    let raw = shape.row_bytes() as u64 * u64::from(shape.height);
    let full = encode_rows(&Encode::Ccitt, &shape, &input).expect("without a limit");
    assert!(
        full.data.len() as u64 > raw,
        "output {} ≤ raw {raw}",
        full.data.len()
    );
    let limits = Limits {
        image_bytes: raw,
        codec_memory: 1 << 30,
    };
    let (refused, peak) = heap::peak(|| {
        let mut encoder = Encoder::new(&Encode::Ccitt, &shape, &limits).expect("encoder");
        for (y, row) in input.iter().enumerate() {
            if let Err(error) = encoder.push(row) {
                return Some((y, error));
            }
        }
        None
    });
    let Some((y, error)) = refused else {
        panic!("push never refused; heap peak {peak}");
    };
    assert!(
        matches!(error, Error::Limit { need, limit } if limit == raw && need > raw),
        "row {y}: {error:?}"
    );
    let slack = 16 * (u64::from(shape.width) + 1);
    assert!(
        peak <= raw + slack,
        "heap peak {peak} > limit {raw} + row {slack}"
    );
    println!(
        "refusal at row {y}, heap peak {peak}, limit {raw}, output without a limit {}",
        full.data.len()
    );
}

/// The last 1 bit is in the last byte (zero padding of at most 7 bits), and the 24 bits that end
/// with it are the EOFB.
fn ends_with_eofb(data: &[u8]) -> bool {
    let Some(last) = data.last().copied() else {
        return false;
    };
    if last == 0 || data.len() < 4 {
        return false;
    }
    let total = data.len() * 8;
    let end = total - 1 - last.trailing_zeros() as usize;
    let bit = |i: usize| data[i / 8] >> (7 - i % 8) & 1;
    let code: u32 = (end - 23..=end).fold(0, |acc, i| acc << 1 | u32::from(bit(i)));
    code == 0b0000_0000_0001_0000_0000_0001
}

/// ITU-T T.81 Annex K, Tables K.1 (luminance) and K.2 (chrominance), by rows.
const K1: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const K2: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// The zigzag order: the row-major number of the zigzag element k (ITU-T T.81, Figure A.6).
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The JPEG segments before SOS: (marker, body without the length).
fn segments(jpeg: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    let mut pos = 2;
    while pos + 4 <= jpeg.len() {
        let marker = jpeg[pos + 1];
        let len = usize::from(u16::from_be_bytes([jpeg[pos + 2], jpeg[pos + 3]]));
        out.push((marker, &jpeg[pos + 4..pos + 2 + len]));
        if marker == 0xDA {
            break;
        }
        pos += 2 + len;
    }
    out
}

/// The DQT tables: (number, 64 values in zigzag order), 8 bits.
fn dqt(jpeg: &[u8]) -> Vec<(u8, Vec<u16>)> {
    let mut out = Vec::new();
    for (marker, body) in segments(jpeg) {
        if marker != 0xDB {
            continue;
        }
        for table in body.chunks(65) {
            assert_eq!(table[0] >> 4, 0, "precision 8 bits");
            out.push((
                table[0] & 15,
                table[1..].iter().map(|&v| u16::from(v)).collect(),
            ));
        }
    }
    out
}

/// (h, v) of the SOF0 components.
fn sampling(jpeg: &[u8]) -> Vec<(u8, u8)> {
    let (_, sof) = segments(jpeg)
        .into_iter()
        .find(|(m, _)| *m == 0xC0)
        .expect("SOF0");
    (0..usize::from(sof[5]))
        .map(|i| (sof[7 + 3 * i] >> 4, sof[7 + 3 * i] & 15))
        .collect()
}

fn photo(width: u32, height: u32) -> (Shape, Vec<u8>) {
    let mut rng = Rng(0x5156_0005);
    let data = (0..width * height * 3).map(|_| rng.byte()).collect();
    let shape = Shape {
        width,
        height,
        components: 3,
        bits: 8,
        rgb: true,
    };
    (shape, data)
}

/// The DCT tables are ⌊(Kᵢ·s + 50)/100⌋ in [1, 255] by Annex K (`jpeg_set_linear_quality`,
/// `force_baseline`); the component sampling follows the `sampling` field.
#[test]
fn dct_tables_follow_annex_k() {
    let (shape, data) = photo(40, 24);
    for scale in [15u16, 40, 76, 90, 100, 200] {
        let how = Encode::Dct(Dct {
            scale,
            sampling: Subsampling::S420,
            transform: None,
        });
        let encoded = encode::encode(&how, &shape, &data, &Limits::default()).unwrap();
        let tables = dqt(&encoded.data);
        assert_eq!(tables.len(), 2, "s = {scale}");
        for (id, table) in tables {
            let annex = if id == 0 { &K1 } else { &K2 };
            let expected: Vec<u16> = ZIGZAG
                .iter()
                .map(|&n| {
                    ((u32::from(annex[n]) * u32::from(scale) + 50) / 100).clamp(1, 255) as u16
                })
                .collect();
            assert_eq!(table, expected, "s = {scale}, table {id}");
        }
    }
    for (sampling_kind, expected) in [
        (Subsampling::S420, vec![(2, 2), (1, 1), (1, 1)]),
        (Subsampling::S444, vec![(1, 1), (1, 1), (1, 1)]),
    ] {
        let how = Encode::Dct(Dct {
            scale: 90,
            sampling: sampling_kind,
            transform: None,
        });
        let encoded = encode::encode(&how, &shape, &data, &Limits::default()).unwrap();
        assert_eq!(sampling(&encoded.data), expected, "{sampling_kind:?}");
    }
}

/// PSNR, dB, of two sets of 8-bit samples.
fn psnr(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let mse = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| (f64::from(x) - f64::from(y)).powi(2))
        .sum::<f64>()
        / a.len() as f64;
    10.0 * (255.0f64 * 255.0 / mse).log10()
}

/// The gs DCT fixture and the input: (input, gs samples after decompression, gs stream).
fn gs_dct(name: &str) -> (synth::Input, Vec<u8>, Vec<u8>) {
    let input = synth::input(name).expect("input");
    let bytes = std::fs::read(synth::folder().join(format!("dct_{name}.fix"))).expect("fixture");
    let fixture = Fixture::parse(&bytes).expect("header");
    assert_eq!(fixture.field("вход sha256"), Some(input.sha256().as_str()));
    let shape = shape_of(&input);
    let encoded = Encoded {
        data: fixture.data.clone(),
        filter: Some(ifpdf_model::Name::new("DCTDecode")),
        parms: None,
        bits: 8,
    };
    let got = unpack(&shape, input.space.name(), &encoded);
    (input, got.rows.concat(), fixture.data)
}

fn shape_of(input: &synth::Input) -> Shape {
    Shape {
        width: input.width,
        height: input.height,
        components: input.space.components(),
        bits: 8,
        rgb: input.space == Space::Rgb,
    }
}

/// Our DCT (s = 90, `[2 1 1 2]`, as the gs DCT without keys) after decompression.
fn ours_dct(input: &synth::Input, transform: Option<bool>) -> (Vec<u8>, Vec<u8>) {
    let shape = shape_of(input);
    let how = Encode::Dct(Dct {
        scale: 90,
        sampling: Subsampling::S420,
        transform,
    });
    let encoded = encode::encode(&how, &shape, &input.pixels, &Limits::default()).unwrap();
    let got = unpack(&shape, input.space.name(), &encoded);
    assert_eq!(got.notes, Notes::default());
    (got.rows.concat(), encoded.data)
}

/// The round 'our DCT → decompression': PSNR against the input is not lower than for the gs DCT of
/// the same s on the same synthetic data (Gray, RGB in YCbCr, CMYK, Lab without a transform; YCCK
/// against the gs CMYK: gs does not write YCCK). δ_dct is the largest difference of the
/// decompressed samples with gs: 0 (the step 3 measurement: the stream equals the gs stream byte
/// for byte).
#[test]
fn dct_quality_not_below_gs() {
    for name in synth::DCT {
        let (input, theirs, gs_stream) = gs_dct(name);
        let (ours, stream) = ours_dct(&input, None);
        let floor = psnr(&theirs, &input.pixels);
        let got = psnr(&ours, &input.pixels);
        let delta = ours
            .iter()
            .zip(&theirs)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        println!(
            "{name}: PSNR ours {got:.3}, gs {floor:.3}; δ_dct {delta}; stream = gs: {}",
            stream == gs_stream
        );
        assert!(got >= floor, "{name}: PSNR {got:.3} < gs {floor:.3}");
        assert_eq!(delta, 0, "{name}: δ_dct");
        if input.space == Space::Cmyk {
            // gs does not write YCCK. C, M, Y of the synthetic data are the R, G, B samples of
            // `photo300`, and gs has the same in YCbCr (`dct_photo300.fix`); K is compared with K
            // of the gs CMYK.
            let (ycck, _) = ours_dct(&input, Some(true));
            let (rgb, rgb_gs, _) = gs_dct("photo300");
            let cmy =
                |v: &[u8]| -> Vec<u8> { v.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect() };
            let k = |v: &[u8]| -> Vec<u8> { v.chunks(4).map(|p| p[3]).collect() };
            assert_eq!(cmy(&input.pixels), rgb.pixels, "C, M, Y — R, G, B photo300");
            let (got_cmy, floor_cmy) = (
                psnr(&cmy(&ycck), &cmy(&input.pixels)),
                psnr(&rgb_gs, &rgb.pixels),
            );
            let (got_k, floor_k) = (
                psnr(&k(&ycck), &k(&input.pixels)),
                psnr(&k(&theirs), &k(&input.pixels)),
            );
            println!(
                "{name} YCCK: C, M, Y {got_cmy:.3} (gs YCbCr {floor_cmy:.3}), K {got_k:.3} (gs {floor_k:.3})"
            );
            assert!(
                got_cmy >= floor_cmy,
                "{name} YCCK: C, M, Y {got_cmy:.3} < {floor_cmy:.3}"
            );
            assert!(got_k >= floor_k, "{name} YCCK: K {got_k:.3} < {floor_k:.3}");
        }
    }
}

/// The source rows for the estimator.
fn estimate(input: &synth::Input) -> Verdict {
    let mut estimator = Estimator::new(input.width, input.space.components());
    let row = input.width as usize * usize::from(input.space.components());
    for line in input.pixels.chunks(row) {
        estimator.push(line, 8);
    }
    estimator.verdict()
}

/// The filter choice without keys is as in gs on the synthetic `auto.txt` (DCT s = 90).
#[test]
fn auto_matches_gs() {
    let text = std::fs::read_to_string(synth::folder().join("auto.txt")).expect("auto.txt");
    let mut seen = 0;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let [name, sha, filter] = line.split(' ').collect::<Vec<_>>()[..] else {
            panic!("row of auto.txt: {line}");
        };
        let input = synth::input(name).expect("input");
        assert_eq!(input.sha256(), sha, "{name}");
        let shape = shape_of(&input);
        let limits = Limits::default();
        let flate = encode::encode(&Encode::Flate, &shape, &input.pixels, &limits).unwrap();
        let dct = Encode::Dct(Dct {
            scale: 90,
            sampling: Subsampling::S420,
            transform: None,
        });
        let dct = encode::encode(&dct, &shape, &input.pixels, &limits).ok();
        let verdict = estimate(&input);
        let choose = encode::choosable(input.width, input.height, false)
            && encode::auto(
                verdict,
                flate.data.len() as u64,
                dct.as_ref().map(|d| d.data.len() as u64),
            );
        let ours = if choose { "DCTDecode" } else { "FlateDecode" };
        println!(
            "{name}: estimate {verdict:?}, Flate {}, DCT {:?} → {ours} (gs {filter})",
            flate.data.len(),
            dct.as_ref().map(|d| d.data.len())
        );
        assert_eq!(ours, filter, "{name}");
        seen += 1;
    }
    assert_eq!(seen, synth::AUTO.len());
}

/// The filter choice for 2- and 4-bit gray with ×2 downsampling and `-dGrayImageDepth=8` is as in
/// gs (`auto_low.txt`): the estimator sees the 4-bit source rows (the gap between rows is by the
/// packed row, M2), the Flate and DCT lengths are those of the downsampled 8-bit image.
#[test]
fn low_bits_auto_matches_gs() {
    let text = std::fs::read_to_string(synth::folder().join("auto_low.txt")).expect("auto_low.txt");
    let limits = Limits::default();
    let mut seen = 0;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let [name, sha, filter] = line.split(' ').collect::<Vec<_>>()[..] else {
            panic!("row of auto_low.txt: {line}");
        };
        let input = synth::input(name).expect("input");
        assert_eq!(input.sha256(), sha, "{name}");
        let (w, h, bits) = (input.width, input.height, input.bits);
        let matrix = synth::matrix(synth::low_side(&input));
        let size =
            plan(w, h, ppi(matrix, w, h), 72.0, 1.5, Kind::Subsample).expect("is downsampled");
        let mut resampler = Resampler::new(w, h, 1, bits, &size, Some(8), &limits).expect("filter");
        let mut estimator = Estimator::new(w, 1);
        let mut down = Vec::new();
        let row = (w as usize * usize::from(bits)).div_ceil(8);
        for line in input.pixels.chunks(row) {
            estimator.push(line, bits);
            resampler
                .push(line, &mut |_, r| down.extend_from_slice(r))
                .expect("row");
        }
        resampler.finish().expect("all rows");
        let (ow, oh, _) = resampler.output();
        let shape = Shape {
            width: ow,
            height: oh,
            components: 1,
            bits: 8,
            rgb: false,
        };
        let flate = encode::encode(&Encode::Flate, &shape, &down, &limits).unwrap();
        let dct = Encode::Dct(Dct {
            scale: 90,
            sampling: Subsampling::S420,
            transform: None,
        });
        let dct = encode::encode(&dct, &shape, &down, &limits).ok();
        let verdict = estimator.verdict();
        let choose = encode::choosable(w, h, false)
            && encode::auto(
                verdict,
                flate.data.len() as u64,
                dct.as_ref().map(|d| d.data.len() as u64),
            );
        let ours = if choose { "DCTDecode" } else { "FlateDecode" };
        println!(
            "{name}: {bits} bits {w}×{h}, estimate {verdict:?}, Flate {}, DCT {:?} → {ours} (gs {filter})",
            flate.data.len(),
            dct.as_ref().map(|d| d.data.len())
        );
        assert_eq!(ours, filter, "{name}");
        seen += 1;
    }
    assert_eq!(seen, synth::AUTO_LOW.len());
}

/// The §10.10.4 decision by the estimate and the lengths.
#[test]
fn auto_rule() {
    // DCT impossible: Flate; Fl ≤ Dc: Flate for any estimate.
    assert!(!encode::auto(Verdict::Photo, 1000, None));
    assert!(!encode::auto(Verdict::Photo, 1000, Some(1000)));
    assert!(encode::auto(Verdict::Photo, 1000, Some(999)));
    assert!(!encode::auto(Verdict::Graphics, 1000, Some(10)));
    // 'Undecided': DCT if Fl > 1 MiB and Dc < ⌊Fl/3⌋.
    let mib = 1_048_576;
    assert!(!encode::auto(Verdict::Undecided, mib, Some(10)));
    assert!(encode::auto(Verdict::Undecided, mib + 3, Some(mib / 3)));
    assert!(!encode::auto(
        Verdict::Undecided,
        mib + 3,
        Some(mib / 3 + 1)
    ));
}

//
#[test]
fn which_images_choose() {
    assert!(!encode::choosable(64, 64, false));
    assert!(encode::choosable(65, 64, false));
    assert!(encode::choosable(64, 65, false));
    assert!(!encode::choosable(300, 300, true));
    let shape = |width, height, components, bits| Shape {
        width,
        height,
        components,
        bits,
        rgb: false,
    };
    assert!(encode::unfiltered(&shape(2, 2, 3, 8)));
    assert!(encode::unfiltered(&shape(4, 4, 1, 8)));
    assert!(encode::unfiltered(&shape(5, 2, 2, 8)));
    assert!(encode::unfiltered(&shape(13, 12, 1, 1)));
    assert!(!encode::unfiltered(&shape(12, 13, 1, 8)));
    // DCT impossible: 4 bits, 2 and 5 components; CCITT only for 1 component of 1 bit.
    assert!(encode::dct_fits(&shape(8, 8, 1, 4)).is_err());
    assert!(encode::dct_fits(&shape(8, 8, 2, 8)).is_err());
    assert!(encode::dct_fits(&shape(8, 8, 5, 8)).is_err());
    assert!(encode::dct_fits(&shape(8, 8, 4, 16)).is_ok());
    assert!(encode::ccitt_fits(&shape(8, 8, 1, 8)).is_err());
    let dct = Encode::Dct(Dct {
        scale: 90,
        sampling: Subsampling::S420,
        transform: None,
    });
    let limits = Limits::default();
    assert!(matches!(
        Encoder::new(&dct, &shape(8, 8, 1, 4), &limits),
        Err(Error::Unfit(_))
    ));
    assert!(matches!(
        Encoder::new(&Encode::Ccitt, &shape(8, 8, 3, 8), &limits),
        Err(Error::Unfit(_))
    ));
    let mut encoder = Encoder::new(&Encode::Flate, &shape(8, 2, 1, 8), &limits).unwrap();
    assert!(matches!(encoder.push(&[0; 7]), Err(Error::Rows(_))));
    encoder.push(&[0; 8]).unwrap();
    assert!(matches!(encoder.finish(), Err(Error::Rows(_))));
}

/// DCT from 16 bits takes 8 bits by the high byte: the same stream as from the high bytes.
#[test]
fn dct_from_16_bits_takes_high_bytes() {
    let (shape, data) = photo(24, 16);
    let wide = Shape { bits: 16, ..shape };
    let data16: Vec<u8> = data.iter().flat_map(|&v| [v, v ^ 0x5A]).collect();
    let how = Encode::Dct(Dct {
        scale: 76,
        sampling: Subsampling::S420,
        transform: None,
    });
    let limits = Limits::default();
    let from8 = encode::encode(&how, &shape, &data, &limits).unwrap();
    let from16 = encode::encode(&how, &wide, &data16, &limits).unwrap();
    assert_eq!(from16.bits, 8);
    assert_eq!(from16, from8);
}

/// The hashes of the outputs of all encoders on constant inputs.
fn hashes() -> String {
    let limits = Limits::default();
    let (shape, data) = photo(50, 30);
    let mut all = Sha256::new();
    let dct = Encode::Dct(Dct {
        scale: 90,
        sampling: Subsampling::S420,
        transform: None,
    });
    for how in [Encode::Flate, dct, Encode::Plain] {
        all.update(&encode::encode(&how, &shape, &data, &limits).unwrap().data);
    }
    let mono = Shape {
        width: 50,
        height: 30,
        components: 1,
        bits: 1,
        rgb: false,
    };
    let bits: Vec<u8> = data.iter().take(mono.row_bytes() * 30).copied().collect();
    all.update(
        &encode::encode(&Encode::Ccitt, &mono, &bits, &limits)
            .unwrap()
            .data,
    );
    synth::hex(&all.finalize())
}

/// The child `deterministic_in_two_processes`: prints the hashes if called.
#[test]
fn deterministic_child() {
    if std::env::var_os("S156_ENCODE_CHILD").is_some() {
        println!("ХЕШ {}", hashes());
    }
}

/// The same input gives the same bytes in two processes (principle 5).
#[test]
fn deterministic_in_two_processes() {
    let exe = std::env::current_exe().expect("test");
    let out = std::process::Command::new(exe)
        .args([
            "deterministic_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("S156_ENCODE_CHILD", "1")
        .output()
        .expect("second process");
    let text = String::from_utf8_lossy(&out.stdout);
    let theirs = text
        .split("ХЕШ ")
        .nth(1)
        .and_then(|t| t.split_whitespace().next())
        .expect("hash of the second process");
    assert_eq!(theirs, hashes());
}
