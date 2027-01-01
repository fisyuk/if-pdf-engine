//! Samples and numbers, the colour key (§5.3): relations and measurements with a source;
//! for the gs rules, the 'standard' rollback (A2).

use ifpdf_color::indexed_index;
use ifpdf_image::{ColorKey, Decode, DecodeKind, Rules, index, table_plane};

const INV255: f32 = (1.0f64 / 255.0) as f32;

fn cmyk(k: (f32, f32)) -> Vec<(f32, f32)> {
    vec![(0.0, 1.0), (0.0, 1.0), (0.0, 1.0), k]
}

/// V6, V7 (§3.2): `/Decode [0.25 1.25]` for K with 'identity': gs has an integer table with
/// wraparound: 0C → 4C, F8 → 38. The default is clamping (ISO 32000-1 §8.9.5.2: a value outside the
/// range is the nearest allowed one; decision 2026-11-29): a known divergence.
#[test]
fn integer_table_saturates_gs_wraps() {
    let gs = Decode::new(&cmyk((0.25, 1.25)), 8, Rules::gs());
    assert_eq!(gs.kind(), DecodeKind::Identity);
    assert_eq!((gs.byte(3, 0x0C), gs.byte(3, 0xF8)), (0x4C, 0x38));
    let standard = Decode::new(&cmyk((0.25, 1.25)), 8, Rules::default());
    assert_eq!(
        (standard.byte(3, 0x0C), standard.byte(3, 0xF8)),
        (0x4C, 0xFF)
    );
}

/// V23, V24 (§3.2): the type is chosen by components 0 and 1: Y = 40 (hex) with the pair [0.2 0.8]
/// is coarsened to a table byte, on `psdcmyk16` 22,873 (u = f·65535, §3.6); by all components (the
/// rollback) it is exact, 22,975.
#[test]
fn kind_by_first_two_components() {
    let pairs = vec![(0.0, 1.0), (0.0, 1.0), (0.2, 0.8), (0.0, 1.0)];
    let row = [0u8, 0, 0x40, 0];
    let mut gs = [0f32; 4];
    Decode::new(&pairs, 8, Rules::default()).numbers(&row, 0, &mut gs);
    let table = Decode::new(&pairs, 8, Rules::default());
    assert_eq!(gs[2], f32::from(table.byte(2, 0x40)) * INV255);
    let rules = Rules {
        kind_by_first_two: false,
        ..Rules::default()
    };
    let mut exact = [0f32; 4];
    let arbitrary = Decode::new(&pairs, 8, rules);
    assert_eq!(arbitrary.kind(), DecodeKind::Arbitrary);
    arbitrary.numbers(&row, 0, &mut exact);
    let factor = (f64::from(0.8f32 - 0.2f32) / 255.0) as f32;
    assert_eq!(exact[2], 0.2 + 64.0 * factor);
    let u = |f: f32| (f64::from(f) * 65535.0) as u16;
    assert_eq!((u(gs[2]), u(exact[2])), (22_873, 22_975));
}

/// V20, V21 (§3.4): CMYK 2 bits, K = 0, 1, 2, 3 with K [1 0]: the K plate 00 AA AA 00 and Y FF at
/// odd pixels; V22: at 4 bits there is no error. The rollback goes by its own table.
#[test]
fn nibble_tables_of_one_and_two_bits() {
    let pairs = cmyk((1.0, 0.0));
    // Pixel p: C M Y K, 2 bits each, K = p.
    let row = [0b0000_0000, 0b0000_0001, 0b0000_0010, 0b0000_0011];
    let plates = |rules: Rules| -> Vec<(u8, u8)> {
        let decode = Decode::new(&pairs, 2, rules);
        (0..4)
            .map(|x| {
                let mut f = [0f32; 4];
                decode.numbers(&row, x, &mut f);
                ((f[2] * 255.0).round() as u8, (f[3] * 255.0).round() as u8)
            })
            .collect()
    };
    // gs (V20): a table by nibble number.
    assert_eq!(
        plates(Rules::gs()),
        vec![(0x00, 0x00), (0xFF, 0xAA), (0x00, 0xAA), (0xFF, 0x00)]
    );
    // By default the pair of its own component (ISO 32000-1 §8.9.5.2): a known divergence.
    let rules = Rules::default();
    assert_eq!(
        plates(rules),
        vec![(0x00, 0xFF), (0x00, 0xAA), (0x00, 0x55), (0x00, 0x00)]
    );
    // 4 bits: the rule does not apply.
    let row4 = [0x00, 0x05, 0x00, 0x0A];
    let mut a = [0f32; 4];
    let mut b = [0f32; 4];
    Decode::new(&pairs, 4, Rules::gs()).numbers(&row4, 0, &mut a);
    Decode::new(&pairs, 4, rules).numbers(&row4, 0, &mut b);
    assert_eq!(a, b);
}

/// §3.5: 16 bits through `frac`: 65,536 values converge to 32,761; 0 and 1 give 0, FFFF exactly 1,
/// 8000 gives 0.5. The 'direct' rollback tells all 65,536 apart.
#[test]
fn sixteen_bits_through_frac() {
    let decode = Decode::new(&[(0.0, 1.0)], 16, Rules::default());
    let value = |d: &Decode, s: u16| {
        let mut f = [0f32];
        d.numbers(&s.to_be_bytes(), 0, &mut f);
        f[0]
    };
    let mut seen: Vec<u32> = (0..=u16::MAX)
        .map(|s| value(&decode, s).to_bits())
        .collect();
    seen.dedup();
    assert_eq!(seen.len(), 32_761);
    assert_eq!((value(&decode, 0), value(&decode, 1)), (0.0, 0.0));
    assert_eq!((value(&decode, 0xFFFF), value(&decode, 0x8000)), (1.0, 0.5));
    let direct = Decode::new(
        &[(0.0, 1.0)],
        16,
        Rules {
            frac16: false,
            ..Rules::default()
        },
    );
    let mut all: Vec<u32> = (0..=u16::MAX)
        .map(|s| value(&direct, s).to_bits())
        .collect();
    all.dedup();
    assert_eq!(all.len(), 65_536);
}

/// §3.3: 'arbitrary' 1, 2, 4 bits: the table L: the edges exact, inside D0 + v·(D1 − D0)/(n − 1) to
/// float32 precision.
#[test]
fn arbitrary_low_bits_lookup() {
    for bits in [1u8, 2, 4] {
        let n = (1u32 << bits) - 1;
        let decode = Decode::new(&[(0.2, 0.7)], bits, Rules::default());
        for v in 0..=n {
            let mut row = [0u8; 2];
            let shift = 8 - u32::from(bits);
            row[0] = (v << shift) as u8;
            let mut f = [0f32];
            decode.numbers(&row, 0, &mut f);
            let expected = 0.2 + f64::from(v) * 0.5 / f64::from(n);
            assert!(
                (f64::from(f[0]) - expected).abs() < 1e-6,
                "{bits} bits, v {v}: {}",
                f[0]
            );
            if v == 0 {
                assert_eq!(f[0], 0.2);
            }
            if v == n {
                assert_eq!(f[0], 0.7);
            }
        }
    }
}

/// §3.7: the gs index is (int)(f + 0.001). X3: 2 bits with `/Decode [0 1]` give 0, 0, 0, 1; X4: 8
/// bits with `/Decode [0 1.5]` give 0 up to A9 and 1 from AA; X6: 16 bits by default give 0, 0, 2,
/// 2, 256.
#[test]
fn indexed_index_gs() {
    let x3 = Decode::new(&[(0.0, 1.0)], 2, Rules::default());
    let got: Vec<u8> = (0..4u8)
        .map(|v| {
            let mut f = [0f32];
            x3.numbers(&[v << 6], 0, &mut f);
            index(f[0], 3)
        })
        .collect();
    assert_eq!(got, [0, 0, 0, 1]);
    let x4 = Decode::new(&[(0.0, 1.5)], 8, Rules::default());
    let at = |b: u8| {
        let mut f = [0f32];
        x4.numbers(&[b], 0, &mut f);
        index(f[0], 255)
    };
    assert_eq!((at(0x55), at(0xA9), at(0xAA)), (0, 0, 1));
    let x6 = Decode::new(&[(0.0, 65535.0)], 16, Rules::default());
    let got: Vec<i32> = [0u16, 1, 2, 3, 256]
        .iter()
        .map(|s| {
            let mut f = [0f32];
            x6.numbers(&s.to_be_bytes(), 0, &mut f);
            (f[0] + 0.001) as i32
        })
        .collect();
    assert_eq!(got, [0, 0, 2, 2, 256]);
    // An 8-bit index by default is the byte itself; outside [0, hival] the edges (X1).
    let x8 = Decode::new(&[(0.0, 255.0)], 8, Rules::default());
    for b in 0..=255u8 {
        let mut f = [0f32];
        x8.numbers(&[b], 0, &mut f);
        assert_eq!(f[0], f32::from(b));
        assert_eq!(index(f[0], 3), b.min(3));
    }
    assert_eq!(index(-0.6, 3), 0);
}

/// The index by the standard (ISO 32000-1 §8.6.6.3: 'rounded to the nearest integer', outside
/// 0…hival the nearest one) from [`Decode::exact`] is the same as the nearest integer to the
/// fraction D0 + s·(D1 − D0)/(2^bpc − 1) in integers (the midpoint rounds up). X4 `/Decode [0
/// 1.5]`: s/170 is ⌊(s + 85)/170⌋, at s = 0x55 exactly 0.5 gives index 1 (gs: 0); X3 `/Decode [0
/// 1]` 2 bits: s/3 is ⌊(2s + 3)/6⌋; `/Decode [0 77.5]` is a midpoint without loss in double;
/// `/Decode [3 −1]` 4 bits: 3 − 4s/15, outside [0, 3] the edges. The pairs as written
/// (`with_exact`): 0.1 instead of float32(0.1).
#[test]
fn indexed_index_standard() {
    let x4 = Decode::new(&[(0.0, 1.5)], 8, Rules::default());
    for s in 0..=255u8 {
        let want = ((u32::from(s) + 85) / 170) as u8;
        assert_eq!(
            indexed_index(x4.exact(&[s], 0, 0), 255),
            want,
            "X4, s = {s}"
        );
    }
    let mut f = [0f32];
    x4.numbers(&[0x55], 0, &mut f);
    assert_ne!(
        indexed_index(x4.exact(&[0x55], 0, 0), 255),
        index(f[0], 255)
    );
    // `/Decode [0 77.5]`: s·31/102 is ⌊(62s + 102)/204⌋; at s = 51 exactly 15.5 (dividing before
    // multiplying in double gives 15.499…, index 15).
    let mid = Decode::new(&[(0.0, 77.5)], 8, Rules::default());
    for s in 0..=255u8 {
        let want = ((62 * u32::from(s) + 102) / 204) as u8;
        assert_eq!(
            indexed_index(mid.exact(&[s], 0, 0), 255),
            want,
            "[0 77.5], s = {s}"
        );
    }
    let x3 = Decode::new(&[(0.0, 1.0)], 2, Rules::default());
    let got: Vec<u8> = (0..4u8)
        .map(|s| indexed_index(x3.exact(&[s << 6], 0, 0), 3))
        .collect();
    let want: Vec<u8> = (0..4u32).map(|s| ((2 * s + 3) / 6) as u8).collect();
    assert_eq!(got, want);
    // 3 − 4s/15 = (45 − 4s)/15: the nearest is ⌊(90 − 8s + 15)/30⌋, a negative one is 0.
    let down = Decode::new(&[(3.0, -1.0)], 4, Rules::default());
    for s in 0..16u8 {
        let twice = 105 - 8 * i32::from(s);
        let want = if twice < 0 {
            0
        } else {
            (twice / 30).min(3) as u8
        };
        assert_eq!(
            indexed_index(down.exact(&[s << 4], 0, 0), 3),
            want,
            "s = {s}"
        );
    }
    // The pairs as written: 0.1 + 0.1·s/255·… at s = 255 exactly D1.
    let written = Decode::new(&[(0.1, 2.6)], 8, Rules::default()).with_exact(&[(0.1, 2.6)]);
    assert_eq!(written.exact(&[255], 0, 0), 2.6);
    assert_eq!(written.exact(&[0], 0, 0), 0.1);
}

/// §5.3: the pdfi key preparation (M14–M24) and the 16-bit error (M21, M22).
#[test]
fn color_key_rules() {
    let key = |numbers: &[f64], bits: u8, indexed: bool| {
        ColorKey::new(numbers, bits, 1, indexed, true).unwrap()
    };
    let hides = |key: &ColorKey, v: u8| key.hides(&[v], 0);
    // M16: [63.6 128.4] → [64 128].
    let k = key(&[63.6, 128.4], 8, false).unwrap();
    assert!(!hides(&k, 63) && hides(&k, 64) && hides(&k, 128) && !hides(&k, 129));
    // M15: [300 400] → [44 144].
    let k = key(&[300.0, 400.0], 8, false).unwrap();
    assert!(!hides(&k, 43) && hides(&k, 44) && hides(&k, 144) && !hides(&k, 145));
    // M19: 1 bit [2 3]: no key; M20: [3 3] → [1 1]; M24: Indexed [1 5] → [1 1].
    assert!(key(&[2.0, 3.0], 1, false).is_none());
    let k = key(&[3.0, 3.0], 1, false).unwrap();
    assert!(hides(&k, 0x80) && !hides(&k, 0x00));
    let k = key(&[1.0, 5.0], 1, true).unwrap();
    assert!(hides(&k, 0x80) && !hides(&k, 0x00));
    // M14: min > max: no key; M18: [0 1] for 1 bit hides everything.
    assert!(key(&[200.0, 100.0], 8, false).is_none());
    let k = key(&[0.0, 1.0], 1, false).unwrap();
    assert!(hides(&k, 0x00) && hides(&k, 0x80));
    // M21: 16 bits [16448 32896] hide the samples 0400…0801; M22: [16384 32768]: 0 and 1.
    let wide =
        |numbers: &[f64], frac: bool| ColorKey::new(numbers, 16, 1, false, frac).unwrap().unwrap();
    let k = wide(&[16448.0, 32896.0], true);
    let at = |k: &ColorKey, s: u16| k.hides(&s.to_be_bytes(), 0);
    assert!(!at(&k, 0x03FF) && at(&k, 0x0400) && at(&k, 0x0801) && !at(&k, 0x0802));
    let k = wide(&[16384.0, 32768.0], true);
    assert!(at(&k, 0) && at(&k, 1) && !at(&k, 2) && !at(&k, 16384));
    // The rollback: comparison with the sample.
    let k = wide(&[16384.0, 32768.0], false);
    assert!(!at(&k, 1) && at(&k, 16384) && at(&k, 32768));
}

/// The `/Decode` of `/Interpolate` (§4.4 item 6) by default is applied to the filter output
/// linearly, f′ = D0 + f·(D1 − D0) (ISO 32000-1 §8.9.5.2; decision 2026-11-29): for 16 bits and for
/// 1–4 bits with an 'arbitrary' pair it is the same as the number by the pair [0 1] from the same
/// output; gs (I24–I27) differs: a known divergence.
#[test]
fn interpolated_decode_is_linear_by_standard() {
    for (bits, pair) in [
        (16u8, (1.0f32, 0.0f32)),
        (16, (0.2, 0.7)),
        (2, (0.2, 0.7)),
        (4, (0.9, 0.1)),
    ] {
        let unit = Decode::new(&[(0.0, 1.0)], bits, Rules::default());
        let decode = Decode::new(&[pair], bits, Rules::default());
        let gs = Decode::new(&[pair], bits, Rules::gs());
        let mut differs = false;
        for v in (0..=32_760u16).step_by(97) {
            let f = unit.filter_number(0, v);
            let want = (f64::from(pair.0) + f64::from(f) * f64::from(pair.1 - pair.0)) as f32;
            assert_eq!(decode.filter_number(0, v), want, "{bits} {pair:?} {v}");
            differs |= gs.filter_number(0, v) != want;
        }
        assert!(differs, "gs {bits} {pair:?}");
    }
}

/// §3.3 (FMA): for 8 bits of an 'arbitrary' type the number is D0 + b·F with one rounding
/// (`f32::mul_add`), F = f32((D1 − D0)/255); the rollback is a multiplication and an addition
/// separately. The pairs are chosen so that the paths differ in at least one b (otherwise the test
/// does not catch the rollback).
#[test]
fn arbitrary_eight_bits_fused() {
    let mut differs = 0;
    for pair in [(0.2f32, 0.7f32), (-0.37, 1.41), (0.9, 0.13)] {
        let pairs = vec![pair, pair];
        let fused = Decode::new(&pairs, 8, Rules::default());
        let split = Decode::new(
            &pairs,
            8,
            Rules {
                decode_fma: false,
                ..Rules::default()
            },
        );
        assert_eq!(fused.kind(), DecodeKind::Arbitrary);
        let f = (f64::from(pair.1 - pair.0) / 255.0) as f32;
        for b in 0..=255u8 {
            let (mut a, mut s) = ([0f32; 2], [0f32; 2]);
            fused.numbers(&[b, b], 0, &mut a);
            split.numbers(&[b, b], 0, &mut s);
            assert_eq!(a[0], f32::from(b).mul_add(f, pair.0), "{pair:?} {b}");
            assert_eq!(s[0], pair.0 + f32::from(b) * f, "{pair:?} {b}");
            differs += usize::from(a[0] != s[0]);
        }
    }
    assert!(differs > 0);
}

/// A row of the `/Interpolate` filter by planes is the pixels one by one: every depth, 1 to 4
/// components each with a pair of its own, the first pixel at any place of a byte, the tables by
/// component and by nibble, and a row that ends before the pixels do. A plane by a table is that of
/// one component.
#[test]
fn filter_planes_equal_filter_input() {
    let pairs = [(0.0, 1.0), (1.0, 0.0), (0.25, 0.75), (0.5, 1.0)];
    let mut noise = 0x0415u32;
    let row: Vec<u8> = (0..240)
        .map(|_| {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (noise >> 24) as u8
        })
        .collect();
    const PIXELS: usize = 21;
    for (bits, comps, nibble_tables) in [1u8, 2, 4, 8, 16]
        .into_iter()
        .flat_map(|bits| (1..=4usize).map(move |comps| (bits, comps)))
        .flat_map(|(bits, comps)| [false, true].map(|nibbles| (bits, comps, nibbles)))
    {
        let rules = Rules {
            nibble_tables,
            ..Rules::default()
        };
        // The kind goes by the first two pairs: `own` gives the third and the fourth component a
        // table of their own, `mixed` one table to all.
        let of = |pairs: &[(f32, f32)]| Decode::new(pairs, bits, rules);
        let (own, mixed) = ([(0.0, 1.0), (0.0, 1.0), pairs[2], pairs[1]], pairs);
        for decode in [of(&own[..comps]), of(&mixed[..comps]), of(&mixed[1..][..1])] {
            let comps = decode.components();
            for x in 0..10u32 {
                let whole = (usize::from(bits) * comps * (x as usize + PIXELS)).div_ceil(8);
                for bytes in [whole, whole - whole / 3] {
                    let row = &row[..bytes];
                    let mut pixels = vec![0u16; PIXELS * comps];
                    for (x, pixel) in (x..).zip(pixels.chunks_exact_mut(comps)) {
                        decode.filter_input(row, x, pixel);
                    }
                    for c in 0..comps {
                        let want: Vec<u16> =
                            pixels.iter().skip(c).step_by(comps).copied().collect();
                        let at = format!("{bits} bits {comps} comps from {x} in {bytes}: {c}");
                        let mut plane = [9u16; PIXELS];
                        decode.filter_plane(row, x, c, &mut plane);
                        assert_eq!(plane[..], want, "{at}");
                        if comps == 1 && bits <= 8 {
                            let table = std::array::from_fn(|v| decode.byte(0, v as u32));
                            let mut plane = [9u16; PIXELS];
                            table_plane(row, bits, x, &table, &mut plane);
                            assert_eq!(plane[..], want, "{at}, by a table");
                        }
                    }
                }
            }
        }
    }
}
