//! The colour of an image sample: [`Converter::image`] — the same pipeline as for a fill (a number
//! outside the range — the nearest permitted one, ISO 32000-1 §8.9.5.2), the overprint flag and OPM
//! are explicit.
//!
//! Relations: equals [`Converter::convert`] inside [0, 1] and outside; OPM is explicit.
mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::{file, open};
use ifpdf_color::quant::Intent;
use ifpdf_color::{Converter, Ink, Options, Painted, planes};
use ifpdf_content::{ColorSpace, Interpreter};

/// The values of the four process planes of `image` and of `convert` for the numbers `c`.
fn both(space: ColorSpace, c: &[f32], flag: bool, mode: u8) -> ([u16; 4], [u16; 4], Vec<bool>) {
    let doc = open(file(b"", "<<>>", &BTreeMap::new()));
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let inks = interpreter.inks(&page).unwrap();
    let options = Options::default();
    let planes = planes(&inks.inks, &options.limits).unwrap();
    let mut converter = Converter::new(&doc, &planes, &options).unwrap();
    let space = Arc::new(space);
    let mut ink = Ink::new(&planes);
    let painted = converter
        .image(
            &space,
            c,
            Intent::RelativeColorimetric,
            flag,
            mode,
            false,
            &mut ink,
        )
        .unwrap();
    assert_eq!(painted, Painted::Ink);
    let image: [u16; 4] = ink.values[..4].try_into().unwrap();
    let drawn = (0..4).map(|p| ink.is_drawn(p)).collect();
    let mut out = vec![0u16; planes.count()];
    converter
        .convert(&space, c, Intent::RelativeColorimetric, &mut out)
        .unwrap();
    (image, out[..4].try_into().unwrap(), drawn)
}

/// The image input equals the fill input both inside [0, 1] (V26) and outside: a value outside the
/// range — the nearest permitted one (ISO 32000-1 §8.9.5.2; decision of 2026-11-29 'the standard is
/// stronger than gs'). gs wraps u mod 2¹⁶ (V4, V5: f = −0.1 → K 19, f = 1.05 → K F3) — a known
/// divergence.
#[test]
fn image_equals_fill_inside_and_outside_unit_range() {
    for c in [
        0.0f32,
        0.2,
        0.5,
        128.0 / 255.0,
        0.999,
        1.0,
        -0.1,
        1.05,
        -0.5,
        1.5,
        33_000.0,
        1e6,
        -40_000.0,
    ] {
        let (image, fill, _) = both(ColorSpace::DeviceCMYK, &[c, 0.0, c, 1.0], false, 0);
        assert_eq!(image, fill, "CMYK {c}");
        let (image, fill, _) = both(ColorSpace::DeviceGray, &[c], false, 0);
        assert_eq!(image, fill, "Gray {c}");
    }
    // Outside [0, 1] — the edge of the range: −0.1 as 0, 1.05 as 1.
    let gray = |c: f32| both(ColorSpace::DeviceGray, &[c], false, 0).0;
    assert_eq!((gray(-0.1), gray(1.05)), (gray(0.0), gray(1.0)));
}

/// OPM explicit: CMYK with the flag and OPM 0 paints all four process planes, with OPM 1 — only the
/// components > 0.5/255 (§8: an image has OPM 0, M6).
#[test]
fn explicit_overprint_mode() {
    let c = [0.0, 0.0, 0.0, 0.5];
    let (_, _, drawn) = both(ColorSpace::DeviceCMYK, &c, true, 0);
    assert_eq!(drawn, [true; 4]);
    let (_, _, drawn) = both(ColorSpace::DeviceCMYK, &c, true, 1);
    assert_eq!(drawn, [false, false, false, true]);
}
