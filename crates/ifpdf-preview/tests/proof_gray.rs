//! The grey proof and flat image files: the link `output` → `gray` of the set, its relation to
//! the RGB proof, grey PNG and JPEG, JPEG RGB.

use ifpdf_icc::{Limits, Model, Options, Profile, Transform};
use ifpdf_preview::{Image, Samples, gray_from_composite, narrow, srgb_from_composite};
use ifpdf_render::Profiles;

/// CMYK fills: white, K 100 %, process and mixed.
const FILLS: [[u8; 4]; 8] = [
    [0, 0, 0, 0],
    [0, 0, 0, 255],
    [255, 0, 0, 0],
    [0, 255, 0, 0],
    [0, 0, 255, 0],
    [51, 102, 153, 25],
    [200, 150, 100, 50],
    [255, 255, 255, 255],
];

/// The link from the test: the built-in `output` → `gray`, default options, 16 bit.
fn link_gray(cmyk: [u8; 4]) -> u8 {
    let p = Profiles::default();
    let b = p.bytes();
    let limits = Limits::default();
    let output = Profile::from_bytes(b.output, &limits).unwrap();
    let gray = Profile::from_bytes(b.gray, &limits).unwrap();
    let t = Transform::new(
        &output,
        Model::Cmyk,
        &gray,
        Model::Gray,
        &Options::default(),
        &limits,
    )
    .unwrap();
    let input: Vec<u16> = cmyk.iter().map(|&v| u16::from(v) * 257).collect();
    let mut out = [0u16; 1];
    t.apply(&input, &mut out).unwrap();
    narrow(out[0])
}

/// The function of item 2 — the link `output` → `gray` of the set with default options; white →
/// 255.
#[test]
fn gray_proof_is_the_output_to_gray_link() {
    let cmyk: Vec<u8> = FILLS.iter().flatten().copied().collect();
    let gray = gray_from_composite(&cmyk, &Profiles::default()).unwrap();
    let want: Vec<u8> = FILLS.iter().map(|&f| link_gray(f)).collect();
    assert_eq!(gray, want);
    assert_eq!(gray[0], 255, "white");
}

/// 8-bit sRGB → linear (IEC 61966-2-1, 5.2).
fn linear(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear → 8-bit sRGB (IEC 61966-2-1, 5.3).
fn encode(y: f64) -> f64 {
    let v = if y <= 0.003_130_8 {
        12.92 * y
    } else {
        1.055 * y.powf(1.0 / 2.4) - 0.055
    };
    v * 255.0
}

/// Independently of the link: on neutral K fills the grey is close to the sRGB encoding of the
/// luminance Y of the RGB proof of the same fill (`Preview::rgb` of an opaque preview —
/// `srgb_from_composite` of the composite); Y — by the sRGB primaries (IEC 61966-2-1, 5.2).
#[test]
fn gray_proof_follows_luminance_of_rgb_proof() {
    let profiles = Profiles::default();
    for k in [0u8, 64, 128, 191, 255] {
        let cmyk = [0, 0, 0, k];
        let rgb = srgb_from_composite(&cmyk, &profiles).unwrap();
        let y = 0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2]);
        let want = encode(y);
        let gray = gray_from_composite(&cmyk, &profiles).unwrap()[0];
        eprintln!("K {k}: grey {gray}, RGB {rgb:?}, Y encoding {want:.2}");
        assert!(
            (f64::from(gray) - want).abs() <= 3.0,
            "K {k}: grey {gray}, RGB luminance {rgb:?} → {want:.2}"
        );
        if k == 255 {
            assert!(gray <= 127, "K 100 %: {gray}");
        }
    }
}

/// JPEG segments before SOS: (marker, data without length).
fn segments(b: &[u8]) -> Vec<(u8, Vec<u8>)> {
    assert_eq!(&b[..2], [0xFF, 0xD8]);
    let mut at = 2;
    let mut out = Vec::new();
    while at + 4 <= b.len() {
        assert_eq!(b[at], 0xFF);
        let marker = b[at + 1];
        let len = usize::from(u16::from_be_bytes([b[at + 2], b[at + 3]]));
        out.push((marker, b[at + 4..at + 2 + len].to_vec()));
        if marker == 0xDA {
            break;
        }
        at += 2 + len;
    }
    out
}

/// JFIF (units, X, Y) and SOF0 components (number, sampling).
fn jfif_and_sof0(b: &[u8]) -> ((u8, u16, u16), Vec<(u8, u8)>) {
    let s = segments(b);
    let app0 = &s.iter().find(|(m, _)| *m == 0xE0).expect("APP0").1;
    assert_eq!(&app0[..5], b"JFIF\0");
    let be = |at: usize| u16::from_be_bytes([app0[at], app0[at + 1]]);
    let jfif = (app0[7], be(8), be(10));
    let sof = &s.iter().find(|(m, _)| *m == 0xC0).expect("SOF0").1;
    let n = usize::from(sof[5]);
    let comps = (0..n).map(|i| (sof[6 + 3 * i], sof[7 + 3 * i])).collect();
    (jfif, comps)
}

/// PNG chunks (name, data).
fn chunks(b: &[u8]) -> Vec<(String, Vec<u8>)> {
    assert_eq!(&b[..8], b"\x89PNG\r\n\x1a\n");
    let mut at = 8;
    let mut out = Vec::new();
    while at + 8 <= b.len() {
        let len = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let name = String::from_utf8_lossy(&b[at + 4..at + 8]).into_owned();
        out.push((name, b[at + 8..at + 8 + len].to_vec()));
        at += 12 + len;
    }
    out
}

fn decode_png(b: &[u8]) -> (png::ColorType, Vec<u8>) {
    let mut reader = png::Decoder::new(std::io::Cursor::new(b))
        .read_info()
        .unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.color_type, buf)
}

/// Grey PNG and JPEG: a white page — 255; PNG — type 0 without `iCCP`, `pHYs` 2835 at 72 ppi,
/// luminance as is; JPEG — one component 1×1, JFIF in inches with ppi.
#[test]
fn gray_png_and_jpeg() {
    let (w, h) = (40u32, 20u32);
    let white = Image {
        width: w,
        height: h,
        samples: Samples::Gray,
        data: vec![255; (w * h) as usize],
    };
    let png = white.png(72, None).unwrap();
    let c = chunks(&png);
    assert_eq!(c[0].0, "IHDR");
    assert_eq!(c[0].1[9], 0, "colour type 0");
    assert!(c.iter().all(|(n, _)| n != "iCCP" && n != "sRGB"));
    let phys = &c.iter().find(|(n, _)| n == "pHYs").unwrap().1;
    assert_eq!(
        &phys[..8],
        [0, 0, 0x0B, 0x13, 0, 0, 0x0B, 0x13],
        "2835 per metre"
    );
    assert_eq!(
        decode_png(&png),
        (png::ColorType::Grayscale, white.data.clone())
    );
    // The luminance in the file as is: not 255 − L.
    let ramp = Image {
        data: (0..w * h).map(|i| (i % 256) as u8).collect(),
        ..white.clone()
    };
    assert_eq!(decode_png(&ramp.png(72, None).unwrap()).1, ramp.data);

    let jpeg = white.jpeg(150, 75, None).unwrap();
    let (jfif, comps) = jfif_and_sof0(&jpeg);
    assert_eq!(jfif, (1, 150, 150), "JFIF: inches, ppi");
    assert_eq!(comps, [(1, 0x11)]);
    let d = ifpdf_jpeg::decode(&jpeg, &ifpdf_jpeg::Limits::default(), None).unwrap();
    assert!(d.data.iter().all(|&v| v == 255), "white → 255");
}

/// RGB JPEG: SOF0, Y 2×2, Cb and Cr 1×1, JFIF in inches with ppi; with alpha — a refusal.
#[test]
fn rgb_jpeg_is_s420() {
    let rgb = Image {
        width: 33,
        height: 17,
        samples: Samples::Rgb,
        data: (0..33 * 17 * 3).map(|i| (i * 7 % 256) as u8).collect(),
    };
    let (jfif, comps) = jfif_and_sof0(&rgb.jpeg(72, 50, None).unwrap());
    assert_eq!(jfif, (1, 72, 72));
    assert_eq!(comps, [(1, 0x22), (2, 0x11), (3, 0x11)]);
    let rgba = Image {
        samples: Samples::Rgba,
        data: vec![0; 33 * 17 * 4],
        ..rgb
    };
    assert!(rgba.jpeg(72, 50, None).is_err());
}
