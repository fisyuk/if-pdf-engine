//! Image clip. The input row of the `/Interpolate` filter — only the samples of the weights of the
//! visible columns: the pixels inside a rectangular clip equal the pixels of the same image without
//! a clip — for a colour image (with a row flip, reduction, Indexed, 16 bit), for an `ImageMask` by
//! the filter and for an `ImageMask` through the mask enlargement. A clip by a comb of bands
//! (search of the row segment): the pixels of the bands — as without a clip, the others — empty;
//! the same cases and nearest-neighbour sampling with a slope. Without gs.
//!

mod common;

use common::*;
use ifpdf_render::{Options, Plates, Rendered, Samples, render};

const W: u32 = 48;
const H: u32 = 36;

/// A case: the image dictionary, the data, the `cm` matrix, the content prefix.
struct Case {
    name: &'static str,
    dict: String,
    data: Vec<u8>,
    cm: &'static str,
    pre: &'static str,
}

fn bytes(rng: &mut Lcg, n: usize) -> Vec<u8> {
    (0..n).map(|_| rng.below(256) as u8).collect()
}

fn cases() -> Vec<Case> {
    let mut rng = Lcg(0x5117_0031);
    let mut list = Vec::new();
    let image =
        |w: u32, h: u32, rest: &str| format!("/Width {w} /Height {h} /Interpolate true {rest}");
    list.push(Case {
        name: "RGB 7×5 enlargement",
        dict: image(7, 5, "/ColorSpace /DeviceRGB /BitsPerComponent 8"),
        data: bytes(&mut rng, 7 * 5 * 3),
        cm: "30 0 0 22 6 7",
        pre: "",
    });
    list.push(Case {
        name: "RGB 7×5 mirrored",
        dict: image(7, 5, "/ColorSpace /DeviceRGB /BitsPerComponent 8"),
        data: bytes(&mut rng, 7 * 5 * 3),
        cm: "-30 0 0 22 40 7",
        pre: "",
    });
    list.push(Case {
        name: "gray 90×4 reduction",
        dict: image(90, 4, "/ColorSpace /DeviceGray /BitsPerComponent 8"),
        data: bytes(&mut rng, 90 * 4),
        cm: "30 0 0 20 5 5",
        pre: "",
    });
    list.push(Case {
        name: "gray 90×4 reduction mirrored",
        dict: image(90, 4, "/ColorSpace /DeviceGray /BitsPerComponent 8"),
        data: bytes(&mut rng, 90 * 4),
        cm: "-30 0 0 20 38 5",
        pre: "",
    });
    list.push(Case {
        name: "Indexed 2 bits 6×5",
        dict: image(
            6,
            5,
            "/ColorSpace [/Indexed /DeviceRGB 3 <ff0000 00ff00 0000ff 808080>] /BitsPerComponent 2",
        ),
        data: bytes(&mut rng, 2 * 5),
        cm: "32 0 0 24 6 6",
        pre: "",
    });
    list.push(Case {
        name: "CMYK 16 bits 5×4",
        dict: image(5, 4, "/ColorSpace /DeviceCMYK /BitsPerComponent 16"),
        data: bytes(&mut rng, 5 * 4 * 8),
        cm: "34 0 0 26 7 5",
        pre: "",
    });
    list.push(Case {
        name: "ImageMask 20×16 by a filter",
        dict: image(20, 16, "/ImageMask true"),
        data: bytes(&mut rng, 3 * 16),
        cm: "30 0 0 24 5 5",
        pre: "0 0 0 1 k ",
    });
    list.push(Case {
        name: "ImageMask 60×10 reduction mirrored",
        dict: image(60, 10, "/ImageMask true"),
        data: bytes(&mut rng, 8 * 10),
        cm: "-30 0 0 20 40 5",
        pre: "0 0 0 1 k ",
    });
    list.push(Case {
        name: "ImageMask 6×5 mask enlargement",
        dict: image(6, 5, "/ImageMask true"),
        data: bytes(&mut rng, 5),
        cm: "33 0 0 26 5 5",
        pre: "0 0 0 1 k ",
    });
    list
}

fn draw(case: &Case, clip: &str) -> Plates {
    rendered(case, clip, false).plates
}

fn rendered(case: &Case, clip: &str, smooth: bool) -> Rendered {
    let content = format!("{}q {clip}{} cm /Im0 Do Q", case.pre, case.cm);
    let mut pdf = Pdf::new(&format!("0 0 {W} {H}"), &content);
    pdf.resources = "/XObject << /Im0 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!("/Type /XObject /Subtype /Image {}", case.dict),
        &case.data,
    ));
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.smooth_mask = smooth;
    render(&doc, &page, &options).unwrap_or_else(|e| {
        panic!("{}: {e}", case.name);
    })
}

fn at(plates: &Plates, plane: usize, x: u32, y: u32) -> u16 {
    let i = (y * plates.width + x) as usize;
    match &plates.planes[plane].samples {
        Samples::U8(v) => u16::from(v[i]),
        Samples::U16(v) => v[i],
    }
}

#[test]
fn clipped_interpolation_equals_whole() {
    let mut rng = Lcg(0x5117_0032);
    let mut inked = 0usize;
    for case in cases() {
        let whole = draw(&case, "");
        assert_eq!((whole.width, whole.height), (W, H));
        for _ in 0..8 {
            let x0 = rng.below(u64::from(W) - 8) as u32;
            let x1 = x0 + 4 + rng.below(u64::from(W - x0 - 3)) as u32;
            let y0 = rng.below(u64::from(H) - 8) as u32;
            let y1 = y0 + 4 + rng.below(u64::from(H - y0 - 3)) as u32;
            let clip = format!("{x0} {y0} {} {} re W n ", x1.min(W) - x0, y1.min(H) - y0);
            let part = draw(&case, &clip);
            assert_eq!(part.planes.len(), whole.planes.len(), "{}", case.name);
            // Inside the clip there is no edge pixel; row 0 of the raster is the top of the page.
            for y in (H - y1.min(H) + 1)..(H - y0).saturating_sub(1) {
                for x in (x0 + 1)..x1.min(W).saturating_sub(1) {
                    for plane in 0..whole.planes.len() {
                        let (a, b) = (at(&whole, plane, x, y), at(&part, plane, x, y));
                        assert_eq!(
                            a, b,
                            "{}: clip {x0} {y0} {x1} {y1}, pixel ({x}, {y}), plate {plane}",
                            case.name
                        );
                        inked += usize::from(a != 0);
                    }
                }
            }
        }
    }
    assert!(inked > 1000, "painted {inked}");
}

/// The cases of nearest-neighbour sampling: colour, slanted, `ImageMask`.
fn nearest() -> Vec<Case> {
    let mut rng = Lcg(0x5117_0033);
    vec![
        Case {
            name: "RGB 13×9 nearest",
            dict: "/Width 13 /Height 9 /ColorSpace /DeviceRGB /BitsPerComponent 8".into(),
            data: bytes(&mut rng, 13 * 9 * 3),
            cm: "40 0 0 30 3 3",
            pre: "",
        },
        Case {
            name: "gray 11×7 slant",
            dict: "/Width 11 /Height 7 /ColorSpace /DeviceGray /BitsPerComponent 8".into(),
            data: bytes(&mut rng, 11 * 7),
            cm: "30 10 -8 25 12 2",
            pre: "",
        },
        Case {
            name: "ImageMask 17×11 nearest",
            dict: "/Width 17 /Height 11 /ImageMask true".into(),
            data: bytes(&mut rng, 3 * 11),
            cm: "40 0 0 30 4 3",
            pre: "0 0 0 1 k ",
        },
    ]
}

#[test]
fn comb_clip_equals_whole() {
    let mut rng = Lcg(0x5117_0034);
    let mut inked = 0usize;
    for case in cases().into_iter().chain(nearest()) {
        let whole = draw(&case, "");
        for _ in 0..4 {
            // Bands [a, b) over the whole height (integer points are pixel boundaries at 72 ppi),
            // between them — gaps of at least 3.
            let mut bands = Vec::new();
            let mut x = rng.below(4) as u32;
            while x + 2 < W {
                let b = (x + 2 + rng.below(5) as u32).min(W);
                bands.push((x, b));
                x = b + 3 + rng.below(4) as u32;
            }
            let clip: String = bands
                .iter()
                .map(|(a, b)| format!("{a} 0 {} {H} re ", b - a))
                .collect::<String>()
                + "W n ";
            let part = draw(&case, &clip);
            for y in 0..H {
                for x in 0..W {
                    let inner = bands.iter().any(|&(a, b)| x >= a && x < b);
                    for plane in 0..whole.planes.len() {
                        let (a, b) = (at(&whole, plane, x, y), at(&part, plane, x, y));
                        let want = if inner { a } else { 0 };
                        assert_eq!(b, want, "{}: bands {bands:?}, ({x}, {y})", case.name);
                        inked += usize::from(inner && a != 0);
                    }
                }
            }
        }
    }
    assert!(inked > 1000, "painted {inked}");
}

/// The 'smooth colour' mask (R9, R14) — only for DeviceGray with `/Interpolate`: RGB, CMYK,
/// Indexed and `ImageMask` do not have it.
#[test]
fn smooth_mask_only_for_device_gray() {
    for case in cases() {
        let gray = case.dict.contains("/DeviceGray") && !case.dict.contains("/Indexed");
        let mask = rendered(&case, "", true)
            .smooth
            .expect("the mask is requested");
        let marked = mask.sources.iter().filter(|s| s.is_some()).count();
        assert_eq!(marked > 0, gray, "{}: {marked}", case.name);
    }
}
