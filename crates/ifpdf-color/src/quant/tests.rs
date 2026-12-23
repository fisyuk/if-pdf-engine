//
//
//

use super::*;

/// A real from a stream by §5.1: this is how gs reads it.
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
        n = 10f32.mul_add(n, f32::from(digit - b'0'));
        d *= 10.0;
    }
    whole as f32 + n / d
}

/// §5.2: path K does not decrease, 0 and 1 → 0, 2 → 2 (the first nonzero), 65535 → 65535.
#[test]
fn path_k_properties() {
    assert_eq!(
        (path_k(0), path_k(1), path_k(2), path_k(65535)),
        (0, 0, 2, 65535)
    );
    for u in 1..=u16::MAX {
        assert!(path_k(u) >= path_k(u - 1), "u = {u}");
    }
}

/// u = ⌊c·65535⌋ after clamping (§5.1, §5.2 item 1).
#[test]
fn unit_clamps_and_floors() {
    assert_eq!(unit(-0.5), 0);
    assert_eq!(unit(1.5), 65535);
    assert_eq!(unit(f32::NAN), 0);
    assert_eq!(unit(0.5), 32767);
    assert_eq!(unit(1.0), 65535);
}

/// DeviceCMYK, H27, H28 (16 bits) and §5.6 (`k`).
#[test]
fn cmyk_cases() {
    let eight_bit = [
        ("H01", "0.002", 0),
        ("H02", "0.003", 0),
        ("H03", "0.1", 25),
        ("H04", "0.2", 51),
        ("H05", "0.25", 63),
        ("H06", "0.3", 76),
        ("H07", "0.5", 127),
        ("H08", "0.7", 179),
        ("H09", "0.75", 191),
        ("H10", "0.999", 255),
        ("H11", "1", 255),
        ("H12", "0.0039215", 1),
        ("H13", "0.00390625", 0),
    ];
    for (name, c, expected) in eight_bit {
        assert_eq!(eight(cmyk(gs(c))), expected, "{name}");
    }
    assert_eq!(cmyk(gs("0.5")), 32767, "H27");
    assert_eq!(cmyk(gs("0.25")), 16383, "H28");
    assert_eq!(cmyk(gs("0.003898680")), 254, "§5.6, u = 255");
    assert_eq!(cmyk(gs("0.070321202")), 4609, "§5.6, u = 4608");
}

//
//
#[test]
fn gray_cases() {
    use Intent::*;
    let eight_bit = [
        ("H14", "0", 255),
        ("H15", "0.1", 230),
        ("H16", "0.25", 191),
        ("H17", "0.5", 127),
        ("H18", "0.75", 63),
        ("H19", "0.9", 25),
        ("H20", "0.95", 12),
        ("H21", "1", 0),
        ("H22", "0.261699855", 189),
        ("H23", "0.261715114", 188),
    ];
    for (name, g, expected) in eight_bit {
        assert_eq!(
            eight(gray_k(gs(g), RelativeColorimetric)),
            expected,
            "{name}"
        );
    }
    let sixteen = [
        ("H29", "0.5", RelativeColorimetric, 32767),
        ("H30", "0.257824063", RelativeColorimetric, 48639),
        ("H31", "0.257839322", RelativeColorimetric, 48637),
        ("G01", "0", RelativeColorimetric, 65535),
        ("G02", "0.003921569", RelativeColorimetric, 65279),
        ("G03", "0.5", RelativeColorimetric, 32767),
        ("G04", "0.261714657", RelativeColorimetric, 48383),
        ("G05", "1", RelativeColorimetric, 0),
        ("G08", "0", Perceptual, 65307),
        ("G09", "0.003921569", Perceptual, 65051),
        ("G10", "0.0625", RelativeColorimetric, 61440),
        ("G11", "0.0625", Perceptual, 61226),
        ("G12", "0.5625", RelativeColorimetric, 28672),
        ("G13", "0.5625", Perceptual, 28572),
        ("G14", "0.5", Saturation, 32653),
        ("G15", "0.5625", AbsoluteColorimetric, 28672),
        ("G24", "1", Perceptual, 0),
    ];
    for (name, g, intent, expected) in sixteen {
        let cv = gray_k(gs(g), intent);
        assert_eq!(cv, expected, "{name}");
        // All cases of §10: 8 bits = 16 bits >> 8.
        assert_eq!(u16::from(eight(cv)), cv >> 8, "{name}");
    }
    // G25: DeviceCMYK does not depend on the intent — K 0.5 by path K.
    assert_eq!(cmyk(gs("0.5")), 32767, "G25");
}

/// §4.4: the curve does not increase, the ends are the nodes y₀ and y₄₈; Absolute = Relative,
/// Saturation = Perceptual.
#[test]
fn gray_curve_properties() {
    for intent in [Intent::RelativeColorimetric, Intent::Perceptual] {
        let y = nodes(intent);
        assert_eq!((gray_v(0, intent), gray_v(65535, intent)), (y[0], y[48]));
        for u in 1..=u16::MAX {
            assert!(gray_v(u, intent) <= gray_v(u - 1, intent), "u = {u}");
        }
    }
    for u in 0..=u16::MAX {
        assert_eq!(
            gray_v(u, Intent::AbsoluteColorimetric),
            gray_v(u, Intent::RelativeColorimetric)
        );
        assert_eq!(gray_v(u, Intent::Saturation), gray_v(u, Intent::Perceptual));
    }
}

/// §4.4, 'Where this is visible in 8 bits': the simple formula K = 1 − gray (v = 65535 − u) gives
/// in 8 bits 1 more than gs on 228 inputs at Relative, the first ones — 17151, 17407, 17663; at
/// Perceptual it diverges on 29 379 inputs.
#[test]
fn simple_formula_differs_where_measured() {
    let differs = |intent: Intent| -> Vec<u16> {
        (0..=u16::MAX)
            .filter(|&u| eight(path_k(65535 - u)) != eight(path_k(gray_v(u, intent))))
            .collect()
    };
    let relative = differs(Intent::RelativeColorimetric);
    assert_eq!(relative.len(), 228);
    assert_eq!(&relative[..3], &[17151, 17407, 17663]);
    assert!(
        relative.iter().all(|&u| eight(path_k(65535 - u))
            == eight(path_k(gray_v(u, Intent::RelativeColorimetric))) + 1)
    );
    assert_eq!(differs(Intent::Perceptual).len(), 29_379);
}

/// §4.4: Perceptual differs from Relative in 16 bits on 65 263 inputs of 65 536, in 8 bits — on 29
/// 151.
#[test]
fn intents_differ_where_measured() {
    let k = |u: u16, intent| path_k(gray_v(u, intent));
    let (p, r) = (Intent::Perceptual, Intent::RelativeColorimetric);
    let sixteen = (0..=u16::MAX).filter(|&u| k(u, p) != k(u, r)).count();
    let eight_bit = (0..=u16::MAX)
        .filter(|&u| eight(k(u, p)) != eight(k(u, r)))
        .count();
    assert_eq!((sixteen, eight_bit), (65_263, 29_151));
}

//
//
#[test]
fn screen_w_recovers_frac() {
    let n = |w: u16| w / 2 - w / 8192;
    let missed: Vec<u16> = (0..=FRAC_MAX)
        .filter(|&frac| n(screen_w(cv(frac))) != frac)
        .collect();
    assert!(missed.is_empty(), "frac missed: {missed:?}");
}
