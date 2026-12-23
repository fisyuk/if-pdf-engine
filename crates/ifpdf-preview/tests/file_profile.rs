//! Profile of the pixels in PNG and JPEG files of [`Image`]. Keyword cases A–C and the empty
//! name are gs 10.08.0 measurements M26; chunk layout — PNG 3rd ed. §11.3.2.3, §11.3.2.5; APP2
//! — ICC.1:2010, B.4.
//!

use ifpdf_preview::{FileProfile, Image, Samples, png_keyword};

const SRGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const GREY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");

/// Image 17 × 9 with a ramp in every sample.
fn image(samples: Samples) -> Image {
    let (width, height) = (17u32, 9u32);
    let len = (width * height) as usize * samples.channels();
    Image {
        width,
        height,
        samples,
        data: (0..len).map(|i| (i * 37 % 256) as u8).collect(),
    }
}

/// Chunks of a PNG in file order: type and data (PNG 3rd ed. §5.3).
fn chunks(png: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let mut out = Vec::new();
    let mut at = 8;
    while at + 8 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = png[at + 4..at + 8].try_into().unwrap();
        out.push((kind, png[at + 8..at + 8 + len].to_vec()));
        at += 12 + len;
    }
    out
}

fn chunk<'a>(all: &'a [([u8; 4], Vec<u8>)], kind: &[u8; 4]) -> Option<&'a [u8]> {
    all.iter()
        .find(|(k, _)| k == kind)
        .map(|(_, d)| d.as_slice())
}

/// Pixels and the profile `png` reads back.
fn decode_png(png: &[u8]) -> (Vec<u8>, Option<Vec<u8>>) {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .unwrap();
    let icc = reader.info().icc_profile.as_ref().map(|p| p.to_vec());
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut data).unwrap();
    data.truncate(frame.buffer_size());
    (data, icc)
}

/// Profile of a JPEG from its APP2 `ICC_PROFILE` markers before SOS (ICC.1:2010, B.4): pieces
/// numbered 1…n of n in file order; also the number of pieces.
fn jpeg_icc(jpeg: &[u8]) -> (Vec<u8>, usize) {
    assert_eq!(&jpeg[..2], [0xFF, 0xD8]);
    let mut at = 2;
    let mut icc = Vec::new();
    let mut pieces = Vec::new();
    while jpeg[at] == 0xFF && jpeg[at + 1] != 0xDA {
        let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        let data = &jpeg[at + 4..at + 2 + len];
        if jpeg[at + 1] == 0xE2 && data.starts_with(b"ICC_PROFILE\0") {
            pieces.push((data[12], data[13]));
            icc.extend_from_slice(&data[14..]);
        }
        at += 2 + len;
    }
    let n = pieces.len();
    let want: Vec<(u8, u8)> = (1..=n).map(|i| (i as u8, n as u8)).collect();
    assert_eq!(pieces, want, "APP2 numbers and counts");
    (icc, n)
}

/// Built-in sRGB in PNG RGB and RGBA: `sRGB` with intent 1 and `gAMA` 45455, no `iCCP` and
/// `cHRM`; pixels as without a profile.
#[test]
fn png_builtin_srgb_is_srgb_and_gama() {
    for samples in [Samples::Rgb, Samples::Rgba] {
        let img = image(samples);
        let png = img.png(72, Some(FileProfile::Srgb(SRGB))).unwrap();
        let c = chunks(&png);
        assert_eq!(chunk(&c, b"sRGB"), Some(&[1u8][..]), "{samples:?}");
        assert_eq!(
            chunk(&c, b"gAMA"),
            Some(&45_455u32.to_be_bytes()[..]),
            "{samples:?}"
        );
        assert!(chunk(&c, b"iCCP").is_none() && chunk(&c, b"cHRM").is_none());
        let plain = img.png(72, None).unwrap();
        assert!(chunk(&chunks(&plain), b"sRGB").is_none());
        assert_eq!(decode_png(&png).0, img.data);
        assert_eq!(decode_png(&png).0, decode_png(&plain).0);
    }
}

/// A profile with a name: one `iCCP` before `IDAT` whose keyword is the name and whose
/// profile reads back byte for byte; no `sRGB`, `gAMA`, `cHRM`; pixels as without a profile.
#[test]
fn png_icc_is_iccp_with_its_name() {
    let name = "/profiles/к x/Wide Gamut.icc";
    for (samples, bytes) in [
        (Samples::Rgb, SRGB),
        (Samples::Rgba, SRGB),
        (Samples::Gray, GREY),
    ] {
        let img = image(samples);
        let profile = FileProfile::Icc {
            name: name.as_bytes(),
            bytes,
        };
        let png = img.png(72, Some(profile)).unwrap();
        let c = chunks(&png);
        let kinds: Vec<[u8; 4]> = c.iter().map(|(k, _)| *k).collect();
        let iccp = kinds.iter().position(|k| k == b"iCCP").unwrap();
        assert!(iccp < kinds.iter().position(|k| k == b"IDAT").unwrap());
        assert_eq!(kinds.iter().filter(|k| *k == b"iCCP").count(), 1);
        let data = chunk(&c, b"iCCP").unwrap();
        let mut head = name.as_bytes().to_vec();
        head.extend_from_slice(&[0, 0]);
        assert!(data.starts_with(&head), "{samples:?}: keyword, method 0");
        for kind in [b"sRGB", b"gAMA", b"cHRM"] {
            assert!(chunk(&c, kind).is_none(), "{samples:?}");
        }
        let (pixels, icc) = decode_png(&png);
        assert_eq!(icc.as_deref(), Some(bytes), "{samples:?}");
        assert_eq!(pixels, img.data, "{samples:?}");
    }
}

/// Keyword order as gs (M26): replace, collapse, leading, cut to 79, trailing.
#[test]
fn png_keyword_follows_the_gs_order() {
    let k = |b: &[u8]| png_keyword(b);
    // 100 bytes — the first 79.
    let long: Vec<u8> = (0..100u8).map(|i| b'a' + i % 26).collect();
    assert_eq!(k(&long).as_deref(), Some(&long[..79]));
    // Two spaces become one; UTF-8 bytes 0xD0 0xBA stay.
    assert_eq!(k("к  x".as_bytes()).as_deref(), Some("к x".as_bytes()));
    assert_eq!(k(b"  lead").as_deref(), Some(&b"lead"[..]));
    // (A) 86 bytes, the 79th a space: 78 bytes.
    let a = [&[b'a'; 78][..], b" ", &[b'b'; 7]].concat();
    assert_eq!(k(&a).as_deref(), Some(&[b'a'; 78][..]));
    // (C) spaces at 78 and 79: collapsed before the cut, 79 bytes.
    let c = [&[b'a'; 77][..], b"  ", &[b'b'; 7]].concat();
    let want = [&[b'a'; 77][..], b" b"].concat();
    assert_eq!(k(&c).as_deref(), Some(&want[..]));
    // (B) tab and 0x7F become spaces, the trailing one goes: 73 bytes.
    let b = [&[b'a'; 36][..], b"\t", &[b'b'; 36], b"\x7f"].concat();
    let want = [&[b'a'; 36][..], b" ", &[b'b'; 36]].concat();
    assert_eq!(k(&b).as_deref(), Some(&want[..]));
    assert_eq!(want.len(), 73);
    // Nothing a keyword allows: none (gs: `invalid keyword`, no page).
    assert_eq!(k(b"\x01\x7f\x02"), None);
    assert_eq!(k(b""), None);
}

/// An empty keyword and built-in sRGB on grey pixels are errors, not files.
#[test]
fn bad_profiles_are_errors() {
    let empty = FileProfile::Icc {
        name: b"\x01\x7f\x02",
        bytes: SRGB,
    };
    for samples in [Samples::Rgb, Samples::Gray] {
        assert!(image(samples).png(72, Some(empty)).is_err(), "{samples:?}");
    }
    let gray = image(Samples::Gray);
    assert!(gray.png(72, Some(FileProfile::Srgb(SRGB))).is_err());
    assert!(gray.jpeg(72, 75, Some(FileProfile::Srgb(SRGB))).is_err());
}

/// JPEG RGB and grey: APP2 `ICC_PROFILE` with the profile, read back byte for byte; a profile
/// longer than 65 519 bytes — several pieces; pixels as without a profile.
#[test]
fn jpeg_profile_is_app2() {
    let big: Vec<u8> = (0..65_519 * 2 + 5).map(|i| (i * 13 % 251) as u8).collect();
    let cases = [
        (Samples::Rgb, FileProfile::Srgb(SRGB), 1),
        (
            Samples::Gray,
            FileProfile::Icc {
                name: b"g",
                bytes: GREY,
            },
            1,
        ),
        (
            Samples::Rgb,
            FileProfile::Icc {
                name: b"big",
                bytes: &big,
            },
            3,
        ),
        (
            Samples::Gray,
            FileProfile::Icc {
                name: b"big",
                bytes: &big,
            },
            3,
        ),
    ];
    for (samples, profile, pieces) in cases {
        let img = image(samples);
        let jpeg = img.jpeg(72, 75, Some(profile)).unwrap();
        assert_eq!(jpeg_icc(&jpeg), (profile.bytes().to_vec(), pieces));
        let plain = img.jpeg(72, 75, None).unwrap();
        assert_eq!(jpeg_icc(&plain), (Vec::new(), 0));
        let limits = ifpdf_jpeg::Limits::default();
        let decoded = ifpdf_jpeg::decode(&jpeg, &limits, None).unwrap();
        let plain = ifpdf_jpeg::decode(&plain, &limits, None).unwrap();
        assert_eq!(decoded.data, plain.data, "{samples:?}");
    }
}
