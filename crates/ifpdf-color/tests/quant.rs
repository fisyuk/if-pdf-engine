//! In `src/quant/tests.rs`.
//!
//!

use ifpdf_color::Intent;
use ifpdf_color::quant::{
    FRAC_MAX, cv, eight, frac_c, frac_t, gray_c, gray_k, gray_v, path_c, path_k, path_t, unit,
};

/// A real from a stream by §5.1 (as gs reads it; one rounding in 10·n + c).
fn gs(token: &str) -> f32 {
    let (int, frac) = token.split_once('.').unwrap_or((token, ""));
    let whole = int.bytes().fold(0i32, |n, d| {
        n.wrapping_mul(10).wrapping_add(i32::from(d - b'0'))
    });
    let (mut n, mut d) = (0f32, 1f32);
    for digit in frac.bytes() {
        if n > (f32::MAX - 9.0) / 10.0 {
            break;
        }
        n = n.mul_add(10.0, f32::from(digit - b'0'));
        d *= 10.0;
    }
    whole as f32 + n / d
}

/// Path C in integers (§5.3 item 3) = the float form ⌊u′·32760/65535 + ½⌋ on all u′.
#[test]
fn path_c_integer_equals_float_form() {
    for u in 0..=u16::MAX {
        let float = (f64::from(u) * 32760.0 / 65535.0 + 0.5).floor() as u16;
        assert_eq!(frac_c(u), float, "u′ = {u}");
    }
}

/// The exact formula of path T: ⌊t·32760 + ½⌋ as a fraction (t = m·2^e).
fn exact_t(t: f32) -> u16 {
    if t <= 0.0 {
        return 0;
    }
    if t >= 1.0 {
        return FRAC_MAX;
    }
    let bits = t.to_bits();
    let exponent = ((bits >> 23) & 0xFF) as i32;
    let (mantissa, shift) = if exponent == 0 {
        (u128::from(bits & 0x7F_FFFF), 149)
    } else {
        (u128::from((bits & 0x7F_FFFF) | 0x80_0000), 150 - exponent)
    };
    // t = mantissa / 2^shift; ⌊t·32760 + ½⌋ = ⌊(2·mantissa·32760 + 2^shift) / 2^(shift+1)⌋.
    let shift = shift as u32;
    if shift >= 120 {
        // t·32760 < 2^-80: less than ½.
        return 0;
    }
    ((2 * mantissa * 32760 + (1u128 << shift)) >> (shift + 1)) as u16
}

/// Path T in f64 = the exact formula (§5.4) at the 65,536 nodes t = k/65535 and near them.
#[test]
fn path_t_f64_equals_exact_on_nodes() {
    for k in 0..=u16::MAX {
        let t = (f64::from(k) / 65535.0) as f32;
        for t in [t, f32::from_bits(t.to_bits().saturating_add(1)), {
            f32::from_bits(t.to_bits().saturating_sub(1))
        }] {
            assert_eq!(frac_t(t), exact_t(t), "t = {t:e}");
        }
    }
    assert_eq!(frac_t(-0.0), 0);
    assert_eq!(frac_t(f32::NAN), 0);
    assert_eq!(frac_t(1.5), FRAC_MAX);
}

/// The same on all f32 of [0, 1] (about 1.07·10⁹ values) — in release: `cargo test --release -p
/// ifpdf-color --test quant -- --ignored`.
#[test]
#[ignore]
fn path_t_f64_equals_exact_on_all_floats() {
    let last = 1.0f32.to_bits();
    for bits in 0..=last {
        let t = f32::from_bits(bits);
        assert_eq!(frac_t(t), exact_t(t), "t = {t:e}");
    }
}

/// The paths do not decrease (§5.3, §5.4); the ends: 0 → 0, 100 % → 65535.
#[test]
fn paths_do_not_decrease() {
    for u in 1..=u16::MAX {
        assert!(path_c(u) >= path_c(u - 1), "C, u = {u}");
    }
    let mut last = 0;
    for k in 0..=u16::MAX {
        let value = path_t(f32::from(k) / 65535.0);
        assert!(value >= last, "T, k = {k}");
        last = value;
    }
    assert_eq!((path_c(0), path_c(65535)), (0, 65535));
    assert_eq!((path_t(0.0), path_t(1.0)), (0, 65535));
    assert_eq!(cv(FRAC_MAX), 65535);
}

/// §5.6: where paths K, T and C diverge (16 bit and 8 bit).
#[test]
fn table_5_6() {
    let rows = [
        ("0.003898680", 254, 256, 254),
        ("0.070321202", 4609, 4609, 4607),
        ("0.5", 32767, 32767, 32767),
        ("0.25", 16383, 16383, 16383),
    ];
    for (token, k, t, c) in rows {
        let value = gs(token);
        assert_eq!(path_k(unit(value)), k, "K {token}");
        assert_eq!(path_t(value), t, "T {token}");
        assert_eq!(path_c(unit(value)), c, "C {token}");
    }
    assert_eq!(unit(gs("0.003898680")), 255);
    assert_eq!(unit(gs("0.070321202")), 4608);
    // 8 bit: 0 / 1 / 0 and 18 / 18 / 17.
    assert_eq!(
        (
            eight(path_k(255)),
            eight(path_t(gs("0.003898680"))),
            eight(path_c(255))
        ),
        (0, 1, 0)
    );
    assert_eq!(
        (eight(4609), eight(path_t(gs("0.070321202"))), eight(4607)),
        (18, 18, 17)
    );
}

/// §10, cases T and S (path T), A01–A04 (path C through the DeviceCMYK alternate, C = t).
#[test]
fn cases_paths_t_and_c() {
    let t = [
        ("S01", "0.5", 32767),
        ("S02", "0.003898680", 256),
        ("S03", "0.003921569", 256),
        ("S04", "0.00196", 128),
        ("S05", "0.25", 16383),
        ("S06", "0.070321202", 4609),
        ("S07", "1", 65535),
        ("S08", "1.5", 65535),
        ("S09", "0.003898680", 256),
    ];
    for (name, token, expected) in t {
        assert_eq!(path_t(gs(token)), expected, "{name}");
    }
    let c = [
        ("A01", "0.5", 32767),
        ("A02", "0.070321202", 4607),
        ("A03", "0.003898680", 254),
        ("A04", "0.25", 16383),
    ];
    for (name, token, expected) in c {
        assert_eq!(path_c(unit(gs(token))), expected, "{name}");
    }
}

/// Gray by path C (§4.4 item 3): the DeviceGray alternate A05–A07, G20, G21 and the Indexed base
/// I09–I11, G22 (the tint f32(b·(1/255)), §4.7).
#[test]
fn gray_path_c_cases() {
    use Intent::*;
    let alternate = [
        ("A05", "0.5", RelativeColorimetric, 32767),
        ("A06", "0.25", RelativeColorimetric, 49151),
        ("A07", "0.0703", RelativeColorimetric, 60928),
        ("G20", "0.25", Perceptual, 48981),
        ("G21", "0.25", RelativeColorimetric, 49151),
    ];
    for (name, token, intent, expected) in alternate {
        assert_eq!(gray_c(gs(token), intent), expected, "{name}");
    }
    let indexed = |b: u8| (f64::from(b) * (1.0 / 255.0)) as f32;
    let entries = [
        ("I09", 1, RelativeColorimetric, 65279),
        ("I10", 127, RelativeColorimetric, 32896),
        ("I11", 128, RelativeColorimetric, 32639),
        ("G22", 128, Perceptual, 32525),
    ];
    for (name, b, intent, expected) in entries {
        assert_eq!(gray_c(indexed(b), intent), expected, "{name}");
    }
}

/// Gray by path C differs from path K of the same curve — a relation of the two paths of §4.4 item
/// 3: the paths coincide where frac of path K and path C coincide, and only there.
#[test]
fn gray_paths_share_curve() {
    for intent in [Intent::RelativeColorimetric, Intent::Perceptual] {
        for k in 0..=1000u32 {
            let g = k as f32 / 1000.0;
            let v = gray_v(unit(g), intent);
            assert_eq!(gray_c(g, intent), path_c(v));
            assert_eq!(gray_k(g, intent), path_k(v));
        }
    }
}
