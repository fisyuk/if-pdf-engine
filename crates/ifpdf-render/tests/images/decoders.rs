//! D — decoders (at least 80): DCT (4:2:0, 4:2:2, 4:4:4, gray, progressive, arithmetic, restart,
//! CMYK and YCCK with Adobe, JFIF), JPX (5/3 and 9/7; gray, RGB, CMYK; 8, 12, 16 bit; tiles;
//! `colr` 16, 17), CCITT (G3 1D/2D, G4), JBIG2 generic region, predictors, LZW, RunLength,
//! ASCIIHex, ASCII85. The fixtures — `ifpdf-image`, `ifpdf-jpx` and own (`tests/fixtures/`).
//!

use std::path::{Path, PathBuf};

use super::families::{case, lzw, tiff2, zlib};
use super::{Case, Expect, page};
use crate::common::{Lcg, stream};

fn fixture(dir: &str, name: &str) -> Vec<u8> {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir).join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The 8-bit samples of the RGB image `jp2` as decoded, without its own space.
fn samples(jp2: &[u8], w: u32, h: u32) -> Vec<u8> {
    use ifpdf_content::{Flow, Image, Interpreter, Omitted, Options, Paint, PaintKind, Sink};
    #[derive(Default)]
    struct Grab(Option<Image>);
    impl Sink for Grab {
        fn omitted(&mut self, _: Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let PaintKind::Image(image) = paint.kind {
                self.0 = Some(image.clone());
            }
            Flow::Continue
        }
    }
    let dict = format!("/Width {w} /Height {h} /ColorSpace /DeviceRGB /Filter /JPXDecode");
    let bytes = page("1×1", "1 0 0 1 0 0", &dict, jp2).pdf();
    let doc = crate::common::open(&bytes);
    let mut grab = Grab::default();
    Interpreter::new(&doc, Options::default())
        .unwrap()
        .value
        .run(&doc.page(1).unwrap().unwrap(), &mut grab)
        .unwrap();
    let mut work = ifpdf_model::filter::Work::new(usize::MAX);
    let limits = ifpdf_image::Limits::default();
    let mut out = Vec::new();
    ifpdf_image::open(&doc, &grab.0.unwrap(), None, &limits, &mut work)
        .unwrap()
        .rows(&mut work, |_, row| {
            out.extend_from_slice(row);
            Flow::Continue
        })
        .unwrap();
    out
}

/// A smooth pattern with noise: `w × h × comps` bytes.
fn pattern(rng: &mut Lcg, w: u32, h: u32, comps: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            for c in 0..comps {
                let base = (x * (3 + c) * 255 / w.max(1) + y * (5 + c) * 255 / h.max(1)) / 4;
                out.push(((base + rng.below(32) as u32) & 0xFF) as u8);
            }
        }
    }
    out
}

fn jpeg(
    rng: &mut Lcg,
    w: u32,
    h: u32,
    pixels: ifpdf_jpeg::Pixels,
    options: ifpdf_jpeg::EncodeOptions,
) -> Vec<u8> {
    let comps = match pixels {
        ifpdf_jpeg::Pixels::Gray => 1,
        ifpdf_jpeg::Pixels::Rgb => 3,
        ifpdf_jpeg::Pixels::Cmyk => 4,
    };
    let data = pattern(rng, w, h, comps);
    ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: w,
            height: h,
            pixels,
            data: &data,
        },
        &options,
    )
    .expect("the test's JPEG")
}

/// A page with an image covering the whole `w × h` pt.
fn full(name: String, w: u32, h: u32, dict: &str, data: &[u8], ppis: Vec<u32>) -> Case {
    case(
        name,
        &page(&format!("{w}×{h}"), &format!("{w} 0 0 {h} 0 0"), dict, data),
        ppis,
    )
}

/// RunLength (PDF 32000-1 §7.4.5): literal pieces of up to 128 bytes and repeats.
fn run_length(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let mut run = 1;
        while i + run < data.len() && data[i + run] == data[i] && run < 128 {
            run += 1;
        }
        if run >= 2 {
            out.push((257 - run) as u8);
            out.push(data[i]);
            i += run;
        } else {
            let start = i;
            while i < data.len()
                && i - start < 128
                && !(i + 1 < data.len() && data[i + 1] == data[i])
            {
                i += 1;
            }
            if i == start {
                i += 1;
            }
            out.push((i - start - 1) as u8);
            out.extend_from_slice(&data[start..i]);
        }
    }
    out.push(128);
    out
}

fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = data
        .iter()
        .flat_map(|b| format!("{b:02x}").into_bytes())
        .collect();
    out.push(b'>');
    out
}

fn ascii85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in data.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        let v = u32::from_be_bytes(word);
        if v == 0 && chunk.len() == 4 {
            out.push(b'z');
            continue;
        }
        let mut digits = [0u8; 5];
        let mut n = v;
        for d in digits.iter_mut().rev() {
            *d = (n % 85) as u8 + b'!';
            n /= 85;
        }
        out.extend_from_slice(&digits[..chunk.len() + 1]);
    }
    out.extend_from_slice(b"~>");
    out
}

/// A PNG predictor with `bpp` bytes per pixel and a row of `row` bytes; the tags in rotation.
fn png_bpp(data: &[u8], row: usize, bpp: usize, tags: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut prev = vec![0u8; row];
    for (j, line) in data.chunks(row).enumerate() {
        let tag = tags[j % tags.len()];
        out.push(tag);
        for (i, &v) in line.iter().enumerate() {
            let a = if i >= bpp { line[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            let p = match tag {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                _ => {
                    let pa = (i16::from(b) - i16::from(c)).abs();
                    let pb = (i16::from(a) - i16::from(c)).abs();
                    let pc = (i16::from(a) + i16::from(b) - 2 * i16::from(c)).abs();
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            out.push(v.wrapping_sub(p));
        }
        prev = line.to_vec();
    }
    out
}

pub fn all() -> Vec<Case> {
    let mut rng = Lcg(0x5117_0008);
    let mut out = Vec::new();
    // DCT, baseline (`ifpdf-jpeg`): gray, RGB 4:2:0, 4:2:2, 4:4:4, without YCC, CMYK (Adobe 0),
    // YCCK (Adobe 2), JFIF with density; different sizes and quality; /Decode [1 0].
    use ifpdf_jpeg::{EncodeOptions, Pixels, Subsampling};
    let dct = [
        (
            "серый",
            Pixels::Gray,
            Subsampling::S420,
            None,
            90u8,
            23u32,
            17u32,
        ),
        ("rgb420", Pixels::Rgb, Subsampling::S420, None, 75, 37, 21),
        ("rgb422", Pixels::Rgb, Subsampling::S422, None, 80, 33, 19),
        ("rgb444", Pixels::Rgb, Subsampling::S444, None, 95, 17, 29),
        (
            "rgb-без-ycc",
            Pixels::Rgb,
            Subsampling::S444,
            Some(false),
            90,
            24,
            16,
        ),
        (
            "cmyk",
            Pixels::Cmyk,
            Subsampling::S444,
            Some(false),
            85,
            21,
            13,
        ),
        (
            "ycck",
            Pixels::Cmyk,
            Subsampling::S420,
            Some(true),
            85,
            26,
            18,
        ),
        (
            "ycck444",
            Pixels::Cmyk,
            Subsampling::S444,
            Some(true),
            70,
            16,
            16,
        ),
    ];
    for (name, pixels, subsampling, ycc, quality, w, h) in dct {
        let space = match pixels {
            Pixels::Gray => "/DeviceGray",
            Pixels::Rgb => "/DeviceRGB",
            Pixels::Cmyk => "/DeviceCMYK",
        };
        // The density is written only in JFIF: for gray and YCbCr.
        let jfif = matches!(
            (pixels, ycc),
            (Pixels::Gray, _) | (Pixels::Rgb, None | Some(true))
        );
        for (k, ppi) in [(0, None), (1, jfif.then_some(300u16))] {
            let data = jpeg(
                &mut rng,
                w,
                h,
                pixels,
                EncodeOptions {
                    quality,
                    subsampling,
                    ycc,
                    ppi,
                },
            );
            let dict = format!(
                "/Width {w} /Height {h} /ColorSpace {space} /BitsPerComponent 8 /Filter /DCTDecode"
            );
            out.push(full(
                format!("Д-dct-{name}{k}"),
                w,
                h,
                &dict,
                &data,
                vec![72],
            ));
            if k == 1 {
                let decode = "1 0 ".repeat(match pixels {
                    Pixels::Gray => 1,
                    Pixels::Rgb => 3,
                    Pixels::Cmyk => 4,
                });
                out.push(full(
                    format!("Д-dct-{name}-decode"),
                    w,
                    h,
                    &format!("{dict} /Decode [{}]", decode.trim()),
                    &data,
                    vec![72],
                ));
            }
        }
    }
    // DCT from `cjpeg`: progressive, arithmetic, restart.
    for (name, space, w, h) in [
        ("dct_gray_progressive.jpg", "/DeviceGray", 37u32, 29u32),
        ("dct_gray_arith.jpg", "/DeviceGray", 37, 29),
        ("dct_gray_restart.jpg", "/DeviceGray", 37, 29),
        ("dct_rgb_progressive.jpg", "/DeviceRGB", 45, 33),
        ("dct_rgb_arith_422.jpg", "/DeviceRGB", 45, 33),
        ("dct_rgb_restart_444.jpg", "/DeviceRGB", 45, 33),
        ("dct_rgb_noycc.jpg", "/DeviceRGB", 45, 33),
    ] {
        out.push(full(
            format!("Д-{}", name.trim_end_matches(".jpg")),
            w,
            h,
            &format!(
                "/Width {w} /Height {h} /ColorSpace {space} /BitsPerComponent 8 /Filter /DCTDecode"
            ),
            &fixture("tests/fixtures", name),
            vec![72],
        ));
    }
    // `/ColorTransform 0` without the Adobe marker — without the YCbCr conversion (ISO 32000-1,
    // Table 13; gs does not read it): equivalent — the same stream with the APP0 JFIF replaced
    // by APP14 Adobe with transform 0 (gs converts by it, §6.1).
    let jfif = fixture("tests/fixtures", "dct_rgb_restart_444.jpg");
    assert_eq!(jfif[..4], [0xFF, 0xD8, 0xFF, 0xE0]);
    let app0 = 4 + usize::from(u16::from_be_bytes([jfif[4], jfif[5]]));
    let mut adobe = vec![0xFF, 0xD8, 0xFF, 0xEE, 0x00, 0x0E];
    adobe.extend_from_slice(b"Adobe\x00\x64\x00\x00\x00\x00\x00");
    adobe.extend_from_slice(&jfif[app0..]);
    let rgb = "/Width 45 /Height 33 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode";
    let mut c = full(
        "Д-dct-colortransform0-std".into(),
        45,
        33,
        &format!("{rgb} /DecodeParms << /ColorTransform 0 >>"),
        &jfif,
        vec![72],
    );
    c.gs_pdf = Some(page("45×33", "45 0 0 33 0 0", rgb, &adobe).pdf());
    out.push(c);
    // JPX (`ifpdf-jpx/tests/fixtures`): without /ColorSpace — by colr; with /ColorSpace.
    let jpx = [
        (
            "gray8_53.jp2",
            37u32,
            23u32,
            Some("/DeviceGray /BitsPerComponent 8"),
        ),
        ("gray8_97_0.jp2", 128, 96, None),
        (
            "gray8_97_1.jp2",
            101,
            77,
            Some("/DeviceGray /BitsPerComponent 8"),
        ),
        ("gray8_97_2.jp2", 64, 64, None),
        (
            "gray8_tiles.jp2",
            70,
            50,
            Some("/DeviceGray /BitsPerComponent 8"),
        ),
        ("gray8_tp_tnsot.jp2", 40, 30, None),
        (
            "gray8_raw.j2k",
            37,
            23,
            Some("/DeviceGray /BitsPerComponent 8"),
        ),
        ("gray12.jp2", 33, 21, None),
        (
            "gray16_97.jp2",
            48,
            40,
            Some("/DeviceGray /BitsPerComponent 16"),
        ),
        ("gray4.jp2", 16, 8, None),
        ("cmyk8_53.jp2", 40, 30, None),
        (
            "cmyk8_97.jp2",
            64,
            48,
            Some("/DeviceCMYK /BitsPerComponent 8"),
        ),
        ("rgb8_97_ict.jp2", 96, 64, None),
        (
            "rgb8_97_ict.jp2",
            96,
            64,
            Some("/DeviceRGB /BitsPerComponent 8"),
        ),
        ("sub420.jp2", 16, 8, None),
        ("pclr_cmyk.jp2", 20, 10, None),
        ("pclr_rgb12.jp2", 20, 10, None),
        ("two_colr.jp2", 40, 30, None),
        ("signed8.jp2", 16, 8, None),
        ("gray_alpha_cdef.jp2", 24, 12, None),
        ("alpha_first_cdef.jp2", 24, 12, None),
        ("icc_colr.jp2", 96, 64, None),
        ("enum14.jp2", 96, 64, None),
        ("gray8_raw.j2k", 37, 23, None),
    ];
    for (n, (name, w, h, cs)) in jpx.iter().enumerate() {
        let dict = match cs {
            Some(cs) => format!("/Width {w} /Height {h} /ColorSpace {cs} /Filter /JPXDecode"),
            None => format!("/Width {w} /Height {h} /Filter /JPXDecode"),
        };
        out.push(full(
            format!("Д-jpx{n:02}-{}", name.split('.').next().unwrap_or(name)),
            *w,
            *h,
            &dict,
            &fixture("../ifpdf-jpx/tests/fixtures", name),
            vec![72],
        ));
    }
    // JPX colr 17 with /Decode [1 0]: without `/ColorSpace` a `/Decode` of a JPX does not act (ISO
    // 32000-2 §7.4.9; gs applies it, M4); the twin is among those of 8 bits below.
    let colr17 = full(
        "Д-jpx-colr17-decode".into(),
        37,
        23,
        "/Width 37 /Height 23 /Filter /JPXDecode /Decode [1 0]",
        &fixture("../ifpdf-jpx/tests/fixtures", "gray8_53.jp2"),
        vec![72],
    );
    out.push(colr17);
    // The standard against gs (decision of 2026-11-29), the equivalent inputs — raw samples and a
    // one-component JPX: `cdef` with opacity first — the colour of channel 1 (§7.4.9; gs —
    // 'Ignoring extra components'); `pclr` 12, 12, 10 bits — each component to 16 bits by its own
    // shift (§7.4.9: the component precisions differ; gs — 'recoverable image error').
    //
    let fixtures = "../ifpdf-image/tests/fixtures";
    let mut pclr = full(
        "Д-jpx-pclr_rgb12v-std".into(),
        20,
        10,
        "/Width 20 /Height 10 /Filter /JPXDecode",
        &fixture(fixtures, "pclr_rgb12v.jp2"),
        vec![72],
    );
    pclr.gs_pdf = Some(
        page(
            "20×10",
            "20 0 0 10 0 0",
            "/Width 20 /Height 10 /ColorSpace /DeviceRGB /BitsPerComponent 16",
            &fixture(fixtures, "pclr_rgb12v.rgb16"),
        )
        .pdf(),
    );
    out.push(pclr);
    // 12 bits with `/ColorSpace` (§7.4.9; gs does not draw it, K11) — as 16 bits by the shift v <<
    // 4.
    let mut gray12 = full(
        "Д-jpx-gray12-cs-std".into(),
        33,
        21,
        "/Width 33 /Height 21 /ColorSpace /DeviceGray /Filter /JPXDecode",
        &fixture("../ifpdf-jpx/tests/fixtures", "gray12.jp2"),
        vec![72],
    );
    gray12.gs_pdf = Some(
        page(
            "33×21",
            "33 0 0 21 0 0",
            "/Width 33 /Height 21 /ColorSpace /DeviceGray /BitsPerComponent 16",
            &fixture(fixtures, "gray12.gray16"),
        )
        .pdf(),
    );
    out.push(gray12);
    // `colr` 17 beyond 8 bits without `/ColorSpace` (12 bits `gray12.jp2`, 4 bits `gray4.jp2`) is
    // drawn in its JPX space, the gray of the sRGB curve (§7.4.9); gs draws neither (K11). The twin:
    // the same samples over `[/ICCBased sGrey-v4.icc]` (that space); `gray12`'s as 16 bits by the
    // shift v << 4 (as the 12-bit case with `/ColorSpace`), `gray4`'s the `opj_decompress` (OpenJPEG
    // 2.5.4) output of the fixture, packed 4 bits each.
    const GRAY4: &str = "322323333355889902442443554775662124435557456898023434634556668a11255345666789a913445657675697973226654667787998254637788779aa9b";
    let gray4: Vec<u8> = (0..GRAY4.len() / 2)
        .map(|k| u8::from_str_radix(&GRAY4[2 * k..2 * k + 2], 16).unwrap())
        .collect();
    let grey: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sGrey-v4.icc");
    // `colr` 14 (CIELab) without parameters: a* = 170·(v − 128)/255, b* = 200·(v − 96)/255 (ITU-T
    // T.801 Annex M); gs reads −128…127 whatever the box or `/Range` says, so the twin holds the
    // same numbers in that range, 16 bits.
    let lab: Vec<u8> = samples(
        &fixture("../ifpdf-jpx/tests/fixtures", "enum14.jp2"),
        96,
        64,
    )
    .chunks(3)
    .flat_map(|p| {
        let code = |v: f64| (v * 65535.0).round() as u16;
        let shifted = |v: f64| code((v + 128.0) / 255.0);
        [
            code(f64::from(p[0]) / 255.0),
            shifted(170.0 * (f64::from(p[1]) - 128.0) / 255.0),
            shifted(200.0 * (f64::from(p[2]) - 96.0) / 255.0),
        ]
    })
    .flat_map(u16::to_be_bytes)
    .collect();
    let twins = [
        (
            "Д-jpx22-enum14",
            page(
                "96×64",
                "96 0 0 64 0 0",
                "/Width 96 /Height 64 /BitsPerComponent 16 /ColorSpace [/Lab << /WhitePoint \
                 [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]",
                &lab,
            )
            .pdf(),
        ),
        (
            "Д-jpx07-gray12",
            page(
                "33×21",
                "33 0 0 21 0 0",
                "/Width 33 /Height 21 /ColorSpace [/ICCBased 8 0 R] /BitsPerComponent 16",
                &fixture(fixtures, "gray12.gray16"),
            )
            .extra(stream("/N 1", grey))
            .pdf(),
        ),
        (
            "Д-jpx09-gray4",
            page(
                "16×8",
                "16 0 0 8 0 0",
                "/Width 16 /Height 8 /ColorSpace [/ICCBased 8 0 R] /BitsPerComponent 4",
                &gray4,
            )
            .extra(stream("/N 1", grey))
            .pdf(),
        ),
    ];
    // `colr` 17 of 8 bits without `/ColorSpace`: the gray of the sRGB curve (ISO 32000-2 §7.4.9,
    // normative; gs departs from it), so the twin is the same codestream with that space by the
    // dictionary. The other two rows (D4, the same clause, "shall"): `icc_colr`, whose `colr` bytes
    // are no ICC profile, and a bare codestream have no space PDF supports, so they are the device
    // space of their channel count, where gs draws another picture.
    let grey_jpx = |name: &str, w: u32, h: u32, space: &str| {
        let folder = if name == "alpha_first_equiv.jp2" {
            fixtures
        } else {
            "../ifpdf-jpx/tests/fixtures"
        };
        page(
            &format!("{w}×{h}"),
            &format!("{w} 0 0 {h} 0 0"),
            &format!("/Width {w} /Height {h} /ColorSpace {space} /Filter /JPXDecode"),
            &fixture(folder, name),
        )
        .extra(stream("/N 1", grey))
        .pdf()
    };
    const GREY: &str = "[/ICCBased 8 0 R]";
    let own_space = [
        ("Д-jpx01-gray8_97_0", "gray8_97_0.jp2", 128, 96, GREY),
        ("Д-jpx03-gray8_97_2", "gray8_97_2.jp2", 64, 64, GREY),
        ("Д-jpx05-gray8_tp_tnsot", "gray8_tp_tnsot.jp2", 40, 30, GREY),
        (
            "Д-jpx19-gray_alpha_cdef",
            "gray_alpha_cdef.jp2",
            24,
            12,
            GREY,
        ),
        (
            "Д-jpx20-alpha_first_cdef",
            "alpha_first_equiv.jp2",
            24,
            12,
            GREY,
        ),
        ("Д-jpx-colr17-decode", "gray8_53.jp2", 37, 23, GREY),
        ("Д-jpx21-icc_colr", "icc_colr.jp2", 96, 64, "/DeviceRGB"),
        (
            "Д-jpx23-gray8_raw",
            "gray8_raw.j2k",
            37,
            23,
            "/DeviceGray /BitsPerComponent 8",
        ),
    ];
    let twins = twins
        .into_iter()
        .chain(own_space.map(|(name, file, w, h, space)| (name, grey_jpx(file, w, h, space))));
    let twins: Vec<(&str, Vec<u8>)> = twins.collect();
    for c in &mut out {
        if let Some((_, twin)) = twins.iter().find(|(name, _)| c.name == *name) {
            c.gs_pdf = Some(twin.clone());
        }
    }
    // `colr` 16 with 4 components at `/ColorSpace` (§7.4.9: the file's `colr` does not act; gs —
    // garbage and 'recoverable image error', M4) — equivalent to `colr` 12 at the same
    // `/ColorSpace`.
    let cmyk53 = fixture("../ifpdf-jpx/tests/fixtures", "cmyk8_53.jp2");
    let at = cmyk53
        .windows(5)
        .position(|w| w == b"colr\x01")
        .expect("colr");
    let mut colr16 = cmyk53.clone();
    colr16[at + 7..at + 11].copy_from_slice(&16u32.to_be_bytes());
    assert_eq!(cmyk53[at + 7..at + 11], 12u32.to_be_bytes());
    let cmyk_dict = "/Width 40 /Height 30 /ColorSpace /DeviceCMYK /Filter /JPXDecode";
    let mut c = full(
        "Д-jpx-colr16-cmyk-cs-std".into(),
        40,
        30,
        cmyk_dict,
        &colr16,
        vec![72],
    );
    c.gs_pdf = Some(page("40×30", "40 0 0 30 0 0", cmyk_dict, &cmyk53).pdf());
    out.push(c);
    // Precision 3, 5 and mixed (1, 8, 8, 8): gs does not draw it ('recoverable image error') — the
    // full scale round(v·65,535/(2^p − 1)) (§7.4.9, §8.9.5.2 NOTE 4); the equivalent input —
    // DeviceCMYK 16 bit of the same numbers.
    //
    let full_scale = |v: u32, p: u32| -> u16 {
        let max = (1u32 << p) - 1;
        ((v * 65_535 + max / 2) / max) as u16
    };
    let cmyk16 = |px: &[[u16; 4]]| -> Vec<u8> {
        px.iter().flatten().flat_map(|v| v.to_be_bytes()).collect()
    };
    let p3: Vec<[u16; 4]> = (0..8u32)
        .map(|c| [c, 7 - c, 0, c / 2].map(|v| full_scale(v, 3)))
        .collect();
    let p5: Vec<[u16; 4]> = [0u32, 1, 2, 4, 8, 16, 30, 31]
        .iter()
        .map(|&c| [c, 31 - c, 0, 0].map(|v| full_scale(v, 5)))
        .collect();
    let palette = [
        [0u32, 0, 0, 0],
        [1, 200, 0, 0],
        [1, 0, 255, 100],
        [0, 64, 32, 16],
    ];
    let mix: Vec<[u16; 4]> = [0usize, 1, 2, 3, 0, 1, 2, 3]
        .iter()
        .map(|&i| {
            let [c, m, y, k] = palette[i];
            [
                full_scale(c, 1),
                full_scale(m, 8),
                full_scale(y, 8),
                full_scale(k, 8),
            ]
        })
        .collect();
    for (name, file, equiv) in [
        ("Д-jpx-prec3-std", "prec3_cmyk.jp2", p3),
        ("Д-jpx-prec5-std", "prec5_cmyk.jp2", p5),
        ("Д-jpx-prec_mix-std", "prec_mix_pclr.jp2", mix),
    ] {
        let mut c = full(
            name.into(),
            8,
            1,
            "/Width 8 /Height 1 /Filter /JPXDecode",
            &fixture(fixtures, file),
            vec![72],
        );
        c.gs_pdf = Some(
            page(
                "8×1",
                "8 0 0 1 0 0",
                "/Width 8 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 16",
                &cmyk16(&equiv),
            )
            .pdf(),
        );
        out.push(c);
    }
    // gs converts too, up to one 8-bit level off Annex F: by the standard, the file holds the own
    // hash `std:`; Annex F is checked by `image_kinds` `jpx_sycc_is_drawn_by_annex_f`.
    //
    //
    //
    let rgb97 = fixture("../ifpdf-jpx/tests/fixtures", "rgb8_97_ict.jp2");
    let at = rgb97
        .windows(5)
        .position(|w| w == b"colr\x01")
        .expect("colr");
    let mut sycc = rgb97.clone();
    sycc[at + 7..at + 11].copy_from_slice(&18u32.to_be_bytes());
    let mut c = full(
        "Д-jpx-colr18".into(),
        96,
        64,
        "/Width 96 /Height 64 /Filter /JPXDecode",
        &sycc,
        vec![72],
    );
    c.standard = Some(
        "gs's sYCC to sRGB lands up to one 8-bit level off IEC 61966-2-1 Amd 1 Annex F; a DeviceRGB \
         twin needs the 9/7 ICT samples decoded outside the engine, so no equivalent input",
    );
    out.push(c);
    // CCITT: the fixtures of §9 K12–K21 and M6 (`ifpdf-image/tests/fixtures/ccitt.tsv`).
    let tsv = String::from_utf8(fixture("../ifpdf-image/tests/fixtures", "ccitt.tsv")).unwrap();
    for line in tsv.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        let (name, parms, extra, w, h) = (f[0], f[1], f[2], f[3], f[4]);
        let data = fixture("../ifpdf-image/tests/fixtures", &format!("{name}.ccitt"));
        let (w, h): (u32, u32) = (w.parse().unwrap(), h.parse().unwrap());
        for (k, kind) in [
            "/ColorSpace /DeviceGray /BitsPerComponent 1",
            "/ImageMask true",
        ]
        .iter()
        .enumerate()
        {
            let pg = page(
                &format!("{w}×{h}"),
                &format!("{w} 0 0 {h} 0 0"),
                &format!(
                    "/Width {w} /Height {h} {kind} {extra} /Filter /CCITTFaxDecode /DecodeParms \
                     <<{parms}>>"
                ),
                &data,
            )
            .pre(if k == 1 { "0 0 0 1 k" } else { "" });
            out.push(case(format!("Д-ccitt-{name}-{k}"), &pg, vec![72]));
        }
    }
    // JBIG2 generic region (`ifpdf-image/tests/fixtures/jbig2.tsv`) and K22–K26.
    let tsv = String::from_utf8(fixture("../ifpdf-image/tests/fixtures", "jbig2.tsv")).unwrap();
    for line in tsv.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        let (name, w, h) = (f[0], f[1], f[2]);
        let (w, h): (u32, u32) = (w.parse().unwrap(), h.parse().unwrap());
        let page = |stream: &str| {
            full(
                format!("Д-jbig2-{name}"),
                w,
                h,
                &format!(
                    "/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 1 \
                     /Filter /JBIG2Decode"
                ),
                &fixture("../ifpdf-image/tests/fixtures", &format!("{stream}.jb2")),
                vec![72],
            )
        };
        let mut drawn = page(name);
        // The extended template (ISO/IEC 14492 6.2.5.3): gs draws another picture. The twin is the
        // stream of the same picture with the normal template.
        if name.contains("_ext") {
            drawn.gs_pdf = Some(page(&name.replace("_ext", "")).pdf);
        }
        out.push(drawn);
    }
    for name in ["K22", "K23", "K24", "K25"] {
        out.push(full(
            format!("Д-jbig2-{name}"),
            32,
            8,
            "/Width 32 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
            &fixture("../ifpdf-image/tests/fixtures", &format!("{name}.jb2")),
            vec![72],
        ));
    }
    let k26 = page(
        "32×8",
        "32 0 0 8 0 0",
        "/Width 32 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode \
         /DecodeParms << /JBIG2Globals 8 0 R >>",
        &fixture("../ifpdf-image/tests/fixtures", "K26.jb2"),
    )
    .extra(stream(
        "",
        &fixture("../ifpdf-image/tests/fixtures", "K26.globals"),
    ));
    out.push(case("Д-jbig2-K26".into(), &k26, vec![72]));
    // Predictors: PNG (tags 0–4) for gray 8, CMYK 8, gray 16; TIFF 2 for gray and CMYK 8.
    let (w, h) = (9u32, 6u32);
    for (name, space, comps, bpc) in [
        ("серое8", "/DeviceGray", 1u32, 8u32),
        ("cmyk8", "/DeviceCMYK", 4, 8),
        ("серое16", "/DeviceGray", 1, 16),
    ] {
        let bytes = (comps * bpc / 8) as usize;
        let row = w as usize * bytes;
        let data: Vec<u8> = (0..row * h as usize)
            .map(|_| rng.below(256) as u8)
            .collect();
        for tags in [&[0u8, 1, 2, 3, 4, 0][..], &[4, 4, 3, 2, 1, 1]] {
            out.push(full(
                format!("Д-png-{name}-{}", tags[0]),
                w,
                h,
                &format!(
                    "/Width {w} /Height {h} /ColorSpace {space} /BitsPerComponent {bpc} /Filter \
                     /FlateDecode /DecodeParms << /Predictor 12 /Colors {comps} \
                     /BitsPerComponent {bpc} /Columns {w} >>"
                ),
                &zlib(&png_bpp(&data, row, bytes, tags)),
                vec![72],
            ));
        }
        if bpc == 8 {
            let encoded: Vec<u8> = if comps == 1 {
                tiff2(&data, w as usize)
            } else {
                let mut out = Vec::with_capacity(data.len());
                for line in data.chunks(row) {
                    for (i, &v) in line.iter().enumerate() {
                        out.push(v.wrapping_sub(if i >= 4 { line[i - 4] } else { 0 }));
                    }
                }
                out
            };
            out.push(full(
                format!("Д-tiff2-{name}"),
                w,
                h,
                &format!(
                    "/Width {w} /Height {h} /ColorSpace {space} /BitsPerComponent 8 /Filter \
                     /FlateDecode /DecodeParms << /Predictor 2 /Colors {comps} /Columns {w} >>"
                ),
                &zlib(&encoded),
                vec![72],
            ));
        }
    }
    // LZW: EarlyChange 0 and 1; a long stream (table reset).
    let gray: Vec<u8> = pattern(&mut rng, 64, 48, 1);
    for early in [false, true] {
        out.push(full(
            format!("Д-lzw-{}", u8::from(early)),
            64,
            48,
            &format!(
                "/Width 64 /Height 48 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter \
                 /LZWDecode /DecodeParms << /EarlyChange {} >>",
                u8::from(early)
            ),
            &lzw(&gray, early),
            vec![72],
        ));
    }
    let noise: Vec<u8> = (0..128 * 96).map(|_| rng.below(256) as u8).collect();
    out.push(full(
        "Д-lzw-сброс".into(),
        128,
        96,
        "/Width 128 /Height 96 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /LZWDecode",
        &lzw(&noise, true),
        vec![72],
    ));
    // RunLength, ASCIIHex, ASCII85, a chain.
    let cmyk = pattern(&mut rng, 12, 7, 4);
    let dict = "/Width 12 /Height 7 /ColorSpace /DeviceCMYK /BitsPerComponent 8";
    out.push(full(
        "Д-runlength".into(),
        12,
        7,
        &format!("{dict} /Filter /RunLengthDecode"),
        &run_length(&cmyk),
        vec![72],
    ));
    out.push(full(
        "Д-asciihex".into(),
        12,
        7,
        &format!("{dict} /Filter /ASCIIHexDecode"),
        &ascii_hex(&cmyk),
        vec![72],
    ));
    out.push(full(
        "Д-ascii85".into(),
        12,
        7,
        &format!("{dict} /Filter /ASCII85Decode"),
        &ascii85(&cmyk),
        vec![72],
    ));
    out.push(full(
        "Д-цепочка".into(),
        12,
        7,
        &format!("{dict} /Filter [/ASCII85Decode /FlateDecode]"),
        &ascii85(&zlib(&cmyk)),
        vec![72],
    ));
    // `colr` 16 without `/ColorSpace` — R11.
    //
    //
    //
    //
    const REPAIR: &[&str] = &[
        "Д-ccitt-K16-",
        "Д-ccitt-K18-",
        "Д-ccitt-K20-",
        "Д-ccitt-M6.align_k_neg-",
        "Д-ccitt-M6.align_k_pos-",
        "Д-ccitt-M6.damaged0-",
        "Д-ccitt-M6.damaged3_no_eol_flag-",
        "Д-jpx18-signed8",
        // The value 3000 in a 10-bit `pclr` column — above the precision (broken input; gs —
        // 'recoverable image error'): G. A valid input — 'D-jpx-pclr_rgb12v-std'.
        "Д-jpx16-pclr_rgb12",
    ];
    const LEFT_OUT: &[&str] = &["Д-ccitt-M6.damaged3-"];
    // By the standard with a `pdf.by_standard` entry (ISO 32000-2 §7.4.9): a precision that gs does
    // not draw, `colr` 14 in the range of its box, `colr` 17 in its gray, `/Decode` of JPX without
    // `/ColorSpace`, and no supported `colr` box — with a twin.
    const STANDARD: &[&str] = &[
        "Д-jpx01-gray8_97_0",
        "Д-jpx03-gray8_97_2",
        "Д-jpx05-gray8_tp_tnsot",
        "Д-jpx19-gray_alpha_cdef",
        "Д-jpx20-alpha_first_cdef",
        "Д-jpx21-icc_colr",
        "Д-jpx23-gray8_raw",
        "Д-jpx07-gray12",
        "Д-jpx09-gray4",
        "Д-jpx22-enum14",
        "Д-jpx-colr17-decode",
        "Д-jpx-pclr_rgb12v-std",
        "Д-jpx-gray12-cs-std",
        "Д-jpx-prec3-std",
        "Д-jpx-prec5-std",
        "Д-jpx-prec_mix-std",
    ];
    for c in &mut out {
        if REPAIR.iter().any(|p| c.name.starts_with(p)) {
            c.expect = Expect::Repair;
        } else if LEFT_OUT.iter().any(|p| c.name.starts_with(p)) {
            c.expect = Expect::LeftOut;
        } else if STANDARD.contains(&c.name.as_str()) {
            assert!(
                c.gs_pdf.is_some(),
                "{}: by the standard without a twin",
                c.name
            );
            c.expect = Expect::StandardAs("§7.4.9");
        } else if c.name.starts_with("Д-jbig2-generic_template0_ext") {
            c.expect = Expect::StandardAs("§7.4.7");
        }
        // `colr` 14 against its twin: the twin's a*, b* round to 16 bits.
        c.close = matches!(c.name.as_str(), "Д-jpx12-rgb8_97_ict" | "Д-jpx22-enum14");
        //
        //
        if c.name.starts_with("Д-jpx14-sub420") {
            c.standard = Some(
                "gs's sYCC to sRGB lands up to one 8-bit level off IEC 61966-2-1 Amd 1 Annex F; a \
                 DeviceRGB twin needs the samples decoded outside the engine, so no equivalent input",
            );
        }
    }
    out
}
