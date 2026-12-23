//! Output of a device RGB or grey page buffer (ISO 32000-2 §11.4.7): channels on white without
//! conversion, the buffer of the page group `/CS` — on white in its own space, then conversion;
//! with alpha — the unmultiplied colour and the alpha separately.
//!
//!

use ifpdf_blend::{Convert, Ink, Layout, Mode, Rect, Source, Stack, Work};

const RGB: Layout = Layout {
    process: 3,
    spots: 0,
};

const GRAY: Layout = Layout {
    process: 1,
    spots: 0,
};

const CMYK: Layout = Layout {
    process: 4,
    spots: 0,
};

/// Non-linear conversion CMYK → RGB: v → 255 − min(255, 2·c) over the first three channels; with it
/// the orders 'on white, then conversion' and the reverse give different results.
struct Clamp;

impl Convert for Clamp {
    fn convert(&mut self, from: u8, to: u8, src: &[u8], dst: &mut [u8]) {
        let (from, to) = (usize::from(from), usize::from(to));
        for (s, d) in src.chunks_exact(from).zip(dst.chunks_exact_mut(to)) {
            for (i, v) in d.iter_mut().enumerate() {
                let c = u16::from(s.get(i).copied().unwrap_or(0));
                *v = 255 - (2 * c).min(255) as u8;
            }
        }
    }
}

/// Conversion 'the mean of the input into every output channel': 1 → 3 — grey into three channels,
/// 3 → 1 — the mean; a relation for conversions between additive buffers.
struct Mean;

impl Convert for Mean {
    fn convert(&mut self, from: u8, to: u8, src: &[u8], dst: &mut [u8]) {
        let (from, to) = (usize::from(from), usize::from(to));
        for (s, d) in src.chunks_exact(from).zip(dst.chunks_exact_mut(to)) {
            let sum: usize = s.iter().map(|&v| usize::from(v)).sum();
            d.fill((sum / from) as u8);
        }
    }
}

fn work() -> Work {
    Work::new(1 << 30, 1 << 40)
}

/// A 2 × 1 page: the left pixel is filled with `ink` with alpha `alpha`, the right one is empty.
fn page(layout: Layout, ink: &[u8], alpha: u8, w: &mut Work) -> Stack {
    let mut stack = Stack::new(Rect::new(0, 0, 2, 1), layout, None, w).unwrap();
    let src = Source {
        ink: Ink::Const(ink),
        alpha,
        shape: 255,
        mode: Mode::Normal,
        overprint: None,
    };
    stack.mark(0, 0, 1, &src, w).unwrap();
    stack
}

fn pixel(planes: &[Vec<u8>], x: usize) -> Vec<u8> {
    planes.iter().map(|p| p[x]).collect()
}

/// M10, M17: a device buffer — on white without conversion; an empty pixel is white.
#[test]
fn device_buffer_on_white() {
    let mut w = work();
    let planes = page(RGB, &[255, 0, 0], 128, &mut w)
        .finish_device(3, None, false, &mut w)
        .unwrap();
    assert_eq!(planes.len(), 3);
    assert_eq!(pixel(&planes, 0), [255, 127, 127], "M10");
    assert_eq!(pixel(&planes, 1), [255, 255, 255], "M17");
}

/// M11, M17: with alpha the channels are not laid on white; an empty pixel is (255, 255, 255, 0).
#[test]
fn device_buffer_with_alpha() {
    let mut w = work();
    let planes = page(RGB, &[255, 0, 0], 128, &mut w)
        .finish_device(3, None, true, &mut w)
        .unwrap();
    assert_eq!(planes.len(), 4);
    assert_eq!(pixel(&planes, 0), [255, 0, 0, 128], "M11");
    assert_eq!(pixel(&planes, 1), [255, 255, 255, 0], "M17");
}

/// M12, M13: the CMYK buffer of the page group — on white in CMYK, then conversion (the reverse
/// order would give 127 in R); with alpha — conversion of the unmultiplied colour, an empty one —
/// white.
#[test]
fn page_group_buffer_white_then_convert() {
    let mut w = work();
    let planes = page(CMYK, &[200, 0, 0, 0], 128, &mut w)
        .finish_device(3, Some(&mut Clamp), false, &mut w)
        .unwrap();
    let px = pixel(&planes, 0);
    assert!(
        (54..=56).contains(&px[0]),
        "on white, then the conversion: {px:?}"
    );
    assert_eq!(px[1..], [255, 255]);
    assert_eq!(pixel(&planes, 1), [255, 255, 255]);
    let mut w = work();
    let planes = page(CMYK, &[200, 0, 0, 0], 128, &mut w)
        .finish_device(3, Some(&mut Clamp), true, &mut w)
        .unwrap();
    assert_eq!(pixel(&planes, 0), [0, 255, 255, 128]);
    assert_eq!(pixel(&planes, 1), [255, 255, 255, 0]);
}

/// A non-device buffer without conversion — an error, not a panic.
#[test]
fn page_group_buffer_without_convert_is_error() {
    let mut w = work();
    assert!(
        page(CMYK, &[200, 0, 0, 0], 255, &mut w)
            .finish_device(3, None, false, &mut w)
            .is_err()
    );
}

/// Step 2 item 2: 1 → 1 without conversion — on white, like an RGB channel with the same value
/// (M10).
#[test]
fn gray_device_buffer_on_white() {
    let mut w = work();
    let rgb = page(RGB, &[255, 0, 0], 128, &mut w)
        .finish_device(3, None, false, &mut w)
        .unwrap();
    let mut w = work();
    let gray = page(GRAY, &[0], 128, &mut w)
        .finish_device(1, None, false, &mut w)
        .unwrap();
    assert_eq!(gray.len(), 1);
    assert_eq!(pixel(&gray, 0), [pixel(&rgb, 0)[1]]);
    assert_eq!(pixel(&gray, 1), [255]);
}

/// Step 2 item 2: 3 → 1 and 1 → 3 — on white in its own space, then conversion: the output equals
/// the conversion of a buffer laid on white without conversion; an empty pixel is white.
#[test]
fn additive_buffers_white_then_convert() {
    for (layout, ink, to) in [(RGB, &[200u8, 40, 90][..], 1u8), (GRAY, &[60u8][..], 3)] {
        let mut w = work();
        let own = page(layout, ink, 128, &mut w)
            .finish_device(layout.process, None, false, &mut w)
            .unwrap();
        let mut w = work();
        let planes = page(layout, ink, 128, &mut w)
            .finish_device(to, Some(&mut Mean), false, &mut w)
            .unwrap();
        assert_eq!(planes.len(), usize::from(to));
        let src = pixel(&own, 0);
        let mut want = vec![0; usize::from(to)];
        Mean.convert(layout.process, to, &src, &mut want);
        assert_eq!(pixel(&planes, 0), want, "{} → {to}", layout.process);
        assert_eq!(pixel(&planes, 1), vec![255; usize::from(to)]);
    }
}

/// Step 2 item 2: 4 → 1 — on white in CMYK, then conversion: like channel R of conversion 4 → 3
/// (M12).
#[test]
fn cmyk_page_group_to_gray() {
    let mut w = work();
    let rgb = page(CMYK, &[200, 0, 0, 0], 128, &mut w)
        .finish_device(3, Some(&mut Clamp), false, &mut w)
        .unwrap();
    let mut w = work();
    let gray = page(CMYK, &[200, 0, 0, 0], 128, &mut w)
        .finish_device(1, Some(&mut Clamp), false, &mut w)
        .unwrap();
    assert_eq!(gray.len(), 1);
    assert_eq!(pixel(&gray, 0), [pixel(&rgb, 0)[0]]);
    assert_eq!(pixel(&gray, 1), [255]);
}
