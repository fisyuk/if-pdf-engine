//! The image cells: each key branch of unpacking and masking, the forbidden decoding rows, the
//! inline abbreviations, and the places where the image painter branches. Every image is drawn
//! on the square 2…14 pt.
use crate::common::{SRGB, stream};
use crate::standard::colour::{M, Space, hex, mask_gs, quant, space, uncoloured};
use crate::{Objs, Page, SQUARE, page};

const RGB: [u8; 3] = [51, 128, 204];
const DRAW: &str = "q 12 0 0 12 2 2 cm /Im Do Q";
/// Four RGB pixels of different colours (the `/Interpolate` and colour-key rows).
const RGB4: [u8; 12] = [51, 128, 204, 204, 51, 51, 51, 204, 51, 204, 204, 51];
/// A 2 × 2 one-bit mask: one marked pixel in each row (sample 0 marks under `/Decode [0 1]`).
const MASK: [u8; 2] = [0x40, 0x80];

const JPX_GRAY: &[u8] = include_bytes!("../../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
const JPX_RGB: &[u8] = include_bytes!("../../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2");
const JPX_ALPHA: &[u8] = include_bytes!("../../../ifpdf-jpx/tests/fixtures/gray_alpha_cdef.jp2");
const JPEG: &[u8] = include_bytes!("../../tests/fixtures/dct_gray_restart.jpg");
const JBIG2: &[u8] =
    include_bytes!("../../../ifpdf-image/tests/fixtures/generic_template0_custom_at_tpgdon.jb2");

/// The general filters of the engine (`ifpdf_cos::filter::Filter`).
pub const FILTERS: [ifpdf_cos::filter::Filter; 5] = [
    ifpdf_cos::filter::Filter::Flate,
    ifpdf_cos::filter::Filter::Lzw,
    ifpdf_cos::filter::Filter::AsciiHex,
    ifpdf_cos::filter::Filter::Ascii85,
    ifpdf_cos::filter::Filter::RunLength,
];

/// The rows of a general filter: an exhaustive match without a wildcard.
pub fn filter_rows(filter: ifpdf_cos::filter::Filter) -> Vec<String> {
    let ids: &[&str] = match filter {
        ifpdf_cos::filter::Filter::Flate => &["img.inline_filter.fl", "img.inline_key.dp"],
        ifpdf_cos::filter::Filter::Lzw => &["img.inline_filter.lzw"],
        ifpdf_cos::filter::Filter::AsciiHex => &["img.inline_filter.ahx"],
        ifpdf_cos::filter::Filter::Ascii85 => &["img.inline_filter.a85"],
        ifpdf_cos::filter::Filter::RunLength => &["img.inline_filter.rl", "img.filter_bpc.rl4"],
    };
    ids.iter().map(|s| s.to_string()).collect()
}

/// The image codecs of the engine (`ifpdf_image::Codec`).
pub const CODECS: [ifpdf_image::Codec; 5] = [
    ifpdf_image::Codec::None,
    ifpdf_image::Codec::Dct,
    ifpdf_image::Codec::Jpx,
    ifpdf_image::Codec::Jbig2,
    ifpdf_image::Codec::Ccitt,
];

/// The rows of a codec: an exhaustive match without a wildcard.
pub fn codec_rows(codec: ifpdf_image::Codec) -> Vec<String> {
    let ids: &[&str] = match codec {
        ifpdf_image::Codec::None => &["img.bpc8.rgb"],
        ifpdf_image::Codec::Dct => &["img.inline_filter.dct", "img.filter_bpc.dct4"],
        ifpdf_image::Codec::Jpx => &["img.jpx.rgb", "img.inline_filter.jpx"],
        ifpdf_image::Codec::Jbig2 => &["img.filter_bpc.jbig2_8", "img.inline_filter.jbig2"],
        ifpdf_image::Codec::Ccitt => &["img.inline_filter.ccf", "img.filter_bpc.ccitt8"],
    };
    ids.iter().map(|s| s.to_string()).collect()
}

/// An image XObject dictionary.
fn image(keys: &str, data: &[u8]) -> Vec<u8> {
    stream(&format!("/Type /XObject /Subtype /Image {keys}"), data)
}

/// A page that draws the image `keys`/`data` on the square after `before` (a fill colour).
fn img(cell: &str, keys: &str, data: &[u8], mut o: Objs, res: &str, before: &str) -> Page {
    let im = o.add(image(keys, data));
    page(
        cell.into(),
        &format!("/XObject << /Im {im} >> {res}"),
        format!("{before} {DRAW}").as_bytes(),
        o,
        "",
    )
}

/// Samples packed at `bpc` bits, rows of `width` pixels of `n` components, each row to a byte.
fn pack(samples: &[u32], n: usize, bpc: u32, width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for row in samples.chunks(n * width) {
        let mut acc: u64 = 0;
        let mut bits = 0;
        for &s in row {
            acc = (acc << bpc) | u64::from(s);
            bits += bpc;
            while bits >= 8 {
                out.push((acc >> (bits - 8)) as u8);
                bits -= 8;
                acc &= (1 << bits) - 1;
            }
        }
        if bits > 0 {
            out.push((acc << (8 - bits)) as u8);
        }
    }
    out
}

/// Four pixels of the member's colour at `bpc` bits.
fn uniform(sp: &Space, bpc: u32) -> Vec<u8> {
    let max = (1u32 << bpc) - 1;
    let one: Vec<u32> = sp
        .values()
        .iter()
        .zip(&sp.ranges)
        .map(|(&v, &(lo, hi))| quant(v, lo, hi, max))
        .collect();
    pack(&one.repeat(4), sp.n(), bpc, 2)
}

/// A gray soft-mask image of 2 × 2 (or `size`) at `bpc` bits with `keys`.
fn smask(size: u32, bpc: u32, keys: &str) -> Vec<u8> {
    let max = (1u32 << bpc) - 1;
    let levels = [1.0, 0.75, 0.5, 0.25];
    let samples: Vec<u32> = (0..size * size)
        .map(|k| quant(levels[k as usize % 4], 0.0, 1.0, max))
        .collect();
    image(
        &format!(
            "/Width {size} /Height {size} /BitsPerComponent {bpc} /ColorSpace /DeviceGray {keys}"
        ),
        &pack(&samples, 1, bpc, size as usize),
    )
}

/// A one-bit image mask of 2 × 2 (or 4 × 4) with `keys`.
fn stencil(size: u32, keys: &str) -> Vec<u8> {
    let data: Vec<u8> = if size == 2 {
        MASK.to_vec()
    } else {
        vec![0x50, 0xA0, 0x50, 0xA0]
    };
    image(
        &format!("/Width {size} /Height {size} /ImageMask true {keys}"),
        &data,
    )
}

const RGB8: &str = "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceRGB";

/// `/BitsPerComponent` 1, 8 and 16 with the eight families; the non-default `/Decode`.
fn depths() -> Vec<Page> {
    let mut out = Vec::new();
    let families = [
        M::Gray,
        M::Rgb,
        M::Cmyk,
        M::Indexed,
        M::Lab,
        M::IccLab,
        M::Sep,
        M::DevN,
    ];
    for bpc in [1u32, 8, 16] {
        for m in families {
            let mut o = Objs::default();
            let sp = space(m, &mut o);
            let keys = format!(
                "/Width 2 /Height 2 /BitsPerComponent {bpc} /ColorSpace {}",
                sp.cs
            );
            out.push(img(
                &format!("img.bpc{bpc}.{}", m.id()),
                &keys,
                &uniform(&sp, bpc),
                o,
                "",
                "",
            ));
        }
    }
    let decodes = [
        (M::Rgb, "[1 0 1 0 1 0]"),
        (M::Indexed, "[1 0]"),
        (M::Lab, "[0 50 -50 50 -50 50]"),
        (M::IccLab, "[0 50 -50 50 -50 50]"),
    ];
    for (m, decode) in decodes {
        let mut o = Objs::default();
        let sp = space(m, &mut o);
        let keys = format!(
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace {} /Decode {decode}",
            sp.cs
        );
        out.push(img(
            &format!("img.decode.{}", m.id()),
            &keys,
            &uniform(&sp, 8),
            o,
            "",
            "",
        ));
    }
    out
}

/// `/Interpolate` with each of its partners (D8).
fn interpolate() -> Vec<Page> {
    let mut out = Vec::new();
    let i = "/Interpolate true";
    out.push(img(
        "img.interp.plain",
        &format!("{RGB8} {i}"),
        &RGB4,
        Objs::default(),
        "",
        "",
    ));
    out.push(img(
        "img.interp.indexed_decode",
        &format!(
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace [/Indexed /DeviceRGB 1 \
             <3380CCE6331A>] /Decode [1 0] {i}"
        ),
        &[0, 1, 1, 0],
        Objs::default(),
        "",
        "",
    ));
    let mut o = Objs::default();
    let mask = o.add(stencil(2, ""));
    out.push(img(
        "img.interp.stream_mask",
        &format!("{RGB8} /Mask {mask} {i}"),
        &RGB4,
        o,
        "",
        "",
    ));
    out.push(img(
        "img.interp.key_mask",
        &format!("{RGB8} /Mask [51 51 128 128 204 204] {i}"),
        &RGB4,
        Objs::default(),
        "",
        "",
    ));
    let mut o = Objs::default();
    let sm = o.add(smask(2, 8, ""));
    out.push(img(
        "img.interp.smask",
        &format!("{RGB8} /SMask {sm} {i}"),
        &RGB4,
        o,
        "",
        "",
    ));
    out.push(img(
        "img.interp.imagemask",
        &format!("/Width 2 /Height 2 /ImageMask true {i}"),
        &MASK,
        Objs::default(),
        "",
        "0.2 0.5 0.8 rg",
    ));
    let wide: Vec<u8> = RGB4.iter().flat_map(|&b| [b, b]).collect();
    out.push(img(
        "img.interp.bpc16",
        &format!("/Width 2 /Height 2 /BitsPerComponent 16 /ColorSpace /DeviceRGB {i}"),
        &wide,
        Objs::default(),
        "",
        "",
    ));
    out
}

/// `/ImageMask` with `/Decode` [0 1] and [1 0] under four fills; its forbidden partners.
fn image_masks() -> Vec<Page> {
    let mut out = Vec::new();
    for (place, decode, data) in [
        ("immask01", "[0 1]", MASK),
        ("immask10", "[1 0]", [0xBF, 0x7F]),
    ] {
        for fill in ["rgb", "sep", "tiling", "shpat"] {
            let mut o = Objs::default();
            let (res, before) = match fill {
                "rgb" => (String::new(), "0.2 0.5 0.8 rg".to_string()),
                "sep" => {
                    let sp = space(M::Sep, &mut o);
                    (sp.resources("S"), "/S cs 0.7 scn".into())
                }
                "tiling" => {
                    let t = o.add(uncoloured());
                    (
                        format!(
                            "/ColorSpace << /U [/Pattern /DeviceRGB] >> /Pattern << /T0 {t} >>"
                        ),
                        "/U cs 0.2 0.5 0.8 /T0 scn".into(),
                    )
                }
                _ => (
                    "/Pattern << /SP << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace \
                     /DeviceRGB /Coords [2 0 14 0] /Function << /FunctionType 2 /Domain [0 1] \
                     /C0 [0.2 0.5 0.8] /C1 [0.8 0.5 0.2] /N 1 >> /Extend [true true] >> >> >>"
                        .into(),
                    "/Pattern cs /SP scn".into(),
                ),
            };
            out.push(img(
                &format!("img.{place}.{fill}"),
                &format!("/Width 2 /Height 2 /ImageMask true /Decode {decode}"),
                &data,
                o,
                &res,
                &before,
            ));
        }
    }
    let mut o = Objs::default();
    let mask = o.add(stencil(2, ""));
    let bad = [
        (
            "bpc2",
            "/Width 2 /Height 2 /ImageMask true /BitsPerComponent 2".to_string(),
            vec![0x1B, 0xE4],
            Objs::default(),
        ),
        (
            "mask",
            format!("/Width 2 /Height 2 /ImageMask true /Mask {mask}"),
            MASK.to_vec(),
            o,
        ),
        (
            "cs",
            "/Width 2 /Height 2 /ImageMask true /ColorSpace /DeviceGray".to_string(),
            MASK.to_vec(),
            Objs::default(),
        ),
    ];
    for (id, keys, data, o) in bad {
        out.push(img(
            &format!("img.immask_bad.{id}"),
            &keys,
            &data,
            o,
            "",
            "0.2 0.5 0.8 rg",
        ));
    }
    out
}

/// A stream `/Mask` and a colour-key `/Mask`.
fn masks() -> Vec<Page> {
    let mut out = Vec::new();
    let streams: [(&str, Vec<u8>); 4] = [
        ("same", stencil(2, "")),
        ("other", stencil(4, "")),
        ("decode10", stencil(2, "/Decode [1 0]")),
        (
            "bpc8",
            image(
                "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                &[0, 255, 255, 0],
            ),
        ),
    ];
    for (id, mask) in streams {
        let mut o = Objs::default();
        let m = o.add(mask);
        out.push(img(
            &format!("img.mask.{id}"),
            &format!("{RGB8} /Mask {m}"),
            &RGB.repeat(4),
            o,
            "",
            "",
        ));
    }
    // Pixels 0 and 3 have the colour A (masked by the key), 1 and 2 the colour B.
    let keyed = [
        ("gray", "/DeviceGray".to_string(), vec![102u8], vec![200u8]),
        ("rgb", "/DeviceRGB".into(), RGB.to_vec(), vec![204, 51, 51]),
        (
            "cmyk",
            "/DeviceCMYK".into(),
            vec![153, 77, 26, 51],
            vec![0, 0, 0, 255],
        ),
        (
            "indexed",
            "[/Indexed /DeviceRGB 1 <3380CCE6331A>]".into(),
            vec![0],
            vec![1],
        ),
        (
            "sep",
            "[/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0 0.6 1 0] /N 1 >>]"
                .into(),
            vec![179],
            vec![64],
        ),
    ];
    for (id, cs, a, b) in keyed {
        let data = [a.clone(), b.clone(), b, a.clone()].concat();
        let key: Vec<String> = a.iter().map(|v| format!("{v} {v}")).collect();
        out.push(img(
            &format!("img.keymask.{id}"),
            &format!(
                "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace {cs} /Mask [{}]",
                key.join(" ")
            ),
            &data,
            Objs::default(),
            "",
            "",
        ));
    }
    out.push(img(
        "img.keymask.rgb_bpc1",
        "/Width 2 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceRGB /Mask [0 0 1 1 1 1]",
        &pack(&[0, 1, 1, 1, 0, 0, 1, 0, 0, 0, 1, 1], 3, 1, 2),
        Objs::default(),
        "",
        "",
    ));
    let a16 = [13107u32, 32768, 52428];
    let b16 = [52428u32, 13107, 13107];
    out.push(img(
        "img.keymask.rgb_bpc16",
        "/Width 2 /Height 2 /BitsPerComponent 16 /ColorSpace /DeviceRGB \
         /Mask [13107 13107 32768 32768 52428 52428]",
        &pack(&[a16, b16, b16, a16].concat(), 3, 16, 2),
        Objs::default(),
        "",
        "",
    ));
    out.push(img(
        "img.keymask.badcount",
        &format!("{RGB8} /Mask [51 51 128 128]"),
        &RGB4,
        Objs::default(),
        "",
        "",
    ));
    // A colour key mask longer than 2·n (8.9.6.4: 2·n numbers): the image left out.
    out.push(img(
        "img.keymask.long",
        "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Mask [0 0 0 0]",
        &[0, 128, 128, 0],
        Objs::default(),
        "",
        "",
    ));
    out
}

/// `/SMask` and `/Matte`, and the forbidden soft-mask images.
fn smasks() -> Vec<Page> {
    let mut out = Vec::new();
    let rows: [(&str, Vec<u8>, bool); 6] = [
        ("bpc1", smask(2, 1, ""), false),
        ("bpc8", smask(2, 8, ""), false),
        ("bpc16", smask(2, 16, ""), false),
        ("size", smask(4, 8, ""), false),
        ("decode", smask(2, 8, "/Decode [1 0]"), false),
        ("with_mask", smask(2, 8, ""), true),
    ];
    for (id, sm, with_mask) in rows {
        let mut o = Objs::default();
        let s = o.add(sm);
        let mask = if with_mask {
            format!("/Mask {}", o.add(stencil(2, "")))
        } else {
            String::new()
        };
        out.push(img(
            &format!("img.smask.{id}"),
            &format!("{RGB8} /SMask {s} {mask}"),
            &RGB.repeat(4),
            o,
            "",
            "",
        ));
    }
    let mattes = [
        (M::Rgb, "1 1 1"),
        (M::IccRgb, "1 1 1"),
        (M::Lab, "100 0 0"),
        (M::Indexed, "1 1 1"),
        (M::Sep, "0"),
    ];
    for (m, matte) in mattes {
        let mut o = Objs::default();
        let sp = space(m, &mut o);
        let s = o.add(smask(2, 8, &format!("/Matte [{matte}]")));
        out.push(img(
            &format!("img.matte.{}", m.id()),
            &format!(
                "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace {} /SMask {s}",
                sp.cs
            ),
            &uniform(&sp, 8),
            o,
            "",
            "",
        ));
    }
    let mut o = Objs::default();
    let inner_mask = o.add(stencil(2, ""));
    let inner_smask = o.add(smask(2, 8, ""));
    let bad: [(&str, Vec<u8>); 7] = [
        ("smask_bad.rgb", image(RGB8, &RGB.repeat(4))),
        ("smask_bad.immask", stencil(2, "")),
        (
            "smask_bad.own_mask",
            smask(2, 8, &format!("/Mask {inner_mask}")),
        ),
        (
            "smask_bad.own_smask",
            smask(2, 8, &format!("/SMask {inner_smask}")),
        ),
        ("matte_bad.count", smask(2, 8, "/Matte [1 1]")),
        ("matte_bad.type", smask(2, 8, "/Matte [/a /b /c]")),
        ("matte_bad.size", smask(4, 8, "/Matte [1 1 1]")),
    ];
    for (id, sm) in bad {
        let mut o = Objs(o.0.clone());
        let s = o.add(sm);
        out.push(img(
            &format!("img.{id}"),
            &format!("{RGB8} /SMask {s}"),
            &RGB.repeat(4),
            o,
            "",
            "",
        ));
    }
    out
}

/// An image whose `/SMask` dictionary is no soft-mask image (Tables 87, 143, 5); P1-4: the plain
/// DeviceGray image of [`depths`] with an `/SMask` that is a name (Table 87). `no_bpc` (read at 1
/// bit, as gs: its twin `img.twin.smask1`) has samples that tell 1 bit from 8. `no_height`,
/// `width0`, `bpc_name`, one per return of `soft_mask` without a row.
fn smask_dicts() -> Vec<Page> {
    let gray = |keys: &str| image(&format!("/ColorSpace /DeviceGray {keys}"), &[255; 4]);
    let bad: [(&str, Vec<u8>); 8] = [
        ("no_width", gray("/Height 2 /BitsPerComponent 8")),
        (
            "no_bpc",
            image("/ColorSpace /DeviceGray /Width 2 /Height 2", &NO_BPC),
        ),
        ("bpc3", gray("/Width 2 /Height 2 /BitsPerComponent 3")),
        ("filter_num", smask(2, 8, "/Filter 5")),
        ("filter_arr", smask(2, 8, "/Filter [/FlateDecode 5]")),
        ("no_height", gray("/Width 2 /BitsPerComponent 8")),
        ("width0", gray("/Width 0 /Height 2 /BitsPerComponent 8")),
        (
            "bpc_name",
            gray("/Width 2 /Height 2 /BitsPerComponent /Foo"),
        ),
    ];
    let mut out = Vec::new();
    for (id, sm) in bad {
        let mut o = Objs::default();
        let s = o.add(sm);
        out.push(img(
            &format!("img.smask_bad.{id}"),
            &format!("{RGB8} /SMask {s}"),
            &RGB.repeat(4),
            o,
            "",
            "",
        ));
    }
    let mut o = Objs::default();
    let sp = space(M::Gray, &mut o);
    out.push(img(
        "img.smask_name.unknown",
        &format!(
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace {} /SMask /Foo",
            sp.cs
        ),
        &uniform(&sp, 8),
        o,
        "",
        "",
    ));
    out
}

/// The width and height of a JP2 file (its `ihdr` box: height, then width).
fn jp2_size(bytes: &[u8]) -> (u32, u32) {
    let at = bytes
        .windows(4)
        .position(|w| w == b"ihdr")
        .expect("a JP2 header")
        + 4;
    let be = |k: usize| u32::from_be_bytes(bytes[k..k + 4].try_into().unwrap());
    (be(at + 4), be(at))
}

/// The width and height of a JPEG file (its SOF marker).
fn jpeg_size(bytes: &[u8]) -> (u32, u32) {
    let at = bytes
        .windows(2)
        .position(|w| w[0] == 0xFF && (0xC0..=0xC2).contains(&w[1]))
        .expect("a JPEG frame header");
    let be = |k: usize| u32::from(u16::from_be_bytes([bytes[k], bytes[k + 1]]));
    (be(at + 7), be(at + 5))
}

/// JPX without and with `/ColorSpace`, its opacity channel and `/SMaskInData` (D8).
fn jpx() -> Vec<Page> {
    let mut out = Vec::new();
    let size = |b: &[u8]| {
        let (w, h) = jp2_size(b);
        format!("/Width {w} /Height {h} /Filter /JPXDecode")
    };
    let rows: [(&str, &[u8], String); 7] = [
        ("decode", JPX_GRAY, "/Decode [1 0]".into()),
        ("alpha0", JPX_ALPHA, "/SMaskInData 0".into()),
        ("alpha1", JPX_ALPHA, "/SMaskInData 1".into()),
        ("alpha2", JPX_ALPHA, "/SMaskInData 2".into()),
        ("bpc", JPX_GRAY, "/BitsPerComponent 8".into()),
        ("rgb", JPX_RGB, "/ColorSpace /DeviceRGB".into()),
        ("iccrgb", JPX_RGB, String::new()),
    ];
    for (id, data, keys) in rows {
        let mut o = Objs::default();
        let keys = if id == "iccrgb" {
            format!("/ColorSpace [/ICCBased {}]", o.add(stream("/N 3", SRGB)))
        } else {
            keys
        };
        out.push(img(
            &format!("img.jpx.{id}"),
            &format!("{} {keys}", size(data)),
            data,
            o,
            "",
            "",
        ));
    }
    let mut o = Objs::default();
    let s = o.add(smask(2, 8, ""));
    out.push(img(
        "img.jpx.smask_both",
        &format!("{} /SMaskInData 1 /SMask {s}", size(JPX_ALPHA)),
        JPX_ALPHA,
        o,
        "",
        "",
    ));
    out
}

/// A non-default and an unknown `/Intent` (8.6.5.8).
fn intents() -> Vec<Page> {
    [("perceptual", "/Perceptual"), ("unknown", "/NoSuchIntent")]
        .into_iter()
        .map(|(id, intent)| {
            img(
                &format!("img.intent.{id}"),
                &format!("{RGB8} /Intent {intent}"),
                &RGB.repeat(4),
                Objs::default(),
                "",
                "",
            )
        })
        .collect()
}

/// zlib with one stored block (RFC 1950, RFC 1951 §3.2.4).
pub fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01, 0x01];
    let len = data.len() as u16;
    out.extend(len.to_le_bytes());
    out.extend((!len).to_le_bytes());
    out.extend(data);
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend(((b << 16) | a).to_be_bytes());
    out
}

/// LZW of literal codes only: clear, each byte, end of data, 9-bit codes (7.4.4).
fn lzw(data: &[u8]) -> Vec<u8> {
    assert!(data.len() < 250, "the literal LZW stays at 9-bit codes");
    let mut codes = vec![256u32];
    codes.extend(data.iter().map(|&b| u32::from(b)));
    codes.push(257);
    pack(&codes, 1, 9, codes.len())
}

/// ASCII85 (7.4.3).
fn a85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in data.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        let mut v = u32::from_be_bytes(word);
        let mut digits = [0u8; 5];
        for d in digits.iter_mut().rev() {
            *d = (v % 85) as u8 + 33;
            v /= 85;
        }
        out.extend(&digits[..chunk.len() + 1]);
    }
    out.extend(b"~>");
    out
}

/// RunLength of literal runs (7.4.5).
fn run_length(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in data.chunks(128) {
        out.push((chunk.len() - 1) as u8);
        out.extend(chunk);
    }
    out.push(128);
    out
}

/// CCITT G4 of a 2 × 2 black image (ITU-T T.6: rows V_L2 V0 and V0 V0, then EOFB).
const G4: [u8; 5] = [0x0B, 0x80, 0x08, 0x00, 0x80];

/// A JBIG2 stream of an n × n page with the generic region of the `ifpdf-image` fixture (as
/// `image_bombs.rs`).
fn jbig2(n: u32) -> Vec<u8> {
    let segment = |number: u32, kind: u8, data: &[u8]| {
        let mut out = number.to_be_bytes().to_vec();
        out.extend_from_slice(&[kind, 0, 1]);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
        out
    };
    let mut info = n.to_be_bytes().to_vec();
    info.extend_from_slice(&n.to_be_bytes());
    info.extend_from_slice(&[0; 11]);
    let mut data = segment(0, 48, &info);
    let field = |at: usize| u32::from_be_bytes(JBIG2[at..at + 4].try_into().unwrap()) as usize;
    let at = 11 + field(7);
    let mut body = JBIG2[at + 11..at + 11 + field(at + 7)].to_vec();
    body[..4].copy_from_slice(&n.to_be_bytes());
    body[4..8].copy_from_slice(&n.to_be_bytes());
    data.extend_from_slice(&segment(1, 38, &body));
    data
}

/// An inline image page: `keys` (with `/F`), the data as written after `ID `.
fn inline_page(cell: &str, keys: &str, data: &[u8], before: &str) -> Page {
    let mut content = format!("{before} q 12 0 0 12 2 2 cm BI {keys} ID ").into_bytes();
    content.extend(data);
    content.extend(b" EI Q");
    page(cell.into(), "", &content, Objs::default(), "")
}

fn hexed(data: &[u8]) -> Vec<u8> {
    format!("{}>", hex(data)).into_bytes()
}

/// The inline abbreviations of keys and filters (Tables 91, 92), the forbidden inline filters and
/// the forbidden filter depths (Table 87).
fn inline() -> Vec<Page> {
    let mut out = Vec::new();
    let gray = [102u8, 200, 200, 102];
    let full = |skip: &str| {
        [
            ("w", "/Width 2", "/W 2"),
            ("h", "/Height 2", "/H 2"),
            ("bpc", "/BitsPerComponent 8", "/BPC 8"),
            ("cs", "/ColorSpace /DeviceGray", "/CS /DeviceGray"),
            ("f", "/Filter /ASCIIHexDecode", "/F /ASCIIHexDecode"),
        ]
        .iter()
        .map(|(k, long, short)| if *k == skip { *short } else { *long })
        .collect::<Vec<_>>()
        .join(" ")
    };
    for key in ["w", "h", "bpc", "cs", "f"] {
        out.push(inline_page(
            &format!("img.inline_key.{key}"),
            &full(key),
            &hexed(&gray),
            "",
        ));
    }
    out.push(inline_page(
        "img.inline_key.d",
        &format!("{} /D [1 0]", full("")),
        &hexed(&gray),
        "",
    ));
    out.push(inline_page(
        "img.inline_key.i",
        &format!("{} /I true", full("")),
        &hexed(&gray),
        "",
    ));
    let data = hexed(&gray);
    out.push(inline_page(
        "img.inline_key.l",
        &format!("{} /L {}", full(""), data.len()),
        &data,
        "",
    ));
    out.push(inline_page(
        "img.inline_key.dp",
        "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray \
         /Filter [/ASCIIHexDecode /FlateDecode] /DP [null << /Predictor 1 >>]",
        &hexed(&zlib(&gray)),
        "",
    ));
    out.push(inline_page(
        "img.inline_key.im",
        "/Width 2 /Height 2 /IM true /Filter /ASCIIHexDecode",
        &hexed(&MASK),
        "0.2 0.5 0.8 rg",
    ));
    let g = "/W 2 /H 2 /BPC 8 /CS /G";
    let filters: [(&str, String, Vec<u8>); 6] = [
        ("ahx", format!("{g} /F /AHx"), hexed(&gray)),
        ("a85", format!("{g} /F /A85"), a85(&gray)),
        ("lzw", format!("{g} /F [/AHx /LZW]"), hexed(&lzw(&gray))),
        ("fl", format!("{g} /F [/AHx /Fl]"), hexed(&zlib(&gray))),
        (
            "rl",
            format!("{g} /F [/AHx /RL]"),
            hexed(&run_length(&gray)),
        ),
        (
            "ccf",
            "/W 2 /H 2 /BPC 1 /CS /G /F [/AHx /CCF] /DP [null << /K -1 /Columns 2 /Rows 2 >>]"
                .into(),
            hexed(&G4),
        ),
    ];
    for (id, keys, data) in filters {
        out.push(inline_page(
            &format!("img.inline_filter.{id}"),
            &keys,
            &data,
            "",
        ));
    }
    let (w, h) = jpeg_size(JPEG);
    out.push(inline_page(
        "img.inline_filter.dct",
        &format!("/W {w} /H {h} /BPC 8 /CS /G /F [/AHx /DCT]"),
        &hexed(JPEG),
        "",
    ));
    let (w, h) = jp2_size(JPX_GRAY);
    out.push(inline_page(
        "img.inline_filter.jpx",
        &format!("/W {w} /H {h} /F [/AHx /JPXDecode]"),
        &hexed(JPX_GRAY),
        "",
    ));
    out.push(inline_page(
        "img.inline_filter.jbig2",
        "/W 2 /H 2 /IM true /F [/AHx /JBIG2Decode]",
        &hexed(&jbig2(2)),
        "0.2 0.5 0.8 rg",
    ));
    let rows: [(&str, String, Vec<u8>); 4] = [
        (
            "ccitt8",
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter \
             /CCITTFaxDecode /DecodeParms << /K -1 /Columns 2 /Rows 2 >>"
                .into(),
            G4.to_vec(),
        ),
        (
            "jbig2_8",
            "/Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter \
             /JBIG2Decode"
                .into(),
            jbig2(2),
        ),
        (
            "rl4",
            "/Width 2 /Height 2 /BitsPerComponent 4 /ColorSpace /DeviceGray /Filter \
             /RunLengthDecode"
                .into(),
            run_length(&[0x6C, 0xC6]),
        ),
        (
            "dct4",
            {
                let (w, h) = jpeg_size(JPEG);
                format!(
                    "/Width {w} /Height {h} /BitsPerComponent 4 /ColorSpace /DeviceGray \
                     /Filter /DCTDecode"
                )
            },
            JPEG.to_vec(),
        ),
    ];
    for (id, keys, data) in rows {
        out.push(img(
            &format!("img.filter_bpc.{id}"),
            &keys,
            &data,
            Objs::default(),
            "",
            "",
        ));
    }
    out
}

/// A Type 3 font `/T3` whose glyph `a` runs `proc` with the image `/Im`.
fn type3(o: &mut Objs, proc: &str, im: &str) -> String {
    let p = o.add(stream("", proc.as_bytes()));
    format!(
        "/Font << /T3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix \
         [0.001 0 0 0.001 0 0] /CharProcs << /a {p} >> /Encoding << /Type /Encoding \
         /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << \
         /XObject << /Im {im} >> >> >> >>"
    )
}

/// The places where the image painter branches: a form, a tiling cell, a Type 3 glyph with `d0`
/// and `d1`, a soft mask group, an annotation appearance, and the tiling cell and the `d0` glyph
/// under a soft mask.
fn places() -> Vec<Page> {
    let mut out = Vec::new();
    let rgb_image = || image(RGB8, &RGB4);
    let soft = |o: &mut Objs| mask_gs(o, "/DeviceGray", "0", "", "0.6 g 0 0 16 16 re f");
    let mut o = Objs::default();
    let im = o.add(rgb_image());
    let fm = o.add(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 16 16] /Resources << /XObject << /Im {im} \
             >> >>"
        ),
        DRAW.as_bytes(),
    ));
    out.push(page(
        "img.where.form".into(),
        &format!("/XObject << /Fm {fm} >>"),
        b"/Fm Do",
        o,
        "",
    ));
    for smasked in [false, true] {
        let mut o = Objs::default();
        let im = o.add(rgb_image());
        let p = o.add(stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 16 16] \
                 /XStep 16 /YStep 16 /Resources << /XObject << /Im {im} >> >>"
            ),
            DRAW.as_bytes(),
        ));
        let (gs, set) = if smasked {
            (soft(&mut o), "/GS gs ")
        } else {
            (String::new(), "")
        };
        out.push(page(
            format!("img.where.tiling{}", if smasked { "_smask" } else { "" }),
            &format!("/Pattern << /P0 {p} >> {gs}"),
            format!("{set}/Pattern cs /P0 scn 0 0 16 16 re f").as_bytes(),
            o,
            "",
        ));
    }
    let glyphs = [
        ("glyph_d0", false, false),
        ("glyph_d0_smask", false, true),
        ("glyph_d1", true, false),
        ("glyph_d1_image", true, false),
    ];
    for (id, d1, smasked) in glyphs {
        let mut o = Objs::default();
        let im = if id == "glyph_d1" {
            o.add(stencil(2, ""))
        } else {
            o.add(rgb_image())
        };
        let head = if d1 {
            "1000 0 0 0 1000 1000 d1"
        } else {
            "1000 0 d0"
        };
        let font = type3(
            &mut o,
            &format!("{head} q 1000 0 0 1000 0 0 cm /Im Do Q"),
            &im,
        );
        let (gs, set) = if smasked {
            (soft(&mut o), "/GS gs ")
        } else {
            (String::new(), "")
        };
        out.push(page(
            format!("img.where.{id}"),
            &format!("{font} {gs}"),
            format!("{set}0.2 0.5 0.8 rg BT /T3 12 Tf 2 2 Td (a) Tj ET").as_bytes(),
            o,
            "",
        ));
    }
    let mut o = Objs::default();
    let im = o.add(rgb_image());
    let gs = mask_gs(
        &mut o,
        "/DeviceGray",
        "0",
        &format!("/XObject << /Im {im} >>"),
        DRAW,
    );
    out.push(page(
        "img.where.mask_group".into(),
        &gs,
        format!("/GS gs 0.2 0.5 0.8 rg {SQUARE} f").as_bytes(),
        o,
        "",
    ));
    let mut o = Objs::default();
    let im = o.add(rgb_image());
    let ap = o.add(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 12 12] /Resources << /XObject << /Im {im} \
             >> >>"
        ),
        b"q 12 0 0 12 0 0 cm /Im Do Q",
    ));
    let annot = o.add(
        format!("<< /Type /Annot /Subtype /Square /Rect [2 2 14 14] /F 4 /AP << /N {ap} >> >>")
            .into_bytes(),
    );
    out.push(page(
        "img.where.annot".into(),
        "",
        b"",
        o,
        &format!("/Annots [{annot}]"),
    ));
    out
}

/// The mask samples of `img.smask_bad.no_bpc`: columns at 8 bits, rows at 1 bit.
const NO_BPC: [u8; 4] = [0x00, 0xFF, 0x00, 0xFF];

/// The natural twins of forbidden image cells: the image without its broken key, the JBIG2 data
/// as a one-bit mask and gray image, the RunLength samples unpacked; the mask without
/// `/BitsPerComponent` read at 1 bit; the JPX of `img.jpx.smask_both` with its `/SMask` alone
/// (drawn by it, not left out).
fn twins() -> Vec<Page> {
    let (w, h) = jp2_size(JPX_ALPHA);
    let mut both = Objs::default();
    let soft = both.add(smask(2, 8, ""));
    let mut o = Objs::default();
    let s = o.add(image(
        "/ColorSpace /DeviceGray /Width 2 /Height 2 /BitsPerComponent 1",
        &NO_BPC,
    ));
    vec![
        img(
            "img.twin.smask1",
            &format!("{RGB8} /SMask {s}"),
            &RGB.repeat(4),
            o,
            "",
            "",
        ),
        img("img.twin.rgb4", RGB8, &RGB4, Objs::default(), "", ""),
        img(
            "img.twin.jbig2_mask",
            "/Width 2 /Height 2 /ImageMask true /Filter /JBIG2Decode",
            &jbig2(2),
            Objs::default(),
            "",
            "0.2 0.5 0.8 rg",
        ),
        img(
            "img.twin.jbig2_gray",
            "/Width 2 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode",
            &jbig2(2),
            Objs::default(),
            "",
            "",
        ),
        img(
            "img.twin.gray4",
            "/Width 2 /Height 2 /BitsPerComponent 4 /ColorSpace /DeviceGray",
            &[0x6C, 0xC6],
            Objs::default(),
            "",
            "",
        ),
        img(
            "img.twin.jpx_smask",
            &format!("/Width {w} /Height {h} /Filter /JPXDecode /SMask {soft}"),
            JPX_ALPHA,
            both,
            "",
            "",
        ),
    ]
}

pub fn pages() -> Vec<Page> {
    let mut out = depths();
    out.extend(interpolate());
    out.extend(image_masks());
    out.extend(masks());
    out.extend(smasks());
    out.extend(smask_dicts());
    out.extend(jpx());
    out.extend(intents());
    out.extend(inline());
    out.extend(places());
    out.extend(twins());
    out.extend(stencil_under_state_mask());
    out.extend(own_smask_placement());
    out
}

fn stencil_mask_page(cell: &str, prior_fill: bool) -> Page {
    let mut o = Objs::default();
    let mask_form = o.add(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 16] \
         /Group << /Type /Group /S /Transparency /CS /DeviceGray >>",
        b"1 g 0 0 16 16 re f",
    ));
    let stencil = o.add(image(
        "/Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
        &[0],
    ));
    let prior = if prior_fill {
        "0.2 0.5 0.8 rg 2 2 2 2 re f "
    } else {
        ""
    };
    let content = format!("/M gs {prior}0.2 0.5 0.8 rg q 2.6 0 0 2.6 6.7 6.7 cm /S Do Q");
    page(
        cell.into(),
        &format!(
            "/XObject << /S {stencil} >> \
             /ExtGState << /M << /Type /ExtGState /SMask << /S /Luminosity /G {mask_form} >> >> >>"
        ),
        content.as_bytes(),
        o,
        "",
    )
}

fn stencil_mask_twin(cell: &str, prior_fill: bool) -> Page {
    let mut o = Objs::default();
    let mask_form = o.add(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 16 16] \
         /Group << /Type /Group /S /Transparency /CS /DeviceGray >>",
        b"1 g 0 0 16 16 re f",
    ));
    let prior = if prior_fill {
        "0.2 0.5 0.8 rg 2 2 2 2 re f "
    } else {
        ""
    };
    let content = format!("/M gs {prior}0.2 0.5 0.8 rg 7 7 2 2 re f");
    page(
        cell.into(),
        &format!(
            "/ExtGState << /M << /Type /ExtGState /SMask << /S /Luminosity /G {mask_form} >> >> >>"
        ),
        content.as_bytes(),
        o,
        "",
    )
}

fn stencil_under_state_mask() -> Vec<Page> {
    vec![
        stencil_mask_page("mask.stencil.later", true),
        stencil_mask_twin("mask.stencil.twin_later", true),
    ]
}

#[test]
fn mask_stencil_first_and_gs_mode() {
    let first = stencil_mask_page("mask.stencil.first", false);
    let first_twin = stencil_mask_twin("mask.stencil.twin_first", false);
    let opts = crate::options(crate::Target::Plates);
    let out_first = crate::run(&first.pdf, &opts).unwrap();
    let out_twin = crate::run(&first_twin.pdf, &opts).unwrap();
    assert_eq!(out_first.planes, out_twin.planes);
    assert!(
        !out_first
            .warnings
            .iter()
            .any(|(c, _)| *c == "pdf.by_standard"),
        "first stencil under state mask should not emit pdf.by_standard: {:?}",
        out_first.warnings
    );

    let later = stencil_mask_page("mask.stencil.later", true);
    let later_twin = stencil_mask_twin("mask.stencil.twin_later", true);
    let mut gs_opts = crate::options(crate::Target::Plates);
    gs_opts.gs_mode = true;
    let out_gs = crate::run(&later.pdf, &gs_opts).unwrap();
    let out_later_twin = crate::run(&later_twin.pdf, &gs_opts).unwrap();
    assert_ne!(
        out_gs.planes, out_later_twin.planes,
        "gs_mode should fit later 1x1 stencil outside pixel centres"
    );
    assert!(
        !out_gs.warnings.iter().any(|(c, _)| *c == "pdf.by_standard"),
        "gs_mode should not emit IMAGE_MASK_FIT: {:?}",
        out_gs.warnings
    );
}

fn own_smask_6x6(cell: &str, cm: &str, with_smask: bool, with_state_mask: bool) -> Page {
    let mut rgb = Vec::with_capacity(6 * 6 * 3);
    for y in 0..6u8 {
        for x in 0..6u8 {
            rgb.extend_from_slice(&[20 + x * 35, 30 + y * 35, 220 - x * 20]);
        }
    }
    let mut o = Objs::default();
    let smask_key = if with_smask {
        let s = o.add(image(
            "/ColorSpace /DeviceGray /Width 6 /Height 6 /BitsPerComponent 8",
            &[0xFF; 36],
        ));
        format!(" /SMask {s}")
    } else {
        String::new()
    };
    let im = o.add(image(
        &format!("/ColorSpace /DeviceRGB /Width 6 /Height 6 /BitsPerComponent 8{smask_key}"),
        &rgb,
    ));
    let mut res = format!("/XObject << /Im {im} >>");
    let mut content = String::new();
    if with_state_mask {
        let mask_form = o.add(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 16 16] \
             /Group << /Type /Group /S /Transparency /CS /DeviceGray >>",
            b"0.5 g 0 0 16 16 re f",
        ));
        res.push_str(&format!(
            " /ExtGState << /M << /Type /ExtGState /SMask << /S /Luminosity /G {mask_form} >> >> >>"
        ));
        content.push_str("/M gs ");
    }
    content.push_str(&format!("q {cm} cm /Im Do Q"));
    page(cell.into(), &res, content.as_bytes(), o, "")
}

fn own_smask_placement() -> Vec<Page> {
    vec![
        own_smask_6x6("mask.own.centres", "10.8 0 0 10.8 2.6 2.6", true, false),
        own_smask_6x6(
            "mask.own.twin_centres",
            "10.8 0 0 10.8 2.6 2.6",
            false,
            false,
        ),
        own_smask_6x6(
            "mask.own.under_state",
            "10.002 0 0 10.002 2.999 2.999",
            true,
            true,
        ),
        own_smask_6x6(
            "mask.own.twin_under_state",
            "10.002 0 0 10.002 2.999 2.999",
            false,
            false,
        ),
    ]
}

#[test]
fn mask_own_whole_and_gs_mode() {
    let whole = own_smask_6x6("mask.own.whole", "10 0 0 10 3 3", true, false);
    let opts = crate::options(crate::Target::Plates);
    let out_whole = crate::run(&whole.pdf, &opts).unwrap();
    assert!(
        !out_whole
            .warnings
            .iter()
            .any(|(c, _)| *c == "pdf.by_standard"),
        "whole-pixel own /SMask should not emit pdf.by_standard: {:?}",
        out_whole.warnings
    );

    let centres = own_smask_6x6("mask.own.centres", "10.8 0 0 10.8 2.6 2.6", true, false);
    let twin = own_smask_6x6(
        "mask.own.twin_centres",
        "10.8 0 0 10.8 2.6 2.6",
        false,
        false,
    );
    let mut gs_opts = crate::options(crate::Target::Plates);
    gs_opts.gs_mode = true;
    let out_gs = crate::run(&centres.pdf, &gs_opts).unwrap();
    let out_twin = crate::run(&twin.pdf, &gs_opts).unwrap();
    assert_ne!(
        out_gs.planes, out_twin.planes,
        "gs_mode should fit own /SMask 2.6..13.4 differently from pixel centres"
    );
    assert!(
        !out_gs.warnings.iter().any(|(c, _)| *c == "pdf.by_standard"),
        "gs_mode should not emit IMAGE_MASK_FIT: {:?}",
        out_gs.warnings
    );
}

const CENTRES: &str = "image_centres";

/// One painted sample, an RGB image and the content that draws it with `cm`.
fn centres_page(cell: &str, draws: &[(&str, &str)]) -> Page {
    let mut o = Objs::default();
    let mut names = String::new();
    let mut content = String::from("0.2 0.5 0.8 rg ");
    for (n, (kind, cm)) in draws.iter().enumerate() {
        let object = match *kind {
            "stencil" => image(
                "/Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
                &[0],
            ),
            "stencil2" => stencil(2, ""),
            "strip" => image(
                "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
                &RGB,
            ),
            _ => image(RGB8, &RGB4),
        };
        names.push_str(&format!("/I{n} {} ", o.add(object)));
        content.push_str(&format!("q {cm} cm /I{n} Do Q "));
    }
    page(
        cell.into(),
        &format!("/XObject << {names}>>"),
        content.as_bytes(),
        o,
        "",
    )
}

/// The pixels (x, y from the top) that carry any ink, on the page of 16 × 16.
fn inked(out: &crate::Out) -> Vec<(usize, usize)> {
    (0..256)
        .filter(|&at| out.planes.iter().any(|(_, samples)| samples[at] != 0))
        .map(|at| (at % 16, at / 16))
        .collect()
}

/// ISO 32000-2, 10.7.4 (T5): a stencil mask of one sample at 6.7 to 9.3 does not grow, a strip of
/// 0.3 px without a centre paints nothing, an image with its edges on centres holds its lower ones.
/// gs grows the first, moves the second to a centre and holds the upper edges along the row of the
/// third. One record for the page, none in the gs mode and none for ordinary images.
///
#[test]
fn images_paint_the_centres_they_cover() {
    let boxes = |parts: &[[usize; 4]]| {
        let mut all: Vec<(usize, usize)> = (0..256)
            .map(|at| (at % 16, at / 16))
            .filter(|&(x, y)| {
                parts
                    .iter()
                    .any(|&[x0, y0, x1, y1]| (x0..x1).contains(&x) && (y0..y1).contains(&y))
            })
            .collect();
        all.sort_by_key(|&(x, y)| (y, x));
        all
    };
    let records = |out: &crate::Out| -> Vec<String> {
        (out.warnings.iter())
            .filter(|(code, _)| *code == "pdf.by_standard")
            .map(|(_, text)| text.clone())
            .collect()
    };
    let text = (ifpdf_render::GS_MODE_RECORDS.iter())
        .find(|r| r.code == CENTRES)
        .expect("record kind")
        .text;
    let moved = centres_page(
        "centres.moved",
        &[
            ("stencil", "2.6 0 0 2.6 6.7 6.7"),
            ("strip", "0.3 0 0 4 2.6 1"),
            ("rgb", "2 0 0 2 11.5 11.5"),
        ],
    );
    let opts = crate::options(crate::Target::Plates);
    let mut gs_opts = crate::options(crate::Target::Plates);
    gs_opts.gs_mode = true;

    let own = crate::run(&moved.pdf, &opts).unwrap();
    assert_eq!(inked(&own), boxes(&[[7, 7, 9, 9], [11, 2, 13, 4]]));
    assert_eq!(records(&own), [text]);
    let gs = crate::run(&moved.pdf, &gs_opts).unwrap();
    assert_eq!(
        inked(&gs),
        boxes(&[[6, 6, 10, 10], [2, 11, 3, 15], [12, 2, 14, 4]])
    );
    assert!(records(&gs).is_empty(), "{:?}", gs.warnings);

    let ordinary = centres_page(
        "centres.ordinary",
        &[
            ("rgb", "5 0 0 5 1 1"),
            ("rgb", "4.6 0 0 3.7 8.3 8.4"),
            ("stencil2", "4.6 0 0 3.7 2.3 10.4"),
        ],
    );
    let own = crate::run(&ordinary.pdf, &opts).unwrap();
    assert!(records(&own).is_empty(), "{:?}", own.warnings);
}
